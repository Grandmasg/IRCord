//! Client for the public, read-only WPNEW stats API (hourly WhatPulse snapshots of the whole team).
//!
//! No key is needed and none must be sent. Every response is cached in memory, transient failures are
//! retried once and an unreachable API is not hammered (short circuit breaker). Response strings are untrusted.

use crate::config::WpnewApiConfig;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tracing::{debug, warn};

const BREAKER_SECS: u64 = 30;
const MAX_CACHE_ENTRIES: usize = 128;

#[derive(Debug)]
pub enum WpnewError {
    /// Disabled in the config.
    Disabled,
    /// Network failure, timeout, 5xx, or the breaker is open.
    Unreachable(String),
    /// The API answered, but with an error or something unusable.
    Api(String),
}

impl fmt::Display for WpnewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WpnewError::Disabled => write!(f, "WPNEW API disabled"),
            WpnewError::Unreachable(e) => write!(f, "WPNEW API unreachable: {e}"),
            WpnewError::Api(e) => write!(f, "WPNEW API error: {e}"),
        }
    }
}

impl std::error::Error for WpnewError {}

pub struct WpnewClient {
    cache: Mutex<HashMap<String, (Instant, String)>>,
    down_until: Mutex<Option<Instant>>,
}

impl Default for WpnewClient {
    fn default() -> Self {
        Self::new()
    }
}

impl WpnewClient {
    pub fn new() -> Self {
        Self { cache: Mutex::new(HashMap::new()), down_until: Mutex::new(None) }
    }

    fn base_url(cfg: &WpnewApiConfig) -> String {
        let from_env = std::env::var("WPNEW_API_URL").ok().filter(|v| !v.trim().is_empty());
        from_env.unwrap_or_else(|| cfg.base_url.clone()).trim().trim_end_matches('/').to_string()
    }

    /// GET `<base>/<path>?<query>` and parse the JSON body into `T`.
    pub async fn get<T: DeserializeOwned>(
        &self,
        http: &reqwest::Client,
        cfg: &WpnewApiConfig,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, WpnewError> {
        if !cfg.enabled {
            return Err(WpnewError::Disabled);
        }
        let key = {
            let mut q: Vec<String> = query.iter().map(|(k, v)| format!("{k}={v}")).collect();
            q.sort();
            format!("{path}?{}", q.join("&"))
        };
        let ttl = Duration::from_secs(cfg.cache_ttl_seconds.max(60));

        if let Some(body) = self.cached(&key, ttl) {
            debug!("WPNEW {key} served from cache");
            return parse_body(&body);
        }
        if let Some(until) = *self.down_until.lock().unwrap_or_else(|e| e.into_inner()) {
            if Instant::now() < until {
                return Err(WpnewError::Unreachable("recent failure, retrying shortly".into()));
            }
        }

        let url = format!("{}/{}", Self::base_url(cfg), path.trim_start_matches('/'));
        let ua = format!("IRCord/{} (+https://github.com/Grandmasg/IRCord)", env!("CARGO_PKG_VERSION"));
        let timeout = Duration::from_secs(cfg.timeout_seconds.clamp(2, 30));
        let mut last = String::new();
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
            let resp = http.get(&url).query(query).header("User-Agent", &ua).timeout(timeout).send().await;
            match resp {
                Ok(r) if r.status().is_success() => match r.text().await {
                    Ok(body) => {
                        let parsed = parse_body::<T>(&body);
                        if parsed.is_ok() {
                            self.store(key, body);
                            *self.down_until.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        }
                        return parsed;
                    }
                    Err(e) => last = format!("reading body: {e}"),
                },
                Ok(r) if r.status().is_client_error() && r.status() != 429 => {
                    // 4xx is our request (bad team tag, ...): not worth a retry and not an outage.
                    let status = r.status();
                    let body = r.text().await.unwrap_or_default();
                    let detail = serde_json::from_str::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
                        .unwrap_or_default();
                    return Err(WpnewError::Api(format!("HTTP {status} {detail}").trim().to_string()));
                }
                Ok(r) => last = format!("HTTP {}", r.status()),
                Err(e) => last = e.to_string(),
            }
        }
        warn!("WPNEW API {path} failed: {last}");
        *self.down_until.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + Duration::from_secs(BREAKER_SECS));
        Err(WpnewError::Unreachable(last))
    }

    fn cached(&self, key: &str, ttl: Duration) -> Option<String> {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.get(key).filter(|(at, _)| at.elapsed() < ttl).map(|(_, body)| body.clone())
    }

    fn store(&self, key: String, body: String) {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(3600));
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.clear();
            }
        }
        cache.insert(key, (Instant::now(), body));
    }
}

