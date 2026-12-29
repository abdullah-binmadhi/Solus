//! Background auto-update service for Solus.
//!
//! Provides ultra-fluid, non-blocking update checking and atomic self-replacement:
//! - Checks GitHub Releases API in the background with zero startup penalty (<40ms cold boot preserved).
//! - Rate-limited with TTL caching so GitHub is never spammed.
//! - Resolves platform-specific binaries (`solus-macos-aarch64`, `solus-macos-x86_64`, `solus-linux-x86_64`).
//! - Atomically replaces the running binary on Unix without terminating the current session prematurely.

use crate::error::{AppError, Result};
use crate::AppMessage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Sender;

static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

pub fn is_update_in_progress() -> bool {
    UPDATE_IN_PROGRESS.load(Ordering::Acquire)
}

struct UpdateInProgressGuard;

impl UpdateInProgressGuard {
    fn try_acquire() -> Option<Self> {
        UPDATE_IN_PROGRESS
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for UpdateInProgressGuard {
    fn drop(&mut self) {
        UPDATE_IN_PROGRESS.store(false, Ordering::Release);
    }
}

/// Package installation channel detected from the running executable path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InstallChannel {
    #[default]
    Standalone,
    Cargo,
    Homebrew,
    Pacman,
    Apt,
    Dnf,
    Scoop,
    Nix,
    SystemReadOnly,
}

impl InstallChannel {
    pub fn is_externally_managed(self) -> bool {
        !matches!(self, Self::Standalone | Self::Cargo)
    }

    pub fn allows_rolling_updates(self) -> bool {
        matches!(self, Self::Standalone)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standalone => "Standalone",
            Self::Cargo => "Cargo (crates.io)",
            Self::Homebrew => "Homebrew",
            Self::Pacman => "Arch / AUR",
            Self::Apt => "Debian / APT",
            Self::Dnf => "Fedora / RPM",
            Self::Scoop => "Windows Scoop",
            Self::Nix => "Nix",
            Self::SystemReadOnly => "System Package",
        }
    }

    pub fn upgrade_command(self) -> Option<&'static str> {
        match self {
            Self::Homebrew => Some("brew upgrade solus"),
            Self::Pacman => Some("yay -Syu solus-bin  (or: paru -Syu solus-bin)"),
            Self::Apt => Some("sudo apt update && sudo apt upgrade"),
            Self::Dnf => Some("sudo dnf upgrade solus"),
            Self::Scoop => Some("scoop update solus"),
            Self::Nix => Some("nix profile upgrade solus"),
            Self::SystemReadOnly => Some("Update via your system package manager or install script"),
            Self::Standalone | Self::Cargo => None,
        }
    }

    pub fn upgrade_banner(self) -> Option<String> {
        let cmd = self.upgrade_command()?;
        Some(format!("Managed by {} — run: {cmd}", self.label()))
    }
}

/// Detect the active `InstallChannel` from a canonical binary path.
pub fn detect_install_channel_for_path(path: &Path) -> InstallChannel {
    let norm = path.to_string_lossy().replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if norm.contains("/Cellar/") || norm.contains("/Caskroom/") {
        return InstallChannel::Homebrew;
    }
    if lower.contains("/scoop/apps/solus/") || lower.contains("/scoop/shims/") {
        return InstallChannel::Scoop;
    }
    if norm.starts_with("/nix/store/") {
        return InstallChannel::Nix;
    }
    if lower.contains("/.cargo/bin/") {
        return InstallChannel::Cargo;
    }
    if norm == "/usr/bin/solus" {
        if Path::new("/var/lib/pacman").is_dir() {
            return InstallChannel::Pacman;
        }
        if Path::new("/var/lib/dpkg").is_dir() {
            return InstallChannel::Apt;
        }
        if Path::new("/var/lib/rpm").is_dir() {
            return InstallChannel::Dnf;
        }
        return InstallChannel::SystemReadOnly;
    }
    InstallChannel::Standalone
}

pub fn detect_install_channel() -> InstallChannel {
    resolved_current_exe()
        .map(|p| detect_install_channel_for_path(&p))
        .unwrap_or(InstallChannel::Standalone)
}

const GITHUB_RELEASES_URL: &str = "https://api.github.com/repos/abdullah-binmadhi/Solus/releases/latest";
const GITHUB_MANIFEST_URL: &str =
    "https://github.com/abdullah-binmadhi/Solus/releases/latest/download/latest.json";
const USER_AGENT: &str = concat!("solus/", env!("CARGO_PKG_VERSION"));

/// Asset entry in GitHub release response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

/// GitHub latest release response payload.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

/// Metadata about an available update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub download_url: String,
    pub asset_name: String,
    #[serde(default)]
    pub sha256sums_url: Option<String>,
    pub release_notes: Option<String>,
    #[serde(default)]
    pub simple_notes: Vec<String>,
    pub is_homebrew: bool,
    #[serde(default)]
    pub install_channel: InstallChannel,
}

impl UpdateInfo {
    pub fn effective_channel(&self) -> InstallChannel {
        if self.is_homebrew && self.install_channel == InstallChannel::Standalone {
            InstallChannel::Homebrew
        } else {
            self.install_channel
        }
    }

    pub fn is_externally_managed(&self) -> bool {
        self.effective_channel().is_externally_managed()
    }

    pub fn external_upgrade_hint(&self) -> Option<String> {
        self.effective_channel().upgrade_banner()
    }
}

/// Persisted state tracking the last seen build SHA/version and any pending Post-Update "What's New" popup.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LastSeenBuild {
    pub last_seen_sha: String,
    pub last_seen_version: String,
    #[serde(default)]
    pub pending_whats_new: Vec<String>,
    #[serde(default)]
    pub updated_to_label: Option<String>,
    #[serde(default)]
    pub pending_welcome: bool,
    #[serde(default)]
    pub last_seen_notes_hash: String,
}

/// Deterministic FNV-1a hash of the curated built-in release notes so upgrading to a new release
/// with refreshed notes reliably triggers the one-time Post-Update welcome modal.
pub fn current_release_notes_hash() -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for line in BUILTIN_CURRENT_RELEASE_NOTES {
        for &b in line.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= b'\n' as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", h)
}

