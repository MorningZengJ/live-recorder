use crate::error::{AppError, AppResult};
use crate::util;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub source_url: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub plugin_version: String,
    pub quality_label: String,
    pub output_path: String,
    pub container: String,
    pub duration_ms: i64,
    pub size_bytes: i64,
    pub started_at: String,
    pub ended_at: String,
    pub status: String,
    pub thumbnail_path: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    /// Source HLS segments ffmpeg reported as skipped during capture (0 for a clean recording).
    #[serde(default)]
    pub skipped_segments: i64,
    /// Computed by the command layer; not persisted.
    #[serde(default)]
    pub thumbnail_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Follow {
    pub id: String,
    pub url: String,
    pub title: String,
    pub author: Option<String>,
    pub avatar_url: Option<String>,
    #[serde(skip_serializing)]
    pub cover_path: Option<String>,
    #[serde(skip_serializing)]
    pub cover_updated_ms: i64,
    #[serde(skip_serializing)]
    pub cover_checked_ms: i64,
    pub plugin_id: Option<String>,
    pub plugin_name: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    pub refresh_interval_seconds: i64,
    /// Record automatically whenever the streamer goes live.
    pub auto_record: bool,
    /// Set when the user manually stopped an automatic recording during the current live
    /// stream. Cleared once the streamer is observed offline or auto-record is re-enabled.
    pub auto_record_suppressed: bool,
    #[serde(skip_serializing)]
    pub last_checked_ms: i64,
    pub last_checked_at: Option<String>,
    pub added_at: String,
    pub updated_at: String,
    /// Computed by the command layer; not persisted.
    #[serde(default)]
    pub cover_url: Option<String>,
}

/// Columns selected for follow rows. `refresh_interval_seconds` is the effective interval
/// from the row's plugin group (`follow_group_settings`), not stored per follow.
const FOLLOW_SELECT: &str = "f.id, f.url, f.title, f.author, f.avatar_url, f.cover_path, f.cover_updated_ms, f.cover_checked_ms, f.plugin_id, f.plugin_name, f.status, f.last_error, COALESCE(g.refresh_interval_seconds, 1800), f.last_checked_ms, f.last_checked_at, f.added_at, f.updated_at, f.auto_record, f.auto_record_suppressed";
const FOLLOW_FROM: &str =
    "follows f LEFT JOIN follow_group_settings g ON g.plugin_id = COALESCE(f.plugin_id, '')";

/// Default live-status refresh interval for a plugin group with no stored setting.
pub const DEFAULT_FOLLOW_REFRESH_SECONDS: i64 = 30 * 60;

/// Per-plugin-group refresh settings. The watchlist sets the refresh interval once per
/// plugin group (`plugin_id` is `None` for follows that have no resolved plugin yet).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowGroupSetting {
    pub plugin_id: Option<String>,
    pub refresh_interval_seconds: i64,
}

pub struct Library {
    conn: Mutex<Connection>,
    pub thumbnails_dir: PathBuf,
}

