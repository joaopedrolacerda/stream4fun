use crate::addon::InstalledAddon;
use crate::download::{DownloadStatus, DownloadTask};
use crate::error::CoreResult;
use crate::monitor::WatchlistEntry;
use crate::recommend::{HistoryEntry, WatchProgress};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Thread-safe SQLite repository for addons, watchlist, and download queue.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

/// Databases created by earlier versions lack the columns added later.
fn add_column_if_missing(conn: &Connection, table: &str, column: &str) -> CoreResult<()> {
    let exists = conn
        .prepare(&format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"))?
        .exists(params![column])?;
    if !exists {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} TEXT"), [])?;
    }
    Ok(())
}

impl Database {
    pub fn open(path: &Path) -> CoreResult<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> CoreResult<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        Ok(db)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn migrate(&self) -> CoreResult<()> {
        let conn = self.lock();
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS addons (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                manifest_url TEXT NOT NULL UNIQUE,
                base_url TEXT NOT NULL,
                version TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS watchlist (
                id TEXT PRIMARY KEY,
                media_id TEXT NOT NULL UNIQUE,
                media_type TEXT NOT NULL,
                title TEXT NOT NULL,
                preferred_quality TEXT,
                enabled INTEGER NOT NULL DEFAULT 1
            );

            CREATE TABLE IF NOT EXISTS downloads (
                id TEXT PRIMARY KEY,
                media_id TEXT NOT NULL,
                title TEXT NOT NULL,
                source_url TEXT NOT NULL,
                engine TEXT NOT NULL,
                status TEXT NOT NULL,
                progress_bytes INTEGER NOT NULL DEFAULT 0,
                total_bytes INTEGER,
                local_path TEXT,
                error_message TEXT
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS progress (
                media_id TEXT PRIMARY KEY,
                position REAL NOT NULL,
                duration REAL NOT NULL,
                finished INTEGER NOT NULL,
                play_order INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS history (
                media_id TEXT PRIMARY KEY,
                media_type TEXT NOT NULL,
                name TEXT NOT NULL,
                addon_id TEXT,
                poster TEXT,
                background TEXT,
                genres TEXT NOT NULL DEFAULT '[]',
                is_anime INTEGER NOT NULL DEFAULT 0,
                play_order INTEGER NOT NULL
            );
            ",
        )?;
        for column in ["addon_id", "poster", "background"] {
            add_column_if_missing(&conn, "watchlist", column)?;
        }
        add_column_if_missing(&conn, "history", "last_episode")?;
        Ok(())
    }

    pub fn upsert_addon(&self, addon: &InstalledAddon) -> CoreResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO addons (id, name, manifest_url, base_url, version, enabled)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(manifest_url) DO UPDATE SET
               id = excluded.id,
               name = excluded.name,
               base_url = excluded.base_url,
               version = excluded.version,
               enabled = excluded.enabled
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               manifest_url = excluded.manifest_url,
               base_url = excluded.base_url,
               version = excluded.version,
               enabled = excluded.enabled",
            params![
                addon.id,
                addon.name,
                addon.manifest_url,
                addon.base_url,
                addon.version,
                addon.enabled as i32
            ],
        )?;
        Ok(())
    }

    pub fn list_addons(&self) -> CoreResult<Vec<InstalledAddon>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, manifest_url, base_url, version, enabled FROM addons ORDER BY name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(InstalledAddon {
                id: row.get(0)?,
                name: row.get(1)?,
                manifest_url: row.get(2)?,
                base_url: row.get(3)?,
                version: row.get(4)?,
                enabled: row.get::<_, i32>(5)? != 0,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn set_addon_enabled(&self, id: &str, enabled: bool) -> CoreResult<bool> {
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE addons SET enabled = ?2 WHERE id = ?1",
            params![id, enabled as i32],
        )?;
        Ok(affected > 0)
    }

    pub fn delete_addon(&self, id: &str) -> CoreResult<bool> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM addons WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    pub fn get_setting(&self, key: &str) -> CoreResult<Option<String>> {
        let conn = self.lock();
        Ok(conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |row| row.get(0))
            .optional()?)
    }

