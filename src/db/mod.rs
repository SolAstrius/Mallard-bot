mod postgres;
mod sqlite;

use std::collections::HashSet;

pub use postgres::PgDb;
pub use sqlite::SqliteDb;

/// Moves per-chat rules from the flag names used before `triggers.toml` to the
/// current ones, so a chat's opt-outs survive the upgrade. Runs on every
/// start; a rule already stored under the new name wins. Valid in both
/// SQLite and Postgres.
const RENAME_TRIGGER_FLAGS: &str = "
UPDATE chat_features
SET feature = 'ambient.triggers.' || substr(feature, length('ambient.keywords.') + 1)
WHERE feature LIKE 'ambient.keywords.%'
  AND NOT EXISTS (
    SELECT 1 FROM chat_features n
    WHERE n.chat_id = chat_features.chat_id
      AND n.feature = 'ambient.triggers.'
          || substr(chat_features.feature, length('ambient.keywords.') + 1)
  );
UPDATE chat_features
SET feature = 'ambient.triggers.random.default'
WHERE feature = 'ambient.random'
  AND NOT EXISTS (
    SELECT 1 FROM chat_features n
    WHERE n.chat_id = chat_features.chat_id
      AND n.feature = 'ambient.triggers.random.default'
  );
";

#[derive(Debug)]
pub enum DbError {
    Sqlite(rusqlite::Error),
    Postgres(tokio_postgres::Error),
    Other(String),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "sqlite: {e}"),
            Self::Postgres(e) => write!(f, "postgres: {e}"),
            Self::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<tokio_postgres::Error> for DbError {
    fn from(e: tokio_postgres::Error) -> Self {
        Self::Postgres(e)
    }
}

#[derive(Debug, Clone)]
pub struct ChabaniRow {
    pub id: String,
    pub label: String,
    pub origin_chat_id: i64,
    pub started_at: i64,
    pub duration_s: i64,
    pub sips: i64,
    pub auto_closed: bool,
    pub notes_json: String,
    pub participants_json: String,
}

#[derive(Debug, Clone, Default)]
pub struct NixPkgRow {
    pub attr_name: String,
    pub pname: String,
    pub version: String,
    pub description: String,
    pub long_description: String,
    pub main_program: String,
    pub homepage: String,
    pub license: String,
    pub position: String,
    pub platforms: String,
    pub maintainers: String,
    pub broken: bool,
    pub insecure: bool,
    pub unfree: bool,
}

#[derive(Debug, Clone)]
pub struct NixOptRow {
    pub name: String,
    pub type_: String,
    pub default_: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct MusicLinkRecord {
    pub chat_id: i64,
    pub message_id: i64,
    pub user_id: Option<i64>,
    pub source_url: String,
    pub source_host: String,
    pub service: String,
    pub songlink_url: Option<String>,
    pub entity_unique_id: Option<String>,
    /// `Track by Artist`, as song.link names it.
    pub title: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub created_at: i64,
}

/// A successful lookup, for the digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicShare {
    pub title: Option<String>,
    pub songlink_url: String,
    pub user_name: Option<String>,
}

/// A chat's own sticker set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatPack {
    pub name: String,
    pub title: String,
}

/// One `/teach` pair. `phrase` is uppercase; `reply` is text or a file id,
/// depending on `kind`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaughtReply {
    pub phrase: String,
    pub reply: String,
    pub kind: String,
    /// Fires once in `rate` matches.
    pub rate: i64,
    pub user_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watch {
    pub id: i64,
    pub chat_id: i64,
    pub kind: String,
    pub target: String,
    pub record_type: String,
    pub last_value: String,
    /// A new value seen once, waiting for a second check to confirm it.
    pub pending_value: Option<String>,
}

/// A player of the pond. `state` and `pending` are JSON owned by
/// [`crate::pond_bot`]; `step` counts applied presses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PondRow {
    pub step: i64,
    pub state: String,
    pub pending: Option<String>,
}

/// Other players, as one of them can notice them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PondCrowd {
    /// Everyone active, this player included.
    pub active: i64,
    /// Anyone else in the place asked about.
    pub stuck: bool,
    /// Anyone else in the rooms lately.
    pub company: bool,
    /// The last other player seen in the pond, with their state.
    pub neighbour: Option<(i64, String)>,
}