impl Library {
    pub fn new(db_path: &Path, thumbnails_dir: PathBuf) -> AppResult<Self> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_dir_all(&thumbnails_dir)?;
        let conn = Connection::open(db_path).map_err(|e| {
            AppError::internal(t!("library.db_open_failed", error = e.to_string()).to_string())
        })?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS recordings (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                author TEXT,
                source_url TEXT NOT NULL,
                plugin_id TEXT NOT NULL DEFAULT '',
                plugin_name TEXT NOT NULL DEFAULT '',
                plugin_version TEXT NOT NULL DEFAULT '',
                quality_label TEXT NOT NULL DEFAULT '',
                output_path TEXT NOT NULL,
                container TEXT NOT NULL DEFAULT '',
                duration_ms INTEGER NOT NULL DEFAULT 0,
                size_bytes INTEGER NOT NULL DEFAULT 0,
                started_at TEXT NOT NULL DEFAULT '',
                ended_at TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'completed',
                thumbnail_path TEXT,
                error TEXT,
                created_at TEXT NOT NULL DEFAULT '',
                skipped_segments INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_recordings_started ON recordings(started_at DESC);
            CREATE TABLE IF NOT EXISTS follows (
                id TEXT PRIMARY KEY,
                url TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL DEFAULT '',
                author TEXT,
                avatar_url TEXT,
                cover_path TEXT,
                cover_updated_ms INTEGER NOT NULL DEFAULT 0,
                cover_checked_ms INTEGER NOT NULL DEFAULT 0,
                plugin_id TEXT,
                plugin_name TEXT,
                status TEXT NOT NULL DEFAULT 'unknown',
                last_error TEXT,
                last_checked_ms INTEGER NOT NULL DEFAULT 0,
                last_checked_at TEXT,
                added_at TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT '',
                auto_record INTEGER NOT NULL DEFAULT 0,
                auto_record_suppressed INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_follows_last_checked ON follows(last_checked_ms);
            CREATE TABLE IF NOT EXISTS follow_group_settings (
                plugin_id TEXT PRIMARY KEY,
                refresh_interval_seconds INTEGER NOT NULL DEFAULT 1800,
                updated_at TEXT NOT NULL DEFAULT ''
            );
            "#,
        )
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?;
        ensure_column(
            &conn,
            "follows",
            "auto_record",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_column(
            &conn,
            "follows",
            "auto_record_suppressed",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_column(
            &conn,
            "recordings",
            "skipped_segments",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        migrate_follow_intervals_to_groups(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            thumbnails_dir,
        })
    }

    pub fn insert(&self, rec: &Recording) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            r#"INSERT OR REPLACE INTO recordings
               (id, title, author, source_url, plugin_id, plugin_name, plugin_version, quality_label,
                output_path, container, duration_ms, size_bytes, started_at, ended_at, status,
                thumbnail_path, error, created_at, skipped_segments)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)"#,
            params![
                rec.id,
                rec.title,
                rec.author,
                rec.source_url,
                rec.plugin_id,
                rec.plugin_name,
                rec.plugin_version,
                rec.quality_label,
                rec.output_path,
                rec.container,
                rec.duration_ms,
                rec.size_bytes,
                rec.started_at,
                rec.ended_at,
                rec.status,
                rec.thumbnail_path,
                rec.error,
                rec.created_at,
                rec.skipped_segments,
            ],
        )
        .map_err(|e| {
            AppError::internal(t!("library.db_write_failed", error = e.to_string()).to_string())
        })?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> AppResult<Option<Recording>> {
        let conn = self.conn.lock();
        let rec = conn
            .query_row(
                "SELECT id, title, author, source_url, plugin_id, plugin_name, plugin_version, quality_label, output_path, container, duration_ms, size_bytes, started_at, ended_at, status, thumbnail_path, error, created_at, skipped_segments FROM recordings WHERE id = ?1",
                params![id],
                row_to_recording,
            )
            .optional()
            .map_err(|e| {
                AppError::internal(t!("library.db_read_failed", error = e.to_string()).to_string())
            })?;
        Ok(rec)
    }

    pub fn update_media(
        &self,
        id: &str,
        duration_ms: i64,
        size_bytes: i64,
        container: &str,
        thumbnail_path: Option<&str>,
    ) -> AppResult<()> {
        let conn = self.conn.lock();
        let changed = conn
            .execute(
                "UPDATE recordings SET duration_ms = ?2, size_bytes = ?3, container = ?4, thumbnail_path = ?5, status = 'completed', error = NULL WHERE id = ?1",
                params![id, duration_ms, size_bytes, container, thumbnail_path],
            )
            .map_err(|e| {
                AppError::internal(t!("library.db_update_failed", error = e.to_string()).to_string())
            })?;
        if changed == 0 {
            return Err(AppError::not_found(t!("nouns.recording_file")));
        }
        Ok(())
    }

