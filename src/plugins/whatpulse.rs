use super::{CommandEvent, Plugin, PluginContext};
use crate::utils::i18n::LocaleManager;
use crate::utils::wpnew::{self, Metric, Period, WpnewClient, WpnewError};
use async_trait::async_trait;
use serde::Deserialize;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tracing::debug;

#[allow(dead_code)] // velden spiegelen de JSON van de externe API
#[derive(Debug, Deserialize, Clone)]
pub struct WpTeamStats {
    #[serde(default = "default_team_name")]
    pub name: String,
    #[serde(default)]
    pub rank: u64,
    #[serde(default)]
    pub members: u64,
    #[serde(default)]
    pub keys: u64,
    #[serde(default)]
    pub clicks: u64,
    #[serde(default)]
    pub download_mb: u64,
    #[serde(default)]
    pub upload_mb: u64,
}

fn default_team_name() -> String {
    "Deapen".to_string()
}

#[derive(Debug, Deserialize, Clone)]
pub struct WpMember {
    pub username: String,
    pub keys: u64,
    pub clicks: u64,
}

#[derive(Debug, Deserialize, Clone)]
pub struct WpResponse {
    pub team: Option<WpTeamStats>,
    #[serde(default)]
    pub top_members: Vec<WpMember>,
}

#[derive(Debug, Deserialize)]
struct WpApiTeamSearchResponse {
    teams: Option<Vec<WpApiTeamSummary>>,
}

#[allow(dead_code)] // velden spiegelen de JSON van de externe API
#[derive(Debug, Deserialize)]
struct WpApiTeamSummary {
    id: u64,
    name: String,
}

#[derive(Debug, Deserialize)]
struct WpApiTeamShowResponse {
    team: Option<WpApiTeamDetails>,
}

#[allow(dead_code)] // velden spiegelen de JSON van de externe API
#[derive(Debug, Deserialize)]
struct WpApiTeamDetails {
    id: Option<u64>,
    name: Option<String>,
    rank: Option<u64>,
    members: Option<u64>,
    keys: Option<u64>,
    clicks: Option<u64>,
    download: Option<u64>,
    upload: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct WpApiUserSearchResponse {
    users: Option<Vec<WpApiUserSummary>>,
}

#[allow(dead_code)] // velden spiegelen de JSON van de externe API
#[derive(Debug, Deserialize)]
struct WpApiUserSummary {
    id: u64,
    username: String,
}

#[derive(Debug, Deserialize)]
struct WpApiUserResponse {
    user: Option<WpApiUserData>,
}

#[derive(Debug, Deserialize)]
struct WpApiUserData {
    username: Option<String>,
    totals: Option<WpApiUserTotals>,
    ranks: Option<WpApiUserRanks>,
}

#[derive(Debug, Deserialize)]
struct WpApiUserTotals {
    keys: Option<u64>,
    clicks: Option<u64>,
    download: Option<u64>,
}

#[allow(dead_code)] // velden spiegelen de JSON van de externe API
#[derive(Debug, Deserialize)]
struct WpApiUserRanks {
    keys: Option<u64>,
    clicks: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct WpClientStats {
    keys: Option<String>,
    keys_formatted: Option<String>,
    clicks: Option<String>,
    clicks_formatted: Option<String>,
    download_formatted: Option<String>,
    uptime_formatted: Option<String>,
}

use std::sync::atomic::{AtomicUsize, Ordering};

pub struct WhatPulsePlugin {
    cached_data: Mutex<Option<(WpResponse, Instant)>>,
    key_index: AtomicUsize,
    wpnew: WpnewClient,
}

impl WhatPulsePlugin {
    pub fn new() -> Self {
        Self {
            cached_data: Mutex::new(None),
            key_index: AtomicUsize::new(0),
            wpnew: WpnewClient::new(),
        }
    }

    /// Verzamelt alle beschikbare WhatPulse API-sleutels (via config.toml en/of WHATPULSE_API_KEY)
    fn get_api_keys(&self, ctx: &PluginContext) -> Vec<String> {
        let mut keys = Vec::new();
        for k in &ctx.config.whatpulse.api_keys {
            let trimmed = k.trim();
            if !trimmed.is_empty() && !keys.contains(&trimmed.to_string()) {
                keys.push(trimmed.to_string());
            }
        }
        if let Some(ref single) = ctx.config.whatpulse.api_key {
            let trimmed = single.trim();
            if !trimmed.is_empty() && !keys.contains(&trimmed.to_string()) {
                keys.push(trimmed.to_string());
            }
        }
        if let Ok(env_keys) = std::env::var("WHATPULSE_API_KEY") {
            for part in env_keys.split(',') {
                let trimmed = part.trim();
                if !trimmed.is_empty() && !keys.contains(&trimmed.to_string()) {
                    keys.push(trimmed.to_string());
                }
            }
        }
        keys
    }

