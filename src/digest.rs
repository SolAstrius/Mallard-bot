//! Weekly "who shared what" music digest, and `/music` on demand.

use std::time::Duration;

use chrono::{DateTime, Datelike, Local, NaiveTime, TimeDelta, TimeZone};
use teloxide::prelude::*;
use teloxide::types::{LinkPreviewOptions, ParseMode};

use crate::bot::{html_escape, now_unix};
use crate::db::{Db, MusicShare};
use crate::features;

/// Off by default and outside `ambient.*`: it records links nobody asked the
/// bot about, so a chat has to choose it explicitly.
pub const FLAG: &str = "music.digest";

const TICK: Duration = Duration::from_secs(600);
const HOUR: u32 = 19;
/// After an outage, a digest later than this is skipped.
const LATE_LIMIT: TimeDelta = TimeDelta::hours(4);
const WEEK_SECS: i64 = 7 * 24 * 3600;
const MAX_TRACKS: usize = 30;

pub fn spawn(bot: Bot, db: Db) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        loop {
            tick.tick().await;
            let now = Local::now();
            let Some(slot) = current_slot(now) else {
                continue;
            };
            if let Err(e) = send_due(&bot, &db, slot.timestamp()).await {
                log::warn!("music digest: {e:#}");
            }
        }
    });
}

/// The Sunday-evening slot `now` falls into, if any.
fn current_slot<Tz: TimeZone>(now: DateTime<Tz>) -> Option<DateTime<Tz>> {
    let days = now.weekday().num_days_from_sunday() as i64;
    let sunday = now.date_naive() - TimeDelta::days(days);
    let slot = sunday
        .and_time(NaiveTime::from_hms_opt(HOUR, 0, 0)?)
        .and_local_timezone(now.timezone())
        .earliest()?;
    let age = now.signed_duration_since(slot.clone());
    (age >= TimeDelta::zero() && age < LATE_LIMIT).then_some(slot)
}

async fn send_due(bot: &Bot, db: &Db, slot: i64) -> anyhow::Result<()> {
    for chat in db.chats_with_rules().await? {
        let rules = db.feature_rules_for_chat(chat).await?;
        if !enabled(&rules) || db.digest_sent_at(chat).await?.is_some_and(|t| t >= slot) {
            continue;
        }
        if let Some(text) = render(&db.music_since(chat, slot - WEEK_SECS).await?) {
            if let Err(e) = send(bot, ChatId(chat), &text).await {
                log::warn!("music digest to {chat}: {e}");
                continue;
            }
        }
        db.digest_mark_sent(chat, now_unix()).await?;
    }
    Ok(())
}

pub fn enabled(rules: &[(String, String)]) -> bool {
    features::parse_bool(&features::resolve(rules, FLAG).0).unwrap_or(false)
}

/// `/music` — the last seven days.
pub async fn handle(bot: &Bot, msg: &Message, db: &Db) -> anyhow::Result<()> {
    let shares = db
        .music_since(msg.chat.id.0, now_unix() - WEEK_SECS)
        .await?;
    let text = render(&shares).unwrap_or_else(|| {
        "За неделю музыки не было. Чтобы кряква замечала все ссылки: /feature music.digest on"
            .to_string()
    });
    send(bot, msg.chat.id, &text).await?;
    Ok(())
}

async fn send(bot: &Bot, chat: ChatId, text: &str) -> Result<Message, teloxide::RequestError> {
    bot.send_message(chat, text)
        .parse_mode(ParseMode::Html)
        .link_preview_options(LinkPreviewOptions {
            is_disabled: true,
            url: None,
            prefer_small_media: false,
            prefer_large_media: false,
            show_above_text: false,
        })
        .await
}

/// Tracks in the order they first appeared, each with everyone who shared
/// it. Names lose their `@` so the digest doesn't ping people.
fn render(shares: &[MusicShare]) -> Option<String> {
    let mut tracks: Vec<(&MusicShare, Vec<&str>)> = Vec::new();
    for share in shares {
        let i = match tracks
            .iter()
            .position(|(t, _)| t.songlink_url == share.songlink_url)
        {
            Some(i) => i,
            None => {
                tracks.push((share, Vec::new()));
                tracks.len() - 1
            }
        };
        if let Some(name) = share.user_name.as_deref() {
            let name = name.trim_start_matches('@');
            if !tracks[i].1.contains(&name) {
                tracks[i].1.push(name);
            }
        }
    }
    if tracks.is_empty() {
        return None;
    }
    let mut out = String::from("🎵 <b>Музыка недели</b>\n");
    for (track, names) in tracks.iter().take(MAX_TRACKS) {
        let title = track.title.as_deref().unwrap_or(&track.songlink_url);
        out.push_str(&format!(
            "• <a href=\"{}\">{}</a>",
            html_escape(&track.songlink_url),
            html_escape(&crate::bot::truncate_chars(title, 70))
        ));
        if !names.is_empty() {
            out.push_str(&format!(" — {}", html_escape(&names.join(", "))));
        }
        out.push('\n');
    }
    if tracks.len() > MAX_TRACKS {
        out.push_str(&format!("и ещё {}", tracks.len() - MAX_TRACKS));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn share(title: &str, url: &str, user: &str) -> MusicShare {
        MusicShare {
            title: Some(title.to_string()),
            songlink_url: url.to_string(),
            user_name: Some(user.to_string()),
        }
    }

    #[test]
    fn slot_is_sunday_evening() {
        let msk = FixedOffset::east_opt(3 * 3600).unwrap();
        // 2026-12-27 is a Sunday.
        let at = |d, h, m| msk.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap();
        assert_eq!(current_slot(at(27, 18, 59)), None);
        assert_eq!(current_slot(at(27, 19, 0)), Some(at(27, 19, 0)));
        assert_eq!(current_slot(at(27, 22, 59)), Some(at(27, 19, 0)));
        assert_eq!(current_slot(at(27, 23, 0)), None);
        assert_eq!(current_slot(at(28, 19, 30)), None);
    }

    #[test]
    fn digest_groups_tracks_and_does_not_ping() {
        assert_eq!(render(&[]), None);
        let text = render(&[
            share("A & B by C", "https://song.link/s/1", "@sol"),
            share("D by E", "https://song.link/s/2", "Утка"),
            share("A & B by C", "https://song.link/s/1", "Утка"),
            share("A & B by C", "https://song.link/s/1", "@sol"),
        ])
        .unwrap();
        assert_eq!(
            text,
            "🎵 <b>Музыка недели</b>\n\
             • <a href=\"https://song.link/s/1\">A &amp; B by C</a> — sol, Утка\n\
             • <a href=\"https://song.link/s/2\">D by E</a> — Утка\n"
        );
    }
}
