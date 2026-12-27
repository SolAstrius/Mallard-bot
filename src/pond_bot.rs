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

use crate::adventure::{Choice, Facts};
use crate::bot::{download_file, now_unix, replied_document, BotConfig};
use crate::db::{CrowdQuery, Db, PondRow};
use crate::pond::{self, Outcome, Pond, State};

const PREFIX: &str = "pond";
/// Thrown bread only reaches players seen this recently.
const ACTIVE_SECS: i64 = 30 * 24 * 3600;
/// Players this recent count as being around.
const AROUND_SECS: i64 = 7 * 24 * 3600;
/// Players this recent can knock from the other side.
const NEARBY_SECS: i64 = 10 * 60;
const TYPED: &str = "say";
const PICKED: &str = "pick.";

static OFFERED: AtomicU64 = AtomicU64::new(0);
static PLAYED: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    gift: Option<i64>,
    /// By [`pond::Action::id`].
    outcomes: BTreeMap<String, Outcome>,
}

#[derive(Default)]
pub struct Menu {
    /// Empty when the game is off, storage fails, or the query is text the
    /// game has no use for.
    pub results: Vec<InlineQueryResult>,
    /// The player is in the rooms, where other entries only get in the way.
    pub in_rooms: bool,
}

/// Menu entries for this player.
pub async fn menu(db: &Db, user: UserId, query: &str) -> Menu {
    let Some(pond) = pond::current() else {
        return Menu::default();
    };
    // Latin words are the bot's other inline commands.
    let first = query.chars().next();
    if first.is_some_and(|c| c.is_ascii() && !c.is_ascii_digit()) {
        return Menu::default();
    }
    match offer(db, &pond, user.0 as i64, query).await {
        Ok(menu) => {
            OFFERED.fetch_add(1, Ordering::Relaxed);
            Menu {
                in_rooms: menu.iter().any(|e| e.in_rooms),
                results: menu.into_iter().map(|e| article(&pond, e)).collect(),
            }
        }
        Err(e) => {
            log::warn!("pond menu for {user}: {e:#}");
            Menu::default()
        }
    }
}

struct Entry {
    id: String,
    label: String,
    note: Option<String>,
    outcome: Outcome,
    in_rooms: bool,
}

/// Where the player stands: their row and a usable state.
async fn load(db: &Db, pond: &Pond, user: i64) -> anyhow::Result<(Option<PondRow>, State)> {
    let row = db.pond_load(user).await?;
    let state = row
        .as_ref()
        .and_then(|r| serde_json::from_str::<State>(&r.state).ok())
        .unwrap_or_else(|| pond.newcomer());
    Ok((row, state))
}

async fn facts(db: &Db, pond: &Pond, user: i64) -> anyhow::Result<Facts> {
    let now = now_unix();
    let crowd = db
        .pond_crowd(&CrowdQuery {
            user,
            trap: pond.waiting_for("bread").unwrap_or("").to_string(),
            rooms: pond::ROOMS.to_string(),
            pond: pond.start.clone(),
            since: now - AROUND_SECS,
            lately: now - NEARBY_SECS,
        })
        .await?;
    Ok(Facts {
        ducks: crowd.active,
        boiling: crowd.stuck,
        company: crowd.company,
        pond: crowd.neighbour.and_then(|(id, state)| {
            let state: State = serde_json::from_str(&state).ok()?;
            Some((id, pond.seen_from_outside(&state)))
        }),
    })
}

/// In the rooms every command has one answer, so nothing needs storing: it
/// is worked out again when the command is sent.
async fn offer_rooms(
    db: &Db,
    pond: &Pond,
    user: i64,
    step: i64,
    state: &State,
    query: &str,
) -> anyhow::Result<Vec<Entry>> {
    let facts = facts(db, pond, user).await?;
    let commands: Vec<(String, Choice)> = if query.is_empty() {
        let menu = pond.room_menu(state, &facts).into_iter().enumerate();
        menu.map(|(i, c)| (format!("{PICKED}{i}"), c)).collect()
    } else {
        let typed = Choice {
            when: Vec::new(),
            say: query.to_string(),
            title: None,
            note: None,
        };
        vec![(TYPED.to_string(), typed)]
    };
    Ok(commands
        .into_iter()
        .filter_map(|(action, choice)| {
            Some(Entry {
                id: format!("{PREFIX}:{step}:{action}"),
                outcome: pond.say(state, &choice.say, &facts)?,
                label: choice.title.unwrap_or(choice.say),
                note: choice.note,
                in_rooms: true,
            })
        })
        .collect())
}