    /// Geeft de geconfigureerde Client API URL terug (lokaal op de computer of LAN)
    fn get_client_url(&self, ctx: &PluginContext) -> String {
        if let Some(ref url) = ctx.config.whatpulse.client_url {
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        std::env::var("WHATPULSE_CLIENT_URL").unwrap_or_else(|_| "http://localhost:3490/v1/account-totals".to_string())
    }

    async fn fetch_stats(&self, ctx: &PluginContext) -> Result<WpResponse, Box<dyn std::error::Error + Send + Sync>> {
        let ttl = Duration::from_secs(ctx.config.whatpulse.cache_ttl_seconds);

        // Check cache
        {
            let cache = self.cached_data.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((ref data, ref timestamp)) = *cache {
                if timestamp.elapsed() < ttl {
                    debug!("WhatPulse statistieken opgehaald uit cache");
                    return Ok(data.clone());
                }
            }
        }

        // Fetch via officiële WhatPulse Web API v1 (zie https://whatpulse.org/help/api/intro)
        let keys = self.get_api_keys(ctx);
        if keys.is_empty() {
            return Err("Geen WhatPulse API sleutel geconfigureerd (stel 'api_keys' of 'api_key' in via config/compose of WHATPULSE_API_KEY).".into());
        }

        let team_name = &ctx.config.whatpulse.team_name;
        let mut last_err = String::new();
        let mut successful_resp = None;

        // Probeer beschikbare keys (met rotatie en fallback bij 429 rate limit)
        let start_idx = self.key_index.fetch_add(1, Ordering::Relaxed) % keys.len();
        for i in 0..keys.len() {
            let current_key = &keys[(start_idx + i) % keys.len()];
            let search_url = format!("https://whatpulse.org/api/v1/teams?search={}", team_name);

            let search_resp = match ctx
                .http
                .get(&search_url)
                .bearer_auth(current_key)
                .timeout(Duration::from_secs(8))
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("Verbindingsfout naar WhatPulse: {}", e);
                    continue;
                }
            };

            if search_resp.status() == 429 || search_resp.status() == 401 {
                last_err = format!("WhatPulse API status {} (rate limit of autorisatie met key #{})", search_resp.status(), (start_idx + i) % keys.len() + 1);
                continue;
            }

            if !search_resp.status().is_success() {
                last_err = format!("WhatPulse v1 API fout (status {})", search_resp.status());
                continue;
            }

            let search_data: WpApiTeamSearchResponse = match search_resp.json().await {
                Ok(d) => d,
                Err(e) => {
                    last_err = format!("Fout bij parsen team response: {}", e);
                    continue;
                }
            };

            let team_summary = match search_data.teams.and_then(|t| t.into_iter().next()) {
                Some(s) => s,
                None => return Err(format!("Team '{}' niet gevonden op WhatPulse", team_name).into()),
            };

            let show_url = format!("https://whatpulse.org/api/v1/teams/{}", team_summary.id);
            let show_resp = match ctx
                .http
                .get(&show_url)
                .bearer_auth(current_key)
                .timeout(Duration::from_secs(8))
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    last_err = format!("Fout bij ophalen team details: {}", e);
                    continue;
                }
            };

            if !show_resp.status().is_success() {
                last_err = format!("WhatPulse v1 team details fout (status {})", show_resp.status());
                continue;
            }

            let show_data: WpApiTeamShowResponse = match show_resp.json().await {
                Ok(d) => d,
                Err(e) => {
                    last_err = format!("Fout bij parsen team details: {}", e);
                    continue;
                }
            };

            if let Some(details) = show_data.team {
                successful_resp = Some(WpResponse {
                    team: Some(WpTeamStats {
                        name: details.name.unwrap_or_else(|| team_name.clone()),
                        rank: details.rank.unwrap_or(0),
                        members: details.members.unwrap_or(0),
                        keys: details.keys.unwrap_or(0),
                        clicks: details.clicks.unwrap_or(0),
                        download_mb: details.download.unwrap_or(0) / (1024 * 1024),
                        upload_mb: details.upload.unwrap_or(0) / (1024 * 1024),
                    }),
                    top_members: Vec::new(),
                });
                break;
            }
        }

        let resp: WpResponse = successful_resp.ok_or_else(|| format!("WhatPulse team data kon niet worden opgehaald: {}", last_err))?;

        // Update cache
        {
            let mut cache = self.cached_data.lock().unwrap_or_else(|e| e.into_inner());
            *cache = Some((resp.clone(), Instant::now()));
        }