fn parse_body<T: DeserializeOwned>(body: &str) -> Result<T, WpnewError> {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
            return Err(WpnewError::Api(err.to_string()));
        }
    }
    serde_json::from_str(body).map_err(|e| WpnewError::Api(format!("unexpected response: {e}")))
}

// ---------------------------------------------------------------------------------------------
// Typed responses. Everything is `default`, so missing or extra fields never break parsing.
// ---------------------------------------------------------------------------------------------

/// Accepts numbers, numeric strings and null (the PHP backend is not strict about types).
fn de_num<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(0.0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    })
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct MemberRow {
    #[serde(rename = "Username", default)]
    pub username: String,
    #[serde(rename = "UsernameFull", default)]
    pub username_full: String,
    #[serde(rename = "Keys1", default, deserialize_with = "de_num")]
    pub keys: f64,
    #[serde(rename = "Clicks", default, deserialize_with = "de_num")]
    pub clicks: f64,
    #[serde(rename = "Scrolls", default, deserialize_with = "de_num")]
    pub scrolls: f64,
    #[serde(rename = "DistanceInMiles", default, deserialize_with = "de_num")]
    pub distance_miles: f64,
    #[serde(rename = "DownloadMB", default, deserialize_with = "de_num")]
    pub download_mb: f64,
    #[serde(rename = "UploadMB", default, deserialize_with = "de_num")]
    pub upload_mb: f64,
    #[serde(rename = "UptimeSeconds", default, deserialize_with = "de_num")]
    pub uptime_seconds: f64,
    // `stats.php` carries the numbers of the chosen period in `Stats*` (the fields above are legacy there).
    #[serde(rename = "StatsKeys", default, deserialize_with = "de_num")]
    pub stats_keys: f64,
    #[serde(rename = "StatsClicks", default, deserialize_with = "de_num")]
    pub stats_clicks: f64,
    #[serde(rename = "StatsScrolls", default, deserialize_with = "de_num")]
    pub stats_scrolls: f64,
    #[serde(rename = "StatsDistance", default, deserialize_with = "de_num")]
    pub stats_distance: f64,
    #[serde(rename = "StatsDownloadMB", default, deserialize_with = "de_num")]
    pub stats_download_mb: f64,
    #[serde(rename = "StatsUploadMB", default, deserialize_with = "de_num")]
    pub stats_upload_mb: f64,
    #[serde(rename = "StatsUptimeSeconds", default, deserialize_with = "de_num")]
    pub stats_uptime_seconds: f64,
}

impl MemberRow {
    /// Move the `Stats*` period values into the main fields (used for `stats.php` rows).
    fn use_period_fields(&mut self) {
        self.keys = self.stats_keys;
        self.clicks = self.stats_clicks;
        self.scrolls = self.stats_scrolls;
        self.distance_miles = self.stats_distance;
        self.download_mb = self.stats_download_mb;
        self.upload_mb = self.stats_upload_mb;
        self.uptime_seconds = self.stats_uptime_seconds;
    }
}

#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct SubteamRanks {
    #[serde(default, deserialize_with = "de_num")]
    pub keys: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub clicks: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub uptime_seconds: f64,
}

#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Subteam {
    #[serde(default)]
    pub team: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "de_num")]
    pub members: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub active_members: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub keys: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub clicks: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub scrolls: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub download_mb: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub uptime_seconds: f64,
    #[serde(default)]
    pub rank: SubteamRanks,
}

/// `subteam-stats.php`
#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct SubteamReport {
    #[serde(default)]
    pub current: String,
    #[serde(default)]
    pub count: f64,
    #[serde(default)]
    pub subteams: Vec<Subteam>,
}

