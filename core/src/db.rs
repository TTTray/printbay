// SPDX-License-Identifier: AGPL-3.0-or-later
use anyhow::Result;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;

pub struct Db(pub Mutex<Connection>);

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS users(
  id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, pass TEXT NOT NULL,
  totp TEXT NOT NULL, totp_step INTEGER NOT NULL DEFAULT 0, uuid TEXT NOT NULL,
  recovery TEXT NOT NULL DEFAULT '[]', api_key TEXT NOT NULL UNIQUE, created INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS passkeys(
  id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  label TEXT NOT NULL, data TEXT NOT NULL, created INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sessions(
  hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created INTEGER NOT NULL, seen INTEGER NOT NULL, ip TEXT NOT NULL, agent TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS printers(id TEXT PRIMARY KEY, pos INTEGER NOT NULL, cfg TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files(
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL,
  added INTEGER NOT NULL, meta TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS queue(
  id INTEGER PRIMARY KEY, printer TEXT NOT NULL, file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  pos INTEGER NOT NULL, not_before INTEGER NOT NULL DEFAULT 0, copies INTEGER NOT NULL DEFAULT 1,
  opts TEXT NOT NULL DEFAULT '{}', state TEXT NOT NULL DEFAULT 'waiting', note TEXT NOT NULL DEFAULT '');
CREATE TABLE IF NOT EXISTS history(
  id INTEGER PRIMARY KEY, printer TEXT NOT NULL, ext TEXT NOT NULL, file TEXT NOT NULL, status TEXT NOT NULL,
  started INTEGER NOT NULL, ended INTEGER, print_s REAL NOT NULL DEFAULT 0, filament_mm REAL NOT NULL DEFAULT 0,
  weight_g REAL NOT NULL DEFAULT 0, UNIQUE(printer, ext));
CREATE INDEX IF NOT EXISTS history_started ON history(started DESC);
CREATE TABLE IF NOT EXISTS timelapses(
  id INTEGER PRIMARY KEY, printer TEXT NOT NULL, title TEXT NOT NULL, path TEXT NOT NULL,
  created INTEGER NOT NULL, frames INTEGER NOT NULL, size INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS audit(
  id INTEGER PRIMARY KEY, at INTEGER NOT NULL, who TEXT NOT NULL, ip TEXT NOT NULL,
  printer TEXT NOT NULL, action TEXT NOT NULL, ok INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS spools(
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, material TEXT NOT NULL, color TEXT NOT NULL, price REAL NOT NULL,
  weight_g REAL NOT NULL, used_g REAL NOT NULL, printer TEXT NOT NULL, slot TEXT NOT NULL, added INTEGER NOT NULL, archived INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS care(
  id INTEGER PRIMARY KEY, printer TEXT NOT NULL, name TEXT NOT NULL, every_h REAL NOT NULL,
  done_h REAL NOT NULL, done_at INTEGER NOT NULL, told INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS push(
  id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, endpoint TEXT NOT NULL UNIQUE,
  p256dh TEXT NOT NULL, auth TEXT NOT NULL, label TEXT NOT NULL, created INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS agents(id INTEGER PRIMARY KEY, name TEXT NOT NULL, hash TEXT NOT NULL UNIQUE, created INTEGER NOT NULL, seen INTEGER NOT NULL);
"#;
/// Columns added since the first version.
const ADDED: &[(&str, &str, &str)] = &[
    ("files", "folder", "TEXT NOT NULL DEFAULT ''"), ("files", "mtime", "INTEGER NOT NULL DEFAULT 0"),
    ("users", "role", "TEXT NOT NULL DEFAULT 'full'"),
    ("history", "material", "TEXT NOT NULL DEFAULT ''"), ("history", "reason", "TEXT NOT NULL DEFAULT ''"), ("history", "note", "TEXT NOT NULL DEFAULT ''"),
    ("history", "layer", "INTEGER"), ("history", "layers", "INTEGER"), ("history", "progress", "REAL"), ("history", "temps", "TEXT NOT NULL DEFAULT ''"),
    ("history", "snap", "TEXT NOT NULL DEFAULT ''"), ("history", "price_kg", "REAL"), ("history", "settled", "INTEGER NOT NULL DEFAULT 0"),
];

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let c = Connection::open(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA cache_size=-1024; PRAGMA busy_timeout=3000;")?;
        c.execute_batch(SCHEMA)?;
        for (t, n, kind) in ADDED {
            if c.query_row("SELECT 1 FROM pragma_table_info(?1) WHERE name=?2", [t, n], |_| Ok(())).optional()?.is_none() { c.execute_batch(&format!("ALTER TABLE {t} ADD COLUMN {n} {kind}"))?; }
        }
        // An older page saved the external spool under this name.
        c.execute("UPDATE spools SET slot='' WHERE slot='NaN'", [])?;
        Ok(Self(Mutex::new(c)))
    }
    pub fn get<T: DeserializeOwned>(&self, k: &str) -> Option<T> {
        let s: Option<String> =
            self.0.lock().query_row("SELECT v FROM kv WHERE k=?1", [k], |r| r.get(0)).optional().ok().flatten();
        s.and_then(|s| serde_json::from_str(&s).ok())
    }
    /// For code that already holds the connection.
    pub fn get_with<T: DeserializeOwned>(&self, c: &Connection, k: &str) -> Option<T> {
        let s: Option<String> = c.query_row("SELECT v FROM kv WHERE k=?1", [k], |r| r.get(0)).optional().ok().flatten();
        s.and_then(|s| serde_json::from_str(&s).ok())
    }
    pub fn set<T: Serialize>(&self, k: &str, v: &T) -> Result<()> {
        self.0.lock().execute(
            "INSERT INTO kv(k,v) VALUES(?1,?2) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            params![k, serde_json::to_string(v)?],
        )?;
        Ok(())
    }
    pub fn audit(&self, who: &str, ip: &str, printer: &str, action: &str, ok: bool) {
        // Some of this comes from people who are not signed in.
        let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
        let (who, ip, printer, action) = (cut(who, 60), cut(ip, 60), cut(printer, 40), cut(action, 400));
        let c = self.0.lock();
        let _ = c.execute(
            "INSERT INTO audit(at,who,ip,printer,action,ok) VALUES(?1,?2,?3,?4,?5,?6)",
            params![crate::model::now(), who, ip, printer, action, ok],
        );
        let _ = c.execute("DELETE FROM audit WHERE id <= (SELECT MAX(id) FROM audit) - 20000", []);
    }
}