        Ok(resp)
    }

    async fn fetch_user_stats(
        &self,
        ctx: &PluginContext,
        target: &str,
    ) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        // 0. WPNEW API first: free, no key, no WhatPulse request budget
        match wpnew::fetch_user(&self.wpnew, &ctx.http, &ctx.config.wpnew_api, target).await {
            Ok(user) if !user.username.is_empty() => {
                return Ok(Some(Self::render_user(&ctx.locale, &user, ctx.config.moderation.irc_line_max_bytes)));
            }
            Ok(_) | Err(WpnewError::Api(_)) => {
                return Ok(Some(ctx.locale.tf("wpnew_user_not_found", &[("target", &wpnew::clean_text(target, 32))])));
            }
            Err(e) => debug!("WPNEW user lookup unavailable, falling back to WhatPulse: {e}"),
        }

        // 1. Probeer officiële WhatPulse Web API v1 als er API keys zijn geconfigureerd
        let keys = self.get_api_keys(ctx);
        if !keys.is_empty() {
            let start_idx = self.key_index.fetch_add(1, Ordering::Relaxed) % keys.len();
            for i in 0..keys.len() {
                let current_key = &keys[(start_idx + i) % keys.len()];
                let search_url = format!("https://whatpulse.org/api/v1/users?search={}", target);
                let mut user_id_opt: Option<u64> = target.parse::<u64>().ok();

                if user_id_opt.is_none() {
                    if let Ok(s_resp) = ctx.http.get(&search_url).bearer_auth(current_key).timeout(Duration::from_secs(6)).send().await {
                        if s_resp.status().is_success() {
                            if let Ok(s_data) = s_resp.json::<WpApiUserSearchResponse>().await {
                                if let Some(first) = s_data.users.and_then(|u| u.into_iter().next()) {
                                    user_id_opt = Some(first.id);
                                }
                            }
                        } else if s_resp.status() == 429 || s_resp.status() == 401 {
                            continue; // Probeer volgende sleutel
                        }
                    }
                }

                if let Some(uid) = user_id_opt {
                    let show_url = format!("https://whatpulse.org/api/v1/users/{}", uid);
                    if let Ok(resp) = ctx.http.get(&show_url).bearer_auth(current_key).timeout(Duration::from_secs(6)).send().await {
                        if resp.status().is_success() {
                            if let Ok(data) = resp.json::<WpApiUserResponse>().await {
                                if let Some(user) = data.user {
                                    let keys = user.totals.as_ref().and_then(|t| t.keys).unwrap_or(0);
                                    let clicks = user.totals.as_ref().and_then(|t| t.clicks).unwrap_or(0);
                                    let download = user.totals.as_ref().and_then(|t| t.download).unwrap_or(0);
                                    let rank_keys = user.ranks.as_ref().and_then(|r| r.keys).unwrap_or(0);
                                    let uname = user.username.unwrap_or_else(|| target.to_string());

                                    return Ok(Some(format!(
                                        "⌨️ [WhatPulse: {}] Keys: {} (Rank #{}) | Clicks: {} | Download: {} MB",
                                        uname,
                                        Self::format_number(keys),
                                        rank_keys,
                                        Self::format_number(clicks),
                                        Self::format_number(download / (1024 * 1024))
                                    )));
                                }
                            }
                        } else if resp.status() == 429 || resp.status() == 401 {
                            continue; // Probeer volgende sleutel bij rate limit
                        }
                    }
                }
            }
        }

        // 2. Probeer WhatPulse Client API (lokaal of LAN, bijv. poort 3490)
        let client_url = self.get_client_url(ctx);
        if let Ok(resp) = ctx.http.get(&client_url).timeout(Duration::from_secs(3)).send().await {
            if resp.status().is_success() {
                if let Ok(client_stats) = resp.json::<WpClientStats>().await {
                    let keys = client_stats.keys_formatted.or(client_stats.keys).unwrap_or_default();
                    let clicks = client_stats.clicks_formatted.or(client_stats.clicks).unwrap_or_default();
                    let dl = client_stats.download_formatted.unwrap_or_default();
                    let uptime = client_stats.uptime_formatted.unwrap_or_default();

                    return Ok(Some(format!(
                        "⌨️ [WhatPulse Client: {}] Keys: {} | Clicks: {} | Download: {} | Uptime: {}",
                        target, keys, clicks, dl, uptime
                    )));
                }
            }
        }

        Ok(Some(ctx.locale.tf("whatpulse_api_key_tip", &[("target", target)])))
    }

    /// The classic `!wp` team line, straight from the WhatPulse API.
    async fn direct_team_line(&self, ctx: &PluginContext) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        let data = self.fetch_stats(ctx).await?;
        let team = data.team.unwrap_or(WpTeamStats {
            name: ctx.config.whatpulse.team_name.clone(),
            rank: 0,
            members: 0,
            keys: 0,
            clicks: 0,
            download_mb: 0,
            upload_mb: 0,
        });
        let lang = ctx.locale.language();
        Ok(ctx.locale.tf(
            "whatpulse_team_stats",
            &[
                ("name", &team.name),
                ("rank", &team.rank.to_string()),
                ("members", &team.members.to_string()),
                ("keys", &wpnew::fmt_num(team.keys as f64, lang)),
                ("clicks", &wpnew::fmt_num(team.clicks as f64, lang)),
                ("download", &wpnew::fmt_num(team.download_mb as f64, lang)),
            ],
        ))
    }

    fn default_team(ctx: &PluginContext) -> String {
        wpnew::default_team(&ctx.config.wpnew_api.team, &ctx.config.whatpulse.team_name)
    }

    fn period_label(loc: &LocaleManager, p: Period) -> String {
        loc.t(match p {
            Period::Daily => "wpnew_p_daily",
            Period::Weekly => "wpnew_p_weekly",
            Period::Monthly => "wpnew_p_monthly",
            Period::Yearly => "wpnew_p_yearly",
            Period::AllTime => "wpnew_p_all",
        })
        .to_string()
    }

    fn top_list(rows: &[wpnew::MemberRow], metric: Metric, n: usize, lang: &str) -> String {
        wpnew::top_n(rows, metric, n)
            .iter()
            .enumerate()
            .map(|(i, (r, v))| format!("#{} {} ({})", i + 1, wpnew::member_name(r), metric.format(*v, lang)))
            .collect::<Vec<_>>()
            .join(" | ")
    }

    /// `!wpstats [period] [team]`: team totals plus top 3 (keys).
    async fn cmd_stats(&self, ctx: &PluginContext, args: &str) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        match self.stats_line(ctx, args).await {
            Ok(line) => Ok(Some(wpnew::fit_line(&line, ctx.config.moderation.irc_line_max_bytes))),
            Err(e) => Ok(Some(self.unavailable(ctx, e))),
        }
    }

    /// Builds the `!wpstats` answer; `Err` only when the WPNEW API could not deliver.
    async fn stats_line(&self, ctx: &PluginContext, args: &str) -> Result<String, WpnewError> {
        let mut period = Period::AllTime;
        let mut team = Self::default_team(ctx);
        for tok in args.split_whitespace() {
            if let Some(p) = Period::parse(tok) {
                period = p;
            } else if let Some(t) = wpnew::normalize_team(tok) {
                team = t;
            } else {
                return Ok(ctx.locale.t("wpnew_bad_team").to_string());
            }
        }
        let cfg = &ctx.config.wpnew_api;
        let label = Self::period_label(&ctx.locale, period);

        if period == Period::AllTime {
            let ts = wpnew::fetch_team_stats(&self.wpnew, &ctx.http, cfg, &team).await?;
            // the top 3 needs the per-member all-time list; the totals are fine without it
            let rows = wpnew::fetch_period(&self.wpnew, &ctx.http, cfg, Period::AllTime, &team).await.ok();
            return Ok(Self::render_team_stats(&ctx.locale, &team, &ts, rows.as_ref().map(|r| r.data.as_slice())));
        }
        let rep = wpnew::fetch_period(&self.wpnew, &ctx.http, cfg, period, &team).await?;
        // a subteam also has a rank among our subteams (older servers without the endpoint: skip)
        let rank = if team != "-" {
            wpnew::fetch_subteam(&self.wpnew, &ctx.http, cfg, period, &team)
                .await
                .ok()
                .and_then(|r| r.subteams.into_iter().next())
                .filter(|st| st.rank.keys > 0.0)
                .map(|st| ctx.locale.tf("wpnew_rank_suffix", &[("rank", &wpnew::fmt_num(st.rank.keys, ctx.locale.language()))]))
        } else {
            None
        };
        Ok(Self::render_period_stats(&ctx.locale, &team, &label, &rep)
            .map(|l| l + rank.as_deref().unwrap_or(""))
            .unwrap_or_else(|| ctx.locale.tf("wpnew_no_data", &[("team", &team), ("period", &label)])))
    }

    /// `!wpteam [period] [subteam]`: totals and rank of one subteam among our subteams.
    async fn cmd_subteam(&self, ctx: &PluginContext, args: &str) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        let (mut period, mut team) = (Period::Weekly, Self::default_team(ctx));
        for tok in args.split_whitespace() {
            if let Some(p) = Period::parse(tok) {
                period = p;
            } else if let Some(t) = wpnew::normalize_team(tok) {
                team = t;
            } else {
                return Ok(Some(ctx.locale.t("wpnew_bad_team").to_string()));
            }
        }
        let label = Self::period_label(&ctx.locale, period);
        let rep = match wpnew::fetch_subteam(&self.wpnew, &ctx.http, &ctx.config.wpnew_api, period, &team).await {
            Ok(r) => r,
            Err(e) => return Ok(Some(self.unavailable(ctx, e))),
        };
        let Some(st) = rep.subteams.first() else {
            return Ok(Some(ctx.locale.tf("wpnew_no_data", &[("team", &team), ("period", &label)])));
        };
        let lang = ctx.locale.language();
        let name = if st.name.is_empty() || st.name == st.tag { &st.team } else { &st.name };
        let line = ctx.locale.tf(
            "wpnew_subteam",
            &[
                ("team", &wpnew::clean_text(name, 32)),
                ("period", &label),
                ("date", &wpnew::clean_text(&rep.current, 12)),
                ("rank_keys", &wpnew::fmt_num(st.rank.keys, lang)),
                ("rank_clicks", &wpnew::fmt_num(st.rank.clicks, lang)),
                ("rank_uptime", &wpnew::fmt_num(st.rank.uptime_seconds, lang)),
                ("active", &wpnew::fmt_num(st.active_members, lang)),
                ("members", &wpnew::fmt_num(st.members, lang)),
                ("keys", &wpnew::fmt_num(st.keys, lang)),
                ("clicks", &wpnew::fmt_num(st.clicks, lang)),
            ],
        );
        Ok(Some(wpnew::fit_line(&line, ctx.config.moderation.irc_line_max_bytes)))
    }

    /// `!wptop [metric] [period] [team]`: top 5 members.
    async fn cmd_top(&self, ctx: &PluginContext, args: &str) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        let (mut metric, mut period, mut team) = (Metric::Keys, Period::Daily, Self::default_team(ctx));
        for tok in args.split_whitespace() {
            if let Some(p) = Period::parse(tok) {
                period = p;
            } else if let Some(m) = Metric::parse(tok) {
                metric = m;
            } else if let Some(t) = wpnew::normalize_team(tok) {
                team = t;
            } else {
                return Ok(Some(ctx.locale.t("wpnew_bad_team").to_string()));
            }
        }
        let label = Self::period_label(&ctx.locale, period);
        let rep = match wpnew::fetch_period(&self.wpnew, &ctx.http, &ctx.config.wpnew_api, period, &team).await {
            Ok(r) => r,
            Err(e) => return Ok(Some(self.unavailable(ctx, e))),
        };
        let list = Self::top_list(&rep.data, metric, 5, ctx.locale.language());
        let line = if list.is_empty() {
            ctx.locale.tf("wpnew_no_data", &[("team", &team), ("period", &label)])
        } else {
            ctx.locale.tf("wpnew_top", &[("team", &team), ("period", &label), ("metric", metric.label()), ("list", &list)])
        };
        Ok(Some(wpnew::fit_line(&line, ctx.config.moderation.irc_line_max_bytes)))
    }

    /// `!wpteam`: WhatPulse team rank (cached server-side); falls back to the direct WhatPulse path.
    async fn cmd_team(&self, ctx: &PluginContext) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        match wpnew::fetch_team_rank(&self.wpnew, &ctx.http, &ctx.config.wpnew_api).await {
            Ok(r) => Ok(Some(wpnew::fit_line(&Self::render_team_rank(&ctx.locale, &r), ctx.config.moderation.irc_line_max_bytes))),
            Err(e) => match self.direct_team_line(ctx).await {
                Ok(line) => Ok(Some(line)),
                Err(_) => Ok(Some(self.unavailable(ctx, e))),
            },
        }
    }

    fn unavailable(&self, ctx: &PluginContext, e: WpnewError) -> String {
        match e {
            WpnewError::Api(detail) => ctx.locale.tf("wpnew_api_error", &[("detail", &wpnew::clean_text(&detail, 80))]),
            _ => ctx.locale.t("wpnew_unavailable").to_string(),
        }
    }

    fn render_team_stats(loc: &LocaleManager, team: &str, ts: &wpnew::TeamStats, rows: Option<&[wpnew::MemberRow]>) -> String {
        let lang = loc.language();
        let s = &ts.stats;
        let name = ts.meta.as_ref().map(|m| m.name.as_str()).filter(|n| !n.is_empty()).unwrap_or(team);
        let top = match rows {
            Some(r) if !wpnew::top_n(r, Metric::Keys, 1).is_empty() => Self::top_list(r, Metric::Keys, 3, lang),
            _ => {
                let p = &ts.top_performers.keys;
                if p.username.is_empty() {
                    "-".to_string()
                } else {
                    format!("#1 {} ({})", wpnew::clean_text(&p.username, 32), wpnew::fmt_num(p.value, lang))
                }
            }
        };
        loc.tf(
            "wpnew_stats_total",
            &[
                ("team", &wpnew::clean_text(name, 32)),
                ("members", &wpnew::fmt_num(s.member_count, lang)),
                ("keys", &wpnew::fmt_num(s.total_keys, lang)),
                ("clicks", &wpnew::fmt_num(s.total_clicks, lang)),
                ("scrolls", &wpnew::fmt_num(s.total_scrolls, lang)),
                ("download", &wpnew::fmt_size_mb(s.total_download_mb, lang)),
                ("uptime", &wpnew::fmt_duration(s.total_uptime_seconds)),
                ("top", &top),
            ],
        )
    }

    /// `None` when the feed holds no activity at all for the period.
    fn render_period_stats(loc: &LocaleManager, team: &str, period: &str, rep: &wpnew::MemberReport) -> Option<String> {
        let lang = loc.language();
        let rows = &rep.data;
        if wpnew::sum(rows, Metric::Keys) + wpnew::sum(rows, Metric::Clicks) + wpnew::sum(rows, Metric::Uptime) <= 0.0 {
            return None;
        }
        let active = rows.iter().filter(|r| r.keys > 0.0 || r.clicks > 0.0).count();
        Some(loc.tf(
            "wpnew_stats_period",
            &[
                ("team", team),
                ("period", period),
                ("date", &wpnew::clean_text(&rep.current, 12)),
                ("members", &wpnew::fmt_num(active as f64, lang)),
                ("keys", &wpnew::fmt_num(wpnew::sum(rows, Metric::Keys), lang)),
                ("clicks", &wpnew::fmt_num(wpnew::sum(rows, Metric::Clicks), lang)),
                ("scrolls", &wpnew::fmt_num(wpnew::sum(rows, Metric::Scrolls), lang)),
                ("download", &wpnew::fmt_size_mb(wpnew::sum(rows, Metric::Download), lang)),
                ("uptime", &wpnew::fmt_duration(wpnew::sum(rows, Metric::Uptime))),
                ("top", &Self::top_list(rows, Metric::Keys, 3, lang)),
            ],
        ))
    }

    fn render_team_rank(loc: &LocaleManager, r: &wpnew::TeamRank) -> String {
        let lang = loc.language();
        loc.tf(
            "wpnew_team_rank",
            &[
                ("name", &wpnew::clean_text(&r.name, 40)),
                ("rank_keys", &wpnew::fmt_num(r.ranks.keys, lang)),
                ("rank_clicks", &wpnew::fmt_num(r.ranks.clicks, lang)),
                ("rank_uptime", &wpnew::fmt_num(r.ranks.uptime, lang)),
                ("members", &wpnew::fmt_num(r.members, lang)),
                ("keys", &wpnew::fmt_num(r.totals.keys, lang)),
                ("clicks", &wpnew::fmt_num(r.totals.clicks, lang)),
            ],
        )
    }

    fn render_user(loc: &LocaleManager, u: &wpnew::UserDetail, max_bytes: usize) -> String {
        let lang = loc.language();
        let team = u.subteam.as_deref().or(u.team.as_deref()).filter(|t| !t.is_empty());
        let rank = |v: f64| if v > 0.0 { format!(" (#{})", wpnew::fmt_num(v, lang)) } else { String::new() };
        let line = loc.tf(
            "wpnew_user",
            &[
                ("name", &wpnew::clean_text(&u.username, 40)),
                ("team", &team.map(|t| format!(" · {}", wpnew::clean_text(t, 32))).unwrap_or_default()),
                ("keys", &wpnew::fmt_num(u.totals.keys, lang)),
                ("rank_keys", &rank(u.ranks.keys)),
                ("clicks", &wpnew::fmt_num(u.totals.clicks, lang)),
                ("rank_clicks", &rank(u.ranks.clicks)),
                ("scrolls", &wpnew::fmt_num(u.totals.scrolls, lang)),
                ("download", &wpnew::fmt_size_mb(u.totals.download_mb, lang)),
                ("uptime", &wpnew::fmt_duration(u.totals.uptime_seconds)),
                ("last", &wpnew::clean_text(u.last_pulse.as_deref().unwrap_or("-"), 20)),
            ],
        );
        wpnew::fit_line(&line, max_bytes)
    }

    fn format_number(val: u64) -> String {
        let s = val.to_string();
        let mut out = String::new();
        let len = s.len();
        for (idx, ch) in s.chars().enumerate() {
            out.push(ch);
            let rem = len - 1 - idx;
            if rem > 0 && rem.is_multiple_of(3) {
                out.push('.');
            }
        }
        out
    }
}