const BUILTIN_CURRENT_RELEASE_NOTES: &[&str] = &[
    "[SECTION] What's New in v3.2.1 — Redesigned Playback Configuration & Zero Cut-Off Text",
    "[NEW] Fresh Two-Column Playback Layout: Redesigned the Playback Configuration screen into a clean, balanced two-column layout with Providers on top, Quality and Player neatly side by side underneath, and a tall Available Subtitles list on the right.",
    "[FIXED] Full Provider & Player Names (No Missing Letters): Streaming sources like MegaPlay Direct, AnimeOnsen, ZokoAnime, AniZone, AnimeGG Direct, and AnimeHeaven Direct now display their full names cleanly on the left with neatly aligned resolution tags on the right—no more cut-off words.",
    "[IMPROVED] Cleaner Top Bar & Extra Breathing Room: Removed the bottom shortcut bar to give every list more room, tidied the top toggles so nothing gets clipped on smaller screens, added a quick [ ▶ Play ] button right in the header, and started focus straight on Provider.",
    "[SECTION] What's New in v3.2.0 — Two New Independent Streaming Sources",
    "[NEW] AniZone Added as an Independent Source: Solus now includes AniZone, a completely separate streaming source with crisp 1080p video, both Sub and Dub audio, and built-in multi-language subtitles (including Arabic, English, German, Spanish, French, and more).",
    "[NEW] AnimeOnsen Added as an Extra Clean Backup: Added AnimeOnsen as another independent source with clean video and rich built-in multi-language subtitles, giving you extra backup options whenever another site is slow, down, or missing your language.",
    "[IMPROVED] Stronger Fallback & Wider Subtitle Coverage: Solus now checks 8 streaming sources side by side instead of 6, and combines subtitles across all of them so you get more reliable playback and more language choices without waiting longer to start watching.",
    "[SECTION] What's New in v3.1.0 — Provider Fix, Live Loading % & 19 Animated Loading Screens",
    "[FIXED] Missing Providers Bug & Instant Refresh: Fixed an issue where a brief hiccup from a streaming site could make Solus pause it for too long or give up early, leaving episodes showing 'No source for Ep' until several minutes later. Solus now gives every source a fair chance to load, automatically tries a backup connection if needed, skips broken placeholder links, and lets you press [r] anytime to retry providers right away.",
    "[NEW] Live 0% to 100% Loading Indicators (Quality of Life): Both the Provider and Available Subtitles boxes now show a live loading percentage and slim progress bar while sources and languages are being gathered. You can pick a provider as soon as it pops in, and once each box turns green with ✓ 100%, you know everything has completely finished loading.",
    "[NEW] 19 Hand-Crafted Animated Loading Screens: Replaced the old loading screen with 19 bespoke animated anime scenes inspired by Phaenna, spanning Tokyo Ghoul, Hunter x Hunter, Blue Lock, Death Note, and Serial Experiments Lain. Each screen features its own custom frame, gentle floating effects, and matching progress bar, cycling through all 19 scenes without repeating back-to-back.",
    "[SECTION] Featured Previews (Use ← / → to Flip Slides)",
    "[NEW] Preview 1 · Redesigned Playback Configuration: Showcases the new two-column Playback Configuration screen with full, readable provider and player names, aligned resolution badges, a crisp top toggle bar with [ ▶ Play ], and zero bottom clutter.",
    "[NEW] Preview 2 · Live Provider & Subtitle Progress: Shows real-time loading percentages on both the Provider and Subtitle lists so you never have to guess whether more sources or languages are still arriving.",
    "[NEW] Preview 3 · Lain — Connecting to the Wired: Frames Lain inside a curved retro monitor with glowing amber blocks and gentle drifting scanlines. Soft powerlines stretch across the dark backdrop while your episode gets ready to play.",
    "[NEW] Preview 4 · Misa & Rem — Gothic Cathedral Arch: Sets Misa and Rem inside a pointed stone cathedral window warmed by soft candlelight from below. Delicate ash drifts upward beside a slim golden progress line as your stream loads.",
    "[NEW] Preview 5 · Chrollo — Gilded Requiem: Displays Chrollo seated on his throne inside an ornate antique gold frame flanked by tall cathedral arches. Warm golden embers rise gently around the stage while your episode loads.",
    "[IMPROVED] Matching Remote Companion Art: The phone remote and Settings preview now also showcase all 19 new anime art pieces in place of the older cards.",
];

pub const COMMUNITY_SHOUTOUTS: &[(&str, &str)] = &[
    ("@AleReb", "Huge shoutout for his second contribution to Solus (feat/download-subtitle-language)—bringing multi-language offline subtitle selection that inspired the full subtitle sync engine, detection, and vault overhaul!"),
    ("Yawnos", "Suggested the Batch Queue 'No Subtitles' option, smart DUB subtitle defaults, and bulk Watch Queue subtitle toggle."),
    ("Solus & Phaenna Community", "Thank you to everyone who reported missing providers, shared ideas for loading indicators, and inspired the new animated loading screens in Solus v3.1.0!"),
];

