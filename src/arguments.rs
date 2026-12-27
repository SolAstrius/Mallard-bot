use std::sync::OnceLock;

use rand::Rng;
use regex::Regex;

use crate::exceptions::{ProcessingError, ProcessingErrorKind};
use crate::mask::Mask;

// Static bubble image filenames sorted, matching content/bubbles/bubble_images
// in the Python source.
pub const BUBBLE_NAMES: &[&str] = &[
    "content/bubbles/bubble_images/bubbleRight.png",
    "content/bubbles/bubble_images/bubbleUp.png",
];
pub const BUBBLES_COUNT: usize = BUBBLE_NAMES.len();

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoQuoteArguments {
    pub starting_point: Option<i64>,
    pub end_point: Option<i64>,
    pub speed: Option<f64>,
    pub final_length: Option<f64>,
    pub reverse: Option<bool>,
    pub speech_bubble: Option<usize>,
    pub is_emoji: Option<bool>,
    pub mask: Option<Mask>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotoQuoteArguments {
    pub speech_bubble: Option<usize>,
    pub is_emoji: Option<bool>,
}

fn re_s() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^s(\d+)$").unwrap())
}
fn re_e() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^e(\d+)$").unwrap())
}
fn re_x() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^x(\d+\.?\d*)$").unwrap())
}
fn re_b() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^b(\d*)$").unwrap())
}

fn err_args(msg: impl Into<String>) -> ProcessingError {
    ProcessingError::new(ProcessingErrorKind::ArgumentsParsingError, msg)
}

fn parse_bubble_value(raw: &str) -> Result<usize, ProcessingError> {
    if raw.is_empty() {
        let idx = rand::thread_rng().gen_range(0..BUBBLES_COUNT);
        return Ok(idx);
    }
    let n: i64 = raw
        .parse()
        .map_err(|_| err_args(format!("\"{}\" не подходит как аргумент для команды.", raw)))?;
    if n < 1 {
        return Err(err_args("Номер не может быть меньше 1."));
    }
    if (n as usize) > BUBBLES_COUNT {
        return Err(err_args(format!(
            "Количество пузырьков в коллекции: {}.",
            BUBBLES_COUNT
        )));
    }
    Ok((n - 1) as usize)
}

pub fn parse_video_arguments(line: &str) -> Result<VideoQuoteArguments, ProcessingError> {
    let mut result = VideoQuoteArguments::default();
    let mut seen_s = 0u32;
    let mut seen_e = 0u32;
    let mut seen_x = 0u32;
    let mut seen_b = 0u32;
    let mut seen_r = 0u32;
    let mut seen_j = 0u32;
    let mut seen_mask = 0u32;

    let mut words = line.split_whitespace();
    let _ = words.next(); // drop the command itself

    for word in words {
        if let Some(c) = re_s().captures(word) {
            seen_s += 1;
            if seen_s > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 's*', не знаю, что делать :(",
                ));
            }
            result.starting_point = Some(c[1].parse().unwrap());
        } else if let Some(c) = re_e().captures(word) {
            seen_e += 1;
            if seen_e > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 'e*', не знаю, что делать :(",
                ));
            }
            result.end_point = Some(c[1].parse().unwrap());
        } else if let Some(c) = re_x().captures(word) {
            seen_x += 1;
            if seen_x > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 'x*', не знаю, что делать :(",
                ));
            }
            result.speed = Some(c[1].parse().unwrap());
        } else if let Some(c) = re_b().captures(word) {
            seen_b += 1;
            if seen_b > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 'b*', не знаю, что делать :(",
                ));
            }
            result.speech_bubble = Some(parse_bubble_value(&c[1])?);
        } else if word == "r" {
            seen_r += 1;
            if seen_r > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 'r*', не знаю, что делать :(",
                ));
            }
            result.reverse = Some(true);
        } else if word == "j" {
            seen_j += 1;
            if seen_j > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 'j*', не знаю, что делать :(",
                ));
            }
            result.is_emoji = Some(true);
        } else if word == "c" || word.starts_with("m:") {
            seen_mask += 1;
            if seen_mask > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента маски, не знаю, что делать :(",
                ));
            }
            let m = if word == "c" {
                Mask::Circle
            } else {
                let name = &word[2..];
                Mask::from_preset(name).ok_or_else(|| {
                    err_args(format!(
                        "Не знаю такой маски: \"{name}\". Доступны: \
                         circle, square, triangle, diamond, hexagon, star."
                    ))
                })?
            };
            result.mask = Some(m);
        } else {
            return Err(err_args(format!(
                "\"{}\" не подходит как аргумент для команды.",
                word
            )));
        }

        if seen_e == 1 && seen_s == 0 {
            return Err(err_args(
                "Параметр \"e*\" должен использоваться только вместе с \"s*\".",
            ));
        }
    }

    Ok(result)
}

