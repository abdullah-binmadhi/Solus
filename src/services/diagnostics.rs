//! Always-on rotating diagnostic logs, automatic Solus-specific privacy redaction,
//! panic capture, `mpv` session log recording, and one-click GitHub Issue bug report export.

use crate::config::Config;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
pub const GITHUB_NEW_ISSUE_BASE: &str = "https://github.com/abdullah-binmadhi/Solus/issues/new";
const MAX_SUMMARY_CHARS: usize = 3_200;
const MAX_ENCODED_URL_LEN: usize = 7_500;
const MAX_SAVED_REPORTS: usize = 10;

struct LogState {
    active_path: PathBuf,
    prev_path: PathBuf,
    debug_mode: bool,
    file: Option<File>,
}

static LOGGER: OnceLock<Mutex<LogState>> = OnceLock::new();
static MPV_LOG: OnceLock<Mutex<Option<File>>> = OnceLock::new();
static PANIC_HOOK_INSTALLED: OnceLock<()> = OnceLock::new();
static LAST_PLAYBACK: OnceLock<Mutex<Option<LastPlaybackSnapshot>>> = OnceLock::new();

/// Privacy-safe structured telemetry for the most recent `mpv` playback attempt.
#[derive(Debug, Clone)]
pub struct LastPlaybackSnapshot {
    pub session_id: u64,
    pub launched_at: String,
    pub source_kind: String,
    pub player: String,
    pub vo: String,
    pub gpu_api: String,
    pub hwdec: String,
    pub wayland_tier: String,
    pub gpu_backend_pref: String,
    pub key_flags: Vec<String>,
    pub redacted_mpv_args: Vec<String>,
    pub exited: bool,
    pub exit_code: Option<i32>,
    pub lifetime_ms: Option<u64>,
    pub exit_reason: Option<String>,
    pub fallback_transitions: Vec<String>,
    pub pending_fallback_retry: bool,
}

#[derive(Debug, Clone)]
pub struct BugReportExport {
    pub report_path: PathBuf,
    pub github_issue_url: String,
    pub copied_to_clipboard: bool,
}

/// Sanitize a single `mpv` CLI argument for diagnostic capture (strips media titles, stream URLs,
/// local paths, subtitle paths, proxies, and personal tokens while keeping technical flags).
pub fn sanitize_mpv_arg_for_diagnostics(arg: &str, is_target: bool) -> String {
    if is_target {
        if arg.starts_with("http://127.0.0.1:") || arg.starts_with("http://localhost:") {
            return "<local-hls-proxy-url>".to_string();
        }
        if arg.starts_with("http://") || arg.starts_with("https://") {
            return "<direct-stream-url>".to_string();
        }
        return "<local-media-path>".to_string();
    }
    if arg.starts_with("--force-media-title=") {
        return "--force-media-title=<redacted-title>".to_string();
    }
    if arg.starts_with("--http-proxy=") {
        return "--http-proxy=<redacted-proxy>".to_string();
    }
    if arg.starts_with("--sub-file=") {
        return "--sub-file=<redacted-sub-path>".to_string();
    }
    if arg.starts_with("--audio-file=") {
        return "--audio-file=<redacted-audio-url>".to_string();
    }
    if arg.starts_with("--referrer=") {
        return "--referrer=<redacted-referer>".to_string();
    }
    if arg.starts_with("--input-ipc-server=") {
        return "--input-ipc-server=<ipc-socket>".to_string();
    }
    if let Some(opts_body) = arg.strip_prefix("--script-opts=") {
        let cleaned_parts: Vec<String> = opts_body
            .split(',')
            .map(|part| {
                if part.starts_with("solus_title=") {
                    "solus_title=<redacted>".to_string()
                } else if part.starts_with("solus_card_dir=") {
                    "solus_card_dir=<cache-dir>".to_string()
                } else {
                    scrub_sensitive_text(part)
                }
            })
            .collect();
        return format!("--script-opts={}", cleaned_parts.join(","));
    }
    scrub_sensitive_text(arg)
}

fn extract_key_mpv_flags(redacted_args: &[String]) -> Vec<String> {
    const PREFIXES: [&str; 10] = [
        "--force-window=",
        "--vo=",
        "--gpu-api=",
        "--hwdec=",
        "--target-colorspace-hint=",
        "--wayland-content-type=",
        "--video-sync=",
        "--interpolation=",
        "--load-scripts=",
        "--audio-client-name=",
    ];
    redacted_args
        .iter()
        .filter(|a| PREFIXES.iter().any(|p| a.starts_with(p)))
        .cloned()
        .collect()
}

