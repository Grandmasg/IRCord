use serde::Deserialize;
use std::path::Path;
use std::fs;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub general: GeneralConfig,
    pub bridge: BridgeConfig,
    #[serde(default)]
    pub channels: Vec<ChannelMapping>,
    pub whatpulse: WhatPulseConfig,
    #[serde(default)]
    pub wpnew_api: WpnewApiConfig,
    pub ai: AiConfig,
    pub moderation: ModerationConfig,
    #[serde(default)]
    pub open_meteo: OpenMeteoConfig,
}

impl Config {
    /// Returns the effective language for a specific channel, falling back to general default
    pub fn channel_language(&self, platform: &str, channel: &str) -> &str {
        for m in &self.channels {
            if (platform == "irc" && m.irc_channel.eq_ignore_ascii_case(channel))
                || (platform == "discord" && (m.discord_channel_id.to_string() == channel || m.irc_channel.eq_ignore_ascii_case(channel)))
            {
                if let Some(ref lang) = m.language {
                    return lang.as_str();
                }
            }
        }
        &self.general.language
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_command_prefixes")]
    pub command_prefixes: Vec<String>,
    pub bot_owner_discord_id: u64,
    pub bot_owner_irc_nick: String,
    /// NickServ/SASL-account van de eigenaar. Als dit is ingesteld, telt een IRC-nick alleen als
    /// eigenaar wanneer de server dit account bevestigt (IRCv3 `account-tag`); nick alleen is dan niet genoeg.
    #[serde(default)]
    pub bot_owner_irc_account: String,
    /// Extra operators (naast de eigenaar): bevestigde IRC-accounts en Discord-gebruikers-ID's.
    #[serde(default)]
    pub operator_irc_accounts: Vec<String>,
    #[serde(default)]
    pub operator_discord_ids: Vec<u64>,
    /// Moderators mogen kicken/bannen/voice/topic, maar geen op/deop of beheerfuncties.
    #[serde(default)]
    pub moderator_irc_accounts: Vec<String>,
    #[serde(default)]
    pub moderator_discord_ids: Vec<u64>,
    /// Bind-adres van de HTTP server (standaard 0.0.0.0; gebruik 127.0.0.1 achter een reverse proxy).
    #[serde(default = "default_http_bind")]
    pub http_bind: String,
    /// Dagelijkse SQLite-back-up (VACUUM INTO) naar `backup_dir`; de oudste worden na `backup_keep` stuks verwijderd.
    #[serde(default = "default_true")]
    pub backup_enabled: bool,
    #[serde(default = "default_backup_keep")]
    pub backup_keep: usize,
    #[serde(default = "default_backup_dir")]
    pub backup_dir: String,
    #[serde(default = "default_http_port")]
    pub http_port: u16,
    #[serde(default = "default_pastebin_threshold")]
    pub pastebin_threshold_lines: usize,
    /// Upload lange Discord-berichten naar dpaste.org (derde partij!) i.p.v. ze in te korten. Standaard uit.
    #[serde(default)]
    pub pastebin_enabled: bool,
    #[serde(default = "default_admin_channel_irc")]
    pub admin_channel_irc: String,
    #[serde(default = "default_admin_channel_discord")]
    pub admin_channel_discord_id: u64,
}

impl GeneralConfig {
    /// Strips a configured command prefix from the input if it matches any
    pub fn strip_command_prefix<'a>(&self, text: &'a str) -> Option<&'a str> {
        let trimmed = text.trim();
        for prefix in &self.command_prefixes {
            if trimmed.starts_with(prefix) {
                return Some(trimmed[prefix.len()..].trim_start());
            }
        }
        None
    }

    fn verified_irc_account(author_id: Option<&str>) -> Option<&str> {
        author_id.and_then(|id| id.strip_prefix(IRC_ACCOUNT_PREFIX)).filter(|a| !a.is_empty())
    }

    /// Is deze afzender de bot-eigenaar? IRC: via bevestigd account (indien ingesteld), anders via nick (legacy).
    pub fn is_owner(&self, platform: &str, author: &str, author_id: Option<&str>) -> bool {
        match platform {
            "discord" => self.bot_owner_discord_id != 0 && author_id == Some(self.bot_owner_discord_id.to_string().as_str()),
            "irc" => {
                if self.bot_owner_irc_account.trim().is_empty() {
                    author.eq_ignore_ascii_case(&self.bot_owner_irc_nick)
                } else {
                    Self::verified_irc_account(author_id)
                        .map(|a| a.eq_ignore_ascii_case(self.bot_owner_irc_account.trim()))
                        .unwrap_or(false)
                }
            }
            _ => false,
        }
    }

    /// Operator = eigenaar of een expliciet vermelde operator (bevestigd IRC-account / Discord-ID).
    pub fn is_operator(&self, platform: &str, author: &str, author_id: Option<&str>) -> bool {
        if self.is_owner(platform, author, author_id) {
            return true;
        }
        match platform {
            "discord" => author_id
                .and_then(|id| id.parse::<u64>().ok())
                .map(|id| self.operator_discord_ids.contains(&id))
                .unwrap_or(false),
            "irc" => Self::verified_irc_account(author_id)
                .map(|a| self.operator_irc_accounts.iter().any(|o| o.eq_ignore_ascii_case(a)))
                .unwrap_or(false),
            _ => false,
        }
    }

    /// Moderator = operator (of eigenaar) of een expliciet vermelde moderator.
    pub fn is_moderator(&self, platform: &str, author: &str, author_id: Option<&str>) -> bool {
        if self.is_operator(platform, author, author_id) {
            return true;
        }
        match platform {
            "discord" => author_id
                .and_then(|id| id.parse::<u64>().ok())
                .map(|id| self.moderator_discord_ids.contains(&id))
                .unwrap_or(false),
            "irc" => Self::verified_irc_account(author_id)
                .map(|a| self.moderator_irc_accounts.iter().any(|o| o.eq_ignore_ascii_case(a)))
                .unwrap_or(false),
            _ => false,
        }
    }

    /// Checks if a message starts with any configured command prefix
    pub fn is_command_trigger(&self, text: &str) -> bool {
        let trimmed = text.trim();
        for prefix in &self.command_prefixes {
            if trimmed.starts_with(prefix) {
                return true;
            }
        }
        false
    }
}