    /// `None` removes the setting.
    pub fn set_setting(&self, key: &str, value: Option<&str>) -> CoreResult<()> {
        let conn = self.lock();
        match value {
            Some(value) => conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![key, value],
            )?,
            None => conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?,
        };
        Ok(())
    }

    /// Saves the title as the most recently played one.
    pub fn record_history(&self, entry: &HistoryEntry) -> CoreResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT OR REPLACE INTO history
               (media_id, media_type, name, addon_id, poster, background, genres, is_anime, last_episode, play_order)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
               (SELECT COALESCE(MAX(play_order), 0) + 1 FROM history))",
            params![
                entry.media_id,
                entry.media_type,
                entry.name,
                entry.addon_id,
                entry.poster,
                entry.background,
                serde_json::to_string(&entry.genres)?,
                entry.is_anime as i32,
                entry.last_episode
            ],
        )?;
        Ok(())
    }

    /// Most recently played first.
    pub fn list_history(&self, limit: u32) -> CoreResult<Vec<HistoryEntry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT media_id, media_type, name, addon_id, poster, background, genres, is_anime, last_episode
             FROM history ORDER BY play_order DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |row| {
            Ok(HistoryEntry {
                media_id: row.get(0)?,
                media_type: row.get(1)?,
                name: row.get(2)?,
                addon_id: row.get(3)?,
                poster: row.get(4)?,
                background: row.get(5)?,
                genres: serde_json::from_str(&row.get::<_, String>(6)?).unwrap_or_default(),
                is_anime: row.get::<_, i32>(7)? != 0,
                last_episode: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Also forgets where each video stopped.
    pub fn clear_history(&self) -> CoreResult<()> {
        self.lock().execute_batch("DELETE FROM history; DELETE FROM progress;")?;
        Ok(())
    }

    pub fn save_progress(&self, progress: &WatchProgress) -> CoreResult<()> {
        self.lock().execute(
            "INSERT OR REPLACE INTO progress (media_id, position, duration, finished, play_order)
             VALUES (?1, ?2, ?3, ?4, (SELECT COALESCE(MAX(play_order), 0) + 1 FROM progress))",
            params![
                progress.media_id,
                progress.position,
                progress.duration,
                progress.finished as i32
            ],
        )?;
        Ok(())
    }

    /// Most recently played first.
    pub fn list_progress(&self) -> CoreResult<Vec<WatchProgress>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT media_id, position, duration, finished FROM progress ORDER BY play_order DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(WatchProgress {
                media_id: row.get(0)?,
                position: row.get(1)?,
                duration: row.get(2)?,
                finished: row.get::<_, i32>(3)? != 0,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn insert_watchlist(&self, entry: &WatchlistEntry) -> CoreResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO watchlist
               (id, media_id, media_type, title, preferred_quality, enabled, addon_id, poster, background)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(media_id) DO UPDATE SET
               title = excluded.title,
               preferred_quality = excluded.preferred_quality,
               enabled = excluded.enabled,
               addon_id = COALESCE(excluded.addon_id, addon_id),
               poster = COALESCE(excluded.poster, poster),
               background = COALESCE(excluded.background, background)",
            params![
                entry.id,
                entry.media_id,
                entry.media_type,
                entry.title,
                entry.preferred_quality,
                entry.enabled as i32,
                entry.addon_id,
                entry.poster,
                entry.background
            ],
        )?;
        Ok(())
    }

    pub fn set_watchlist_enabled(&self, id: &str, enabled: bool) -> CoreResult<bool> {
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE watchlist SET enabled = ?2 WHERE id = ?1",
            params![id, enabled as i32],
        )?;
        Ok(affected > 0)
    }

    /// Most recently added first.

    pub fn list_watchlist(&self) -> CoreResult<Vec<WatchlistEntry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, media_id, media_type, title, preferred_quality, enabled, addon_id, poster, background
             FROM watchlist ORDER BY rowid DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(WatchlistEntry {
                id: row.get(0)?,
                media_id: row.get(1)?,
                media_type: row.get(2)?,
                title: row.get(3)?,
                preferred_quality: row.get(4)?,
                enabled: row.get::<_, i32>(5)? != 0,
                addon_id: row.get(6)?,
                poster: row.get(7)?,
                background: row.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn delete_watchlist(&self, id: &str) -> CoreResult<bool> {
        let conn = self.lock();
        let affected = conn.execute("DELETE FROM watchlist WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    pub fn insert_download(&self, task: &DownloadTask) -> CoreResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO downloads (id, media_id, title, source_url, engine, status, progress_bytes, total_bytes, local_path, error_message)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                task.id,
                task.media_id,
                task.title,
                task.source_url,
                task.engine,
                task.status.as_str(),
                task.progress_bytes as i64,
                task.total_bytes.map(|v| v as i64),
                task.local_path,
                task.error_message,
            ],
        )?;
        Ok(())
    }

    pub fn update_download_progress(
        &self,
        id: &str,
        progress_bytes: u64,
        total_bytes: Option<u64>,
    ) -> CoreResult<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE downloads SET progress_bytes = ?1, total_bytes = ?2 WHERE id = ?3",
            params![progress_bytes as i64, total_bytes.map(|v| v as i64), id],
        )?;
        Ok(())
    }

    pub fn update_download_status(
        &self,
        id: &str,
        status: DownloadStatus,
        local_path: Option<&str>,
        error_message: Option<&str>,
    ) -> CoreResult<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE downloads SET status = ?1, local_path = COALESCE(?2, local_path), error_message = ?3 WHERE id = ?4",
            params![status.as_str(), local_path, error_message, id],
        )?;
        Ok(())
    }

    /// Nothing is downloading when the app starts: what was left unfinished was cut short.
    pub fn fail_interrupted_downloads(&self) -> CoreResult<()> {
        self.lock().execute(
            "UPDATE downloads SET status = 'failed', error_message = 'o app foi fechado antes do fim'
             WHERE status IN ('queued', 'downloading')",
            [],
        )?;
        Ok(())
    }

    pub fn get_download(&self, id: &str) -> CoreResult<Option<DownloadTask>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, media_id, title, source_url, engine, status, progress_bytes, total_bytes, local_path, error_message
             FROM downloads WHERE id = ?1",
        )?;
        let item = stmt
            .query_row(params![id], |row| {
                Ok(DownloadTask {
                    id: row.get(0)?,
                    media_id: row.get(1)?,
                    title: row.get(2)?,
                    source_url: row.get(3)?,
                    engine: row.get(4)?,
                    status: DownloadStatus::from_str(&row.get::<_, String>(5)?),
                    progress_bytes: row.get::<_, i64>(6)? as u64,
                    total_bytes: row.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                    local_path: row.get(8)?,
                    error_message: row.get(9)?,
                })
            })
            .optional()?;
        Ok(item)
    }

    pub fn list_downloads(&self) -> CoreResult<Vec<DownloadTask>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, media_id, title, source_url, engine, status, progress_bytes, total_bytes, local_path, error_message
             FROM downloads",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(DownloadTask {
                id: row.get(0)?,
                media_id: row.get(1)?,
                title: row.get(2)?,
                source_url: row.get(3)?,
                engine: row.get(4)?,
                status: DownloadStatus::from_str(&row.get::<_, String>(5)?),
                progress_bytes: row.get::<_, i64>(6)? as u64,
                total_bytes: row.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                local_path: row.get(8)?,
                error_message: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn has_active_or_completed_download(&self, media_id: &str) -> CoreResult<bool> {
        let conn = self.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM downloads WHERE media_id = ?1 AND status IN ('queued', 'downloading', 'completed')",
            params![media_id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addon(manifest_url: &str) -> InstalledAddon {
        InstalledAddon {
            id: "a".into(),
            name: "A".into(),
            manifest_url: manifest_url.into(),
            base_url: manifest_url.trim_end_matches("/manifest.json").into(),
            version: "1".into(),
            enabled: true,
        }
    }

    #[test]
    fn reinstalling_with_a_new_configuration_replaces_the_addon() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_addon(&addon("https://a.com/old/manifest.json")).unwrap();
        db.upsert_addon(&addon("https://a.com/new/manifest.json")).unwrap();

        let addons = db.list_addons().unwrap();
        assert_eq!(addons.len(), 1);
        assert_eq!(addons[0].base_url, "https://a.com/new");
    }

    #[test]
    fn upgrades_a_list_created_by_an_earlier_version() {
        let dir = std::env::temp_dir().join(format!("s4f-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE watchlist (id TEXT PRIMARY KEY, media_id TEXT NOT NULL UNIQUE,
                   media_type TEXT NOT NULL, title TEXT NOT NULL, preferred_quality TEXT,
                   enabled INTEGER NOT NULL DEFAULT 1);
                 INSERT INTO watchlist VALUES ('1', 'tt1', 'movie', 'Old', NULL, 1);",
            )
            .unwrap();

        let db = Database::open(&path).unwrap();
        assert!(db.set_watchlist_enabled("1", false).unwrap());
        db.insert_watchlist(&WatchlistEntry {
            id: "2".into(),
            media_id: "tt2".into(),
            media_type: "movie".into(),
            title: "New".into(),
            poster: Some("https://example.com/p.jpg".into()),
            ..WatchlistEntry::default()
        })
        .unwrap();
        let list = db.list_watchlist().unwrap();
        assert_eq!((list[0].title.as_str(), list[1].title.as_str()), ("New", "Old"));
        assert!(list[0].poster.is_some() && !list[1].enabled);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn history_lists_latest_first_without_duplicates() {
        let db = Database::open_in_memory().unwrap();
        for id in ["a", "b", "a"] {
            db.record_history(&HistoryEntry {
                media_id: id.into(),
                media_type: "series".into(),
                name: id.into(),
                addon_id: None,
                poster: None,
                background: None,
                genres: vec!["Drama".into()],
                is_anime: false,
                last_episode: Some("T1:E2".into()),
            })
            .unwrap();
        }
        let history = db.list_history(10).unwrap();
        let ids: Vec<_> = history.iter().map(|h| h.media_id.as_str()).collect();
        assert_eq!(ids, ["a", "b"]);
        assert_eq!(history[0].genres, ["Drama"]);
        assert_eq!(history[0].last_episode.as_deref(), Some("T1:E2"));

        for (id, position) in [("e1", 50.0), ("e2", 10.0), ("e1", 60.0)] {
            db.save_progress(&WatchProgress::new(id, position, 100.0).unwrap()).unwrap();
        }
        let progress = db.list_progress().unwrap();
        assert_eq!(progress.len(), 2);
        assert_eq!((progress[0].media_id.as_str(), progress[0].position), ("e1", 60.0));

        db.clear_history().unwrap();
        assert!(db.list_history(10).unwrap().is_empty());
        assert!(db.list_progress().unwrap().is_empty());
    }

    #[test]
    fn toggles_addon() {
        let db = Database::open_in_memory().unwrap();
        db.upsert_addon(&addon("https://a.com/manifest.json")).unwrap();
        assert!(db.set_addon_enabled("a", false).unwrap());
        assert!(!db.list_addons().unwrap()[0].enabled);
        assert!(!db.set_addon_enabled("missing", false).unwrap());
    }
}
