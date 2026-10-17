use super::{CommandEvent, MessageEvent, Plugin, PluginContext};
use crate::utils::i18n::LocaleManager;
use crate::utils::wpnew::{clean_text, fmt_num};
use async_trait::async_trait;
use regex::Regex;
use serde::Deserialize;
use std::sync::OnceLock;

static YT_URL_REGEX: OnceLock<Regex> = OnceLock::new();
static VIDEO_ID_REGEX: OnceLock<Regex> = OnceLock::new();

const BROWSER_UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

#[derive(Debug, Deserialize)]
struct OEmbedResponse {
    pub title: Option<String>,
    pub author_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct YouTubeApiItemSnippet {
    title: Option<String>,
    #[serde(rename = "channelTitle")]
    channel_title: Option<String>,
    description: Option<String>,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct YouTubeApiItemId {
    #[serde(rename = "videoId")]
    video_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct YouTubeApiItem {
    id: Option<YouTubeApiItemId>,
}

#[derive(Debug, Deserialize)]
struct YouTubeApiResponse {
    items: Option<Vec<YouTubeApiItem>>,
}

/// `videos.list` item (`part=snippet,contentDetails,statistics`); the id is a plain string here.
#[derive(Debug, Deserialize)]
struct VideoApiItem {
    snippet: Option<YouTubeApiItemSnippet>,
    #[serde(rename = "contentDetails")]
    content_details: Option<VideoApiDetails>,
    statistics: Option<VideoApiStats>,
}

#[derive(Debug, Deserialize)]
struct VideoApiDetails {
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct VideoApiStats {
    /// The API sends counts as strings.
    #[serde(rename = "viewCount")]
    view_count: Option<String>,
}

#[derive(Debug, Deserialize)]
struct VideoApiResponse {
    items: Option<Vec<VideoApiItem>>,
}

/// Everything we show about one video.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct VideoInfo {
    pub title: String,
    pub author: String,
    pub length_secs: Option<u64>,
    pub views: Option<u64>,
    /// `YYYY-MM-DD`
    pub published: Option<String>,
    pub description: Option<String>,
}

fn encode_query(input: &str) -> String {
    let mut encoded = String::new();
    for b in input.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(b as char);
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{:02X}", b)),
        }
    }
    encoded
}

/// ISO 8601 duration as sent by the API (`PT1H2M3S`, `PT45S`, `P1DT2H`) to seconds.
pub fn parse_iso_duration(s: &str) -> Option<u64> {
    let rest = s.strip_prefix('P')?;
    let (date, time) = rest.split_once('T').unwrap_or((rest, ""));
    let mut total = 0u64;
    for (part, units) in [(date, &[('D', 86_400u64)][..]), (time, &[('H', 3600), ('M', 60), ('S', 1)][..])] {
        let mut num = String::new();
        for c in part.chars() {
            if c.is_ascii_digit() {
                num.push(c);
            } else {
                let mult = units.iter().find(|(u, _)| *u == c)?.1;
                total += num.parse::<u64>().ok()? * mult;
                num.clear();
            }
        }
        if !num.is_empty() {
            return None;
        }
    }
    Some(total)
}

/// 82 -> `1:22`, 3725 -> `1:02:05`.
pub fn fmt_length(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Keep only `YYYY-MM-DD` of an ISO timestamp.
fn date_only(ts: &str) -> Option<String> {
    let d = ts.get(..10)?;
    let ok = d.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
    ok.then(|| d.to_string())
}

fn shorten(text: &str, max: usize) -> Option<String> {
    let clean = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean: String = clean.chars().filter(|c| !c.is_control()).collect();
    if clean.is_empty() {
        return None;
    }
    Some(if clean.chars().count() > max { format!("{}...", clean.chars().take(max).collect::<String>()) } else { clean })
}

fn unescape_html(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
}

/// Pulls length, views, publish date and description out of a watch page (keyless fallback).
pub fn parse_watch_page(body: &str) -> VideoInfo {
    fn grab(body: &str, pattern: &str) -> Option<String> {
        Regex::new(pattern).ok()?.captures(body)?.get(1).map(|m| m.as_str().to_string())
    }
    VideoInfo {
        length_secs: grab(body, r#""lengthSeconds":"(\d+)""#).and_then(|v| v.parse().ok()),
        views: grab(body, r#""viewCount":"(\d+)""#).and_then(|v| v.parse().ok()),
        published: grab(body, r#"itemprop="datePublished" content="([^"]+)""#)
            .or_else(|| grab(body, r#""publishDate":"([^"]+)""#))
            .or_else(|| grab(body, r#""uploadDate":"([^"]+)""#))
            .and_then(|d| date_only(&d)),
        description: grab(body, r#"(?:name="description"|property="og:description")\s+content="([^"]*)""#)
            .and_then(|d| shorten(&unescape_html(&d), 180)),
        ..Default::default()
    }
}

/// `▶️ [YouTube] **title** | Length: 1:22 | By: author | Views: 2.938 | Published: 2009-01-31` (+ description line).
pub fn format_video(loc: &LocaleManager, v: &VideoInfo, video_id: Option<&str>) -> String {
    let lang = loc.language();
    let mut parts = vec![format!("▶️ [YouTube] \x02{}\x02", clean_text(&v.title, 120))];
    if let Some(l) = v.length_secs {
        parts.push(format!("{}: {}", loc.t("youtube_length"), fmt_length(l)));
    }
    parts.push(format!("{}: {}", loc.t("youtube_by_label"), clean_text(&v.author, 60)));
    if let Some(n) = v.views {
        parts.push(format!("{}: {}", loc.t("youtube_views"), fmt_num(n as f64, lang)));
    }
    if let Some(p) = &v.published {
        parts.push(format!("{}: {}", loc.t("youtube_published"), p));
    }
    if let Some(id) = video_id {
        parts.push(format!("https://youtu.be/{id}"));
    }
    let mut out = parts.join(" | ");
    if let Some(d) = &v.description {
        out.push_str(&format!("\n📝 \x02{}\x02 {}", loc.t("youtube_desc_prefix"), clean_text(d, 200)));
    }
    out
}

pub struct YouTubePlugin;

impl YouTubePlugin {
    fn get_url_regex() -> &'static Regex {
        YT_URL_REGEX.get_or_init(|| {
            Regex::new(r#"(?:https?://)?(?:www\.|m\.)?(?:youtube\.com/(?:watch\?(?:[^\s&]*&)*v=|shorts/)|youtu\.be/)([a-zA-Z0-9_-]{11})"#)
                .expect("Valid YouTube URL regex")
        })
    }

    fn get_video_id_regex() -> &'static Regex {
        VIDEO_ID_REGEX.get_or_init(|| Regex::new(r#""videoId":"([a-zA-Z0-9_-]{11})""#).expect("Valid Video ID regex"))
    }

    async fn fetch_oembed(http: &reqwest::Client, video_id: &str) -> Option<(String, String)> {
        let url = format!("https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={}&format=json", video_id);
        let resp = http.get(&url).timeout(std::time::Duration::from_secs(5)).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let data = resp.json::<OEmbedResponse>().await.ok()?;
        Some((data.title.unwrap_or_else(|| "YouTube Video".to_string()), data.author_name.unwrap_or_else(|| "Onbekend".to_string())))
    }

    /// Official YouTube Data API v3 `videos.list` (1 quota unit per call; the free quota is 10,000 units/day).
    async fn fetch_via_api(http: &reqwest::Client, api_key: &str, video_id: &str) -> Option<VideoInfo> {
        let resp = http
            .get("https://www.googleapis.com/youtube/v3/videos")
            .query(&[("part", "snippet,contentDetails,statistics"), ("id", video_id), ("key", api_key)])
            .timeout(std::time::Duration::from_secs(6))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let item = resp.json::<VideoApiResponse>().await.ok()?.items?.into_iter().next()?;
        let sn = item.snippet?;
        Some(VideoInfo {
            title: sn.title.unwrap_or_else(|| "YouTube Video".to_string()),
            author: sn.channel_title.unwrap_or_else(|| "Onbekend".to_string()),
            length_secs: item.content_details.and_then(|d| d.duration).and_then(|d| parse_iso_duration(&d)),
            views: item.statistics.and_then(|s| s.view_count).and_then(|v| v.parse().ok()),
            published: sn.published_at.as_deref().and_then(date_only),
            description: sn.description.as_deref().and_then(|d| shorten(d, 180)),
        })
    }

    /// Keyless fallback: oEmbed for title/author plus the watch page for the numbers.
    async fn fetch_via_scrape(http: &reqwest::Client, video_id: &str) -> Option<VideoInfo> {
        let (title, author) = Self::fetch_oembed(http, video_id).await?;
        let mut info = VideoInfo { title, author, ..Default::default() };
        let page = http
            .get(format!("https://www.youtube.com/watch?v={}", video_id))
            .header("User-Agent", BROWSER_UA)
            .header("Accept-Language", "nl,en;q=0.9")
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .ok()
            .filter(|r| r.status().is_success());
        if let Some(r) = page {
            if let Ok(body) = r.text().await {
                let p = parse_watch_page(&body);
                info.length_secs = p.length_secs;
                info.views = p.views;
                info.published = p.published;
                info.description = p.description;
            }
        }
        Some(info)
    }

    /// Official API first when YOUTUBE_API_KEY is set, otherwise (or on failure) the keyless fallback.
    async fn fetch_video(http: &reqwest::Client, video_id: &str) -> Option<VideoInfo> {
        if let Ok(key) = std::env::var("YOUTUBE_API_KEY") {
            let key = key.trim();
            if !key.is_empty() {
                if let Some(info) = Self::fetch_via_api(http, key, video_id).await {
                    return Some(info);
                }
            }
        }
        Self::fetch_via_scrape(http, video_id).await
    }

    async fn search_via_api(http: &reqwest::Client, api_key: &str, query: &str) -> Option<String> {
        let url = format!(
            "https://www.googleapis.com/youtube/v3/search?part=snippet&type=video&maxResults=1&q={}&key={}",
            encode_query(query),
            api_key
        );
        let resp = http.get(&url).timeout(std::time::Duration::from_secs(6)).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let data: YouTubeApiResponse = resp.json().await.ok()?;
        data.items?.into_iter().next()?.id?.video_id
    }
}

#[async_trait]
impl Plugin for YouTubePlugin {
    fn name(&self) -> &'static str {
        "youtube"
    }

    fn triggers(&self) -> &[&'static str] {
        &["yt", "youtube"]
    }

    fn help(&self) -> &'static str {
        "!yt <zoekterm> - Zoekt naar een video op YouTube of toont video-informatie (lengte, kijkers, datum)"
    }

    async fn on_command(&self, ctx: &PluginContext, cmd: &CommandEvent) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        let query = cmd.args.trim();
        if query.is_empty() {
            return Ok(Some(ctx.locale.t("youtube_usage").to_string()));
        }

        // 1. A video URL: show its details
        if let Some(video_id) = Self::get_url_regex().captures(query).and_then(|c| c.get(1)).map(|m| m.as_str().to_string()) {
            if let Some(info) = Self::fetch_video(&ctx.http, &video_id).await {
                return Ok(Some(format_video(&ctx.locale, &info, Some(&video_id))));
            }
        }

        // 2. Search: official API when a key is configured, else the HTML results page
        let mut found: Option<String> = None;
        if let Ok(key) = std::env::var("YOUTUBE_API_KEY") {
            let key = key.trim();
            if !key.is_empty() {
                found = Self::search_via_api(&ctx.http, key, query).await;
            }
        }
        if found.is_none() {
            let resp = ctx
                .http
                .get(format!("https://www.youtube.com/results?search_query={}", encode_query(query)))
                .header("User-Agent", BROWSER_UA)
                .header("Accept-Language", "en-US,en;q=0.9,nl;q=0.8")
                .timeout(std::time::Duration::from_secs(8))
                .send()
                .await?;
            if !resp.status().is_success() {
                let err_msg = if ctx.locale.is_dutch() {
                    format!("⚠️ YouTube zoekopdracht mislukt (HTTP Status: {}).", resp.status())
                } else {
                    format!("⚠️ YouTube search failed (HTTP Status: {}).", resp.status())
                };
                return Ok(Some(err_msg));
            }
            let body = resp.text().await?;
            found = Self::get_video_id_regex().captures(&body).and_then(|c| c.get(1)).map(|m| m.as_str().to_string());
        }

        if let Some(video_id) = found {
            return Ok(Some(match Self::fetch_video(&ctx.http, &video_id).await {
                Some(info) => format_video(&ctx.locale, &info, Some(&video_id)),
                None => format!("▶️ [YouTube] https://youtu.be/{}", video_id),
            }));
        }

        Ok(Some(if ctx.locale.is_dutch() {
            format!("🔍 Geen YouTube video's gevonden voor: \"{}\"", query)
        } else {
            format!("🔍 No YouTube videos found for: \"{}\"", query)
        }))
    }

    async fn on_message(&self, ctx: &PluginContext, msg: &MessageEvent) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        // Passive recognition of YouTube links in chat (no link in the reply: the link is already there)
        if let Some(video_id) = Self::get_url_regex().captures(&msg.content).and_then(|c| c.get(1)).map(|m| m.as_str().to_string()) {
            if let Some(info) = Self::fetch_video(&ctx.http, &video_id).await {
                return Ok(Some(format_video(&ctx.locale, &info, None)));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_durations_and_lengths() {
        assert_eq!(parse_iso_duration("PT1M22S"), Some(82));
        assert_eq!(parse_iso_duration("PT1H2M5S"), Some(3725));
        assert_eq!(parse_iso_duration("PT45S"), Some(45));
        assert_eq!(parse_iso_duration("P1DT2H"), Some(93_600));
        assert_eq!(parse_iso_duration("PT0S"), Some(0));
        assert_eq!(parse_iso_duration("kapot"), None);
        assert_eq!(parse_iso_duration("PT12"), None);
        assert_eq!(fmt_length(82), "1:22");
        assert_eq!(fmt_length(3725), "1:02:05");
        assert_eq!(fmt_length(9), "0:09");
    }

    #[test]
    fn watch_page_numbers_are_extracted() {
        let page = r#"<meta property="og:description" content="Ruitje &amp; repareren"><meta itemprop="datePublished" content="2009-01-31T09:49:19-08:00">
            "viewCount":"2938","lengthSeconds":"82""#;
        let v = parse_watch_page(page);
        assert_eq!(v.length_secs, Some(82));
        assert_eq!(v.views, Some(2938));
        assert_eq!(v.published.as_deref(), Some("2009-01-31"));
        assert_eq!(v.description.as_deref(), Some("Ruitje & repareren"));
        assert_eq!(parse_watch_page("<html></html>"), VideoInfo::default());
    }

    #[test]
    fn video_line_has_length_views_and_date() {
        let loc = LocaleManager::load("locales", "nl");
        let v = VideoInfo {
            title: "S3010035".into(),
            author: "Jeffrey van der Valk".into(),
            length_secs: Some(83),
            views: Some(2938),
            published: Some("2009-01-31".into()),
            description: Some("Ruitje repareren".into()),
        };
        let line = format_video(&loc, &v, None);
        assert_eq!(
            line,
            "▶️ [YouTube] \x02S3010035\x02 | Lengte: 1:23 | Door: Jeffrey van der Valk | Weergaven: 2.938 | Gepubliceerd: 2009-01-31\n📝 \x02Omschrijving:\x02 Ruitje repareren"
        );
        let en = format_video(&LocaleManager::load("locales", "en"), &VideoInfo { views: Some(1234567), ..v.clone() }, Some("ncEPWVD3sDA"));
        assert!(en.contains("Length: 1:23 | By: Jeffrey van der Valk | Views: 1,234,567 | Published: 2009-01-31 | https://youtu.be/ncEPWVD3sDA"), "{en}");
        // missing numbers are simply left out
        let bare = format_video(&loc, &VideoInfo { title: "x".into(), author: "y".into(), ..Default::default() }, None);
        assert_eq!(bare, "▶️ [YouTube] \x02x\x02 | Door: y");
    }

    #[test]
    fn url_regex_finds_ids_in_common_link_shapes() {
        let re = YouTubePlugin::get_url_regex();
        for u in [
            "https://www.youtube.com/watch?v=ncEPWVD3sDA",
            "https://youtu.be/ncEPWVD3sDA?t=5",
            "https://m.youtube.com/watch?v=ncEPWVD3sDA",
            "https://www.youtube.com/shorts/ncEPWVD3sDA",
            "https://www.youtube.com/watch?feature=share&v=ncEPWVD3sDA",
        ] {
            assert_eq!(re.captures(u).and_then(|c| c.get(1)).map(|m| m.as_str()), Some("ncEPWVD3sDA"), "{u}");
        }
    }
}
