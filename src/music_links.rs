use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicLinkCandidate {
    pub source_url: String,
    pub source_host: String,
    pub service: MusicService,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicService {
    AppleMusic,
    Spotify,
    YandexMusic,
}

impl MusicService {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AppleMusic => "apple_music",
            Self::Spotify => "spotify",
            Self::YandexMusic => "yandex_music",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SonglinkConfig {
    pub api_base: String,
    pub user_country: String,
    pub api_key: Option<String>,
}

impl SonglinkConfig {
    pub fn from_env() -> Self {
        Self {
            api_base: std::env::var("SONGLINK_API_BASE")
                .unwrap_or_else(|_| "https://api.song.link/v1-alpha.1/links".to_string()),
            user_country: std::env::var("SONGLINK_COUNTRY").unwrap_or_else(|_| "US".to_string()),
            api_key: std::env::var("SONGLINK_API_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SonglinkResult {
    pub page_url: String,
    pub entity_unique_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SonglinkError {
    #[error("request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("could not parse songlink response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("songlink returned HTTP {status}: {body}")]
    Http {
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("songlink response did not include pageUrl")]
    MissingPageUrl,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SonglinkResponse {
    page_url: Option<String>,
    entity_unique_id: Option<String>,
}

pub async fn resolve_songlink(
    client: &reqwest::Client,
    cfg: &SonglinkConfig,
    source_url: &str,
) -> Result<SonglinkResult, SonglinkError> {
    let mut query = vec![
        ("url", source_url),
        ("userCountry", cfg.user_country.as_str()),
        ("songIfSingle", "true"),
    ];
    if let Some(key) = &cfg.api_key {
        query.push(("key", key.as_str()));
    }
    let req = client.get(&cfg.api_base).query(&query);

    let resp = req.send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(SonglinkError::Http { status, body });
    }

    let parsed: SonglinkResponse = serde_json::from_str(&body)?;
    let page_url = parsed.page_url.ok_or(SonglinkError::MissingPageUrl)?;
    Ok(SonglinkResult {
        page_url,
        entity_unique_id: parsed.entity_unique_id,
    })
}

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("mallard-bot/0.1 (+song.link resolver)")
        .build()
        .expect("valid reqwest client")
}

pub fn first_music_link(text: &str) -> Option<MusicLinkCandidate> {
    static URL_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"https?://[^\s<>"']+"#).unwrap());

    URL_RE
        .find_iter(text)
        .filter_map(|m| normalize_url(m.as_str()))
        .find_map(|url| {
            let parsed = Url::parse(&url).ok()?;
            let host = parsed
                .host_str()?
                .trim_start_matches("www.")
                .to_ascii_lowercase();
            let service = classify_host(&host)?;
            Some(MusicLinkCandidate {
                source_url: url,
                source_host: host,
                service,
            })
        })
}

fn normalize_url(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, ')' | ']' | '}' | '.' | ',' | ';' | ':' | '!' | '?'));
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn classify_host(host: &str) -> Option<MusicService> {
    if host == "open.spotify.com" || host == "spotify.link" || host.ends_with(".spotify.link") {
        return Some(MusicService::Spotify);
    }
    if host == "music.apple.com" || host == "itunes.apple.com" {
        return Some(MusicService::AppleMusic);
    }
    if host == "music.yandex.ru"
        || host == "music.yandex.com"
        || host == "music.yandex.kz"
        || host == "music.yandex.by"
        || host == "music.yandex.uz"
    {
        return Some(MusicService::YandexMusic);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_spotify_links() {
        let got = first_music_link("hey https://open.spotify.com/track/abc?si=123").unwrap();
        assert_eq!(got.service, MusicService::Spotify);
        assert_eq!(got.source_host, "open.spotify.com");
    }

    #[test]
    fn detects_yandex_links_and_strips_punctuation() {
        let got = first_music_link("(https://music.yandex.ru/album/1/track/2?ref_id=x),").unwrap();
        assert_eq!(got.service, MusicService::YandexMusic);
        assert_eq!(
            got.source_url,
            "https://music.yandex.ru/album/1/track/2?ref_id=x"
        );
    }

    #[test]
    fn detects_apple_music_links() {
        let got = first_music_link("https://music.apple.com/us/album/x/1?i=2").unwrap();
        assert_eq!(got.service, MusicService::AppleMusic);
    }

    #[test]
    fn ignores_songlink_urls() {
        assert!(first_music_link("https://song.link/s/abc").is_none());
    }
}