    pub fn list(&self, query: Option<&str>) -> AppResult<Vec<Recording>> {
        let conn = self.conn.lock();
        let q = query
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut out = Vec::new();
        match q {
            Some(q) => {
                let pattern = format!("%{}%", q.replace('%', "\\%").replace('_', "\\_"));
                let mut stmt = conn
                    .prepare(
                        "SELECT id, title, author, source_url, plugin_id, plugin_name, plugin_version, quality_label, output_path, container, duration_ms, size_bytes, started_at, ended_at, status, thumbnail_path, error, created_at, skipped_segments
                         FROM recordings
                         WHERE title LIKE ?1 ESCAPE '\\' OR IFNULL(author,'') LIKE ?1 ESCAPE '\\' OR plugin_name LIKE ?1 ESCAPE '\\' OR source_url LIKE ?1 ESCAPE '\\'
                         ORDER BY started_at DESC, created_at DESC LIMIT 500",
                    )
                    .map_err(|e| AppError::internal(e.to_string()))?;
                let rows = stmt
                    .query_map(params![pattern], row_to_recording)
                    .map_err(|e| AppError::internal(e.to_string()))?;
                for row in rows.flatten() {
                    out.push(row);
                }
            }
            None => {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, title, author, source_url, plugin_id, plugin_name, plugin_version, quality_label, output_path, container, duration_ms, size_bytes, started_at, ended_at, status, thumbnail_path, error, created_at, skipped_segments
                         FROM recordings ORDER BY started_at DESC, created_at DESC LIMIT 500",
                    )
                    .map_err(|e| AppError::internal(e.to_string()))?;
                let rows = stmt
                    .query_map([], row_to_recording)
                    .map_err(|e| AppError::internal(e.to_string()))?;
                for row in rows.flatten() {
                    out.push(row);
                }
            }
        }
        Ok(out)
    }

    /// Remove the record and best-effort delete its output file and thumbnail.
    pub fn delete(&self, id: &str) -> AppResult<Option<Recording>> {
        let existing = self.get(id)?;
        let conn = self.conn.lock();
        conn.execute("DELETE FROM recordings WHERE id = ?1", params![id])
            .map_err(|e| {
                AppError::internal(
                    t!("library.delete_recording_failed", error = e.to_string()).to_string(),
                )
            })?;
        drop(conn);
        if let Some(rec) = &existing {
            if Path::new(&rec.output_path).is_file() {
                let _ = fs::remove_file(&rec.output_path);
            }
            if let Some(thumb) = &rec.thumbnail_path {
                if Path::new(thumb).is_file() {
                    let _ = fs::remove_file(thumb);
                }
            }
        }
        Ok(existing)
    }

    pub fn count(&self) -> i64 {
        let conn = self.conn.lock();
        conn.query_row("SELECT COUNT(*) FROM recordings", [], |r| r.get(0))
            .unwrap_or(0)
    }

    pub fn follow_list(&self) -> AppResult<Vec<Follow>> {
        let conn = self.conn.lock();
        let sql = format!(
            "SELECT {FOLLOW_SELECT} FROM {FOLLOW_FROM} ORDER BY f.added_at DESC, f.rowid DESC"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| {
            AppError::internal(t!("library.follow_list_failed", error = e.to_string()).to_string())
        })?;
        let rows = stmt.query_map([], row_to_follow).map_err(|e| {
            AppError::internal(t!("library.follow_list_failed", error = e.to_string()).to_string())
        })?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            out.push(row);
        }
        Ok(out)
    }

    pub fn follow_get(&self, id: &str) -> AppResult<Option<Follow>> {
        let conn = self.conn.lock();
        let sql = format!("SELECT {FOLLOW_SELECT} FROM {FOLLOW_FROM} WHERE f.id = ?1");
        conn.query_row(&sql, params![id], row_to_follow)
            .optional()
            .map_err(|e| {
                AppError::internal(
                    t!("library.follow_read_failed", error = e.to_string()).to_string(),
                )
            })
    }

    pub fn follow_get_by_url(&self, url: &str) -> AppResult<Option<Follow>> {
        let conn = self.conn.lock();
        let sql = format!("SELECT {FOLLOW_SELECT} FROM {FOLLOW_FROM} WHERE f.url = ?1");
        conn.query_row(&sql, params![url], row_to_follow)
            .optional()
            .map_err(|e| {
                AppError::internal(
                    t!("library.follow_read_failed", error = e.to_string()).to_string(),
                )
            })
    }

    pub fn follow_insert(&self, follow: &Follow) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            r#"INSERT OR IGNORE INTO follows
               (id, url, title, author, avatar_url, cover_path, cover_updated_ms, cover_checked_ms,
                plugin_id, plugin_name, status, last_error, last_checked_ms,
                last_checked_at, added_at, updated_at, auto_record, auto_record_suppressed)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"#,
            params![
                follow.id,
                follow.url,
                follow.title,
                follow.author,
                follow.avatar_url,
                follow.cover_path,
                follow.cover_updated_ms,
                follow.cover_checked_ms,
                follow.plugin_id,
                follow.plugin_name,
                follow.status,
                follow.last_error,
                follow.last_checked_ms,
                follow.last_checked_at,
                follow.added_at,
                follow.updated_at,
                follow.auto_record,
                follow.auto_record_suppressed,
            ],
        )
        .map_err(|e| {
            AppError::internal(t!("library.follow_write_failed", error = e.to_string()).to_string())
        })?;
        Ok(())
    }

    pub fn follow_update_status(&self, follow: &Follow) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            r#"UPDATE follows SET
                 title = ?2, author = ?3, avatar_url = ?4, plugin_id = ?5, plugin_name = ?6,
                 status = ?7, last_error = ?8, last_checked_ms = ?9, last_checked_at = ?10,
                 updated_at = ?11
               WHERE id = ?1"#,
            params![
                follow.id,
                follow.title,
                follow.author,
                follow.avatar_url,
                follow.plugin_id,
                follow.plugin_name,
                follow.status,
                follow.last_error,
                follow.last_checked_ms,
                follow.last_checked_at,
                follow.updated_at,
            ],
        )
        .map_err(|e| {
            AppError::internal(
                t!("library.follow_update_failed", error = e.to_string()).to_string(),
            )
        })?;
        Ok(())
    }

    pub fn follow_set_cover(
        &self,
        id: &str,
        cover_path: &str,
        cover_updated_ms: i64,
        cover_checked_ms: i64,
        updated_at: &str,
    ) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE follows SET cover_path = ?2, cover_updated_ms = ?3, cover_checked_ms = ?4, updated_at = ?5 WHERE id = ?1",
            params![id, cover_path, cover_updated_ms, cover_checked_ms, updated_at],
        )
        .map_err(|e| {
            AppError::internal(
                t!("library.follow_cover_update_failed", error = e.to_string()).to_string(),
            )
        })?;
        Ok(())
    }

    pub fn follow_set_cover_checked(&self, id: &str, cover_checked_ms: i64) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE follows SET cover_checked_ms = ?2 WHERE id = ?1",
            params![id, cover_checked_ms],
        )
        .map_err(|e| {
            AppError::internal(
                t!(
                    "library.follow_cover_time_update_failed",
                    error = e.to_string()
                )
                .to_string(),
            )
        })?;
        Ok(())
    }

    /// All stored per-plugin refresh settings. Groups without a row use the default interval.
    pub fn follow_group_settings(&self) -> AppResult<Vec<FollowGroupSetting>> {
        let conn = self.conn.lock();
        let mut stmt = conn
            .prepare("SELECT plugin_id, refresh_interval_seconds FROM follow_group_settings")
            .map_err(|e| {
                AppError::internal(t!("library.follow_read_failed", error = e.to_string()).to_string())
            })?;
        let rows = stmt
            .query_map([], |row| {
                let key: String = row.get(0)?;
                Ok(FollowGroupSetting {
                    plugin_id: group_key_to_plugin_id(key),
                    refresh_interval_seconds: row.get(1)?,
                })
            })
            .map_err(|e| {
                AppError::internal(t!("library.follow_read_failed", error = e.to_string()).to_string())
            })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| {
                AppError::internal(t!("library.follow_read_failed", error = e.to_string()).to_string())
            })?);
        }
        Ok(out)
    }

    /// Effective refresh interval for a plugin group, or `None` when no setting was stored.
    pub fn follow_group_interval(&self, plugin_id: Option<&str>) -> AppResult<Option<i64>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT refresh_interval_seconds FROM follow_group_settings WHERE plugin_id = ?1",
            params![plugin_id_key(plugin_id)],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|e| {
            AppError::internal(t!("library.follow_read_failed", error = e.to_string()).to_string())
        })
    }

    /// Store the refresh interval for a plugin group. Setting it to 0 (off) also disarms
    /// auto-record for every follow in the group, matching the old per-follow invariant
    /// that automatic recording requires scheduled checks.
    pub fn follow_group_set_interval(
        &self,
        plugin_id: Option<&str>,
        seconds: i64,
        updated_at: &str,
    ) -> AppResult<()> {
        let key = plugin_id_key(plugin_id);
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(|e| {
            AppError::internal(
                t!("library.follow_interval_update_failed", error = e.to_string()).to_string(),
            )
        })?;
        tx.execute(
            r#"INSERT INTO follow_group_settings (plugin_id, refresh_interval_seconds, updated_at)
               VALUES (?1, ?2, ?3)
               ON CONFLICT(plugin_id) DO UPDATE SET
                 refresh_interval_seconds = excluded.refresh_interval_seconds,
                 updated_at = excluded.updated_at"#,
            params![key, seconds, updated_at],
        )
        .map_err(|e| {
            AppError::internal(
                t!("library.follow_interval_update_failed", error = e.to_string()).to_string(),
            )
        })?;
        if seconds == 0 {
            tx.execute(
                r#"UPDATE follows SET auto_record = 0, auto_record_suppressed = 0, updated_at = ?2
                   WHERE COALESCE(plugin_id, '') = ?1"#,
                params![key, updated_at],
            )
            .map_err(|e| {
                AppError::internal(
                    t!("library.follow_auto_record_update_failed", error = e.to_string())
                        .to_string(),
                )
            })?;
        }
        tx.commit().map_err(|e| {
            AppError::internal(
                t!("library.follow_interval_update_failed", error = e.to_string()).to_string(),
            )
        })?;
        Ok(())
    }

    pub fn follow_set_auto_record(
        &self,
        id: &str,
        enabled: bool,
        updated_at: &str,
    ) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE follows SET auto_record = ?2, auto_record_suppressed = 0, updated_at = ?3 WHERE id = ?1",
            params![id, enabled, updated_at],
        )
        .map_err(|e| {
            AppError::internal(
                t!(
                    "library.follow_auto_record_update_failed",
                    error = e.to_string()
                )
                .to_string(),
            )
        })?;
        Ok(())
    }

    pub fn follow_set_auto_suppressed(
        &self,
        id: &str,
        suppressed: bool,
        updated_at: &str,
    ) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE follows SET auto_record_suppressed = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, suppressed, updated_at],
        )
        .map_err(|e| {
            AppError::internal(
                t!(
                    "library.follow_auto_record_update_failed",
                    error = e.to_string()
                )
                .to_string(),
            )
        })?;
        Ok(())
    }

    pub fn follow_delete(&self, id: &str) -> AppResult<Option<Follow>> {
        let existing = self.follow_get(id)?;
        let conn = self.conn.lock();
        conn.execute("DELETE FROM follows WHERE id = ?1", params![id])
            .map_err(|e| {
                AppError::internal(
                    t!("library.follow_delete_failed", error = e.to_string()).to_string(),
                )
            })?;
        Ok(existing)
    }
}

