import asyncio
import logging
import math
import os
import secrets
import sqlite3
from contextlib import asynccontextmanager
from pathlib import Path

from fastapi import FastAPI, Request
from starlette.background import BackgroundTask
from starlette.exceptions import HTTPException
from starlette.responses import JSONResponse, StreamingResponse

from .adapter import load_omnivoice
from .contract import ErrorResponse, GENERATION_REQUEST, Health, JobAccepted, JobStatus
from .errors import ApiError
from .jobs import Jobs
from .uploads import generation_input


logger = logging.getLogger(__name__)


def stream_result(file):
    with file:
        while chunk := file.read(64 * 1024):
            yield chunk


def create_app(*, token=None, data_dir=None, load_adapter=load_omnivoice, queue_limit=None,
               retention_seconds=None, on_worker_failure=None):
    token = token if token is not None else os.environ.get("OMNIVOICE_API_TOKEN", "")
    if not token or not token.isascii() or any(character.isspace() for character in token):
        raise ValueError("Set OMNIVOICE_API_TOKEN to a nonempty ASCII bearer token without whitespace.")
    token_bytes = token.encode("utf-8")
    if queue_limit is None:
        queue_limit = int(os.environ.get("OMNIVOICE_QUEUE_LIMIT", "8"))
    if retention_seconds is None:
        retention_seconds = float(os.environ.get("OMNIVOICE_RETENTION_SECONDS", "900"))
    if queue_limit < 1 or not math.isfinite(retention_seconds) or retention_seconds <= 0:
        raise ValueError("Queue capacity and result retention must be positive.")
    data_dir = Path(data_dir or os.environ.get("OMNIVOICE_DATA_DIR", "data"))
    jobs = Jobs(data_dir, queue_limit, retention_seconds)

    @asynccontextmanager
    async def lifespan(app):
        await asyncio.to_thread(jobs.initialize)
        generate = await asyncio.to_thread(load_adapter)
        wake = asyncio.Event()
        stopping = asyncio.Event()
        app.state.storage_ready = True

        async def serve_queue():
            completion = None
            delay = 0.25
            while completion is not None or not stopping.is_set():
                wake.clear()
                try:
                    if completion is not None:
                        await asyncio.to_thread(jobs.finish, *completion)
                        completion = None
                    if stopping.is_set():
                        return
                    job = await asyncio.to_thread(jobs.claim)
                except (sqlite3.Error, OSError) as error:
                    if stopping.is_set():
                        return
                    if app.state.storage_ready:
                        logger.warning("Voice job storage unavailable (%s); retrying", type(error).__name__)
                    app.state.storage_ready = False
                    try:
                        await asyncio.wait_for(stopping.wait(), timeout=delay)
                    except TimeoutError:
                        pass
                    delay = min(delay * 2, 5)
                    continue
                app.state.storage_ready = True
                delay = 0.25
                if job:
                    outcome = await asyncio.to_thread(jobs.run, job, generate)
                    completion = (job["id"], *outcome)
                    continue
                try:
                    await asyncio.wait_for(wake.wait(), timeout=1)
                except TimeoutError:
                    pass

        app.state.wake = wake
        app.state.worker = asyncio.create_task(serve_queue())

        def request_shutdown(worker):
            if not stopping.is_set() and not worker.cancelled() and worker.exception() is not None:
                logger.error("Inference worker stopped; requesting service shutdown")
                if on_worker_failure is not None:
                    on_worker_failure()

        app.state.worker.add_done_callback(request_shutdown)
        try:
            yield
        finally:
            stopping.set()
            wake.set()
            await app.state.worker

    app = FastAPI(
        title="OmniVoice API", version="1.0.0", lifespan=lifespan, docs_url=None, redoc_url=None,
        redirect_slashes=False,
        responses={401: {"model": ErrorResponse}, "default": {"model": ErrorResponse}},
    )

    @app.middleware("http")
    async def authenticate(request, call_next):
        scheme, _, bearer = request.headers.get("authorization", "").partition(" ")
        if scheme.lower() != "bearer" or not secrets.compare_digest(bearer.encode("utf-8"), token_bytes):
            error = ApiError(401, "unauthorized", "Provide a valid bearer token.")
            return JSONResponse(error.body, status_code=401, headers={"WWW-Authenticate": "Bearer", "Cache-Control": "no-store"})
        response = await call_next(request)
        response.headers["Cache-Control"] = "no-store"
        return response

    @app.exception_handler(ApiError)
    async def api_error(_request, error):
        return JSONResponse(error.body, status_code=error.status)

    @app.exception_handler(HTTPException)
    async def http_error(_request, error):
        failure = ApiError(error.status_code, "http_error", str(error.detail))
        return JSONResponse(failure.body, status_code=failure.status, headers=error.headers)

    @app.exception_handler(sqlite3.Error)
    @app.exception_handler(OSError)
    async def storage_error(_request, _error):
        failure = ApiError(503, "storage_unavailable", "Job storage is unavailable. Try again shortly.", retryable=True)
        return JSONResponse(failure.body, status_code=failure.status)

    def require_worker():
        if app.state.worker.done():
            raise ApiError(503, "service_unavailable", "The inference worker is unavailable.", retryable=True)
        if not app.state.storage_ready:
            raise ApiError(503, "storage_unavailable", "Job storage is unavailable. Try again shortly.", retryable=True)

    @app.get("/health", response_model=Health)
    async def health():
        require_worker()
        return {"status": "ok", "clone_options": True, "speech_tags": True, "voice_design": True}

    @app.post(
        "/v1/generations", status_code=202, response_model=JobAccepted, openapi_extra=GENERATION_REQUEST,
        responses={status: {"model": ErrorResponse} for status in (409, 413, 422, 429, 503)},
    )
    async def submit(request: Request):
        require_worker()
        payload = await generation_input(request)
        accepted = await asyncio.to_thread(jobs.submit, *payload)
        app.state.wake.set()
        return accepted

    @app.get("/v1/jobs/{job_id}", response_model=JobStatus)
    def status(job_id: str):
        return jobs.status(job_id)

    @app.post("/v1/jobs/{job_id}/cancel", response_model=JobStatus)
    def cancel(job_id: str):
        return jobs.cancel(job_id)

    @app.get(
        "/v1/jobs/{job_id}/result", response_class=StreamingResponse,
        responses={200: {"content": {"audio/wav": {"schema": {"type": "string", "format": "binary"}}}}},
    )
    def result(job_id: str):
        file = jobs.open_result(job_id)
        return StreamingResponse(
            stream_result(file),
            media_type="audio/wav",
            headers={"Content-Length": str(os.fstat(file.fileno()).st_size)},
            background=BackgroundTask(file.close),
        )

    schema = app.openapi()
    schema["components"]["securitySchemes"] = {"BearerAuth": {"type": "http", "scheme": "bearer"}}
    schema["security"] = [{"BearerAuth": []}]
    return app


if __name__ == "__main__":
    import uvicorn

    def stop_server():
        server.should_exit = True

    server = uvicorn.Server(uvicorn.Config(
        lambda: create_app(on_worker_failure=stop_server), factory=True,
        host="0.0.0.0", port=8787, access_log=False,
    ))
    server.run()