#[async_trait]
impl Plugin for WhatPulsePlugin {
    fn name(&self) -> &'static str { "whatpulse" }
    fn triggers(&self) -> &[&'static str] { &["wp", "whatpulse", "wpstats", "wptop", "wpuser", "wpteam"] }
    fn help(&self) -> &'static str {
        "!wp - Team stats | !wp <user> / !wp me | !wp top | !wp link <user> | !wpstats [period] [team] | !wptop [metric] [period] [team] | !wpuser <name> | !wpteam [period] [subteam]"
    }

    async fn on_command(&self, ctx: &PluginContext, cmd: &CommandEvent) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        let args = cmd.args.trim();
        match cmd.trigger.as_str() {
            "wpstats" => return self.cmd_stats(ctx, args).await,
            "wptop" => return self.cmd_top(ctx, args).await,
            "wpteam" if !args.is_empty() => return self.cmd_subteam(ctx, args).await,
            "wpteam" => return self.cmd_team(ctx).await,
            "wpuser" => {
                let target = args.split_whitespace().next().unwrap_or("");
                if target.is_empty() {
                    return Ok(Some(ctx.locale.t("wpnew_user_usage").into()));
                }
                return self.fetch_user_stats(ctx, target).await;
            }
            _ => {}
        }
        let mut parts = args.split_whitespace();
        let subcmd = parts.next().unwrap_or("").to_lowercase();

