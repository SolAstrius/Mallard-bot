use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension};
use tokio::sync::Mutex;

use super::{
    ChabaniRow, ChatPack, CrowdQuery, DbError, MusicLinkRecord, MusicShare, NixOptRow, NixPkgRow,
    PondCrowd, PondRow, TaughtReply, Watch,
};

type DbResult<T> = std::result::Result<T, DbError>;

#[derive(Clone)]
pub struct SqliteDb {
    conn: Arc<Mutex<Connection>>,
}

/// Bring pre-typed-features databases up to the current `chat_features`
/// shape: ensure a `value TEXT` column exists, backfilled from the legacy
/// `enabled INTEGER` if present. Idempotent — safe to call on every open.
fn migrate_chat_features_to_typed(conn: &Connection) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(chat_features)")?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    drop(stmt);

    let has_value = cols.iter().any(|c| c == "value");
    let has_enabled = cols.iter().any(|c| c == "enabled");

    if !has_value {
        // Pre-typed schema: add the column, then backfill from `enabled`.
        conn.execute(
            "ALTER TABLE chat_features ADD COLUMN value TEXT NOT NULL DEFAULT 'on'",
            [],
        )?;
        if has_enabled {
            conn.execute(
                "UPDATE chat_features SET value = CASE enabled WHEN 1 THEN 'on' ELSE 'off' END",
                [],
            )?;
        }
    }
    // The legacy `enabled INTEGER NOT NULL` column has no default, so any
    // INSERT that omits it (which is what new code does) fails the NOT NULL
    // constraint. SQLite 3.35+ supports DROP COLUMN — use it to retire the
    // legacy column outright now that `value` is authoritative.
    if has_enabled {
        conn.execute("ALTER TABLE chat_features DROP COLUMN enabled", [])?;
    }
    Ok(())
}

const SCHEMA: &str = "
-- Legacy per-(chat,user) session log. Untouched by current code; kept so
-- deployed databases stay loadable. The active log is `cha_chabani` below.
CREATE TABLE IF NOT EXISTS cha_sessions (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id      INTEGER NOT NULL,
    user_id      INTEGER NOT NULL,
    user_name    TEXT    NOT NULL,
    tea          TEXT    NOT NULL,
    started_at   INTEGER NOT NULL,
    ended_at     INTEGER NOT NULL,
    duration_s   INTEGER NOT NULL,
    steeps       INTEGER NOT NULL,
    auto_closed  INTEGER NOT NULL,
    notes        TEXT    NOT NULL
);