pub fn extract_mpv_exit_reason(text: &str) -> Option<String> {
    text.lines().rev().find_map(|line| {
        let idx = line.find("Exiting... (")?;
        Some(line[idx..].trim().to_string())
    })
}

#[allow(clippy::too_many_arguments)]
pub fn record_playback_launch(
    session_id: u64,
    source_kind: &str,
    player: &str,
    vo: &str,
    gpu_api: &str,
    hwdec: &str,
    wayland_tier: &str,
    gpu_backend_pref: &str,
    raw_mpv_args: &[String],
) {
    let len = raw_mpv_args.len();
    let redacted_mpv_args: Vec<String> = raw_mpv_args
        .iter()
        .enumerate()
        .map(|(i, a)| sanitize_mpv_arg_for_diagnostics(a, i + 1 == len))
        .collect();
    let key_flags = extract_key_mpv_flags(&redacted_mpv_args);

    let lock = LAST_PLAYBACK.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        let prev_transitions = guard
            .as_ref()
            .filter(|p| p.pending_fallback_retry)
            .map(|p| p.fallback_transitions.clone())
            .unwrap_or_default();
        *guard = Some(LastPlaybackSnapshot {
            session_id,
            launched_at: utc_timestamp_log(),
            source_kind: source_kind.to_string(),
            player: player.to_string(),
            vo: vo.to_string(),
            gpu_api: gpu_api.to_string(),
            hwdec: hwdec.to_string(),
            wayland_tier: wayland_tier.to_string(),
            gpu_backend_pref: gpu_backend_pref.to_string(),
            key_flags,
            redacted_mpv_args,
            exited: false,
            exit_code: None,
            lifetime_ms: None,
            exit_reason: None,
            fallback_transitions: prev_transitions,
            pending_fallback_retry: false,
        });
    }
}

pub fn record_playback_fallback(transition: &str) {
    let lock = LAST_PLAYBACK.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        if let Some(ref mut snap) = *guard {
            if snap.fallback_transitions.len() < 8 {
                snap.fallback_transitions.push(transition.to_string());
            }
            snap.pending_fallback_retry = true;
        }
    }
}

pub fn record_playback_exit(
    session_id: u64,
    exit_code: Option<i32>,
    lifetime_ms: u64,
    combined_output: &str,
) {
    let reason = extract_mpv_exit_reason(combined_output);
    let lock = LAST_PLAYBACK.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        if let Some(ref mut snap) = *guard {
            if snap.session_id == session_id {
                snap.exited = true;
                snap.exit_code = exit_code;
                snap.lifetime_ms = Some(lifetime_ms);
                if reason.is_some() {
                    snap.exit_reason = reason;
                }
            }
        }
    }
}

pub fn snapshot_last_playback() -> Option<LastPlaybackSnapshot> {
    LAST_PLAYBACK
        .get()
        .and_then(|lock| lock.lock().ok())
        .and_then(|g| g.clone())
}

fn utc_ymdhms(unix_secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (unix_secs / 86_400) as i64;
    let sod = (unix_secs % 86_400) as u32;
    let hour = sod / 3_600;
    let min = (sod % 3_600) / 60;
    let sec = sod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, hour, min, sec)
}

fn utc_timestamp_log() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (y, m, d, h, min, s) = utc_ymdhms(secs);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}Z")
}

fn utc_timestamp_filename() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (y, m, d, h, min, s) = utc_ymdhms(secs);
    format!("{y:04}{m:02}{d:02}-{h:02}{min:02}{s:02}")
}

fn rotate_file_if_nonempty(active: &Path, prev: &Path) {
    if let Ok(meta) = fs::metadata(active) {
        if meta.len() > 0 {
            let _ = fs::remove_file(prev);
            if fs::rename(active, prev).is_err() {
                let _ = fs::copy(active, prev);
            }
        }
    }
}

