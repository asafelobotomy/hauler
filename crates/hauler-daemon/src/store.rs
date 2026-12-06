//! SQLite persistence for tasks and settings.
//!
//! Per-segment progress stays in the engine's `.hauler` file beside each
//! download, which is written crash-safely on its own. This database holds
//! the queue: what to download, where, with which options, and how far it got.

use std::path::Path;
use std::sync::Mutex;

use hauler_ipc::{ScanReport, ScanState, Settings, TaskId, TaskInfo, TaskState};
use rusqlite::{Connection, OptionalExtension, params};

/// Options a task keeps across restarts that are not part of [`TaskInfo`].
#[derive(Clone, Debug, Default)]
pub struct TaskSpec {
    pub filename: Option<String>,
    pub headers: Vec<(String, String)>,
    pub checksum: Option<String>,
    pub connections: Option<u16>,
    /// Only https for this one (see `AddParams::https_only`).
    pub https_only: bool,
    /// Other addresses for the same file.
    pub mirrors: Vec<String>,
}

/// Databases made before scans (0.2) or hand-offs (0.3) existed lack those columns: each
/// missing one is added, whichever version made the database.
fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let has = |column: &str| -> rusqlite::Result<bool> {
        conn.prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = ?1")?.exists([column])
    };
    for (column, add) in [
        ("scan_state", "ALTER TABLE tasks ADD COLUMN scan_state TEXT"),
        ("scan_detail", "ALTER TABLE tasks ADD COLUMN scan_detail TEXT"),
        ("scan_at", "ALTER TABLE tasks ADD COLUMN scan_at INTEGER"),
        ("source", "ALTER TABLE tasks ADD COLUMN source TEXT"),
        ("https_only", "ALTER TABLE tasks ADD COLUMN https_only INTEGER NOT NULL DEFAULT 0"),
        ("mirrors", "ALTER TABLE tasks ADD COLUMN mirrors TEXT NOT NULL DEFAULT '[]'"),
        ("extracted", "ALTER TABLE tasks ADD COLUMN extracted TEXT"),
        ("needs_login", "ALTER TABLE tasks ADD COLUMN needs_login INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !has(column)? {
            conn.execute_batch(add)?;
        }
    }
    Ok(())
}