async fn offer(db: &Db, pond: &Pond, user: i64, query: &str) -> anyhow::Result<Vec<Entry>> {
    let (row, state) = load(db, pond, user).await?;
    let step = row.as_ref().map_or(0, |r| r.step);
    if pond.rooms(&state).is_some() {
        return offer_rooms(db, pond, user, step, &state, query).await;
    }
    if !query.is_empty() {
        return Ok(Vec::new());
    }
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
            let place = pond.whereabouts(&state);
            db.pond_offer(user, &row, place, now_unix()).await?;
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
                note: None,
                outcome: outcomes.remove(&action)?,
                in_rooms: false,
            })
        })
        .collect())
}

fn article(pond: &Pond, entry: Entry) -> InlineQueryResult {
    let button = InlineKeyboardButton::switch_inline_query_current_chat(
        pond.button(&entry.outcome.state).to_string(),
        "",
    );
    let article = InlineQueryResultArticle::new(
        entry.id,
        entry.label,
        InputMessageContent::Text(InputMessageContentText::new(entry.outcome.card)),
    )
    .reply_markup(InlineKeyboardMarkup::new([[button]]));
    match entry.note {
        Some(note) => article.description(note).into(),
        None => article.into(),
    }
}

/// A menu entry was sent to a chat. Telegram reports this only while inline
/// feedback is enabled for the bot in BotFather.
pub async fn chosen(result: ChosenInlineResult, config: BotConfig) -> anyhow::Result<()> {
    let Some(pond) = pond::current() else {
        return Ok(());
    };
    let user = result.from.id.0 as i64;
    if let Err(e) = play(&config.db, &pond, user, &result.result_id, &result.query).await {
        log::warn!("pond press by {}: {e:#}", result.from.id);
    }
    Ok(())
}

async fn play(
    db: &Db,
    pond: &Pond,
    user: i64,
    result_id: &str,
    query: &str,
) -> anyhow::Result<bool> {
    let mut parts = result_id.splitn(3, ':');
    let (Some(PREFIX), Some(step), Some(action)) = (parts.next(), parts.next(), parts.next())
    else {
        return Ok(false);
    };
    PLAYED.fetch_add(1, Ordering::Relaxed);
    let step: i64 = step.parse()?;
    let (row, before) = load(db, pond, user).await?;
    let Some(row) = row.filter(|r| r.step == step) else {
        return Ok(false);
    };
    let mut gift = None;
    let mut neighbour = None;
    let outcome = if pond.rooms(&before).is_some() {
        let facts = facts(db, pond, user).await?;
        let command = match action.strip_prefix(PICKED) {
            Some(i) => pond
                .room_menu(&before, &facts)
                .get(i.parse::<usize>()?)
                .map(|c| c.say.clone()),
            None => Some(query.to_string()),
        };
        neighbour = facts.pond.as_ref().map(|(id, _)| *id);
        command.and_then(|c| pond.say(&before, &c, &facts))
    } else {
        let Some(pending) = row.pending else {
            return Ok(false);
        };
        let mut pending: Pending = serde_json::from_str(&pending)?;
        gift = pending.gift;
        pending.outcomes.remove(action)
    };
    let Some(outcome) = outcome else {
        return Ok(false);
    };
    let state = serde_json::to_string(&outcome.state)?;
    let now = now_unix();
    if !db
        .pond_commit(user, step, &state, pond.whereabouts(&outcome.state), now)
        .await?
    {
        return Ok(false);
    }
    if let (true, Some(id)) = (outcome.took_gift, gift) {
        db.pond_gift_remove(id).await?;
    }
    if let Some(item) = &outcome.thrown {
        match neighbour.filter(|_| outcome.to_neighbour) {
            Some(to) => db.pond_give(to, item, now).await?,
            None => {
                let place = pond.waiting_for(item);
                db.pond_throw(user, item, place, now - ACTIVE_SECS, now)
                    .await?
            }
        }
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
                out.push_str("\n\nНажатия не приходят. @BotFather → /setinlinefeedback → Enabled.");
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
seen = "Там плавают"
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
            let menu = offer(&db, &pond, 101, "").await.unwrap();
            assert_eq!(menu[0].outcome.card, "Вы нашли хлеб");
            let again = offer(&db, &pond, 101, "").await.unwrap();
            assert_eq!(cards(&menu), cards(&again));

            assert!(play(&db, &pond, 101, "pond:0:move", "").await.unwrap());
            assert!(!play(&db, &pond, 101, "pond:0:move", "").await.unwrap());
            assert!(!play(&db, &pond, 101, "something-else", "").await.unwrap());
            assert!(!play(&db, &pond, 999, "pond:0:move", "").await.unwrap());

            // Alone in the pond: the bread comes back.
            offer(&db, &pond, 101, "").await.unwrap();
            assert!(play(&db, &pond, 101, "pond:1:throw.bread", "")
                .await
                .unwrap());
            let (id, item) = db.pond_gift(101).await.unwrap().unwrap();
            assert_eq!(item, "bread");
            db.pond_gift_remove(id).await.unwrap();

            // With company it goes to the other player.
            offer(&db, &pond, 202, "").await.unwrap();
            play(&db, &pond, 202, "pond:0:move", "").await.unwrap();
            offer(&db, &pond, 202, "").await.unwrap();
            play(&db, &pond, 202, "pond:1:throw.bread", "")
                .await
                .unwrap();
            assert!(db.pond_gift(202).await.unwrap().is_none());
            let menu = offer(&db, &pond, 101, "").await.unwrap();
            assert_eq!(menu[0].outcome.card, "Упал хлеб");
            assert!(play(&db, &pond, 101, "pond:2:move", "").await.unwrap());
            assert!(db.pond_gift(101).await.unwrap().is_none());
            assert_eq!(db.pond_stats().await.unwrap(), (2, 5));
        }
    }
    const ROOMS_FILE: &str = r#"
