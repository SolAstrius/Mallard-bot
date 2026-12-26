//! `/keep` — each chat's own sticker pack.
//!
//! `/snap` and `/qva` results live in the bot's shared pack, which drops old
//! stickers. `/keep` copies one into a set that belongs to the chat and is
//! never pruned. The bot admin's account owns every set, as it does the
//! shared one.

use teloxide::prelude::*;
use teloxide::types::{MediaKind, MessageKind, Sticker, StickerFormat, StickerType};
use teloxide::{ApiError, RequestError};

use crate::bot::{can_manage_features, download_file, now_unix, truncate_chars, BotConfig};
use crate::content::random_emoji;
use crate::db::ChatPack;

/// Telegram's limit for a regular set.
const MAX_STICKERS: usize = 120;
/// Neutral on purpose: a set's title is public, a chat's name may not be.
const DEFAULT_TITLE: &str = "Пак чата";

pub async fn handle(
    bot: &Bot,
    msg: &Message,
    rest: &str,
    config: &BotConfig,
) -> anyhow::Result<String> {
    let Some(packs) = config.pack.as_ref() else {
        return Ok("Не ква, стикер-паки не настроены.".to_string());
    };
    let chat = msg.chat.id.0;
    let (sub, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));

    if sub == "title" {
        return rename(bot, msg, args.trim(), config).await;
    }
    let Some(sticker) = replied_sticker(msg) else {
        return Ok(match config.db.chat_pack(chat).await? {
            Some(p) => format!("Пак этого чата: {}", url(&p)),
            None => "У этого чата ещё нет пака. Ответьте /keep на любой стикер.".to_string(),
        });
    };
    if sub == "drop" {
        return drop_sticker(bot, msg, sticker, config).await;
    }
    if sticker.is_custom_emoji() {
        return Ok("Не ква, эмодзи в обычный пак не кладутся.".to_string());
    }
    let emoji = match sub {
        "" => sticker
            .emoji
            .clone()
            .unwrap_or_else(|| random_emoji().to_string()),
        e if emojis::get(e).is_some() => e.to_string(),
        _ => return Ok("Не ква, нужен один эмодзи: /keep 🦆".to_string()),
    };

    let pack = match config.db.chat_pack(chat).await? {
        Some(p) => p,
        None => {
            let name = new_set_name(&config.bot_username);
            config
                .db
                .chat_pack_create(chat, &name, DEFAULT_TITLE, now_unix())
                .await?;
            // Read back: someone else in the chat may have been first.
            config
                .db
                .chat_pack(chat)
                .await?
                .ok_or_else(|| anyhow::anyhow!("chat pack row vanished"))?
        }
    };
    match bot.get_sticker_set(pack.name.clone()).await {
        Ok(set) if set.stickers.len() >= MAX_STICKERS => {
            return Ok(format!(
                "Не ква, пак полный ({MAX_STICKERS}). Освободите место: /keep drop в ответ на стикер из пака."
            ));
        }
        Ok(_) | Err(RequestError::Api(ApiError::InvalidStickersSet)) => {}
        Err(e) => return Err(e.into()),
    }

    let format = if sticker.is_video() {
        StickerFormat::Video
    } else if sticker.is_animated() {
        StickerFormat::Animated
    } else {
        StickerFormat::Static
    };
    let bytes = download_file(bot, sticker.file.id.clone()).await?;
    let set = packs
        .add_to_set(
            bot,
            &pack.name,
            &pack.title,
            StickerType::Regular,
            (bytes, format),
            vec![emoji],
        )
        .await?;
    Ok(format!(
        "В гнёздышке: {}/{MAX_STICKERS}\n{}",
        set.stickers.len(),
        url(&pack)
    ))
}

async fn rename(
    bot: &Bot,
    msg: &Message,
    title: &str,
    config: &BotConfig,
) -> anyhow::Result<String> {
    if title.is_empty() {
        return Ok("Не ква, нужно название: /keep title Утиные истории".to_string());
    }
    let Some(pack) = config.db.chat_pack(msg.chat.id.0).await? else {
        return Ok("Сначала положите в пак хотя бы один стикер.".to_string());
    };
    if !can_manage_features(bot, msg, config).await {
        return Ok("Не ква, название меняют админы чата.".to_string());
    }
    let title = truncate_chars(title, 60);
    bot.set_sticker_set_title(pack.name.clone(), title.clone())
        .await?;
    config.db.chat_pack_rename(msg.chat.id.0, &title).await?;
    Ok(format!("Теперь пак называется «{title}»."))
}

async fn drop_sticker(
    bot: &Bot,
    msg: &Message,
    sticker: &Sticker,
    config: &BotConfig,
) -> anyhow::Result<String> {
    let pack = config.db.chat_pack(msg.chat.id.0).await?;
    if pack.is_none_or(|p| sticker.set_name.as_ref() != Some(&p.name)) {
        return Ok("Не ква, этот стикер не из пака чата.".to_string());
    }
    if !can_manage_features(bot, msg, config).await {
        return Ok("Не ква, убирают стикеры админы чата.".to_string());
    }
    bot.delete_sticker_from_set(sticker.file.id.0.clone())
        .await?;
    Ok("Убрала.".to_string())
}

fn replied_sticker(msg: &Message) -> Option<&Sticker> {
    match &msg.reply_to_message()?.kind {
        MessageKind::Common(c) => match &c.media_kind {
            MediaKind::Sticker(s) => Some(&s.sticker),
            _ => None,
        },
        _ => None,
    }
}

/// Random, so the public link doesn't reveal the chat id.
fn new_set_name(bot_username: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("chat_{}_by_{bot_username}", &id[..12])
}

fn url(pack: &ChatPack) -> String {
    format!("https://t.me/addstickers/{}", pack.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_names_follow_telegram_rules() {
        let name = new_set_name(&"b".repeat(32));
        assert!(name.len() <= 64);
        assert!(name.starts_with("chat_"));
        assert!(name.ends_with(&format!("_by_{}", "b".repeat(32))));
        assert!(!name.contains("__"));
        assert_ne!(name, new_set_name(&"b".repeat(32)));
    }
}