fn default_language() -> String {
    "en".to_string()
}

fn default_command_prefixes() -> Vec<String> {
    vec!["!".to_string(), ".".to_string()]
}

fn default_admin_channel_irc() -> String {
    "#bot-logs".to_string()
}

fn default_admin_channel_discord() -> u64 {
    0
}

fn default_backup_keep() -> usize {
    7
}

fn default_backup_dir() -> String {
    "data/backups".to_string()
}

fn default_http_bind() -> String {
    "0.0.0.0".to_string()
}

/// Prefix waarmee een door de IRC-server bevestigd account in `author_id` wordt doorgegeven.
pub const IRC_ACCOUNT_PREFIX: &str = "irc-account:";

fn default_http_port() -> u16 {
    9090
}

fn default_pastebin_threshold() -> usize {
    4
}

#[allow(dead_code)] // gereserveerde instellingen: nog niet gebruikt
#[derive(Debug, Clone, Deserialize)]
pub struct BridgeConfig {
    #[serde(default = "default_loop_timeout")]
    pub loop_prevent_timeout_sec: u64,
    #[serde(default = "default_lru_capacity")]
    pub lru_cache_capacity: usize,
    #[serde(default = "default_true")]
    pub sync_presence: bool,
    #[serde(default = "default_true")]
    pub sync_edits: bool,
    /// Discord-reacties op gebrugde berichten op IRC melden.
    #[serde(default = "default_true")]
    pub sync_reactions: bool,
    /// IRC-topic <-> Discord-kanaalonderwerp (vereist MANAGE_CHANNELS voor de bot; standaard uit).
    #[serde(default)]
    pub sync_topic: bool,
}

fn default_loop_timeout() -> u64 {
    10
}

