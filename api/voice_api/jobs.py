import hashlib
import json
import logging
import sqlite3
import time
from contextlib import closing, contextmanager
from pathlib import Path
from uuid import uuid4

from .errors import ApiError


logger = logging.getLogger(__name__)
REQUEST_ID_RETENTION_SECONDS = 24 * 60 * 60

FAILURES = {
    "generation_failed": "Voice generation failed. Start a new generation to try again.",
    "service_restarted": "The service restarted during generation. Start a new generation to try again.",
}


def job_status(row):
    error_code = row["error_code"]
    error = {"code": error_code, "message": FAILURES[error_code], "retryable": True} if error_code else None
    return {"job_id": row["id"], "status": row["status"], "error": error}


class Jobs:
    def __init__(self, data_dir: Path, queue_limit: int, retention_seconds: float):
        self.database = data_dir / "jobs.sqlite3"
        self.audio_dir = data_dir / "audio"
        self.queue_limit = queue_limit
        self.retention_seconds = retention_seconds

    @contextmanager
    def transaction(self):
        with closing(sqlite3.connect(self.database)) as db, db:
            db.row_factory = sqlite3.Row
            db.execute("PRAGMA secure_delete = ON")
            db.execute("BEGIN IMMEDIATE")
            yield db

    def path(self, job_id, kind):
        return self.audio_dir / f"{job_id}.{kind}.wav"

    def initialize(self):
        self.audio_dir.mkdir(parents=True, exist_ok=True)
        with self.transaction() as db:
            db.execute("""
                CREATE TABLE IF NOT EXISTS jobs (
                    id TEXT PRIMARY KEY,
                    request_id TEXT NOT NULL UNIQUE,
                    request_hash TEXT NOT NULL,
                    status TEXT NOT NULL,
                    text TEXT,
                    ref_text TEXT,
                    error_code TEXT,
                    expires_at REAL
                )
            """)
            db.execute("""
                CREATE TABLE IF NOT EXISTS expired_requests (
                    request_id TEXT PRIMARY KEY,
                    expires_at REAL NOT NULL
                )
            """)
            if not db.execute("SELECT 1 FROM pragma_table_info('jobs') WHERE name = 'clone_options'").fetchone():
                db.execute("ALTER TABLE jobs ADD COLUMN clone_options TEXT")
            db.execute("""
                UPDATE jobs
                SET status = 'failed', error_code = 'service_restarted', expires_at = ?, text = NULL, ref_text = NULL, clone_options = NULL
                WHERE status = 'running'
            """, (time.time() + self.retention_seconds,))
            self.expire(db)
            keep = {
                self.path(row["id"], "reference" if row["status"] == "queued" else "result")
                for row in db.execute("SELECT id, status FROM jobs WHERE status IN ('queued', 'succeeded')")
            }
            for path in self.audio_dir.glob("*.wav"):
                if path not in keep:
                    path.unlink(missing_ok=True)

    def expire(self, db):
        now = time.time()
        db.execute("DELETE FROM expired_requests WHERE expires_at <= ?", (now,))
        for row in db.execute("SELECT id FROM jobs WHERE expires_at <= ?", (now,)).fetchall():
            self.remove_expired(db, row["id"])

    def remove_expired(self, db, job_id):
        try:
            for kind in ("reference", "partial", "result"):
                self.path(job_id, kind).unlink(missing_ok=True)
        except PermissionError:
            # Windows can keep the file open during an active result download.
            return
        db.execute("""
            INSERT INTO expired_requests (request_id, expires_at)
            SELECT request_id, expires_at + ? FROM jobs WHERE id = ?
        """, (REQUEST_ID_RETENTION_SECONDS, job_id))
        db.execute("DELETE FROM jobs WHERE id = ?", (job_id,))

    def submit(self, request_id, text, ref_text, reference, options=None):
        options = json.dumps(options, sort_keys=True, ensure_ascii=False) if options else None
        inputs = [text, ref_text]
        if options is not None:
            inputs.append(options)
        request_hash = hashlib.sha256(json.dumps(inputs, ensure_ascii=False).encode("utf-8"))
        if reference is not None:
            request_hash.update(reference)
        with self.transaction() as db:
            self.expire(db)
            row = db.execute("SELECT * FROM jobs WHERE request_id = ?", (request_id,)).fetchone()
            if row:
                if row["expires_at"] is not None and row["expires_at"] <= time.time():
                    raise ApiError(409, "expired_result_in_use", "The previous result is expiring. Try again shortly.", retryable=True)
                if row["request_hash"] != request_hash.hexdigest():
                    raise ApiError(409, "idempotency_conflict", "This request ID is already in use for different inputs.")
                return {"job_id": row["id"], "status": row["status"]}

            if db.execute(
                "SELECT 1 FROM expired_requests WHERE request_id = ? AND expires_at > ?",
                (request_id, time.time()),
            ).fetchone():
                raise ApiError(410, "result_expired", "This result has expired. Start a new generation to try again.")
            if db.execute("SELECT COUNT(*) FROM jobs WHERE status = 'queued'").fetchone()[0] >= self.queue_limit:
                raise ApiError(429, "queue_full", "The generation queue is full. Try again shortly.", retryable=True)
            job_id = str(uuid4())
            path = self.path(job_id, "reference")
            try:
                if reference is not None:
                    path.write_bytes(reference)
                db.execute("""
                    INSERT INTO jobs (id, request_id, request_hash, status, text, ref_text, clone_options)
                    VALUES (?, ?, ?, 'queued', ?, ?, ?)
                """, (job_id, request_id, request_hash.hexdigest(), text, ref_text, options))
                db.commit()
            except Exception:
                path.unlink(missing_ok=True)
                raise
            return {"job_id": job_id, "status": "queued"}

    def get(self, db, job_id):
        row = db.execute("SELECT * FROM jobs WHERE id = ?", (job_id,)).fetchone()
        if row is not None and row["expires_at"] is not None and row["expires_at"] <= time.time():
            self.remove_expired(db, job_id)
            db.commit()
            row = None
        if row is None:
            raise ApiError(404, "job_not_found", "The job was not found or has expired.")
        return row

    def status(self, job_id):
        with self.transaction() as db:
            return job_status(self.get(db, job_id))

    def cancel(self, job_id):
        with self.transaction() as db:
            row = self.get(db, job_id)
            if row["status"] != "queued":
                raise ApiError(409, "job_not_queued", "Only queued jobs can be cancelled.")
            self.update_status(db, job_id, "cancelled")
        self.clean_input(job_id)
        return {"job_id": job_id, "status": "cancelled", "error": None}

    def open_result(self, job_id):
        with self.transaction() as db:
            row = self.get(db, job_id)
            if row["status"] != "succeeded":
                raise ApiError(
                    409, "result_not_ready", "The job does not have a generated WAV.",
                    retryable=row["status"] in ("queued", "running"),
                )
            try:
                return self.path(job_id, "result").open("rb")
            except FileNotFoundError:
                raise ApiError(404, "result_not_found", "The generated WAV could not be found.") from None

    def claim(self):
        with self.transaction() as db:
            self.expire(db)
            row = db.execute("SELECT * FROM jobs WHERE status = 'queued' ORDER BY rowid LIMIT 1").fetchone()
            if row:
                db.execute("UPDATE jobs SET status = 'running' WHERE id = ?", (row["id"],))
            return row

    def update_status(self, db, job_id, status, error_code=None):
        db.execute("""
            UPDATE jobs SET status = ?, error_code = ?, expires_at = ?, text = NULL, ref_text = NULL, clone_options = NULL WHERE id = ?
        """, (status, error_code, time.time() + self.retention_seconds, job_id))

    def clean_input(self, job_id):
        for kind in ("reference", "partial"):
            try:
                self.path(job_id, kind).unlink(missing_ok=True)
            except OSError as error:
                logger.warning("Could not remove %s audio for %s (%s)", kind, job_id, type(error).__name__)

    def finish(self, job_id, status, error_code=None):
        with self.transaction() as db:
            self.update_status(db, job_id, status, error_code)
        self.clean_input(job_id)

    def run(self, row, generate):
        job_id = row["id"]
        pending = self.path(job_id, "partial")
        result = self.path(job_id, "result")
        try:
            kwargs = {"options": json.loads(row["clone_options"])} if row["clone_options"] else {}
            # Queued clone jobs always have a transcript. Design jobs need no reference file.
            reference = self.path(job_id, "reference") if row["ref_text"] is not None else None
            generate(row["text"], row["ref_text"], reference, pending, **kwargs)
            pending.replace(result)
        except Exception as exc:
            logger.warning("Generation failed for %s (%s)", job_id, type(exc).__name__)
            return "failed", "generation_failed"
        return "succeeded", None
