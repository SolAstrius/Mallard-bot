//! `/watch` — tell a chat when a DNS record or a Nix channel changes.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use teloxide::prelude::*;
use teloxide::types::ParseMode;
use teloxide::{ApiError, RequestError};

use crate::bot::{can_manage_features, html_escape, now_unix, truncate_chars, BotConfig};
use crate::db::{Db, Watch};
use crate::{dns, nixstatus};

const TICK: Duration = Duration::from_secs(300);
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PER_CHAT: usize = 20;
/// Both have to agree, so geo- and round-robin answers don't look like changes.
const RESOLVERS: [IpAddr; 2] = [
    IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
    IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
];

const DNS: &str = "dns";
const NIX: &str = "nix";

pub const HELP: &str = "/watch — кряква следит и пишет в чат, когда что-то поменялось.\n\
* /watch dns example.com MX — за DNS-записью (без типа — A).\n\
* /watch nix nixos-unstable — за каналом Nix.\n\
* /watch — за чем следим.\n\
* /unwatch <номер> — перестать.\n\
Добавляют и убирают админы чата. Проверка раз в 5 минут, DNS-изменение ждёт подтверждения со второй проверки.\n\
кря-кря.";

pub async fn handle_watch(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<String> {
    let chat = msg.chat.id.0;
    let current = config.db.watches(Some(chat)).await?;
    if rest.is_empty() {
        return Ok(if current.is_empty() {
            HELP.to_string()
        } else {
            render_list(&current)
        });
    }
    let (kind, target, record_type) = match parse(rest) {
        Ok(p) => p,
        Err(e) => return Ok(format!("Не ква, {e}")),
    };
    if !can_manage_features(bot, msg, config).await {
        return Ok("Не ква, слежку включают админы чата.".to_string());
    }
    if current.len() >= MAX_PER_CHAT {
        return Ok(format!("Не ква, больше {MAX_PER_CHAT} не услежу."));
    }
    let value = match fetch(kind, &target, &record_type).await {
        Ok(v) => v,
        Err(e) => return Ok(format!("Не ква, {e}")),
    };
    let watch = Watch {
        id: 0,
        chat_id: chat,
        kind: kind.to_string(),
        target,
        record_type,
        last_value: value,
        pending_value: None,
    };
    let user = msg.from.as_ref().map(|u| u.id.0 as i64).unwrap_or(0);
    if !config.db.watch_add(&watch, user, now_unix()).await? {
        return Ok("За этим уже слежу.".to_string());
    }
    Ok(format!(
        "Слежу: {}\nСейчас: {}",
        label(&watch),
        truncate_chars(shown(&watch.last_value), 500)
    ))
}

pub async fn handle_unwatch(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<String> {
    let Ok(number) = rest.trim().parse::<usize>() else {
        return Ok("Не ква, нужен номер из /watch: /unwatch 1".to_string());
    };
    if !can_manage_features(bot, msg, config).await {
        return Ok("Не ква, слежку выключают админы чата.".to_string());
    }
    let chat = msg.chat.id.0;
    let current = config.db.watches(Some(chat)).await?;
    let Some(watch) = number.checked_sub(1).and_then(|i| current.get(i)) else {
        return Ok("Не ква, такого номера нет.".to_string());
    };
    config.db.watch_remove(chat, watch.id).await?;
    Ok(format!("Больше не слежу: {}", label(watch)))
}

fn parse(rest: &str) -> Result<(&'static str, String, String), String> {
    let mut parts = rest.split_whitespace();
    let kind = parts.next().unwrap_or("");
    let target = parts
        .next()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_lowercase();
    let extra = parts.next().unwrap_or("");
    match kind {
        "dns" if target.is_empty() => Err("нужно имя: /watch dns example.com MX".to_string()),
        "dns" => {
            let rtype = dns::parse_record_type(extra)?;
            Ok((DNS, target, rtype.to_string()))
        }
        "nix" => {
            let channel = if target.is_empty() {
                "nixos-unstable".to_string()
            } else {
                target
            };
            // The channel becomes part of a URL path.
            if !channel
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
            {
                return Err("странное имя канала.".to_string());
            }
            Ok((NIX, channel, String::new()))
        }
        _ => Err("умею следить за dns и nix: /help watch".to_string()),
    }
}

/// Current value as one comparable string; empty means "no such record".
async fn fetch(kind: &str, target: &str, record_type: &str) -> Result<String, String> {
    if kind == NIX {
        return nixstatus::fetch_channel(Some(target))
            .await
            .map(|c| c.revision)
            .map_err(|e| {
                log::warn!("watch nix {target}: {e:#}");
                "канал не отвечает или такого нет.".to_string()
            });
    }
    let rtype = dns::parse_record_type(record_type)?;
    let [a, b] = RESOLVERS.map(|ip| dns::query_at(ip, target, rtype, TIMEOUT));
    let (a, b) = tokio::join!(a, b);
    let value = |r: &dns::QueryResult| -> Result<String, String> {
        if r.is_hard_error() {
            let e = r.error.as_deref().unwrap_or("ошибка");
            return Err(format!("DNS не ответил: {e}"));
        }
        let mut rows: Vec<&str> = r.rows.iter().map(|row| row.value.as_str()).collect();
        rows.sort_unstable();
        rows.dedup();
        Ok(rows.join("\n"))
    };
    let (a, b) = (value(&a)?, value(&b)?);
    if a != b {
        return Err("разные резолверы отвечают по-разному, за такой записью не уследить.".into());
    }
    Ok(a)
}

pub fn spawn(bot: Bot, db: Db) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if let Err(e) = check_all(&bot, &db).await {
                log::warn!("watches: {e:#}");
            }
        }
    });
}