fn default_lru_capacity() -> usize {
    2000
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ChannelMapping {
    pub irc_channel: String,
    pub discord_channel_id: u64,
    pub discord_webhook_url: String,
    #[serde(default)]
    pub language: Option<String>,
    /// Plugins (naam, zie !plugin list) die in dit kanaal uitgeschakeld zijn.
    #[serde(default)]
    pub disabled_plugins: Vec<String>,
}

#[allow(dead_code)] // gereserveerde instellingen: nog niet gebruikt
#[derive(Debug, Clone, Deserialize)]
pub struct WhatPulseConfig {
    pub team_name: String,
    pub api_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_keys: Vec<String>,
    #[serde(default)]
    pub client_url: Option<String>,
    #[serde(default = "default_wp_poll_interval")]
    pub poll_interval_seconds: u64,
    #[serde(default = "default_wp_cache_ttl")]
    pub cache_ttl_seconds: u64,
}

fn default_wp_poll_interval() -> u64 {
    180
}

fn default_wp_cache_ttl() -> u64 {
    300
}

/// Public read-only WPNEW stats API (hourly WhatPulse snapshots of the whole team); no key needed.
#[derive(Debug, Clone, Deserialize)]
pub struct WpnewApiConfig {
    #[serde(default = "default_wpnew_enabled")]
    pub enabled: bool,
    #[serde(default = "default_wpnew_base_url")]
    pub base_url: String,
    /// Default subteam tag for !wpstats / !wptop (empty = derived from [whatpulse] team_name; "-" = everyone).
    #[serde(default)]
    pub team: String,
    #[serde(default = "default_wpnew_cache_ttl")]
    pub cache_ttl_seconds: u64,
    #[serde(default = "default_wpnew_timeout")]
    pub timeout_seconds: u64,
}

fn default_wpnew_enabled() -> bool {
    true
}

fn default_wpnew_base_url() -> String {
    "https://www.grandmasg.nl/WPNEW/API".to_string()
}

fn default_wpnew_cache_ttl() -> u64 {
    300
}

fn default_wpnew_timeout() -> u64 {
    8
}

impl Default for WpnewApiConfig {
    fn default() -> Self {
        Self {
            enabled: default_wpnew_enabled(),
            base_url: default_wpnew_base_url(),
            team: String::new(),
            cache_ttl_seconds: default_wpnew_cache_ttl(),
            timeout_seconds: default_wpnew_timeout(),
        }
    }
}

#[allow(dead_code)] // gereserveerde instellingen: nog niet gebruikt
#[derive(Debug, Clone, Deserialize)]
pub struct AiConfig {
    pub base_url: String,
    pub default_model: String,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_temp")]
    pub temperature: f32,
    #[serde(default = "default_sliding_window")]
    pub sliding_window_size: usize,
    #[serde(default = "default_token_budget")]
    pub hourly_token_budget: u64,
}

fn default_max_tokens() -> u32 {
    300
}

fn default_temp() -> f32 {
    0.7
}

fn default_sliding_window() -> usize {
    8
}

fn default_token_budget() -> u64 {
    50000
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModerationConfig {
    #[serde(default = "default_irc_flood_delay")]
    pub irc_flood_delay_ms: u64,
    #[serde(default = "default_irc_line_max")]
    pub irc_line_max_bytes: usize,
    #[serde(default = "default_raid_joins")]
    pub raid_threshold_joins_per_sec: u32,
    #[serde(default = "default_raid_mute")]
    pub raid_mute_duration_sec: u64,
    /// Max. aantal dure commando's (!ai, !http, !tr, ...) per gebruiker per minuut; 0 = geen limiet.
    #[serde(default = "default_expensive_per_minute")]
    pub expensive_commands_per_minute: u32,
}

fn default_expensive_per_minute() -> u32 {
    6
}

fn default_irc_flood_delay() -> u64 {
    800
}

fn default_irc_line_max() -> usize {
    380
}

fn default_raid_joins() -> u32 {
    5
}

fn default_raid_mute() -> u64 {
    60
}

#[derive(Debug, Clone, Deserialize)]
pub struct OpenMeteoConfig {
    #[serde(default = "default_open_meteo_daily")]
    pub daily_limit: u64,
    #[serde(default = "default_open_meteo_hourly")]
    pub hourly_limit: u64,
    #[serde(default = "default_open_meteo_minutely")]
    pub minutely_limit: u64,
}

fn default_open_meteo_daily() -> u64 {
    9500
}

fn default_open_meteo_hourly() -> u64 {
    4500
}

fn default_open_meteo_minutely() -> u64 {
    500
}

impl Default for OpenMeteoConfig {
    fn default() -> Self {
        Self {
            daily_limit: default_open_meteo_daily(),
            hourly_limit: default_open_meteo_hourly(),
            minutely_limit: default_open_meteo_minutely(),
        }
    }
}

impl Config {
    pub fn load_from_str(content: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let config: Config = toml::from_str(content)?;
        config.validate()?;
        Ok(config)
    }

    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let content = fs::read_to_string(path)?;
        Self::load_from_str(&content)
    }

    pub fn validate(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Controleer op dubbele IRC-kanalen
        let mut irc_chans = std::collections::HashSet::new();
        for mapping in &self.channels {
            if !irc_chans.insert(&mapping.irc_channel) {
                return Err(format!("Dubbel IRC kanaal gedefinieerd in configuratie: {}", mapping.irc_channel).into());
            }
        }

        // Controleer op dubbele Discord kanalen
        let mut discord_ids = std::collections::HashSet::new();
        for mapping in &self.channels {
            if !discord_ids.insert(mapping.discord_channel_id) {
                return Err(format!("Dubbel Discord kanaal-ID gedefinieerd: {}", mapping.discord_channel_id).into());
            }
            if !mapping.discord_webhook_url.starts_with("https://") {
                return Err(format!("Ongeldige Discord Webhook URL voor {}: moet beginnen met https://", mapping.irc_channel).into());
            }
        }

        Ok(())
    }
}

/// Minimale geldige configuratie voor tests (kanaal #test <-> Discord 42; eigenaar-account "Boss").
#[cfg(test)]
pub fn test_config(extra_general: &str, extra_moderation: &str) -> Config {
    let toml = format!(
        r##"
        [general]
        bot_owner_discord_id = 1
        bot_owner_irc_nick = "BossNick"
        bot_owner_irc_account = "Boss"
        {extra_general}
        [bridge]
        [whatpulse]
        team_name = "t"
        api_url = "https://x"
        [ai]
        base_url = "http://127.0.0.1:9"
        default_model = "m"
        [moderation]
        {extra_moderation}
        [open_meteo]
        [[channels]]
        irc_channel = "#test"
        discord_channel_id = 42
        discord_webhook_url = "https://discord.com/api/webhooks/1"
        "##
    );
    Config::load_from_str(&toml).expect("test config")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Je eigen `config.toml` (staat niet in git) moet met de huidige code laden; overgeslagen als het bestand ontbreekt (CI).
    #[test]
    fn test_local_config_loads_if_present() {
        let path = std::env::var("CONFIG_PATH").unwrap_or_else(|_| "config.toml".to_string());
        if std::path::Path::new(&path).exists() {
            let cfg = Config::load_from_file(&path).unwrap_or_else(|e| panic!("{} laadt niet: {}", path, e));
            assert!(!cfg.channels.is_empty());
        }
    }

    /// Een inline CONFIG_TOML (Compose/YAML `|-`, of `$(cat bestand)`) heeft vaak geen eindregel; een commentaar op de laatste regel moet dan ook laden.
    #[test]
    fn test_config_without_trailing_newline_loads() {
        let text = std::fs::read_to_string("config.example.toml").unwrap();
        let trimmed = text.trim_end_matches(['\r', '\n']);
        assert!(trimmed.rsplit('\n').next().unwrap().contains('#'), "test gaat uit van een commentaar op de laatste regel");
        Config::load_from_str(trimmed).expect("config zonder eindregel moet laden");
    }

    #[test]
    fn test_load_example_configs() {
        let en_cfg = Config::load_from_file("config.example.toml").expect("config.example.toml should be valid");
        assert_eq!(en_cfg.general.language, "en");
        assert_eq!(en_cfg.general.command_prefixes, vec!["!", "."]);

        let nl_cfg = Config::load_from_file("config.example.nl.toml").expect("config.example.nl.toml should be valid");
        assert_eq!(nl_cfg.general.language, "nl");
        assert_eq!(nl_cfg.general.command_prefixes, vec!["!", "."]);

        let de_cfg = Config::load_from_file("config.example.de.toml").expect("config.example.de.toml should be valid");
        assert_eq!(de_cfg.general.language, "de");
        assert_eq!(de_cfg.general.command_prefixes, vec!["!", "."]);
    }

    #[test]
    fn test_owner_and_operator_identity() {
        let g: GeneralConfig = toml::from_str(r##"
        bot_owner_discord_id = 42
        bot_owner_irc_nick = "Boss"
        bot_owner_irc_account = "bossacct"
        operator_irc_accounts = ["helper"]
        operator_discord_ids = [7]
        moderator_irc_accounts = ["mod"]
        moderator_discord_ids = [9]
        "##).unwrap();
        assert!(g.is_moderator("irc", "x", Some("irc-account:mod")));
        assert!(g.is_moderator("irc", "x", Some("irc-account:helper")), "operator is ook moderator");
        assert!(!g.is_operator("irc", "x", Some("irc-account:mod")));
        assert!(g.is_moderator("discord", "x", Some("9")));
        assert!(!g.is_moderator("irc", "mod", None));
        // Nick alleen is niet genoeg zodra een account is ingesteld
        assert!(!g.is_owner("irc", "Boss", None));
        assert!(!g.is_owner("irc", "Boss", Some("irc-account:someoneelse")));
        assert!(g.is_owner("irc", "whatever", Some("irc-account:BossAcct")));
        assert!(g.is_owner("discord", "x", Some("42")));
        assert!(!g.is_owner("discord", "x", Some("43")));
        // Een Discord-ID kan nooit als IRC-account doorgaan
        assert!(!g.is_operator("irc", "x", Some("7")));
        assert!(g.is_operator("irc", "x", Some("irc-account:helper")));
        assert!(g.is_operator("discord", "x", Some("7")));
        assert!(!g.is_operator("irc", "helper", None));
    }

    #[test]
    fn test_channel_language_cascade() {
        let toml_str = r##"
        [general]
        language = "en"
        command_prefixes = ["!", "."]
        bot_owner_discord_id = 0
        bot_owner_irc_nick = "AdminNick"
        http_port = 9090
        pastebin_threshold_lines = 4
        admin_channel_irc = "#bot-logs"

        [bridge]
        loop_prevent_timeout_sec = 10
        lru_cache_capacity = 2000
        sync_presence = true
        sync_edits = true

        [[channels]]
        irc_channel = "#dutch"
        discord_channel_id = 111111111111111111
        discord_webhook_url = "https://discord.com/api/webhooks/1"
        language = "nl"

        [[channels]]
        irc_channel = "#default"
        discord_channel_id = 222222222222222222
        discord_webhook_url = "https://discord.com/api/webhooks/2"

        [whatpulse]
        team_name = "Deapen"
        api_url = "https://whatpulse.org/api/v1"

        [ai]
        base_url = "http://127.0.0.1:1919/v1"
        default_model = "default"

        [moderation]
        irc_flood_delay_ms = 800
        irc_line_max_bytes = 380

        [open_meteo]
        daily_limit = 9500
        "##;

        let cfg: Config = toml::from_str(toml_str).expect("Valid config");
        // IRC channel with explicit language
        assert_eq!(cfg.channel_language("irc", "#dutch"), "nl");
        // Discord channel with explicit language
        assert_eq!(cfg.channel_language("discord", "111111111111111111"), "nl");
        // IRC channel without explicit language -> fallback to general
        assert_eq!(cfg.channel_language("irc", "#default"), "en");
        // Unknown channel -> fallback to general
        assert_eq!(cfg.channel_language("irc", "#unknown"), "en");
    }

    #[test]
    fn test_load_from_str_valid() {
        let toml_str = r##"
        [general]
        language = "nl"
        command_prefixes = ["!"]
        bot_owner_discord_id = 12345
        bot_owner_irc_nick = "Admin"

        [bridge]
        loop_prevent_timeout_sec = 5
        lru_cache_capacity = 100
        sync_presence = false
        sync_edits = false

        [whatpulse]
        team_name = "Test"
        api_url = "https://example.com"

        [ai]
        base_url = "http://localhost:11434/v1"
        default_model = "qwen2.5:7b"

        [moderation]
        irc_flood_delay_ms = 500
        irc_line_max_bytes = 400
        "##;

        let cfg = Config::load_from_str(toml_str).expect("Should parse string successfully");
        assert_eq!(cfg.general.language, "nl");
        assert_eq!(cfg.general.bot_owner_irc_nick, "Admin");
    }

    #[test]
    fn wpnew_api_defaults_and_overrides() {
        let base = test_config("", "");
        assert!(base.wpnew_api.enabled);
        assert_eq!(base.wpnew_api.base_url, "https://www.grandmasg.nl/WPNEW/API");
        assert_eq!(base.wpnew_api.cache_ttl_seconds, 300);
        let cfg: WpnewApiConfig = toml::from_str("base_url = \"https://example.org/api\"
team = \"deapen\"").unwrap();
        assert_eq!(cfg.base_url, "https://example.org/api");
        assert_eq!(cfg.team, "deapen");
        assert!(cfg.enabled && cfg.timeout_seconds == 8);
    }
}