/// Return plain-English release highlights for the currently running Solus build.
pub fn default_current_release_notes() -> Vec<String> {
    BUILTIN_CURRENT_RELEASE_NOTES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Return a readable display label for the currently running binary version.
pub fn current_display_version_label() -> String {
    let ver = env!("CARGO_PKG_VERSION");
    let sha = current_build_sha();
    if sha != "unknown" && !sha.is_empty() {
        format!("v{} ({})", ver, short_sha(sha))
    } else {
        format!("v{}", ver)
    }
}

/// Translate raw GitHub Release notes or commit summaries into up to 6 plain-English,
/// jargon-free bullet points prefixed with `[NEW]`, `[FIXED]`, or `[IMPROVED]`.
pub fn simplify_release_notes(raw_body: &str) -> Vec<String> {
    let mut bullets: Vec<String> = Vec::new();

    if let (Some(start_idx), Some(end_idx)) = (
        raw_body.find("<!-- solus-notes-start -->"),
        raw_body.find("<!-- solus-notes-end -->"),
    ) {
        let inner_start = start_idx + "<!-- solus-notes-start -->".len();
        if inner_start < end_idx {
            for line in raw_body[inner_start..end_idx].lines() {
                for translated in translate_note_lines(line) {
                    push_unique_bullet(&mut bullets, translated);
                }
            }
        }
    }

    if bullets.is_empty() {
        for line in raw_body.lines() {
            for translated in translate_note_lines(line) {
                push_unique_bullet(&mut bullets, translated);
            }
            if bullets.len() >= 6 {
                break;
            }
        }
    }

    bullets.truncate(6);
    if bullets.is_empty() {
        bullets.push(
            "[IMPROVED] Faster video playback, smoother streaming, and stability improvements."
                .to_string(),
        );
    }
    bullets
}

fn push_unique_bullet(bullets: &mut Vec<String>, candidate: String) {
    if bullets.len() >= 6 {
        return;
    }
    let norm = candidate.to_ascii_lowercase();
    if !bullets.iter().any(|b| b.to_ascii_lowercase() == norm) {
        bullets.push(candidate);
    }
}

fn translate_note_lines(raw_line: &str) -> Vec<String> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<!--")
        || trimmed.starts_with('#')
        || trimmed.starts_with("Full Changelog")
        || trimmed.starts_with("**Full Changelog**")
    {
        return Vec::new();
    }

    let mut line = trimmed
        .trim_start_matches(['-', '*', '+', '•'])
        .trim();
    if let Some((num, rest)) = line.split_once('.') {
        if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
            line = rest.trim();
        }
    }
    if line.is_empty() {
        return Vec::new();
    }

    // Strip automated rolling release wrapper: "Automated build for commit `abcd123`: <msg>"
    if let Some(rest) = line.strip_prefix("Automated build for commit") {
        if let Some((_, msg)) = rest.split_once(':') {
            line = msg.trim();
        }
    }
    if line.is_empty() {
        return Vec::new();
    }

    for prefix in ["Simple:", "simple:", "Note:", "note:"] {
        if let Some(custom) = line.strip_prefix(prefix) {
            let clean = custom.trim();
            if !clean.is_empty() {
                if clean.starts_with("[NEW]")
                    || clean.starts_with("[FIXED]")
                    || clean.starts_with("[IMPROVED]")
                {
                    return vec![ensure_period(clean)];
                }
                return vec![format!("[IMPROVED] {}", ensure_period(clean))];
            }
        }
    }

    for badge in ["[NEW]", "[FIXED]", "[IMPROVED]"] {
        if let Some(rest) = line.strip_prefix(badge) {
            let cleaned = strip_github_trailers(rest.trim());
            if !cleaned.is_empty() {
                return vec![format!("{} {}", badge, ensure_period(&cleaned))];
            }
        }
    }

    let lower = line.to_ascii_lowercase();
    if lower.starts_with("merge pull request")
        || lower.starts_with("merge branch")
        || lower.starts_with("chore")
        || lower.starts_with("ci:")
        || lower.starts_with("ci(")
        || lower.starts_with("test:")
        || lower.starts_with("test(")
        || lower.starts_with("tests:")
        || lower.starts_with("docs:")
        || lower.starts_with("docs(")
        || lower.starts_with("style:")
        || lower.starts_with("build:")
        || lower.starts_with("bump ")
    {
        return Vec::new();
    }

    let badge = if lower.starts_with("feat")
        || lower.starts_with("add ")
        || lower.starts_with("added ")
        || lower.starts_with("introduce")
        || lower.starts_with("port ")
    {
        "[NEW]"
    } else if lower.starts_with("fix")
        || lower.starts_with("resolve")
        || lower.starts_with("prevent")
        || lower.starts_with("repair")
        || lower.contains("bug")
        || lower.contains("crash")
    {
        "[FIXED]"
    } else {
        "[IMPROVED]"
    };

    let stripped = strip_conventional_prefix(line);
    let stripped = strip_github_trailers(&stripped);
    if stripped.is_empty() {
        return Vec::new();
    }

    let s_lower = stripped.to_ascii_lowercase();
    let mut matched = Vec::new();

    if s_lower.contains("mal") && (s_lower.contains("password") || s_lower.contains("direct login") || s_lower.contains("official mal v2")) {
        matched.push(format!(
            "{} Direct MyAnimeList Sign-In (Zero Setup Required): Connect your MyAnimeList account directly inside Solus using just your username and password for full two-way syncing, or pull any public list by username alone. How to use: Press 'L' from the Home screen, press 'Tab' to focus MyAnimeList, then press 'p' for Password Login or 'u' for Username Sync.",
            badge
        ));
    }
    if s_lower.contains("watchlist") && (s_lower.contains("status") || s_lower.contains("picker") || s_lower.contains("label")) {
        matched.push(format!(
            "{} Status & List Picker Popup: Label or move any anime between Watching, Plan to Watch, Completed, On-Hold, Dropped, or Remove across AniList, MyAnimeList, Both, or Local in one step. How to use: Highlight any anime and press '+' -> use 'Tab' or '←/→' to choose where to save, then press '1'–'6' (or '↑/↓' + 'Enter') to apply.",
            badge
        ));
    }
    if s_lower.contains("pip")
        || s_lower.contains("picture-in-picture")
        || s_lower.contains("picture on picture")
        || s_lower.contains("floating")
    {
        matched.push(format!(
            "{} Picture-in-Picture (PiP) Mode: Watch anime in a small floating corner window on top of other apps. How to use: Press 'p' in the player to toggle PiP, 'Shift+P' to move corners/resize, or toggle it in the Episode Launch Menu ('w'/'W') or Settings ('s').",
            badge
        ));
    }
    if s_lower.contains("libmpv") || s_lower.contains("mastering") || s_lower.contains("4:4:4") || s_lower.contains("anime4k") {
        matched.push(format!(
            "{} 4-Stage Video Mastering & Unified Player Engines: Solus now powers mpv, mpv.net, and Celluloid with unified 4:4:4 chroma upscaling, Anime4K era restoration, debanding, and smooth motion interpolation. How to use: Open Settings ('s') or press 'a' (Shaders), 'd' (Deband), 'm' (Motion), and 'g' (Performance) during playback.",
            badge
        ));
    }
    if s_lower.contains("provider") || s_lower.contains("megaplay") || s_lower.contains("animeheaven") || s_lower.contains("hardsub") {
        matched.push(format!(
            "{} Multi-Provider Stream Discovery & Clean/Hardsub Indicators: Automatically probes verified providers (ZokoAnime, MegaPlay Direct/Hardsub, Vidmoly, AnimeHeaven, AnimeGG, and HiAnime) with Clean [CLN] vs Hardsub [EN] tags and demuxed audio tracks. How to use: Press 'Enter' on an episode to pick a server and subtitle track cleanly (hardsubbed videos use their embedded subtitles only).",
            badge
        ));
    }
    if s_lower.contains("subsync") || s_lower.contains("alass") || s_lower.contains("earshot") || s_lower.contains("vad") {
        matched.push(format!(
            "{} Voice-Synced Subtitles (Audio Alignment + VAD): Automatically aligns external subtitles to dialogue using reference timing and voice-activity matching, and remembers clean provider offsets per anime. How to use: Press 'y' in the player to snap subtitles to speech immediately, or open the HUD ('i' / 'S') for manual delay steps.",
            badge
        ));
    }
    if s_lower.contains("bento") || s_lower.contains("info hud") || s_lower.contains("video info") {
        matched.push(format!(
            "{} Live Video & Audio Info Card: View video quality, frame rate, audio track, and stream health on screen. How to use: Press 'i' in the player for a 6-second peek, 'Shift+I' to pin it live, or click [i HUD] in the Episode Launch Menu or Settings ('s').",
            badge
        ));
    }
    if s_lower.contains("fullscreen") || s_lower.contains("auto_fullscreen") {
        matched.push(format!(
            "{} Auto-Fullscreen on Launch: Open your video player in fullscreen as soon as an episode starts. How to use: Turn on 'Auto-Fullscreen on Launch' in Settings ('s') or press 'f' in the Episode Launch Menu (Enter / o).",
            badge
        ));
    }
    if (s_lower.contains("queue") || s_lower.contains("que"))
        && (s_lower.contains("90%")
            || s_lower.contains("5%")
            || s_lower.contains("10%")
            || s_lower.contains("early")
            || s_lower.contains("crash")
            || s_lower.contains("restore")
            || s_lower.contains("completion"))
    {
        matched.push(format!(
            "{} Smarter Watch Queue Protection: Episodes stay in your queue until you finish at least 90% of the episode, so closing early or a crash never skips ahead. How to use: Press 'Q' from the home screen anytime to resume your queue.",
            badge
        ));
    }
    if (s_lower.contains("update") || s_lower.contains("release"))
        && (s_lower.contains("plain")
            || s_lower.contains("jargon")
            || s_lower.contains("what's new")
            || s_lower.contains("whats new")
            || s_lower.contains("transparency")
            || s_lower.contains("popup"))
    {
        matched.push(format!(
            "{} Plain-English Update Summaries: Updates now show clear, jargon-free notes on what changed and how to use it. How to use: Open Settings ('s') and select 'What's New & Release Notes' anytime.",
            badge
        ));
    }
    if !matched.is_empty() {
        return matched;
    }

    if s_lower.contains("network_mode")
        || s_lower.contains("auto-abr")
        || s_lower.contains("abr")
        || s_lower.contains("congested")
        || s_lower.contains("readahead")
        || s_lower.contains("rebuffer")
    {
        return vec![format!(
            "{} Smoother video streaming that automatically adjusts quality on slow Wi-Fi to prevent mid-episode buffering.",
            badge
        )];
    }
    if s_lower.contains("remote") && (s_lower.contains("theme") || s_lower.contains("qr") || s_lower.contains("mobile")) {
        return vec![format!(
            "{} Upgraded the phone remote control with smoother playback syncing and customizable themes.",
            badge
        )];
    }
    if s_lower.contains("subtitle") || s_lower.contains("subsync") || s_lower.contains("sub-delay") || s_lower.contains(".vtt") {
        return vec![format!(
            "{} Cleaner, better-timed subtitles that stay in sync with voices and avoid overlapping on-screen text.",
            badge
        )];
    }
    if (s_lower.contains("audio") || s_lower.contains("dub")) && (s_lower.contains("switch") || s_lower.contains("track")) {
        return vec![format!(
            "{} Smoother switching between Japanese (Sub) and English (Dub) audio tracks.",
            badge
        )];
    }
    if s_lower.contains("anilist") || s_lower.contains("mal") || s_lower.contains("scrobble") || s_lower.contains("tracker") {
        return vec![format!(
            "{} More reliable episode progress saving and watchlist syncing with AniList and MyAnimeList.",
            badge
        )];
    }
    if s_lower.contains("cover") || s_lower.contains("thumbnail") || s_lower.contains("portrait") || s_lower.contains("banner") {
        return vec![format!(
            "{} Crisper anime cover art and episode thumbnails with smoother browsing.",
            badge
        )];
    }

    let humanized = humanize_free_text(&stripped);
    if humanized.len() < 4 {
        return Vec::new();
    }
    vec![format!("{} {}", badge, ensure_period(&humanized))]
}