fn open_fresh_log(path: &Path, debug_mode: bool) -> Option<File> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .ok()?;
    let header = format!(
        "[{}] [INFO] [SESSION] Solus v{} ({}) · {}/{} · debug={}\n",
        utc_timestamp_log(),
        env!("CARGO_PKG_VERSION"),
        crate::services::updater::short_sha(crate::services::updater::current_build_sha()),
        std::env::consts::OS,
        std::env::consts::ARCH,
        debug_mode
    );
    let _ = f.write_all(scrub_sensitive_text(&header).as_bytes());
    let _ = f.flush();
    Some(f)
}

/// Initialize the rotating session logger at `<cache_dir>/logs/solus.log`.
pub fn init_session_log(debug_mode: bool) -> Option<PathBuf> {
    let active = Config::app_log_path().ok()?;
    let prev = Config::prev_app_log_path().ok()?;
    if let Some(parent) = active.parent() {
        let _ = fs::create_dir_all(parent);
    }
    rotate_file_if_nonempty(&active, &prev);
    let file = open_fresh_log(&active, debug_mode);
    let state = LogState {
        active_path: active.clone(),
        prev_path: prev,
        debug_mode,
        file,
    };
    if let Some(lock) = LOGGER.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = state;
        }
    } else {
        let _ = LOGGER.set(Mutex::new(state));
    }
    Some(active)
}

/// Open a fresh truncated `mpv.log` for a new playback session.
pub fn reset_mpv_session_log() {
    let Ok(path) = Config::mpv_log_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
        .ok();
    let lock = MPV_LOG.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = file;
    }
}

/// Append a scrubbed `mpv` stderr/stdout line into `<cache_dir>/logs/mpv.log`.
pub fn append_mpv_log_line(line: &str) {
    let lock = MPV_LOG.get_or_init(|| Mutex::new(None));
    let Ok(mut guard) = lock.lock() else {
        return;
    };
    if let Some(ref mut f) = *guard {
        if f.metadata().map(|m| m.len()).unwrap_or(0) < MAX_LOG_BYTES {
            let clean = scrub_sensitive_text(line).replace(['\r', '\n'], " ");
            let _ = writeln!(f, "[{}] {clean}", utc_timestamp_log());
        }
    }
}

fn write_log_line(level: &str, tag: &str, msg: &str) {
    let Some(lock) = LOGGER.get() else {
        return;
    };
    let Ok(mut guard) = lock.lock() else {
        return;
    };
    if level == "DEBUG" && !guard.debug_mode {
        return;
    }
    let clean_msg = scrub_sensitive_text(msg).replace(['\r', '\n'], " ");
    let line = format!("[{}] [{level}] [{tag}] {clean_msg}\n", utc_timestamp_log());

    let need_rotate = guard
        .file
        .as_ref()
        .and_then(|f| f.metadata().ok())
        .map(|m| m.len() >= MAX_LOG_BYTES)
        .unwrap_or(false);
    if need_rotate {
        guard.file = None;
        rotate_file_if_nonempty(&guard.active_path, &guard.prev_path);
        guard.file = open_fresh_log(&guard.active_path, guard.debug_mode);
    }
    if let Some(ref mut f) = guard.file {
        let _ = f.write_all(line.as_bytes());
        let _ = f.flush();
    }
}

pub fn log_info(tag: &str, msg: &str) {
    write_log_line("INFO", tag, msg);
}

pub fn log_warn(tag: &str, msg: &str) {
    write_log_line("WARN", tag, msg);
}

pub fn log_error(tag: &str, msg: &str) {
    write_log_line("ERROR", tag, msg);
}

pub fn log_debug(tag: &str, msg: &str) {
    write_log_line("DEBUG", tag, msg);
}

/// Install a panic hook that logs scrubbed panic details before calling the default hook.
pub fn install_panic_hook() {
    PANIC_HOOK_INSTALLED.get_or_init(|| {
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".to_string());
            log_error("PANIC", &format!("Panic at {loc}: {payload}"));
            prev_hook(info);
        }));
    });
}

// ─── Privacy Scrubber ─────────────────────────────────────────────────────────

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '=' | '~')
}

fn is_email_local_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-')
}

fn is_email_domain_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-')
}

fn scrub_home_dir(input: &str) -> String {
    let mut out = input.to_string();
    if let Some(ud) = directories::UserDirs::new() {
        let home = ud.home_dir().to_string_lossy().into_owned();
        if home.len() >= 3 {
            out = out.replace(&home, "~");
            let slash_home = home.replace('\\', "/");
            if slash_home != home {
                out = out.replace(&slash_home, "~");
            }
        }
    }
    out
}

