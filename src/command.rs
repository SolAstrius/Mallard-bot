//! The bot's slash commands.

// `BotCommands` expands to code rustc reports as unreachable.
#![allow(unreachable_code)]

use teloxide::utils::command::BotCommands;

#[derive(BotCommands, Clone)]
#[command(rename_rule = "lowercase")]
pub enum Command {
    #[command(description = "/help [команда] — справка (общая или по конкретной команде)")]
    Help(String),
    #[command(description = "сделать стикер из ответа (картинка/гифка/видео/текст)")]
    Snap(String),
    #[command(description = "сделать анимированный стикер из ответа (видео/гифка/кружок)")]
    Qva(String),
    #[command(hide)]
    Qwa(String),
    #[command(description = "звук из ответа, но не так: /krya x0.5 r")]
    Krya(String),
    #[command(description = "спектрограмма звука из ответа: /spectro [s5 e20]")]
    Spectro(String),
    #[command(description = "темп и тональность трека из ответа")]
    Bpm(String),
    #[command(description = "конвертировать стикер в формат кастомного эмодзи")]
    Emoji,
    #[command(description = "узнать file_id стикера в ответе")]
    Id,
    #[command(hide)]
    Voice(String),
    #[command(hide)]
    Import(String),
    #[command(description = "бросить кубик: /roll, /roll 20, /roll 2d6")]
    Roll(String),
    #[command(description = "выбрать одно из перечисленного через запятую")]
    Pick(String),
    #[command(description = "гороскоп на сегодня для одной из зверушек")]
    Horoscope,
    #[command(
        description = "чабань: /cha [название], /cha join, /cha here, /cha leave — кряква присматривает за чаем"
    )]
    Cha(String),
    #[command(description = "следующая заварка за твоей чабанью")]
    Sip,
    #[command(description = "поиск пакета в nixpkgs: /npkg ripgrep")]
    Npkg(String),
    #[command(description = "поиск опции NixOS: /nopt services.tailscale")]
    Nopt(String),
    #[command(description = "какой пакет даёт эту команду: /nixwhere mtr")]
    Nixwhere(String),
    #[command(description = "ревизия канала: /nchan [nixos-unstable]")]
    Nchan(String),
    #[command(description = "найти flake в реестре: /nflake nixpkgs")]
    Nflake(String),
    #[command(
        description = "флаги в чате: /feature, /feature <шаблон> on|off|reset (для админов)"
    )]
    Feature(String),
    #[command(description = "отрендерить typst: /typst x^2 + 1 (или в ответ на сообщение)")]
    Typst(String),
    #[command(description = "отрендерить latex: /latex \\frac{1}{2} (или в ответ на сообщение)")]
    Latex(String),
    #[command(hide)]
    Tex(String),
    #[command(description = "/math <код> — кряква сама поймёт, typst это или latex")]
    Math(String),
    #[command(description = "включить/выключить расширенный inline-режим (только в личке)")]
    Inline,
    #[command(description = "посчитать: /calc 1/3 + 1/3 + 1/3, /calc 60 mph in m/s, /calc 2^256")]
    Calc(String),
    #[command(
        description = "символьные штуки: /sym diff(sin(x), x), /sym solve(x^2-4, x), /sym series(sin(x), x, 0, 7)"
    )]
    Sym(String),
    #[command(description = "нарисовать график: /plot sin(x), 0, 2*pi")]
    Plot(String),
    #[command(description = "DNS-тулчейн: /dns <name>, /dns prop, /dns mx, /dns dmarc, /dns help")]
    Dns(String),
    #[command(description = "анализ файла в ответ: /file (magic + sha256 + binwalk-сводка)")]
    File,
    #[command(description = "полный binwalk на файл в ответ: /binwalk")]
    Binwalk,
    #[command(description = "EXIF / метаданные файла в ответ: /exif")]
    Exif,
    #[command(description = "положить стикер из ответа в пак этого чата: /keep [эмодзи]")]
    Keep(String),
    #[command(description = "научить отвечать: /teach слово → ответ")]
    Teach(String),
    #[command(description = "забыть выученное: /forget слово")]
    Forget(String),
    #[command(description = "музыка, которой делились за неделю")]
    Music,
    #[command(description = "следить за DNS или каналом Nix: /watch dns example.com MX")]
    Watch(String),
    #[command(description = "перестать следить: /unwatch 1")]
    Unwatch(String),
    #[command(description = "на что кряква ответит и почему: /triggers test <текст>")]
    Triggers(String),
    #[command(hide)]
    Reload,
    #[command(hide)]
    Pond,
}
