//! Telegram and storage side of the [`pond`](crate::pond) game.
//!
//! Opening the inline menu works out what every choice would do and stores
//! it; picking one applies exactly that. Reopening the menu shows the same
//! outcomes, so a press can't be re-rolled.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use teloxide::prelude::*;
use teloxide::types::{
    ChosenInlineResult, InlineKeyboardButton, InlineKeyboardMarkup, InlineQueryResult,
    InlineQueryResultArticle, InputMessageContent, InputMessageContentText,
};

use crate::bot::{download_file, now_unix, replied_document, BotConfig};
use crate::db::{Db, PondRow};
use crate::pond::{self, Outcome, Pond, State};

const PREFIX: &str = "pond";
/// Thrown bread only reaches players seen this recently.
const ACTIVE_SECS: i64 = 30 * 24 * 3600;

static OFFERED: AtomicU64 = AtomicU64::new(0);
static PLAYED: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    gift: Option<i64>,
    /// By [`pond::Action::id`].
    outcomes: BTreeMap<String, Outcome>,
}

/// Menu entries for this player; empty when the game is off or storage fails.
pub async fn menu(db: &Db, user: UserId) -> Vec<InlineQueryResult> {
    let Some(pond) = pond::current() else {
        return Vec::new();
    };
    match offer(db, &pond, user.0 as i64).await {
        Ok(menu) => {
            OFFERED.fetch_add(1, Ordering::Relaxed);
            menu.into_iter().map(|e| article(&pond, e)).collect()
        }
        Err(e) => {
            log::warn!("pond menu for {user}: {e:#}");
            Vec::new()
        }
    }
}

struct Entry {
    id: String,
    label: String,
    outcome: Outcome,
}

async fn offer(db: &Db, pond: &Pond, user: i64) -> anyhow::Result<Vec<Entry>> {
    let row = db.pond_load(user).await?;
    let step = row.as_ref().map_or(0, |r| r.step);
    let state = row
        .as_ref()
        .and_then(|r| serde_json::from_str::<State>(&r.state).ok())
        .unwrap_or_else(|| pond.newcomer());
    let actions = pond.menu(&state);

    let stored = row
        .and_then(|r| r.pending)
        .and_then(|p| serde_json::from_str::<Pending>(&p).ok())
        .filter(|p| {
            actions
                .iter()
                .all(|(a, _)| p.outcomes.contains_key(&a.id()))
        });
    let pending = match stored {
        Some(p) => p,
        None => {
            let gift = db.pond_gift(user).await?;
            let item = gift.as_ref().map(|(_, item)| item.as_str());
            let outcomes = actions
                .iter()
                .map(|(a, _)| (a.id(), pond.press(&state, a, item, &mut rand::thread_rng())))
                .collect();
            let pending = Pending {
                gift: gift.as_ref().map(|(id, _)| *id),
                outcomes,
            };
            let row = PondRow {
                step,
                state: serde_json::to_string(&state)?,
                pending: Some(serde_json::to_string(&pending)?),
            };
            db.pond_offer(user, &row, &state.place, now_unix()).await?;
            pending
        }
    };
    let mut outcomes = pending.outcomes;
    Ok(actions
        .into_iter()
        .filter_map(|(action, label)| {
            let action = action.id();
            Some(Entry {
                id: format!("{PREFIX}:{step}:{action}"),
                label,
                outcome: outcomes.remove(&action)?,
            })
        })
        .collect())
}

fn article(pond: &Pond, entry: Entry) -> InlineQueryResult {
    let button = InlineKeyboardButton::switch_inline_query_current_chat(
        pond.button(&entry.outcome.state).to_string(),
        "",
    );
    InlineQueryResultArticle::new(
        entry.id,
        entry.label,
        InputMessageContent::Text(InputMessageContentText::new(entry.outcome.card)),
    )
    .reply_markup(InlineKeyboardMarkup::new([[button]]))
    .into()
}

/// A menu entry was sent to a chat. Telegram reports this only while inline
/// feedback is enabled for the bot in BotFather.
pub async fn chosen(result: ChosenInlineResult, config: BotConfig) -> anyhow::Result<()> {
    if let Err(e) = play(&config.db, result.from.id.0 as i64, &result.result_id).await {
        log::warn!("pond press by {}: {e:#}", result.from.id);
    }
    Ok(())
}