        match subcmd.as_str() {
            "top" => {
                let data = self.fetch_stats(ctx).await?;
                if data.top_members.is_empty() {
                    return Ok(Some(ctx.locale.t("whatpulse_no_top").into()));
                }
                let mut lines = Vec::new();
                for (idx, member) in data.top_members.iter().take(5).enumerate() {
                    lines.push(format!(
                        "#{}: {} ({} keys, {} clicks)",
                        idx + 1,
                        member.username,
                        Self::format_number(member.keys),
                        Self::format_number(member.clicks)
                    ));
                }
                Ok(Some(format!("🏆 [WhatPulse Top - {}] {}", ctx.config.whatpulse.team_name, lines.join(" | "))))
            }
            "link" => {
                let target = parts.next().unwrap_or("");
                if target.is_empty() {
                    return Ok(Some(ctx.locale.t("whatpulse_link_usage").into()));
                }
                sqlx::query!(
                    r#"
                    INSERT INTO whatpulse_links (nick, platform, whatpulse_username)
                    VALUES (?, ?, ?)
                    ON CONFLICT(nick, platform) DO UPDATE SET whatpulse_username = excluded.whatpulse_username
                    "#,
                    cmd.author,
                    cmd.platform,
                    target
                )
                .execute(&ctx.db)
                .await?;

                Ok(Some(ctx.locale.tf(
                    "whatpulse_linked",
                    &[("author", &cmd.author), ("username", target)],
                )))
            }
            "me" => {
                let row = sqlx::query!(
                    "SELECT whatpulse_username FROM whatpulse_links WHERE nick = ? AND platform = ?",
                    cmd.author,
                    cmd.platform
                )
                .fetch_optional(&ctx.db)
                .await?;

                if let Some(r) = row {
                    self.fetch_user_stats(ctx, &r.whatpulse_username).await
                } else {
                    Ok(Some(ctx.locale.t("whatpulse_not_linked").into()))
                }
            }
            "user" => {
                let target = parts.next().unwrap_or("");
                if target.is_empty() {
                    return Ok(Some(ctx.locale.t("whatpulse_user_usage").into()));
                }
                self.fetch_user_stats(ctx, target).await
            }
            "" => match self.direct_team_line(ctx).await {
                Ok(line) => Ok(Some(line)),
                // no WhatPulse key (backup server) or WhatPulse down: use the WPNEW snapshot instead
                Err(e) => match self.stats_line(ctx, "").await {
                    Ok(line) => Ok(Some(wpnew::fit_line(&line, ctx.config.moderation.irc_line_max_bytes))),
                    Err(_) => Err(e),
                },
            },
            other => {
                self.fetch_user_stats(ctx, other).await
            }
        }
    }
}

