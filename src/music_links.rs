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
    /// Public site, used when no API key is set: `<page_base>/<track URL>`
    /// redirects to the track's page.
    pub page_base: String,
    pub api_base: String,
    pub user_country: String,
    pub api_key: Option<String>,
}

impl SonglinkConfig {
    pub fn from_env() -> Self {
        Self {
            page_base: std::env::var("SONGLINK_PAGE_BASE")
                .unwrap_or_else(|_| "https://song.link".to_string()),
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
    /// `Track by Artist`.
    pub title: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SonglinkError {
    #[error("request failed: {0}")]
    Request(#[source] reqwest::Error),
    #[error("could not parse songlink response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("songlink returned HTTP {status}: {body}")]
    Http {
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("songlink has no page for this link")]
    MissingPageUrl,
}

impl From<reqwest::Error> for SonglinkError {
    fn from(e: reqwest::Error) -> Self {
        // The request URL carries the API key.
        Self::Request(e.without_url())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SonglinkResponse {
    page_url: Option<String>,
    entity_unique_id: Option<String>,
    #[serde(default)]
    entities_by_unique_id: std::collections::HashMap<String, SonglinkEntity>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SonglinkEntity {
    title: Option<String>,
    artist_name: Option<String>,
}

/// Find the song.link page for a track or album URL. The API needs a key;
/// without one the public site does the lookup.
pub async fn resolve_songlink(
    client: &reqwest::Client,
    cfg: &SonglinkConfig,
    source_url: &str,
) -> Result<SonglinkResult, SonglinkError> {
    match &cfg.api_key {
        Some(key) => resolve_via_api(client, cfg, key, source_url).await,
        None => resolve_via_page(client, cfg, source_url).await,
    }
}

async fn resolve_via_page(
    client: &reqwest::Client,
    cfg: &SonglinkConfig,
    source_url: &str,
) -> Result<SonglinkResult, SonglinkError> {
    let url = format!("{}/{}", cfg.page_base.trim_end_matches('/'), source_url);
    let resp = client.get(url).send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(SonglinkError::Http { status, body });
    }
    Ok(SonglinkResult {
        page_url: canonical_page_url(&body).ok_or(SonglinkError::MissingPageUrl)?,
        entity_unique_id: None,
        title: page_title(&body),
    })
}

/// The page's `og:url`. The "Not Found" page is served with HTTP 200 but
/// has no such tag.
fn canonical_page_url(html: &str) -> Option<String> {
    static OG_URL_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<meta[^>]*\bproperty="og:url"[^>]*\bcontent="(https://[^"]+)""#).unwrap()
    });
    OG_URL_RE.captures(html).map(|c| c[1].to_string())
}

fn page_title(html: &str) -> Option<String> {
    static OG_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<meta[^>]*\bproperty="og:title"[^>]*\bcontent="([^"]+)""#).unwrap()
    });
    let title = &OG_TITLE_RE.captures(html)?[1];
    Some(
        title
            .replace("&#x27;", "'")
            .replace("&#39;", "'")
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&"),
    )
}

async fn resolve_via_api(
    client: &reqwest::Client,
    cfg: &SonglinkConfig,
    api_key: &str,
    source_url: &str,
) -> Result<SonglinkResult, SonglinkError> {
    let query = [
        ("url", source_url),
        ("userCountry", cfg.user_country.as_str()),
        ("songIfSingle", "true"),
        ("key", api_key),
    ];
    let req = client.get(&cfg.api_base).query(&query);

    let resp = req.send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(SonglinkError::Http { status, body });
    }

    let parsed: SonglinkResponse = serde_json::from_str(&body)?;
    let page_url = parsed.page_url.ok_or(SonglinkError::MissingPageUrl)?;
    let title = parsed
        .entity_unique_id
        .as_ref()
        .and_then(|id| parsed.entities_by_unique_id.get(id))
        .and_then(|e| {
            Some(format!(
                "{} by {}",
                e.title.as_ref()?,
                e.artist_name.as_ref()?
            ))
        });
    Ok(SonglinkResult {
        page_url,
        entity_unique_id: parsed.entity_unique_id,
        title,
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
    fn reads_canonical_page_url() {
        let html = r#"<meta property="og:title" content="X"/><meta property="og:url" content="https://song.link/ya/57730"/>"#;
        assert_eq!(
            canonical_page_url(html).as_deref(),
            Some("https://song.link/ya/57730")
        );
        let html = r#"<meta property="og:title" content="Don&#x27;t &amp; Do by &quot;X&quot;"/>"#;
        assert_eq!(page_title(html).as_deref(), Some("Don't & Do by \"X\""));
        let not_found = r#"<meta property="og:title" content="Not Found"/>"#;
        assert_eq!(canonical_page_url(not_found), None);
    }

    #[tokio::test]
    #[ignore = "needs network"]
    async fn resolves_live_links() {
        let cfg = SonglinkConfig {
            page_base: "https://song.link".to_string(),
            api_base: String::new(),
            user_country: "US".to_string(),
            api_key: None,
        };
        let client = http_client();
        for (source, page) in [
            (
                "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=x",
                "https://song.link/s/4cOdK2wGLETKBW3PvgPWqT",
            ),
            (
                "https://music.apple.com/us/album/x/1559523357?i=1559523359",
                "https://song.link/i/1559523359",
            ),
            (
                "https://music.yandex.ru/album/4766/track/57730",
                "https://song.link/ya/57730",
            ),
        ] {
            let got = resolve_songlink(&client, &cfg, source).await.unwrap();
            assert_eq!(got.page_url, page);
            assert!(got.title.unwrap().contains(" by "));
        }
        let missing = "https://open.spotify.com/track/0000000000000000000000";
        assert!(matches!(
            resolve_songlink(&client, &cfg, missing).await,
            Err(SonglinkError::MissingPageUrl)
        ));
    }

    #[test]
    fn ignores_songlink_urls() {
        assert!(first_music_link("https://song.link/s/abc").is_none());
    }
}