async fn play(db: &Db, user: i64, result_id: &str) -> anyhow::Result<bool> {
    let mut parts = result_id.splitn(3, ':');
    let (Some(PREFIX), Some(step), Some(action)) = (parts.next(), parts.next(), parts.next())
    else {
        return Ok(false);
    };
    PLAYED.fetch_add(1, Ordering::Relaxed);
    let step: i64 = step.parse()?;
    let Some(pending) = db
        .pond_load(user)
        .await?
        .filter(|r| r.step == step)
        .and_then(|r| r.pending)
    else {
        return Ok(false);
    };
    let mut pending: Pending = serde_json::from_str(&pending)?;
    let Some(outcome) = pending.outcomes.remove(action) else {
        return Ok(false);
    };
    let state = serde_json::to_string(&outcome.state)?;
    let now = now_unix();
    if !db
        .pond_commit(user, step, &state, &outcome.state.place, now)
        .await?
    {
        return Ok(false);
    }
    if let (true, Some(id)) = (outcome.took_gift, pending.gift) {
        db.pond_gift_remove(id).await?;
    }
    if let Some(item) = &outcome.thrown {
        let place = pond::current().and_then(|p| p.waiting_for(item).map(str::to_string));
        db.pond_throw(user, item, place.as_deref(), now - ACTIVE_SECS, now)
            .await?;
    }
    Ok(true)
}

/// `/pond` — bot admin only. Bare: reload the story file and show counters.
/// As a reply to a file: check it, save it and switch to it.
pub async fn handle(
    bot: &Bot,
    msg: &Message,
    config: &BotConfig,
) -> anyhow::Result<Option<String>> {
    let sender = msg.from.as_ref().map(|u| u.id);
    if config.admin_id.is_none() || sender != config.admin_id || !msg.chat.is_private() {
        return Ok(None);
    }
    let loaded = match replied_document(msg) {
        Some(doc) => {
            let bytes = download_file(bot, doc.file.id.clone()).await?;
            std::str::from_utf8(&bytes)
                .map_err(|e| e.to_string())
                .and_then(pond::replace)
        }
        None => pond::reload(),
    };
    Ok(Some(match loaded {
        Err(e) => format!("Не ква, в файле ошибка: {e}"),
        Ok(None) => format!("Пруда нет: {}", pond::on_disk_path().display()),
        Ok(Some(stories)) => {
            let (players, presses) = config.db.pond_stats().await?;
            let (offered, played) = (
                OFFERED.load(Ordering::Relaxed),
                PLAYED.load(Ordering::Relaxed),
            );
            let mut out = format!(
                "Историй: {stories}\nИгроков: {players}\nНажатий: {presses}\n\
                 С запуска: меню {offered}, нажатий {played}"
            );
            if offered >= 5 && played == 0 {
                out.push_str("\n\nНажатия не приходят. @BotFather → /setinlinefeedback → 100%.");
            }
            out
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"
event_every = 2
first_within = 1
start = "pond"
[place.pond]
verb = "Вы плаваете"
button = "Плавать"
[item.bread]
throw = "Бросить"
thrown = "Вы бросили хлеб"
story = "bread"
[[story]]
id = "bread"
place = "pond"
weight = 1
gift = "bread"
gift_step = "fell"
[[story.step]]
id = "found"
head = "Вы нашли хлеб"
give = ["bread"]
then = "have"
[[story.step]]
id = "fell"
head = "Упал хлеб"
give = ["bread"]
[[story.step]]
id = "have"
line = "Хлеб"
lasts = 0
"#;

    fn cards(menu: &[Entry]) -> Vec<(&str, &str)> {
        menu.iter()
            .map(|e| (e.id.as_str(), e.outcome.card.as_str()))
            .collect()
    }

    #[tokio::test]
    async fn a_press_applies_once_and_bread_reaches_someone() {
        let pond = pond::parse(FILE).unwrap();
        for (_dir, db) in crate::db::test_backends().await {
            let menu = offer(&db, &pond, 101).await.unwrap();
            assert_eq!(menu[0].outcome.card, "Вы нашли хлеб");
            let again = offer(&db, &pond, 101).await.unwrap();
            assert_eq!(cards(&menu), cards(&again));

            assert!(play(&db, 101, "pond:0:move").await.unwrap());
            assert!(!play(&db, 101, "pond:0:move").await.unwrap());
            assert!(!play(&db, 101, "something-else").await.unwrap());
            assert!(!play(&db, 999, "pond:0:move").await.unwrap());

            // Alone in the pond: the bread comes back.
            offer(&db, &pond, 101).await.unwrap();
            assert!(play(&db, 101, "pond:1:throw.bread").await.unwrap());
            let (id, item) = db.pond_gift(101).await.unwrap().unwrap();
            assert_eq!(item, "bread");
            db.pond_gift_remove(id).await.unwrap();

            // With company it goes to the other player.
            offer(&db, &pond, 202).await.unwrap();
            play(&db, 202, "pond:0:move").await.unwrap();
            offer(&db, &pond, 202).await.unwrap();
            play(&db, 202, "pond:1:throw.bread").await.unwrap();
            assert!(db.pond_gift(202).await.unwrap().is_none());
            let menu = offer(&db, &pond, 101).await.unwrap();
            assert_eq!(menu[0].outcome.card, "Упал хлеб");
            assert!(play(&db, 101, "pond:2:move").await.unwrap());
            assert!(db.pond_gift(101).await.unwrap().is_none());
            assert_eq!(db.pond_stats().await.unwrap(), (2, 5));
        }
    }
}