/// What [`Db::pond_crowd`] looks for.
#[derive(Debug, Clone)]
pub struct CrowdQuery {
    pub user: i64,
    /// Place people get stuck in.
    pub trap: String,
    pub rooms: String,
    pub pond: String,
    /// Active since.
    pub since: i64,
    /// In the rooms since.
    pub lately: i64,
}

#[derive(Clone)]
pub enum Db {
    Sqlite(SqliteDb),
    Postgres(PgDb),
}

impl Db {
    pub fn open_sqlite(path: &std::path::Path) -> Result<Self, DbError> {
        Ok(Self::Sqlite(SqliteDb::open(path)?))
    }

    pub async fn open_postgres(url: &str) -> Result<Self, DbError> {
        Ok(Self::Postgres(PgDb::open(url).await?))
    }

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
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => {
                s.insert_chabani(
                    id,
                    label,
                    origin_chat_id,
                    started_at,
                    ended_at,
                    duration_s,
                    sips,
                    auto_closed,
                    notes_json,
                    participants_json,
                )
                .await
            }
            Self::Postgres(p) => {
                p.insert_chabani(
                    id,
                    label,
                    origin_chat_id,
                    started_at,
                    ended_at,
                    duration_s,
                    sips,
                    auto_closed,
                    notes_json,
                    participants_json,
                )
                .await
            }
        }
    }

    pub async fn tail_chabani_by_origin(
        &self,
        chat_id: i64,
        limit: i64,
    ) -> Result<Vec<ChabaniRow>, DbError> {
        match self {
            Self::Sqlite(s) => s.tail_chabani_by_origin(chat_id, limit).await,
            Self::Postgres(p) => p.tail_chabani_by_origin(chat_id, limit).await,
        }
    }

    pub async fn nix_meta_get(&self, key: &str) -> Result<Option<String>, DbError> {
        match self {
            Self::Sqlite(s) => s.nix_meta_get(key).await,
            Self::Postgres(p) => p.nix_meta_get(key).await,
        }
    }

    pub async fn nix_extras_missing(&self) -> Result<bool, DbError> {
        match self {
            Self::Sqlite(s) => s.nix_extras_missing().await,
            Self::Postgres(p) => p.nix_extras_missing().await,
        }
    }

    pub async fn nix_meta_set(&self, key: &str, value: &str) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.nix_meta_set(key, value).await,
            Self::Postgres(p) => p.nix_meta_set(key, value).await,
        }
    }

    pub async fn replace_nix_packages(&self, rows: Vec<NixPkgRow>) -> Result<usize, DbError> {
        match self {
            Self::Sqlite(s) => s.replace_nix_packages(rows).await,
            Self::Postgres(p) => p.replace_nix_packages(rows).await,
        }
    }

    pub async fn replace_nix_options(&self, rows: Vec<NixOptRow>) -> Result<usize, DbError> {
        match self {
            Self::Sqlite(s) => s.replace_nix_options(rows).await,
            Self::Postgres(p) => p.replace_nix_options(rows).await,
        }
    }

    pub async fn search_nix_packages(
        &self,
        query: &str,
        limit: i64,
    ) -> Result<Vec<NixPkgRow>, DbError> {
        match self {
            Self::Sqlite(s) => s.search_nix_packages(query, limit).await,
            Self::Postgres(p) => p.search_nix_packages(query, limit).await,
        }
    }

    pub async fn search_nix_options(
        &self,
        query: &str,
        limit: i64,
    ) -> Result<Vec<NixOptRow>, DbError> {
        match self {
            Self::Sqlite(s) => s.search_nix_options(query, limit).await,
            Self::Postgres(p) => p.search_nix_options(query, limit).await,
        }
    }

    pub async fn search_nix_programs(
        &self,
        binary: &str,
        limit: i64,
    ) -> Result<Vec<NixPkgRow>, DbError> {
        match self {
            Self::Sqlite(s) => s.search_nix_programs(binary, limit).await,
            Self::Postgres(p) => p.search_nix_programs(binary, limit).await,
        }
    }

    pub async fn render_cache_get(&self, doc_hash: &str) -> Result<Option<Vec<String>>, DbError> {
        match self {
            Self::Sqlite(s) => s.render_cache_get(doc_hash).await,
            Self::Postgres(p) => p.render_cache_get(doc_hash).await,
        }
    }

    pub async fn render_cache_put(
        &self,
        doc_hash: &str,
        file_ids: &[String],
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.render_cache_put(doc_hash, file_ids).await,
            Self::Postgres(p) => p.render_cache_put(doc_hash, file_ids).await,
        }
    }

    pub async fn inline_opt_in_get(&self, user_id: i64) -> Result<bool, DbError> {
        match self {
            Self::Sqlite(s) => s.inline_opt_in_get(user_id).await,
            Self::Postgres(p) => p.inline_opt_in_get(user_id).await,
        }
    }

    pub async fn inline_opt_in_toggle(&self, user_id: i64) -> Result<bool, DbError> {
        match self {
            Self::Sqlite(s) => s.inline_opt_in_toggle(user_id).await,
            Self::Postgres(p) => p.inline_opt_in_toggle(user_id).await,
        }
    }

    pub async fn feature_set(
        &self,
        chat_id: i64,
        feature: &str,
        value: &str,
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.feature_set(chat_id, feature, value).await,
            Self::Postgres(p) => p.feature_set(chat_id, feature, value).await,
        }
    }

    pub async fn feature_rules_for_chat(
        &self,
        chat_id: i64,
    ) -> Result<Vec<(String, String)>, DbError> {
        match self {
            Self::Sqlite(s) => s.feature_rules_for_chat(chat_id).await,
            Self::Postgres(p) => p.feature_rules_for_chat(chat_id).await,
        }
    }

    pub async fn feature_clear_prefix(&self, chat_id: i64, prefix: &str) -> Result<usize, DbError> {
        match self {
            Self::Sqlite(s) => s.feature_clear_prefix(chat_id, prefix).await,
            Self::Postgres(p) => p.feature_clear_prefix(chat_id, prefix).await,
        }
    }

    pub async fn feature_clear(&self, chat_id: i64, feature: &str) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.feature_clear(chat_id, feature).await,
            Self::Postgres(p) => p.feature_clear(chat_id, feature).await,
        }
    }

    pub async fn insert_music_link(&self, record: MusicLinkRecord) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.insert_music_link(record).await,
            Self::Postgres(p) => p.insert_music_link(record).await,
        }
    }

    pub async fn chat_pack(&self, chat_id: i64) -> Result<Option<ChatPack>, DbError> {
        match self {
            Self::Sqlite(s) => s.chat_pack(chat_id).await,
            Self::Postgres(p) => p.chat_pack(chat_id).await,
        }
    }

    /// Keeps the existing pack if the chat already has one.
    pub async fn chat_pack_create(
        &self,
        chat_id: i64,
        name: &str,
        title: &str,
        now: i64,
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.chat_pack_create(chat_id, name, title, now).await,
            Self::Postgres(p) => p.chat_pack_create(chat_id, name, title, now).await,
        }
    }

    pub async fn chat_pack_rename(&self, chat_id: i64, title: &str) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.chat_pack_rename(chat_id, title).await,
            Self::Postgres(p) => p.chat_pack_rename(chat_id, title).await,
        }
    }

    /// Teaching a known pair again updates its rate.
    pub async fn teach(&self, chat_id: i64, reply: &TaughtReply, now: i64) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.teach(chat_id, reply, now).await,
            Self::Postgres(p) => p.teach(chat_id, reply, now).await,
        }
    }

    pub async fn taught(&self, chat_id: i64) -> Result<Vec<TaughtReply>, DbError> {
        match self {
            Self::Sqlite(s) => s.taught(chat_id).await,
            Self::Postgres(p) => p.taught(chat_id).await,
        }
    }

    /// Only pairs taught by `author`, unless `None`.
    pub async fn forget(
        &self,
        chat_id: i64,
        phrase: &str,
        author: Option<i64>,
    ) -> Result<usize, DbError> {
        match self {
            Self::Sqlite(s) => s.forget(chat_id, phrase, author).await,
            Self::Postgres(p) => p.forget(chat_id, phrase, author).await,
        }
    }

    pub async fn music_since(&self, chat_id: i64, since: i64) -> Result<Vec<MusicShare>, DbError> {
        match self {
            Self::Sqlite(s) => s.music_since(chat_id, since).await,
            Self::Postgres(p) => p.music_since(chat_id, since).await,
        }
    }

    /// Chats that have at least one `/feature` rule.
    pub async fn chats_with_rules(&self) -> Result<Vec<i64>, DbError> {
        match self {
            Self::Sqlite(s) => s.chats_with_rules().await,
            Self::Postgres(p) => p.chats_with_rules().await,
        }
    }

    pub async fn digest_sent_at(&self, chat_id: i64) -> Result<Option<i64>, DbError> {
        match self {
            Self::Sqlite(s) => s.digest_sent_at(chat_id).await,
            Self::Postgres(p) => p.digest_sent_at(chat_id).await,
        }
    }

    pub async fn digest_mark_sent(&self, chat_id: i64, now: i64) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.digest_mark_sent(chat_id, now).await,
            Self::Postgres(p) => p.digest_mark_sent(chat_id, now).await,
        }
    }

    /// False when the chat already watches this. `watch.id` is ignored.
    pub async fn watch_add(&self, watch: &Watch, user_id: i64, now: i64) -> Result<bool, DbError> {
        match self {
            Self::Sqlite(s) => s.watch_add(watch, user_id, now).await,
            Self::Postgres(p) => p.watch_add(watch, user_id, now).await,
        }
    }

    /// Every watch, or one chat's.
    pub async fn watches(&self, chat_id: Option<i64>) -> Result<Vec<Watch>, DbError> {
        match self {
            Self::Sqlite(s) => s.watches(chat_id).await,
            Self::Postgres(p) => p.watches(chat_id).await,
        }
    }

    pub async fn watch_update(
        &self,
        id: i64,
        last_value: &str,
        pending_value: Option<&str>,
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.watch_update(id, last_value, pending_value).await,
            Self::Postgres(p) => p.watch_update(id, last_value, pending_value).await,
        }
    }

    pub async fn watch_remove(&self, chat_id: i64, id: i64) -> Result<bool, DbError> {
        match self {
            Self::Sqlite(s) => s.watch_remove(chat_id, id).await,
            Self::Postgres(p) => p.watch_remove(chat_id, id).await,
        }
    }

    pub async fn watch_remove_chat(&self, chat_id: i64) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.watch_remove_chat(chat_id).await,
            Self::Postgres(p) => p.watch_remove_chat(chat_id).await,
        }
    }

    pub async fn pond_load(&self, user: i64) -> Result<Option<PondRow>, DbError> {
        match self {
            Self::Sqlite(s) => s.pond_load(user).await,
            Self::Postgres(p) => p.pond_load(user).await,
        }
    }

    /// Store what the next press can do, creating the player if needed.
    pub async fn pond_offer(
        &self,
        user: i64,
        row: &PondRow,
        place: &str,
        now: i64,
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.pond_offer(user, row, place, now).await,
            Self::Postgres(p) => p.pond_offer(user, row, place, now).await,
        }
    }

    /// Apply press number `step`; false if it was applied before.
    pub async fn pond_commit(
        &self,
        user: i64,
        step: i64,
        state: &str,
        place: &str,
        now: i64,
    ) -> Result<bool, DbError> {
        match self {
            Self::Sqlite(s) => s.pond_commit(user, step, state, place, now).await,
            Self::Postgres(p) => p.pond_commit(user, step, state, place, now).await,
        }
    }

    /// Oldest item waiting for this player.
    pub async fn pond_gift(&self, user: i64) -> Result<Option<(i64, String)>, DbError> {
        match self {
            Self::Sqlite(s) => s.pond_gift(user).await,
            Self::Postgres(p) => p.pond_gift(user).await,
        }
    }

    pub async fn pond_gift_remove(&self, id: i64) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.pond_gift_remove(id).await,
            Self::Postgres(p) => p.pond_gift_remove(id).await,
        }
    }

    /// Hand an item to a random player active after `since`, preferably one in
    /// `place`; back to the thrower if there is nobody.
    pub async fn pond_throw(
        &self,
        from: i64,
        item: &str,
        place: Option<&str>,
        since: i64,
        now: i64,
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.pond_throw(from, item, place, since, now).await,
            Self::Postgres(p) => p.pond_throw(from, item, place, since, now).await,
        }
    }

    /// Hand an item to one particular player.
    pub async fn pond_give(&self, to: i64, item: &str, now: i64) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.pond_give(to, item, now).await,
            Self::Postgres(p) => p.pond_give(to, item, now).await,
        }
    }

    /// What others are doing.
    pub async fn pond_crowd(&self, q: &CrowdQuery) -> Result<PondCrowd, DbError> {
        match self {
            Self::Sqlite(s) => s.pond_crowd(q).await,
            Self::Postgres(p) => p.pond_crowd(q).await,
        }
    }

    /// Players and presses.
    pub async fn pond_stats(&self) -> Result<(i64, i64), DbError> {
        match self {
            Self::Sqlite(s) => s.pond_stats().await,
            Self::Postgres(p) => p.pond_stats().await,
        }
    }

    pub async fn touch_chat_member(
        &self,
        user_id: i64,
        chat_id: i64,
        user_name: String,
        now_unix: i64,
    ) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => {
                s.touch_chat_member(user_id, chat_id, user_name, now_unix)
                    .await
            }
            Self::Postgres(p) => {
                p.touch_chat_member(user_id, chat_id, user_name, now_unix)
                    .await
            }
        }
    }

    pub async fn users_in_chat(&self, chat_id: i64) -> Result<Vec<i64>, DbError> {
        match self {
            Self::Sqlite(s) => s.users_in_chat(chat_id).await,
            Self::Postgres(p) => p.users_in_chat(chat_id).await,
        }
    }

    pub async fn chats_for_user(&self, user_id: i64) -> Result<Vec<i64>, DbError> {
        match self {
            Self::Sqlite(s) => s.chats_for_user(user_id).await,
            Self::Postgres(p) => p.chats_for_user(user_id).await,
        }
    }

    pub async fn set_chat_tea_aware(&self, chat_id: i64, on: bool) -> Result<(), DbError> {
        match self {
            Self::Sqlite(s) => s.set_chat_tea_aware(chat_id, on).await,
            Self::Postgres(p) => p.set_chat_tea_aware(chat_id, on).await,
        }
    }

    pub async fn is_chat_tea_aware(&self, chat_id: i64) -> Result<bool, DbError> {
        match self {
            Self::Sqlite(s) => s.is_chat_tea_aware(chat_id).await,
            Self::Postgres(p) => p.is_chat_tea_aware(chat_id).await,
        }
    }

    pub async fn tea_aware_chats(&self) -> Result<HashSet<i64>, DbError> {
        match self {
            Self::Sqlite(s) => s.tea_aware_chats().await,
            Self::Postgres(p) => p.tea_aware_chats().await,
        }
    }
}

