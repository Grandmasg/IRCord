use super::{CommandEvent, Plugin, PluginContext};
use crate::bridge::{StatEvent, StatKind};
use crate::utils::wpnew::{fit_line, fmt_num};
use async_trait::async_trait;
use regex::Regex;
use sqlx::{Row, SqlitePool};
use std::sync::OnceLock;

/// Columns of `user_stats` in display order (also the only names ever formatted into SQL).
const COLUMNS: [(&str, &str); 14] = [
    ("words", "Words"),
    ("chars", "Chars"),
    ("lines", "Lines"),
    ("modes", "Modes"),
    ("joins", "Joins"),
    ("parts", "Parts"),
    ("quits", "Quits"),
    ("nicks", "Nicks"),
    ("actions", "Actions"),
    ("kicks", "Kicks"),
    ("kicked", "Kicked"),
    ("topics", "Topics"),
    ("smiles", "Smiles"),
    ("swears", "Swears"),
];

/// Word stems (nl/en); a word counts as a swear when it starts with one of these.
const SWEAR_STEMS: &[&str] = &[
    "kut", "kanker", "klote", "klootzak", "lul", "tering", "godver", "gvd", "tyfus", "pleuris", "hoer", "eikel", "mongool", "debiel",
    "shit", "fuck", "fck", "bitch", "asshole", "bastard", "cunt", "dick", "piss", "damn",
];

fn smile_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:[:;=][-'o^]?[)\]DPp}]|\bxD\b|<3|[\x{1F600}-\x{1F60F}\x{1F642}\x{1F643}\x{1F970}\x{263A}])").unwrap())
}

/// Counts for one chat message.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MessageCounts {
    pub words: i64,
    pub chars: i64,
    pub is_action: bool,
    pub smiles: i64,
    pub swears: i64,
}

pub fn count_message(content: &str) -> MessageCounts {
    let (text, is_action) = match content.trim().strip_prefix("\x01ACTION") {
        Some(rest) => (rest.trim_end_matches('\x01').trim(), true),
        None => (content.trim(), false),
    };
    let swears = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .filter(|w| {
            let lw = w.to_lowercase();
            SWEAR_STEMS.iter().any(|s| lw.starts_with(s))
        })
        .count() as i64;
    MessageCounts {
        words: text.split_whitespace().count() as i64,
        chars: text.chars().count() as i64,
        is_action,
        smiles: smile_regex().find_iter(text).count() as i64,
        swears,
    }
}

/// Bots (including ourselves) do not take part in the statistics.
fn is_bot(nick: &str) -> bool {
    nick.eq_ignore_ascii_case("IRCord") || nick.eq_ignore_ascii_case("Monkeybot")
}

/// Called for every chat message (commands included) from the central dispatch loop.
pub async fn record_message(db: &SqlitePool, nick: &str, content: &str) {
    if is_bot(nick) || content.trim().is_empty() {
        return;
    }
    let c = count_message(content);
    let res = sqlx::query(
        "INSERT INTO user_stats (nick, display, words, chars, lines, actions, smiles, swears) VALUES (?, ?, ?, ?, 1, ?, ?, ?) \
         ON CONFLICT(nick) DO UPDATE SET display = excluded.display, words = words + excluded.words, chars = chars + excluded.chars, \
         lines = lines + 1, actions = actions + excluded.actions, smiles = smiles + excluded.smiles, swears = swears + excluded.swears",
    )
    .bind(nick.to_lowercase())
    .bind(nick)
    .bind(c.words)
    .bind(c.chars)
    .bind(c.is_action as i64)
    .bind(c.smiles)
    .bind(c.swears)
    .execute(db)
    .await;
    if let Err(e) = res {
        tracing::warn!("Fout bij bijwerken van user_stats: {}", e);
    }
}