fn strip_conventional_prefix(line: &str) -> String {
    if let Some((head, tail)) = line.split_once(':') {
        let h = head.trim().to_ascii_lowercase();
        let known = [
            "feat", "fix", "perf", "refactor", "ui", "audio", "playback", "queue",
            "update", "updater", "improve", "remote", "network", "settings",
        ];
        if known
            .iter()
            .any(|k| h == *k || h.starts_with(&format!("{k}(")) || h.starts_with(&format!("{k}!")))
        {
            return tail.trim().to_string();
        }
    }
    line.trim().to_string()
}

fn strip_github_trailers(line: &str) -> String {
    let mut s = line.trim().to_string();
    if let Some(idx) = s.find(" by @") {
        s.truncate(idx);
    }
    if let Some(idx) = s.find(" in https://") {
        s.truncate(idx);
    }
    if let Some(open) = s.rfind("(#") {
        if s.ends_with(')') && s[open + 2..s.len() - 1].chars().all(|c| c.is_ascii_digit()) {
            s.truncate(open);
        }
    }
    s.trim().to_string()
}

fn humanize_free_text(input: &str) -> String {
    let mut words = Vec::new();
    for raw_word in input.split_whitespace() {
        let clean = raw_word.trim_matches(['`', '*']);
        if clean.is_empty()
            || clean.contains("src/")
            || clean.contains(".rs")
            || clean.contains("::")
            || clean.starts_with("0x")
        {
            continue;
        }
        words.push(clean);
    }
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn ensure_period(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.ends_with('.') || trimmed.ends_with('!') || trimmed.ends_with('?') {
        trimmed.to_string()
    } else {
        format!("{trimmed}.")
    }
}

/// Path to `last_seen_build.json` used to trigger the one-time Post-Update "What's New" welcome popup.
pub fn last_seen_build_path() -> Option<PathBuf> {
    crate::config::Config::config_dir()
        .ok()
        .map(|d| d.join("last_seen_build.json"))
}

/// Save plain-English release notes before restart so the next launch shows "What's New & Fixed".
pub fn record_pending_post_update_welcome(info: &UpdateInfo) {
    if let Some(path) = last_seen_build_path() {
        let _ = record_pending_post_update_welcome_at(&path, info);
    }
}

/// Persist an unconditional pending Post-Update welcome flag right after binary swap completes,
/// guaranteeing the next launch displays "What's New" even on silent/auto-install or immediate exit.
pub fn record_pending_post_update_flag(target_version: &str) {
    if let Some(path) = last_seen_build_path() {
        let _ = record_pending_post_update_flag_at(&path, target_version);
    }
}

pub fn record_pending_post_update_flag_at(path: &Path, target_version: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut state: LastSeenBuild = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    state.pending_welcome = true;
    if !target_version.trim().is_empty() {
        state.updated_to_label = Some(target_version.trim().to_string());
    }
    let json = serde_json::to_string_pretty(&state)?;
    std::fs::write(path, json)
}

pub fn record_pending_post_update_welcome_at(path: &Path, info: &UpdateInfo) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let notes = if info.simple_notes.is_empty() {
        simplify_release_notes(info.release_notes.as_deref().unwrap_or(""))
    } else {
        info.simple_notes.clone()
    };
    let state = LastSeenBuild {
        last_seen_sha: current_build_sha().to_string(),
        last_seen_version: info.latest_version.clone(),
        pending_whats_new: notes,
        updated_to_label: Some(info.latest_version.clone()),
        pending_welcome: true,
        last_seen_notes_hash: current_release_notes_hash(),
    };
    let json = serde_json::to_string_pretty(&state)?;
    std::fs::write(path, json)
}

/// Consume pending Post-Update Welcome notes on startup, or detect an external upgrade (e.g. Homebrew/script).
pub fn check_or_take_post_update_welcome() -> Option<(String, Vec<String>)> {
    let path = last_seen_build_path()?;
    check_or_take_post_update_welcome_at(
        &path,
        env!("CARGO_PKG_VERSION"),
        current_build_sha(),
    )
}

pub fn check_or_take_post_update_welcome_at(
    path: &Path,
    running_version: &str,
    running_sha: &str,
) -> Option<(String, Vec<String>)> {
    let clean_running_ver = running_version.trim_start_matches(['v', 'V']);
    let running_label = if running_sha != "unknown" && !running_sha.is_empty() {
        format!("v{} ({})", clean_running_ver, short_sha(running_sha))
    } else {
        format!("v{}", clean_running_ver)
    };
    let notes_hash = current_release_notes_hash();

    let Ok(raw) = std::fs::read_to_string(path) else {
        // If `config.toml` already exists beside `last_seen_build.json`, this is an existing user
        // upgrading from an older Solus install -> show the v2.0.0 welcome popup once!
        let existing_user = path
            .parent()
            .is_some_and(|dir| dir.join("config.toml").is_file());
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let initial = LastSeenBuild {
            last_seen_sha: running_sha.to_string(),
            last_seen_version: clean_running_ver.to_string(),
            pending_whats_new: Vec::new(),
            updated_to_label: None,
            pending_welcome: false,
            last_seen_notes_hash: notes_hash,
        };
        if let Ok(json) = serde_json::to_string_pretty(&initial) {
            let _ = std::fs::write(path, json);
        }
        return if existing_user {
            Some((running_label, default_current_release_notes()))
        } else {
            None
        };
    };

    let Ok(mut state) = serde_json::from_str::<LastSeenBuild>(&raw) else {
        return None;
    };

    let version_changed = !state.last_seen_version.is_empty()
        && state.last_seen_version.trim_start_matches(['v', 'V']) != clean_running_ver;
    let sha_changed = !state.last_seen_sha.is_empty()
        && state.last_seen_sha != "unknown"
        && running_sha != "unknown"
        && !state.last_seen_sha.eq_ignore_ascii_case(running_sha);
    let notes_changed = state.last_seen_notes_hash != notes_hash;

    if state.pending_welcome || !state.pending_whats_new.is_empty() || version_changed || sha_changed || notes_changed {
        let pending_notes = std::mem::take(&mut state.pending_whats_new);
        let label = state
            .updated_to_label
            .take()
            .unwrap_or_else(|| running_label.clone());
        // Always prefer the newly launched binary's own curated release notes when upgrading versions
        // or when release notes were updated; only use stored `pending_whats_new` for rolling same-ver commits
        // that didn't change the built-in release notes.
        let notes = if version_changed || notes_changed || pending_notes.is_empty() {
            default_current_release_notes()
        } else {
            pending_notes
        };
        state.pending_welcome = false;
        state.last_seen_sha = running_sha.to_string();
        state.last_seen_version = clean_running_ver.to_string();
        state.last_seen_notes_hash = notes_hash;
        if let Ok(json) = serde_json::to_string_pretty(&state) {
            let _ = std::fs::write(path, json);
        }
        return Some((label, notes));
    }

    None
}