/// `stats.php` (period values) and `overall.php` (all-time values) share this shape.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct MemberReport {
    #[serde(default)]
    pub current: String,
    #[serde(default)]
    pub data: Vec<MemberRow>,
}

#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct TeamStatsTotals {
    #[serde(default, deserialize_with = "de_num")]
    pub member_count: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_keys: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_clicks: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_scrolls: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_distance_miles: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_download_mb: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_upload_mb: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_uptime_seconds: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub total_pulses: f64,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Performer {
    #[serde(default)]
    pub username: String,
    #[serde(default, deserialize_with = "de_num")]
    pub value: f64,
}

#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct TopPerformers {
    #[serde(default)]
    pub keys: Performer,
    #[serde(default)]
    pub clicks: Performer,
    #[serde(default)]
    pub scrolls: Performer,
    #[serde(default)]
    pub uptime: Performer,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct TeamMeta {
    #[serde(default)]
    pub name: String,
}

/// `team-stats.php`
#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct TeamStats {
    #[serde(default)]
    pub team: String,
    #[serde(default)]
    pub meta: Option<TeamMeta>,
    #[serde(default)]
    pub stats: TeamStatsTotals,
    #[serde(default)]
    pub top_performers: TopPerformers,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RankSet {
    #[serde(default, deserialize_with = "de_num")]
    pub keys: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub clicks: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub uptime: f64,
}

#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct TeamRankTotals {
    #[serde(default, deserialize_with = "de_num")]
    pub keys: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub clicks: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub download_mb: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub uptime_seconds: f64,
}

/// `team-rank.php`
#[derive(Debug, Default, Clone, Deserialize)]
pub struct TeamRank {
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "de_num")]
    pub members: f64,
    #[serde(default)]
    pub ranks: RankSet,
    #[serde(default)]
    pub totals: TeamRankTotals,
}

#[allow(dead_code)] // fields mirror the JSON of the external API
#[derive(Debug, Default, Clone, Deserialize)]
pub struct UserTotals {
    #[serde(default, deserialize_with = "de_num")]
    pub keys: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub clicks: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub scrolls: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub download_mb: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub upload_mb: f64,
    #[serde(default, deserialize_with = "de_num")]
    pub uptime_seconds: f64,
}

/// `user-detail.php` (only the parts IRCord shows)
#[derive(Debug, Default, Clone, Deserialize)]
pub struct UserDetail {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub totals: UserTotals,
    #[serde(default)]
    pub ranks: RankSet,
    #[serde(default)]
    pub last_pulse: Option<String>,
    #[serde(default)]
    pub team: Option<String>,
    #[serde(default)]
    pub subteam: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Request helpers
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Daily,
    Weekly,
    Monthly,
    Yearly,
    AllTime,
}

impl Period {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "daily" | "day" | "dag" | "dagelijks" | "tag" => Some(Self::Daily),
            "weekly" | "week" | "wekelijks" | "woche" => Some(Self::Weekly),
            "monthly" | "month" | "maand" | "maandelijks" | "monat" => Some(Self::Monthly),
            "yearly" | "year" | "jaar" | "jaarlijks" | "jahr" => Some(Self::Yearly),
            "all" | "total" | "alltime" | "totaal" | "overall" | "gesamt" => Some(Self::AllTime),
            _ => None,
        }
    }

    /// Value of the `period` query parameter of `stats.php` (all-time uses `overall.php`).
    pub fn api_name(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
            Self::Yearly => "yearly",
            Self::AllTime => "overall",
        }
    }
}

/// Normalise a team argument: `[DeApen]` -> `deapen`, `all` -> `-`. `None` when the API would answer HTTP 400.
pub fn normalize_team(input: &str) -> Option<String> {
    let t = input.trim().trim_start_matches('[').trim_end_matches(']').trim().to_lowercase();
    if matches!(t.as_str(), "all" | "everyone" | "iedereen" | "alle") {
        return Some("-".into());
    }
    let ok = !t.is_empty()
        && t.chars().count() <= 32
        && t.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '#' | '.' | ' '));
    ok.then_some(t)
}

/// Default team tag: the `[wpnew_api] team` setting, else the WhatPulse team name.
pub fn default_team(cfg_team: &str, team_name: &str) -> String {
    normalize_team(cfg_team).or_else(|| normalize_team(team_name)).unwrap_or_else(|| "-".into())
}

