use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

pub type Result<T> = std::result::Result<T, Error>;
pub type Reply = Result<Json<Value>>;
#[derive(Debug)]
pub struct Error(pub StatusCode, pub &'static str);
pub const BAD: Error = Error(StatusCode::UNPROCESSABLE_ENTITY, "invalid input");
pub const MISSING: Error = Error(StatusCode::NOT_FOUND, "not found");
pub const CONFLICT: Error = Error(StatusCode::CONFLICT, "conflict");
pub const AUTH: Error = Error(StatusCode::UNAUTHORIZED, "authentication required");
pub const DENIED: Error = Error(StatusCode::FORBIDDEN, "not permitted");
pub const BUSY: Error = Error(StatusCode::TOO_MANY_REQUESTS, "try again later");
pub const LARGE: Error = Error(StatusCode::PAYLOAD_TOO_LARGE, "size limit exceeded");
pub const INTERNAL: Error = Error(StatusCode::INTERNAL_SERVER_ERROR, "storage error");
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::QueryReturnedNoRows => MISSING,
            rusqlite::Error::SqliteFailure(ref err, _)
                if err.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                CONFLICT
            }
            _ => {
                eprintln!("database error: {:?}", e.sqlite_error_code());
                INTERNAL
            }
        }
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        eprintln!("storage I/O: {:?}", e.kind());
        INTERNAL
    }
}
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub fn hex(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        write!(out, "{byte:02x}").unwrap();
    }
    out
}
pub fn sha(data: impl AsRef<[u8]>) -> String {
    hex(&Sha256::digest(data))
}
pub fn token() -> Result<String> {
    let mut rand = [0u8; 32];
    getrandom::fill(&mut rand).map_err(|_| INTERNAL)?;
    Ok(hex(&rand))
}
pub fn event(db: &Connection, actor: &str, action: &str, subject: &str) -> Result<()> {
    db.execute(
        "INSERT INTO events(at,actor,action,subject) VALUES(?,?,?,?)",
        params![now(), actor, action, subject],
    )?;
    Ok(())
}
pub fn rows<P: rusqlite::Params>(db: &Connection, sql: &str, p: P) -> Result<Vec<Value>> {
    let mut st = db.prepare(sql)?;
    let names: Vec<_> = st.column_names().map(str::to_string).collect();
    let mut query = st.query(p)?;
    let mut out = vec![];
    while let Some(r) = query.next()? {
        let mut obj = json!({});
        for (idx, name) in names.iter().enumerate() {
            use rusqlite::types::ValueRef;
            obj[name] = match r.get_ref(idx)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Text(t) => json!(std::str::from_utf8(t).map_err(|_| INTERNAL)?),
                _ => return Err(INTERNAL),
            };
        }
        out.push(obj);
    }
    Ok(out)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub title: String,
    pub footer: String,
    pub logo: String,
    pub max_connections: u32,
    pub per_ip: u32,
    pub mbps: u32,
    pub ip_mbps: u32,
    pub connection_mbps: u32,
    pub api_rps: u32,
    pub api_ip_rps: u32,
    pub api_ip_burst: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            title: "DN7".into(),
            footer: "DN7 Distribution".into(),
            logo: String::new(),
            max_connections: 0,
            per_ip: 12,
            mbps: 100,
            ip_mbps: 30,
            connection_mbps: 24,
            api_rps: 0,
            api_ip_rps: 20,
            api_ip_burst: 50,
        }
    }
}
pub fn settings(db: &Connection) -> Result<Settings> {
    // Ignore the retired link in stored JSON only. Keep admin request validation strict.
    let s: String = db.query_row(
        "SELECT json_remove(settings, '$.github') FROM site WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    serde_json::from_str(&s).map_err(|_| INTERNAL)
}
pub fn directory(path: &Path) -> Result<()> {
    if !path.exists() {
        let mut b = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        b.create(path)?;
    }
    if !path.symlink_metadata()?.is_dir() {
        return Err(BAD);
    }
    Ok(())
}
pub fn existing_file(path: &Path) -> Result<File> {
    if !path.symlink_metadata()?.is_file() {
        return Err(BAD);
    }
    Ok(File::open(path)?)
}
/// Keep multi-query reads on one consistent WAL snapshot per request.
pub struct Readers(Vec<Mutex<Connection>>);
impl Readers {
    pub fn open(root: &Path) -> Result<Self> {
        let mut readers = Vec::new();
        for _ in 0..4 {
            let db = Connection::open_with_flags(
                root.join("distribution.sqlite3"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
            readers.push(Mutex::new(db));
        }
        Ok(Self(readers))
    }

    pub fn run<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut db = match self.0.iter().find_map(|slot| slot.try_lock().ok()) {
            Some(db) => db,
            None => self.0[0].lock().map_err(|_| INTERNAL)?,
        };
        let tx = db.transaction()?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }
}

fn lock_file(path: &Path) -> Result<File> {
    if path.is_symlink() {
        return Err(BAD);
    }
    Ok(File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

#[derive(PartialEq)]
enum OpenMode {
    Normal,
    Cleanup,
    Migrate,
}

const RELEASE: &str = concat!("v", env!("CARGO_PKG_VERSION"));
const INCOMPATIBLE: Error = Error(StatusCode::CONFLICT, "incompatible database release");
const MIGRATE: Error = Error(
    StatusCode::CONFLICT,
    "database upgrade requires a backup and explicit migrate --config before startup",
);

fn release(tag: &str) -> Result<semver::Version> {
    semver::Version::parse(tag.strip_prefix('v').ok_or(INCOMPATIBLE)?).map_err(|_| INCOMPATIBLE)
}

fn has_draft_policy(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('auth_policy') WHERE name='require_dn7_id')",
        [],
        |r| r.get(0),
    )?)
}
fn upgrade_release(db: &Connection, legacy: bool) -> Result<()> {
    if legacy {
        db.execute_batch(include_str!("v0.1.11.sql"))?;
        db.execute("INSERT INTO distribution_version VALUES(1,?)", [RELEASE])?;
    } else {
        // The pre-release v0.1.11 draft used the same label with a local-login switch.
        // Consolidate it only during explicit migration, retaining identity records.
        if has_draft_policy(db)? {
            db.execute_batch("DROP TABLE IF EXISTS sessions;
                DROP TABLE IF EXISTS admin;
                ALTER TABLE auth_policy DROP COLUMN require_dn7_id;
                ALTER TABLE auth_policy DROP COLUMN admin_group;
                ALTER TABLE auth_policy ADD COLUMN environment TEXT CHECK(environment IN ('production','debug'));
                UPDATE auth_policy SET environment='production' WHERE issuer IS NOT NULL OR client_digest IS NOT NULL;
                CREATE TABLE admin_access_groups(group_id TEXT PRIMARY KEY NOT NULL);")?;
        }
        db.execute(
            "UPDATE distribution_version SET version=? WHERE id=1",
            [RELEASE],
        )?;
    }
    Ok(())
}

// Reclaim and cleanup can run back to back. A concurrently spawned process
// may keep a copy of the open file description until exec closes its descriptors.
pub(crate) struct MaintenanceLock(File);

impl Drop for MaintenanceLock {
    fn drop(&mut self) {
        if self.0.unlock().is_err() {
            eprintln!("maintenance lock release deferred until close");
        }
    }
}

pub struct Store {
    pub root: PathBuf,
    pub conn: Mutex<Connection>,
    _guard: File,
    pub online: bool,
}
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        Self::connect(root, OpenMode::Normal)
    }

    pub fn maintenance_lock(root: &Path) -> Result<MaintenanceLock> {
        let file = lock_file(&root.join("maintenance.lock"))?;
        file.try_lock()
            .map_err(|_| Error(StatusCode::CONFLICT, "maintenance in progress"))?;
        Ok(MaintenanceLock(file))
    }

    pub fn for_cleanup(root: &Path) -> Result<Self> {
        if !root.join("distribution.sqlite3").is_file() {
            return Err(MISSING);
        }
        Self::connect(root, OpenMode::Cleanup)
    }

    pub fn migrate(root: &Path) -> Result<()> {
        if !root.join("distribution.sqlite3").is_file() {
            return Err(MISSING);
        }
        let _maintenance = Self::maintenance_lock(root)?;
        Self::connect(root, OpenMode::Migrate)?;
        Ok(())
    }

    fn connect(root: &Path, mode: OpenMode) -> Result<Self> {
        directory(root)?;
        let guard = lock_file(&root.join("site.lock"))?;
        let online = match guard.try_lock() {
            Ok(()) => false,
            Err(fs::TryLockError::WouldBlock) if mode == OpenMode::Cleanup => true,
            Err(_) => return Err(Error(StatusCode::CONFLICT, "data directory is busy")),
        };
        let path = root.join("distribution.sqlite3");
        let new = !path.exists();
        if path.is_symlink() {
            return Err(BAD);
        }
        if new && mode == OpenMode::Migrate {
            return Err(MISSING);
        }
        let mut db = Connection::open(&path)?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA trusted_schema=OFF;",
        )?;
        if new {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.execute_batch(include_str!("v2.sql"))?;
            tx.execute_batch(include_str!("v3.sql"))?;
            tx.execute_batch(include_str!("v4.sql"))?;
            upgrade_release(&tx, true)?;
            crate::signing::initialize(&tx, root)?;
            tx.commit()?;
        }
        let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if app != 0x444E3744 || !matches!(version, 0..=4) {
            return Err(Error(
                StatusCode::CONFLICT,
                "incompatible database, use a fresh DN7 Distribution data directory",
            ));
        }
        // Both layouts used schema v1. Reject the old mandatory column
        // before serving requests that cannot insert a project.
        if db
            .prepare("SELECT * FROM projects LIMIT 0")?
            .column_names()
            .any(|name| name == "description")
        {
            return Err(Error(
                StatusCode::CONFLICT,
                "obsolete projects.description column, see the deployment guide before upgrading",
            ));
        }
        let legacy = version != 0;
        let needs_upgrade = if legacy {
            true
        } else {
            let saved: String = db
                .query_row(
                    "SELECT version FROM distribution_version WHERE id=1",
                    [],
                    |r| r.get(0),
                )
                .map_err(|_| INCOMPATIBLE)?;
            match release(&saved)?.cmp_precedence(&release(RELEASE)?) {
                std::cmp::Ordering::Greater => return Err(INCOMPATIBLE),
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Equal => saved != RELEASE || has_draft_policy(&db)?,
            }
        };
        if needs_upgrade && mode != OpenMode::Migrate {
            return Err(MIGRATE);
        }
        let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if mode != "wal" {
            return Err(Error(StatusCode::CONFLICT, "WAL unavailable"));
        }
        settings(&db)?;
        for n in ["staging", "releases", "uploads"] {
            directory(&root.join(n))?;
        }
        if needs_upgrade {
            let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if version == 1 {
                tx.execute_batch(include_str!("v2.sql"))?;
            }
            if legacy && version < 3 {
                tx.execute_batch(include_str!("v3.sql"))?;
            }
            if legacy && version < 4 {
                crate::signing::upgrade(&tx, root, version)?;
            }
            upgrade_release(&tx, legacy)?;
            let valid: bool = tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |r| r.get(0),
            )?;
            if !valid {
                return Err(INTERNAL);
            }
            tx.commit()?;
        }
        Ok(Self {
            root: root.to_owned(),
            conn: Mutex::new(db),
            _guard: guard,
            online,
        })
    }
}
// Only live operations retain their per-resource mutex.
#[derive(Default)]
pub struct KeyedLocks(
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>,
);
impl KeyedLocks {
    // After a release row is deleted, only operations that already held
    // this lock could still create or move its directory.
    pub fn active(&self, id: &str) -> Result<bool> {
        Ok(self
            .0
            .lock()
            .map_err(|_| INTERNAL)?
            .get(id)
            .is_some_and(|lock| lock.strong_count() > 0))
    }

