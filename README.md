# IRCord 🤖⚡

> **High-Performance Hybrid IRC-Discord AI Bot Daemon in Rust**

[![Rust](https://img.shields.io/badge/rust-2021_edition-orange.svg)](https://www.rust-lang.org/)
[![Tokio](https://img.shields.io/badge/async-tokio_1.40-blue.svg)](https://tokio.rs/)
[![Serenity](https://img.shields.io/badge/discord-serenity_0.12-5865F2.svg)](https://github.com/serenity-rs/serenity)
[![SQLite](https://img.shields.io/badge/database-sqlite_fts5-003B57.svg)](https://www.sqlite.org/)
[![FlashML](https://img.shields.io/badge/ai-FlashML_FreeToken-green.svg)](https://github.com/FlashML-org/FreeToken)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-lightgrey.svg)]()

> 🇳🇱 **[Bekijk deze documentatie in het Nederlands (README.nl.md)](README.nl.md)**

---

## 📖 Table of Contents
- [Overview](#-overview)
- [Key Features](#-key-features)
- [Architecture](#-architecture)
- [Available Plugins & Commands](#-available-plugins--commands)
- [Edge-Native AI & RAG](#-edge-native-ai--rag)
- [Quick Start](#-quick-start)
- [Configuration](#-configuration)
- [Project Structure](#-project-structure)
- [Installation & Deployment](#-installation--deployment)
- [License](#-license)

---

## 🚀 Overview

**IRCord** is a modular, type-safe, and resource-efficient daemon written in **Rust**. It bridges classic **IRC networks** (Internet Relay Chat) and modern **Discord servers** in real time.

Drawing inspiration from classic bots such as [CloudBot](https://github.com/TotallyNotRobots/CloudBot) and [IRCPlus](https://github.com/Cjefke/IRCPlus), IRCord pairs rich community features with the power of **local edge AI** through [FlashML FreeToken](https://github.com/FlashML-org/FreeToken).

### Why IRCord?
- 🦀 **Pure Rust:** Maximum reliability, zero garbage-collection pauses, and guaranteed thread safety.
- 🪶 **Minimal Footprint:** Active runtime memory footprint typically under **20 MB RAM**.
- 🛡️ **Panic-Proof Plugins:** Plugins execute within isolated `catch_unwind` boundaries; a failure in one plugin never crashes the daemon.
- 🔒 **Privacy-First AI:** Local LLM inference (such as DeepSeek, Qwen, or Llama) via an OpenAI-compatible endpoint; no sensitive chat logs sent to third-party clouds.
- 🌐 **Multilingual Aliases (i18n):** Native English canonical commands paired with locale aliases (Dutch, German, etc.).

---

## ✨ Key Features

1. **Bidirectional Bridge (IRC ⇄ Discord)**
   - Real-time message synchronization with sub-millisecond dispatching.
   - Discord Webhook dispatching with dynamic nicknames and avatars matching IRC users.
   - Discord native replies formatted cleanly for IRC: `<(Discord) Alice ↳ Bob>: Absolutely, that works!`
   - Anti-ping protection (zero-width spaces inserted into usernames) to prevent unwanted mentions.
   - Bidirectional LRU deduplication cache to eliminate relay loops.
   - Edit and delete sync (`sync_edits`): edited Discord messages are announced on IRC (`✏️ <nick> (bewerkt): …`), deleted ones as `🗑️ nick heeft een bericht verwijderd` (the deleted text is never repeated).
   - IRC presence (`sync_presence`): join, part and quit are posted to Discord (rate-limited against netsplit floods). Discord-to-IRC presence is not possible without privileged gateway intents and is not implemented.
   - Mentions: Discord `<@id>`, `<#channel>` and `<@&role>` become readable names on IRC; on the way back, `@nick` / `nick:` for linked accounts (`!link`) becomes a real Discord mention. Everything else is neutralised: `@everyone`, `@here` and role pings sent from IRC never ping on Discord (`allowed_mentions`).
   - Replies and reactions: `Bob: …` from IRC gets a quote of Bob's last message on Discord (webhooks cannot reply natively); Discord reactions on bridged messages are announced on IRC (`sync_reactions`); stickers and embed titles are shown as `[sticker: …]` / `[embed: …]`.
   - Optional topic sync (`sync_topic`, default off): an IRC `TOPIC` change updates the Discord channel topic and vice versa. Needs the *Manage Channels* permission for the bot; a guard prevents loops.
   - `!img <url>` and `!upload <url>` send an image embed or a file (max. 8 MB, no executables) from IRC to the linked Discord channel.

2. **Multi-Channel & Multi-Server Matrix**
   - Pair an arbitrary number of IRC channels with Discord channels in a single daemon instance.
   - Dynamic configuration validation (`config.toml`).

3. **Modular Plugin System**
   - 40+ built-in native plugins covering community tools, moderation, statistics, media, gaming, and AI.
   - Support for hot-reloadable **[Rhai](https://rhai.rs/) scripts** in `./scripts/` for dynamic custom commands without recompiling.

4. **Local Edge AI & Vision**
   - Direct integration with **FlashML FreeToken** (OpenAI-compatible `/v1/chat/completions` API).
   - RAG (Retrieval-Augmented Generation) powered by **SQLite FTS5** full-text search index.
   - Automated AI Vision Alt-Text generation for Discord images relayed to IRC.

5. **Community Statistics: WhatPulse Integration**
   - Real-time keystroke, mouse click, and team rankings.
   - Powered by the official WhatPulse Web API v1 with automatic key rotation and rate-limit fallback.
   - Profile nickname linking (`!wp link <username>`).

6. **Security & Channel Moderation**
   - IRCv3 SASL authentication (secure authentication before joining `+r` channels). TLS is supported (`IRC_USE_TLS`, default on for port 6697; `IRC_TLS_VERIFY=false` for self-signed servers). A warning is logged when a SASL password would be sent without TLS.
   - Flood guard with configurable delays and line byte limits.
   - Anti-raid: when `raid_threshold_joins_per_sec` users join a channel within one second, the bot sets it `+m` for `raid_mute_duration_sec` seconds (requires channel operator status).
   - Verified owner/operator identity: set `bot_owner_irc_account` and the bot requires the server-confirmed account (IRCv3 `account-tag`), so taking over the owner's nick gives no rights. Extra operators via `operator_irc_accounts` / `operator_discord_ids`.
   - Role model: owner > operator > moderator > user. Moderators (`moderator_irc_accounts` / `moderator_discord_ids`) may use `!kick`, `!ban`, `!kb`, `!voice`, `!devoice`, `!topic`; `!op`/`!deop` and plugin management need an operator.
   - Per-user rate limit on expensive commands (`!ai`, `!tr`, `!http`, `!dns`, `!yt`, `!g`, …): `expensive_commands_per_minute` (default 6, 0 = off); operators are exempt.
   - SSRF protection for every user-supplied URL (`!http`, `!ssl`, `!rss`, `!tldr`, link titles): public-only DNS resolution, per-hop redirect checks and response size limits.
   - Long Discord messages (> `pastebin_threshold_lines`) are truncated for IRC, or uploaded to dpaste.org when `pastebin_enabled = true` (opt-in: the text goes to a third party).
   - Live token and secret leak detection via `SafetyPlugin`.

7. **Observability & Webhooks**
   - Built-in Axum HTTP server on port `9090`.
   - `/health` endpoint for Docker and Kubernetes health probes.
   - `/metrics` endpoint with real uptime, plugin count, error count and (on Linux) resident memory.
   - `/api/errors` diagnostics buffer, protected by `Authorization: Bearer $HTTP_API_TOKEN` (disabled when the token is unset).
   - `/api/github` webhook with mandatory HMAC SHA-256 signature (disabled without `GITHUB_WEBHOOK_SECRET`). Push, pull request, issue and release events are announced in all bridged channels.
   - `http_bind` selects the listen address (use `127.0.0.1` behind a reverse proxy).

---

## 🏛️ Architecture

```text
┌────────────────┐      TLS Socket (Async)     ┌────────────────────────────────────────────────────────┐
│   IRC Server   │ ◄─────────────────────────► │                  Rust Daemon (Tokio)                   │
│ (Libera/Local) │                             │                                                        │
└────────────────┘                             │  ┌──────────────┐         ┌─────────────────────────┐  │
                                               │  │ irc_client   │──mpsc──►│   Bridge Router (LRU)   │  │
┌────────────────┐     Discord Gateway /       │  └──────────────┘         └────────────┬────────────┘  │
│  Discord Guild │ ◄─ Webhooks (Avatars/Nicks) │  ┌──────────────┐                      │               │
└────────────────┘                             │  │ discord_task │◄──────mpsc───────────┤               │
                                               │  └──────────────┘                      ▼               │
┌────────────────┐     HTTP Webhooks           │  ┌──────────────┐         ┌─────────────────────────┐  │
│ GitHub / Feeds │──(HMAC Verified)───────────►│  │ axum_http_srv│──mpsc──►│  Plugin Manager (40+)    │  │
└────────────────┘                             │  └──────────────┘         └────────────┬────────────┘  │
                                               │                                        │               │
                                               │        ┌──────────────┬────────────────┼─────────────┐ │
                                               │        ▼              ▼                ▼             ▼ │
                                               │   [FreeToken AI]  [WhatPulse]     [Presence/AFK]   [..]│
                                               └────────┼──────────────┼────────────────────────────────┘
                                                        │              │ HTTP REST (Cached)
                                                        │              ▼
                                                        │    ┌──────────────────────────────────────────┐
                                                        │    │  WhatPulse API ("Deapen")          │
                                                        │    └──────────────────────────────────────────┘
                                                        ▼
                                               ┌────────────────────────────────────────────────────────┐
                                               │                FlashML FreeToken Engine                │
                                               │        (Local Edge MoE: DeepSeek / Qwen / etc.)        │
                                               └────────────────────────────────────────────────────────┘
```

---

## 🧩 Available Plugins & Commands

All commands accept either an exclamation mark (`!`) or a period (`.`) by default, and command prefixes can be customized in `config.toml` (`command_prefixes = ["!", "."]`):

| Plugin | Canonical & Alias Triggers | Description | Example |
|---|---|---|---|
| **Interactive Help** | `!help`, `!commands`, `!cmd` | Displays the interactive category overview or detailed help for a specific command. | `!help`, `!help weather`, `!help roulette` |
| **Profile & Leaderboards** | `!profiel`, `!profile`, `!userinfo` | Rich profile card: Karma, WhatPulse, Birthday, Discord link, Chat Language, and Messages logged. | `!profile`, `!profile Alice` |
| | `!top [karma\|lines]` | Shows top 5 karma leaders or most active chatters in channel history. | `!top`, `!top lines` |
| **Channel Ops (ChanOp)** | `!kick <nick> [reason]` | Kicks a user from the IRC channel (ChanOps / Owner only). | `!kick TrollUser Please behave` |
| | `!ban <nick\|mask>`, `!kb` | Bans a user via hostmask (`+b`) or performs an instant kickban. | `!ban TrollUser`, `!kb TrollUser Spamming` |
| | `!op`, `!deop` | Grants or revokes channel operator status (`+/-o`). | `!op Alice`, `!deop Alice` |
| | `!voice`, `!devoice` | Grants or revokes voice status (`+/-v`). | `!voice Bob` |
| | `!topic <new topic>` | Directly updates the official IRC channel topic and tracks history. | `!topic Welcome to #DeApen! 🐒` |
| **Classic Minigames** | `!roulette` | Russian roulette with a 6-chamber revolver. *CLICK*... safe! On *BANG!* 💥 you get kicked! | `!roulette` |
| | `!8ball <question>` | Ask advice from the classic Magic 8-Ball. | `!8ball Will we win tonight?` |
| | `!roll [NdM\|d20\|2d6]` | Rolls dice with individual roll breakdown and total sum. | `!roll`, `!roll 2d6`, `!roll d20` |
| | `!roll vs bot [NdM]`, `!dice vs bot` | Duel against the bot: both roll, the highest total wins. | `!roll vs bot`, `!dice vs bot 2d6` |
| | `!flip`, `!coin` | Flips a coin (Heads or Tails). | `!flip` |
| | `!choose <a \| b \| c>` | Randomly selects one choice from multiple options. | `!choose Pizza \| Sushi \| Burgers` |
| **WhatPulse** | `!wp`, `!whatpulse` | Team or user keystrokes and click stats. Link nick with `!wp link`. | `!wp`, `!wp Alice`, `!wp link Alice` |
| | `!wpstats [daily\|weekly\|monthly\|yearly] [team]` | Team totals and top 3 from the free WPNEW stats API (no WhatPulse key needed). Without a period: all-time totals. | `!wpstats`, `!wpstats weekly deapen` |
| | `!wptop [metric] [period] [team]` | Top 5 members by `keys`, `clicks`, `scrolls`, `download`, `upload`, `uptime` or `distance`. | `!wptop`, `!wptop clicks monthly` |
| | `!wpuser <name>` | All-time stats and ranks of one WhatPulse user. | `!wpuser bogy` |
| | `!wpteam [period] [subteam]` | Without arguments: WhatPulse team rank (cached one hour server-side). With a period and/or subteam: its totals and rank among our subteams. | `!wpteam`, `!wpteam weekly deapen` |
| **AI Suite** | `!ai` | Ask a question to the local FreeToken LLM with channel context. | `!ai Explain monads simply.` |
| | `!ai models` | Displays the active model and all available models on the local AI server. | `!ai models` |
| | `!ai model <name>` | **(Admin/Operator only)** Dynamically switch the active AI model without restart. | `!ai model qwen2.5-coder` |
| | `!tldr [url]` | Summarizes recent chat logs or extracts and summarizes a web article in 2 bullets. | `!tldr https://news.ycombinator.com` |
| | `!catchup [count]` | Personal absence briefing summarizing recent discussions, commitments, and mentions. | `!catchup`, `!catchup 50` |
| | `!vibe`, `!sentiment` | Evaluates channel sentiment, mood percentage, and trending topics in 1-2 lines. | `!vibe` |
| | `!roast <nick>` | Generates a witty, playful nerd roast in classic IRC style. | `!roast Bob` |
| | `!rant [topic\|nick]`, `!tirade` | Theatrically exasperated, hilarious nerd rant/tirade about any topic, recent chat conversation, or channel user. | `!rant Bob`, `!rant printers`, `!rant` |
| | `!whatis <term>`, `!def` | Razor-sharp, factual 1-line definition for technical terms or acronyms. | `!whatis BGP`, `!whatis Docker` |
| | `!topic suggest` | AI generates a creative, relevant channel topic suggestion. | `!topic suggest` |
| | `!rephrase`, `!klaartaal` | Rewrites complex, jargon-heavy, or convoluted sentences into simple, clear B1 language. Without args, targets the last message! | `!rephrase`, `!rephrase Bob`, `!rephrase This proposition lacks...` |
| | `!eli5` | Explains a complex statement or sentence like I'm 5 years old (using analogies/metaphors). | `!eli5`, `!eli5 Quantum computing` |
| | `!zakelijk`, `!corporate` | Converts blunt, casual, or frustrated chat messages into polished, professional, diplomatic phrasing. | `!zakelijk Hurry up with this` |
| | `!beknopt`, `!kort` | Strips all fluff and summarizes the essential core takeaway into 1 punchy sentence. | `!beknopt`, `!kort Long explanation...` |
| **Translate** | `!translate`, `!tr`, `!vertaal` | Translates text with DeepL (if `DEEPL_API_KEY` is set), else local AI, else web translation. | `!tr de Good morning!`, `!tr en:nl Hello` |
| | `!chatlang` | Inspect or update the channel's default primary language (`!chatlang nl`, `!chatlang en`). | `!chatlang`, `!chatlang nl` |
| | `!autotr` | Enable or disable real-time autonomous channel chat translation (`!autotr on`, `!autotr off`, `!autotr status`). Detection uses an offline n-gram language detector (`lingua`: NL/EN/DE/FR/ES/IT/PT) and only translates when the detector is confident the message is not in the channel language; with DeepL configured it also asks DeepL for the source language. Short messages, nicks, release codes and near-identical "translations" are ignored. *(Idea by ®Cjefke 2026)* | `!autotr on`, `!autotr off` |
| **Language** | `!lang`, `!taal`, `!setlang` | Set or inspect your personal language preference (`!lang nl`, `!lang en`, `!lang de`, `!lang reset`). Responses & AI prompts automatically adapt. | `!lang nl`, `!lang en`, `!lang` |
| **Weather** | `!weather`, `!weer`, `!wetter`| Comprehensive weather report: condition (emoji), temperature (apparent, min/max), humidity, precipitation (+ % rain chance), wind direction & Beaufort, pressure, and sunrise/sunset (Open-Meteo). Supports default location per user via `!weather set <city>` and clearing via `!weather unset`. | `!weather Amsterdam`, `!weather set Amsterdam`, `!weather`, `!weather quota` |
| **Festive** | `!kerst`, `!kerts`, `!xmas` | Countdown to Christmas Day (Dec 25) & Christmas Eve (Dec 24) with seasonal greetings! | `!kerst`, `!xmas` |
| | `!sint`, `!sinterklaas` | Countdown to Sinterklaas Pakjesavond (Dec 5). | `!sint` |
| | `!nieuwjaar`, `!newyear` | Countdown to New Year's Eve & New Year's Day! | `!nieuwjaar`, `!newyear` |
| | `!countdown` | Overview of upcoming holidays or countdown to custom date (`!countdown dd-mm`). | `!countdown`, `!countdown 25-12` |
| **Time** | `!time`, `!tijd`, `!clock`, `!klok` | Real-time world clock and timezone information for any city or country. | `!time Tokyo`, `!time New York` |
| **Crypto & FX**| `!crypto`, `!coin` | Live cryptocurrency prices in EUR & USD with 24h trends (CoinGecko). | `!crypto btc`, `!crypto eth`, `!crypto sol` |
| | `!currency`, `!valuta`, `!fx` | Real-time fiat exchange rates via European Central Bank (ECB/Frankfurter). | `!currency 100 usd eur`, `!valuta 50 gbp to eur` |
| **Wikipedia** | `!wiki`, `!wkp` | Concise article summaries from Wikipedia (supports language selection). | `!wiki Linux`, `!wiki en Alan Turing` |
| **Urban Dict** | `!ud`, `!urban`, `!slang` | Slang definitions and examples from Urban Dictionary. | `!ud yeet`, `!ud poggers` |
| **Minecraft** | `!mc`, `!minecraft` | Pings a Minecraft Java server for online status, player count, and MOTD. | `!mc play.hypixel.net` |
| **Tell (Memos)**| `!tell`, `!memo`, `!note` | Leave offline memos; automatically delivered when recipient speaks. | `!tell Bob Please review the latest pull request` |
| **YouTube** | `!yt`, `!youtube` | Search videos or inspect links via oEmbed (title, uploader, description). | `!yt lofi hip hop beats` |
| **Google Search** | `!g`, `!google`, `!search` | Web search with title, concise snippet, and link (DuckDuckGo / Google CSE). | `!g rust lang documentation` |
| **Presence** | `!seen`, `!lastonline` | Shows when a user was last active and their last action. | `!seen Alice` |
| | `!online` | Overview of active users across IRC and Discord. | `!online` |
| **AFK** | `!afk` | Toggles AFK status; automatically replies when mentioned. | `!afk Grabbing coffee` |
| **Slap** | `!slap`, `!mep` | Classic IRC trout slap with platform-appropriate formatting. | `!slap Bot` |
| **Quotes** | `!quote`, `!q` | Save and retrieve memorable channel quotes. | `!quote add <text>`, `!quote random` |
| **Karma** | `!karma`, `++`, `--` | Tracks karma scores for subjects and nicknames. | `rust++`, `bugs--`, `!karma rust` |
| | `!karma top` | Top 5 karma ranking (same as `!top`). | `!karma top` |
| **Poll** | `!poll` | Interactive multi-choice channel poll. | `!poll Pizza tonight? \| Yes \| No` |
| **Remind** | `!remind`, `!reminder`, `!remindme` | Sets a timer reminder. | `!remind 10m Check server backup!` |
| **Alias** | `!alias` | Custom channel alias management. | `!alias add docs https://rust-lang.org` |
| **Birthdays** | `!bday`, `!verjaardag`, `!jarig` | Register birthdays (`!bday set DD-MM[-YYYY]`), view upcoming birthdays (`!bday next` or `!jarig`), or check a friend's date (`!jarig nick`). The bot automatically sends morning greetings with age and cake! | `!bday set 24-09`, `!jarig next`, `!jarig Alice` |
| **Admin & Logs**| `!status`, `!ping`, `!stats`, `!uptime` | Reports uptime, active plugins, memory, and database metrics. | `!status`, `!uptime` |
| | `!setmodel <name>` | Operator-only shortcut for `!ai model <name>`. | `!setmodel qwen2.5-coder` |
| | `!errors`, `!errorlog` | Shows recent errors or panics in PM or `#bot-logs`. Use `clear` to reset. | `!errors 5`, `!errors clear` |
| **Identity & Bridge**| `!link`, `!whois` | Link IRC nick and Discord account via 6-digit OTP code. View profiles, linked identities, karma, and birthdays. | `!link @Alice`, `!link verify 123456`, `!whois Alice` |
| | `!bridge stats`, `!top` | Shows total bridge metrics (message count, IRC vs Discord distribution) and top chatters. | `!bridge stats` |
| **Sysadmin & NAS** | `!nas`, `!hw`, `!sysinfo` | Telemetry for Minisforum N5 Pro NAS: OS, CPU load, RAM usage, and Radeon 890M GPU status. | `!nas` |
| | `!dns <domain> [type]` | Fast DNS resolution via trustless DNS-over-HTTPS (DoH). Supports A, AAAA, MX, TXT, CNAME. | `!dns tweakers.net A` |
| | `!ssl <domain>`, `!http <url>`| Validates HTTPS/TLS handshake and HSTS, or probes HTTP latency, status code, and headers (SSRF-protected). | `!ssl tweakers.net`, `!http https://site.com` |
| **RSS Feeds** | `!rss add/list/del/latest`| Subscribes to RSS/Atom feeds (add/del: operators only). Background task polls feeds every 10 minutes and announces up to 3 new articles per feed; `!track` keywords trigger private alerts. | `!rss add https://tweakers.net/feeds/nieuws.xml #general` |
| **Tech & GitHub** | `!gh`, `!github <repo>` | Fetches stars, open issues, description, and latest release from the official GitHub REST API. | `!gh rust-lang/rust` |
| | `!cve`, `!security <id>` | Looks up vulnerability details and CVSS security scores from the official OSV.dev / NIST database. | `!cve CVE-2024-3094` |
| **Sed (Passive)** | `s/old/new/[gi N]` | Sed-style correction: searches the last 50 channel messages for your latest one that matches. Real regex (`\1`, `&`), flags `g`/`i`/`N`, other delimiters (`s#a#b#`), and `nick: s/old/new/` to correct someone else. Output: `✏️ Alice meant: …` | `s/teh/the/`, `PjoT: s/mij/ik/` |
| **Holidays** | `!vakantie [region]`, `!vakanties [year] [region]` | Dutch school holidays from the official Rijksoverheid open data API (free, keyless). Fetched at most once a year and cached in `data/`. | `!vakantie noord`, `!vakanties 2027` |
| **Plugins** | `!plugin list`, `!plugin disable <name>`, `!plugin enable <name>` | Per-channel plugin switch (operators). Stored in the database and shared with the bridged channel; static defaults via `disabled_plugins` per `[[channels]]` entry. `help`, `plugins` and `admin` cannot be disabled. | `!plugin disable urban` |
| **Rain** | `!regen [place]`, `!rain` | Rain forecast for the next ~2 hours in 5-minute steps with a sparkline (Buienradar, free, no key). Without a place it uses your `!weer set` location. Netherlands and surroundings only. | `!regen Utrecht` |
| **Timer** | `!timer <duration> [label]`, `!timer list`, `!timer stop <id\|all>` | Countdown that fires in the channel; `90s`, `10m`, `1h30m`, `2d`; max. 5 active per user. `!remind` accepts the same durations. | `!timer 10m coffee` |
| **Convert** | `!convert <n> <from> <to>` | Length, weight, volume, speed, area, data, time, pressure and temperature (`°C/°F/K`). | `!convert 5 km mi`, `!convert 100 c f` |
| **Pick** | `!pick [question]`, `!wie` | Picks a random person who spoke in the channel in the last hour. | `!pick who does the dishes?` |
| **Lookups** | `!postcode 1012JS [nr]`, `!ipinfo <ip>`, `!domein <name>`, `!define [nl\|en] <word>` | PDOK Locatieserver (Dutch address by postcode), ipwho.is (location/ISP/ASN of a public IP), RDAP (registration/expiry/registrar/nameservers), Wiktionary definitions (en REST, nl wikitext). All free, no key. | `!domein tweakers.net` |
| **Links & fun** | `!qr <text>`, `!short <url>`, `!xkcd [n\|random]`, `!joke`, `!grap [topic]` | QR image link (api.qrserver.com), URL shortener (TinyURL), xkcd, English jokes (JokeAPI, safe mode), Dutch joke from the local AI. Note: `!qr` text and `!short` URLs are sent to those third-party services. | `!xkcd random` |
| **Chat search** | `!chatsearch <words> [van:nick]`, `!chatzoek` | Searches this channel's chat history (SQLite FTS5): newest hits first, with the total count. Bot replies and commands are excluded; only the current channel is searched. Web search stays `!g` / `!zoek`. | `!chatzoek back-up van:henk` |
| **Calc** | `!calc <expression>`, `!bereken` | Safe calculator (own parser, no eval): `+ - * / % ^`, parentheses, `pi`, `e`, `sqrt`, `sin`, `cos`, `tan`, `ln`, `log`, `abs`, `round`, `floor`, `ceil`, `deg`, `rad`. | `!calc (12+3)*4`, `!calc sqrt(2)*pi` |
| **Backup** | `!backup`, `!export [n]` | Owner only: a consistent copy of the database (`VACUUM INTO`, oldest pruned after `backup_keep`) and a text export of the last *n* messages of this channel to `data/exports/`. A daily automatic backup runs when `backup_enabled = true`. | `!backup`, `!export 500` |
| **Media** | `!img <url>`, `!upload <url>` | IRC → Discord: shows an image embed, or uploads a file (max. 8 MB; executables and HTML are refused). | `!img https://example.com/cat.png` |
| **Track** | `!track <word>`, `!track list`, `!untrack <word>` | Private-message alert when a new RSS article contains your keyword (max. 10 per user, IRC only). | `!track rust` |
| **Stats** | `!peak` | Busiest day in the channel (most unique chatters / most messages), derived from the chat log. | `!peak` |
| | `!stats [nick]` | Personal chat statistics with rank per counter: words, chars, lines, modes, joins, parts, quits, nicks, actions, kicks, kicked, topics, smiles, swears. Words, chars, lines and actions are taken over from the chat log once; the rest counts from the moment this version runs. | `!stats`, `!stats Alice` |
| **URL Titler** | *Automatic* | Detects URLs in chat and posts page `<title>` previews. | `https://github.com/...` |
| **Safety** | *Automatic* | Detects and warns when someone accidentally leaks API keys or tokens. | — |
| **Reactions** | *Automatic* | Responds to specific community keywords and greetings. | — |

---

## 🧠 Edge-Native AI & RAG

IRCord eliminates the need for expensive third-party cloud tokens. It is built to communicate with a local instance of **FlashML FreeToken**:
- **OpenAI Compatible:** Standard `/v1/chat/completions` API.
- **RAG via SQLite FTS5:** Full-text search over indexed historical chat logs for context-aware answers.
- **Vision Alt-Text:** Discord images relayed to IRC receive an automated 1-line description.
- **Token Budget Guard:** Configurable hourly token limit (`hourly_token_budget`) preventing infinite loops.

---

## ⚡ Quick Start

### 1. Clone the repository
```bash
git clone https://github.com/your-org/ircord.git
cd ircord
```

### 2. Configure environment and settings
```bash
cp .env.example .env
cp config.toml config.toml
```

Edit `.env` with your credentials:
- `DISCORD_BOT_TOKEN`: Discord Bot Token.
- `IRC_SERVER` & `IRC_NICK`: Desired IRC network and nickname.

Map your channels in `config.toml`:
```toml
[[channels]]
irc_channel = "#mychannel"
discord_channel_id = 123456789012345678
discord_webhook_url = "https://discord.com/api/webhooks/..."
```

### 3. Launch with Docker Compose (Server of Choice) 🐳
Choose your desired AI backend in `.env`:
- `COMPOSE_PROFILES=ollama` (Recommended: installs Ollama with GPU acceleration and automatically pulls your model, e.g. `qwen2.5:7b`).
- `COMPOSE_PROFILES=freetoken` (Builds and runs FlashML FreeToken).
- `COMPOSE_PROFILES=standalone` (Runs only the IRCord bot for an external AI server on host/LAN).

Launch with a single command:
```bash
docker compose up -d --build
```

View live logs and model download progress:
```bash
docker compose ps
docker compose logs -f ircord
docker compose logs -f ircord-ollama-init
```

---

## ⚙️ Configuration

`config.toml` manages all daemon runtime parameters (example templates provided in `config.example.toml`, `config.example.nl.toml`, and `config.example.de.toml`):

```toml
[general]
language = "en" # Default language: "en", "nl", "de", "fr", "es", "zh"
command_prefixes = ["!", "."] # Recognized command prefixes in chat (e.g. !weer, .weather)
bot_owner_discord_id = 0
bot_owner_irc_nick = "YourNick"
bot_owner_irc_account = "" # NickServ/SASL account; when set, the owner is recognised by verified account, not by nick
operator_irc_accounts = []
operator_discord_ids = []
moderator_irc_accounts = []
moderator_discord_ids = []
http_port = 9090
http_bind = "0.0.0.0" # "127.0.0.1" behind a reverse proxy
pastebin_threshold_lines = 4
pastebin_enabled = false # true = upload long Discord messages to dpaste.org (third party!)
backup_enabled = true # daily SQLite backup
backup_keep = 7
backup_dir = "data/backups"
admin_channel_irc = "#bot-logs"
admin_channel_discord_id = 0 # Optional: Discord channel ID for #bot-logs

[bridge]
loop_prevent_timeout_sec = 10
lru_cache_capacity = 2000
sync_presence = true
sync_edits = true
sync_reactions = true
sync_topic = false # IRC topic <-> Discord channel topic (needs Manage Channels)

[[channels]]
irc_channel = "#general"
discord_channel_id = 123456789012345678
discord_webhook_url = "https://discord.com/api/webhooks/..."
# Optional channel-specific language: overrides [general].language for this channel
# language = "en"
# disabled_plugins = ["urban", "minecraft"] # plugins switched off in this channel

[whatpulse]
team_name = "Deapen"
api_url = "https://whatpulse.org/api/v1" # See https://whatpulse.org/help/api/web/intro
poll_interval_seconds = 180
cache_ttl_seconds = 300

[wpnew_api]                     # free public stats API, no key; falls back to the direct WhatPulse API if unreachable
enabled = true
base_url = "https://www.grandmasg.nl/WPNEW/API" # or WPNEW_API_URL in .env; IRCord needs HTTPS access to it
team = ""                       # default subteam tag ("" = from team_name, "-" = everyone)
cache_ttl_seconds = 300
timeout_seconds = 8

[ai]
base_url = "http://127.0.0.1:1919/v1"
default_model = "default"
max_tokens = 300
temperature = 0.7
sliding_window_size = 8
hourly_token_budget = 50000

[moderation]
irc_flood_delay_ms = 800
irc_line_max_bytes = 380
raid_threshold_joins_per_sec = 5
raid_mute_duration_sec = 60
expensive_commands_per_minute = 6 # per user; 0 = unlimited
```

> **Reserved settings (not active yet):** `loop_prevent_timeout_sec` and `sliding_window_size` (plus the `[whatpulse]` keys `api_url` and `poll_interval_seconds`) are accepted by the config parser but no feature reads them yet.

---

## 📂 Project Structure

```text
IRCord/
├── migrations/                # SQLite database migrations (schema & FTS5)
│   └── 20260908_init.sql
├── scripts/                   # Hot-reloadable Rhai scripts for community commands
│   ├── hello.rhai             # Multilingual greeting script (English/Dutch/German)
│   └── hallo.rhai             # Dutch-focused greeting script
├── src/
│   ├── ai/                    # FreeToken client, RAG searcher & Vision helpers
│   ├── bridge/                # Bridge router, normalizer & deduplication cache
│   ├── config.rs              # TOML configuration parser & validator
│   ├── discord/               # Serenity Gateway handler & Webhook dispatcher
│   ├── irc/                   # IRC client task, SASL handler & flood guard
│   ├── plugins/               # 40+ modular plugins (WhatPulse, AI, Moderation, etc.)
│   ├── utils/                 # Lifecycle, error logger & formatting helpers
│   ├── web/                   # Axum HTTP server (/health, /metrics, /api/errors)
│   └── main.rs                # Daemon startup sequence & dispatch loops
├── docs/
│   ├── DESIGN_SPEC.md         # Original architectural specification and design plan (English)
│   └── DESIGN_SPEC.nl.md      # Original architectural specification and design plan (Dutch)
├── .env.example               # Example environment variables (English)
├── .env.nl.example            # Example environment variables (Dutch)
├── Cargo.toml                 # Rust dependencies & package metadata
├── config.toml                # Application configuration
├── Dockerfile                 # Multi-stage Alpine container for minimal footprint
├── Dockerfile.freetoken       # FlashML FreeToken AI inference container
├── docker-compose.yml         # Full stack orchestration
├── INSTALL.md                 # Installation and deployment guide (English)
├── INSTALL.nl.md              # Installation and deployment guide (Dutch)
├── README.nl.md               # Complete Dutch documentation
└── README.md                  # Main documentation (English)
```

---

## 📚 Installation & Deployment

For a comprehensive guide covering Discord Developer Portal setup, SASL account configuration, bare-metal installation, and systemd services, refer to:

👉 **[INSTALL.md](INSTALL.md)** *(Dutch version: [INSTALL.nl.md](INSTALL.nl.md))*

---

## 💡 Credits & Special Thanks

* **Real-time Autonomous Chat Translation (`!autotr`)**: Conceived and proposed by **®Cjefke 2026**!

---

## 📄 License

Distributed under the **MIT** or **Apache 2.0** license. See source files for details.
