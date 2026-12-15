use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use serde::Serialize;
use uuid::Uuid;

use crate::{
    audio::{decode_reference, REFERENCE_FORMATS},
    studio::{self, Studio, LEGACY_BLOCK, LEGACY_VOICE},
    Result,
};

const DATABASE: &str = "project.sqlite3";
const MAX_REFERENCE_BYTES: usize = 5 * 1024 * 1024;
const MAX_REFERENCE_SECONDS: u32 = 15;
pub const MAX_RESULT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub struct Store {
    root: PathBuf,
    directory: PathBuf,
}

pub struct StagedReference {
    pub id: String,
    pub name: String,
    audio: Vec<u8>,
}

impl StagedReference {
    pub fn read(source: &Path) -> Result<Self> {
        let audio = read_limited(
            source,
            MAX_REFERENCE_BYTES,
            "Tệp giọng mẫu phải có dung lượng tối đa 5 MiB.",
        )?;
        let extension = source
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let audio = if extension != "wav" && REFERENCE_FORMATS.contains(&extension.as_str()) {
            decode_reference(
                audio,
                &extension,
                MAX_REFERENCE_SECONDS,
                MAX_REFERENCE_BYTES,
            )?
        } else {
            audio
        };
        verify_wav(&audio, Some(MAX_REFERENCE_SECONDS))?;
        let name = source
            .file_name()
            .ok_or("Chọn tệp giọng mẫu.")?
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            id: Uuid::new_v4().to_string(),
            name,
            audio,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub name: String,
    pub path: String,
    pub text: String,
    pub reference_name: Option<String>,
    pub transcript: String,
    pub jobs: Vec<Job>,
    pub versions: Vec<Version>,
    pub studio: Studio,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub status: String,
    pub error: Option<String>,
    pub created_at: String,
    pub block_id: String,
    pub voice_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub id: String,
    pub text: String,
    pub created_at: String,
    pub block_id: String,
    pub voice_id: String,
    pub voice_name: Option<String>,
    pub reference_id: String,
    pub transcript: String,
    pub duration_ms: u64,
    pub file_name: String,
}

pub struct PendingJob {
    pub id: String,
    pub remote_id: Option<String>,
    pub endpoint: String,
    pub gateway_project_id: Option<String>,
    pub status: String,
    pub text: String,
    reference_id: String,
    pub transcript: String,
    pub clone_settings: Option<serde_json::Value>,
}

fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Store {
    pub fn create(parent: &Path, name: &str) -> Result<Self> {
        let name = name.trim();
        if name.is_empty()
            || name.ends_with('.')
            || name
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        {
            return Err("Enter a project name that can be used as a folder name.".into());
        }

        let root = parent.join(name);
        fs::create_dir(&root).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => {
                "A folder with this project name already exists.".into()
            }
            _ => Box::<dyn std::error::Error + Send + Sync>::from(error),
        })?;
        let store = Self::at(root)?;
        File::options()
            .write(true)
            .create_new(true)
            .open(store.directory.join(DATABASE))?;
        let mut connection = store.connection()?;
        let transaction = connection.transaction()?;
        transaction.execute_batch(
            "CREATE TABLE project (
                id INTEGER PRIMARY KEY CHECK(id = 1), name TEXT NOT NULL,
                text TEXT NOT NULL DEFAULT '', reference_id TEXT, reference_name TEXT,
                transcript TEXT NOT NULL DEFAULT ''
            );
            CREATE TABLE jobs (
                id TEXT PRIMARY KEY NOT NULL, remote_id TEXT, endpoint TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending', error TEXT, text TEXT NOT NULL,
                reference_id TEXT NOT NULL, transcript TEXT NOT NULL, created_at TEXT NOT NULL,
                gateway_project_id TEXT
            );
            CREATE TABLE versions (
                id TEXT PRIMARY KEY NOT NULL REFERENCES jobs(id), created_at TEXT NOT NULL
            );",
        )?;
        transaction.execute("INSERT INTO project(id, name) VALUES (1, ?)", [name])?;
        studio::migrate(&transaction)?;
        transaction.commit()?;
        Ok(store)
    }

    pub fn open(root: PathBuf) -> Result<Self> {
        let store = Self::at(root)?;
        let mut connection = store.connection()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let has_gateway_project: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name = 'gateway_project_id')",
            [],
            |row| row.get(0),
        )?;
        if !has_gateway_project {
            transaction.execute_batch("ALTER TABLE jobs ADD COLUMN gateway_project_id TEXT")?;
        }
        studio::migrate(&transaction)?;
        transaction.commit()?;
        let _ = store.clean_deleted_audio();
        let _ = store.clean_unused_references();
        let _ = store.name_existing_recordings();
        for job in store.pending_jobs()? {
            store.recover_result(&job.id)?;
        }
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn at(root: PathBuf) -> Result<Self> {
        let directory = root.canonicalize()?;
        Ok(Self { root, directory })
    }

    fn checked_path(&self, path: &Path) -> io::Result<PathBuf> {
        let resolved = path.canonicalize()?;
        if !resolved.starts_with(&self.directory) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "A project file points outside the selected project folder.",
            ));
        }
        Ok(resolved)
    }

    fn connection(&self) -> Result<Connection> {
        let database = match self.checked_path(&self.directory.join(DATABASE)) {
            Ok(path) if path.is_file() => path,
            Ok(_) => return Err("The project database must be a file.".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err("Chọn thư mục chứa dự án ACT Voice.".into());
            }
            Err(error) => return Err(error.into()),
        };
        for suffix in ["-journal", "-wal", "-shm"] {
            let mut companion = database.as_os_str().to_os_string();
            companion.push(suffix);
            match fs::symlink_metadata(companion) {
                Ok(metadata) if !metadata.is_file() => {
                    return Err("The project database has a redirected journal file.".into());
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let connection = Connection::open_with_flags(
            database,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        connection.busy_timeout(Duration::from_secs(3))?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        Ok(connection)
    }

    pub fn project(&self) -> Result<Project> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let (name, text, reference_name, transcript) = transaction.query_row(
            "SELECT name, text, reference_name, transcript FROM project WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        let jobs = transaction
            .prepare(
                "SELECT jobs.id, status, error, created_at, COALESCE(studio_jobs.block_id, ?1), studio_jobs.voice_name
                 FROM jobs LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id
                 WHERE jobs.status NOT IN ('retried', 'dismissed') ORDER BY jobs.rowid DESC",
            )?
            .query_map([LEGACY_BLOCK], |row| {
                Ok(Job {
                    id: row.get(0)?,
                    status: row.get(1)?,
                    error: row.get(2)?,
                    created_at: row.get(3)?,
                    block_id: row.get(4)?,
                    voice_name: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut versions = transaction
            .prepare(
                "SELECT versions.id, jobs.text, versions.created_at, COALESCE(studio_jobs.block_id, ?1),
                    COALESCE(studio_jobs.voice_id, ?2), studio_jobs.voice_name, jobs.reference_id, jobs.transcript,
                    COALESCE(versions.duration_ms, 0)
                 FROM versions JOIN jobs ON jobs.id = versions.id
                 LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id ORDER BY versions.rowid DESC",
            )?
            .query_map([LEGACY_BLOCK, LEGACY_VOICE], |row| {
                let duration: i64 = row.get(8)?;
                Ok(Version {
                    id: row.get(0)?,
                    text: row.get(1)?,
                    created_at: row.get(2)?,
                    block_id: row.get(3)?,
                    voice_id: row.get(4)?,
                    voice_name: row.get(5)?,
                    reference_id: row.get(6)?,
                    transcript: row.get(7)?,
                    duration_ms: u64::try_from(duration)
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(8, duration))?,
                    file_name: String::new(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let studio = Studio::load(&transaction)?;
        for version in &mut versions {
            let path = self
                .recording_path(
                    &version.id,
                    &version.text,
                    block_number(&studio, &version.block_id),
                )
                .ok();
            if let Some(path) = &path {
                version.file_name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
            }
            if version.duration_ms == 0 {
                version.duration_ms = path
                    .and_then(|path| hound::WavReader::open(path).ok())
                    .map(|reader| duration_ms(reader.duration(), reader.spec().sample_rate))
                    .unwrap_or(0);
            }
        }
        Ok(Project {
            name,
            path: self.root().to_string_lossy().into_owned(),
            text,
            reference_name,
            transcript,
            jobs,
            versions,
            studio,
        })
    }

    pub fn save_studio(&self, studio: &Studio) -> Result<u64> {
        self.save_studio_with_reference(studio, None)
    }

    pub fn save_studio_with_reference(
        &self,
        studio: &Studio,
        reference: Option<&StagedReference>,
    ) -> Result<u64> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = Studio::load(&transaction)?;
        let order_changed = !previous
            .blocks
            .iter()
            .map(|block| &block.id)
            .eq(studio.blocks.iter().map(|block| &block.id));
        studio.save(&transaction)?;
        let reference = reference.filter(|sample| {
            studio
                .voices
                .iter()
                .any(|voice| voice.reference_id == sample.id)
        });
        for voice in &studio.voices {
            if !reference.is_some_and(|sample| voice.reference_id == sample.id)
                && !previous
                    .voices
                    .iter()
                    .any(|old| old.reference_id == voice.reference_id)
                && !self
                    .checked_path(&self.audio_path("references", &voice.reference_id)?)
                    .is_ok_and(|path| path.is_file())
            {
                return Err("Không tìm thấy giọng mẫu. Hãy chọn lại tệp audio.".into());
            }
        }
        let staged = reference
            .map(|sample| {
                let path = self.audio_path("references", &sample.id)?;
                self.write_audio(&path, &sample.audio)?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(path)
            })
            .transpose()?;
        if let Err(error) = transaction.commit() {
            if let Some(path) = staged.and_then(|path| self.checked_path(&path).ok()) {
                let _ = fs::remove_file(path);
            }
            return Err(error.into());
        }
        if order_changed {
            let _ = self.name_existing_recordings();
        }
        Ok(studio.revision + 1)
    }

    pub fn delete_block(&self, studio: Studio, id: &str) -> Result<u64> {
        self.delete_blocks(studio, HashSet::from([id.to_owned()]))
    }

    pub fn delete_all_blocks(&self, studio: Studio) -> Result<u64> {
        let ids = studio.blocks.iter().map(|block| block.id.clone()).collect();
        self.delete_blocks(studio, ids)
    }

    fn delete_blocks(&self, mut studio: Studio, ids: HashSet<String>) -> Result<u64> {
        if ids.is_empty() {
            return Ok(studio.revision);
        }
        let previous_count = studio.blocks.len();
        studio.blocks.retain(|block| !ids.contains(&block.id));
        if studio.blocks.len() == previous_count {
            return Err("Đoạn thoại không có trong dự án.".into());
        }
        if let Some(clips) = studio
            .timeline
            .get_mut("clips")
            .and_then(serde_json::Value::as_array_mut)
        {
            clips.retain(|clip| {
                !clip
                    .get("blockId")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|id| ids.contains(id))
            });
        }
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if ids.contains(LEGACY_BLOCK) {
            transaction.execute("UPDATE project SET text = '' WHERE id = 1", [])?;
        }
        let jobs = transaction
            .prepare(
                "SELECT jobs.id FROM jobs LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id
             WHERE COALESCE(studio_jobs.block_id, ?1) IN (SELECT value FROM json_each(?2))",
            )?
            .query_map(params![LEGACY_BLOCK, serde_json::to_string(&ids)?], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for job_id in &jobs {
            studio.audio_edits.remove(job_id);
        }
        studio.save(&transaction)?;
        for job_id in jobs {
            mark_recording_deleted(&transaction, &job_id)?;
        }
        transaction.commit()?;
        let _ = self.clean_deleted_audio();
        let _ = self.name_existing_recordings();
        Ok(studio.revision + 1)
    }

    pub fn delete_recording(&self, studio: Studio, id: &str) -> Result<()> {
        self.delete_recordings(studio, Some(id))
    }

    pub fn delete_recording_history(&self, studio: Studio) -> Result<()> {
        self.delete_recordings(studio, None)
    }

    fn delete_recordings(&self, mut studio: Studio, id: Option<&str>) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids = transaction
            .prepare("SELECT id FROM versions WHERE ?1 IS NULL OR id = ?1")?
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        if ids.is_empty() {
            return Err("Bản thu không còn trong dự án.".into());
        }
        studio.audio_edits.retain(|id, _| !ids.contains(id));
        for block in &mut studio.blocks {
            if block
                .active_version_id
                .as_ref()
                .is_some_and(|id| ids.contains(id))
            {
                block.active_version_id = None;
            }
        }
        if let Some(clips) = studio
            .timeline
            .get_mut("clips")
            .and_then(serde_json::Value::as_array_mut)
        {
            clips.retain(|clip| {
                !clip
                    .get("versionId")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|id| ids.contains(id))
            });
        }
        studio.save(&transaction)?;
        for id in ids {
            mark_recording_deleted(&transaction, &id)?;
        }
        transaction.commit()?;
        let _ = self.clean_deleted_audio();
        Ok(())
    }

    fn clean_deleted_audio(&self) -> Result<()> {
        let connection = self.connection()?;
        let ids = connection
            .prepare("SELECT id FROM deleted_wavs")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            Uuid::parse_str(&id)?;
            let directory = self.directory.join("versions");
            let removed = match self.checked_path(&directory) {
                Ok(parent)
                    if parent.parent() == Some(self.directory.as_path())
                        && parent
                            .file_name()
                            .is_some_and(|name| name.eq_ignore_ascii_case("versions")) =>
                {
                    recording_files(&parent, &id).and_then(|paths| {
                        paths
                            .into_iter()
                            .try_for_each(|path| match fs::remove_file(path) {
                                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                                result => result,
                            })
                    })
                }
                Ok(_) => continue,
                Err(error) => Err(error),
            };
            if removed.is_ok()
                || removed.is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
            {
                connection.execute("DELETE FROM deleted_wavs WHERE id = ?", [&id])?;
            }
        }
        Ok(())
    }

    pub fn save_text(&self, text: &str) -> Result<()> {
        self.connection()?
            .execute("UPDATE project SET text = ? WHERE id = 1", [text])?;
        Ok(())
    }

    pub fn save_transcript(&self, transcript: &str) -> Result<()> {
        self.connection()?.execute(
            "UPDATE project SET transcript = ? WHERE id = 1",
            [transcript],
        )?;
        Ok(())
    }

    pub fn set_reference(&self, source: &Path, transcript: &str) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id, name) = self.import_reference(source)?;
        transaction.execute(
            "UPDATE project SET reference_id = ?, reference_name = ?, transcript = ? WHERE id = 1",
            params![id, name, transcript],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn import_reference(&self, source: &Path) -> Result<(String, String)> {
        let reference = StagedReference::read(source)?;
        self.write_audio(
            &self.audio_path("references", &reference.id)?,
            &reference.audio,
        )?;
        Ok((reference.id, reference.name))
    }

    fn clean_unused_references(&self) -> Result<()> {
        let directory = self.directory.join("references");
        if self.checked_path(&directory).ok().as_ref() != Some(&directory) {
            return Ok(());
        }
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut used = transaction.prepare(
            "SELECT reference_id FROM project WHERE reference_id IS NOT NULL UNION SELECT reference_id FROM jobs",
        )?.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<HashSet<_>>>()?;
        used.extend(
            Studio::load(&transaction)?
                .voices
                .into_iter()
                .map(|voice| voice.reference_id),
        );
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".wav")) {
                if Uuid::parse_str(id).is_ok() && !used.contains(id) && entry.file_type()?.is_file()
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn enqueue(&self, endpoint: &str, gateway_project_id: Option<&str>) -> Result<String> {
        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (text, reference_id, transcript): (String, Option<String>, String) = transaction
            .query_row(
                "SELECT text, reference_id, transcript FROM project WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
        let reference_id = reference_id.ok_or("Choose a reference WAV before generating.")?;
        self.validate_input(&text, &reference_id, &transcript)?;
        let id = insert_job(
            &transaction,
            endpoint,
            gateway_project_id,
            &text,
            &reference_id,
            &transcript,
        )?;
        transaction.commit()?;
        Ok(id)
    }

    pub fn enqueue_blocks(
        &self,
        endpoint: &str,
        gateway: Option<&str>,
        ids: &[String],
        revision: u64,
        clone_settings: Option<&serde_json::Value>,
        speech_tags: bool,
    ) -> Result<Vec<String>> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let studio = Studio::load(&transaction)?;
        if studio.revision != revision {
            return Err("Kịch bản đã thay đổi. Hãy đồng bộ trước khi tạo giọng.".into());
        }
        let mut jobs = Vec::new();
        for block_id in ids {
            let block = studio
                .blocks
                .iter()
                .find(|block| &block.id == block_id)
                .ok_or("Đoạn thoại không còn trong kịch bản.")?;
            if block_has_job(&transaction, block_id)? {
                return Err("Đoạn thoại đã có yêu cầu đang xử lý.".into());
            }
            let voice = studio
                .speaker(block)
                .ok_or("Chọn nhân vật cho đoạn thoại.")?;
            if !speech_tags && has_speech_controls(&block.text) {
                return Err("API chưa hỗ trợ thẻ nghỉ, tốc độ, nhấn mạnh hoặc đánh vần.".into());
            }
            self.validate_input(&block.text, &voice.reference_id, &voice.transcript)?;
            let id = insert_job(
                &transaction,
                endpoint,
                gateway,
                &block.text,
                &voice.reference_id,
                &voice.transcript,
            )?;
            transaction.execute(
                "INSERT INTO studio_jobs(id, block_id, voice_id, voice_name) VALUES (?, ?, ?, ?)",
                params![id, block_id, voice.id, voice.name],
            )?;
            if let Some(settings) = clone_settings {
                transaction.execute(
                    "INSERT INTO job_clone_settings(id, settings) VALUES (?, ?)",
                    params![id, settings.to_string()],
                )?;
            }
            jobs.push(id);
        }
        transaction.commit()?;
        Ok(jobs)
    }

    pub fn retry_job(&self, id: &str, endpoint: &str, gateway: Option<&str>) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let block_id: String = transaction.query_row(
            "SELECT COALESCE(studio_jobs.block_id, ?4) FROM jobs LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id
             WHERE jobs.id = ?1 AND jobs.endpoint = ?2 AND jobs.gateway_project_id IS ?3
             AND jobs.status IN ('failed', 'cancelled')",
            params![id, endpoint, gateway, LEGACY_BLOCK],
            |row| row.get(0),
        ).map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => "Yêu cầu không thể thử lại bằng kết nối hiện tại.".into(),
            error => Box::<dyn std::error::Error + Send + Sync>::from(error),
        })?;
        if block_has_job(&transaction, &block_id)? {
            return Err("Đoạn thoại đã có yêu cầu đang xử lý.".into());
        }
        let new_id = Uuid::new_v4().to_string();
        transaction.execute(
            "INSERT INTO jobs(id, endpoint, text, reference_id, transcript, created_at, gateway_project_id)
             SELECT ?1, endpoint, text, reference_id, transcript, ?2, gateway_project_id FROM jobs WHERE id = ?3",
            params![new_id, timestamp(), id],
        )?;
        transaction.execute(
            "INSERT INTO studio_jobs(id, block_id, voice_id, voice_name)
             SELECT ?1, block_id, voice_id, voice_name FROM studio_jobs WHERE id = ?2",
            params![new_id, id],
        )?;
        transaction.execute(
            "INSERT INTO job_clone_settings(id, settings)
             SELECT ?1, settings FROM job_clone_settings WHERE id = ?2",
            params![new_id, id],
        )?;
        transaction.execute("UPDATE jobs SET status = 'retried' WHERE id = ?", [id])?;
        transaction.commit()?;
        Ok(())
    }

    fn validate_input(&self, text: &str, reference_id: &str, transcript: &str) -> Result<()> {
        if text.trim().is_empty() || text.chars().count() > 2_000 {
            return Err("Enter a script with 1 to 2,000 characters.".into());
        }
        if transcript.trim().is_empty() || transcript.chars().count() > 1_000 {
            return Err("Enter a reference transcript with 1 to 1,000 characters.".into());
        }
        match self.checked_path(&self.audio_path("references", reference_id)?) {
            Ok(path) if path.is_file() => {}
            Ok(_) => return Err("The project reference WAV must be a file.".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err("The project reference WAV is missing. Choose it again.".into());
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub fn pending_jobs(&self) -> Result<Vec<PendingJob>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT jobs.id, remote_id, endpoint, status, text, reference_id, transcript, gateway_project_id, settings
             FROM jobs LEFT JOIN job_clone_settings ON job_clone_settings.id = jobs.id
             WHERE status IN ('pending', 'queued', 'running') ORDER BY jobs.rowid",
        )?;
        let jobs = statement
            .query_map([], |row| {
                Ok(PendingJob {
                    id: row.get(0)?,
                    remote_id: row.get(1)?,
                    endpoint: row.get(2)?,
                    status: row.get(3)?,
                    text: row.get(4)?,
                    reference_id: row.get(5)?,
                    transcript: row.get(6)?,
                    gateway_project_id: row.get(7)?,
                    clone_settings: row
                        .get::<_, Option<String>>(8)?
                        .map(|json| {
                            serde_json::from_str(&json).map_err(|error| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    8,
                                    rusqlite::types::Type::Text,
                                    Box::new(error),
                                )
                            })
                        })
                        .transpose()?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(jobs)
    }

    pub fn reference_bytes(&self, job: &PendingJob) -> Result<Vec<u8>> {
        self.play_reference(&job.reference_id)
    }

    pub fn play_reference(&self, id: &str) -> Result<Vec<u8>> {
        let path = self.checked_path(&self.audio_path("references", id)?)?;
        let audio = read_limited(
            &path,
            MAX_REFERENCE_BYTES,
            "Reference WAV must be 5 MiB or less.",
        )?;
        verify_wav(&audio, Some(MAX_REFERENCE_SECONDS))?;
        Ok(audio)
    }

    pub fn update_job(
        &self,
        id: &str,
        status: &str,
        remote_id: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        self.connection()?.execute(
            "UPDATE jobs SET status = ?, remote_id = COALESCE(?, remote_id), error = ?
            WHERE id = ? AND status IN ('pending', 'queued', 'running')",
            params![status, remote_id, error, id],
        )?;
        Ok(())
    }

    pub fn abandon_jobs(&self, id: Option<&str>) -> Result<()> {
        let changed = self.connection()?.execute(
            "UPDATE jobs SET status = 'cancelled', error = 'Đã dừng theo dõi trên máy này.'
             WHERE (?1 IS NULL OR id = ?1) AND status IN ('pending', 'queued', 'running')",
            [id],
        )?;
        if changed == 0 && id.is_some() {
            return Err("Yêu cầu đã kết thúc hoặc không còn trong dự án.".into());
        }
        Ok(())
    }

    pub fn job_is_active(&self, id: &str) -> Result<bool> {
        Ok(self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE id = ? AND status IN ('pending', 'queued', 'running'))",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn clear_finished_jobs(&self) -> Result<()> {
        self.connection()?.execute(
            "UPDATE jobs SET status = 'dismissed', error = NULL WHERE status IN ('failed', 'cancelled')",
            [],
        )?;
        Ok(())
    }

    pub fn recover_result(&self, id: &str) -> Result<bool> {
        let Some(text) = self.recording_text(id)? else {
            return Ok(false);
        };
        let Some(duration) = self.written_duration(id, &text, None)? else {
            return Ok(false);
        };
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        publish_result(&transaction, id, duration)?;
        transaction.commit()?;
        Ok(true)
    }

    fn written_duration(&self, id: &str, text: &str, number: Option<usize>) -> Result<Option<u64>> {
        let path = match self.recording_path(id, text, number) {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let audio = read_limited(&path, MAX_RESULT_BYTES, "Generated WAV is too large.")?;
        Ok(Some(verify_wav(&audio, None)?))
    }

    pub fn save_result(&self, id: &str, audio: &[u8]) -> Result<()> {
        let duration = verify_wav(audio, None)?;
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (status, text, block): (String, String, String) = transaction.query_row(
            "SELECT status, text, COALESCE(studio_jobs.block_id, ?2) FROM jobs
             LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id WHERE jobs.id = ?1",
            params![id, LEGACY_BLOCK],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        if !matches!(status.as_str(), "pending" | "queued" | "running") {
            return Ok(());
        }
        let number = block_number(&Studio::load(&transaction)?, &block);
        let result_duration = match self.written_duration(id, &text, number)? {
            Some(existing) => existing,
            None => {
                self.write_audio(
                    &self
                        .directory
                        .join("versions")
                        .join(recording_name(id, &text, number)),
                    audio,
                )?;
                duration
            }
        };
        publish_result(&transaction, id, result_duration)?;
        transaction.commit()?;
        Ok(())
    }

    pub fn play_version(&self, id: &str) -> Result<Vec<u8>> {
        let path = self.version_file(id)?;
        read_limited(&path, MAX_RESULT_BYTES, "Generated WAV is too large.")
    }

    pub fn export_audio(&self, ids: &[String], destination: &Path) -> Result<()> {
        if ids.is_empty() {
            return Err("Chưa có bản thu để xuất.".into());
        }
        let studio = Studio::load(&self.connection()?)?;
        crate::audio::export_wav(
            destination,
            ids.iter()
                .map(|id| Ok((self.version_file(id)?, studio.audio_edits.get(id).copied()))),
        )
    }

    pub fn version_file(&self, id: &str) -> Result<PathBuf> {
        let connection = self.connection()?;
        let (text, block): (String, String) = connection.query_row(
            "SELECT jobs.text, COALESCE(studio_jobs.block_id, ?2) FROM versions JOIN jobs ON jobs.id = versions.id
             LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id WHERE versions.id = ?1",
            params![id, LEGACY_BLOCK],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?.ok_or("Bản thu không còn trong dự án.")?;
        Ok(self.recording_path(id, &text, block_number(&Studio::load(&connection)?, &block))?)
    }

    fn recording_text(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .connection()?
            .query_row("SELECT text FROM jobs WHERE id = ?", [id], |row| row.get(0))
            .optional()?)
    }

    fn recording_path(&self, id: &str, text: &str, number: Option<usize>) -> io::Result<PathBuf> {
        let legacy = self
            .audio_path("versions", id)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid WAV ID."))?;
        let named = legacy.with_file_name(recording_name(id, text, number));
        match self.checked_path(&named) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let directory = match self.checked_path(&self.directory.join("versions")) {
                    Ok(directory) => directory,
                    Err(refused) if refused.kind() == io::ErrorKind::PermissionDenied => {
                        return Err(error)
                    }
                    Err(other) => return Err(other),
                };
                match recording_files(&directory, id)?.into_iter().next() {
                    Some(path) => self.checked_path(&path),
                    None => Err(error),
                }
            }
            result => result,
        }
    }

    fn name_existing_recordings(&self) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let studio = Studio::load(&transaction)?;
        let mut query = transaction.prepare(
            "SELECT versions.id, jobs.text, COALESCE(studio_jobs.block_id, ?)
             FROM versions JOIN jobs ON jobs.id = versions.id LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id",
        )?;
        let directory = self.directory.join("versions");
        if self.checked_path(&directory).ok().as_ref() != Some(&directory) {
            return Ok(());
        }
        for row in query.query_map([LEGACY_BLOCK], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })? {
            let (id, text, block) = row?;
            let number = block_number(&studio, &block);
            let target = directory.join(recording_name(&id, &text, number));
            if let Ok(source) = self.recording_path(&id, &text, number) {
                if source != target
                    && source.parent() == Some(directory.as_path())
                    && fs::hard_link(&source, &target).is_ok()
                {
                    let _ = fs::remove_file(&source);
                }
            }
        }
        Ok(())
    }

    fn audio_path(&self, folder: &str, id: &str) -> Result<PathBuf> {
        let id = Uuid::parse_str(id).map_err(|_| "Invalid audio ID.")?;
        Ok(self.directory.join(folder).join(format!("{id}.wav")))
    }

    fn write_audio(&self, target: &Path, audio: &[u8]) -> Result<()> {
        let directory = target.parent().ok_or("Invalid audio path.")?;
        let file_name = target.file_name().ok_or("Invalid audio path.")?;
        self.checked_path(&self.directory)?;
        if let Err(error) = fs::create_dir(directory) {
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
        }
        let directory = self.checked_path(directory)?;
        let target = directory.join(file_name);
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(audio)?;
        temporary.as_file().sync_all()?;
        match temporary.persist_noclobber(&target) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                self.checked_path(&target)?;
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }
}

fn block_number(studio: &Studio, block_id: &str) -> Option<usize> {
    studio
        .blocks
        .iter()
        .position(|block| block.id == block_id)
        .map(|index| index + 1)
}

fn recording_files(directory: &Path, id: &str) -> io::Result<Vec<PathBuf>> {
    let legacy = format!("{id}.wav");
    let suffix = format!(" - {id}.wav");
    let mut matches = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == legacy || (name.starts_with("Đoạn ") && name.ends_with(&suffix)) {
            matches.push(entry.path());
        }
    }
    matches.sort();
    Ok(matches)
}

fn recording_name(id: &str, text: &str, number: Option<usize>) -> String {
    let safe: String = text
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let excerpt: String = safe
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(48)
        .collect();
    let excerpt = excerpt.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let title = if excerpt.is_empty() {
        "Bản thu"
    } else {
        excerpt
    };
    let label = number.map_or_else(|| "Đoạn".to_owned(), |number| format!("Đoạn {number}"));
    format!("{label} - {title} - {id}.wav")
}

fn mark_recording_deleted(transaction: &Transaction<'_>, id: &str) -> Result<()> {
    Uuid::parse_str(id)?;
    transaction.execute("INSERT OR IGNORE INTO deleted_wavs(id) VALUES (?)", [id])?;
    transaction.execute("DELETE FROM versions WHERE id = ?", [id])?;
    transaction.execute("DELETE FROM job_clone_settings WHERE id = ?", [id])?;
    transaction.execute("DELETE FROM studio_jobs WHERE id = ?", [id])?;
    transaction.execute("DELETE FROM jobs WHERE id = ?", [id])?;
    Ok(())
}

fn has_speech_controls(text: &str) -> bool {
    text.split('[')
        .skip(1)
        .filter_map(|suffix| suffix.split_once(']').map(|(tag, _)| tag))
        .any(|tag| {
            let name = tag.trim_start_matches('/').to_ascii_lowercase();
            name.split_whitespace().next() == Some("pause")
                || matches!(name.as_str(), "slow" | "fast" | "emphasis" | "spell")
        })
}

fn publish_result(transaction: &Transaction<'_>, id: &str, duration: u64) -> Result<()> {
    transaction.execute(
        "INSERT INTO versions(id, created_at, duration_ms)
         SELECT id, ?2, ?3 FROM jobs WHERE id = ?1 AND status IN ('pending', 'queued', 'running')
         ON CONFLICT(id) DO NOTHING",
        params![id, timestamp(), i64::try_from(duration)?],
    )?;
    transaction.execute(
        "UPDATE jobs SET status = 'succeeded', error = NULL
         WHERE id = ? AND status IN ('pending', 'queued', 'running')",
        [id],
    )?;
    Ok(())
}

fn block_has_job(transaction: &Transaction<'_>, block: &str) -> Result<bool> {
    Ok(transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM jobs LEFT JOIN studio_jobs ON studio_jobs.id = jobs.id
         WHERE COALESCE(studio_jobs.block_id, ?2) = ?1 AND jobs.status IN ('pending', 'queued', 'running'))",
        params![block, LEGACY_BLOCK],
        |row| row.get(0),
    )?)
}

fn insert_job(
    transaction: &Transaction<'_>,
    endpoint: &str,
    gateway: Option<&str>,
    text: &str,
    reference: &str,
    transcript: &str,
) -> Result<String> {
    let id = Uuid::new_v4().to_string();
    transaction.execute(
        "INSERT INTO jobs(id, endpoint, text, reference_id, transcript, created_at, gateway_project_id)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![id, endpoint, text, reference, transcript, timestamp(), gateway],
    )?;
    Ok(id)
}

fn read_limited(path: &Path, limit: usize, message: &str) -> Result<Vec<u8>> {
    let mut audio = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut audio)?;
    if audio.len() > limit {
        return Err(message.to_owned().into());
    }
    Ok(audio)
}

fn duration_ms(frames: u32, rate: u32) -> u64 {
    if rate == 0 {
        0
    } else {
        (u64::from(frames) * 1000).div_ceil(u64::from(rate))
    }
}

fn verify_wav(audio: &[u8], max_seconds: Option<u32>) -> Result<u64> {
    let invalid = if max_seconds.is_some() {
        "Choose a complete integer PCM WAV file."
    } else {
        "The generated PCM WAV is incomplete or invalid."
    };
    let mut reader = hound::WavReader::new(Cursor::new(audio)).map_err(|_| invalid)?;
    let spec = reader.spec();
    let duration = reader.duration();
    if spec.sample_format != hound::SampleFormat::Int || duration == 0 || spec.sample_rate == 0 {
        return Err(invalid.into());
    }
    if max_seconds.is_some_and(|seconds| {
        u64::from(duration) > u64::from(spec.sample_rate) * u64::from(seconds)
    }) {
        return Err("Reference WAV must be 15 seconds or less.".into());
    }
    for sample in reader.samples::<i32>() {
        sample.map_err(|_| invalid)?;
    }
    Ok(duration_ms(duration, spec.sample_rate))
}