fn redact_case_insensitive_header_lines(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    for hdr in [
        "authorization:",
        "proxy-authorization:",
        "cookie:",
        "set-cookie:",
        "x-mal-client-id:",
        "api-key:",
    ] {
        if lower.starts_with(hdr) {
            let prefix_len = line.len() - trimmed.len() + hdr.len();
            return Some(format!("{} <redacted>", &line[..prefix_len]));
        }
    }
    None
}

fn redact_kv_secrets(line: &str) -> String {
    let mut out = line.to_string();
    for key in [
        "access_token=",
        "refresh_token=",
        "client_secret=",
        "client_id=",
        "x-mal-client-id=",
        "wyzie_api_key=",
        "subdl_api_key=",
        "subdl_key=",
        "jimaku_api_key=",
        "api_key=",
        "apikey=",
        "token=",
        "password=",
        "proxy_pass=",
        "solus_wyzie_key=",
        "solus_subdl_key=",
        "solus_jimaku_key=",
    ] {
        let mut search_from = 0;
        loop {
            let lower_slice = out[search_from..].to_ascii_lowercase();
            let Some(rel) = lower_slice.find(key) else {
                break;
            };
            let key_start = search_from + rel;
            if key_start > 0 {
                let prev = out[..key_start].chars().next_back().unwrap_or(' ');
                if prev.is_ascii_alphanumeric() || prev == '_' || prev == '-' {
                    search_from = key_start + key.len();
                    continue;
                }
            }
            let val_start = key_start + key.len();
            let rest = &out[val_start..];
            let val_len = rest
                .find(|c: char| !is_token_char(c) || c == ':' || c == ',')
                .unwrap_or(rest.len());
            if val_len > 0 && &rest[..val_len] != "<redacted>" {
                out.replace_range(val_start..val_start + val_len, "<redacted>");
                search_from = val_start + "<redacted>".len();
            } else {
                search_from = val_start + val_len;
            }
        }
    }
    out
}

fn redact_bearer_tokens(line: &str) -> String {
    let mut out = line.to_string();
    let mut search_from = 0;
    loop {
        let lower_slice = out[search_from..].to_ascii_lowercase();
        let Some(rel) = lower_slice.find("bearer ") else {
            break;
        };
        let tok_start = search_from + rel + "bearer ".len();
        let rest = &out[tok_start..];
        let tok_len = rest.find(|c: char| !is_token_char(c)).unwrap_or(rest.len());
        if tok_len > 0 && &rest[..tok_len] != "<redacted>" {
            out.replace_range(tok_start..tok_start + tok_len, "<redacted>");
            search_from = tok_start + "<redacted>".len();
        } else {
            search_from = tok_start + tok_len;
        }
    }
    out
}

fn redact_url_credentials(line: &str) -> String {
    let mut out = line.to_string();
    let mut search_from = 0;
    while let Some(rel) = out[search_from..].find("://") {
        let auth_start = search_from + rel + 3;
        let rest = &out[auth_start..];
        let end_auth = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | ')'))
            .unwrap_or(rest.len());
        let authority = &rest[..end_auth];
        if let Some(at_pos) = authority.rfind('@') {
            if authority[..at_pos].contains(':') {
                out.replace_range(auth_start..auth_start + at_pos, "<redacted>");
                search_from = auth_start + "<redacted>".len() + 1;
                continue;
            }
        }
        search_from = auth_start + end_auth;
    }
    out
}

