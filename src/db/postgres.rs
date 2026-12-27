use std::collections::HashSet;

use deadpool_postgres::{Config, Pool, Runtime};
use tokio_postgres::NoTls;

use super::{
    ChabaniRow, ChatPack, CrowdQuery, DbError, MusicLinkRecord, MusicShare, NixOptRow, NixPkgRow,
    PondCrowd, PondRow, TaughtReply, Watch,
};

type Result<T> = std::result::Result<T, DbError>;

#[derive(Clone)]
pub struct PgDb {
    pool: Pool,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS cha_chabani (
    id              TEXT    PRIMARY KEY,
    label           TEXT    NOT NULL,
    origin_chat_id  BIGINT  NOT NULL,
    started_at      BIGINT  NOT NULL,
    ended_at        BIGINT  NOT NULL,
    duration_s      BIGINT  NOT NULL,
    sips            BIGINT  NOT NULL,
    auto_closed     BOOLEAN NOT NULL,
    notes           TEXT    NOT NULL,
    participants    TEXT    NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cha_chabani_chat_ended
    ON cha_chabani(origin_chat_id, ended_at DESC);

CREATE TABLE IF NOT EXISTS cha_chat_settings (
    chat_id   BIGINT  PRIMARY KEY,
    tea_aware BOOLEAN NOT NULL DEFAULT FALSE,
    set_at    BIGINT  NOT NULL
);

CREATE TABLE IF NOT EXISTS nix_pkg (
    attr_name        TEXT PRIMARY KEY,
    pname            TEXT NOT NULL,
    version          TEXT NOT NULL,
    description      TEXT NOT NULL,
    long_description TEXT NOT NULL,
    main_program     TEXT NOT NULL,
    homepage         TEXT NOT NULL DEFAULT '',
    license          TEXT NOT NULL DEFAULT '',
    position         TEXT NOT NULL DEFAULT '',
    platforms        TEXT NOT NULL DEFAULT '',
    maintainers      TEXT NOT NULL DEFAULT '',
    broken           BOOLEAN NOT NULL DEFAULT FALSE,
    insecure         BOOLEAN NOT NULL DEFAULT FALSE,
    unfree           BOOLEAN NOT NULL DEFAULT FALSE,
    search_vec       tsvector
);

CREATE INDEX IF NOT EXISTS idx_nix_pkg_search ON nix_pkg USING GIN(search_vec);
CREATE INDEX IF NOT EXISTS idx_nix_pkg_main_program ON nix_pkg(main_program);
CREATE INDEX IF NOT EXISTS idx_nix_pkg_pname ON nix_pkg(pname);

CREATE TABLE IF NOT EXISTS nix_opt (
    name        TEXT PRIMARY KEY,
    type_       TEXT NOT NULL,
    default_    TEXT NOT NULL,
    description TEXT NOT NULL,
    search_vec  tsvector
);

CREATE INDEX IF NOT EXISTS idx_nix_opt_search ON nix_opt USING GIN(search_vec);

CREATE TABLE IF NOT EXISTS nix_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS render_cache (
    doc_hash      TEXT PRIMARY KEY,
    file_ids_json TEXT    NOT NULL,
    created       BIGINT NOT NULL,
    hits          BIGINT NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS inline_opt_in (
    user_id BIGINT PRIMARY KEY,
    since   BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS chat_features (
    chat_id BIGINT NOT NULL,
    feature TEXT   NOT NULL,
    value   TEXT   NOT NULL DEFAULT 'on',
    PRIMARY KEY (chat_id, feature)
);

CREATE TABLE IF NOT EXISTS user_membership (
    user_id   BIGINT NOT NULL,
    chat_id   BIGINT NOT NULL,
    last_seen BIGINT NOT NULL,
    user_name TEXT   NOT NULL,
    PRIMARY KEY (user_id, chat_id)
);

CREATE INDEX IF NOT EXISTS idx_user_membership_user
    ON user_membership(user_id);

CREATE TABLE IF NOT EXISTS music_links (
    id               BIGSERIAL PRIMARY KEY,
    chat_id          BIGINT NOT NULL,
    message_id       BIGINT NOT NULL,
    user_id          BIGINT,
    source_url       TEXT   NOT NULL,
    source_host      TEXT   NOT NULL,
    service          TEXT   NOT NULL,
    songlink_url     TEXT,
    entity_unique_id TEXT,
    status           TEXT   NOT NULL,
    error            TEXT,
    created_at       BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_music_links_chat_created
    ON music_links(chat_id, created_at DESC);

ALTER TABLE music_links ADD COLUMN IF NOT EXISTS title TEXT;

CREATE TABLE IF NOT EXISTS chat_packs (
    chat_id    BIGINT PRIMARY KEY,
    name       TEXT   NOT NULL,
    title      TEXT   NOT NULL,
    created_at BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS taught_replies (
    id         BIGSERIAL PRIMARY KEY,
    chat_id    BIGINT NOT NULL,
    phrase     TEXT   NOT NULL,
    reply      TEXT   NOT NULL,
    kind       TEXT   NOT NULL,
    rate       BIGINT NOT NULL DEFAULT 1,
    user_id    BIGINT NOT NULL,
    created_at BIGINT NOT NULL,
    UNIQUE (chat_id, phrase, reply)
);

CREATE TABLE IF NOT EXISTS music_digests (
    chat_id BIGINT PRIMARY KEY,
    sent_at BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS watches (
    id            BIGSERIAL PRIMARY KEY,
    chat_id       BIGINT NOT NULL,
    kind          TEXT   NOT NULL,
    target        TEXT   NOT NULL,
    record_type   TEXT   NOT NULL,
    last_value    TEXT   NOT NULL,
    pending_value TEXT,
    user_id       BIGINT NOT NULL,
    created_at    BIGINT NOT NULL,
    UNIQUE (chat_id, kind, target, record_type)
);

CREATE TABLE IF NOT EXISTS pond_players (
    user_id    BIGINT PRIMARY KEY,
    step       BIGINT NOT NULL DEFAULT 0,
    state      TEXT   NOT NULL,
    pending    TEXT,
    place      TEXT   NOT NULL,
    updated_at BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS pond_gifts (
    id         BIGSERIAL PRIMARY KEY,
    user_id    BIGINT NOT NULL,
    item       TEXT   NOT NULL,
    created_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pond_gifts_user ON pond_gifts(user_id, id);
";

impl PgDb {
    pub async fn open(database_url: &str) -> Result<Self> {
        let mut cfg = Config::new();
        cfg.url = Some(database_url.to_string());
        cfg.pool = Some(deadpool_postgres::PoolConfig::new(10));

        let pool = cfg
            .create_pool(Some(Runtime::Tokio1), NoTls)
            .map_err(|e| DbError::Other(e.to_string()))?;

        let client = pool
            .get()
            .await
            .map_err(|e| DbError::Other(e.to_string()))?;
        client.batch_execute(SCHEMA).await?;
        client.batch_execute(super::RENAME_TRIGGER_FLAGS).await?;

        Ok(Self { pool })
    }

    async fn conn(&self) -> Result<deadpool_postgres::Object> {
        self.pool
            .get()
            .await
            .map_err(|e| DbError::Other(e.to_string()))
    }

    // ---------- chabani ----------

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
    ) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO cha_chabani
             (id, label, origin_chat_id, started_at, ended_at,
              duration_s, sips, auto_closed, notes, participants)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            &[
                &id,
                &label,
                &origin_chat_id,
                &started_at,
                &ended_at,
                &duration_s,
                &sips,
                &auto_closed,
                &notes_json,
                &participants_json,
            ],
        )
        .await?;
        Ok(())
    }

    pub async fn tail_chabani_by_origin(
        &self,
        chat_id: i64,
        limit: i64,
    ) -> Result<Vec<ChabaniRow>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT id, label, origin_chat_id, started_at, duration_s,
                        sips, auto_closed, notes, participants
                 FROM cha_chabani
                 WHERE origin_chat_id = $1
                 ORDER BY ended_at DESC
                 LIMIT $2",
                &[&chat_id, &limit],
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| ChabaniRow {
                id: r.get(0),
                label: r.get(1),
                origin_chat_id: r.get(2),
                started_at: r.get(3),
                duration_s: r.get(4),
                sips: r.get(5),
                auto_closed: r.get(6),
                notes_json: r.get(7),
                participants_json: r.get(8),
            })
            .collect())
    }

    // ---------- nix catalog ----------

    pub async fn nix_meta_get(&self, key: &str) -> Result<Option<String>> {
        let c = self.conn().await?;
        let rows = c
            .query("SELECT value FROM nix_meta WHERE key = $1", &[&key])
            .await?;
        Ok(rows.first().map(|r| r.get(0)))
    }

    pub async fn nix_extras_missing(&self) -> Result<bool> {
        let c = self.conn().await?;
        let row = c
            .query_one(
                "SELECT
                   EXISTS(SELECT 1 FROM nix_pkg) AS has_pkg,
                   NOT EXISTS(SELECT 1 FROM nix_pkg WHERE homepage != '') AS no_extras",
                &[],
            )
            .await?;
        let has_pkg: bool = row.get(0);
        let no_extras: bool = row.get(1);
        Ok(has_pkg && no_extras)
    }

    pub async fn nix_meta_set(&self, key: &str, value: &str) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO nix_meta(key, value) VALUES($1, $2)
             ON CONFLICT(key) DO UPDATE SET value = EXCLUDED.value",
            &[&key, &value],
        )
        .await?;
        Ok(())
    }

    pub async fn replace_nix_packages(&self, rows: Vec<NixPkgRow>) -> Result<usize> {
        let mut c = self.conn().await?;
        let tx = c.transaction().await?;

        tx.execute("TRUNCATE nix_pkg", &[]).await?;

        // Batch in chunks to avoid oversized statements.
        const BATCH: usize = 500;
        for chunk in rows.chunks(BATCH) {
            let mut sql = String::from(
                "INSERT INTO nix_pkg (attr_name, pname, version, description,
                 long_description, main_program, homepage, license, position,
                 platforms, maintainers, broken, insecure, unfree, search_vec) VALUES ",
            );
            let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = Vec::new();
            let mut param_idx = 1u32;

            // We need owned storage for bools since we borrow references into params.
            struct RowVals {
                attr_name: String,
                pname: String,
                version: String,
                description: String,
                long_description: String,
                main_program: String,
                homepage: String,
                license: String,
                position: String,
                platforms: String,
                maintainers: String,
                broken: bool,
                insecure: bool,
                unfree: bool,
            }
            let vals: Vec<RowVals> = chunk
                .iter()
                .map(|r| RowVals {
                    attr_name: r.attr_name.clone(),
                    pname: r.pname.clone(),
                    version: r.version.clone(),
                    description: r.description.clone(),
                    long_description: r.long_description.clone(),
                    main_program: r.main_program.clone(),
                    homepage: r.homepage.clone(),
                    license: r.license.clone(),
                    position: r.position.clone(),
                    platforms: r.platforms.clone(),
                    maintainers: r.maintainers.clone(),
                    broken: r.broken,
                    insecure: r.insecure,
                    unfree: r.unfree,
                })
                .collect();

            for (i, v) in vals.iter().enumerate() {
                if i > 0 {
                    sql.push(',');
                }
                let p = param_idx;
                sql.push_str(&format!(
                    "(${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, \
                     setweight(to_tsvector('simple', ${}), 'A') || \
                     setweight(to_tsvector('simple', ${}), 'B') || \
                     setweight(to_tsvector('simple', ${}), 'C') || \
                     setweight(to_tsvector('simple', ${}), 'D'))",
                    p,
                    p + 1,
                    p + 2,
                    p + 3,
                    p + 4,
                    p + 5,
                    p + 6,
                    p + 7,
                    p + 8,
                    p + 9,
                    p + 10,
                    p + 11,
                    p + 12,
                    p + 13,
                    // tsvector weights: A=attr_name, B=pname, C=main_program, D=description
                    p,
                    p + 1,
                    p + 5,
                    p + 3,
                ));
                param_idx += 14;

                params.push(&v.attr_name);
                params.push(&v.pname);
                params.push(&v.version);
                params.push(&v.description);
                params.push(&v.long_description);
                params.push(&v.main_program);
                params.push(&v.homepage);
                params.push(&v.license);
                params.push(&v.position);
                params.push(&v.platforms);
                params.push(&v.maintainers);
                params.push(&v.broken);
                params.push(&v.insecure);
                params.push(&v.unfree);
            }

            tx.execute(&sql, &params).await?;
        }

        tx.commit().await?;
        Ok(rows.len())
    }