#[cfg(test)]
mod wpnew_tests {
    use super::*;
    use crate::ai::freetoken::FreeTokenClient;
    use crate::ai::manager::AiManager;
    use crate::ai::rag::RagSearcher;
    use crate::config::Config;
    use crate::plugins::{toggles, PluginContext};
    use crate::utils::error_log::ErrorLogger;
    use crate::utils::quota::ApiQuotaGovernor;
    use sqlx::sqlite::SqlitePoolOptions;
    use std::sync::{Arc, RwLock};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn ctx(base_url: &str) -> PluginContext {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        let toml = format!(
            r##"
            [general]
            bot_owner_discord_id = 1
            bot_owner_irc_nick = "BossNick"
            [bridge]
            [whatpulse]
            team_name = "Deapen"
            api_url = "https://x"
            [wpnew_api]
            base_url = "{base_url}"
            timeout_seconds = 2
            [ai]
            base_url = "http://127.0.0.1:9"
            default_model = "m"
            [moderation]
            [open_meteo]
            "##
        );
        let config = Arc::new(Config::load_from_str(&toml).unwrap());
        PluginContext {
            db: pool.clone(),
            http: reqwest::Client::new(),
            ai_client: Arc::new(FreeTokenClient::new("http://127.0.0.1:9".into(), "m".into(), 10, 0.1, None)),
            ai_manager: Arc::new(AiManager::new("m".into(), 1000)),
            rag: Arc::new(RagSearcher::new(pool.clone())),
            config: config.clone(),
            error_logger: Arc::new(ErrorLogger::new(10)),
            locale: Arc::new(LocaleManager::load("locales", "nl")),
            open_meteo_quota: Arc::new(ApiQuotaGovernor::new("t", 10, 10, 10)),
            irc_raw_tx: None,
            plugins_info: Arc::new(RwLock::new(Vec::new())),
            toggles: Arc::new(toggles::PluginToggles::from_config(&config)),
            discord_post_tx: None,
        }
    }

