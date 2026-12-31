use anyhow::{anyhow, Result};
use chrono::{DateTime, Local, Utc};
use log::{debug, error, info, warn};
use rusqlite::{params, Connection, OptionalExtension};
use rusqlite_migration::{MigrationDefinitionError, Migrations, M};
use serde::{Deserialize, Serialize};
use specta::Type;
use std::fs;
use std::path::PathBuf;
use tauri::AppHandle;
use tauri_specta::Event;

use crate::language_detection::{LanguageDecision, LanguageSource};

/// Database migrations for transcription history.
/// Each migration is applied in order. The library tracks which migrations
/// have been applied using SQLite's user_version pragma.
///
/// Note: For users upgrading from tauri-plugin-sql, migrate_from_tauri_plugin_sql()
/// converts the old _sqlx_migrations table tracking to the user_version pragma,
/// ensuring migrations don't re-run on existing databases.
static MIGRATIONS: &[M] = &[
    M::up(
        "CREATE TABLE IF NOT EXISTS transcription_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            file_name TEXT NOT NULL,
            timestamp INTEGER NOT NULL,
            saved BOOLEAN NOT NULL DEFAULT 0,
            title TEXT NOT NULL,
            transcription_text TEXT NOT NULL
        );",
    ),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_processed_text TEXT;"),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_process_prompt TEXT;"),
    M::up("ALTER TABLE transcription_history ADD COLUMN post_process_requested BOOLEAN NOT NULL DEFAULT 0;"),
];

/// Nullable columns added outside [`MIGRATIONS`]; see
/// [`HistoryManager::apply_migrations`].
const ADDED_COLUMNS: &[(&str, &str)] = &[
    ("source_name", "TEXT"),
    ("language", "TEXT"),
    ("language_source", "TEXT"),
    ("engine_host", "TEXT"),
    ("engine_model", "TEXT"),
    ("latency_ms", "INTEGER"),
    ("issue", "TEXT"),
    ("issue_note", "TEXT"),
    ("expected_text", "TEXT"),
    ("post_process_provider", "TEXT"),
    ("post_process_model", "TEXT"),
    ("post_process_ms", "INTEGER"),
];

/// Every column a [`HistoryEntry`] is read from.
const ENTRY_COLUMNS: &str = "id, file_name, timestamp, saved, title, transcription_text, \
    post_processed_text, post_process_prompt, post_process_requested, source_name, language, \
    language_source, engine_host, engine_model, latency_ms, issue, issue_note, expected_text, \
    post_process_provider, post_process_model, post_process_ms";

/// What the user marked wrong with a transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HistoryIssue {
    /// No text came out, or the user had to transcribe it again.
    Failed,
    /// Text came out, but not what was said.
    Inaccurate,
}

impl HistoryIssue {
    /// How it is stored in history.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Inaccurate => "inaccurate",
        }
    }

    /// Reads [`as_str`](Self::as_str); `None` for anything else.
    pub fn parse(value: &str) -> Option<Self> {
        [Self::Failed, Self::Inaccurate]
            .into_iter()
            .find(|issue| issue.as_str() == value)
    }
}

/// Retention never deletes an entry the user saved or flagged, nor a file.
const KEPT_BY_RETENTION: &str = "saved = 1 OR source_name IS NOT NULL OR issue IS NOT NULL";

/// What transcribed a dictation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscribedBy {
    /// The transcription server's host; `None` for a local model.
    pub host: Option<String>,
    /// The server's model, or the local model's name.
    pub model: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PaginatedHistory {
    pub entries: Vec<HistoryEntry>,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(tag = "action")]
pub enum HistoryUpdatePayload {
    #[serde(rename = "added")]
    Added { entry: HistoryEntry },
    #[serde(rename = "updated")]
    Updated { entry: HistoryEntry },
    #[serde(rename = "deleted")]
    Deleted { id: i64 },
    #[serde(rename = "toggled")]
    Toggled { id: i64 },
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct HistoryEntry {
    pub id: i64,
    pub file_name: String,
    pub timestamp: i64,
    pub saved: bool,
    pub title: String,
    pub transcription_text: String,
    pub post_processed_text: Option<String>,
    pub post_process_prompt: Option<String>,
    pub post_process_requested: bool,
    /// The name of the file this entry was transcribed from; `None` for a
    /// dictation.
    pub source_name: Option<String>,
    /// The language it was transcribed in, when known.
    pub language: Option<String>,
    /// How that language was chosen; `None` before it was recorded.
    pub language_source: Option<LanguageSource>,
    /// The transcription server's host; `None` for a local model, a file, or
    /// before it was recorded.
    pub engine_host: Option<String>,
    /// The server's model or the local model's name; `None` when unknown.
    pub engine_model: Option<String>,
    /// Milliseconds from releasing the dictation key to the paste finishing;
    /// `None` unless the original dictation's paste succeeded.
    pub latency_ms: Option<i64>,
    /// What the user marked wrong with it; `None` when unflagged.
    pub issue: Option<HistoryIssue>,
    /// The user's note on the issue.
    pub issue_note: Option<String>,
    /// What the user says was actually spoken.
    pub expected_text: Option<String>,
    /// The post-processing provider's id; `None` unless post-processing
    /// produced `post_processed_text` after this was recorded.
    pub post_process_provider: Option<String>,
    /// The post-processing model; set alongside `post_process_provider`.
    pub post_process_model: Option<String>,
    /// Milliseconds post-processing took, including a failed or timed-out
    /// attempt; `None` when it didn't run or before it was recorded.
    pub post_process_ms: Option<i64>,
}

/// What post-processing a transcription produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PostProcessRecord {
    pub text: Option<String>,
    pub prompt: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub duration_ms: Option<i64>,
}