[adventure]
start = "hall"
button = "…"
door = "Дверь"
unknown = "Вы хотите {text}"
[[adventure.verb]]
id = "look"
words = ["осмотр"]
say = "Тут такого нет"
[[adventure.verb]]
id = "leave"
words = ["вернуться"]
say = "Некуда"
[adventure.object.window]
words = ["окн"]
verb = "look"
[adventure.room.hall]
look = [{ say = "Коридор" }]
menu = [{ say = "Осмотреть окно", note = "Оно тут" }, { say = "Вернуться" }]
[[adventure.act]]
verb = ["look"]
object = "window"
when = ["@pond"]
say = "{pond}"
[[adventure.act]]
verb = ["leave"]
leave = "pond"
say = "Пруд"
"#;

    #[tokio::test]
    async fn typed_commands_and_the_pond_next_door() {
        let first = "give = [\"bread\"]\nthen = \"have\"";
        assert!(FILE.contains(first));
        let file = FILE.replace(first, "enter = true\nthen = \"end\"") + ROOMS_FILE;
        let pond = pond::parse(&file).unwrap();
        for (_dir, db) in crate::db::test_backends().await {
            // Someone else plays in the pond.
            let mut other = pond.newcomer();
            let thread = pond::Thread {
                step: "have".into(),
                left: 0,
            };
            other.threads.insert("bread".into(), thread);
            let row = PondRow {
                step: 1,
                state: serde_json::to_string(&other).unwrap(),
                pending: None,
            };
            let later = now_unix() + 60;
            db.pond_offer(303, &row, "pond", later).await.unwrap();

            offer(&db, &pond, 404, "").await.unwrap();
            assert!(play(&db, &pond, 404, "pond:0:move", "").await.unwrap());
            let menu = offer(&db, &pond, 404, "").await.unwrap();
            let entry = (menu[0].id.as_str(), menu[0].label.as_str());
            assert_eq!(entry, ("pond:1:pick.0", "Осмотреть окно"));
            assert_eq!(menu[0].note.as_deref(), Some("Оно тут"));
            assert!(menu[0].in_rooms);
            assert_eq!(menu[0].outcome.card, "Там плавают\nХлеб");

            let text = "покрасить окно";
            let typed = offer(&db, &pond, 404, text).await.unwrap();
            assert_eq!(typed[0].outcome.card, "Вы хотите покрасить окно");
            assert!(play(&db, &pond, 404, "pond:1:say", text).await.unwrap());
            assert!(play(&db, &pond, 404, "pond:2:pick.1", "").await.unwrap());

            // Back in the pond the door is in the menu, and text means nothing.
            let menu = offer(&db, &pond, 404, "").await.unwrap();
            assert_eq!(menu.last().unwrap().id, "pond:3:door");
            assert!(offer(&db, &pond, 404, text).await.unwrap().is_empty());
        }
    }
}