fn redact_emails(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if is_email_local_char(chars[i]) {
            let start = i;
            while i < chars.len() && is_email_local_char(chars[i]) {
                i += 1;
            }
            if i < chars.len() && chars[i] == '@' && i > start {
                let dom_start = i + 1;
                let mut j = dom_start;
                while j < chars.len() && is_email_domain_char(chars[j]) {
                    j += 1;
                }
                let domain: String = chars[dom_start..j].iter().collect();
                if domain.contains('.')
                    && !domain.starts_with('.')
                    && !domain.ends_with('.')
                    && domain.split('.').last().map(|tld| tld.len() >= 2).unwrap_or(false)
                {
                    out.push_str("<redacted-email>");
                    i = j;
                    continue;
                }
            }
            for ch in &chars[start..i] {
                out.push(*ch);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn redact_media_titles_and_env(line: &str) -> String {
    let mut out = line.to_string();
    for key in ["force-media-title=", "solus_title="] {
        let mut search_from = 0;
        while let Some(rel) = out[search_from..].find(key) {
            let val_start = search_from + rel + key.len();
            let rest = &out[val_start..];
            let next_flag = rest.find(" --");
            let delim = if key == "force-media-title=" {
                rest.find(['\r', '\n'])
            } else {
                rest.find(|c: char| matches!(c, ',' | '"' | '\'' | '\r' | '\n'))
            };
            let end_offset = match (next_flag, delim) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => rest.len(),
            };
            let placeholder = "<redacted-title>";
            if end_offset > 0 && &rest[..end_offset] != placeholder {
                out.replace_range(val_start..val_start + end_offset, placeholder);
                search_from = val_start + placeholder.len();
            } else {
                search_from = val_start + end_offset;
            }
        }
    }
    if let Ok(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        let trimmed = sig.trim();
        if trimmed.len() >= 8 {
            out = out.replace(trimmed, "<redacted-hypr-sig>");
        }
    }
    out
}

fn redact_non_loopback_ips(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'.'
                    || bytes[i - 1] == b'_');
            if prev_ok {
                let start = i;
                let mut pos = i;
                let mut count = 0usize;
                let mut valid = true;
                while count < 4 {
                    let num_start = pos;
                    let mut val: u16 = 0;
                    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        val = val.saturating_mul(10).saturating_add((bytes[pos] - b'0') as u16);
                        pos += 1;
                    }
                    let digits = pos - num_start;
                    if digits == 0 || digits > 3 || val > 255 {
                        valid = false;
                        break;
                    }
                    count += 1;
                    if count < 4 {
                        if pos < bytes.len() && bytes[pos] == b'.' {
                            pos += 1;
                        } else {
                            valid = false;
                            break;
                        }
                    }
                }
                let next_ok = pos == bytes.len()
                    || !(bytes[pos].is_ascii_alphanumeric()
                        || bytes[pos] == b'.'
                        || bytes[pos] == b'_');
                if valid && count == 4 && next_ok {
                    let candidate = &line[start..pos];
                    if candidate == "127.0.0.1" || candidate == "0.0.0.0" {
                        out.push_str(candidate);
                    } else {
                        out.push_str("<redacted-ip>");
                    }
                    i = pos;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Automatically strip OAuth tokens, subtitle API keys, auth headers, proxy credentials,
/// emails, non-loopback IPs, media titles, Hyprland signatures, and the user's home directory.
pub fn scrub_sensitive_text(input: &str) -> String {
    let home_scrubbed = scrub_home_dir(input);
    let mut lines = Vec::new();
    for line in home_scrubbed.lines() {
        if let Some(redacted) = redact_case_insensitive_header_lines(line) {
            lines.push(redacted);
            continue;
        }
        let s1 = redact_bearer_tokens(line);
        let s2 = redact_kv_secrets(&s1);
        let s3 = redact_url_credentials(&s2);
        let s4 = redact_media_titles_and_env(&s3);
        let s5 = redact_non_loopback_ips(&s4);
        let s6 = redact_emails(&s5);
        lines.push(s6);
    }
    let mut joined = lines.join("\n");
    if input.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

fn read_tail_lines(path: &Path, max_lines: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let cap: u64 = 128 * 1024;
    let start = len.saturating_sub(cap);
    if start > 0 {
        let _ = file.seek(SeekFrom::Start(start));
    }
    let mut buf = Vec::new();
    if file.take(cap).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.lines().map(scrub_sensitive_text).collect();
    if lines.len() > max_lines {
        lines.drain(0..(lines.len() - max_lines));
    }
    lines
}

fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 2);
    for b in raw.bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn try_copy_to_clipboard(text: &str) -> bool {
    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str])] = &[("pbcopy", &[])];
    #[cfg(target_os = "linux")]
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];
    #[cfg(windows)]
    let candidates: &[(&str, &[&str])] = &[("clip", &[])];
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let candidates: &[(&str, &[&str])] = &[];

    for (cmd, args) in candidates {
        if let Ok(mut child) = std::process::Command::new(cmd)
            .args(*args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().map(|s| s.success()).unwrap_or(false) {
                return true;
            }
        }
    }
    false
}