pub struct HistoryManager {
    app_handle: AppHandle,
    recordings_dir: PathBuf,
    db_path: PathBuf,
}

/// What transcribed an entry, as its two columns.
fn split_engine(transcribed_by: Option<TranscribedBy>) -> (Option<String>, Option<String>) {
    match transcribed_by {
        Some(by) => (by.host, Some(by.model)),
        None => (None, None),
    }
}

/// A transcription's language as its two columns.
fn split_language(language: Option<LanguageDecision>) -> (Option<String>, Option<LanguageSource>) {
    match language {
        Some(decision) => (decision.language, Some(decision.source)),
        None => (None, None),
    }
}

impl HistoryManager {
    pub fn new(app_handle: &AppHandle) -> Result<Self> {
        // Create recordings directory in app data dir
        let app_data_dir = crate::portable::app_data_dir(app_handle)?;
        let recordings_dir = app_data_dir.join("recordings");
        let db_path = app_data_dir.join("history.db");

        // Ensure recordings directory exists
        if !recordings_dir.exists() {
            fs::create_dir_all(&recordings_dir)?;
            debug!("Created recordings directory: {:?}", recordings_dir);
        }

        let manager = Self {
            app_handle: app_handle.clone(),
            recordings_dir,
            db_path,
        };

        // Initialize database and run migrations synchronously
        manager.init_database()?;

        Ok(manager)
    }

    fn init_database(&self) -> Result<()> {
        info!("Initializing database at {:?}", self.db_path);

        let mut conn = Connection::open(&self.db_path)?;

        // Handle migration from tauri-plugin-sql to rusqlite_migration
        // tauri-plugin-sql used _sqlx_migrations table, rusqlite_migration uses user_version pragma
        self.migrate_from_tauri_plugin_sql(&conn)?;

        // Validate migrations in debug builds
        #[cfg(debug_assertions)]
        Migrations::new(MIGRATIONS.to_vec())
            .validate()
            .expect("Invalid migrations");

        // Get current version before migration
        let version_before: i32 =
            conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        debug!("Database version before migration: {}", version_before);

        Self::apply_migrations(&mut conn)?;

        // Get version after migration
        let version_after: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;

        if version_after > version_before {
            info!(
                "Database migrated from version {} to {}",
                version_before, version_after
            );
        } else {
            debug!("Database already at latest version {}", version_after);
        }

        Ok(())
    }

    /// Bring the schema up to date. A newer Handy's database opens as is:
    /// migrations only add columns, and every query names its columns.
    fn apply_migrations(conn: &mut Connection) -> Result<()> {
        match Migrations::new(MIGRATIONS.to_vec()).to_latest(conn) {
            Err(rusqlite_migration::Error::MigrationDefinition(
                MigrationDefinitionError::DatabaseTooFarAhead,
            )) => {
                warn!("history.db is from a newer version of Handy; opening it without migrating")
            }
            other => other?,
        }

        // Not a migration: a higher user_version makes released builds refuse
        // the database, while an extra nullable column is invisible to them.
        for (column, sql_type) in ADDED_COLUMNS {
            if !Self::has_column(conn, column)? {
                conn.execute(
                    &format!("ALTER TABLE transcription_history ADD COLUMN {column} {sql_type}"),
                    [],
                )?;
                info!("Added the {column} column to transcription history");
            }
        }

        Ok(())
    }