pub async fn fetch_period(
    client: &WpnewClient,
    http: &reqwest::Client,
    cfg: &WpnewApiConfig,
    period: Period,
    team: &str,
) -> Result<MemberReport, WpnewError> {
    if period == Period::AllTime {
        return client.get(http, cfg, "overall.php", &[("Team", team)]).await;
    }
    // Offset -1 = latest complete period; Offset 0 (today) is incomplete. A member without any gain is not returned.
    let mut rep: MemberReport = client.get(http, cfg, "stats.php", &[("period", period.api_name()), ("Offset", "-1"), ("Team", team)]).await?;
    rep.data.iter_mut().for_each(MemberRow::use_period_fields);
    Ok(rep)
}

/// Per-subteam totals and rank for a period (`overall` = all-time). `team` = one subteam tag.
pub async fn fetch_subteam(
    client: &WpnewClient,
    http: &reqwest::Client,
    cfg: &WpnewApiConfig,
    period: Period,
    team: &str,
) -> Result<SubteamReport, WpnewError> {
    client.get(http, cfg, "subteam-stats.php", &[("period", period.api_name()), ("Offset", "-1"), ("Team", team)]).await
}

pub async fn fetch_team_stats(client: &WpnewClient, http: &reqwest::Client, cfg: &WpnewApiConfig, team: &str) -> Result<TeamStats, WpnewError> {
    client.get(http, cfg, "team-stats.php", &[("team", team), ("offset", "-1")]).await
}

pub async fn fetch_team_rank(client: &WpnewClient, http: &reqwest::Client, cfg: &WpnewApiConfig) -> Result<TeamRank, WpnewError> {
    client.get(http, cfg, "team-rank.php", &[]).await
}

pub async fn fetch_user(client: &WpnewClient, http: &reqwest::Client, cfg: &WpnewApiConfig, who: &str) -> Result<UserDetail, WpnewError> {
    let key = if !who.is_empty() && who.chars().all(|c| c.is_ascii_digit()) { "user_id" } else { "username" };
    client.get(http, cfg, "user-detail.php", &[(key, who)]).await
}

// ---------------------------------------------------------------------------------------------
// Metrics and formatting (pure, unit tested)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    Keys,
    Clicks,
    Scrolls,
    Download,
    Upload,
    Uptime,
    Distance,
}

impl Metric {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "keys" | "key" | "toetsen" | "tasten" => Some(Self::Keys),
            "clicks" | "click" | "klikken" | "klicks" => Some(Self::Clicks),
            "scrolls" | "scroll" => Some(Self::Scrolls),
            "download" | "dl" => Some(Self::Download),
            "upload" | "ul" => Some(Self::Upload),
            "uptime" => Some(Self::Uptime),
            "distance" | "afstand" | "miles" => Some(Self::Distance),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Keys => "Keys",
            Self::Clicks => "Clicks",
            Self::Scrolls => "Scrolls",
            Self::Download => "Download",
            Self::Upload => "Upload",
            Self::Uptime => "Uptime",
            Self::Distance => "Distance",
        }
    }

    pub fn value(self, r: &MemberRow) -> f64 {
        match self {
            Self::Keys => r.keys,
            Self::Clicks => r.clicks,
            Self::Scrolls => r.scrolls,
            Self::Download => r.download_mb,
            Self::Upload => r.upload_mb,
            Self::Uptime => r.uptime_seconds,
            Self::Distance => r.distance_miles,
        }
    }

    pub fn format(self, v: f64, lang: &str) -> String {
        match self {
            Self::Download | Self::Upload => fmt_size_mb(v, lang),
            Self::Uptime => fmt_duration(v),
            Self::Distance => format!("{} mi", fmt_num(v, lang)),
            _ => fmt_num(v, lang),
        }
    }
}

/// Members with a non-zero value for `metric`, best first, at most `n`.
pub fn top_n(rows: &[MemberRow], metric: Metric, n: usize) -> Vec<(&MemberRow, f64)> {
    let mut v: Vec<(&MemberRow, f64)> = rows.iter().map(|r| (r, metric.value(r))).filter(|(_, x)| *x > 0.0).collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    v.truncate(n);
    v
}