#[cfg(test)]
pub(crate) use tests::backends as test_backends;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn old_trigger_flags_are_renamed_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mallard.db");
        let db = Db::open_sqlite(&path).unwrap();
        for (chat, feature, value) in [
            (1, "ambient.keywords.*", "off"),
            (1, "ambient.random", "off"),
            (1, "nix.*", "on"),
            (2, "ambient.keywords.memes.goyda", "off"),
            (2, "ambient.triggers.memes.goyda", "on"),
        ] {
            db.feature_set(chat, feature, value).await.unwrap();
        }
        drop(db);

        let db = Db::open_sqlite(&path).unwrap();
        let mut rules = db.feature_rules_for_chat(1).await.unwrap();
        rules.sort();
        let rule = |f: &str, v: &str| (f.to_string(), v.to_string());
        assert_eq!(
            rules,
            [
                rule("ambient.triggers.*", "off"),
                rule("ambient.triggers.random.default", "off"),
                rule("nix.*", "on"),
            ]
        );
        let rules = db.feature_rules_for_chat(2).await.unwrap();
        assert!(rules.contains(&rule("ambient.triggers.memes.goyda", "on")));
    }
    /// SQLite always; Postgres too when `MALLARD_TEST_DATABASE_URL` points at
    /// an empty database.
    pub async fn backends() -> Vec<(tempfile::TempDir, Db)> {
        let dir = tempfile::tempdir().unwrap();
        let sqlite = Db::open_sqlite(&dir.path().join("mallard.db")).unwrap();
        let mut out = vec![(dir, sqlite)];
        if let Ok(url) = std::env::var("MALLARD_TEST_DATABASE_URL") {
            // Opened twice: the schema has to apply over itself.
            Db::open_postgres(&url).await.unwrap();
            let pg = Db::open_postgres(&url).await.unwrap();
            out.push((tempfile::tempdir().unwrap(), pg));
        }
        out
    }

    #[tokio::test]
    async fn taught_replies_round_trip() {
        for (_dir, db) in backends().await {
            let mut pond = TaughtReply {
                phrase: "ПРУД".into(),
                reply: "буль".into(),
                kind: "text".into(),
                rate: 1,
                user_id: 7,
            };
            db.teach(1, &pond, 10).await.unwrap();
            pond.rate = 5;
            db.teach(1, &pond, 11).await.unwrap();
            assert_eq!(db.taught(1).await.unwrap(), [pond]);
            assert!(db.taught(2).await.unwrap().is_empty());
            assert_eq!(db.forget(1, "ПРУД", Some(8)).await.unwrap(), 0);
            assert_eq!(db.forget(1, "ПРУД", None).await.unwrap(), 1);
        }
    }

    #[tokio::test]
    async fn watches_round_trip() {
        for (_dir, db) in backends().await {
            let mut watch = Watch {
                id: 0,
                chat_id: 1,
                kind: "dns".into(),
                target: "example.com".into(),
                record_type: "A".into(),
                last_value: "1.1.1.1".into(),
                pending_value: None,
            };
            assert!(db.watch_add(&watch, 7, 10).await.unwrap());
            assert!(!db.watch_add(&watch, 7, 10).await.unwrap());
            watch.id = db.watches(Some(1)).await.unwrap()[0].id;
            db.watch_update(watch.id, "1.1.1.1", Some("2.2.2.2"))
                .await
                .unwrap();
            watch.pending_value = Some("2.2.2.2".into());
            assert_eq!(db.watches(None).await.unwrap(), [watch.clone()]);
            assert!(db.watches(Some(2)).await.unwrap().is_empty());
            assert!(!db.watch_remove(2, watch.id).await.unwrap());
            assert!(db.watch_remove(1, watch.id).await.unwrap());
        }
    }

    #[tokio::test]
    async fn music_shares_and_packs() {
        for (_dir, db) in backends().await {
            db.touch_chat_member(7, 1, "@sol".into(), 5).await.unwrap();
            let record = |url: Option<&str>, created_at| MusicLinkRecord {
                chat_id: 1,
                message_id: 1,
                user_id: Some(7),
                source_url: "u".into(),
                source_host: "h".into(),
                service: "spotify".into(),
                songlink_url: url.map(str::to_string),
                entity_unique_id: None,
                title: Some("A by B".into()),
                status: "ok".into(),
                error: None,
                created_at,
            };
            for r in [
                record(Some("old"), 1),
                record(Some("new"), 10),
                record(None, 11),
            ] {
                db.insert_music_link(r).await.unwrap();
            }
            assert_eq!(
                db.music_since(1, 5).await.unwrap(),
                [MusicShare {
                    title: Some("A by B".into()),
                    songlink_url: "new".into(),
                    user_name: Some("@sol".into()),
                }]
            );
            assert_eq!(db.digest_sent_at(1).await.unwrap(), None);
            db.digest_mark_sent(1, 20).await.unwrap();
            db.digest_mark_sent(1, 30).await.unwrap();
            assert_eq!(db.digest_sent_at(1).await.unwrap(), Some(30));

            db.chat_pack_create(1, "first", "t", 1).await.unwrap();
            db.chat_pack_create(1, "second", "t", 2).await.unwrap();
            db.chat_pack_rename(1, "renamed").await.unwrap();
            let pack = db.chat_pack(1).await.unwrap().unwrap();
            assert_eq!(
                (pack.name.as_str(), pack.title.as_str()),
                ("first", "renamed")
            );
        }
    }
}