pub fn parse_photo_arguments(line: &str) -> Result<PhotoQuoteArguments, ProcessingError> {
    let mut result = PhotoQuoteArguments::default();
    let mut seen_b = 0u32;
    let mut seen_j = 0u32;

    let mut words = line.split_whitespace();
    let _ = words.next();

    for word in words {
        if let Some(c) = re_b().captures(word) {
            seen_b += 1;
            if seen_b > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 'b*', не знаю, что делать :(",
                ));
            }
            result.speech_bubble = Some(parse_bubble_value(&c[1])?);
        } else if word == "j" {
            seen_j += 1;
            if seen_j > 1 {
                return Err(err_args(
                    "Несколько вхождений аргумента 'j*', не знаю, что делать :(",
                ));
            }
            result.is_emoji = Some(true);
        } else {
            return Err(err_args(format!(
                "\"{}\" не подходит как аргумент для команды.",
                word
            )));
        }
    }

    Ok(result)
}

/// `/krya`, `/spectro` and `/bpm`: the sticker syntax, for sound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioArguments {
    pub start: Option<f64>,
    pub end: Option<f64>,
    pub speed: Option<f64>,
    /// Semitones.
    pub pitch: Option<f64>,
    pub reverse: bool,
    /// Frequencies in Hz, either end open.
    pub band: Option<(Option<f64>, Option<f64>)>,
    /// `/spectro` only: linear frequency scale.
    pub linear: bool,
}

/// `200`, `4k`, or nothing for an open end.
fn parse_hz(text: &str) -> Option<Option<f64>> {
    if text.is_empty() {
        return Some(None);
    }
    let kilo = text.strip_suffix(['k', 'к']);
    let value: f64 = kilo.unwrap_or(text).parse().ok()?;
    let hz = if kilo.is_some() {
        value * 1000.0
    } else {
        value
    };
    (value >= 0.0 && hz <= 24000.0).then_some(Some(hz))
}

pub fn parse_audio_arguments(line: &str) -> Result<AudioArguments, ProcessingError> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^([sexp])([+-]?\d+(?:\.\d*)?)$").unwrap());
    let mut out = AudioArguments::default();
    for word in line.split_whitespace().skip(1) {
        let unknown = || err_args(format!("\"{word}\" не подходит как аргумент для команды."));
        let (letter, repeated) = if word == "r" {
            ("r", std::mem::replace(&mut out.reverse, true))
        } else if word == "l" {
            ("l", std::mem::replace(&mut out.linear, true))
        } else if let Some((low, high)) = word.strip_prefix('f').and_then(|f| f.split_once('-')) {
            let band = parse_hz(low).zip(parse_hz(high)).ok_or_else(unknown)?;
            match band {
                (None, None) => return Err(unknown()),
                (Some(a), Some(b)) if a >= b => {
                    return Err(err_args("Нижняя частота должна быть меньше верхней."));
                }
                _ => {}
            }
            ("f", out.band.replace(band).is_some())
        } else {
            let c = re.captures(word).ok_or_else(unknown)?;
            let letter = c.get(1).map_or("", |m| m.as_str());
            if letter != "p" && c[2].starts_with(['+', '-']) {
                return Err(unknown());
            }
            let value: f64 = c[2].parse().map_err(|_| unknown())?;
            let slot = match letter {
                "s" => &mut out.start,
                "e" => &mut out.end,
                "x" => &mut out.speed,
                _ => &mut out.pitch,
            };
            (letter, slot.replace(value).is_some())
        };
        if repeated {
            return Err(err_args(format!(
                "Несколько вхождений аргумента '{letter}*', не знаю, что делать :("
            )));
        }
    }
    if out.end.is_some_and(|e| e <= out.start.unwrap_or(0.0)) {
        return Err(err_args(
            "Секунда завершения должна быть строго больше секунды начала.",
        ));
    }
    if out.speed.is_some_and(|x| !(0.1..=10.0).contains(&x)) {
        return Err(err_args("Скорость бывает от x0.1 до x10."));
    }
    if out.pitch.is_some_and(|p| p.abs() > 24.0) {
        return Err(err_args("Высоту можно сдвинуть от p-24 до p24 полутонов."));
    }
    Ok(out)
}