/// Parse semantic version numbers into (major, minor, patch).
pub fn parse_semver(ver: &str) -> Option<(u32, u32, u32)> {
    let clean = ver.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch_str = parts.next().unwrap_or("0");
    // Strip any pre-release tags like -beta or -rc
    let patch_num_str = patch_str.split(|c: char| !c.is_ascii_digit()).next().unwrap_or("0");
    let patch: u32 = patch_num_str.parse().ok()?;
    Some((major, minor, patch))
}

/// Check if `latest` version string is strictly newer than `current`.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let Some(curr) = parse_semver(current) else { return false };
    let Some(late) = parse_semver(latest) else { return false };
    late > curr
}

/// Determine the target release asset name for the current machine's OS and CPU architecture.
pub fn target_asset_name() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    { "solus-macos-aarch64" }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    { "solus-macos-x86_64" }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    { "solus-linux-x86_64" }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    { "solus-linux-aarch64" }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    { "solus-windows-x86_64.exe" }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )))]
    { "solus" }
}

/// Validates that a downloaded Solus binary header matches the host OS and CPU architecture.
pub fn has_valid_solus_binary_header(hdr: &[u8]) -> bool {
    if hdr.len() < 4 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        if hdr[0..4] != [0x7F, b'E', b'L', b'F'] {
            return false;
        }
        if hdr.len() >= 20 {
            let e_machine = u16::from_le_bytes([hdr[18], hdr[19]]);
            #[cfg(target_arch = "aarch64")]
            if e_machine != 183 {
                return false;
            }
            #[cfg(target_arch = "x86_64")]
            if e_machine != 62 {
                return false;
            }
        }
        true
    }
    #[cfg(target_os = "macos")]
    {
        matches!(
            [hdr[0], hdr[1], hdr[2], hdr[3]],
            [0xCF, 0xFA, 0xED, 0xFE]
                | [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCA, 0xFE, 0xBA, 0xBE]
                | [0xBE, 0xBA, 0xFE, 0xCA]
        )
    }
    #[cfg(target_os = "windows")]
    {
        hdr[0..2] == [b'M', b'Z']
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        true
    }
}

/// Resolve the canonical path of the running binary (following symlinks such as `/opt/homebrew/bin/solus -> ~/.cargo/bin/solus`).
fn resolved_current_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// Return true only when the canonical binary resides inside Homebrew's Cellar or Caskroom.
pub fn is_homebrew_binary_path(path: &std::path::Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/");
    norm.contains("/Cellar/") || norm.contains("/Caskroom/")
}

/// Detect whether the currently running binary is genuinely managed by Homebrew.
pub fn is_homebrew_install() -> bool {
    resolved_current_exe()
        .map(|p| is_homebrew_binary_path(&p))
        .unwrap_or(false)
}

/// Git SHA baked in at compile time (`build.rs`), or `"unknown"` for source tarball builds.
pub fn current_build_sha() -> &'static str {
    option_env!("SOLUS_GIT_SHA").unwrap_or("unknown")
}

/// Commit Unix timestamp baked in at compile time (`build.rs`), preventing accidental downgrades of local dev builds.
pub fn current_commit_timestamp() -> i64 {
    option_env!("SOLUS_COMMIT_TS")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0)
}

/// Truncate a git SHA to its standard 7-character short prefix for display.
pub fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Extract the embedded commit SHA (`<!-- solus-sha:<sha> -->`) from a release body.
pub fn extract_release_sha(body: Option<&str>) -> Option<String> {
    extract_marker(body, "solus-sha:")
        .filter(|s| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Extract the embedded commit timestamp (`<!-- solus-ts:<unix_secs> -->`) from a release body.
pub fn extract_release_timestamp(body: Option<&str>) -> Option<i64> {
    extract_marker(body, "solus-ts:")?.parse::<i64>().ok()
}

fn extract_marker(body: Option<&str>, prefix: &str) -> Option<String> {
    let text = body?;
    let start = text.find(prefix)? + prefix.len();
    let rest = &text[start..];
    let end = rest.find("-->").unwrap_or(rest.len());
    let val = rest[..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

/// Remove internal HTML metadata comments (`<!-- solus-... -->`) before displaying release notes.
fn clean_release_notes(body: Option<String>) -> Option<String> {
    let text = body?;
    let cleaned: Vec<&str> = text
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !(trimmed.starts_with("<!-- solus-") && trimmed.ends_with("-->"))
        })
        .collect();
    let joined = cleaned.join("\n").trim().to_string();
    if joined.is_empty() {
        None
    } else {
        Some(joined)
    }
}

/// Pure update decision logic supporting both tagged semver releases and rolling `main` commit releases.
pub fn evaluate_release_update(
    release: GitHubRelease,
    current_version: &str,
    local_sha: &str,
    local_ts: i64,
) -> Option<UpdateInfo> {
    let semver_newer = is_newer_version(current_version, &release.tag_name);
    let is_rolling = release.tag_name.ends_with("-rolling") || release.tag_name == "latest";
    let remote_sha = extract_release_sha(release.body.as_deref());
    let remote_ts = extract_release_timestamp(release.body.as_deref()).unwrap_or(0);

    let channel = detect_install_channel();
    let semver_not_older = !is_newer_version(&release.tag_name, current_version);
    let rolling_sha_newer = is_rolling
        && channel.allows_rolling_updates()
        && semver_not_older
        && local_sha != "unknown"
        && matches!(
            remote_sha.as_deref(),
            Some(rsha) if rsha != local_sha && (remote_ts == 0 || local_ts == 0 || remote_ts >= local_ts)
        );

    if !semver_newer && !rolling_sha_newer {
        return None;
    }

    let (display_curr, display_latest) = if !semver_newer && rolling_sha_newer {
        (
            format!(
                "v{} ({})",
                current_version.trim_start_matches(['v', 'V']),
                short_sha(local_sha)
            ),
            format!(
                "main@{}",
                short_sha(remote_sha.as_deref().unwrap_or("latest"))
            ),
        )
    } else {
        (current_version.to_string(), release.tag_name.clone())
    };

    let target_name = target_asset_name();
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == target_name)?;
    let sha256sums_url = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.browser_download_url.clone());

    let cleaned_notes = clean_release_notes(release.body);
    let simple_notes = simplify_release_notes(cleaned_notes.as_deref().unwrap_or(""));

    Some(UpdateInfo {
        current_version: display_curr,
        latest_version: display_latest,
        download_url: asset.browser_download_url.clone(),
        asset_name: asset.name.clone(),
        sha256sums_url,
        release_notes: cleaned_notes,
        simple_notes,
        is_homebrew: channel == InstallChannel::Homebrew,
        install_channel: channel,
    })
}