fn row_to_recording(row: &Row<'_>) -> rusqlite::Result<Recording> {
    Ok(Recording {
        id: row.get(0)?,
        title: row.get(1)?,
        author: row.get(2)?,
        source_url: row.get(3)?,
        plugin_id: row.get(4)?,
        plugin_name: row.get(5)?,
        plugin_version: row.get(6)?,
        quality_label: row.get(7)?,
        output_path: row.get(8)?,
        container: row.get(9)?,
        duration_ms: row.get(10)?,
        size_bytes: row.get(11)?,
        started_at: row.get(12)?,
        ended_at: row.get(13)?,
        status: row.get(14)?,
        thumbnail_path: row.get(15)?,
        error: row.get(16)?,
        created_at: row.get(17)?,
        skipped_segments: row.get(18)?,
        thumbnail_url: None,
    })
}

fn row_to_follow(row: &Row<'_>) -> rusqlite::Result<Follow> {
    Ok(Follow {
        id: row.get(0)?,
        url: row.get(1)?,
        title: row.get(2)?,
        author: row.get(3)?,
        avatar_url: row.get(4)?,
        cover_path: row.get(5)?,
        cover_updated_ms: row.get(6)?,
        cover_checked_ms: row.get(7)?,
        plugin_id: row.get(8)?,
        plugin_name: row.get(9)?,
        status: row.get(10)?,
        last_error: row.get(11)?,
        refresh_interval_seconds: row.get(12)?,
        last_checked_ms: row.get(13)?,
        last_checked_at: row.get(14)?,
        added_at: row.get(15)?,
        updated_at: row.get(16)?,
        auto_record: row.get(17)?,
        auto_record_suppressed: row.get(18)?,
        cover_url: None,
    })
}