pub async fn record_event(db: &SqlitePool, ev: &StatEvent) {
    let col = match ev.kind {
        StatKind::Join => "joins",
        StatKind::Part => "parts",
        StatKind::Quit => "quits",
        StatKind::Nick => "nicks",
        StatKind::Kick => "kicks",
        StatKind::Kicked => "kicked",
        StatKind::Mode => "modes",
        StatKind::Topic => "topics",
    };
    // `col` comes from the fixed list above, never from IRC input.
    let sql = format!(
        "INSERT INTO user_stats (nick, display, {col}) VALUES (?, ?, 1) ON CONFLICT(nick) DO UPDATE SET {col} = {col} + 1"
    );
    if let Err(e) = sqlx::query(&sql).bind(ev.nick.to_lowercase()).bind(&ev.nick).execute(db).await {
        tracing::warn!("Fout bij bijwerken van user_stats ({col}): {}", e);
    }
}

fn ordinal(n: i64, lang: &str) -> String {
    if lang != "en" {
        return format!("#{n}");
    }
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// `[Stats] ● Nick: x ● Words: 1,234 (2nd) ● ...`; `None` when the nick has no statistics.
pub async fn stats_line(db: &SqlitePool, nick: &str, lang: &str) -> Result<Option<String>, sqlx::Error> {
    let mut select = String::from("SELECT u.display");
    for (col, _) in COLUMNS {
        select.push_str(&format!(", u.{col}, (SELECT COUNT(*) FROM user_stats o WHERE o.{col} > u.{col}) + 1 AS r_{col}"));
    }
    select.push_str(" FROM user_stats u WHERE u.nick = ?");
    let Some(row) = sqlx::query(&select).bind(nick.to_lowercase()).fetch_optional(db).await? else {
        return Ok(None);
    };
    let display: String = row.try_get("display")?;
    let mut line = format!("[Stats] ● Nick: {}", crate::utils::wpnew::clean_text(&display, 32));
    for (col, label) in COLUMNS {
        let v: i64 = row.try_get(col)?;
        let rank: i64 = row.try_get(format!("r_{col}").as_str())?;
        if v > 0 {
            line.push_str(&format!(" ● {label}: {} ({})", fmt_num(v as f64, lang), ordinal(rank, lang)));
        } else {
            line.push_str(&format!(" ● {label}: 0"));
        }
    }
    Ok(Some(line))
}

/// `!peak`: busiest days of the channel; `!stats [nick]`: personal chat statistics.
pub struct StatsPlugin;

#[async_trait]
impl Plugin for StatsPlugin {
    fn name(&self) -> &'static str { "stats" }
    fn triggers(&self) -> &[&'static str] { &["peak", "drukte", "stats"] }
    fn help(&self) -> &'static str {
        "!stats [nick] - Chatstatistieken (woorden, regels, joins, kicks, ...) met rang | !peak - Drukste dag in dit kanaal"
    }

    async fn on_command(&self, ctx: &PluginContext, cmd: &CommandEvent) -> Result<Option<String>, Box<dyn std::error::Error + Send + Sync>> {
        if cmd.trigger == "stats" {
            let target = cmd.args.split_whitespace().next().unwrap_or(&cmd.author);
            return Ok(Some(match stats_line(&ctx.db, target, ctx.locale.language()).await? {
                Some(line) => fit_line(&line, ctx.config.moderation.irc_line_max_bytes),
                None => format!("[Stats] Geen statistieken voor {}.", crate::utils::wpnew::clean_text(target, 32)),
            }));
        }

        let by_users = sqlx::query(
            "SELECT substr(timestamp, 1, 10) AS day, COUNT(DISTINCT lower(author)) AS users, COUNT(*) AS msgs \
             FROM chat_history WHERE channel = ? GROUP BY day ORDER BY users DESC, msgs DESC LIMIT 1",
        )
        .bind(&cmd.channel)
        .fetch_optional(&ctx.db)
        .await?;

        let Some(row) = by_users else {
            return Ok(Some("📈 [Peak] Nog geen chatgeschiedenis voor dit kanaal.".into()));
        };
        let day: String = row.try_get("day").unwrap_or_default();
        let users: i64 = row.try_get("users").unwrap_or(0);
        let msgs: i64 = row.try_get("msgs").unwrap_or(0);

        let by_msgs = sqlx::query(
            "SELECT substr(timestamp, 1, 10) AS day, COUNT(*) AS msgs \
             FROM chat_history WHERE channel = ? GROUP BY day ORDER BY msgs DESC LIMIT 1",
        )
        .bind(&cmd.channel)
        .fetch_optional(&ctx.db)
        .await?;

        let mut out = format!("📈 [Peak] Meeste unieke chatters: \x02{}\x02 op {} ({} berichten)", users, day, msgs);
        if let Some(r) = by_msgs {
            let d: String = r.try_get("day").unwrap_or_default();
            let n: i64 = r.try_get("msgs").unwrap_or(0);
            out.push_str(&format!(" | Meeste berichten: \x02{}\x02 op {}", n, d));
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn db() -> SqlitePool {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    #[test]
    fn counts_words_actions_smiles_and_swears() {
        let c = count_message("wat een kutweer :) en weer :D");
        assert_eq!((c.words, c.smiles, c.swears, c.is_action), (7, 2, 1, false));
        let a = count_message("\x01ACTION trekt een shitgezicht\x01");
        assert!(a.is_action);
        assert_eq!((a.words, a.swears), (3, 1));
        assert_eq!(count_message("gewoon een zin zonder iets").swears, 0);
        assert_eq!(count_message("geen smile: 10:30 uur").smiles, 0);
    }

    #[test]
    fn ordinals_are_english_only_in_english() {
        assert_eq!(ordinal(1, "en"), "1st");
        assert_eq!(ordinal(2, "en"), "2nd");
        assert_eq!(ordinal(3, "en"), "3rd");
        assert_eq!(ordinal(11, "en"), "11th");
        assert_eq!(ordinal(22, "en"), "22nd");
        assert_eq!(ordinal(2, "nl"), "#2");
    }

    #[tokio::test]
    async fn messages_and_events_are_counted_and_ranked() {
        let pool = db().await;
        for _ in 0..3 {
            record_message(&pool, "Cjefke", "hallo allemaal :)").await;
        }
        record_message(&pool, "Cjefke", "\x01ACTION zwaait\x01").await;
        record_message(&pool, "Henk", "hoi").await;
        record_message(&pool, "IRCord", "bot praat niet mee").await;
        record_event(&pool, &StatEvent { nick: "cjefke".into(), kind: StatKind::Kick }).await;
        record_event(&pool, &StatEvent { nick: "Henk".into(), kind: StatKind::Kicked }).await;

        let line = stats_line(&pool, "CJEFKE", "en").await.unwrap().unwrap();
        assert!(line.starts_with("[Stats] ● Nick: Cjefke"), "{line}");
        assert!(line.contains("Lines: 4 (1st)") && line.contains("Words: 10 (1st)"), "{line}");
        assert!(line.contains("Actions: 1 (1st)") && line.contains("Kicks: 1 (1st)") && line.contains("Smiles: 3 (1st)"), "{line}");
        assert!(line.contains("Kicked: 0") && line.contains("Joins: 0"), "{line}");
        let henk = stats_line(&pool, "henk", "en").await.unwrap().unwrap();
        assert!(henk.contains("Lines: 1 (2nd)") && henk.contains("Kicked: 1 (1st)"), "{henk}");
        assert!(stats_line(&pool, "IRCord", "en").await.unwrap().is_none());
        assert!(stats_line(&pool, "nobody", "en").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn existing_chat_history_is_taken_over_by_the_migration() {
        // Migrations run on an empty log here, so replay the backfill statement on seeded data.
        let pool = db().await;
        for (a, m) in [("Cjefke", "een twee drie"), ("cjefke", "\x01ACTION lacht\x01"), ("IRCord", "negeer mij")] {
            sqlx::query("INSERT INTO chat_history (channel, author, platform, message, timestamp) VALUES ('#c', ?, 'irc', ?, '2026-10-17')")
                .bind(a)
                .bind(m)
                .execute(&pool)
                .await
                .unwrap();
        }
        let sql = include_str!("../../migrations/20261017_user_stats.sql");
        let backfill = &sql[sql.find("INSERT OR IGNORE").unwrap()..];
        sqlx::query(backfill).execute(&pool).await.unwrap();
        let line = stats_line(&pool, "cjefke", "en").await.unwrap().unwrap();
        assert!(line.contains("Lines: 2") && line.contains("Words: 4") && line.contains("Actions: 1"), "{line}");
        assert!(stats_line(&pool, "ircord", "en").await.unwrap().is_none());
    }
}