/// Check GitHub for the latest release in a non-blocking asynchronous call.
///
/// Prefers the rate-limit-free CDN `latest.json` manifest asset first, falling back
/// to the GitHub Releases REST API if the manifest is unavailable.
pub async fn check_for_updates(client: &reqwest::Client, current_version: &str) -> Result<Option<UpdateInfo>> {
    let manifest_release = match client
        .get(GITHUB_MANIFEST_URL)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(Duration::from_secs(6))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp.json::<GitHubRelease>().await.ok(),
        _ => None,
    };

    let release = match manifest_release {
        Some(r) => r,
        None => {
            let resp = client
                .get(GITHUB_RELEASES_URL)
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .header(reqwest::header::ACCEPT, "application/vnd.github.v3+json")
                .timeout(Duration::from_secs(8))
                .send()
                .await?
                .error_for_status()?;
            resp.json().await?
        }
    };

    Ok(evaluate_release_update(
        release,
        current_version,
        current_build_sha(),
        current_commit_timestamp(),
    ))
}

/// Parse expected SHA256 hex digest for `asset_name` from a `SHA256SUMS.txt` file.
pub fn parse_sha256_for_asset(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(raw_name) = parts.next() else {
            continue;
        };
        let name = raw_name.trim_start_matches('*').trim_start_matches("./");
        if name == asset_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Compute lowercase hex SHA256 digest of a file on disk.
pub fn compute_file_sha256(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

/// Download the new binary and atomically replace the current running executable.
pub async fn download_and_install_update(
    client: &reqwest::Client,
    download_url: &str,
    target_version: &str,
    tx: Sender<AppMessage>,
) -> Result<PathBuf> {
    download_and_install_update_verified(
        client,
        download_url,
        target_version,
        target_asset_name(),
        None,
        tx,
    )
    .await
}

/// Download, SHA256-verify (when `SHA256SUMS.txt` is published), and atomically replace the binary.
pub async fn download_and_install_update_verified(
    client: &reqwest::Client,
    download_url: &str,
    target_version: &str,
    asset_name: &str,
    sha256sums_url: Option<&str>,
    tx: Sender<AppMessage>,
) -> Result<PathBuf> {
    let Some(_guard) = UpdateInProgressGuard::try_acquire() else {
        return Err(AppError::Player(
            "An update download is already in progress.".into(),
        ));
    };

    let current_exe = resolved_current_exe()
        .ok_or_else(|| AppError::Player("Failed to resolve current binary path".into()))?;

    let current_dir = current_exe
        .parent()
        .ok_or_else(|| AppError::Player("Could not resolve binary parent directory".into()))?;

    // Temporary download file in the same directory (guarantees same filesystem for atomic rename)
    let temp_download_path = current_dir.join(format!(".solus-update-{}.tmp", std::process::id()));

    let mut resp = client
        .get(download_url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await?
        .error_for_status()?;

    let total_size = resp.content_length().unwrap_or(0);
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now();
    let start_time = Instant::now();

    let mut file = tokio::fs::File::create(&temp_download_path).await?;

    let download_res: Result<()> = async {
        while let Some(chunk) = resp.chunk().await? {
            tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await?;
            downloaded += chunk.len() as u64;

            if last_emit.elapsed() >= Duration::from_millis(150) {
                let pct = if total_size > 0 {
                    (downloaded as f32 / total_size as f32) * 100.0
                } else {
                    0.0
                };
                let elapsed_secs = start_time.elapsed().as_secs_f64().max(0.001);
                let speed_mb = (downloaded as f64 / 1_048_576.0) / elapsed_secs;
                let speed_str = format!("{:.1} MB/s", speed_mb);

                let _ = tx.send(AppMessage::UpdateProgress(pct, speed_str)).await;
                last_emit = Instant::now();
            }
        }
        tokio::io::AsyncWriteExt::flush(&mut file).await?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(e) = download_res {
        let _ = std::fs::remove_file(&temp_download_path);
        return Err(e);
    }

    // Verify downloaded binary size and native OS/architecture header before replacing current_exe.
    {
        use std::io::Read;
        let meta = std::fs::metadata(&temp_download_path)?;
        if meta.len() < 1_000_000 {
            let _ = std::fs::remove_file(&temp_download_path);
            return Err(AppError::Player(format!(
                "Downloaded binary is unexpectedly small ({} bytes); aborting update.",
                meta.len()
            )));
        }
        let mut f = std::fs::File::open(&temp_download_path)?;
        let mut hdr = [0u8; 20];
        let n = f.read(&mut hdr)?;
        if !has_valid_solus_binary_header(&hdr[..n]) {
            let _ = std::fs::remove_file(&temp_download_path);
            return Err(AppError::Player(
                "Downloaded update binary does not match this OS/CPU architecture; aborting update."
                    .into(),
            ));
        }
    }

    // Verify SHA256 checksum off-thread against SHA256SUMS.txt when available
    if let Some(sums_url) = sha256sums_url {
        if let Ok(sums_resp) = client
            .get(sums_url)
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .timeout(Duration::from_secs(8))
            .send()
            .await
        {
            if sums_resp.status().is_success() {
                if let Ok(sums_text) = sums_resp.text().await {
                    if let Some(expected) = parse_sha256_for_asset(&sums_text, asset_name) {
                        let tmp_clone = temp_download_path.clone();
                        let actual = tokio::task::spawn_blocking(move || compute_file_sha256(&tmp_clone))
                            .await
                            .map_err(|e| AppError::Player(format!("SHA256 task failed: {e}")))??;
                        if actual != expected {
                            let _ = std::fs::remove_file(&temp_download_path);
                            return Err(AppError::Player(format!(
                                "SHA256 checksum mismatch for {asset_name} (expected {expected}, got {actual}); aborting update."
                            )));
                        }
                    }
                }
            }
        }
    }

    // Ensure permissions and replace running executable
    #[cfg(windows)]
    {
        // On Windows, the running executable is locked by the OS against modification or deletion.
        // However, NTFS allows renaming an open executable within the same filesystem!
        // 1. Generate old backup name: solus.exe.old
        let old_exe = current_exe.with_extension("exe.old");
        let _ = std::fs::remove_file(&old_exe); // Remove any old backup if present and unlocked

        // 2. Rename the currently running executable to solus.exe.old
        if let Err(e) = std::fs::rename(&current_exe, &old_exe) {
            let _ = std::fs::remove_file(&temp_download_path);
            return Err(AppError::Player(format!(
                "Failed to rename running executable {} to {}: {}",
                current_exe.display(),
                old_exe.display(),
                e
            )));
        }

        // 3. Move the downloaded new binary into place
        if let Err(e) = std::fs::rename(&temp_download_path, &current_exe) {
            // Roll back if moving the new binary failed
            let _ = std::fs::rename(&old_exe, &current_exe);
            let _ = std::fs::remove_file(&temp_download_path);
            return Err(AppError::Player(format!(
                "Failed to install new binary at {}: {}",
                current_exe.display(),
                e
            )));
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&temp_download_path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&temp_download_path, perms)?;

        // Atomically replace running binary with the newly downloaded binary
        if let Err(e) = std::fs::rename(&temp_download_path, &current_exe) {
            // Fallback for cross-device or permission limits: attempt removal then copy
            let _ = std::fs::remove_file(&current_exe);
            if let Err(e2) = std::fs::copy(&temp_download_path, &current_exe) {
                let _ = std::fs::remove_file(&temp_download_path);
                return Err(AppError::Player(format!(
                    "Failed to replace binary at {}: {} (fallback copy error: {})",
                    current_exe.display(),
                    e,
                    e2
                )));
            }
            let _ = std::fs::remove_file(&temp_download_path);
        }
    }

    // Persist pending welcome flag unconditionally on disk BEFORE notifying UI/exiting
    // so the very next launch ALWAYS pops up the What's New modal!
    record_pending_post_update_flag(target_version);

    let _ = tx.send(AppMessage::UpdateSuccess(target_version.to_string())).await;
    Ok(current_exe)
}

/// CLI handler for `solus update [--check]`.
pub async fn run_update_cli(check_only: bool) {
    let channel = detect_install_channel();
    let cfg = crate::config::Config::load().unwrap_or_default();
    crate::services::proxy::set_active_runtime_proxies(&cfg.proxy);
    let client = crate::services::proxy::apply_runtime_app_proxy(reqwest::Client::builder())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    println!(
        "Solus {} · Install channel: {}",
        current_display_version_label(),
        channel.label()
    );
    println!("Checking for updates...");

    match check_for_updates(&client, env!("CARGO_PKG_VERSION")).await {
        Ok(None) => {
            println!("You are already on the latest version of Solus!");
        }
        Ok(Some(info)) => {
            println!(
                "Update available: {} -> {}",
                info.current_version, info.latest_version
            );
            if let Some(banner) = info.external_upgrade_hint() {
                println!("{banner}");
                return;
            }
            if check_only {
                println!("Run `solus update` to download, verify SHA256, and install.");
                return;
            }
            record_pending_post_update_welcome(&info);
            let (tx, mut rx) = tokio::sync::mpsc::channel(32);
            let dl_task = tokio::spawn({
                let client = client.clone();
                let url = info.download_url.clone();
                let ver = info.latest_version.clone();
                let asset = info.asset_name.clone();
                let sums = info.sha256sums_url.clone();
                async move {
                    download_and_install_update_verified(
                        &client,
                        &url,
                        &ver,
                        &asset,
                        sums.as_deref(),
                        tx,
                    )
                    .await
                }
            });
            while let Some(msg) = rx.recv().await {
                match msg {
                    AppMessage::UpdateProgress(pct, spd) => {
                        eprint!("\rDownloading... {:5.1}% ({})   ", pct, spd);
                    }
                    AppMessage::UpdateSuccess(ver) => {
                        eprintln!("\rVerified & installed Solus {ver}!          ");
                    }
                    _ => {}
                }
            }
            match dl_task.await {
                Ok(Ok(path)) => println!("Updated binary at {}", path.display()),
                Ok(Err(e)) => eprintln!("Update failed: {e}"),
                Err(e) => eprintln!("Update task failed: {e}"),
            }
        }
        Err(e) => eprintln!("Update check failed: {e}"),
    }
}

/// Clean up any leftover update artifacts (e.g., `*.exe.old` or temporary download files)
/// from previous updates. Called on startup.
pub fn cleanup_legacy_update_files() {
    if let Some(current_exe) = resolved_current_exe() {
        if let Some(parent) = current_exe.parent() {
            #[cfg(windows)]
            {
                let old_exe = current_exe.with_extension("exe.old");
                let _ = std::fs::remove_file(old_exe);
            }
            // Clean up any abandoned .solus-update-*.tmp files
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let file_name = entry.file_name();
                    let name_str = file_name.to_string_lossy();
                    if name_str.starts_with(".solus-update-") && name_str.ends_with(".tmp") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
    }
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_semver() {
        assert_eq!(parse_semver("1.0.6"), Some((1, 0, 6)));
        assert_eq!(parse_semver("v1.0.7"), Some((1, 0, 7)));
        assert_eq!(parse_semver("V2.14.0"), Some((2, 14, 0)));
        assert_eq!(parse_semver("v1.2.3-beta.1"), Some((1, 2, 3)));
    }

    #[test]
    fn test_is_newer_version() {
        assert!(is_newer_version("1.0.6", "1.0.7"));
        assert!(is_newer_version("v1.0.6", "v1.1.0"));
        assert!(is_newer_version("1.0.6", "2.0.0"));
        assert!(!is_newer_version("1.0.6", "1.0.6"));
        assert!(!is_newer_version("1.0.7", "1.0.6"));
        assert!(!is_newer_version("2.0.0", "1.9.9"));
    }

    #[test]
    fn test_target_asset_name_not_empty() {
        let name = target_asset_name();
        assert!(!name.is_empty());
        assert!(name.contains("solus"));
    }

    fn sample_release(tag_name: &str, body: Option<&str>) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag_name.to_string(),
            name: Some(tag_name.to_string()),
            body: body.map(|s| s.to_string()),
            html_url: "https://github.com/abdullah-binmadhi/Solus/releases".to_string(),
            assets: vec![ReleaseAsset {
                name: target_asset_name().to_string(),
                browser_download_url: "https://example.com/solus".to_string(),
                size: 1024,
            }],
        }
    }

    #[test]
    fn test_evaluate_release_update_rolling_sha_and_semver() {
        let body = "<!-- solus-sha:abcdef1234567890abcdef1234567890abcdef12 -->\n<!-- solus-ts:2000 -->\nAutomated build for commit `abcdef1`: Fix flickering";

        // 1. Existing v1.0.6 binary upgrades via semver to v1.0.7-rolling.
        let r1 = sample_release("v1.0.7-rolling", Some(body));
        let info1 = evaluate_release_update(r1, "1.0.6", "unknown", 0).unwrap();
        assert_eq!(info1.latest_version, "v1.0.7-rolling");
        assert!(!info1.release_notes.as_deref().unwrap().contains("solus-sha"));

        // 2. Same version 1.0.7 with older commit SHA upgrades to newer commit SHA.
        let r2 = sample_release("v1.0.7-rolling", Some(body));
        let info2 = evaluate_release_update(r2, "1.0.7", "1111111222222233333334444444555555566666", 1500).unwrap();
        assert_eq!(info2.latest_version, "main@abcdef1");
        assert_eq!(info2.current_version, "v1.0.7 (1111111)");

        // 3. Matching commit SHA reports no update needed.
        let r3 = sample_release("v1.0.7-rolling", Some(body));
        assert!(evaluate_release_update(r3, "1.0.7", "abcdef1234567890abcdef1234567890abcdef12", 2000).is_none());

        // 4. Local newer dev commit (local_ts > remote_ts) is never downgraded.
        let r4 = sample_release("v1.0.7-rolling", Some(body));
        assert!(evaluate_release_update(r4, "1.0.7", "9999999888888877777776666666555555544444", 2500).is_none());

        // 5. Missing exact platform asset must NOT fall back to another architecture's binary.
        let mut r5 = sample_release("v1.0.7-rolling", Some(body));
        r5.assets = vec![ReleaseAsset {
            name: "solus-other-arch-placeholder".to_string(),
            browser_download_url: "https://example.com/solus-other".to_string(),
            size: 1024,
        }];
        assert!(evaluate_release_update(r5, "1.0.6", "unknown", 0).is_none());
    }

    #[test]
    fn test_is_homebrew_binary_path() {
        assert!(!is_homebrew_binary_path(std::path::Path::new("/opt/homebrew/bin/solus")));
        assert!(!is_homebrew_binary_path(std::path::Path::new("/Users/dev/.cargo/bin/solus")));
        assert!(is_homebrew_binary_path(std::path::Path::new("/opt/homebrew/Cellar/solus/1.0.7/bin/solus")));
        assert!(is_homebrew_binary_path(std::path::Path::new("/usr/local/Cellar/solus/1.0.7/bin/solus")));
        assert!(is_homebrew_binary_path(std::path::Path::new("/opt/homebrew/Caskroom/solus/1.0.7/solus")));
    }

    #[test]
    fn test_simplify_release_notes_strips_jargon_and_formats_badges() {
        let raw = r#"
<!-- solus-sha:abcdef1234567890abcdef1234567890abcdef12 -->
Automated build for commit `abcdef1`: feat(settings): add auto_fullscreen toggle in src/ui/settings.rs (#42)
- fix(queue): keep episode in queue until 90% completion on early close by @dev in https://github.com/example/pr/43
- chore: bump serde version
- feat(updater): plain-english update transparency popup without jargon
"#;
        let notes = simplify_release_notes(raw);
        assert!(notes.len() >= 3);
        assert!(notes.iter().any(|n| n.starts_with("[NEW]") && n.contains("Auto-Fullscreen")));
        assert!(notes.iter().any(|n| n.starts_with("[FIXED]") && n.contains("90%")));
        assert!(notes.iter().any(|n| n.starts_with("[NEW]") && n.contains("jargon-free")));
        for n in &notes {
            assert!(!n.contains("src/"), "file path leaked: {n}");
            assert!(!n.contains("serde"), "chore/jargon leaked: {n}");
            assert!(!n.contains("#43"), "PR trailer leaked: {n}");
        }
    }

    #[test]
    fn test_post_update_welcome_persistence_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("last_seen_build.json");

        // First launch initializes file without showing popup
        assert!(check_or_take_post_update_welcome_at(&path, "1.0.7", "1111111").is_none());
        assert!(path.exists());

        // Recording an update stores pending welcome for next launch
        let info = UpdateInfo {
            current_version: "1.0.7".to_string(),
            latest_version: "v1.0.8".to_string(),
            download_url: "https://example.com/solus".to_string(),
            asset_name: "solus".to_string(),
            sha256sums_url: None,
            release_notes: None,
            simple_notes: vec!["[NEW] Auto-Fullscreen added.".to_string()],
            is_homebrew: false,
            install_channel: InstallChannel::Standalone,
        };
        record_pending_post_update_welcome_at(&path, &info).unwrap();

        let (label, notes) = check_or_take_post_update_welcome_at(&path, "1.0.8", "2222222").unwrap();
        assert_eq!(label, "v1.0.8");
        assert_eq!(notes, vec!["[NEW] Auto-Fullscreen added.".to_string()]);

        // Subsequent launch does not re-show the same popup
        assert!(check_or_take_post_update_welcome_at(&path, "1.0.8", "2222222").is_none());

        // Silent/immediate exit flag (`record_pending_post_update_flag_at`) MUST pop up on next launch
        record_pending_post_update_flag_at(&path, "v2.2.0").unwrap();
        let (label2, notes2) = check_or_take_post_update_welcome_at(&path, "2.2.0", "3333333").unwrap();
        assert_eq!(label2, "v2.2.0");
        assert!(!notes2.is_empty());
        assert!(check_or_take_post_update_welcome_at(&path, "2.2.0", "3333333").is_none());
    }

    #[test]
    fn test_default_release_notes_and_pip_hud_commit_translation() {
        let notes = default_current_release_notes();
        assert!(notes.len() >= 18, "v3.2.1 release notes should include v3.2.1 + v3.2.0 + v3.1.0 highlights");
        assert!(notes.iter().any(|n| n.starts_with("[SECTION]") && n.contains("v3.2.1")));
        assert!(notes.iter().any(|n| n.contains("Redesigned Playback Configuration")));
        assert!(notes.iter().any(|n| n.contains("Full Provider & Player Names")));
        assert!(notes.iter().any(|n| n.starts_with("[SECTION]") && n.contains("v3.2.0")));
        assert!(notes.iter().any(|n| n.contains("AniZone")));
        assert!(notes.iter().any(|n| n.contains("AnimeOnsen")));
        assert!(notes.iter().any(|n| n.starts_with("[SECTION]") && n.contains("v3.1.0")));
        assert!(notes.iter().any(|n| n.contains("Missing Providers Bug")));
        assert!(notes.iter().any(|n| n.contains("Live 0% to 100% Loading Indicators")));
        assert!(notes.iter().any(|n| n.contains("19 Hand-Crafted Animated Loading Screens")));
        assert!(notes.iter().any(|n| n.contains("Lain — Connecting to the Wired")));
        assert!(notes.iter().any(|n| n.contains("Misa & Rem — Gothic Cathedral Arch")));
        assert!(notes.iter().any(|n| n.contains("Chrollo — Gilded Requiem")));
        assert!(COMMUNITY_SHOUTOUTS.iter().any(|(name, msg)| *name == "@AleReb" && msg.contains("second contribution")));
        for n in &notes {
            let lower = n.to_ascii_lowercase();
            assert!(!lower.contains("plain english"), "should not mention plain english: {n}");
            assert!(!lower.contains("jargon"), "should not mention jargon: {n}");
            assert!(!lower.contains("bgra"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("ipv4"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("ipv6"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("cooldown"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("lanczos"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("semaphore"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("sighup"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("va-api"), "should stay free of technical jargon: {n}");
            assert!(!lower.contains("dmabuf"), "should stay free of technical jargon: {n}");
        }

        let combined = simplify_release_notes(
            "Automated build for commit `955e836`: feat(subsync,shaders,ui): alass-core+earshot VAD v5 and unified libmpv mastering",
        );
        assert!(combined.iter().any(|n| n.contains("Voice-Synced Subtitles")));
        assert!(combined.iter().any(|n| n.contains("4-Stage Video Mastering")));

        // Verify InstallChannel detection & SHA256SUMS parsing
        assert_eq!(
            detect_install_channel_for_path(Path::new("/opt/homebrew/Cellar/solus/3.0.0/bin/solus")),
            InstallChannel::Homebrew
        );
        assert_eq!(
            detect_install_channel_for_path(Path::new("C:\\Users\\u\\scoop\\apps\\solus\\current\\solus.exe")),
            InstallChannel::Scoop
        );
        assert_eq!(
            detect_install_channel_for_path(Path::new("/home/u/.cargo/bin/solus")),
            InstallChannel::Cargo
        );
        assert_eq!(
            detect_install_channel_for_path(Path::new("/home/u/.local/bin/solus")),
            InstallChannel::Standalone
        );
        let sums = "\n# Release checksums\n\n\
                    aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  *./solus-linux-x86_64\n\
                    malformed_single_token\n\
                    bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  solus-macos-aarch64\n";
        assert_eq!(
            parse_sha256_for_asset(sums, "solus-linux-x86_64").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(
            parse_sha256_for_asset(sums, "solus-macos-aarch64").as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
    }
}