    pub async fn replace_nix_options(&self, rows: Vec<NixOptRow>) -> Result<usize> {
        let mut c = self.conn().await?;
        let tx = c.transaction().await?;

        tx.execute("TRUNCATE nix_opt", &[]).await?;

        const BATCH: usize = 500;
        for chunk in rows.chunks(BATCH) {
            let mut sql = String::from(
                "INSERT INTO nix_opt (name, type_, default_, description, search_vec) VALUES ",
            );
            let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = Vec::new();
            let mut param_idx = 1u32;

            struct RowVals {
                name: String,
                type_: String,
                default_: String,
                description: String,
            }
            let vals: Vec<RowVals> = chunk
                .iter()
                .map(|r| RowVals {
                    name: r.name.clone(),
                    type_: r.type_.clone(),
                    default_: r.default_.clone(),
                    description: r.description.clone(),
                })
                .collect();

            for (i, v) in vals.iter().enumerate() {
                if i > 0 {
                    sql.push(',');
                }
                let p = param_idx;
                sql.push_str(&format!(
                    "(${}, ${}, ${}, ${}, \
                     setweight(to_tsvector('simple', ${}), 'A') || \
                     setweight(to_tsvector('simple', ${}), 'D'))",
                    p,
                    p + 1,
                    p + 2,
                    p + 3,
                    // A=name, D=description
                    p,
                    p + 3,
                ));
                param_idx += 4;

                params.push(&v.name);
                params.push(&v.type_);
                params.push(&v.default_);
                params.push(&v.description);
            }

            tx.execute(&sql, &params).await?;
        }

        tx.commit().await?;
        Ok(rows.len())
    }