async fn check_all(bot: &Bot, db: &Db) -> anyhow::Result<()> {
    let mut fetched: HashMap<(String, String, String), Option<String>> = HashMap::new();
    for watch in db.watches(None).await? {
        let key = (
            watch.kind.clone(),
            watch.target.clone(),
            watch.record_type.clone(),
        );
        if !fetched.contains_key(&key) {
            let value = fetch(&watch.kind, &watch.target, &watch.record_type).await;
            if let Err(e) = &value {
                log::debug!("watch {}: {e}", label(&watch));
            }
            fetched.insert(key.clone(), value.ok());
        }
        let Some(value) = &fetched[&key] else {
            continue;
        };
        match advance(&watch, value) {
            Step::Same => {}
            Step::Settle => db.watch_update(watch.id, &watch.last_value, None).await?,
            Step::Pending => {
                db.watch_update(watch.id, &watch.last_value, Some(value))
                    .await?
            }
            Step::Changed => match notify(bot, &watch, value).await {
                Ok(()) => db.watch_update(watch.id, value, None).await?,
                Err(e) if is_gone(&e) => {
                    log::info!("chat {} is gone, dropping its watches", watch.chat_id);
                    db.watch_remove_chat(watch.chat_id).await?;
                }
                // Kept as is, so the next tick tries again.
                Err(e) => log::warn!("watch message to {}: {e}", watch.chat_id),
            },
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Same,
    /// The unconfirmed value went away again.
    Settle,
    /// First sighting of a new value.
    Pending,
    Changed,
}

fn advance(watch: &Watch, value: &str) -> Step {
    let pending = watch.pending_value.as_deref();
    if value == watch.last_value {
        return if pending.is_some() {
            Step::Settle
        } else {
            Step::Same
        };
    }
    // A channel revision comes from one source; DNS needs a second look.
    if watch.kind == NIX || pending == Some(value) {
        Step::Changed
    } else {
        Step::Pending
    }
}

async fn notify(bot: &Bot, watch: &Watch, value: &str) -> Result<(), RequestError> {
    bot.send_message(ChatId(watch.chat_id), render_change(watch, value))
        .parse_mode(ParseMode::Html)
        .await?;
    Ok(())
}

fn render_change(watch: &Watch, value: &str) -> String {
    let name = html_escape(&label(watch));
    if watch.kind == NIX {
        let (old, new) = (html_escape(&watch.last_value), html_escape(value));
        let short = |s: &str| s.chars().take(12).collect::<String>();
        return format!(
            "🌿 <b>{name}</b> обновился: <a href=\"https://github.com/NixOS/nixpkgs/compare/{old}...{new}\">{} → {}</a>",
            short(&old),
            short(&new)
        );
    }
    let block = |v: &str| html_escape(&truncate_chars(shown(v), 1200));
    format!(
        "👀 <b>{name}</b> изменилась\nбыло:\n<pre>{}</pre>\nстало:\n<pre>{}</pre>",
        block(&watch.last_value),
        block(value)
    )
}

fn is_gone(e: &RequestError) -> bool {
    matches!(
        e,
        RequestError::Api(
            ApiError::BotBlocked
                | ApiError::BotKicked
                | ApiError::BotKickedFromSupergroup
                | ApiError::BotKickedFromChannel
                | ApiError::ChatNotFound
                | ApiError::GroupDeactivated
                | ApiError::UserDeactivated
        )
    )
}

fn label(watch: &Watch) -> String {
    format!("{} {}", watch.target, watch.record_type)
        .trim_end()
        .to_string()
}

fn shown(value: &str) -> &str {
    if value.is_empty() {
        "записи нет"
    } else {
        value
    }
}

fn render_list(watches: &[Watch]) -> String {
    let mut out = String::from("Слежу:\n");
    for (i, w) in watches.iter().enumerate() {
        let value = shown(&w.last_value).replace('\n', ", ");
        out.push_str(&format!(
            "{}. {} — {}\n",
            i + 1,
            label(w),
            truncate_chars(&value, 80)
        ));
    }
    out.push_str("Перестать: /unwatch <номер>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(kind: &str, last: &str, pending: Option<&str>) -> Watch {
        Watch {
            id: 1,
            chat_id: 1,
            kind: kind.to_string(),
            target: "example.com".to_string(),
            record_type: "A".to_string(),
            last_value: last.to_string(),
            pending_value: pending.map(str::to_string),
        }
    }

    #[test]
    fn dns_changes_need_confirmation() {
        assert_eq!(advance(&watch(DNS, "1", None), "1"), Step::Same);
        assert_eq!(advance(&watch(DNS, "1", None), "2"), Step::Pending);
        assert_eq!(advance(&watch(DNS, "1", Some("2")), "2"), Step::Changed);
        assert_eq!(advance(&watch(DNS, "1", Some("2")), "3"), Step::Pending);
        assert_eq!(advance(&watch(DNS, "1", Some("2")), "1"), Step::Settle);
        assert_eq!(advance(&watch(NIX, "1", None), "2"), Step::Changed);
    }

    #[test]
    fn parses_targets() {
        assert_eq!(
            parse("dns Example.COM. mx"),
            Ok((DNS, "example.com".into(), "MX".into()))
        );
        assert_eq!(
            parse("dns example.com"),
            Ok((DNS, "example.com".into(), "A".into()))
        );
        assert_eq!(parse("nix"), Ok((NIX, "nixos-unstable".into(), "".into())));
        assert!(parse("dns").is_err());
        assert!(parse("dns example.com WAT").is_err());
        assert!(parse("nix ../../etc").is_err());
        assert!(parse("погода").is_err());
    }

    #[test]
    fn change_message_escapes_values() {
        let text = render_change(&watch(DNS, "", None), "<b>");
        assert!(text.contains("<pre>записи нет</pre>"));
        assert!(text.contains("<pre>&lt;b&gt;</pre>"));
    }

    #[tokio::test]
    #[ignore = "needs network"]
    async fn fetches_live_values() {
        let rev = fetch(NIX, "nixos-unstable", "").await.unwrap();
        assert_eq!(rev.len(), 40);
        assert!(!fetch(DNS, "example.com", "NS").await.unwrap().is_empty());
        assert_eq!(fetch(DNS, "nope.invalid", "A").await.unwrap(), "");
    }
}