pub fn sum(rows: &[MemberRow], metric: Metric) -> f64 {
    rows.iter().map(|r| metric.value(r)).sum()
}

/// Thousands separator per language: nl/de/es `1.234.567`, fr `1 234 567`, others `1,234,567`.
pub fn fmt_num(v: f64, lang: &str) -> String {
    let sep = match lang {
        "nl" | "de" | "es" => '.',
        "fr" => ' ',
        _ => ',',
    };
    let n = if v.is_finite() && v > 0.0 { v.round() as u64 } else { 0 };
    group(&n.to_string(), sep)
}

fn group(digits: &str, sep: char) -> String {
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

/// MB -> "12,5 GB" / "8,9 TB" (decimal comma for nl/de/es/fr).
pub fn fmt_size_mb(mb: f64, lang: &str) -> String {
    let comma = matches!(lang, "nl" | "de" | "es" | "fr");
    let (val, unit) = if mb >= 1024.0 * 1024.0 {
        (mb / (1024.0 * 1024.0), "TB")
    } else if mb >= 1024.0 {
        (mb / 1024.0, "GB")
    } else {
        (mb, "MB")
    };
    let s = if unit == "MB" { format!("{:.0}", val) } else { format!("{:.1}", val) };
    format!("{} {}", if comma { s.replace('.', ",") } else { s }, unit)
}

/// Seconds -> "12d 3h" / "5h 20m" / "40m".
pub fn fmt_duration(secs: f64) -> String {
    let s = if secs.is_finite() && secs > 0.0 { secs as u64 } else { 0 };
    let (d, h, m) = (s / 86_400, (s % 86_400) / 3600, (s % 3600) / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// Untrusted API text -> safe single-line text: no control characters (IRC colour codes, newlines),
/// at most `max` characters, and `@` defused so a name can never ping on Discord.
pub fn clean_text(s: &str, max: usize) -> String {
    let stripped: String = s.chars().filter(|c| !c.is_control()).collect();
    let trimmed = stripped.trim();
    let mut out: String = trimmed.chars().take(max).collect();
    if trimmed.chars().count() > max {
        out.push('…');
    }
    out.replace('@', "@\u{200B}")
}

/// Display name of a member: the `[Tag]Name` form when present, cleaned.
pub fn member_name(r: &MemberRow) -> String {
    let n = if r.username_full.is_empty() { &r.username } else { &r.username_full };
    clean_text(n, 32)
}

/// Cut a line to at most `max_bytes` bytes on a character boundary (adds `…` when cut).
pub fn fit_line(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let budget = max_bytes.saturating_sub('…'.len_utf8());
    let mut end = budget;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", s[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const STATS_FIXTURE: &str = r#"{"current":"08-10-2026","previous":"07-10-2026","data":[
        {"UserID":1,"Username":"aKra","UsernameFull":"[DeApen]aKra","Team":"[deapen]","StatsKeys":1200,"StatsClicks":300,"StatsScrolls":"40","StatsDistance":1.5,"StatsDownloadMB":2048,"StatsUploadMB":10,"StatsUptimeSeconds":90000,"Keys1":0,"Extra":"ignored"},
        {"UserID":2,"Username":"Kuuke","UsernameFull":"Kuuke","StatsKeys":5000,"StatsClicks":10,"StatsScrolls":null},
        {"UserID":3,"Username":"Idle","UsernameFull":"Idle"}
    ]}"#;

    fn cfg(base: &str) -> WpnewApiConfig {
        WpnewApiConfig { base_url: base.to_string(), cache_ttl_seconds: 300, timeout_seconds: 2, ..Default::default() }
    }

    #[test]
    fn parses_rows_tolerantly() {
        let mut rep: MemberReport = serde_json::from_str(STATS_FIXTURE).unwrap();
        rep.data.iter_mut().for_each(MemberRow::use_period_fields);
        assert_eq!(rep.data.len(), 3);
        assert_eq!(rep.data[0].scrolls, 40.0); // numeric string
        assert_eq!(rep.data[1].scrolls, 0.0); // null
        assert_eq!(rep.data[2].keys, 0.0); // field missing
        let top = top_n(&rep.data, Metric::Keys, 3);
        assert_eq!(top.len(), 2); // idle member (0) is left out
        assert_eq!(top[0].0.username, "Kuuke");
        assert_eq!(sum(&rep.data, Metric::Keys), 6200.0);
    }

    #[test]
    fn overall_rows_keep_their_legacy_fields() {
        let rep: MemberReport = serde_json::from_str(r#"{"current":"x","data":[{"Username":"a","Keys1":151543683,"Clicks":5,"StatsRankKeys":0}]}"#).unwrap();
        assert_eq!(rep.data[0].keys, 151543683.0);
    }

    #[test]
    fn parses_subteam_report() {
        let r: SubteamReport = serde_json::from_str(
            r#"{"period":"weekly","current":"08-10-2026","count":1,"subteams":[{"team":"deapen","tag":"[deapen]","name":"[deapen]","members":22,"active_members":5,"keys":637813,"clicks":255460,"distance_miles":35.3,"rank":{"keys":1,"clicks":1,"pulses":3}}]}"#,
        )
        .unwrap();
        assert_eq!(r.subteams[0].active_members, 5.0);
        assert_eq!(r.subteams[0].rank.keys, 1.0);
        assert_eq!(r.subteams[0].scrolls, 0.0);
    }

    #[test]
    fn parses_team_stats_user_and_rank() {
        let t: TeamStats = serde_json::from_str(
            r#"{"team":"deapen","meta":{"name":"DeApen"},"stats":{"member_count":22,"total_keys":780711463,"total_uptime_seconds":1968075928,"country_ids":[1,2]},
            "top_performers":{"keys":{"username":"[DeApen]aKra","value":151524839}}}"#,
        )
        .unwrap();
        assert_eq!(t.stats.member_count, 22.0);
        assert_eq!(t.stats.total_keys, 780711463.0);
        assert_eq!(t.top_performers.keys.username, "[DeApen]aKra");
        assert_eq!(t.top_performers.clicks.value, 0.0);

        let u: UserDetail = serde_json::from_str(
            r#"{"id":1,"username":"bogy","totals":{"keys":174995366,"download_mb":117632401},"ranks":{"keys":70},"last_pulse":"2026-10-09 09:52:36","subteam":null,"computers":[]}"#,
        )
        .unwrap();
        assert_eq!(u.ranks.keys, 70.0);
        assert_eq!(u.totals.clicks, 0.0);

        let r: TeamRank = serde_json::from_str(r#"{"name":"Dutch Power Cows","members":1239,"ranks":{"keys":1,"clicks":1},"totals":{"keys":23028239424}}"#).unwrap();
        assert_eq!(r.ranks.keys, 1.0);
        assert_eq!(r.totals.keys, 23028239424.0);
    }

    #[test]
    fn number_and_unit_formatting_per_language() {
        assert_eq!(fmt_num(1234567.0, "nl"), "1.234.567");
        assert_eq!(fmt_num(1234567.0, "en"), "1,234,567");
        assert_eq!(fmt_num(1234567.0, "fr"), "1 234 567");
        assert_eq!(fmt_num(999.0, "nl"), "999");
        assert_eq!(fmt_num(-5.0, "nl"), "0");
        assert_eq!(fmt_size_mb(8875318772.0, "en"), format!("{:.1} TB", 8875318772.0_f64 / 1048576.0));
        assert_eq!(fmt_size_mb(2048.0, "nl"), "2,0 GB");
        assert_eq!(fmt_size_mb(512.0, "en"), "512 MB");
        assert_eq!(fmt_duration(90000.0), "1d 1h");
        assert_eq!(fmt_duration(3900.0), "1h 5m");
        assert_eq!(fmt_duration(60.0), "1m");
    }

    #[test]
    fn untrusted_text_is_defused() {
        let evil = "\x0304Bad\x03\r\nNick @everyone\x02";
        let c = clean_text(evil, 64);
        assert!(!c.chars().any(|ch| ch.is_control()), "{c:?}");
        assert!(!c.contains("@everyone"));
        assert_eq!(clean_text(&"x".repeat(100), 10), "xxxxxxxxxx…");
    }

    #[test]
    fn fit_line_respects_bytes_and_char_boundaries() {
        assert_eq!(fit_line("short", 380), "short");
        let long = "é".repeat(300); // 600 bytes
        let cut = fit_line(&long, 380);
        assert!(cut.len() <= 380, "{}", cut.len());
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn team_argument_is_validated_like_the_api_does() {
        assert_eq!(normalize_team("[DeApen]").as_deref(), Some("deapen"));
        assert_eq!(normalize_team("all").as_deref(), Some("-"));
        assert_eq!(normalize_team("-").as_deref(), Some("-"));
        assert!(normalize_team("<script>").is_none());
        assert!(normalize_team(&"a".repeat(33)).is_none());
        assert_eq!(default_team("", "Deapen"), "deapen");
        assert_eq!(default_team("wp", "Deapen"), "wp");
    }

    #[test]
    fn period_and_metric_aliases() {
        assert_eq!(Period::parse("Week"), Some(Period::Weekly));
        assert_eq!(Period::parse("maand"), Some(Period::Monthly));
        assert_eq!(Period::parse("totaal"), Some(Period::AllTime));
        assert_eq!(Period::parse("nope"), None);
        assert_eq!(Metric::parse("toetsen"), Some(Metric::Keys));
        assert_eq!(Metric::parse("dl"), Some(Metric::Download));
    }

    #[tokio::test]
    async fn fetches_with_user_agent_and_caches() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stats.php"))
            .and(query_param("period", "daily"))
            .and(query_param("Offset", "-1"))
            .and(query_param("Team", "deapen"))
            .respond_with(ResponseTemplate::new(200).set_body_string(STATS_FIXTURE))
            .expect(1) // second call must come from the cache
            .mount(&server)
            .await;
        let client = WpnewClient::new();
        let http = reqwest::Client::new();
        let c = cfg(&server.uri());
        for _ in 0..2 {
            let rep = fetch_period(&client, &http, &c, Period::Daily, "deapen").await.unwrap();
            assert_eq!(rep.data.len(), 3);
        }
        let reqs = server.received_requests().await.unwrap();
        let ua = reqs[0].headers.get("user-agent").unwrap().to_str().unwrap().to_string();
        assert!(ua.starts_with("IRCord/"), "{ua}");
        assert!(!reqs[0].headers.contains_key("authorization"));
    }

    #[tokio::test]
    async fn api_error_body_and_http_400_become_api_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/user-detail.php")).respond_with(ResponseTemplate::new(200).set_body_string(r#"{"error":"user_id vereist"}"#)).mount(&server).await;
        Mock::given(method("GET")).and(path("/team-stats.php")).respond_with(ResponseTemplate::new(400).set_body_string(r#"{"error":"bad team"}"#)).mount(&server).await;
        let client = WpnewClient::new();
        let http = reqwest::Client::new();
        let c = cfg(&server.uri());
        assert!(matches!(fetch_user(&client, &http, &c, "nobody").await, Err(WpnewError::Api(e)) if e.contains("user_id")));
        assert!(matches!(fetch_team_stats(&client, &http, &c, "x").await, Err(WpnewError::Api(e)) if e.contains("400")));
    }

    #[tokio::test]
    async fn server_errors_are_retried_then_trip_the_breaker() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/team-rank.php")).respond_with(ResponseTemplate::new(503)).expect(2).mount(&server).await;
        let client = WpnewClient::new();
        let http = reqwest::Client::new();
        let c = cfg(&server.uri());
        assert!(matches!(fetch_team_rank(&client, &http, &c).await, Err(WpnewError::Unreachable(_))));
        // breaker open: no third request reaches the server (expect(2) above)
        assert!(matches!(fetch_team_rank(&client, &http, &c).await, Err(WpnewError::Unreachable(_))));
    }

    #[tokio::test]
    async fn disabled_and_unreachable_hosts_fail_cleanly() {
        let client = WpnewClient::new();
        let http = reqwest::Client::new();
        let off = WpnewApiConfig { enabled: false, ..Default::default() };
        assert!(matches!(fetch_team_rank(&client, &http, &off).await, Err(WpnewError::Disabled)));
        let dead = cfg("http://127.0.0.1:9");
        assert!(matches!(fetch_team_rank(&client, &http, &dead).await, Err(WpnewError::Unreachable(_))));
    }
}