pub fn open_target_in_os(target: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open")
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open")
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    #[cfg(windows)]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", target])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn prune_old_reports(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("solus-bug-report-") && n.ends_with(".md"))
        })
        .collect();
    reports.sort();
    if reports.len() > MAX_SAVED_REPORTS {
        for old in &reports[..reports.len() - MAX_SAVED_REPORTS] {
            let _ = fs::remove_file(old);
        }
    }
}

/// Build the full privacy-scrubbed Markdown bug report, save to `~/Solus/Bug Reports/`,
/// prune older reports (keeping latest 10), copy summary to clipboard, and build the GitHub Issue URL.
pub fn export_bug_report(cfg: &Config, open_browser_and_folder: bool) -> std::io::Result<BugReportExport> {
    let reports_dir = Config::bug_reports_dir();
    fs::create_dir_all(&reports_dir)?;
    let filename = format!("solus-bug-report-{}.md", utc_timestamp_filename());
    let report_path = reports_dir.join(filename);

    let doctor = scrub_sensitive_text(&crate::services::doctor::format_doctor_report(cfg));
    let app_tail = Config::app_log_path()
        .ok()
        .map(|p| read_tail_lines(&p, 120))
        .unwrap_or_default();
    let mpv_tail = Config::mpv_log_path()
        .ok()
        .map(|p| read_tail_lines(&p, 80))
        .unwrap_or_default();

    let mut playback_section = String::new();
    if let Some(snap) = snapshot_last_playback() {
        playback_section.push_str(&format!(
            "- Launched: `{}` · Source: `{}` · Player: `{}`\n- Stack: `vo={}` · `gpu-api={}` · `hwdec={}` · `wayland_tier={}` · `gpu_pref={}`\n- Key Flags: `{}`\n",
            snap.launched_at,
            snap.source_kind,
            snap.player,
            snap.vo,
            snap.gpu_api,
            snap.hwdec,
            snap.wayland_tier,
            snap.gpu_backend_pref,
            snap.key_flags.join(" ")
        ));
        if !snap.fallback_transitions.is_empty() {
            playback_section.push_str(&format!(
                "- Fallbacks: `{}`\n",
                snap.fallback_transitions.join(" -> ")
            ));
        }
        if snap.exited {
            playback_section.push_str(&format!(
                "- Exit: code=`{:?}` · lifetime=`{:?}ms` · reason=`{}`\n",
                snap.exit_code,
                snap.lifetime_ms,
                snap.exit_reason.as_deref().unwrap_or("unknown")
            ));
        }
    } else {
        playback_section.push_str("_No playback launched in this session._\n");
    }

    let full_report = format!(
        "# Solus Bug Report\n\n\
         **Generated:** {}\n\n\
         ## Environment & Doctor\n\
         ```text\n{}\n```\n\n\
         ## Last Playback Telemetry (Redacted)\n\
         {}\n\
         ## Recent Solus Session Logs\n\
         ```text\n{}\n```\n\n\
         ## Recent mpv Logs\n\
         ```text\n{}\n```\n",
        utc_timestamp_log(),
        doctor,
        playback_section,
        if app_tail.is_empty() {
            "(no session logs)".to_string()
        } else {
            app_tail.join("\n")
        },
        if mpv_tail.is_empty() {
            "(no mpv logs)".to_string()
        } else {
            mpv_tail.join("\n")
        }
    );

    let scrubbed_full = scrub_sensitive_text(&full_report);
    fs::write(&report_path, &scrubbed_full)?;
    prune_old_reports(&reports_dir);

    let mut summary = format!(
        "### Describe the issue\n<!-- Please describe what happened and how to reproduce it -->\n\n\
         ### Environment\n```text\n{}\n```\n\n\
         ### Last Playback\n{}\n\
         *(Attach `{}` from `~/Solus/Bug Reports/` if full logs are needed.)*",
        doctor,
        playback_section,
        report_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("solus-bug-report.md")
    );
    if summary.chars().count() > MAX_SUMMARY_CHARS {
        summary = summary.chars().take(MAX_SUMMARY_CHARS).collect();
    }

    let title = format!("Bug Report (Solus v{})", env!("CARGO_PKG_VERSION"));
    let mut github_issue_url = format!(
        "{GITHUB_NEW_ISSUE_BASE}?title={}&body={}",
        percent_encode_query(&title),
        percent_encode_query(&summary)
    );
    if github_issue_url.len() > MAX_ENCODED_URL_LEN {
        github_issue_url = format!("{GITHUB_NEW_ISSUE_BASE}?title={}", percent_encode_query(&title));
    }

    let copied_to_clipboard = try_copy_to_clipboard(&summary);

    if open_browser_and_folder {
        open_target_in_os(&reports_dir.to_string_lossy());
        open_target_in_os(&github_issue_url);
    }

    Ok(BugReportExport {
        report_path,
        github_issue_url,
        copied_to_clipboard,
    })
}