    fn has_column(conn: &Connection, name: &str) -> Result<bool> {
        Ok(conn.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('transcription_history') WHERE name = ?1",
            [name],
            |row| row.get(0),
        )?)
    }

    /// Migrate from tauri-plugin-sql's migration tracking to rusqlite_migration's.
    /// tauri-plugin-sql used a _sqlx_migrations table, while rusqlite_migration uses
    /// SQLite's user_version pragma. This function checks if the old system was in use
    /// and sets the user_version accordingly so migrations don't re-run.
    fn migrate_from_tauri_plugin_sql(&self, conn: &Connection) -> Result<()> {
        // Check if the old _sqlx_migrations table exists
        let has_sqlx_migrations: bool = conn
            .query_row(
                "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='_sqlx_migrations'",
                [],
                |row| row.get(0),
            )
            .unwrap_or(false);

        if !has_sqlx_migrations {
            return Ok(());
        }

        // Check current user_version
        let current_version: i32 =
            conn.pragma_query_value(None, "user_version", |row| row.get(0))?;

        if current_version > 0 {
            // Already migrated to rusqlite_migration system
            return Ok(());
        }

        // Get the highest version from the old migrations table
        let old_version: i32 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM _sqlx_migrations WHERE success = 1",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);

        if old_version > 0 {
            info!(
                "Migrating from tauri-plugin-sql (version {}) to rusqlite_migration",
                old_version
            );

            // Set user_version to match the old migration state
            conn.pragma_update(None, "user_version", old_version)?;

            // Optionally drop the old migrations table (keeping it doesn't hurt)
            // conn.execute("DROP TABLE IF EXISTS _sqlx_migrations", [])?;

            info!(
                "Migration tracking converted: user_version set to {}",
                old_version
            );
        }

        Ok(())
    }

    fn get_connection(&self) -> Result<Connection> {
        Ok(Connection::open(&self.db_path)?)
    }

    fn map_history_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
        Ok(HistoryEntry {
            id: row.get("id")?,
            file_name: row.get("file_name")?,
            timestamp: row.get("timestamp")?,
            saved: row.get("saved")?,
            title: row.get("title")?,
            transcription_text: row.get("transcription_text")?,
            post_processed_text: row.get("post_processed_text")?,
            post_process_prompt: row.get("post_process_prompt")?,
            post_process_requested: row.get("post_process_requested")?,
            source_name: row.get("source_name")?,
            language: row.get("language")?,
            language_source: row
                .get::<_, Option<String>>("language_source")?
                .as_deref()
                .and_then(LanguageSource::parse),
            engine_host: row.get("engine_host")?,
            engine_model: row.get("engine_model")?,
            latency_ms: row.get("latency_ms")?,
            issue: row
                .get::<_, Option<String>>("issue")?
                .as_deref()
                .and_then(HistoryIssue::parse),
            issue_note: row.get("issue_note")?,
            expected_text: row.get("expected_text")?,
            post_process_provider: row.get("post_process_provider")?,
            post_process_model: row.get("post_process_model")?,
            post_process_ms: row.get("post_process_ms")?,
        })
    }

    pub fn recordings_dir(&self) -> &std::path::Path {
        &self.recordings_dir
    }

    /// Save a new history entry to the database.
    /// The WAV file should already have been written to the recordings directory.
    pub fn save_entry(
        &self,
        file_name: String,
        transcription_text: String,
        post_process_requested: bool,
        post_process: PostProcessRecord,
        language: Option<LanguageDecision>,
        transcribed_by: Option<TranscribedBy>,
    ) -> Result<HistoryEntry> {
        let (language, language_source) = split_language(language);
        let (engine_host, engine_model) = split_engine(transcribed_by);
        let entry = self.insert_entry(HistoryEntry {
            id: 0,
            file_name,
            timestamp: Utc::now().timestamp(),
            saved: false,
            title: String::new(),
            transcription_text,
            post_processed_text: post_process.text,
            post_process_prompt: post_process.prompt,
            post_process_requested,
            post_process_provider: post_process.provider,
            post_process_model: post_process.model,
            post_process_ms: post_process.duration_ms,
            source_name: None,
            language,
            language_source,
            engine_host,
            engine_model,
            latency_ms: None,
            issue: None,
            issue_note: None,
            expected_text: None,
        })?;

        self.cleanup_old_entries()?;

        Ok(entry)
    }

    /// Save the entry for a file whose audio is already at `file_name`.
    /// Retention never removes it (only deleting it does); never
    /// post-processed.
    pub fn save_file_entry(&self, file_name: String, source_name: String) -> Result<HistoryEntry> {
        self.insert_entry(HistoryEntry {
            id: 0,
            file_name,
            timestamp: Utc::now().timestamp(),
            saved: false,
            title: String::new(),
            transcription_text: String::new(),
            post_processed_text: None,
            post_process_prompt: None,
            post_process_requested: false,
            post_process_provider: None,
            post_process_model: None,
            post_process_ms: None,
            source_name: Some(source_name),
            language: None,
            language_source: None,
            engine_host: None,
            engine_model: None,
            latency_ms: None,
            issue: None,
            issue_note: None,
            expected_text: None,
        })
    }

    /// Insert `entry`, filling in its id and title, and announce it.
    fn insert_entry(&self, mut entry: HistoryEntry) -> Result<HistoryEntry> {
        entry.title = self.format_timestamp_title(entry.timestamp);

        let conn = self.get_connection()?;
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested,
                source_name,
                language,
                language_source,
                engine_host,
                engine_model,
                latency_ms,
                post_process_provider,
                post_process_model,
                post_process_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                &entry.file_name,
                entry.timestamp,
                entry.saved,
                &entry.title,
                &entry.transcription_text,
                &entry.post_processed_text,
                &entry.post_process_prompt,
                entry.post_process_requested,
                &entry.source_name,
                &entry.language,
                entry.language_source.map(LanguageSource::as_str),
                &entry.engine_host,
                &entry.engine_model,
                entry.latency_ms,
                &entry.post_process_provider,
                &entry.post_process_model,
                entry.post_process_ms,
            ],
        )?;
        entry.id = conn.last_insert_rowid();

        debug!("Saved history entry with id {}", entry.id);

        // Emit typed event for real-time frontend updates
        if let Err(e) = (HistoryUpdatePayload::Added {
            entry: entry.clone(),
        })
        .emit(&self.app_handle)
        {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(entry)
    }

    /// Update an existing history entry with new transcription results (used by retry).
    pub fn update_transcription(
        &self,
        id: i64,
        transcription_text: String,
        post_process: PostProcessRecord,
        language: Option<LanguageDecision>,
        transcribed_by: Option<TranscribedBy>,
    ) -> Result<HistoryEntry> {
        let conn = self.get_connection()?;
        Self::update_transcription_with_conn(
            &conn,
            id,
            transcription_text,
            post_process,
            language,
            transcribed_by,
        )?;
        debug!("Updated transcription for history entry {}", id);
        self.announce_updated(&conn, id)
    }

    /// A retranscription replaces the engine and post-process fields with the new run's.
    fn update_transcription_with_conn(
        conn: &Connection,
        id: i64,
        transcription_text: String,
        post_process: PostProcessRecord,
        language: Option<LanguageDecision>,
        transcribed_by: Option<TranscribedBy>,
    ) -> Result<()> {
        let (language, language_source) = split_language(language);
        let (engine_host, engine_model) = split_engine(transcribed_by);
        let updated = conn.execute(
            "UPDATE transcription_history
             SET transcription_text = ?1,
                 post_processed_text = ?2,
                 post_process_prompt = ?3,
                 language = ?4,
                 language_source = ?5,
                 engine_host = ?6,
                 engine_model = ?7,
                 latency_ms = NULL,
                 post_process_provider = ?8,
                 post_process_model = ?9,
                 post_process_ms = ?10
             WHERE id = ?11",
            params![
                transcription_text,
                post_process.text,
                post_process.prompt,
                language,
                language_source.map(LanguageSource::as_str),
                engine_host,
                engine_model,
                post_process.provider,
                post_process.model,
                post_process.duration_ms,
                id
            ],
        )?;

        if updated == 0 {
            return Err(anyhow!("History entry {} not found", id));
        }
        Ok(())
    }

    /// Flag entry `id` with `issue` and the user's notes, or clear the flag
    /// with `None`. Blank notes are stored as `NULL`.
    pub fn set_issue(
        &self,
        id: i64,
        issue: Option<HistoryIssue>,
        note: Option<String>,
        expected_text: Option<String>,
    ) -> Result<HistoryEntry> {
        let conn = self.get_connection()?;
        Self::set_issue_with_conn(&conn, id, issue, note, expected_text)?;
        debug!("Set issue {:?} on history entry {}", issue, id);
        self.announce_updated(&conn, id)
    }

    fn set_issue_with_conn(
        conn: &Connection,
        id: i64,
        issue: Option<HistoryIssue>,
        note: Option<String>,
        expected_text: Option<String>,
    ) -> Result<()> {
        let non_blank = |text: Option<String>| {
            text.map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty() && issue.is_some())
        };
        let updated = conn.execute(
            "UPDATE transcription_history SET issue = ?1, issue_note = ?2, expected_text = ?3 WHERE id = ?4",
            params![
                issue.map(HistoryIssue::as_str),
                non_blank(note),
                non_blank(expected_text),
                id
            ],
        )?;
        if updated == 0 {
            return Err(anyhow!("History entry {} not found", id));
        }
        Ok(())
    }

    /// Record how long a dictation took from key release to paste.
    pub fn set_latency(&self, id: i64, latency_ms: i64) -> Result<HistoryEntry> {
        let conn = self.get_connection()?;
        let updated = conn.execute(
            "UPDATE transcription_history SET latency_ms = ?1 WHERE id = ?2",
            params![latency_ms, id],
        )?;
        if updated == 0 {
            return Err(anyhow!("History entry {} not found", id));
        }
        self.announce_updated(&conn, id)
    }

    /// Read back entry `id` and tell the frontend it changed.
    fn announce_updated(&self, conn: &Connection, id: i64) -> Result<HistoryEntry> {
        let entry = conn.query_row(
            &format!("SELECT {ENTRY_COLUMNS} FROM transcription_history WHERE id = ?1"),
            params![id],
            Self::map_history_entry,
        )?;

        if let Err(e) = (HistoryUpdatePayload::Updated {
            entry: entry.clone(),
        })
        .emit(&self.app_handle)
        {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(entry)
    }

    pub fn cleanup_old_entries(&self) -> Result<()> {
        let retention_period = crate::settings::get_recording_retention_period(&self.app_handle);

        match retention_period {
            crate::settings::RecordingRetentionPeriod::Never => {
                // Don't delete anything
                Ok(())
            }
            crate::settings::RecordingRetentionPeriod::PreserveLimit => {
                // Use the old count-based logic with history_limit
                let limit = crate::settings::get_history_limit(&self.app_handle);
                self.cleanup_by_count(limit)
            }
            _ => {
                // Use time-based logic
                self.cleanup_by_time(retention_period)
            }
        }
    }

    fn delete_entries_and_files(&self, entries: &[(i64, String)]) -> Result<usize> {
        if entries.is_empty() {
            return Ok(0);
        }

        let conn = self.get_connection()?;
        let mut deleted_count = 0;

        for (id, file_name) in entries {
            // Delete database entry
            conn.execute(
                "DELETE FROM transcription_history WHERE id = ?1",
                params![id],
            )?;

            // Delete WAV file
            let file_path = self.recordings_dir.join(file_name);
            if file_path.exists() {
                if let Err(e) = fs::remove_file(&file_path) {
                    error!("Failed to delete WAV file {}: {}", file_name, e);
                } else {
                    debug!("Deleted old WAV file: {}", file_name);
                    deleted_count += 1;
                }
            }
        }

        Ok(deleted_count)
    }

    fn cleanup_by_count(&self, limit: usize) -> Result<()> {
        let conn = self.get_connection()?;

        // Entries retention may delete, newest first. The kept ones don't
        // count toward the limit.
        let mut stmt = conn.prepare(&format!(
            "SELECT id, file_name FROM transcription_history WHERE NOT ({KEPT_BY_RETENTION}) ORDER BY timestamp DESC"
        ))?;

        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>("id")?, row.get::<_, String>("file_name")?))
        })?;

        let mut entries: Vec<(i64, String)> = Vec::new();
        for row in rows {
            entries.push(row?);
        }

        if entries.len() > limit {
            let entries_to_delete = &entries[limit..];
            let deleted_count = self.delete_entries_and_files(entries_to_delete)?;

            if deleted_count > 0 {
                debug!("Cleaned up {} old history entries by count", deleted_count);
            }
        }

        Ok(())
    }

    fn cleanup_by_time(
        &self,
        retention_period: crate::settings::RecordingRetentionPeriod,
    ) -> Result<()> {
        let conn = self.get_connection()?;

        // Calculate cutoff timestamp (current time minus retention period)
        let now = Utc::now().timestamp();
        let cutoff_timestamp = match retention_period {
            crate::settings::RecordingRetentionPeriod::Days3 => now - (3 * 24 * 60 * 60), // 3 days in seconds
            crate::settings::RecordingRetentionPeriod::Weeks2 => now - (2 * 7 * 24 * 60 * 60), // 2 weeks in seconds
            crate::settings::RecordingRetentionPeriod::Months3 => now - (3 * 30 * 24 * 60 * 60), // 3 months in seconds (approximate)
            _ => unreachable!("Should not reach here"),
        };

        let mut stmt = conn.prepare(&format!(
            "SELECT id, file_name FROM transcription_history WHERE NOT ({KEPT_BY_RETENTION}) AND timestamp < ?1"
        ))?;

        let rows = stmt.query_map(params![cutoff_timestamp], |row| {
            Ok((row.get::<_, i64>("id")?, row.get::<_, String>("file_name")?))
        })?;

        let mut entries_to_delete: Vec<(i64, String)> = Vec::new();
        for row in rows {
            entries_to_delete.push(row?);
        }

        let deleted_count = self.delete_entries_and_files(&entries_to_delete)?;

        if deleted_count > 0 {
            debug!(
                "Cleaned up {} old history entries based on retention period",
                deleted_count
            );
        }

        Ok(())
    }

    pub async fn get_history_entries(
        &self,
        cursor: Option<i64>,
        limit: Option<usize>,
    ) -> Result<PaginatedHistory> {
        let conn = self.get_connection()?;
        let limit = limit.map(|l| l.min(100));

        let mut entries: Vec<HistoryEntry> = match (cursor, limit) {
            (Some(cursor_id), Some(lim)) => {
                let fetch_count = (lim + 1) as i64;
                let mut stmt = conn.prepare(&format!(
                    "SELECT {ENTRY_COLUMNS}
                     FROM transcription_history
                     WHERE id < ?1
                     ORDER BY id DESC
                     LIMIT ?2"
                ))?;
                let result = stmt
                    .query_map(params![cursor_id, fetch_count], Self::map_history_entry)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                result
            }
            (None, Some(lim)) => {
                let fetch_count = (lim + 1) as i64;
                let mut stmt = conn.prepare(&format!(
                    "SELECT {ENTRY_COLUMNS}
                     FROM transcription_history
                     ORDER BY id DESC
                     LIMIT ?1"
                ))?;
                let result = stmt
                    .query_map(params![fetch_count], Self::map_history_entry)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                result
            }
            (_, None) => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {ENTRY_COLUMNS}
                     FROM transcription_history
                     ORDER BY id DESC"
                ))?;
                let result = stmt
                    .query_map([], Self::map_history_entry)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                result
            }
        };

        let has_more = limit.is_some_and(|lim| entries.len() > lim);
        if has_more {
            entries.pop();
        }

        Ok(PaginatedHistory { entries, has_more })
    }

    #[cfg(test)]
    fn get_latest_entry_with_conn(conn: &Connection) -> Result<Option<HistoryEntry>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {ENTRY_COLUMNS}
             FROM transcription_history
             ORDER BY timestamp DESC
             LIMIT 1"
        ))?;

        let entry = stmt.query_row([], Self::map_history_entry).optional()?;
        Ok(entry)
    }

    /// Get the latest dictation with non-empty transcription text. Files are
    /// left out: a long file's transcript is never the "last transcript".
    pub fn get_latest_completed_entry(&self) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        Self::get_latest_completed_entry_with_conn(&conn)
    }

    fn get_latest_completed_entry_with_conn(conn: &Connection) -> Result<Option<HistoryEntry>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {ENTRY_COLUMNS}
             FROM transcription_history
             WHERE transcription_text != '' AND source_name IS NULL
             ORDER BY timestamp DESC
             LIMIT 1"
        ))?;

        let entry = stmt.query_row([], Self::map_history_entry).optional()?;
        Ok(entry)
    }

    pub async fn toggle_saved_status(&self, id: i64) -> Result<()> {
        let conn = self.get_connection()?;

        // Get current saved status
        let current_saved: bool = conn.query_row(
            "SELECT saved FROM transcription_history WHERE id = ?1",
            params![id],
            |row| row.get("saved"),
        )?;

        let new_saved = !current_saved;

        conn.execute(
            "UPDATE transcription_history SET saved = ?1 WHERE id = ?2",
            params![new_saved, id],
        )?;

        debug!("Toggled saved status for entry {}: {}", id, new_saved);

        // Emit history updated event
        if let Err(e) = (HistoryUpdatePayload::Toggled { id }).emit(&self.app_handle) {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(())
    }

    pub fn get_audio_file_path(&self, file_name: &str) -> PathBuf {
        self.recordings_dir.join(file_name)
    }

    pub async fn get_entry_by_id(&self, id: i64) -> Result<Option<HistoryEntry>> {
        let conn = self.get_connection()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ENTRY_COLUMNS}
             FROM transcription_history
             WHERE id = ?1"
        ))?;

        let entry = stmt.query_row([id], Self::map_history_entry).optional()?;

        Ok(entry)
    }

    pub async fn delete_entry(&self, id: i64) -> Result<()> {
        let conn = self.get_connection()?;

        // Get the entry to find the file name
        if let Some(entry) = self.get_entry_by_id(id).await? {
            // Delete the audio file first
            let file_path = self.get_audio_file_path(&entry.file_name);
            if file_path.exists() {
                if let Err(e) = fs::remove_file(&file_path) {
                    error!("Failed to delete audio file {}: {}", entry.file_name, e);
                    // Continue with database deletion even if file deletion fails
                }
            }
        }

        // Delete from database
        conn.execute(
            "DELETE FROM transcription_history WHERE id = ?1",
            params![id],
        )?;

        debug!("Deleted history entry with id: {}", id);

        // Emit history updated event
        if let Err(e) = (HistoryUpdatePayload::Deleted { id }).emit(&self.app_handle) {
            error!("Failed to emit history-updated event: {}", e);
        }

        Ok(())
    }

    fn format_timestamp_title(&self, timestamp: i64) -> String {
        if let Some(utc_datetime) = DateTime::from_timestamp(timestamp, 0) {
            // Convert UTC to local timezone
            let local_datetime = utc_datetime.with_timezone(&Local);
            local_datetime.format("%B %e, %Y - %l:%M%p").to_string()
        } else {
            format!("Recording {}", timestamp)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};

    fn setup_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory db");
        conn.execute_batch(
            "CREATE TABLE transcription_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                file_name TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                saved BOOLEAN NOT NULL DEFAULT 0,
                title TEXT NOT NULL,
                transcription_text TEXT NOT NULL,
                post_processed_text TEXT,
                post_process_prompt TEXT,
                post_process_requested BOOLEAN NOT NULL DEFAULT 0,
                source_name TEXT,
                language TEXT,
                language_source TEXT,
                engine_host TEXT,
                engine_model TEXT,
                latency_ms INTEGER,
                issue TEXT,
                issue_note TEXT,
                expected_text TEXT,
                post_process_provider TEXT,
                post_process_model TEXT,
                post_process_ms INTEGER
            );",
        )
        .expect("create transcription_history table");
        conn
    }

    fn insert_entry(conn: &Connection, timestamp: i64, text: &str, post_processed: Option<&str>) {
        conn.execute(
            "INSERT INTO transcription_history (
                file_name,
                timestamp,
                saved,
                title,
                transcription_text,
                post_processed_text,
                post_process_prompt,
                post_process_requested
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                format!("handy-{}.wav", timestamp),
                timestamp,
                false,
                format!("Recording {}", timestamp),
                text,
                post_processed,
                Option::<String>::None,
                false,
            ],
        )
        .expect("insert history entry");
    }

    fn user_version(conn: &Connection) -> i32 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .expect("read user_version")
    }

    #[test]
    fn migrating_adds_columns_without_raising_the_version() {
        let mut conn = Connection::open_in_memory().expect("open in-memory db");
        HistoryManager::apply_migrations(&mut conn).expect("migrate");
        for (column, _) in ADDED_COLUMNS {
            assert!(HistoryManager::has_column(&conn, column).expect("read table info"));
        }
        assert_eq!(user_version(&conn), MIGRATIONS.len() as i32);

        // Opening it again changes nothing.
        HistoryManager::apply_migrations(&mut conn).expect("migrate again");
        assert_eq!(user_version(&conn), MIGRATIONS.len() as i32);
    }

    #[test]
    fn a_database_from_a_newer_handy_still_opens() {
        let mut conn = Connection::open_in_memory().expect("open in-memory db");
        HistoryManager::apply_migrations(&mut conn).expect("migrate");
        conn.execute(
            "ALTER TABLE transcription_history ADD COLUMN from_the_future TEXT",
            [],
        )
        .expect("add newer column");
        conn.pragma_update(None, "user_version", MIGRATIONS.len() as i32 + 3)
            .expect("set newer version");

        HistoryManager::apply_migrations(&mut conn).expect("open newer database");
        insert_entry(&conn, 100, "still works", None);
        let entry = HistoryManager::get_latest_entry_with_conn(&conn)
            .expect("fetch latest entry")
            .expect("entry exists");
        assert_eq!(entry.transcription_text, "still works");
    }

    #[test]
    fn a_migrated_database_reads_back_latency_and_engine() {
        let mut conn = Connection::open_in_memory().expect("open in-memory db");
        HistoryManager::apply_migrations(&mut conn).expect("migrate");
        conn.execute(
            "INSERT INTO transcription_history (file_name, timestamp, title, transcription_text, engine_host, engine_model, latency_ms)
             VALUES ('a.wav', 1, 'a', 'hi', 'openrouter.ai', 'microsoft/mai-transcribe-2.5', ?1)",
            [1240_i64],
        )
        .expect("insert entry");
        let entry = HistoryManager::get_latest_entry_with_conn(&conn)
            .unwrap()
            .unwrap();
        assert_eq!(entry.latency_ms, Some(1240));
        assert_eq!(entry.engine_host.as_deref(), Some("openrouter.ai"));
        assert_eq!(
            entry.engine_model.as_deref(),
            Some("microsoft/mai-transcribe-2.5")
        );
    }

    #[test]
    fn retranscribing_replaces_the_engine_and_post_process_fields() {
        let mut conn = Connection::open_in_memory().expect("open in-memory db");
        HistoryManager::apply_migrations(&mut conn).expect("migrate");
        conn.execute(
            "INSERT INTO transcription_history (file_name, timestamp, title, transcription_text, post_processed_text, post_process_requested, post_process_provider, post_process_model, post_process_ms, latency_ms)
             VALUES ('a.wav', 1, 'a', 'um hi', 'Hi.', 1, 'openai', 'gpt-4.1-mini', 620, 3410)",
            [],
        )
        .expect("insert entry");
        let id = latest(&conn).id;
        assert_eq!(
            latest(&conn).post_process_model.as_deref(),
            Some("gpt-4.1-mini")
        );
        assert_eq!(latest(&conn).post_process_ms, Some(620));

        HistoryManager::update_transcription_with_conn(
            &conn,
            id,
            "um hello".into(),
            PostProcessRecord {
                duration_ms: Some(30_000),
                ..Default::default()
            },
            None,
            Some(TranscribedBy {
                host: Some("speech.example.com".into()),
                model: "MAI-Transcribe-2.5".into(),
            }),
        )
        .unwrap();
        let entry = latest(&conn);
        assert_eq!(entry.transcription_text, "um hello");
        assert_eq!(entry.post_processed_text, None);
        assert_eq!(entry.post_process_provider, None);
        assert_eq!(entry.post_process_model, None);
        assert_eq!(entry.post_process_ms, Some(30_000));
        assert_eq!(entry.latency_ms, None);
        assert_eq!(entry.engine_host.as_deref(), Some("speech.example.com"));
        assert_eq!(entry.engine_model.as_deref(), Some("MAI-Transcribe-2.5"));
        assert!(entry.post_process_requested);
    }

    #[test]
    fn reads_the_language_and_ignores_an_unknown_source() {
        let conn = setup_conn();
        let latest = |source: &str| {
            conn.execute(
                "INSERT INTO transcription_history (file_name, timestamp, title, transcription_text, language, language_source)
                 VALUES ('a.wav', (SELECT COUNT(*) FROM transcription_history), 'a', 'hallo', 'de', ?1)",
                [source],
            )
            .expect("insert entry");
            HistoryManager::get_latest_entry_with_conn(&conn)
                .unwrap()
                .unwrap()
        };
        let entry = latest("detected");
        assert_eq!(entry.language.as_deref(), Some("de"));
        assert_eq!(entry.language_source, Some(LanguageSource::Detected));
        assert_eq!(latest("from_the_future").language_source, None);
    }

    #[test]
    fn get_latest_entry_returns_none_when_empty() {
        let conn = setup_conn();
        let entry = HistoryManager::get_latest_entry_with_conn(&conn).expect("fetch latest entry");
        assert!(entry.is_none());
    }

    #[test]
    fn get_latest_entry_returns_newest_entry() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "first", None);
        insert_entry(&conn, 200, "second", Some("processed"));

        let entry = HistoryManager::get_latest_entry_with_conn(&conn)
            .expect("fetch latest entry")
            .expect("entry exists");

        assert_eq!(entry.timestamp, 200);
        assert_eq!(entry.transcription_text, "second");
        assert_eq!(entry.post_processed_text.as_deref(), Some("processed"));
    }

    #[test]
    fn get_latest_completed_entry_skips_empty_entries() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "completed", None);
        insert_entry(&conn, 200, "", None);

        let entry = HistoryManager::get_latest_completed_entry_with_conn(&conn)
            .expect("fetch latest completed entry")
            .expect("completed entry exists");

        assert_eq!(entry.timestamp, 100);
        assert_eq!(entry.transcription_text, "completed");
    }

    #[test]
    fn get_latest_completed_entry_skips_files() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "dictated", None);
        conn.execute(
            "INSERT INTO transcription_history (file_name, timestamp, saved, title, transcription_text, source_name)
             VALUES ('handy-file-1.wav', 200, 1, 'file', 'from a file', 'talk.mp3')",
            [],
        )
        .expect("insert file entry");

        let entry = HistoryManager::get_latest_completed_entry_with_conn(&conn)
            .expect("fetch latest completed entry")
            .expect("completed entry exists");

        assert_eq!(entry.transcription_text, "dictated");
    }

    fn latest(conn: &Connection) -> HistoryEntry {
        HistoryManager::get_latest_entry_with_conn(conn)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn flags_an_entry_and_clears_the_flag() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "the hearst exponent", None);
        let id = latest(&conn).id;

        HistoryManager::set_issue_with_conn(
            &conn,
            id,
            Some(HistoryIssue::Inaccurate),
            Some("  misheard Hurst  ".into()),
            Some("the Hurst exponent".into()),
        )
        .unwrap();
        let entry = latest(&conn);
        assert_eq!(entry.issue, Some(HistoryIssue::Inaccurate));
        assert_eq!(entry.issue_note.as_deref(), Some("misheard Hurst"));
        assert_eq!(entry.expected_text.as_deref(), Some("the Hurst exponent"));

        // Clearing the flag drops its notes too.
        HistoryManager::set_issue_with_conn(&conn, id, None, Some("stale".into()), None).unwrap();
        let entry = latest(&conn);
        assert_eq!(entry.issue, None);
        assert_eq!(entry.issue_note, None);
        assert_eq!(entry.expected_text, None);
    }

    #[test]
    fn a_blank_note_is_stored_as_none() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "", None);
        let id = latest(&conn).id;
        HistoryManager::set_issue_with_conn(
            &conn,
            id,
            Some(HistoryIssue::Failed),
            Some("   ".into()),
            None,
        )
        .unwrap();
        let entry = latest(&conn);
        assert_eq!(entry.issue, Some(HistoryIssue::Failed));
        assert_eq!(entry.issue_note, None);
    }

    #[test]
    fn flagging_a_missing_entry_fails() {
        let conn = setup_conn();
        assert!(HistoryManager::set_issue_with_conn(
            &conn,
            42,
            Some(HistoryIssue::Failed),
            None,
            None
        )
        .is_err());
    }

    #[test]
    fn retention_keeps_flagged_entries() {
        let conn = setup_conn();
        insert_entry(&conn, 100, "plain", None);
        insert_entry(&conn, 200, "flagged", None);
        let flagged = latest(&conn).id;
        HistoryManager::set_issue_with_conn(&conn, flagged, Some(HistoryIssue::Failed), None, None)
            .unwrap();

        let deletable: Vec<String> = conn
            .prepare(&format!(
                "SELECT transcription_text FROM transcription_history WHERE NOT ({KEPT_BY_RETENTION})"
            ))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert_eq!(deletable, vec!["plain".to_string()]);
    }
}