pub struct Store {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS tasks (
    id          INTEGER PRIMARY KEY,
    url         TEXT NOT NULL,
    dir         TEXT NOT NULL,
    filename    TEXT,
    headers     TEXT NOT NULL DEFAULT '[]',
    checksum    TEXT,
    connections INTEGER,
    speed_limit INTEGER NOT NULL DEFAULT 0,
    priority    INTEGER NOT NULL DEFAULT 0,
    state       TEXT NOT NULL,
    size        INTEGER,
    received    INTEGER NOT NULL DEFAULT 0,
    resumable   INTEGER,
    error       TEXT,
    added_at    INTEGER NOT NULL,
    finished_at INTEGER,
    scan_state  TEXT,
    scan_detail TEXT,
    scan_at     INTEGER,
    source      TEXT,
    https_only  INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

impl Store {
    /// The database holds request headers such as cookies, so it is made
    /// readable by this user only. SQLite gives the `-wal` and `-shm` files
    /// the same mode as the database.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    pub fn insert(&self, info: &TaskInfo, spec: &TaskSpec) -> rusqlite::Result<TaskId> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO tasks (url, dir, filename, headers, checksum, connections, speed_limit, priority, state, added_at,
                                source, https_only, mirrors)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                info.url,
                info.dir,
                spec.filename,
                serde_json::to_string(&spec.headers).unwrap(),
                spec.checksum,
                spec.connections,
                info.limit as i64,
                info.priority,
                info.state.as_str(),
                info.added_at,
                info.source,
                spec.https_only,
                serde_json::to_string(&spec.mirrors).unwrap(),
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Save everything that can change while a task lives.
    pub fn update(&self, info: &TaskInfo, spec: &TaskSpec) -> rusqlite::Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE tasks SET filename = ?2, speed_limit = ?3, priority = ?4, state = ?5, size = ?6,
                 received = ?7, resumable = ?8, error = ?9, finished_at = ?10,
                 scan_state = ?11, scan_detail = ?12, scan_at = ?13, url = ?14, extracted = ?15, needs_login = ?16
             WHERE id = ?1",
            params![
                info.id,
                spec.filename,
                info.limit as i64,
                info.priority,
                info.state.as_str(),
                info.size.map(|s| s as i64),
                info.received as i64,
                info.resumable,
                info.error,
                info.finished_at,
                info.scan.as_ref().map(|r| r.state.as_str()),
                info.scan.as_ref().map(|r| r.detail.as_str()),
                info.scan.as_ref().map(|r| r.at),
                info.url,
                info.extracted,
                info.needs_login,
            ],
        )?;
        Ok(())
    }

    /// Cheap progress checkpoint for many running tasks at once.
    pub fn update_received(&self, rows: &[(TaskId, u64)]) -> rusqlite::Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached("UPDATE tasks SET received = ?2 WHERE id = ?1")?;
            for (id, received) in rows {
                stmt.execute(params![id, *received as i64])?;
            }
        }
        tx.commit()
    }

    /// Forget the saved request headers (cookies, tokens) of one download.
    pub fn clear_headers(&self, id: TaskId) -> rusqlite::Result<()> {
        self.set_headers(id, &[])
    }

    pub fn set_headers(&self, id: TaskId, headers: &[(String, String)]) -> rusqlite::Result<()> {
        let json = serde_json::to_string(headers).unwrap();
        self.conn.lock().unwrap().execute("UPDATE tasks SET headers = ?2 WHERE id = ?1", params![id, json])?;
        Ok(())
    }

    pub fn delete(&self, id: TaskId) -> rusqlite::Result<()> {
        self.conn.lock().unwrap().execute("DELETE FROM tasks WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn load_all(&self) -> rusqlite::Result<Vec<(TaskInfo, TaskSpec)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, url, dir, filename, headers, checksum, connections, speed_limit, priority, state,
                    size, received, resumable, error, added_at, finished_at, scan_state, scan_detail, scan_at,
                    source, https_only, mirrors, extracted, needs_login
             FROM tasks ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            let filename: Option<String> = r.get(3)?;
            let headers: String = r.get(4)?;
            let state: String = r.get(9)?;
            let scan_state: Option<String> = r.get(16)?;
            let scan = scan_state.as_deref().and_then(ScanState::parse).map(|state| ScanReport {
                state,
                detail: r.get::<_, Option<String>>(17).ok().flatten().unwrap_or_default(),
                at: r.get::<_, Option<i64>>(18).ok().flatten().unwrap_or(0),
            });
            let info = TaskInfo {
                id: r.get(0)?,
                url: r.get(1)?,
                dir: r.get(2)?,
                name: filename.clone(),
                state: TaskState::parse(&state).unwrap_or(TaskState::Queued),
                size: r.get::<_, Option<i64>>(10)?.map(|s| s as u64),
                received: r.get::<_, i64>(11)? as u64,
                speed: 0,
                connections: 0,
                limit: r.get::<_, i64>(7)? as u64,
                priority: r.get(8)?,
                resumable: r.get(12)?,
                error: r.get(13)?,
                added_at: r.get(14)?,
                finished_at: r.get(15)?,
                has_headers: headers != "[]",
                scan,
                source: r.get(19)?,
                mirrors: serde_json::from_str(&r.get::<_, String>(21)?).unwrap_or_default(),
                extracted: r.get(22)?,
                needs_login: r.get(23)?,
                via: None,
            };
            let spec = TaskSpec {
                filename,
                headers: serde_json::from_str(&headers).unwrap_or_default(),
                checksum: r.get(5)?,
                connections: r.get(6)?,
                https_only: r.get(20)?,
                mirrors: serde_json::from_str(&r.get::<_, String>(21)?).unwrap_or_default(),
            };
            Ok((info, spec))
        })?;
        rows.collect()
    }

    pub fn load_settings(&self) -> rusqlite::Result<Option<Settings>> {
        let conn = self.conn.lock().unwrap();
        let json: Option<String> =
            conn.query_row("SELECT value FROM settings WHERE key = 'settings'", [], |r| r.get(0)).optional()?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()))
    }

    pub fn save_settings(&self, settings: &Settings) -> rusqlite::Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO settings (key, value) VALUES ('settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [serde_json::to_string(settings).unwrap()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_database_from_0_2_opens_and_keeps_its_downloads() {
        let path = std::env::temp_dir().join(format!("hauler-migrate-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let conn = Connection::open(&path).unwrap();
            // 0.2.9's table: no source, no https_only.
            conn.execute_batch(
                "CREATE TABLE tasks (id INTEGER PRIMARY KEY, url TEXT NOT NULL, dir TEXT NOT NULL, filename TEXT,
                 headers TEXT NOT NULL DEFAULT '[]', checksum TEXT, connections INTEGER, speed_limit INTEGER NOT NULL
                 DEFAULT 0, priority INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL, size INTEGER, received INTEGER
                 NOT NULL DEFAULT 0, resumable INTEGER, error TEXT, added_at INTEGER NOT NULL, finished_at INTEGER,
                 scan_state TEXT, scan_detail TEXT, scan_at INTEGER);
                 INSERT INTO tasks (url, dir, state, added_at) VALUES ('https://a.example/x', '/tmp', 'completed', 1);",
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let (info, spec) = store.load_all().unwrap().pop().unwrap();
        assert_eq!((info.source, spec.https_only), (None, false));
        std::fs::remove_file(&path).unwrap();
    }

    fn info() -> TaskInfo {
        TaskInfo {
            id: 0,
            url: "https://example.com/a.iso".into(),
            dir: "/tmp".into(),
            name: None,
            state: TaskState::Queued,
            size: None,
            received: 0,
            speed: 0,
            connections: 0,
            limit: 0,
            priority: 0,
            resumable: None,
            error: None,
            added_at: 1,
            finished_at: None,
            has_headers: false,
            scan: None,
            source: Some("romforge".into()),
            mirrors: Vec::new(),
            extracted: None,
            needs_login: false,
            via: None,
        }
    }

    #[test]
    fn database_files_are_private() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("hauler-store-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("hauler.db");
        // An existing world-readable database is tightened too.
        std::fs::write(&path, b"").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let store = Store::open(&path).unwrap();
        store.insert(&info(), &TaskSpec::default()).unwrap();
        for f in ["hauler.db", "hauler.db-wal"] {
            assert_eq!(std::fs::metadata(dir.join(f)).unwrap().mode() & 0o777, 0o600, "{f}");
        }
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn round_trips_tasks_and_settings() {
        let store = Store::in_memory().unwrap();
        let spec = TaskSpec { headers: vec![("Cookie".into(), "a=b".into())], ..Default::default() };
        let id = store.insert(&info(), &spec).unwrap();

        let mut task = info();
        task.id = id;
        task.state = TaskState::Paused;
        task.size = Some(10);
        task.name = Some("a.iso".into());
        store.update(&task, &TaskSpec { filename: Some("a.iso".into()), ..spec }).unwrap();
        store.update_received(&[(id, 5)]).unwrap();

        let (loaded, spec) = store.load_all().unwrap().pop().unwrap();
        assert_eq!(loaded.state, TaskState::Paused);
        assert_eq!(loaded.received, 5);
        assert_eq!(loaded.name.as_deref(), Some("a.iso"));
        assert_eq!(loaded.source.as_deref(), Some("romforge"), "the source survives a restart");
        assert_eq!(spec.headers, vec![("Cookie".to_string(), "a=b".to_string())]);

        let settings = Settings {
            max_active: 3,
            connections: 8,
            global_limit: 0,
            download_dir: "/tmp".into(),
            pause_on_metered: true,
            history_days: 0,
            scrub_headers: true,
            https_only: false,
            min_free: 0,
            scan_downloads: true,
            handoff_apps: hauler_ipc::Handoff::Headless,
            handoff_browser: hauler_ipc::Handoff::Headless,
            handoff_system: hauler_ipc::Handoff::Off,
            proxy: "socks5h://127.0.0.1:9050".into(),
            categories: false,
            quiet_hours: "23:00-07:00".into(),
            quiet_limit: 1024,
            extract: true,
            when_done: "suspend".into(),
        };
        store.save_settings(&settings).unwrap();
        assert_eq!(store.load_settings().unwrap(), Some(settings));
    }
}