/// CLI handler for `solus report`.
pub fn run_report_cli() {
    let cfg = Config::load().unwrap_or_default();
    match export_bug_report(&cfg, true) {
        Ok(exp) => {
            println!("Saved privacy-safe bug report to: {}", exp.report_path.display());
            if exp.copied_to_clipboard {
                println!("Copied report summary to clipboard.");
            }
            println!("GitHub Issue URL: {}", exp.github_issue_url);
        }
        Err(e) => {
            eprintln!("Failed to export bug report: {e}");
        }
    }
}

/// CLI handler for `solus logs [--tail N]`.
pub fn run_logs_cli(tail: usize) {
    let lines_n = tail.clamp(10, 1000);
    if let Ok(app_path) = Config::app_log_path() {
        println!("=== Solus Session Log ({}) ===", app_path.display());
        let lines = read_tail_lines(&app_path, lines_n);
        if lines.is_empty() {
            println!("(empty or not created yet)");
        } else {
            for l in lines {
                println!("{l}");
            }
        }
    }
    if let Ok(mpv_path) = Config::mpv_log_path() {
        let lines = read_tail_lines(&mpv_path, (lines_n / 2).max(20));
        if !lines.is_empty() {
            println!("\n=== Last mpv Session Log ({}) ===", mpv_path.display());
            for l in lines {
                println!("{l}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scrub_sensitive_text_redacts_solus_secrets_and_preserves_loopback() {
        let sample = "\
Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.supersecret\n\
wyzie_api_key=wyz_live_998877 subdl_api_key=sdl_abc123 jimaku_api_key=jmk_xyz\n\
API_KEY=MixedCaseSecret99 Password=TopSecretPass X-MAL-Client-ID=mal_cid_777\n\
socks5h://alice:hunter2@proxy.example.com:1080\n\
Contact dev@example.com from 203.0.113.42 via 127.0.0.1:7890\n\
--force-media-title=Frieren Episode 12 --vo=gpu-next";
        let clean = scrub_sensitive_text(sample);
        assert!(!clean.contains("supersecret"));
        assert!(!clean.contains("wyz_live_998877"));
        assert!(!clean.contains("sdl_abc123"));
        assert!(!clean.contains("jmk_xyz"));
        assert!(!clean.contains("MixedCaseSecret99"));
        assert!(!clean.contains("TopSecretPass"));
        assert!(!clean.contains("mal_cid_777"));
        assert!(!clean.contains("hunter2"));
        assert!(!clean.contains("dev@example.com"));
        assert!(!clean.contains("203.0.113.42"));
        assert!(!clean.contains("Frieren Episode 12"));
        assert!(clean.contains("127.0.0.1:7890"), "loopback must be preserved: {clean}");
        assert!(clean.contains("--vo=gpu-next"), "technical mpv flags must be preserved: {clean}");
    }

    #[test]
    fn test_sanitize_mpv_arg_for_diagnostics() {
        assert_eq!(
            sanitize_mpv_arg_for_diagnostics("http://127.0.0.1:51234/m3u8?u=abc", true),
            "<local-hls-proxy-url>"
        );
        assert_eq!(
            sanitize_mpv_arg_for_diagnostics("--force-media-title=One Piece Episode 1100", false),
            "--force-media-title=<redacted-title>"
        );
        assert_eq!(
            sanitize_mpv_arg_for_diagnostics("--http-proxy=http://user:pass@1.2.3.4:8080", false),
            "--http-proxy=<redacted-proxy>"
        );
        assert_eq!(
            sanitize_mpv_arg_for_diagnostics("--gpu-api=vulkan", false),
            "--gpu-api=vulkan"
        );
    }
}