    fn cmd(trigger: &str, args: &str) -> CommandEvent {
        CommandEvent {
            platform: "irc".into(),
            channel: "#test".into(),
            author: "henk".into(),
            trigger: trigger.into(),
            args: args.into(),
            is_operator: false,
            is_moderator: false,
            is_owner: false,
        }
    }

    const DAILY: &str = r#"{"current":"08-10-2026","data":[
        {"Username":"aKra","UsernameFull":"[DeApen]aKra","StatsKeys":1234567,"StatsClicks":300,"StatsScrolls":4,"StatsDownloadMB":2048,"StatsUptimeSeconds":7200},
        {"Username":"Evil","UsernameFull":"\u000304@everyone\r\nEvil","StatsKeys":2000000,"StatsClicks":5},
        {"Username":"Idle","StatsKeys":0}]}"#;

    #[tokio::test]
    async fn wpstats_and_wptop_use_the_api_and_format_for_the_channel_language() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/stats.php")).and(query_param("period", "daily")).and(query_param("Team", "deapen"))
            .respond_with(ResponseTemplate::new(200).set_body_string(DAILY)).mount(&server).await;
        let c = ctx(&server.uri()).await;
        let p = WhatPulsePlugin::new();

        let out = p.on_command(&c, &cmd("wpstats", "daily")).await.unwrap().unwrap();
        assert!(out.contains("3.234.567"), "NL thousands separator: {out}"); // 1.234.567 + 2.000.000
        assert!(out.contains("[deapen"), "{out}");
        assert!(out.contains("#1 ") && out.contains("[DeApen]aKra"), "{out}");
        assert!(!out.chars().any(|ch| ch.is_control()), "control characters leaked: {out:?}");
        assert!(!out.contains("@everyone"), "{out}");
        assert!(out.len() <= 380);

        let top = p.on_command(&c, &cmd("wptop", "keys daily")).await.unwrap().unwrap();
        assert!(top.starts_with("🏆"), "{top}");
        assert!(!top.contains("Idle"), "members without activity are not ranked: {top}");

        // unknown team tag is rejected before any request is made
        let bad = p.on_command(&c, &cmd("wptop", "<script>")).await.unwrap().unwrap();
        assert!(bad.contains("teamtag"), "{bad}");
    }

    #[tokio::test]
    async fn empty_period_reports_no_data_instead_of_zeros() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/stats.php"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"current":"08-10-2026","data":[]}"#))
            .mount(&server).await;
        let c = ctx(&server.uri()).await;
        let out = WhatPulsePlugin::new().on_command(&c, &cmd("wpstats", "weekly")).await.unwrap().unwrap();
        assert!(out.starts_with("ℹ️") && out.contains("wekelijks"), "{out}");
    }

    #[tokio::test]
    async fn wpuser_and_wpteam_render_from_the_api() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/user-detail.php")).and(query_param("username", "bogy"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"username":"bogy","team":"Dutch Power Cows","subteam":null,"totals":{"keys":174995366,"clicks":35220098,"download_mb":117632401,"uptime_seconds":1729187230},"ranks":{"keys":70,"clicks":1049},"last_pulse":"2026-10-09 09:52:36"}"#,
            )).mount(&server).await;
        Mock::given(method("GET")).and(path("/user-detail.php")).and(query_param("username", "nobody"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"error":"user_id vereist"}"#)).mount(&server).await;
        Mock::given(method("GET")).and(path("/team-rank.php"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"name":"Dutch Power Cows","members":1239,"ranks":{"keys":1,"clicks":1,"uptime":1},"totals":{"keys":23028239424,"clicks":9624469154}}"#))
            .mount(&server).await;
        let c = ctx(&server.uri()).await;
        let p = WhatPulsePlugin::new();

        let u = p.on_command(&c, &cmd("wpuser", "bogy")).await.unwrap().unwrap();
        assert!(u.contains("174.995.366") && u.contains("(#70)") && u.contains("bogy"), "{u}");
        // `!wp <name>` goes through the same WPNEW path
        let u2 = p.on_command(&c, &cmd("wp", "bogy")).await.unwrap().unwrap();
        assert_eq!(u, u2);
        let nf = p.on_command(&c, &cmd("wpuser", "nobody")).await.unwrap().unwrap();
        assert!(nf.contains("niet gevonden"), "{nf}");
        let usage = p.on_command(&c, &cmd("wpuser", "")).await.unwrap().unwrap();
        assert!(usage.contains("Gebruik"), "{usage}");

        let t = p.on_command(&c, &cmd("wpteam", "")).await.unwrap().unwrap();
        assert!(t.contains("Dutch Power Cows") && t.contains("23.028.239.424"), "{t}");
    }

    #[tokio::test]
    async fn subteam_rank_is_added_and_wpteam_accepts_period_and_subteam() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).and(path("/stats.php"))
            .respond_with(ResponseTemplate::new(200).set_body_string(DAILY)).mount(&server).await;
        Mock::given(method("GET")).and(path("/subteam-stats.php")).and(query_param("Team", "deapen"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"period":"weekly","current":"08-10-2026","count":1,"subteams":[{"team":"deapen","tag":"[deapen]","name":"[deapen]","members":22,"active_members":5,"keys":637813,"clicks":255460,"rank":{"keys":1,"clicks":2,"uptime_seconds":3}}]}"#,
            )).mount(&server).await;
        let c = ctx(&server.uri()).await;
        let p = WhatPulsePlugin::new();

        let s = p.on_command(&c, &cmd("wpstats", "weekly")).await.unwrap().unwrap();
        assert!(s.ends_with("Rank: #1"), "{s}");
        let t = p.on_command(&c, &cmd("wpteam", "weekly deapen")).await.unwrap().unwrap();
        assert!(t.contains("637.813") && t.contains("#2") && t.contains("5/22"), "{t}");
    }

    #[tokio::test]
    async fn unreachable_api_degrades_to_a_friendly_message() {
        let c = ctx("http://127.0.0.1:9").await;
        let p = WhatPulsePlugin::new();
        // no WhatPulse keys are configured in the test, so there is no fallback either
        let t = p.on_command(&c, &cmd("wpteam", "")).await.unwrap().unwrap();
        assert!(t.contains("niet bereikbaar") || t.contains("WHATPULSE_API_KEY") || t.contains("sleutel"), "{t}");
        let s = p.on_command(&c, &cmd("wpstats", "weekly")).await.unwrap().unwrap();
        assert!(s.contains("niet bereikbaar"), "{s}");
    }
}