fn ensure_column(conn: &Connection, table: &str, column: &str, ddl: &str) -> AppResult<()> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?
        .filter_map(Result::ok)
        .any(|name| name == column);
    drop(stmt);
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {ddl}"))
            .map_err(|e| {
                AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
            })?;
    }
    Ok(())
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> AppResult<bool> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?;
    let exists = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?
        .filter_map(Result::ok)
        .any(|name| name == column);
    Ok(exists)
}

/// `follow_group_settings.plugin_id` stores an empty string for the unknown-plugin group
/// because SQLite primary keys cannot be NULL.
fn plugin_id_key(plugin_id: Option<&str>) -> &str {
    plugin_id.unwrap_or("")
}

fn group_key_to_plugin_id(key: String) -> Option<String> {
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// One-time migration from per-follow `refresh_interval_seconds` to per-plugin-group settings.
///
/// Each plugin group takes the most common interval among its follows; ties prefer an
/// enabled interval over 0 (off), then the shorter interval. A group whose follows are all
/// off stays off. After collapsing the intervals into `follow_group_settings`, the legacy
/// column is dropped so per-follow intervals can no longer diverge from the group setting.
fn migrate_follow_intervals_to_groups(conn: &Connection) -> AppResult<()> {
    if !column_exists(conn, "follows", "refresh_interval_seconds")? {
        return Ok(());
    }
    let conn_tx = conn.unchecked_transaction().map_err(|e| {
        AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
    })?;
    // Deterministic order: highest count first, nonzero before 0, then shortest interval.
    let mut stmt = conn_tx
        .prepare(
            r#"SELECT COALESCE(plugin_id, '') AS grp, refresh_interval_seconds, COUNT(*) AS cnt
               FROM follows
               GROUP BY grp, refresh_interval_seconds
               ORDER BY grp ASC, cnt DESC,
                        CASE WHEN refresh_interval_seconds = 0 THEN 1 ELSE 0 END ASC,
                        refresh_interval_seconds ASC"#,
        )
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?;
    let rows: Vec<(String, i64)> = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    let mut seen = HashSet::new();
    let now = util::now_iso();
    for (group_key, seconds) in rows {
        if !seen.insert(group_key.clone()) {
            continue;
        }
        conn_tx
            .execute(
                r#"INSERT OR IGNORE INTO follow_group_settings
                   (plugin_id, refresh_interval_seconds, updated_at) VALUES (?1, ?2, ?3)"#,
                params![group_key, seconds, now],
            )
            .map_err(|e| {
                AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
            })?;
        if seconds == 0 {
            conn_tx
                .execute(
                    r#"UPDATE follows SET auto_record = 0, auto_record_suppressed = 0
                       WHERE COALESCE(plugin_id, '') = ?1"#,
                    params![group_key],
                )
                .map_err(|e| {
                    AppError::internal(
                        t!("library.db_init_failed", error = e.to_string()).to_string(),
                    )
                })?;
        }
    }
    conn_tx
        .execute_batch("ALTER TABLE follows DROP COLUMN refresh_interval_seconds")
        .map_err(|e| {
            AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
        })?;
    conn_tx.commit().map_err(|e| {
        AppError::internal(t!("library.db_init_failed", error = e.to_string()).to_string())
    })
}

/// Create a JPEG thumbnail from a finished video, ignoring audio-only files.
pub fn generate_thumbnail(ffmpeg: &Path, video: &Path, dest: &Path) {
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = util::now_ms();
    let output = crate::ffmpeg::manager::hidden_command(ffmpeg)
        .args(["-y", "-hide_banner", "-loglevel", "error", "-ss", "1", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "4"])
        .arg(dest)
        .stdin(std::process::Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() && dest.is_file() => {}
        _ => {
            // Very short recordings might not have a frame after 1s; retry from the first frame.
            let _ = crate::ffmpeg::manager::hidden_command(ffmpeg)
                .args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
                .arg(video)
                .args(["-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "4"])
                .arg(dest)
                .stdin(std::process::Stdio::null())
                .output();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, title: &str) -> Recording {
        Recording {
            id: id.into(),
            title: title.into(),
            author: Some("主播".into()),
            source_url: "https://example.com/live".into(),
            plugin_id: "com.example.demo".into(),
            plugin_name: "Demo".into(),
            plugin_version: "1.0.0".into(),
            quality_label: "1080P".into(),
            output_path: format!("C:/tmp/{id}.mp4"),
            container: "mp4".into(),
            duration_ms: 5000,
            size_bytes: 1234,
            started_at: "2026-01-01T00:00:00.000Z".into(),
            ended_at: "2026-01-01T00:00:05.000Z".into(),
            status: "completed".into(),
            thumbnail_path: None,
            error: None,
            created_at: "2026-01-01T00:00:05.000Z".into(),
            skipped_segments: 0,
            thumbnail_url: None,
        }
    }

    #[test]
    fn insert_list_search_and_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::new(&tmp.path().join("lib.db"), tmp.path().join("thumbs")).unwrap();
        lib.insert(&sample("a", "晚间新闻直播")).unwrap();
        lib.insert(&sample("b", "游戏回放")).unwrap();
        let all = lib.list(None).unwrap();
        assert_eq!(all.len(), 2);
        let found = lib.list(Some("新闻")).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "a");
        let deleted = lib.delete("a").unwrap().unwrap();
        assert_eq!(deleted.id, "a");
        assert_eq!(lib.list(None).unwrap().len(), 1);
        assert!(lib.get("a").unwrap().is_none());
    }

    fn sample_follow(id: &str, url: &str) -> Follow {
        Follow {
            id: id.into(),
            url: url.into(),
            title: "主播".into(),
            author: None,
            avatar_url: None,
            cover_path: None,
            cover_updated_ms: 0,
            cover_checked_ms: 0,
            plugin_id: None,
            plugin_name: None,
            status: "unknown".into(),
            last_error: None,
            refresh_interval_seconds: 1800,
            auto_record: false,
            auto_record_suppressed: false,
            last_checked_ms: 0,
            last_checked_at: None,
            added_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            cover_url: None,
        }
    }

    #[test]
    fn follows_dedupe_update_and_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::new(&tmp.path().join("lib.db"), tmp.path().join("thumbs")).unwrap();
        lib.follow_insert(&sample_follow("f1", "https://example.com/a"))
            .unwrap();
        // Unique url: a second insert with the same url must not create another row.
        lib.follow_insert(&sample_follow("f2", "https://example.com/a"))
            .unwrap();
        assert_eq!(lib.follow_list().unwrap().len(), 1);
        let existing = lib
            .follow_get_by_url("https://example.com/a")
            .unwrap()
            .unwrap();
        assert_eq!(existing.id, "f1");

        let mut updated = existing.clone();
        updated.title = "新标题".into();
        updated.author = Some("作者".into());
        updated.avatar_url = Some("https://static-proxy.strpst.com/a.webp".into());
        updated.status = "live".into();
        updated.last_checked_ms = 1234;
        updated.last_checked_at = Some("2026-01-01T00:00:01.000Z".into());
        updated.updated_at = "2026-01-01T00:00:01.000Z".into();
        lib.follow_update_status(&updated).unwrap();
        let after = lib.follow_get("f1").unwrap().unwrap();
        assert_eq!(after.title, "新标题");
        assert_eq!(after.status, "live");
        assert_eq!(after.last_checked_ms, 1234);

        lib.follow_set_cover(
            "f1",
            "C:/tmp/f1.webp",
            2000,
            2000,
            "2026-01-01T00:00:02.000Z",
        )
        .unwrap();
        lib.follow_group_set_interval(Some("plugin.a"), 300, "2026-01-01T00:00:03.000Z")
            .unwrap();
        let with_cover = lib.follow_get("f1").unwrap().unwrap();
        assert_eq!(with_cover.cover_path.as_deref(), Some("C:/tmp/f1.webp"));
        assert_eq!(with_cover.cover_updated_ms, 2000);
        assert_eq!(with_cover.refresh_interval_seconds, DEFAULT_FOLLOW_REFRESH_SECONDS);
        assert!(!with_cover.auto_record);

        // The effective interval comes from the follow's plugin group once it is resolved.
        let mut resolved = with_cover.clone();
        resolved.plugin_id = Some("plugin.a".into());
        lib.follow_update_status(&resolved).unwrap();
        assert_eq!(
            lib.follow_get("f1").unwrap().unwrap().refresh_interval_seconds,
            300
        );

        lib.follow_set_auto_record("f1", true, "2026-01-01T00:00:04.000Z")
            .unwrap();
        let auto = lib.follow_get("f1").unwrap().unwrap();
        assert!(auto.auto_record);
        assert!(!auto.auto_record_suppressed);
        lib.follow_set_auto_suppressed("f1", true, "2026-01-01T00:00:05.000Z")
            .unwrap();
        assert!(
            lib.follow_get("f1")
                .unwrap()
                .unwrap()
                .auto_record_suppressed
        );
        lib.follow_set_auto_record("f1", true, "2026-01-01T00:00:06.000Z")
            .unwrap();
        assert!(
            !lib.follow_get("f1")
                .unwrap()
                .unwrap()
                .auto_record_suppressed
        );

        let removed = lib.follow_delete("f1").unwrap().unwrap();
        assert_eq!(removed.id, "f1");
        assert!(lib.follow_get("f1").unwrap().is_none());
        assert!(lib.follow_list().unwrap().is_empty());
    }

    #[test]
    fn migrates_legacy_follows_table_with_auto_record_columns() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("legacy.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE follows (
                    id TEXT PRIMARY KEY,
                    url TEXT NOT NULL UNIQUE,
                    title TEXT NOT NULL DEFAULT '',
                    author TEXT,
                    avatar_url TEXT,
                    cover_path TEXT,
                    cover_updated_ms INTEGER NOT NULL DEFAULT 0,
                    cover_checked_ms INTEGER NOT NULL DEFAULT 0,
                    plugin_id TEXT,
                    plugin_name TEXT,
                    status TEXT NOT NULL DEFAULT 'unknown',
                    last_error TEXT,
                    refresh_interval_seconds INTEGER NOT NULL DEFAULT 1800,
                    last_checked_ms INTEGER NOT NULL DEFAULT 0,
                    last_checked_at TEXT,
                    added_at TEXT NOT NULL DEFAULT '',
                    updated_at TEXT NOT NULL DEFAULT ''
                );
                INSERT INTO follows (id, url, title) VALUES ('old', 'https://example.com/old', 'Old');
                "#,
            )
            .unwrap();
        }
        let lib = Library::new(&db_path, tmp.path().join("thumbs")).unwrap();
        let follow = lib.follow_get("old").unwrap().unwrap();
        assert_eq!(follow.title, "Old");
        assert!(!follow.auto_record);
        assert!(!follow.auto_record_suppressed);
        assert_eq!(follow.refresh_interval_seconds, DEFAULT_FOLLOW_REFRESH_SECONDS);
        lib.follow_set_auto_record("old", true, "2026-01-01T00:00:00.000Z")
            .unwrap();
        assert!(lib.follow_get("old").unwrap().unwrap().auto_record);
    }

    #[test]
    fn migrates_per_follow_intervals_into_group_settings() {
        let tmp = tempfile::tempdir().unwrap();
        let db_path = tmp.path().join("legacy_intervals.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE follows (
                    id TEXT PRIMARY KEY,
                    url TEXT NOT NULL UNIQUE,
                    title TEXT NOT NULL DEFAULT '',
                    author TEXT,
                    avatar_url TEXT,
                    cover_path TEXT,
                    cover_updated_ms INTEGER NOT NULL DEFAULT 0,
                    cover_checked_ms INTEGER NOT NULL DEFAULT 0,
                    plugin_id TEXT,
                    plugin_name TEXT,
                    status TEXT NOT NULL DEFAULT 'unknown',
                    last_error TEXT,
                    refresh_interval_seconds INTEGER NOT NULL DEFAULT 1800,
                    last_checked_ms INTEGER NOT NULL DEFAULT 0,
                    last_checked_at TEXT,
                    added_at TEXT NOT NULL DEFAULT '',
                    updated_at TEXT NOT NULL DEFAULT '',
                    auto_record INTEGER NOT NULL DEFAULT 0,
                    auto_record_suppressed INTEGER NOT NULL DEFAULT 0
                );
                -- plugin.a: 300 wins by majority over 600 and 0; both nonzero and 0 tie-count break.
                INSERT INTO follows (id, url, plugin_id, refresh_interval_seconds, auto_record) VALUES
                    ('a1', 'https://example.com/a1', 'plugin.a', 300, 1),
                    ('a2', 'https://example.com/a2', 'plugin.a', 300, 1),
                    ('a3', 'https://example.com/a3', 'plugin.a', 600, 0),
                    ('a4', 'https://example.com/a4', 'plugin.a', 0, 0);
                -- plugin.b: tie between 0 and 900 with one each -> nonzero 900 wins.
                INSERT INTO follows (id, url, plugin_id, refresh_interval_seconds, auto_record) VALUES
                    ('b1', 'https://example.com/b1', 'plugin.b', 0, 0),
                    ('b2', 'https://example.com/b2', 'plugin.b', 900, 1);
                -- plugin.c: all off -> group stays off and auto-record is disarmed.
                INSERT INTO follows (id, url, plugin_id, refresh_interval_seconds, auto_record, auto_record_suppressed) VALUES
                    ('c1', 'https://example.com/c1', 'plugin.c', 0, 1, 1);
                -- unknown plugin group (NULL plugin_id).
                INSERT INTO follows (id, url, plugin_id, refresh_interval_seconds, auto_record) VALUES
                    ('u1', 'https://example.com/u1', NULL, 1200, 1);
                "#,
            )
            .unwrap();
        }
        let lib = Library::new(&db_path, tmp.path().join("thumbs")).unwrap();

        let settings = lib.follow_group_settings().unwrap();
        let interval = |plugin: &str| {
            settings
                .iter()
                .find(|s| s.plugin_id.as_deref() == Some(plugin))
                .map(|s| s.refresh_interval_seconds)
        };
        assert_eq!(interval("plugin.a"), Some(300));
        assert_eq!(interval("plugin.b"), Some(900));
        assert_eq!(interval("plugin.c"), Some(0));
        assert!(settings
            .iter()
            .any(|s| s.plugin_id.is_none() && s.refresh_interval_seconds == 1200));

        // Effective intervals now come from the group setting.
        assert_eq!(lib.follow_get("a3").unwrap().unwrap().refresh_interval_seconds, 300);
        assert_eq!(lib.follow_get("b2").unwrap().unwrap().refresh_interval_seconds, 900);
        assert_eq!(lib.follow_get("u1").unwrap().unwrap().refresh_interval_seconds, 1200);

        // Auto-record in the off group is disarmed; other groups keep it.
        let c1 = lib.follow_get("c1").unwrap().unwrap();
        assert!(!c1.auto_record);
        assert!(!c1.auto_record_suppressed);
        assert_eq!(c1.refresh_interval_seconds, 0);
        assert!(lib.follow_get("a1").unwrap().unwrap().auto_record);
        assert!(lib.follow_get("u1").unwrap().unwrap().auto_record);

        // The legacy column is dropped and a second open is a no-op.
        let conn = Connection::open(&db_path).unwrap();
        assert!(!column_exists(&conn, "follows", "refresh_interval_seconds").unwrap());
        drop(conn);
        let reopened = Library::new(&db_path, tmp.path().join("thumbs")).unwrap();
        assert_eq!(reopened.follow_group_settings().unwrap().len(), 4);
    }

    #[test]
    fn group_interval_applies_to_group_and_disarms_auto_record_when_off() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = Library::new(&tmp.path().join("lib.db"), tmp.path().join("thumbs")).unwrap();
        let mut a1 = sample_follow("a1", "https://example.com/a1");
        a1.plugin_id = Some("plugin.a".into());
        a1.auto_record = true;
        let mut a2 = sample_follow("a2", "https://example.com/a2");
        a2.plugin_id = Some("plugin.a".into());
        a2.auto_record = true;
        let mut b1 = sample_follow("b1", "https://example.com/b1");
        b1.plugin_id = Some("plugin.b".into());
        b1.auto_record = true;
        for f in [&a1, &a2, &b1] {
            lib.follow_insert(f).unwrap();
        }

        lib.follow_group_set_interval(Some("plugin.a"), 600, "2026-01-01T00:00:01.000Z")
            .unwrap();
        assert_eq!(lib.follow_get("a1").unwrap().unwrap().refresh_interval_seconds, 600);
        assert_eq!(lib.follow_get("a2").unwrap().unwrap().refresh_interval_seconds, 600);
        assert_eq!(
            lib.follow_get("b1").unwrap().unwrap().refresh_interval_seconds,
            DEFAULT_FOLLOW_REFRESH_SECONDS
        );

        lib.follow_group_set_interval(Some("plugin.a"), 0, "2026-01-01T00:00:02.000Z")
            .unwrap();
        assert_eq!(lib.follow_get("a1").unwrap().unwrap().refresh_interval_seconds, 0);
        assert!(!lib.follow_get("a1").unwrap().unwrap().auto_record);
        assert!(!lib.follow_get("a2").unwrap().unwrap().auto_record);
        // Another plugin group is untouched.
        let b = lib.follow_get("b1").unwrap().unwrap();
        assert!(b.auto_record);
        assert_eq!(b.refresh_interval_seconds, DEFAULT_FOLLOW_REFRESH_SECONDS);

        // Unknown plugin group uses its own key.
        lib.follow_group_set_interval(None, 900, "2026-01-01T00:00:03.000Z")
            .unwrap();
        let u = sample_follow("u1", "https://example.com/u1");
        lib.follow_insert(&u).unwrap();
        assert_eq!(lib.follow_get("u1").unwrap().unwrap().refresh_interval_seconds, 900);
    }
}
