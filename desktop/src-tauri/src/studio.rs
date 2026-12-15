use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, Transaction};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Result;

pub const LEGACY_BLOCK: &str = "8fb0337c-5a3e-4fe4-a54d-2665f1252d03";
pub const LEGACY_VOICE: &str = "f123fb3e-5d64-49f2-8bc8-7a07caddc426";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Studio {
    pub revision: u64,
    pub voices: Vec<Voice>,
    pub default_voice_id: Option<String>,
    pub blocks: Vec<Block>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub audio_edits: HashMap<String, crate::audio::AudioEdit>,
    // Round-trip timelines saved by the previous editor.
    #[serde(default)]
    pub timeline: serde_json::Value,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    pub id: String,
    pub name: String,
    pub reference_id: String,
    pub reference_name: String,
    pub transcript: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    pub id: String,
    pub text: String,
    pub voice_id: Option<String>,
    pub active_version_id: Option<String>,
    pub pause_ms: u64,
}

pub fn migrate(transaction: &Transaction<'_>) -> Result<()> {
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS studio_state (
            id INTEGER PRIMARY KEY CHECK(id = 1), revision INTEGER NOT NULL, document TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS studio_jobs (
            id TEXT PRIMARY KEY REFERENCES jobs(id),
            block_id TEXT NOT NULL, voice_id TEXT NOT NULL, voice_name TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS job_clone_settings (
            id TEXT PRIMARY KEY REFERENCES jobs(id), settings TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS deleted_wavs (id TEXT PRIMARY KEY);
        CREATE INDEX IF NOT EXISTS studio_jobs_block ON studio_jobs(block_id);",
    )?;
    let has_duration: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('versions') WHERE name = 'duration_ms')",
        [],
        |row| row.get(0),
    )?;
    if !has_duration {
        transaction.execute_batch("ALTER TABLE versions ADD COLUMN duration_ms INTEGER")?;
    }
    if transaction.query_row("SELECT EXISTS(SELECT 1 FROM studio_state)", [], |row| {
        row.get(0)
    })? {
        return Ok(());
    }
    let (text, reference, reference_name, transcript): (
        String,
        Option<String>,
        Option<String>,
        String,
    ) = transaction.query_row(
        "SELECT text, reference_id, reference_name, transcript FROM project WHERE id = 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let voices: Vec<Voice> = reference
        .into_iter()
        .map(|reference_id| Voice {
            id: LEGACY_VOICE.to_owned(),
            name: "Giọng mẫu".to_owned(),
            reference_id,
            reference_name: reference_name
                .clone()
                .unwrap_or_else(|| "Mẫu WAV".to_owned()),
            transcript: transcript.clone(),
        })
        .collect();
    let studio = Studio {
        revision: 0,
        audio_edits: HashMap::new(),
        default_voice_id: voices.first().map(|voice| voice.id.clone()),
        voices,
        blocks: vec![Block {
            id: LEGACY_BLOCK.to_owned(),
            text,
            voice_id: None,
            active_version_id: None,
            pause_ms: 0,
        }],
        timeline: serde_json::json!({"tracks": [], "clips": []}),
    };
    transaction.execute(
        "INSERT INTO studio_state(id, revision, document) VALUES (1, 0, ?)",
        [serde_json::to_string(&studio)?],
    )?;
    Ok(())
}

impl Studio {
    pub fn load(connection: &Connection) -> Result<Self> {
        let (revision, document): (i64, String) = connection.query_row(
            "SELECT revision, document FROM studio_state WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut studio: Self = serde_json::from_str(&document)?;
        studio.revision = u64::try_from(revision)?;
        Ok(studio)
    }

    pub fn speaker(&self, block: &Block) -> Option<&Voice> {
        let id = block.voice_id.as_ref().or(self.default_voice_id.as_ref())?;
        self.voices.iter().find(|voice| &voice.id == id)
    }

    pub fn save(&self, transaction: &Transaction<'_>) -> Result<()> {
        for (id, edit) in &self.audio_edits {
            Uuid::parse_str(id)?;
            edit.validate()?;
        }
        let voices = unique_ids(self.voices.iter().map(|voice| voice.id.as_str()))?;
        unique_ids(self.blocks.iter().map(|block| block.id.as_str()))?;
        if self
            .default_voice_id
            .as_deref()
            .is_some_and(|id| !voices.contains(id))
        {
            return Err("Giọng mặc định không có trong dự án.".into());
        }
        for voice in &self.voices {
            Uuid::parse_str(&voice.reference_id)?;
            if voice.name.trim().is_empty()
                || voice.name.chars().count() > 80
                || voice.transcript.chars().count() > 1_000
            {
                return Err("Kiểm tra tên nhân vật và lời thoại mẫu.".into());
            }
        }
        for block in &self.blocks {
            if block
                .voice_id
                .as_deref()
                .is_some_and(|id| !voices.contains(id))
            {
                return Err("Chọn nhân vật trong dự án cho đoạn thoại.".into());
            }
            if let Some(version) = &block.active_version_id {
                version_for_block(transaction, version, &block.id)?;
            }
        }
        let changed = transaction.execute(
            "UPDATE studio_state SET revision = revision + 1, document = ? WHERE id = 1 AND revision = ?",
            params![serde_json::to_string(self)?, i64::try_from(self.revision)?],
        )?;
        if changed == 0 {
            return Err(
                "Dự án đã được thay đổi ở cửa sổ khác. Giữ bản nháp và mở lại dự án để đồng bộ."
                    .into(),
            );
        }
        Ok(())
    }
}

fn unique_ids<'a>(ids: impl Iterator<Item = &'a str>) -> Result<HashSet<&'a str>> {
    let mut seen = HashSet::new();
    for id in ids {
        Uuid::parse_str(id)?;
        if !seen.insert(id) {
            return Err("Trùng ID trong dự án.".into());
        }
    }
    Ok(seen)
}

fn version_for_block(connection: &Connection, version: &str, block: &str) -> Result<()> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM versions LEFT JOIN studio_jobs ON studio_jobs.id = versions.id
         WHERE versions.id = ?1 AND COALESCE(studio_jobs.block_id, ?3) = ?2)",
        params![version, block, LEGACY_BLOCK],
        |row| row.get(0),
    )?;
    if !exists {
        return Err("Bản thu không thuộc đoạn thoại này.".into());
    }
    Ok(())
}