    pub async fn search_nix_packages(&self, query: &str, limit: i64) -> Result<Vec<NixPkgRow>> {
        let c = self.conn().await?;
        let raw = query.trim().to_string();
        let rows = c
            .query(
                "SELECT attr_name, pname, version, description, long_description,
                        main_program, homepage, license, position, platforms,
                        maintainers, broken, insecure, unfree
                 FROM nix_pkg
                 WHERE search_vec @@ plainto_tsquery('simple', $1)
                    OR attr_name = $2 OR pname = $2 OR main_program = $2
                 ORDER BY
                   (attr_name = $2) DESC,
                   (pname = $2) DESC,
                   (main_program = $2) DESC,
                   ts_rank_cd(search_vec, plainto_tsquery('simple', $1)) DESC
                 LIMIT $3",
                &[&raw, &raw, &limit],
            )
            .await?;
        Ok(rows.iter().map(pkg_from_row).collect())
    }

    pub async fn search_nix_options(&self, query: &str, limit: i64) -> Result<Vec<NixOptRow>> {
        let c = self.conn().await?;
        let raw = query.trim().to_string();
        let prefix = format!("{}%", raw);
        let rows = c
            .query(
                "SELECT name, type_, default_, description
                 FROM nix_opt
                 WHERE name LIKE $1
                    OR search_vec @@ plainto_tsquery('simple', $2)
                 ORDER BY
                   (name = $2) DESC,
                   (name LIKE $1) DESC,
                   ts_rank_cd(search_vec, plainto_tsquery('simple', $2)) DESC
                 LIMIT $3",
                &[&prefix, &raw, &limit],
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| NixOptRow {
                name: r.get(0),
                type_: r.get(1),
                default_: r.get(2),
                description: r.get(3),
            })
            .collect())
    }

    pub async fn search_nix_programs(&self, binary: &str, limit: i64) -> Result<Vec<NixPkgRow>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT attr_name, pname, version, description, long_description,
                        main_program, homepage, license, position, platforms,
                        maintainers, broken, insecure, unfree
                 FROM nix_pkg
                 WHERE main_program = $1 OR attr_name = $1 OR pname = $1
                 ORDER BY (main_program = $1) DESC, (attr_name = $1) DESC
                 LIMIT $2",
                &[&binary, &limit],
            )
            .await?;
        Ok(rows.iter().map(pkg_from_row).collect())
    }

    // ---------- render cache ----------

    pub async fn render_cache_get(&self, doc_hash: &str) -> Result<Option<Vec<String>>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT file_ids_json FROM render_cache WHERE doc_hash = $1",
                &[&doc_hash],
            )
            .await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let json: String = row.get(0);
        // Best-effort hit counter bump.
        let _ = c
            .execute(
                "UPDATE render_cache SET hits = hits + 1 WHERE doc_hash = $1",
                &[&doc_hash],
            )
            .await;
        match serde_json::from_str::<Vec<String>>(&json) {
            Ok(v) => Ok(Some(v)),
            Err(_) => Ok(None),
        }
    }

    pub async fn render_cache_put(&self, doc_hash: &str, file_ids: &[String]) -> Result<()> {
        let c = self.conn().await?;
        let json = serde_json::to_string(file_ids).unwrap_or_else(|_| "[]".to_string());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        c.execute(
            "INSERT INTO render_cache(doc_hash, file_ids_json, created, hits)
             VALUES($1, $2, $3, 0)
             ON CONFLICT(doc_hash) DO UPDATE SET
               file_ids_json = EXCLUDED.file_ids_json, created = EXCLUDED.created",
            &[&doc_hash, &json, &now],
        )
        .await?;
        Ok(())
    }

    // ---------- inline opt-in ----------

    pub async fn inline_opt_in_get(&self, user_id: i64) -> Result<bool> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT 1 FROM inline_opt_in WHERE user_id = $1",
                &[&user_id],
            )
            .await?;
        Ok(!rows.is_empty())
    }

    pub async fn inline_opt_in_toggle(&self, user_id: i64) -> Result<bool> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT 1 FROM inline_opt_in WHERE user_id = $1",
                &[&user_id],
            )
            .await?;
        if !rows.is_empty() {
            c.execute("DELETE FROM inline_opt_in WHERE user_id = $1", &[&user_id])
                .await?;
            Ok(false)
        } else {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64;
            c.execute(
                "INSERT INTO inline_opt_in(user_id, since) VALUES($1, $2)",
                &[&user_id, &now],
            )
            .await?;
            Ok(true)
        }
    }

    // ---------- chat features ----------

    pub async fn feature_set(&self, chat_id: i64, feature: &str, value: &str) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO chat_features(chat_id, feature, value) VALUES($1, $2, $3)
             ON CONFLICT(chat_id, feature) DO UPDATE SET value = EXCLUDED.value",
            &[&chat_id, &feature, &value],
        )
        .await?;
        Ok(())
    }

    pub async fn feature_rules_for_chat(&self, chat_id: i64) -> Result<Vec<(String, String)>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT feature, value FROM chat_features
                 WHERE chat_id = $1 ORDER BY feature",
                &[&chat_id],
            )
            .await?;
        Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
    }

    pub async fn feature_clear_prefix(&self, chat_id: i64, prefix: &str) -> Result<usize> {
        let c = self.conn().await?;
        let like = format!("{prefix}.%");
        let n = c
            .execute(
                "DELETE FROM chat_features
                 WHERE chat_id = $1 AND (feature = $2 OR feature LIKE $3)",
                &[&chat_id, &prefix, &like],
            )
            .await?;
        Ok(n as usize)
    }

    pub async fn feature_clear(&self, chat_id: i64, feature: &str) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "DELETE FROM chat_features WHERE chat_id = $1 AND feature = $2",
            &[&chat_id, &feature],
        )
        .await?;
        Ok(())
    }

    pub async fn insert_music_link(&self, record: MusicLinkRecord) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO music_links
             (chat_id, message_id, user_id, source_url, source_host, service,
              songlink_url, entity_unique_id, status, error, created_at, title)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
            &[
                &record.chat_id,
                &record.message_id,
                &record.user_id,
                &record.source_url,
                &record.source_host,
                &record.service,
                &record.songlink_url,
                &record.entity_unique_id,
                &record.status,
                &record.error,
                &record.created_at,
                &record.title,
            ],
        )
        .await?;
        Ok(())
    }

    pub async fn music_since(&self, chat_id: i64, since: i64) -> Result<Vec<MusicShare>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT m.title, m.songlink_url, u.user_name
                 FROM music_links m
                 LEFT JOIN user_membership u
                   ON u.user_id = m.user_id AND u.chat_id = m.chat_id
                 WHERE m.chat_id = $1 AND m.created_at >= $2
                   AND m.songlink_url IS NOT NULL
                 ORDER BY m.created_at, m.id",
                &[&chat_id, &since],
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| MusicShare {
                title: r.get(0),
                songlink_url: r.get(1),
                user_name: r.get(2),
            })
            .collect())
    }

    pub async fn chats_with_rules(&self) -> Result<Vec<i64>> {
        let c = self.conn().await?;
        let rows = c
            .query("SELECT DISTINCT chat_id FROM chat_features", &[])
            .await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    pub async fn digest_sent_at(&self, chat_id: i64) -> Result<Option<i64>> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT sent_at FROM music_digests WHERE chat_id = $1",
                &[&chat_id],
            )
            .await?;
        Ok(row.map(|r| r.get(0)))
    }

    pub async fn digest_mark_sent(&self, chat_id: i64, now: i64) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO music_digests(chat_id, sent_at) VALUES($1, $2)
             ON CONFLICT(chat_id) DO UPDATE SET sent_at = EXCLUDED.sent_at",
            &[&chat_id, &now],
        )
        .await?;
        Ok(())
    }

    // ---------- chat sticker packs ----------

    pub async fn chat_pack(&self, chat_id: i64) -> Result<Option<ChatPack>> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT name, title FROM chat_packs WHERE chat_id = $1",
                &[&chat_id],
            )
            .await?;
        Ok(row.map(|r| ChatPack {
            name: r.get(0),
            title: r.get(1),
        }))
    }

    pub async fn chat_pack_create(
        &self,
        chat_id: i64,
        name: &str,
        title: &str,
        now: i64,
    ) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO chat_packs(chat_id, name, title, created_at) VALUES($1, $2, $3, $4)
             ON CONFLICT(chat_id) DO NOTHING",
            &[&chat_id, &name, &title, &now],
        )
        .await?;
        Ok(())
    }

    pub async fn chat_pack_rename(&self, chat_id: i64, title: &str) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "UPDATE chat_packs SET title = $2 WHERE chat_id = $1",
            &[&chat_id, &title],
        )
        .await?;
        Ok(())
    }

    // ---------- taught replies ----------

    pub async fn teach(&self, chat_id: i64, reply: &TaughtReply, now: i64) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO taught_replies
                 (chat_id, phrase, reply, kind, rate, user_id, created_at)
                 VALUES($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT(chat_id, phrase, reply) DO UPDATE SET rate = EXCLUDED.rate",
            &[
                &chat_id,
                &reply.phrase,
                &reply.reply,
                &reply.kind,
                &reply.rate,
                &reply.user_id,
                &now,
            ],
        )
        .await?;
        Ok(())
    }

    pub async fn taught(&self, chat_id: i64) -> Result<Vec<TaughtReply>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT phrase, reply, kind, rate, user_id FROM taught_replies
                 WHERE chat_id = $1 ORDER BY id",
                &[&chat_id],
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| TaughtReply {
                phrase: r.get(0),
                reply: r.get(1),
                kind: r.get(2),
                rate: r.get(3),
                user_id: r.get(4),
            })
            .collect())
    }

    pub async fn forget(&self, chat_id: i64, phrase: &str, author: Option<i64>) -> Result<usize> {
        let c = self.conn().await?;
        let n = c
            .execute(
                "DELETE FROM taught_replies
                 WHERE chat_id = $1 AND phrase = $2 AND ($3::BIGINT IS NULL OR user_id = $3)",
                &[&chat_id, &phrase, &author],
            )
            .await?;
        Ok(n as usize)
    }

    // ---------- watches ----------

    pub async fn watch_add(&self, watch: &Watch, user_id: i64, now: i64) -> Result<bool> {
        let c = self.conn().await?;
        let n = c
            .execute(
                "INSERT INTO watches
                 (chat_id, kind, target, record_type, last_value, user_id, created_at)
                 VALUES($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT(chat_id, kind, target, record_type) DO NOTHING",
                &[
                    &watch.chat_id,
                    &watch.kind,
                    &watch.target,
                    &watch.record_type,
                    &watch.last_value,
                    &user_id,
                    &now,
                ],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn watches(&self, chat_id: Option<i64>) -> Result<Vec<Watch>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT id, chat_id, kind, target, record_type, last_value, pending_value
                 FROM watches WHERE $1::BIGINT IS NULL OR chat_id = $1 ORDER BY id",
                &[&chat_id],
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| Watch {
                id: r.get(0),
                chat_id: r.get(1),
                kind: r.get(2),
                target: r.get(3),
                record_type: r.get(4),
                last_value: r.get(5),
                pending_value: r.get(6),
            })
            .collect())
    }

    pub async fn watch_update(
        &self,
        id: i64,
        last_value: &str,
        pending_value: Option<&str>,
    ) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "UPDATE watches SET last_value = $2, pending_value = $3 WHERE id = $1",
            &[&id, &last_value, &pending_value],
        )
        .await?;
        Ok(())
    }

    pub async fn watch_remove(&self, chat_id: i64, id: i64) -> Result<bool> {
        let c = self.conn().await?;
        let n = c
            .execute(
                "DELETE FROM watches WHERE chat_id = $1 AND id = $2",
                &[&chat_id, &id],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn watch_remove_chat(&self, chat_id: i64) -> Result<()> {
        let c = self.conn().await?;
        c.execute("DELETE FROM watches WHERE chat_id = $1", &[&chat_id])
            .await?;
        Ok(())
    }

    // ---------- pond ----------

    pub async fn pond_load(&self, user: i64) -> Result<Option<PondRow>> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT step, state, pending FROM pond_players WHERE user_id = $1",
                &[&user],
            )
            .await?;
        Ok(row.map(|r| PondRow {
            step: r.get(0),
            state: r.get(1),
            pending: r.get(2),
        }))
    }

    pub async fn pond_offer(&self, user: i64, row: &PondRow, place: &str, now: i64) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO pond_players(user_id, step, state, pending, place, updated_at)
             VALUES($1, $2, $3, $4, $5, $6)
             ON CONFLICT(user_id) DO UPDATE SET pending = EXCLUDED.pending
             WHERE pond_players.step = EXCLUDED.step",
            &[&user, &row.step, &row.state, &row.pending, &place, &now],
        )
        .await?;
        Ok(())
    }

    pub async fn pond_commit(
        &self,
        user: i64,
        step: i64,
        state: &str,
        place: &str,
        now: i64,
    ) -> Result<bool> {
        let c = self.conn().await?;
        let n = c
            .execute(
                "UPDATE pond_players
                 SET step = step + 1, state = $3, pending = NULL, place = $4, updated_at = $5
                 WHERE user_id = $1 AND step = $2",
                &[&user, &step, &state, &place, &now],
            )
            .await?;
        Ok(n > 0)
    }

    pub async fn pond_gift(&self, user: i64) -> Result<Option<(i64, String)>> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT id, item FROM pond_gifts WHERE user_id = $1 ORDER BY id LIMIT 1",
                &[&user],
            )
            .await?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    pub async fn pond_gift_remove(&self, id: i64) -> Result<()> {
        let c = self.conn().await?;
        c.execute("DELETE FROM pond_gifts WHERE id = $1", &[&id])
            .await?;
        Ok(())
    }

    pub async fn pond_throw(
        &self,
        from: i64,
        item: &str,
        place: Option<&str>,
        since: i64,
        now: i64,
    ) -> Result<()> {
        let c = self.conn().await?;
        let to: i64 = c
            .query_opt(
                "SELECT user_id FROM pond_players
                 WHERE user_id <> $1 AND updated_at >= $2 AND step > 0
                 ORDER BY (place = COALESCE($3, '')) DESC, RANDOM() LIMIT 1",
                &[&from, &since, &place],
            )
            .await?
            .map_or(from, |r| r.get(0));
        c.execute(
            "INSERT INTO pond_gifts(user_id, item, created_at) VALUES($1, $2, $3)",
            &[&to, &item, &now],
        )
        .await?;
        Ok(())
    }

    pub async fn pond_give(&self, to: i64, item: &str, now: i64) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO pond_gifts(user_id, item, created_at) VALUES($1, $2, $3)",
            &[&to, &item, &now],
        )
        .await?;
        Ok(())
    }

    pub async fn pond_crowd(&self, q: &CrowdQuery) -> Result<PondCrowd> {
        let c = self.conn().await?;
        let r = c
            .query_one(
                "SELECT
                   (SELECT COUNT(*) FROM pond_players WHERE step > 0 AND updated_at >= $5),
                   EXISTS(SELECT 1 FROM pond_players
                          WHERE user_id <> $1 AND place = $2 AND updated_at >= $5),
                   EXISTS(SELECT 1 FROM pond_players
                          WHERE user_id <> $1 AND place = $3 AND updated_at >= $6),
                   (SELECT user_id FROM pond_players
                    WHERE user_id <> $1 AND place = $4 AND step > 0 AND updated_at >= $5
                    ORDER BY updated_at DESC, user_id LIMIT 1),
                   (SELECT state FROM pond_players
                    WHERE user_id <> $1 AND place = $4 AND step > 0 AND updated_at >= $5
                    ORDER BY updated_at DESC, user_id LIMIT 1)",
                &[&q.user, &q.trap, &q.rooms, &q.pond, &q.since, &q.lately],
            )
            .await?;
        let neighbour: Option<i64> = r.get(3);
        Ok(PondCrowd {
            active: r.get(0),
            stuck: r.get(1),
            company: r.get(2),
            neighbour: neighbour.zip(r.get(4)),
        })
    }

    pub async fn pond_stats(&self) -> Result<(i64, i64)> {
        let c = self.conn().await?;
        let r = c
            .query_one(
                "SELECT COUNT(*), COALESCE(SUM(step), 0)::BIGINT FROM pond_players WHERE step > 0",
                &[],
            )
            .await?;
        Ok((r.get(0), r.get(1)))
    }

    // ---------- chat membership + tea visibility ----------

    pub async fn touch_chat_member(
        &self,
        user_id: i64,
        chat_id: i64,
        user_name: String,
        now_unix: i64,
    ) -> Result<()> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO user_membership(user_id, chat_id, last_seen, user_name)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT(user_id, chat_id) DO UPDATE SET
                 last_seen = EXCLUDED.last_seen,
                 user_name = EXCLUDED.user_name",
            &[&user_id, &chat_id, &now_unix, &user_name],
        )
        .await?;
        Ok(())
    }

    pub async fn users_in_chat(&self, chat_id: i64) -> Result<Vec<i64>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT user_id FROM user_membership WHERE chat_id = $1",
                &[&chat_id],
            )
            .await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    pub async fn chats_for_user(&self, user_id: i64) -> Result<Vec<i64>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT chat_id FROM user_membership WHERE user_id = $1",
                &[&user_id],
            )
            .await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    pub async fn set_chat_tea_aware(&self, chat_id: i64, on: bool) -> Result<()> {
        let c = self.conn().await?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        c.execute(
            "INSERT INTO cha_chat_settings(chat_id, tea_aware, set_at)
             VALUES ($1, $2, $3)
             ON CONFLICT(chat_id) DO UPDATE SET
                 tea_aware = EXCLUDED.tea_aware,
                 set_at    = EXCLUDED.set_at",
            &[&chat_id, &on, &now],
        )
        .await?;
        Ok(())
    }

    pub async fn is_chat_tea_aware(&self, chat_id: i64) -> Result<bool> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT tea_aware FROM cha_chat_settings WHERE chat_id = $1",
                &[&chat_id],
            )
            .await?;
        Ok(rows.first().map(|r| r.get::<_, bool>(0)).unwrap_or(false))
    }

    pub async fn tea_aware_chats(&self) -> Result<HashSet<i64>> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT chat_id FROM cha_chat_settings WHERE tea_aware = TRUE",
                &[],
            )
            .await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }
}

fn pkg_from_row(r: &tokio_postgres::Row) -> NixPkgRow {
    NixPkgRow {
        attr_name: r.get(0),
        pname: r.get(1),
        version: r.get(2),
        description: r.get(3),
        long_description: r.get(4),
        main_program: r.get(5),
        homepage: r.get(6),
        license: r.get(7),
        position: r.get(8),
        platforms: r.get(9),
        maintainers: r.get(10),
        broken: r.get(11),
        insecure: r.get(12),
        unfree: r.get(13),
    }
}