-- A closed chabani — the unit of the redesigned tea subsystem. One row per
-- *teapot* (not per participant); participants live in the JSON column so we
-- don't denormalize a shared object across N rows. `notes` is an array of
-- `{u: user_id, t: text}` records attributing each note to its author.
-- `origin_chat_id` is the chat where the chabani was first opened.
CREATE TABLE IF NOT EXISTS cha_chabani (
    id              TEXT    PRIMARY KEY,
    label           TEXT    NOT NULL,
    origin_chat_id  INTEGER NOT NULL,
    started_at      INTEGER NOT NULL,
    ended_at        INTEGER NOT NULL,
    duration_s      INTEGER NOT NULL,
    sips            INTEGER NOT NULL,
    auto_closed     INTEGER NOT NULL,
    notes           TEXT    NOT NULL,
    participants    TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cha_chabani_chat_ended
    ON cha_chabani(origin_chat_id, ended_at DESC);

-- Per-chat tea visibility. Off by default — the bot only surfaces a chat's
-- chabani events to outside observers (via `/cha world` and `/sip` echo)
-- when the chat has explicitly opted in. DMs are treated as always-on at
-- the handler layer.
CREATE TABLE IF NOT EXISTS cha_chat_settings (
    chat_id   INTEGER PRIMARY KEY,
    tea_aware INTEGER NOT NULL DEFAULT 0,
    set_at    INTEGER NOT NULL
);

-- Nixpkgs / NixOS options local catalog. Populated by a background task
-- that downloads channels.nixos.org snapshots. FTS5 for query-time search.
CREATE VIRTUAL TABLE IF NOT EXISTS nix_pkg USING fts5(
    attr_name, pname, version, description, long_description, main_program,
    tokenize = 'unicode61 remove_diacritics 2'
);

-- Sibling table for metadata we don't search on: homepage, license, source
-- position, platforms, maintainers, health flags. Joined to nix_pkg by
-- attr_name. Refilled in the same transaction as nix_pkg.
CREATE TABLE IF NOT EXISTS nix_pkg_extra (
    attr_name   TEXT PRIMARY KEY,
    homepage    TEXT NOT NULL,
    license     TEXT NOT NULL,
    position    TEXT NOT NULL,
    platforms   TEXT NOT NULL,
    maintainers TEXT NOT NULL,
    broken      INTEGER NOT NULL,
    insecure    INTEGER NOT NULL,
    unfree      INTEGER NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS nix_opt USING fts5(
    name, type_, default_, description,
    tokenize = 'unicode61 remove_diacritics 2'
);

-- Single-row key/value table for catalog metadata.
CREATE TABLE IF NOT EXISTS nix_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Maps render-input hashes to Telegram `file_id`s so we don't re-render
-- and re-upload the same source. Used by inline-mode photo answers, which
-- *only* accept already-uploaded files (no public URL host on our side).
-- `file_ids_json` is a JSON array — multi-page renders cache every page.
CREATE TABLE IF NOT EXISTS render_cache (
    doc_hash      TEXT PRIMARY KEY,
    file_ids_json TEXT NOT NULL,
    created       INTEGER NOT NULL,
    hits          INTEGER NOT NULL DEFAULT 0
);

-- Per-user opt-in for the rich inline-query handler. Missing row → user
-- gets the legacy creature response on inline queries; presence → query
-- string is parsed and dispatched. Per-user (not per-chat) because inline
-- mode follows the user across chats.
CREATE TABLE IF NOT EXISTS inline_opt_in (
    user_id INTEGER PRIMARY KEY,
    since   INTEGER NOT NULL
);

-- Per-chat per-feature toggle. Missing row → use the in-code default for that
-- feature name. `value` is the stored value as a string; the in-code registry
-- (`crate::features::FEATURES`) declares each flag's type (bool / int / enum)
-- and the resolver parses on read. The legacy `enabled INTEGER` column may
-- exist on pre-typed-features databases; `Db::open` runs a migration that
-- backfills `value` from it if needed.
CREATE TABLE IF NOT EXISTS chat_features (
    chat_id INTEGER NOT NULL,
    feature TEXT    NOT NULL,
    value   TEXT    NOT NULL DEFAULT 'on',
    PRIMARY KEY (chat_id, feature)
);

-- (user, chat) presence map populated from any message we see. Drives
-- `/cha world` (which chats a participant is in) and the `/sip` echo
-- fan-out (which chats receive a sip announcement). `last_seen` lets
-- future code threshold out long-dormant memberships.
CREATE TABLE IF NOT EXISTS user_membership (
    user_id   INTEGER NOT NULL,
    chat_id   INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    user_name TEXT    NOT NULL,
    PRIMARY KEY (user_id, chat_id)
);

CREATE INDEX IF NOT EXISTS idx_user_membership_user
    ON user_membership(user_id);

CREATE TABLE IF NOT EXISTS music_links (
    id               INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id          INTEGER NOT NULL,
    message_id       INTEGER NOT NULL,
    user_id          INTEGER,
    source_url       TEXT    NOT NULL,
    source_host      TEXT    NOT NULL,
    service          TEXT    NOT NULL,
    songlink_url     TEXT,
    entity_unique_id TEXT,
    status           TEXT    NOT NULL,
    error            TEXT,
    created_at       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_music_links_chat_created
    ON music_links(chat_id, created_at DESC);

CREATE TABLE IF NOT EXISTS chat_packs (
    chat_id    INTEGER PRIMARY KEY,
    name       TEXT   NOT NULL,
    title      TEXT   NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS taught_replies (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id    INTEGER NOT NULL,
    phrase     TEXT   NOT NULL,
    reply      TEXT   NOT NULL,
    kind       TEXT   NOT NULL,
    rate       INTEGER NOT NULL DEFAULT 1,
    user_id    INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (chat_id, phrase, reply)
);

CREATE TABLE IF NOT EXISTS music_digests (
    chat_id INTEGER PRIMARY KEY,
    sent_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS watches (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id       INTEGER NOT NULL,
    kind          TEXT   NOT NULL,
    target        TEXT   NOT NULL,
    record_type   TEXT   NOT NULL,
    last_value    TEXT   NOT NULL,
    pending_value TEXT,
    user_id       INTEGER NOT NULL,
    created_at    INTEGER NOT NULL,
    UNIQUE (chat_id, kind, target, record_type)
);

CREATE TABLE IF NOT EXISTS pond_players (
    user_id    INTEGER PRIMARY KEY,
    step       INTEGER NOT NULL DEFAULT 0,
    state      TEXT   NOT NULL,
    pending    TEXT,
    place      TEXT   NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS pond_gifts (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    INTEGER NOT NULL,
    item       TEXT   NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pond_gifts_user ON pond_gifts(user_id, id);

-- Legacy per-user opt-in for the original gossip prototype. No longer read
-- or written; replaced by per-chat `cha_chat_settings.tea_aware`. Kept so
-- deployed databases stay loadable.
CREATE TABLE IF NOT EXISTS cha_gossip_optin (
    user_id INTEGER PRIMARY KEY,
    enabled INTEGER NOT NULL
);
";

/// `music_links.title` arrived after the table did.
fn add_music_link_title(conn: &Connection) -> rusqlite::Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('music_links') WHERE name = 'title')",
        [],
        |r| r.get(0),
    )?;
    if !exists {
        conn.execute("ALTER TABLE music_links ADD COLUMN title TEXT", [])?;
    }
    Ok(())
}

impl SqliteDb {
    async fn with_conn<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> DbResult<T> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || f(&conn.blocking_lock()).map_err(DbError::from))
            .await
            .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub fn open(path: &Path) -> DbResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        migrate_chat_features_to_typed(&conn)?;
        add_music_link_title(&conn)?;
        conn.execute_batch(super::RENAME_TRIGGER_FLAGS)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Persist a closed chabani. One row per teapot — participants and notes
    /// are JSON columns (see [`ChabaniRow`] for the shape).
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_chabani(
        &self,
        id: String,
        label: String,
        origin_chat_id: i64,
        started_at: i64,
        ended_at: i64,
        duration_s: i64,
        sips: i64,
        auto_closed: bool,
        notes_json: String,
        participants_json: String,
    ) -> DbResult<()> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "INSERT INTO cha_chabani
                 (id, label, origin_chat_id, started_at, ended_at,
                  duration_s, sips, auto_closed, notes, participants)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                rusqlite::params![
                    id,
                    label,
                    origin_chat_id,
                    started_at,
                    ended_at,
                    duration_s,
                    sips,
                    if auto_closed { 1 } else { 0 },
                    notes_json,
                    participants_json,
                ],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Most recent `limit` closed chabani for a chat, newest first. Scoped to
    /// the chabani's *origin* chat — a chabani started in chat A and joined
    /// from chat B shows up in A's `/cha last`, not B's.
    pub async fn tail_chabani_by_origin(
        &self,
        chat_id: i64,
        limit: i64,
    ) -> DbResult<Vec<ChabaniRow>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt = conn.prepare(
                "SELECT id, label, origin_chat_id, started_at, duration_s,
                        sips, auto_closed, notes, participants
                 FROM cha_chabani
                 WHERE origin_chat_id = ?1
                 ORDER BY ended_at DESC
                 LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![chat_id, limit], |row| {
                    Ok(ChabaniRow {
                        id: row.get(0)?,
                        label: row.get(1)?,
                        origin_chat_id: row.get(2)?,
                        started_at: row.get(3)?,
                        duration_s: row.get(4)?,
                        sips: row.get(5)?,
                        auto_closed: row.get::<_, i64>(6)? != 0,
                        notes_json: row.get(7)?,
                        participants_json: row.get(8)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
            Ok::<_, DbError>(rows)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    // ---------- nix catalog ----------

    pub async fn nix_meta_get(&self, key: &str) -> DbResult<Option<String>> {
        let conn = self.conn.clone();
        let key = key.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt = conn.prepare("SELECT value FROM nix_meta WHERE key = ?1")?;
            let mut rows = stmt.query(rusqlite::params![key])?;
            if let Some(row) = rows.next()? {
                Ok::<_, DbError>(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// True when `nix_pkg` has data but `nix_pkg_extra` doesn't. Indicates a
    /// schema bump landed and the catalog needs a full refresh to repopulate
    /// the extras side.
    pub async fn nix_extras_missing(&self) -> DbResult<bool> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let any_pkg: bool =
                conn.query_row("SELECT EXISTS(SELECT 1 FROM nix_pkg)", [], |r| r.get(0))?;
            let any_extra: bool =
                conn.query_row("SELECT EXISTS(SELECT 1 FROM nix_pkg_extra)", [], |r| {
                    r.get(0)
                })?;
            Ok::<_, DbError>(any_pkg && !any_extra)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub async fn nix_meta_set(&self, key: &str, value: &str) -> DbResult<()> {
        let conn = self.conn.clone();
        let key = key.to_string();
        let value = value.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "INSERT INTO nix_meta(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                rusqlite::params![key, value],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Replace the entire nix_pkg table contents in one transaction.
    pub async fn replace_nix_packages(&self, rows: Vec<NixPkgRow>) -> DbResult<usize> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.blocking_lock();
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM nix_pkg", [])?;
            tx.execute("DELETE FROM nix_pkg_extra", [])?;
            {
                let mut fts = tx.prepare(
                    "INSERT INTO nix_pkg
                     (attr_name, pname, version, description, long_description, main_program)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?;
                let mut extra = tx.prepare(
                    "INSERT INTO nix_pkg_extra
                     (attr_name, homepage, license, position, platforms, maintainers,
                      broken, insecure, unfree)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )?;
                for r in &rows {
                    fts.execute(rusqlite::params![
                        r.attr_name,
                        r.pname,
                        r.version,
                        r.description,
                        r.long_description,
                        r.main_program,
                    ])?;
                    extra.execute(rusqlite::params![
                        r.attr_name,
                        r.homepage,
                        r.license,
                        r.position,
                        r.platforms,
                        r.maintainers,
                        if r.broken { 1 } else { 0 },
                        if r.insecure { 1 } else { 0 },
                        if r.unfree { 1 } else { 0 },
                    ])?;
                }
            }
            tx.commit()?;
            Ok::<_, DbError>(rows.len())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Replace the entire nix_opt table contents in one transaction.
    pub async fn replace_nix_options(&self, rows: Vec<NixOptRow>) -> DbResult<usize> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = conn.blocking_lock();
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM nix_opt", [])?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO nix_opt (name, type_, default_, description)
                     VALUES (?1, ?2, ?3, ?4)",
                )?;
                for r in &rows {
                    stmt.execute(rusqlite::params![
                        r.name,
                        r.type_,
                        r.default_,
                        r.description,
                    ])?;
                }
            }
            tx.commit()?;
            Ok::<_, DbError>(rows.len())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub async fn search_nix_packages(&self, query: &str, limit: i64) -> DbResult<Vec<NixPkgRow>> {
        let conn = self.conn.clone();
        let q = fts_phrase(query);
        let raw = query.trim().to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            // Rank: exact attr_name / pname / main_program matches always win,
            // then BM25 with strong attr_name weight. lower BM25 = better.
            let mut stmt = conn.prepare(
                "SELECT p.attr_name, p.pname, p.version, p.description,
                        p.long_description, p.main_program,
                        e.homepage, e.license, e.position, e.platforms,
                        e.maintainers, e.broken, e.insecure, e.unfree
                 FROM nix_pkg p
                 LEFT JOIN nix_pkg_extra e ON e.attr_name = p.attr_name
                 WHERE nix_pkg MATCH ?1
                 ORDER BY
                   (p.attr_name = ?2) DESC,
                   (p.pname = ?2) DESC,
                   (p.main_program = ?2) DESC,
                   bm25(nix_pkg, 12.0, 8.0, 1.0, 1.5, 0.5, 4.0)
                 LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![q, raw, limit], pkg_row_with_extra)?
                .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
            Ok::<_, DbError>(rows)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub async fn search_nix_options(&self, query: &str, limit: i64) -> DbResult<Vec<NixOptRow>> {
        let conn = self.conn.clone();
        let q = fts_phrase(query);
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt = conn.prepare(
                "SELECT name, type_, default_, description
                 FROM nix_opt
                 WHERE nix_opt MATCH ?1
                 ORDER BY bm25(nix_opt, 8.0, 1.0, 1.0, 2.0)
                 LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![q, limit], |row| {
                    Ok(NixOptRow {
                        name: row.get(0)?,
                        type_: row.get(1)?,
                        default_: row.get(2)?,
                        description: row.get(3)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
            Ok::<_, DbError>(rows)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Lookup packages that provide `binary` as their mainProgram, falling
    /// back to attr_name / pname matches (covers the common "binary == package
    /// name" case).
    pub async fn search_nix_programs(&self, binary: &str, limit: i64) -> DbResult<Vec<NixPkgRow>> {
        let conn = self.conn.clone();
        let b = binary.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            // First exact mainProgram, then attr_name, then pname. Union via
            // a temporary CTE so we keep the order.
            let mut stmt = conn.prepare(
                "SELECT p.attr_name, p.pname, p.version, p.description,
                        p.long_description, p.main_program,
                        e.homepage, e.license, e.position, e.platforms,
                        e.maintainers, e.broken, e.insecure, e.unfree
                 FROM nix_pkg p
                 LEFT JOIN nix_pkg_extra e ON e.attr_name = p.attr_name
                 WHERE p.main_program = ?1 OR p.attr_name = ?1 OR p.pname = ?1
                 ORDER BY (p.main_program = ?1) DESC, (p.attr_name = ?1) DESC
                 LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(rusqlite::params![b, limit], pkg_row_with_extra)?
                .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
            Ok::<_, DbError>(rows)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    // ---------- render cache (typst/mitex → file_id) ----------

    pub async fn render_cache_get(&self, doc_hash: &str) -> DbResult<Option<Vec<String>>> {
        let conn = self.conn.clone();
        let doc_hash = doc_hash.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt =
                conn.prepare("SELECT file_ids_json FROM render_cache WHERE doc_hash = ?1")?;
            let mut rows = stmt.query(rusqlite::params![doc_hash])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let json: String = row.get(0)?;
            drop(rows);
            drop(stmt);
            // Best-effort hit-counter bump.
            let _ = conn.execute(
                "UPDATE render_cache SET hits = hits + 1 WHERE doc_hash = ?1",
                rusqlite::params![doc_hash],
            );
            match serde_json::from_str::<Vec<String>>(&json) {
                Ok(v) => Ok::<_, DbError>(Some(v)),
                Err(_) => Ok(None),
            }
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub async fn render_cache_put(&self, doc_hash: &str, file_ids: &[String]) -> DbResult<()> {
        let conn = self.conn.clone();
        let doc_hash = doc_hash.to_string();
        let json = serde_json::to_string(file_ids).unwrap_or_else(|_| "[]".to_string());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "INSERT INTO render_cache(doc_hash, file_ids_json, created, hits) \
                 VALUES(?1, ?2, ?3, 0) \
                 ON CONFLICT(doc_hash) DO UPDATE SET \
                   file_ids_json = excluded.file_ids_json, created = excluded.created",
                rusqlite::params![doc_hash, json, now],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    // ---------- per-user inline opt-in ----------

    pub async fn inline_opt_in_get(&self, user_id: i64) -> DbResult<bool> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt = conn.prepare("SELECT 1 FROM inline_opt_in WHERE user_id = ?1")?;
            let mut rows = stmt.query(rusqlite::params![user_id])?;
            Ok::<_, DbError>(rows.next()?.is_some())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Flip the user's opt-in state. Returns the new state.
    pub async fn inline_opt_in_toggle(&self, user_id: i64) -> DbResult<bool> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt = conn.prepare("SELECT 1 FROM inline_opt_in WHERE user_id = ?1")?;
            let already = stmt.query(rusqlite::params![user_id])?.next()?.is_some();
            drop(stmt);
            if already {
                conn.execute(
                    "DELETE FROM inline_opt_in WHERE user_id = ?1",
                    rusqlite::params![user_id],
                )?;
                Ok::<_, DbError>(false)
            } else {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_secs() as i64;
                conn.execute(
                    "INSERT INTO inline_opt_in(user_id, since) VALUES(?1, ?2)",
                    rusqlite::params![user_id, now],
                )?;
                Ok(true)
            }
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    // ---------- per-chat feature toggles ----------

    pub async fn feature_set(&self, chat_id: i64, feature: &str, value: &str) -> DbResult<()> {
        let conn = self.conn.clone();
        let feature = feature.to_string();
        let value = value.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "INSERT INTO chat_features(chat_id, feature, value) VALUES(?1, ?2, ?3)
                 ON CONFLICT(chat_id, feature) DO UPDATE SET value = excluded.value",
                rusqlite::params![chat_id, feature, value],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// All rules (pattern, value) for a chat. Used by the hierarchical
    /// resolver in [`crate::features`]. Values are strings; the registry
    /// declares the type and the resolver parses on read.
    pub async fn feature_rules_for_chat(&self, chat_id: i64) -> DbResult<Vec<(String, String)>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt = conn.prepare(
                "SELECT feature, value FROM chat_features WHERE chat_id = ?1 ORDER BY feature",
            )?;
            let rows = stmt.query_map(rusqlite::params![chat_id], |row| {
                let pat: String = row.get(0)?;
                let val: String = row.get(1)?;
                Ok((pat, val))
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok::<_, DbError>(out)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Delete every rule whose pattern starts with `<prefix>.`, plus an
    /// exact match on `<prefix>` itself. Backs `/feature <prefix>.** reset`.
    /// Returns the number of rows removed.
    pub async fn feature_clear_prefix(&self, chat_id: i64, prefix: &str) -> DbResult<usize> {
        let conn = self.conn.clone();
        let exact = prefix.to_string();
        let like = format!("{prefix}.%");
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let n = conn.execute(
                "DELETE FROM chat_features WHERE chat_id = ?1 \
                 AND (feature = ?2 OR feature LIKE ?3)",
                rusqlite::params![chat_id, exact, like],
            )?;
            Ok::<_, DbError>(n)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub async fn feature_clear(&self, chat_id: i64, feature: &str) -> DbResult<()> {
        let conn = self.conn.clone();
        let feature = feature.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "DELETE FROM chat_features WHERE chat_id = ?1 AND feature = ?2",
                rusqlite::params![chat_id, feature],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub async fn insert_music_link(&self, record: MusicLinkRecord) -> DbResult<()> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "INSERT INTO music_links
                 (chat_id, message_id, user_id, source_url, source_host, service,
                  songlink_url, entity_unique_id, status, error, created_at, title)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                rusqlite::params![
                    record.chat_id,
                    record.message_id,
                    record.user_id,
                    record.source_url,
                    record.source_host,
                    record.service,
                    record.songlink_url,
                    record.entity_unique_id,
                    record.status,
                    record.error,
                    record.created_at,
                    record.title,
                ],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    pub async fn music_since(&self, chat_id: i64, since: i64) -> DbResult<Vec<MusicShare>> {
        self.with_conn(move |c| {
            c.prepare(
                "SELECT m.title, m.songlink_url, u.user_name
                 FROM music_links m
                 LEFT JOIN user_membership u
                   ON u.user_id = m.user_id AND u.chat_id = m.chat_id
                 WHERE m.chat_id = ?1 AND m.created_at >= ?2
                   AND m.songlink_url IS NOT NULL
                 ORDER BY m.created_at, m.id",
            )?
            .query_map([chat_id, since], |r| {
                Ok(MusicShare {
                    title: r.get(0)?,
                    songlink_url: r.get(1)?,
                    user_name: r.get(2)?,
                })
            })?
            .collect()
        })
        .await
    }

    pub async fn chats_with_rules(&self) -> DbResult<Vec<i64>> {
        self.with_conn(|c| {
            c.prepare("SELECT DISTINCT chat_id FROM chat_features")?
                .query_map([], |r| r.get(0))?
                .collect()
        })
        .await
    }

    pub async fn digest_sent_at(&self, chat_id: i64) -> DbResult<Option<i64>> {
        self.with_conn(move |c| {
            c.query_row(
                "SELECT sent_at FROM music_digests WHERE chat_id = ?1",
                [chat_id],
                |r| r.get(0),
            )
            .optional()
        })
        .await
    }

    pub async fn digest_mark_sent(&self, chat_id: i64, now: i64) -> DbResult<()> {
        self.with_conn(move |c| {
            c.execute(
                "INSERT INTO music_digests(chat_id, sent_at) VALUES(?1, ?2)
                 ON CONFLICT(chat_id) DO UPDATE SET sent_at = excluded.sent_at",
                [chat_id, now],
            )
            .map(drop)
        })
        .await
    }

    // ---------- chat sticker packs ----------

    pub async fn chat_pack(&self, chat_id: i64) -> DbResult<Option<ChatPack>> {
        self.with_conn(move |c| {
            c.query_row(
                "SELECT name, title FROM chat_packs WHERE chat_id = ?1",
                [chat_id],
                |r| {
                    Ok(ChatPack {
                        name: r.get(0)?,
                        title: r.get(1)?,
                    })
                },
            )
            .optional()
        })
        .await
    }

    pub async fn chat_pack_create(
        &self,
        chat_id: i64,
        name: &str,
        title: &str,
        now: i64,
    ) -> DbResult<()> {
        let (name, title) = (name.to_string(), title.to_string());
        self.with_conn(move |c| {
            c.execute(
                "INSERT INTO chat_packs(chat_id, name, title, created_at) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(chat_id) DO NOTHING",
                rusqlite::params![chat_id, name, title, now],
            )
            .map(drop)
        })
        .await
    }

    pub async fn chat_pack_rename(&self, chat_id: i64, title: &str) -> DbResult<()> {
        let title = title.to_string();
        self.with_conn(move |c| {
            c.execute(
                "UPDATE chat_packs SET title = ?2 WHERE chat_id = ?1",
                rusqlite::params![chat_id, title],
            )
            .map(drop)
        })
        .await
    }

    // ---------- taught replies ----------

    pub async fn teach(&self, chat_id: i64, reply: &TaughtReply, now: i64) -> DbResult<()> {
        let r = reply.clone();
        self.with_conn(move |c| {
            c.execute(
                "INSERT INTO taught_replies
                 (chat_id, phrase, reply, kind, rate, user_id, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(chat_id, phrase, reply) DO UPDATE SET rate = excluded.rate",
                rusqlite::params![chat_id, r.phrase, r.reply, r.kind, r.rate, r.user_id, now],
            )
            .map(drop)
        })
        .await
    }

    pub async fn taught(&self, chat_id: i64) -> DbResult<Vec<TaughtReply>> {
        self.with_conn(move |c| {
            c.prepare(
                "SELECT phrase, reply, kind, rate, user_id FROM taught_replies
                 WHERE chat_id = ?1 ORDER BY id",
            )?
            .query_map([chat_id], |r| {
                Ok(TaughtReply {
                    phrase: r.get(0)?,
                    reply: r.get(1)?,
                    kind: r.get(2)?,
                    rate: r.get(3)?,
                    user_id: r.get(4)?,
                })
            })?
            .collect()
        })
        .await
    }

    pub async fn forget(&self, chat_id: i64, phrase: &str, author: Option<i64>) -> DbResult<usize> {
        let phrase = phrase.to_string();
        self.with_conn(move |c| {
            c.execute(
                "DELETE FROM taught_replies
                 WHERE chat_id = ?1 AND phrase = ?2 AND (?3 IS NULL OR user_id = ?3)",
                rusqlite::params![chat_id, phrase, author],
            )
        })
        .await
    }

    // ---------- watches ----------

    pub async fn watch_add(&self, watch: &Watch, user_id: i64, now: i64) -> DbResult<bool> {
        let w = watch.clone();
        self.with_conn(move |c| {
            c.execute(
                "INSERT INTO watches
                 (chat_id, kind, target, record_type, last_value, user_id, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(chat_id, kind, target, record_type) DO NOTHING",
                rusqlite::params![
                    w.chat_id,
                    w.kind,
                    w.target,
                    w.record_type,
                    w.last_value,
                    user_id,
                    now
                ],
            )
            .map(|n| n > 0)
        })
        .await
    }

    pub async fn watches(&self, chat_id: Option<i64>) -> DbResult<Vec<Watch>> {
        self.with_conn(move |c| {
            c.prepare(
                "SELECT id, chat_id, kind, target, record_type, last_value, pending_value
                 FROM watches WHERE ?1 IS NULL OR chat_id = ?1 ORDER BY id",
            )?
            .query_map([chat_id], |r| {
                Ok(Watch {
                    id: r.get(0)?,
                    chat_id: r.get(1)?,
                    kind: r.get(2)?,
                    target: r.get(3)?,
                    record_type: r.get(4)?,
                    last_value: r.get(5)?,
                    pending_value: r.get(6)?,
                })
            })?
            .collect()
        })
        .await
    }

    pub async fn watch_update(
        &self,
        id: i64,
        last_value: &str,
        pending_value: Option<&str>,
    ) -> DbResult<()> {
        let (last, pending) = (last_value.to_string(), pending_value.map(str::to_string));
        self.with_conn(move |c| {
            c.execute(
                "UPDATE watches SET last_value = ?2, pending_value = ?3 WHERE id = ?1",
                rusqlite::params![id, last, pending],
            )
            .map(drop)
        })
        .await
    }

    pub async fn watch_remove(&self, chat_id: i64, id: i64) -> DbResult<bool> {
        self.with_conn(move |c| {
            c.execute(
                "DELETE FROM watches WHERE chat_id = ?1 AND id = ?2",
                [chat_id, id],
            )
            .map(|n| n > 0)
        })
        .await
    }

    pub async fn watch_remove_chat(&self, chat_id: i64) -> DbResult<()> {
        self.with_conn(move |c| {
            c.execute("DELETE FROM watches WHERE chat_id = ?1", [chat_id])
                .map(drop)
        })
        .await
    }

    // ---------- pond ----------

    pub async fn pond_load(&self, user: i64) -> DbResult<Option<PondRow>> {
        self.with_conn(move |c| {
            c.query_row(
                "SELECT step, state, pending FROM pond_players WHERE user_id = ?1",
                [user],
                |r| {
                    Ok(PondRow {
                        step: r.get(0)?,
                        state: r.get(1)?,
                        pending: r.get(2)?,
                    })
                },
            )
            .optional()
        })
        .await
    }

    pub async fn pond_offer(
        &self,
        user: i64,
        row: &PondRow,
        place: &str,
        now: i64,
    ) -> DbResult<()> {
        let (row, place) = (row.clone(), place.to_string());
        self.with_conn(move |c| {
            c.execute(
                "INSERT INTO pond_players(user_id, step, state, pending, place, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(user_id) DO UPDATE SET pending = excluded.pending
                 WHERE pond_players.step = excluded.step",
                rusqlite::params![user, row.step, row.state, row.pending, place, now],
            )
            .map(drop)
        })
        .await
    }

    pub async fn pond_commit(
        &self,
        user: i64,
        step: i64,
        state: &str,
        place: &str,
        now: i64,
    ) -> DbResult<bool> {
        let (state, place) = (state.to_string(), place.to_string());
        self.with_conn(move |c| {
            c.execute(
                "UPDATE pond_players
                 SET step = step + 1, state = ?3, pending = NULL, place = ?4, updated_at = ?5
                 WHERE user_id = ?1 AND step = ?2",
                rusqlite::params![user, step, state, place, now],
            )
            .map(|n| n > 0)
        })
        .await
    }

    pub async fn pond_gift(&self, user: i64) -> DbResult<Option<(i64, String)>> {
        self.with_conn(move |c| {
            c.query_row(
                "SELECT id, item FROM pond_gifts WHERE user_id = ?1 ORDER BY id LIMIT 1",
                [user],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        })
        .await
    }

    pub async fn pond_gift_remove(&self, id: i64) -> DbResult<()> {
        self.with_conn(move |c| {
            c.execute("DELETE FROM pond_gifts WHERE id = ?1", [id])
                .map(drop)
        })
        .await
    }

    pub async fn pond_throw(
        &self,
        from: i64,
        item: &str,
        place: Option<&str>,
        since: i64,
        now: i64,
    ) -> DbResult<()> {
        let (item, place) = (item.to_string(), place.map(str::to_string));
        self.with_conn(move |c| {
            let to: Option<i64> = c
                .query_row(
                    "SELECT user_id FROM pond_players
                     WHERE user_id <> ?1 AND updated_at >= ?2 AND step > 0
                     ORDER BY (place = COALESCE(?3, '')) DESC, RANDOM() LIMIT 1",
                    rusqlite::params![from, since, place],
                    |r| r.get(0),
                )
                .optional()?;
            c.execute(
                "INSERT INTO pond_gifts(user_id, item, created_at) VALUES(?1, ?2, ?3)",
                rusqlite::params![to.unwrap_or(from), item, now],
            )
            .map(drop)
        })
        .await
    }

    pub async fn pond_give(&self, to: i64, item: &str, now: i64) -> DbResult<()> {
        let item = item.to_string();
        self.with_conn(move |c| {
            c.execute(
                "INSERT INTO pond_gifts(user_id, item, created_at) VALUES(?1, ?2, ?3)",
                rusqlite::params![to, item, now],
            )
            .map(drop)
        })
        .await
    }

    pub async fn pond_crowd(&self, q: &CrowdQuery) -> DbResult<PondCrowd> {
        let q = q.clone();
        self.with_conn(move |c| {
            c.query_row(
                "SELECT
                   (SELECT COUNT(*) FROM pond_players WHERE step > 0 AND updated_at >= ?5),
                   EXISTS(SELECT 1 FROM pond_players
                          WHERE user_id <> ?1 AND place = ?2 AND updated_at >= ?5),
                   EXISTS(SELECT 1 FROM pond_players
                          WHERE user_id <> ?1 AND place = ?3 AND updated_at >= ?6),
                   (SELECT user_id FROM pond_players
                    WHERE user_id <> ?1 AND place = ?4 AND step > 0 AND updated_at >= ?5
                    ORDER BY updated_at DESC, user_id LIMIT 1),
                   (SELECT state FROM pond_players
                    WHERE user_id <> ?1 AND place = ?4 AND step > 0 AND updated_at >= ?5
                    ORDER BY updated_at DESC, user_id LIMIT 1)",
                rusqlite::params![q.user, q.trap, q.rooms, q.pond, q.since, q.lately],
                |r| {
                    let neighbour: Option<i64> = r.get(3)?;
                    Ok(PondCrowd {
                        active: r.get(0)?,
                        stuck: r.get(1)?,
                        company: r.get(2)?,
                        neighbour: neighbour.zip(r.get(4)?),
                    })
                },
            )
        })
        .await
    }

    pub async fn pond_stats(&self) -> DbResult<(i64, i64)> {
        self.with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*), COALESCE(SUM(step), 0) FROM pond_players WHERE step > 0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
        })
        .await
    }

    // ---------- chat membership + per-chat tea visibility ----------

    /// Upsert `(user_id, chat_id)` in `user_membership`. Called from every
    /// inbound message — drives the `chats_for_user` lookup that fans out
    /// `/sip` echoes and the `/cha world` visibility join. Best-effort:
    /// callers log-and-continue on error.
    pub async fn touch_chat_member(
        &self,
        user_id: i64,
        chat_id: i64,
        user_name: String,
        now_unix: i64,
    ) -> DbResult<()> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "INSERT INTO user_membership(user_id, chat_id, last_seen, user_name)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(user_id, chat_id) DO UPDATE SET
                     last_seen = excluded.last_seen,
                     user_name = excluded.user_name",
                rusqlite::params![user_id, chat_id, now_unix, user_name],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// All user IDs known to belong to `chat_id` per the membership map.
    /// Used by `/cha here` to figure out which participants of a live
    /// chabani are "in this chat" for display.
    pub async fn users_in_chat(&self, chat_id: i64) -> DbResult<Vec<i64>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt =
                conn.prepare("SELECT user_id FROM user_membership WHERE chat_id = ?1")?;
            let rows = stmt
                .query_map(rusqlite::params![chat_id], |row| row.get::<_, i64>(0))?
                .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
            Ok::<_, DbError>(rows)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// All chat IDs the user has been seen in. Used as the "rooms this
    /// participant is in" set when computing `/sip` echo destinations.
    pub async fn chats_for_user(&self, user_id: i64) -> DbResult<Vec<i64>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt =
                conn.prepare("SELECT chat_id FROM user_membership WHERE user_id = ?1")?;
            let rows = stmt
                .query_map(rusqlite::params![user_id], |row| row.get::<_, i64>(0))?
                .collect::<std::result::Result<Vec<_>, rusqlite::Error>>()?;
            Ok::<_, DbError>(rows)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Toggle a chat's `tea_aware` flag. `on=true` adds the chat to the
    /// `/sip` echo destination set and makes its chabani visible via
    /// `/cha world` in other tea-aware chats.
    pub async fn set_chat_tea_aware(&self, chat_id: i64, on: bool) -> DbResult<()> {
        let conn = self.conn.clone();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            conn.execute(
                "INSERT INTO cha_chat_settings(chat_id, tea_aware, set_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(chat_id) DO UPDATE SET
                     tea_aware = excluded.tea_aware,
                     set_at    = excluded.set_at",
                rusqlite::params![chat_id, if on { 1 } else { 0 }, now],
            )?;
            Ok::<_, DbError>(())
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Returns `false` when no row exists. Group chats are off by default;
    /// the handler layer treats DMs as implicitly on.
    pub async fn is_chat_tea_aware(&self, chat_id: i64) -> DbResult<bool> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt =
                conn.prepare("SELECT tea_aware FROM cha_chat_settings WHERE chat_id = ?1")?;
            let mut rows = stmt.query(rusqlite::params![chat_id])?;
            if let Some(row) = rows.next()? {
                Ok::<_, DbError>(row.get::<_, i64>(0)? != 0)
            } else {
                Ok(false)
            }
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }

    /// Set of chat IDs with `tea_aware = 1`. Cached at the call site for the
    /// duration of one echo fan-out / visibility query.
    pub async fn tea_aware_chats(&self) -> DbResult<std::collections::HashSet<i64>> {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let conn = conn.blocking_lock();
            let mut stmt =
                conn.prepare("SELECT chat_id FROM cha_chat_settings WHERE tea_aware = 1")?;
            let rows = stmt
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<std::result::Result<std::collections::HashSet<_>, rusqlite::Error>>()?;
            Ok::<_, DbError>(rows)
        })
        .await
        .map_err(|e| DbError::Other(e.to_string()))?
    }
}

fn pkg_row_with_extra(row: &rusqlite::Row<'_>) -> rusqlite::Result<NixPkgRow> {
    Ok(NixPkgRow {
        attr_name: row.get(0)?,
        pname: row.get(1)?,
        version: row.get(2)?,
        description: row.get(3)?,
        long_description: row.get(4)?,
        main_program: row.get(5)?,
        homepage: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
        license: row.get::<_, Option<String>>(7)?.unwrap_or_default(),
        position: row.get::<_, Option<String>>(8)?.unwrap_or_default(),
        platforms: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
        maintainers: row.get::<_, Option<String>>(10)?.unwrap_or_default(),
        broken: row.get::<_, Option<i64>>(11)?.unwrap_or(0) != 0,
        insecure: row.get::<_, Option<i64>>(12)?.unwrap_or(0) != 0,
        unfree: row.get::<_, Option<i64>>(13)?.unwrap_or(0) != 0,
    })
}

/// Escape a user query for FTS5 by wrapping each whitespace-split token in
/// double quotes and joining with AND-implicit space. Suffix wildcard lets
/// `tail` match `tailscale`.
fn fts_phrase(q: &str) -> String {
    q.split_whitespace()
        .map(|tok| {
            let cleaned: String = tok
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
                .collect();
            if cleaned.is_empty() {
                String::new()
            } else {
                format!("\"{cleaned}\"*")
            }
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