    pub async fn acquire(&self, id: &str) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        use std::sync::{Arc, Weak};
        let lock = {
            let mut map = self.0.lock().map_err(|_| INTERNAL)?;
            map.retain(|_, lock| lock.strong_count() != 0);
            match map.get(id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(tokio::sync::Mutex::new(()));
                    map.insert(id.to_owned(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        Ok(lock.lock_owned().await)
    }
}
pub struct Inner {
    pub provider: Option<crate::oidc::Provider>,
    pub readers: Readers,
    pub catalog: arc_swap::ArcSwapOption<crate::public::Catalog>,
    pub refresh: Mutex<()>,
    pub store: Store,
    pub server: crate::config::Server,
    pub proxy: std::sync::RwLock<crate::proxy::Policy>,
    pub traffic: crate::download::Traffic,
    pub uploads: crate::releases::UploadSlots,
    pub batches: KeyedLocks,
}
#[derive(Clone)]
pub struct Site(pub Arc<Inner>);

#[cfg(test)]
impl Site {
    /// A concurrent process launch can briefly inherit the open file description
    /// until exec. Unlock explicitly after the fixture's last request has ended.
    pub(crate) fn close_for_restart(self) {
        let site = Arc::into_inner(self.0).expect("fixture still has active requests");
        drop(site.readers);
        drop(site.store.conn);
        site.store._guard.unlock().expect("release fixture lock");
    }
}
impl std::ops::Deref for Site {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
enum Refresh {
    All,
    Settings,
}

impl Site {
    pub fn catalog_change<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let value = self.db(f)?;
        self.refresh_catalog()?;
        Ok(value)
    }

    pub fn settings_change<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let value = self.db(f)?;
        self.reload(Refresh::Settings)?;
        Ok(value)
    }

    pub fn refresh_catalog(&self) -> Result<()> {
        self.reload(Refresh::All)
    }

    fn reload(&self, refresh: Refresh) -> Result<()> {
        tokio::task::block_in_place(|| {
            // Serialize reloads so an older snapshot can never replace a newer one.
            let _guard = self.refresh.lock().map_err(|_| INTERNAL)?;
            let previous = self.catalog.load_full();
            // Read committed settings under the same refresh lock as publications.
            // If a prior refresh failed, recover from SQLite instead of reusing stale data.
            let result = self.readers.run(|db| match (refresh, previous.as_deref()) {
                (Refresh::Settings, Some(old)) => old.with_settings(db),
                (_, old) => crate::public::Catalog::load(db, old),
            });
            // Fail closed after a committed takedown. The background task retries.
            let catalog = result.inspect_err(|_| self.catalog.store(None))?;
            self.catalog.store(Some(Arc::new(catalog)));
            Ok(())
        })
    }

    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        tokio::task::block_in_place(|| self.readers.run(f))
    }

    pub fn db<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        tokio::task::block_in_place(|| {
            let mut conn = self.store.conn.lock().map_err(|_| INTERNAL)?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let result = f(&tx)?;
            tx.commit()?;
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retired_github_link_is_ignored_only_when_reading_stored_settings() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE site (id INTEGER PRIMARY KEY, settings TEXT)")
            .unwrap();
        let old = r#"{"title":"Private site","github":"https://example.org","mbps":73}"#;
        db.execute("INSERT INTO site VALUES (1, ?)", [old]).unwrap();
        let saved = settings(&db).unwrap();
        assert_eq!(saved.title, "Private site");
        assert_eq!(saved.mbps, 73);
        assert!(serde_json::to_value(saved).unwrap().get("github").is_none());
        assert!(serde_json::from_str::<Settings>(old).is_err());
        db.execute("UPDATE site SET settings=?", [r#"{"unknown":true}"#])
            .unwrap();
        assert!(settings(&db).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn maintenance_ends_even_when_another_descriptor_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let guard = Store::maintenance_lock(dir.path()).unwrap();
        // Model a concurrent command still between fork and exec.
        let inherited = guard.0.try_clone().unwrap();
        assert!(Store::maintenance_lock(dir.path()).is_err());
        drop(guard);
        let next = Store::maintenance_lock(dir.path()).unwrap();
        drop(inherited);
        assert!(Store::maintenance_lock(dir.path()).is_err());
        drop(next);
        assert!(Store::maintenance_lock(dir.path()).is_ok());
    }
    #[test]
    fn readers_keep_consistent_snapshots_across_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let readers = Readers::open(dir.path()).unwrap();
        let traffic = |db: &Connection| -> Result<i64> {
            Ok(db.query_row("SELECT traffic FROM site", [], |r| r.get(0))?)
        };
        readers
            .run(|db| {
                assert_eq!(traffic(db)?, 0);
                assert!(db.execute("UPDATE site SET traffic=1", []).is_err());
                let writer = store.conn.lock().unwrap();
                writer.execute("UPDATE site SET traffic=2", [])?;
                assert_eq!(traffic(db)?, 0);
                assert_eq!(readers.run(traffic)?, 2);
                Ok(())
            })
            .unwrap();
        assert_eq!(readers.run(traffic).unwrap(), 2);
    }
}
