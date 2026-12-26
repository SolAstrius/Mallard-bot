//! `/teach слово → ответ` — replies a chat teaches the bot itself.

use rand::Rng;
use teloxide::prelude::*;
use teloxide::types::{MediaKind, MessageKind};

use crate::bot::{can_manage_features, now_unix, truncate_chars, BotConfig};
use crate::db::TaughtReply;
use crate::mallard::{match_keyword, MatchMode};

const MAX_PER_CHAT: usize = 200;
const MAX_PHRASE: usize = 64;
const MAX_REPLY: usize = 500;

pub const TEXT: &str = "text";
pub const STICKER: &str = "sticker";
pub const VOICE: &str = "voice";

pub const HELP: &str = "/teach — научить крякву отвечать в этом чате.\n\
* /teach слово → ответ (стрелка или ->)\n\
* /teach 1/5 слово → ответ — отвечать в одном случае из пяти.\n\
* /teach слово в ответ на стикер или голосовое — отвечать им.\n\
* /teach — всё, чему научили.\n\
* /forget слово — забыть. Своё может забыть каждый, чужое — админы чата.\n\
На одно слово можно дать несколько ответов, кряква выберет случайный.\n\
* /feature ambient.taught off — замолчать, ничего не забывая.\n\
кря-кря.";

pub async fn handle_teach(msg: &Message, rest: &str, config: &BotConfig) -> anyhow::Result<String> {
    let Some(from) = msg.from.as_ref() else {
        return Ok("Не ква, не вижу, кто учит.".to_string());
    };
    let chat = msg.chat.id.0;
    let known = config.db.taught(chat).await?;
    if rest.is_empty() {
        return Ok(if known.is_empty() {
            HELP.to_string()
        } else {
            render(&known)
        });
    }
    let (rate, phrase, reply, kind) = match parse(rest, replied_media(msg)) {
        Ok(p) => p,
        Err(e) => return Ok(format!("Не ква, {e}")),
    };
    let is_new = !known.iter().any(|k| k.phrase == phrase && k.reply == reply);
    if is_new && known.len() >= MAX_PER_CHAT {
        return Ok(format!(
            "Не ква, больше {MAX_PER_CHAT} не запомню. Сначала /forget."
        ));
    }
    let taught = TaughtReply {
        phrase,
        reply,
        kind,
        rate,
        user_id: from.id.0 as i64,
    };
    config.db.teach(chat, &taught, now_unix()).await?;
    Ok(match rate {
        1 => "Запомнила.".to_string(),
        n => format!("Запомнила, 1 раз из {n}."),
    })
}

pub async fn handle_forget(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<String> {
    let phrase = normalize(rest);
    let Some(from) = msg.from.as_ref().filter(|_| !phrase.is_empty()) else {
        return Ok("Не ква, что забыть? /forget слово".to_string());
    };
    let chat = msg.chat.id.0;
    if !config
        .db
        .taught(chat)
        .await?
        .iter()
        .any(|k| k.phrase == phrase)
    {
        return Ok("Такого меня не учили.".to_string());
    }
    let author = if can_manage_features(bot, msg, config).await {
        None
    } else {
        Some(from.id.0 as i64)
    };
    Ok(match config.db.forget(chat, &phrase, author).await? {
        0 => "Не ква, этому учил кто-то другой. Забыть чужое могут админы чата.".to_string(),
        _ => "Забыла.".to_string(),
    })
}

/// Everything taught for a word in this message.
pub fn matching<'t>(taught: &'t [TaughtReply], text: &str) -> Vec<&'t TaughtReply> {
    let upper = text.to_uppercase();
    taught
        .iter()
        .filter(|t| match_keyword(MatchMode::Word, &upper, &t.phrase).is_some())
        .collect()
}

/// A random taught reply for this message, with the matched byte range.
pub fn pick<'t>(
    taught: &'t [TaughtReply],
    text: &str,
    rng: &mut impl Rng,
) -> Option<(&'t TaughtReply, (usize, usize))> {
    let upper = text.to_uppercase();
    let hits: Vec<_> = taught
        .iter()
        .filter_map(|t| Some((t, match_keyword(MatchMode::Word, &upper, &t.phrase)?)))
        .filter(|(t, _)| t.rate <= 1 || rng.gen_range(0..t.rate) == 0)
        .collect();
    (!hits.is_empty()).then(|| hits[rng.gen_range(0..hits.len())])
}

