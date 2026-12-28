use crate::error::{AppError, AppResult};
use crate::util;
use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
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

const FOLLOW_COLUMNS: &str = "id, url, title, author, avatar_url, cover_path, cover_updated_ms, cover_checked_ms, plugin_id, plugin_name, status, last_error, refresh_interval_seconds, last_checked_ms, last_checked_at, added_at, updated_at, auto_record, auto_record_suppressed";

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
                created_at TEXT NOT NULL DEFAULT ''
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
                refresh_interval_seconds INTEGER NOT NULL DEFAULT 1800,
                last_checked_ms INTEGER NOT NULL DEFAULT 0,
                last_checked_at TEXT,
                added_at TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT '',
                auto_record INTEGER NOT NULL DEFAULT 0,
                auto_record_suppressed INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_follows_last_checked ON follows(last_checked_ms);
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
                thumbnail_path, error, created_at)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"#,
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
                "SELECT id, title, author, source_url, plugin_id, plugin_name, plugin_version, quality_label, output_path, container, duration_ms, size_bytes, started_at, ended_at, status, thumbnail_path, error, created_at FROM recordings WHERE id = ?1",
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
                        "SELECT id, title, author, source_url, plugin_id, plugin_name, plugin_version, quality_label, output_path, container, duration_ms, size_bytes, started_at, ended_at, status, thumbnail_path, error, created_at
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
                        "SELECT id, title, author, source_url, plugin_id, plugin_name, plugin_version, quality_label, output_path, container, duration_ms, size_bytes, started_at, ended_at, status, thumbnail_path, error, created_at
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
        let sql =
            format!("SELECT {FOLLOW_COLUMNS} FROM follows ORDER BY added_at DESC, rowid DESC");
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
        let sql = format!("SELECT {FOLLOW_COLUMNS} FROM follows WHERE id = ?1");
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
        let sql = format!("SELECT {FOLLOW_COLUMNS} FROM follows WHERE url = ?1");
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
                plugin_id, plugin_name, status, last_error, refresh_interval_seconds, last_checked_ms,
                last_checked_at, added_at, updated_at, auto_record, auto_record_suppressed)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)"#,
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
                follow.refresh_interval_seconds,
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

    pub fn follow_set_interval(&self, id: &str, seconds: i64, updated_at: &str) -> AppResult<()> {
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE follows SET refresh_interval_seconds = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, seconds, updated_at],
        )
        .map_err(|e| {
            AppError::internal(
                t!(
                    "library.follow_interval_update_failed",
                    error = e.to_string()
                )
                .to_string(),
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
        lib.follow_set_interval("f1", 300, "2026-01-01T00:00:03.000Z")
            .unwrap();
        let with_cover = lib.follow_get("f1").unwrap().unwrap();
        assert_eq!(with_cover.cover_path.as_deref(), Some("C:/tmp/f1.webp"));
        assert_eq!(with_cover.cover_updated_ms, 2000);
        assert_eq!(with_cover.refresh_interval_seconds, 300);
        assert!(!with_cover.auto_record);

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
        lib.follow_set_auto_record("old", true, "2026-01-01T00:00:00.000Z")
            .unwrap();
        assert!(lib.follow_get("old").unwrap().unwrap().auto_record);
    }
}