fn parse(
    rest: &str,
    media: Option<(String, &str)>,
) -> Result<(i64, String, String, String), String> {
    let mut rest = rest.trim();
    let mut rate = 1;
    if let Some((first, tail)) = rest.split_once(char::is_whitespace) {
        if let Some(n) = first.strip_prefix("1/").and_then(|n| n.parse().ok()) {
            if !(1..=100_000).contains(&n) {
                return Err("частота от 1/1 до 1/100000.".to_string());
            }
            rate = n;
            rest = tail.trim();
        }
    }
    let arrow = ["→", "->", "=>"]
        .iter()
        .filter_map(|a| rest.find(a).map(|i| (i, a.len())))
        .min();
    let (phrase, reply, kind) = match (arrow, media) {
        (Some((i, len)), _) => (
            &rest[..i],
            rest[i + len..].trim().to_string(),
            TEXT.to_string(),
        ),
        (None, Some((file_id, kind))) => (rest, file_id, kind.to_string()),
        (None, None) => return Err("нужна стрелка: /teach слово → ответ".to_string()),
    };
    let phrase = normalize(phrase);
    let len = phrase.chars().count();
    if !(2..=MAX_PHRASE).contains(&len) {
        return Err(format!("слово должно быть от 2 до {MAX_PHRASE} букв."));
    }
    if reply.is_empty() {
        return Err("а что отвечать-то?".to_string());
    }
    if kind == TEXT && reply.chars().count() > MAX_REPLY {
        return Err(format!("ответ длиннее {MAX_REPLY} символов не запомню."));
    }
    Ok((rate, phrase, reply, kind))
}

fn normalize(phrase: &str) -> String {
    phrase
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

fn replied_media(msg: &Message) -> Option<(String, &'static str)> {
    match &msg.reply_to_message()?.kind {
        MessageKind::Common(c) => match &c.media_kind {
            MediaKind::Sticker(s) => Some((s.sticker.file.id.0.clone(), STICKER)),
            MediaKind::Voice(v) => Some((v.voice.file.id.0.clone(), VOICE)),
            _ => None,
        },
        _ => None,
    }
}

fn render(taught: &[TaughtReply]) -> String {
    let mut out = String::from("Меня научили:\n");
    for t in taught {
        let reply = match t.kind.as_str() {
            STICKER => "[стикер]".to_string(),
            VOICE => "[голосовое]".to_string(),
            _ => truncate_chars(&t.reply, 60),
        };
        let rate = match t.rate {
            1 => String::new(),
            n => format!(" (1/{n})"),
        };
        out.push_str(&format!("* {} → {reply}{rate}\n", t.phrase.to_lowercase()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taught(phrase: &str, reply: &str, rate: i64) -> TaughtReply {
        TaughtReply {
            phrase: phrase.to_string(),
            reply: reply.to_string(),
            kind: TEXT.to_string(),
            rate,
            user_id: 1,
        }
    }

    #[test]
    fn parses_pairs() {
        let ok = |s: &str| parse(s, None).map(|(r, p, a, _)| (r, p, a));
        let pair = |r, p: &str, a: &str| Ok((r, p.to_string(), a.to_string()));
        assert_eq!(ok("пруд → буль"), pair(1, "ПРУД", "буль"));
        assert_eq!(ok("1/5 Наш  пруд -> a → b"), pair(5, "НАШ ПРУД", "a → b"));
        assert!(ok("пруд").is_err());
        assert!(ok("п → буль").is_err());
        assert!(ok("пруд →").is_err());
        assert!(ok("1/0 пруд → буль").is_err());
        let sticker = parse("1/3 пруд", Some(("FILE".to_string(), STICKER))).unwrap();
        assert_eq!(
            sticker,
            (3, "ПРУД".into(), "FILE".into(), STICKER.to_string())
        );
    }

    #[test]
    fn matches_whole_words() {
        let known = [taught("ПРУД", "буль", 1)];
        let mut rng = rand::thread_rng();
        let (hit, (s, e)) = pick(&known, "ну что, Пруд?", &mut rng).unwrap();
        assert_eq!(hit.reply, "буль");
        assert_eq!(&"ну что, Пруд?"[s..e], "Пруд");
        assert!(pick(&known, "запруда", &mut rng).is_none());
    }

    #[test]
    fn respects_rate() {
        let known = [taught("ПРУД", "буль", 4)];
        let mut rng = rand::thread_rng();
        let hits = (0..4000)
            .filter(|_| pick(&known, "пруд", &mut rng).is_some())
            .count();
        assert!((800..1200).contains(&hits), "{hits}");
    }
}
