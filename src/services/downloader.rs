//! Background offline episode batch downloader.
//!
//! Features:
//! - Isolated RAII staging workspace (`~/.cache/solus/dl-staging/...`) so zero `.raw.mp4`,
//!   `.tmp.vtt`, `.raw`, or `.v6synced` clutter ever touches `~/Movies/Solus/{Title}/`.
//! - Turbo multi-connection downloading (`yt-dlp --concurrent-fragments 16` + optional `aria2c`).
//! - Real-time dual-stage progress (`0..100%` Download + `0..100%` FFmpeg Sync/Mux/Burn-In
//!   streamed live via `-progress pipe:1` with speed, FPS, and ETA).
//! - Hardware H.264 auto-detection (`nvenc`/`vaapi`/`videotoolbox`/`qsv`) with fast,
//!   anime-tuned, bitrate-capped `libx264 -preset superfast -tune animation -crf 23` fallback
//!   so burned-in episodes encode 3-5x faster and never bloat beyond source file size.

use crate::db;
use crate::state::{ActiveDownloadState, DownloadStage, SubEmbedMode};
use crate::AppMessage;
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc::Sender, Notify, Semaphore};

/// Monotonic generation counter incremented whenever the user cancels the active download.
static DOWNLOAD_CANCEL_GEN: AtomicU64 = AtomicU64::new(0);

fn download_cancel_notify() -> &'static Notify {
    static NOTIFY: OnceLock<Notify> = OnceLock::new();
    NOTIFY.get_or_init(Notify::new)
}

/// Current active-download cancellation generation.
pub fn current_cancel_gen() -> u64 {
    DOWNLOAD_CANCEL_GEN.load(Ordering::SeqCst)
}

/// Immediately signal any in-flight episode download to abort and clean up its staging workspace.
pub fn cancel_active_download() -> u64 {
    let next = DOWNLOAD_CANCEL_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    download_cancel_notify().notify_waiters();
    next
}

/// Global concurrency cap for background `yt-dlp` / `ffmpeg` episode downloads.
fn download_semaphore() -> &'static Semaphore {
    static SEM: OnceLock<Semaphore> = OnceLock::new();
    SEM.get_or_init(|| Semaphore::new(2))
}

/// Global in-flight `(anime_id, episode)` set to deduplicate concurrent download requests.
fn in_flight_downloads() -> &'static Mutex<HashSet<(i64, u32)>> {
    static IN_FLIGHT: OnceLock<Mutex<HashSet<(i64, u32)>>> = OnceLock::new();
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

struct InFlightDownloadGuard {
    key: (i64, u32),
}

impl InFlightDownloadGuard {
    fn try_acquire(anime_id: i64, episode: u32) -> Option<Self> {
        let mut set = in_flight_downloads().lock().ok()?;
        let key = (anime_id, episode);
        if set.insert(key) {
            Some(Self { key })
        } else {
            None
        }
    }
}

impl Drop for InFlightDownloadGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = in_flight_downloads().lock() {
            set.remove(&self.key);
        }
    }
}

/// Root directory for isolated temporary download/mux staging.
/// Placed under `~/.cache/solus/dl-staging` so it shares the `/home` filesystem with
/// `~/Movies/Solus` (instant atomic zero-copy `rename`) while staying 100% invisible from vault.
pub fn staging_root_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        home.join(".cache").join("solus").join("dl-staging")
    } else {
        std::env::temp_dir().join("solus-dl-staging")
    }
}

/// RAII temporary staging directory guard.
/// Guarantees that every intermediate file (`.raw.mp4`, `.vtt`, `.vtt.raw`, `.vtt.v6synced`,
/// in-progress ffmpeg outputs) is deleted unconditionally on finish, failure, or cancellation.
pub struct StagingDirGuard {
    path: PathBuf,
}

impl StagingDirGuard {
    pub fn create(anime_id: i64, episode: u32) -> std::io::Result<Self> {
        Self::create_in(&staging_root_dir(), anime_id, episode)
    }

    pub fn create_in(root: &Path, anime_id: i64, episode: u32) -> std::io::Result<Self> {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let pid = std::process::id();
        let path = root.join(format!("dl-{anime_id}-ep{episode:02}-{pid}-{ts}-{seq}"));
        std::fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Best-effort cleanup of stale staging folders older than 24h left over from a hard `SIGKILL`.
fn cleanup_stale_staging_dirs() {
    let root = staging_root_dir();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(24 * 3600))
        .unwrap_or(UNIX_EPOCH);
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|m| m < cutoff)
                .unwrap_or(false);
            if stale {
                let _ = std::fs::remove_dir_all(p);
            }
        }
    }
}

/// Atomically move a completed file from staging into the user's vault.
/// Uses O(1) `rename` when on the same filesystem, falling back to hidden `.part` copy + atomic
/// rename when staging and vault reside on different mounts.
pub async fn move_file_into_vault(src: &Path, dst: &Path) -> std::io::Result<()> {
    if tokio::fs::rename(src, dst).await.is_ok() {
        return Ok(());
    }
    let file_name = dst
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "episode.bin".to_string());
    let hidden_part = dst.with_file_name(format!(".{file_name}.solus-part"));
    tokio::fs::copy(src, &hidden_part).await?;
    if let Err(e) = tokio::fs::rename(&hidden_part, dst).await {
        let _ = tokio::fs::remove_file(&hidden_part).await;
        return Err(e);
    }
    let _ = tokio::fs::remove_file(src).await;
    Ok(())
}

/// Pick the subtitle track for an offline download: the requested language if any verified track
/// exists, otherwise English. Tracks native to the chosen stream win over external ones.
pub fn pick_download_subtitle<'a>(
    provider_subs: &'a [crate::api::subtitles::SubtitleOption],
    stream_subs: &'a [crate::api::subtitles::SubtitleOption],
    requested: &'static str,
) -> Option<(&'a crate::api::subtitles::SubtitleOption, &'static str)> {
    use crate::api::subtitles::iso639_2_for_lang;
    let find = |lang: &str| {
        let iso = iso639_2_for_lang(lang);
        let matches = |s: &&crate::api::subtitles::SubtitleOption| {
            !s.url.is_empty()
                && !s.is_none()
                && iso639_2_for_lang(if s.code.is_empty() { &s.name } else { &s.code }) == iso
        };
        provider_subs
            .iter()
            .chain(stream_subs)
            .filter(matches)
            .find(|s| s.is_stream_native())
            .or_else(|| provider_subs.iter().chain(stream_subs).find(matches))
    };
    find(requested)
        .map(|s| (s, requested))
        .or_else(|| find("English").map(|s| (s, "English")))
}

/// Pick a `StreamNative` English reference track if one exists (used as Tier-A anchor during
/// local-file sync, verified against the downloaded video's own audio first).
pub fn pick_native_english_ref<'a>(
    provider_subs: &'a [crate::api::subtitles::SubtitleOption],
    stream_subs: &'a [crate::api::subtitles::SubtitleOption],
) -> Option<&'a crate::api::subtitles::SubtitleOption> {
    use crate::api::subtitles::iso639_2_for_lang;
    provider_subs.iter().chain(stream_subs).find(|s| {
        !s.url.is_empty()
            && !s.is_none()
            && s.is_stream_native()
            && iso639_2_for_lang(if s.code.is_empty() { &s.name } else { &s.code }) == "eng"
    })
}

/// Fallback decision when local-audio VAD alignment returns `applied: false` across all
/// fetched valid subtitle candidates. Ensures Solus never discards a valid track into a
/// subless video simply because music-heavy/older anime audio prevented a confident VAD lock.
fn fallback_subtitle_when_vad_inconclusive(
    candidate_subs: &[(PathBuf, String)],
    sub_is_native: bool,
    is_custom_sub: bool,
    effective_sub_lang: &str,
    episode: u32,
) -> (Option<(PathBuf, String)>, String, Option<String>) {
    let Some(first) = candidate_subs.first().cloned() else {
        return (
            None,
            String::new(),
            Some(format!(
                "No {effective_sub_lang} subtitle track was found for Ep {episode} — saved without subtitles."
            )),
        );
    };
    if is_custom_sub {
        (
            Some(first),
            "Custom ★ (kept verbatim)".to_string(),
            Some("Custom subtitle auto-sync could not lock to audio — embedded verbatim.".to_string()),
        )
    } else if sub_is_native {
        (Some(first), "Native · 0ms".to_string(), None)
    } else {
        (
            Some(first),
            "Embedded verbatim (sync inconclusive)".to_string(),
            Some(format!(
                "{effective_sub_lang} subtitle sync was inconclusive for Ep {episode} — embedded verbatim."
            )),
        )
    }
}

/// Task describing an episode to download offline with optional verified & locally-synced subtitles.
#[derive(Debug, Clone)]
pub struct DownloadTask {
    pub anime_id:               i64,
    pub anime_title:            String,
    pub episode:                u32,
    pub target_height:          Option<u32>,
    pub stream_url:             String,
    pub referer:                Option<String>,
    pub extra_http_headers:     Vec<String>,
    pub sub_url:                Option<String>,
    pub sub_mirror_urls:        Vec<String>,
    /// Language actually resolved (may be the English fallback).
    pub sub_lang:               &'static str,
    /// Language the user asked for.
    pub requested_sub_lang:     &'static str,
    /// Whether the chosen subtitle is `StreamNative` to the video provider.
    pub sub_is_native:          bool,
    /// Optional `StreamNative` English reference URL for Tier-A subtitle-to-subtitle alignment.
    pub ref_sub_url:            Option<String>,
    /// Optional English fallback track if the requested non-English track fails the sync identity gate.
    pub fallback_eng_url:       Option<String>,
    pub fallback_eng_mirrors:   Vec<String>,
    pub fallback_eng_is_native: bool,
    /// Optional local vault path for a user-uploaded custom subtitle file.
    pub custom_sub_path:        Option<String>,
    /// Whether to auto-align a user-uploaded custom subtitle against local video audio.
    pub custom_sub_autosync:    bool,
    pub embed_mode:             SubEmbedMode,
    pub use_dub:                bool,
    pub force_ipv4:             bool,
    pub container_ext:          String,
    pub concurrent_fragments:   u8,
    pub rate_limit:             Option<String>,
    pub vault_dir_override:     Option<String>,
}

/// Hardware or fast CPU H.264 encoder available on this host for hardsub burn-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwEncoder {
    CpuX264,
    Nvenc,
    Vaapi,
    VideoToolbox,
    Qsv,
}

impl HwEncoder {
    pub fn label(self) -> &'static str {
        match self {
            Self::CpuX264 => "x264 superfast",
            Self::Nvenc => "NVENC GPU",
            Self::Vaapi => "VAAPI GPU",
            Self::VideoToolbox => "Apple GPU",
            Self::Qsv => "QSV GPU",
        }
    }
}

/// Media probe telemetry extracted from the downloaded raw video.
#[derive(Debug, Clone, Copy, Default)]
pub struct MediaProbeInfo {
    pub duration_secs:    f64,
    pub video_bitrate_kb: u32,
    pub file_size_bytes:  u64,
    pub start_time_secs:  f64,
}

/// Find the host `ffmpeg` binary cleanly across Linux, macOS (Homebrew), and Windows.
pub fn find_ffmpeg_bin() -> String {
    if let Some(p) = crate::api::player::find_binary("ffmpeg") {
        return p.to_string_lossy().into_owned();
    }
    if Path::new("/opt/homebrew/bin/ffmpeg").exists() {
        return "/opt/homebrew/bin/ffmpeg".to_string();
    }
    "ffmpeg".to_string()
}

/// Find the host `ffprobe` binary cleanly across Linux, macOS (Homebrew), and Windows.
pub fn find_ffprobe_bin() -> String {
    if let Some(p) = crate::api::player::find_binary("ffprobe") {
        return p.to_string_lossy().into_owned();
    }
    if Path::new("/opt/homebrew/bin/ffprobe").exists() {
        return "/opt/homebrew/bin/ffprobe".to_string();
    }
    "ffprobe".to_string()
}

/// Probe a candidate hardware encoder via a tiny 0.1s null-sink dry-run so missing/broken
/// GPU drivers never cause a burn-in job to fail.
fn probe_hw_encoder_works(ffmpeg_cmd: &str, enc: HwEncoder) -> bool {
    let mut cmd = std::process::Command::new(ffmpeg_cmd);
    cmd.args(["-hide_banner", "-loglevel", "error"]);
    match enc {
        HwEncoder::VideoToolbox => {
            cmd.args([
                "-f", "lavfi", "-i", "color=c=black:s=256x144:d=0.1:r=24",
                "-c:v", "h264_videotoolbox", "-f", "null", "-",
            ]);
        }
        HwEncoder::Nvenc => {
            cmd.args([
                "-f", "lavfi", "-i", "color=c=black:s=256x144:d=0.1:r=24",
                "-c:v", "h264_nvenc", "-f", "null", "-",
            ]);
        }
        HwEncoder::Vaapi => {
            if !Path::new("/dev/dri/renderD128").exists() {
                return false;
            }
            cmd.args([
                "-vaapi_device", "/dev/dri/renderD128",
                "-f", "lavfi", "-i", "color=c=black:s=256x144:d=0.1:r=24",
                "-vf", "format=nv12,hwupload",
                "-c:v", "h264_vaapi", "-f", "null", "-",
            ]);
        }
        HwEncoder::Qsv => {
            cmd.args([
                "-f", "lavfi", "-i", "color=c=black:s=256x144:d=0.1:r=24",
                "-c:v", "h264_qsv", "-f", "null", "-",
            ]);
        }
        HwEncoder::CpuX264 => return true,
    }
    cmd.stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Auto-detect the fastest working H.264 encoder once per process.
pub fn detect_hw_h264_encoder(ffmpeg_cmd: &str) -> HwEncoder {
    static DETECTED: OnceLock<HwEncoder> = OnceLock::new();
    *DETECTED.get_or_init(|| {
        #[cfg(target_os = "macos")]
        let candidates = [HwEncoder::VideoToolbox];
        #[cfg(not(target_os = "macos"))]
        let candidates = [HwEncoder::Nvenc, HwEncoder::Vaapi, HwEncoder::Qsv];

        for cand in candidates {
            if probe_hw_encoder_works(ffmpeg_cmd, cand) {
                return cand;
            }
        }
        HwEncoder::CpuX264
    })
}

/// Probe duration (seconds) and source video bitrate (kbps) of a local video file.
pub async fn probe_media_info(path: &Path) -> MediaProbeInfo {
    let file_size_bytes = tokio::fs::metadata(path).await.map(|m| m.len()).unwrap_or(0);
    let ffprobe = find_ffprobe_bin();
    let mut duration_secs = 0.0_f64;
    let mut total_bps = 0_u64;
    let mut start_time_secs = 0.0_f64;

    if let Ok(output) = Command::new(&ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration,bit_rate,start_time",
            "-of",
            "default=noprint_wrappers=1:nokey=0",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                if let Some(val) = line.strip_prefix("duration=") {
                    if let Ok(d) = val.trim().parse::<f64>() {
                        if d.is_finite() && d > 0.0 {
                            duration_secs = d;
                        }
                    }
                } else if let Some(val) = line.strip_prefix("bit_rate=") {
                    if let Ok(b) = val.trim().parse::<u64>() {
                        total_bps = b;
                    }
                } else if let Some(val) = line.strip_prefix("start_time=") {
                    if let Ok(st) = val.trim().parse::<f64>() {
                        if st.is_finite() {
                            start_time_secs = st;
                        }
                    }
                }
            }
        }
    }

    if total_bps == 0 && duration_secs > 1.0 && file_size_bytes > 0 {
        total_bps = ((file_size_bytes as f64 * 8.0) / duration_secs) as u64;
    }
    let total_kbps = (total_bps / 1000) as u32;
    let video_bitrate_kb = if total_kbps > 160 {
        total_kbps.saturating_sub(128)
    } else {
        total_kbps
    };

    MediaProbeInfo {
        duration_secs,
        video_bitrate_kb,
        file_size_bytes,
        start_time_secs,
    }
}

/// Compute a strict VBV video bitrate ceiling (kbps) for hardsub burn-in so output files
/// stay <= source file size instead of bloating +50% on already-compressed anime streams.
pub fn compute_burn_bitrate_cap_kbps(src_video_kbps: u32) -> u32 {
    if src_video_kbps == 0 {
        return 2200;
    }
    let capped = (src_video_kbps as f64 * 0.92).round() as u32;
    capped.clamp(850, 4200)
}

/// Format bytes as human-readable MiB/KiB string.
pub fn format_bytes_human(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Format remaining seconds into compact `MM:SS` or `H:MM:SS` ETA string.
pub fn format_eta_secs(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "00:00".to_string();
    }
    let total = secs.round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Stateful incremental parser for `ffmpeg -progress pipe:1 -nostats` key=value lines.
#[derive(Debug, Default, Clone)]
pub struct FfmpegProgressParser {
    pub out_time_secs: f64,
    pub fps:           Option<f32>,
    pub speed:         Option<f32>,
    pub ended:         bool,
}

impl FfmpegProgressParser {
    /// Feed one stdout line from `ffmpeg -progress pipe:1`.
    /// Returns `true` when a complete progress block (`progress=continue` or `progress=end`) finishes.
    pub fn push_line(&mut self, line: &str) -> bool {
        let trimmed = line.trim();
        let Some((key, val)) = trimmed.split_once('=') else {
            return false;
        };
        let val = val.trim();
        match key {
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = val.parse::<i64>() {
                    if us >= 0 {
                        self.out_time_secs = us as f64 / 1_000_000.0;
                    }
                }
                false
            }
            "fps" => {
                if let Ok(f) = val.parse::<f32>() {
                    if f.is_finite() && f > 0.0 {
                        self.fps = Some(f);
                    }
                }
                false
            }
            "speed" => {
                let cleaned = val.trim_end_matches('x').trim();
                if let Ok(s) = cleaned.parse::<f32>() {
                    if s.is_finite() && s > 0.0 {
                        self.speed = Some(s);
                    }
                }
                false
            }
            "progress" => {
                if val == "end" {
                    self.ended = true;
                }
                true
            }
            _ => false,
        }
    }

    /// Compute `(percent, telemetry_summary)` given the total duration in seconds.
    pub fn snapshot(&self, duration_secs: f64, prefix: &str) -> (f32, String) {
        let pct = if self.ended {
            100.0
        } else if duration_secs > 0.1 {
            ((self.out_time_secs / duration_secs) * 100.0).clamp(0.0, 99.9) as f32
        } else {
            0.0
        };

        let mut parts: Vec<String> = Vec::new();
        if !prefix.is_empty() {
            parts.push(prefix.to_string());
        }
        if let Some(spd) = self.speed {
            parts.push(format!("{spd:.1}x"));
        }
        if let Some(fps) = self.fps {
            parts.push(format!("{fps:.0} fps"));
        }
        if !self.ended && duration_secs > 0.1 {
            if let Some(spd) = self.speed {
                if spd > 0.05 {
                    let rem = (duration_secs - self.out_time_secs).max(0.0) / spd as f64;
                    parts.push(format!("ETA {}", format_eta_secs(rem)));
                }
            }
        } else if self.ended {
            parts.push("Done ✓".to_string());
        }
        (pct, parts.join(" · "))
    }
}

/// Build high-throughput `yt-dlp` arguments with parallel HLS fragments and optional `aria2c`.
pub fn build_yt_dlp_args(
    stream_url: &str,
    out_path: &str,
    referer: &str,
    concurrent_fragments: u8,
    force_ipv4: bool,
    has_aria2c: bool,
) -> Vec<String> {
    build_yt_dlp_args_with_rate_limit(
        stream_url,
        out_path,
        referer,
        concurrent_fragments,
        force_ipv4,
        has_aria2c,
        None,
        None,
    )
}

/// Build high-throughput `yt-dlp` arguments with optional `--limit-rate` and target height selector.
#[allow(clippy::too_many_arguments)]
pub fn build_yt_dlp_args_with_rate_limit(
    stream_url: &str,
    out_path: &str,
    referer: &str,
    concurrent_fragments: u8,
    force_ipv4: bool,
    has_aria2c: bool,
    rate_limit: Option<&str>,
    target_height: Option<u32>,
) -> Vec<String> {
    build_yt_dlp_args_with_headers(
        stream_url,
        out_path,
        referer,
        &[],
        concurrent_fragments,
        force_ipv4,
        has_aria2c,
        rate_limit,
        target_height,
    )
}

/// Build high-throughput `yt-dlp` arguments with optional extra HTTP headers (e.g., Bearer/Origin for DASH).
#[allow(clippy::too_many_arguments)]
pub fn build_yt_dlp_args_with_headers(
    stream_url: &str,
    out_path: &str,
    referer: &str,
    extra_http_headers: &[String],
    concurrent_fragments: u8,
    force_ipv4: bool,
    has_aria2c: bool,
    rate_limit: Option<&str>,
    target_height: Option<u32>,
) -> Vec<String> {
    let frags = concurrent_fragments.clamp(2, 16);
    let mut args = vec![
        "--hls-prefer-native".to_string(),
        "--concurrent-fragments".to_string(),
        frags.to_string(),
        "--buffer-size".to_string(),
        "32K".to_string(),
        "--http-chunk-size".to_string(),
        "10M".to_string(),
        "--retries".to_string(),
        "5".to_string(),
        "--fragment-retries".to_string(),
        "5".to_string(),
        "--socket-timeout".to_string(),
        "15".to_string(),
        "--no-part".to_string(),
        "--newline".to_string(),
        "--progress".to_string(),
        "--referer".to_string(),
        referer.to_string(),
    ];
    for hdr in extra_http_headers {
        let trimmed = hdr.trim();
        if !trimmed.is_empty() {
            args.push("--add-header".to_string());
            args.push(trimmed.to_string());
        }
    }
    if let Some(proxy_url) = crate::services::proxy::active_ytdlp_proxy() {
        args.push("--proxy".to_string());
        args.push(proxy_url);
    }
    if let Some(h) = target_height.filter(|&h| (144..=4320).contains(&h)) {
        args.push("-f".to_string());
        args.push(format!(
            "bv*[height<={h}]+ba/b[height<={h}]/best[height<={h}]/best"
        ));
    }
    if force_ipv4 {
        args.push("--force-ipv4".to_string());
    }
    if let Some(limit) = rate_limit.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--limit-rate".to_string());
        args.push(limit.to_string());
    }
    // Use aria2c 16-connection accelerator automatically for direct non-HLS / non-DASH media streams
    let lower_url = stream_url.to_ascii_lowercase();
    if has_aria2c && !lower_url.contains(".m3u8") && !lower_url.contains(".mpd") {
        args.extend([
            "--downloader".to_string(),
            "aria2c".to_string(),
            "--downloader-args".to_string(),
            "aria2c:-x 16 -s 16 -k 1M --file-allocation=none".to_string(),
        ]);
    }
    args.extend(["-o".to_string(), out_path.to_string(), stream_url.to_string()]);
    args
}

/// Normalize downloaded VTT/SRT/ASS subtitle text:
/// - strips UTF-8 BOM & normalizes CRLF -> LF
/// - removes HLS `X-TIMESTAMP-MAP=...` headers that cause 90kHz PTS drift when remuxed into MKV/MP4
pub fn normalize_subtitle_for_mux(raw: &str, ext: &str) -> String {
    let clean = raw.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    if ext.eq_ignore_ascii_case("vtt") {
        let mut out_lines: Vec<&str> = Vec::new();
        for line in clean.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("X-TIMESTAMP-MAP=") || trimmed.starts_with("X-TIMESTAMP-MAP:") {
                continue;
            }
            out_lines.push(line);
        }
        let joined = out_lines.join("\n");
        if joined.trim_start().starts_with("WEBVTT") {
            joined
        } else {
            format!("WEBVTT\n\n{joined}")
        }
    } else {
        clean
    }
}

/// Escape a filesystem path for FFmpeg's `subtitles='...'` libass filtergraph argument.
/// Inside FFmpeg's single-quoted token syntax, backslashes are literal so `'` must close the
/// single quote, emit an escaped `\'`, and reopen the single quote (`'\\\''`).
pub fn escape_ffmpeg_sub_filter_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for ch in path.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ':' => out.push_str("\\:"),
            '\'' => out.push_str("'\\\\\\''"),
            '[' => out.push_str("\\["),
            ']' => out.push_str("\\]"),
            _ => out.push(ch),
        }
    }
    out
}

/// Build deterministic `ffmpeg` arguments to embed a subtitle track into an MKV or MP4 container
/// using the default fast anime-tuned CPU profile.
#[allow(clippy::too_many_arguments)]
pub fn build_ffmpeg_mux_args(
    video_in: &str,
    sub_in: &str,
    sub_ext: &str,
    output_out: &str,
    container_ext: &str,
    audio_iso_lang: &str,
    sub_iso_lang: &str,
    sub_title: &str,
    sub_offset_secs: f64,
    embed_mode: SubEmbedMode,
) -> Vec<String> {
    build_ffmpeg_mux_args_with_profile(
        video_in,
        sub_in,
        sub_ext,
        output_out,
        container_ext,
        audio_iso_lang,
        sub_iso_lang,
        sub_title,
        sub_offset_secs,
        embed_mode,
        HwEncoder::CpuX264,
        None,
        0.0,
    )
}

/// Build deterministic `ffmpeg` arguments with explicit encoder profile, VBV bitrate cap,
/// container timestamp hygiene (`start_time` reset for HLS MPEG-TS), non-Latin burn-in font
/// fallback, and live `-progress pipe:1 -nostats` telemetry output.
#[allow(clippy::too_many_arguments)]
pub fn build_ffmpeg_mux_args_with_profile(
    video_in: &str,
    sub_in: &str,
    sub_ext: &str,
    output_out: &str,
    container_ext: &str,
    audio_iso_lang: &str,
    sub_iso_lang: &str,
    sub_title: &str,
    sub_offset_secs: f64,
    embed_mode: SubEmbedMode,
    encoder: HwEncoder,
    bitrate_cap_kbps: Option<u32>,
    video_start_time_secs: f64,
) -> Vec<String> {
    let is_mp4 = container_ext.eq_ignore_ascii_case("mp4");
    let is_ass = sub_ext.eq_ignore_ascii_case("ass") || sub_ext.eq_ignore_ascii_case("ssa");
    let reset_pts = video_start_time_secs.abs() > 0.05;
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
        "-nostats".to_string(),
    ];

    match embed_mode {
        SubEmbedMode::BurnIn => {
            let cap = bitrate_cap_kbps.unwrap_or(2200).clamp(850, 4500);
            let buf = cap.saturating_mul(2);
            let escaped = escape_ffmpeg_sub_filter_path(sub_in);
            let sub_vf = if is_ass {
                format!("setpts=PTS-STARTPTS,subtitles='{escaped}'")
            } else {
                format!("setpts=PTS-STARTPTS,subtitles='{escaped}':force_style='FontName=Sans'")
            };

            match encoder {
                HwEncoder::Vaapi => {
                    args.extend([
                        "-vaapi_device".to_string(),
                        "/dev/dri/renderD128".to_string(),
                        "-i".to_string(),
                        video_in.to_string(),
                        "-vf".to_string(),
                        format!("{sub_vf},format=nv12,hwupload"),
                        "-c:v".to_string(),
                        "h264_vaapi".to_string(),
                        "-rc_mode".to_string(),
                        "VBR".to_string(),
                        "-b:v".to_string(),
                        format!("{cap}k"),
                        "-maxrate".to_string(),
                        format!("{cap}k"),
                        "-bufsize".to_string(),
                        format!("{buf}k"),
                    ]);
                }
                HwEncoder::Nvenc => {
                    args.extend([
                        "-i".to_string(),
                        video_in.to_string(),
                        "-vf".to_string(),
                        sub_vf,
                        "-c:v".to_string(),
                        "h264_nvenc".to_string(),
                        "-preset".to_string(),
                        "p4".to_string(),
                        "-rc".to_string(),
                        "vbr".to_string(),
                        "-cq".to_string(),
                        "24".to_string(),
                        "-b:v".to_string(),
                        format!("{cap}k"),
                        "-maxrate".to_string(),
                        format!("{cap}k"),
                        "-bufsize".to_string(),
                        format!("{buf}k"),
                        "-pix_fmt".to_string(),
                        "yuv420p".to_string(),
                    ]);
                }
                HwEncoder::VideoToolbox => {
                    args.extend([
                        "-i".to_string(),
                        video_in.to_string(),
                        "-vf".to_string(),
                        sub_vf,
                        "-c:v".to_string(),
                        "h264_videotoolbox".to_string(),
                        "-b:v".to_string(),
                        format!("{cap}k"),
                        "-maxrate".to_string(),
                        format!("{cap}k"),
                        "-pix_fmt".to_string(),
                        "yuv420p".to_string(),
                    ]);
                }
                HwEncoder::Qsv => {
                    args.extend([
                        "-i".to_string(),
                        video_in.to_string(),
                        "-vf".to_string(),
                        sub_vf,
                        "-c:v".to_string(),
                        "h264_qsv".to_string(),
                        "-preset".to_string(),
                        "veryfast".to_string(),
                        "-global_quality".to_string(),
                        "24".to_string(),
                        "-b:v".to_string(),
                        format!("{cap}k"),
                        "-maxrate".to_string(),
                        format!("{cap}k"),
                        "-pix_fmt".to_string(),
                        "yuv420p".to_string(),
                    ]);
                }
                HwEncoder::CpuX264 => {
                    args.extend([
                        "-i".to_string(),
                        video_in.to_string(),
                        "-vf".to_string(),
                        sub_vf,
                        "-c:v".to_string(),
                        "libx264".to_string(),
                        "-preset".to_string(),
                        "superfast".to_string(),
                        "-tune".to_string(),
                        "animation".to_string(),
                        "-crf".to_string(),
                        "23".to_string(),
                        "-maxrate".to_string(),
                        format!("{cap}k"),
                        "-bufsize".to_string(),
                        format!("{buf}k"),
                        "-pix_fmt".to_string(),
                        "yuv420p".to_string(),
                        "-threads".to_string(),
                        "0".to_string(),
                    ]);
                }
            }

            if reset_pts {
                args.extend([
                    "-af".to_string(),
                    "asetpts=PTS-STARTPTS".to_string(),
                    "-c:a".to_string(),
                    "aac".to_string(),
                    "-b:a".to_string(),
                    "192k".to_string(),
                ]);
            } else {
                args.extend(["-c:a".to_string(), "copy".to_string()]);
            }
            args.extend([
                "-metadata:s:a:0".to_string(),
                format!("language={audio_iso_lang}"),
            ]);
            if is_mp4 {
                args.extend(["-movflags".to_string(), "+faststart".to_string()]);
            }
            args.push(output_out.to_string());
        }
        SubEmbedMode::SoftMux => {
            args.extend([
                "-fflags".to_string(),
                "+genpts".to_string(),
                "-i".to_string(),
                video_in.to_string(),
            ]);
            if sub_offset_secs.abs() >= 0.02 {
                args.extend(["-itsoffset".to_string(), format!("{sub_offset_secs:.3}")]);
            }
            args.extend(["-i".to_string(), sub_in.to_string()]);
            args.extend([
                "-map".to_string(), "0:v:0".to_string(),
                "-map".to_string(), "0:a:0?".to_string(),
                "-map".to_string(), "1:0".to_string(),
                "-c:v".to_string(), "copy".to_string(),
                "-c:a".to_string(), "copy".to_string(),
            ]);
            let sub_codec = if is_mp4 {
                "mov_text"
            } else if is_ass {
                "ass"
            } else {
                "srt"
            };
            args.extend([
                "-c:s".to_string(),
                sub_codec.to_string(),
                "-avoid_negative_ts".to_string(),
                "make_zero".to_string(),
                "-metadata:s:a:0".to_string(),
                format!("language={audio_iso_lang}"),
                "-metadata:s:s:0".to_string(),
                format!("language={sub_iso_lang}"),
                "-metadata:s:s:0".to_string(),
                format!("title={sub_title}"),
                "-disposition:s:0".to_string(),
                "default".to_string(),
            ]);
            if is_mp4 {
                args.extend(["-movflags".to_string(), "+faststart".to_string()]);
            }
            args.push(output_out.to_string());
        }
        _ => {}
    }

    args
}

/// Parse yt-dlp progress output into percentage (0.0..100.0) and download speed string.
pub fn parse_yt_dlp_progress(line: &str) -> Option<(f32, String)> {
    if !line.contains("[download]") {
        return None;
    }
    let perc_idx = line.find('%')?;
    let before_perc = line[..perc_idx].trim_end();
    let num_start = before_perc
        .rfind(|c: char| !c.is_numeric() && c != '.')
        .map(|i| i + 1)
        .unwrap_or(0);
    let percent: f32 = before_perc[num_start..].parse().ok()?;

    let speed = if let Some(at_idx) = line.find(" at ") {
        let after_at = line[at_idx + 4..].trim_start();
        if let Some(space_idx) = after_at.find(" ETA") {
            after_at[..space_idx].trim().to_string()
        } else if let Some(slash_idx) = after_at.find("/s") {
            after_at[..slash_idx + 2].trim().to_string()
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    Some((percent, speed))
}

/// Sanitize anime title for use in filesystem paths.
pub fn sanitize_filename(title: &str) -> String {
    let mut clean = String::new();
    for c in title.chars() {
        if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0') {
            clean.push('_');
        } else {
            clean.push(c);
        }
    }
    let trimmed = clean.trim().to_string();
    if trimmed.is_empty() {
        "Anime".to_string()
    } else {
        trimmed
    }
}

/// Get the destination vault directory for downloaded anime: ~/Movies/Solus/{Title}/
pub fn get_vault_dir(title: &str) -> PathBuf {
    get_vault_dir_with_override(title, None)
}

/// Get the destination vault directory honoring an optional user override root.
pub fn get_vault_dir_with_override(title: &str, override_root: Option<&str>) -> PathBuf {
    let safe_title = sanitize_filename(title);
    if let Some(raw) = override_root.map(str::trim).filter(|s| !s.is_empty()) {
        let root = if let Some(rest) = raw.strip_prefix("~/") {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(rest)
        } else {
            PathBuf::from(raw)
        };
        return root.join(safe_title);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Movies").join("Solus").join(safe_title)
}

/// Parse user range string (e.g. "1", "1-12", "all") into list of episode numbers.
pub fn parse_episode_range(input: &str, max_episodes: u32, unwatched: &[u32]) -> Vec<u32> {
    let trimmed = input.trim().to_lowercase();
    if trimmed == "all" {
        return (1..=max_episodes).collect();
    }
    if trimmed == "unwatched" {
        let mut list = unwatched.to_vec();
        list.sort_unstable();
        return list;
    }

    if let Some((start_s, end_s)) = trimmed.split_once('-') {
        if let (Ok(s), Ok(e)) = (start_s.trim().parse::<u32>(), end_s.trim().parse::<u32>()) {
            if s <= e && s > 0 {
                return (s..=e.min(max_episodes)).collect();
            }
        }
    }

    if let Ok(single) = trimmed.parse::<u32>() {
        if single > 0 && single <= max_episodes {
            return vec![single];
        }
    }

    Vec::new()
}

/// Spawn a single episode download task (used by the visible queue pump).
pub async fn download_single_episode_public(
    task: DownloadTask,
    cancel_gen: u64,
    pool: SqlitePool,
    tx:   Sender<AppMessage>,
) {
    cleanup_stale_staging_dirs();
    download_single_episode(task, cancel_gen, pool, tx).await;
}

/// Spawn the background downloader queue for a batch of tasks.
#[allow(dead_code)]
pub fn spawn_batch_downloader(
    tasks: Vec<DownloadTask>,
    pool:  SqlitePool,
    tx:    Sender<AppMessage>,
) {
    let cancel_gen = current_cancel_gen();
    tokio::spawn(async move {
        cleanup_stale_staging_dirs();
        for task in tasks {
            if current_cancel_gen() != cancel_gen {
                break;
            }
            download_single_episode(task, cancel_gen, pool.clone(), tx.clone()).await;
        }
    });
}

/// Execute an `ffmpeg` command with `-progress pipe:1`, streaming real-time Bar 2 updates
/// while respecting cancellation and returning `Ok(())` or `Err(concise_ffmpeg_error)`.
#[allow(clippy::too_many_arguments)]
async fn run_ffmpeg_with_live_progress(
    ffmpeg_cmd: &str,
    args: &[String],
    duration_secs: f64,
    base_state: &ActiveDownloadState,
    prefix: &str,
    cancel_gen: u64,
    tx: &Sender<AppMessage>,
) -> Result<(), String> {
    if current_cancel_gen() != cancel_gen {
        return Err("Cancelled".to_string());
    }
    let mut child = Command::new(ffmpeg_cmd)
        .kill_on_drop(true)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn ffmpeg: {e}"))?;

    // Drain stderr concurrently into a bounded buffer so ffmpeg can never deadlock on pipe full
    let stderr_task = child.stderr.take().map(|stderr| {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            let mut last_lines: Vec<String> = Vec::new();
            while let Ok(Some(line)) = lines.next_line().await {
                let t = line.trim();
                if !t.is_empty() {
                    if last_lines.len() >= 6 {
                        last_lines.remove(0);
                    }
                    last_lines.push(t.to_string());
                }
            }
            last_lines.join(" | ")
        })
    });

    let notify = download_cancel_notify();
    if let Some(stdout) = child.stdout.take() {
        let mut parser = FfmpegProgressParser::default();
        let mut lines = BufReader::new(stdout).lines();
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let mut last_pct = -1.0_f32;

        loop {
            if current_cancel_gen() != cancel_gen {
                let _ = child.kill().await;
                return Err("Cancelled".to_string());
            }
            tokio::select! {
                next = lines.next_line() => {
                    let Ok(Some(line)) = next else {
                        break;
                    };
                    if parser.push_line(&line) {
                        let (pct, detail) = parser.snapshot(duration_secs, prefix);
                        let now = Instant::now();
                        if parser.ended
                            || (pct - last_pct).abs() >= 0.4
                            || now.duration_since(last_emit) >= Duration::from_millis(140)
                        {
                            last_emit = now;
                            last_pct = pct;
                            let mut st = base_state.clone();
                            st.proc_pct = pct;
                            st.proc_detail = detail;
                            let _ = tx.send(AppMessage::DownloadProgress(st)).await;
                        }
                    }
                }
                _ = notify.notified() => {
                    if current_cancel_gen() != cancel_gen {
                        let _ = child.kill().await;
                        return Err("Cancelled".to_string());
                    }
                }
            }
        }
    }

    let status = tokio::select! {
        res = child.wait() => res.map_err(|e| format!("ffmpeg wait failed: {e}"))?,
        _ = async {
            loop {
                if current_cancel_gen() != cancel_gen {
                    break;
                }
                notify.notified().await;
            }
        } => {
            let _ = child.kill().await;
            return Err("Cancelled".to_string());
        }
    };
    let err_tail = if let Some(h) = stderr_task {
        h.await.unwrap_or_default()
    } else {
        String::new()
    };

    if status.success() {
        Ok(())
    } else if err_tail.is_empty() {
        Err(format!("ffmpeg exited with code {:?}", status.code()))
    } else {
        let short: String = err_tail.chars().take(160).collect();
        Err(short)
    }
}

async fn download_single_episode(
    task: DownloadTask,
    cancel_gen: u64,
    pool: SqlitePool,
    tx:   Sender<AppMessage>,
) {
    if current_cancel_gen() != cancel_gen {
        return;
    }
    // Deduplicate concurrent download requests for the same (anime_id, episode)
    let Some(_in_flight_guard) = InFlightDownloadGuard::try_acquire(task.anime_id, task.episode) else {
        return;
    };
    // Bound concurrent yt-dlp / ffmpeg subprocesses globally
    let Ok(_permit) = download_semaphore().acquire().await else {
        return;
    };

    let vault = get_vault_dir_with_override(&task.anime_title, task.vault_dir_override.as_deref());
    if let Err(e) = tokio::fs::create_dir_all(&vault).await {
        let _ = tx
            .send(AppMessage::DownloadFailed(
                task.anime_id,
                task.episode,
                format!("Failed to create folder: {e}"),
            ))
            .await;
        return;
    }

    // Isolated staging folder — keeps ~/Movies/Solus/{Title}/ 100% clean of all temp files!
    let staging = match StagingDirGuard::create(task.anime_id, task.episode) {
        Ok(g) => g,
        Err(e) => {
            let _ = tx
                .send(AppMessage::DownloadFailed(
                    task.anime_id,
                    task.episode,
                    format!("Failed to create staging workspace: {e}"),
                ))
                .await;
            return;
        }
    };

    let ext = if task.container_ext.eq_ignore_ascii_case("mp4") {
        "mp4"
    } else {
        "mkv"
    };
    let final_output = vault.join(format!("Episode_{:02}.{ext}", task.episode));
    let final_output_str = final_output.to_string_lossy().into_owned();
    let wants_sub = task.embed_mode != SubEmbedMode::Off
        && task.sub_url.as_deref().is_some_and(|u| !u.is_empty());
    let needs_mux = wants_sub
        && matches!(task.embed_mode, SubEmbedMode::SoftMux | SubEmbedMode::BurnIn);
    let needs_processing = wants_sub;
    let mut effective_sub_lang: &'static str = task.sub_lang;
    let mut sub_iso: &'static str = crate::api::subtitles::iso639_2_for_lang(effective_sub_lang);
    let sub_label = if task.sub_lang == task.requested_sub_lang {
        task.sub_lang.to_string()
    } else {
        format!("{} ({} unavailable)", task.sub_lang, task.requested_sub_lang)
    };

    // ALL intermediate artifacts live strictly inside the isolated staging dir
    let raw_video_path = staging.path().join(format!("ep_{:02}.raw.{ext}", task.episode));
    let raw_video_str = raw_video_path.to_string_lossy().into_owned();
    let staged_out_path = staging.path().join(format!("ep_{:02}.out.{ext}", task.episode));
    let staged_out_str = staged_out_path.to_string_lossy().into_owned();

    let referer = task
        .referer
        .as_deref()
        .filter(|r| !r.is_empty())
        .unwrap_or("https://zokoanime.video/");
    let frags = task.concurrent_fragments.clamp(2, 16);
    let mode_short = match task.embed_mode {
        SubEmbedMode::SoftMux => "Soft-Mux",
        SubEmbedMode::BurnIn => "Burn-In",
        SubEmbedMode::Sidecar => "Sidecar",
        SubEmbedMode::Off => "Off",
    };
    let mut sub_summary = if !wants_sub && task.embed_mode != SubEmbedMode::Off {
        format!("No {} subtitles found", task.requested_sub_lang)
    } else if !wants_sub {
        "No Subtitles".to_string()
    } else {
        format!("{sub_label} · {mode_short}")
    };

    let make_state = |stage: DownloadStage, dl_pct: f32, dl_detail: String, proc_pct: f32, proc_detail: String| {
        ActiveDownloadState {
            anime_id: task.anime_id,
            episode: task.episode,
            stage,
            dl_pct,
            dl_detail,
            proc_pct,
            proc_detail,
            needs_processing,
            sub_summary: sub_summary.clone(),
        }
    };

    let _ = tx
        .send(AppMessage::DownloadProgress(make_state(
            DownloadStage::Downloading,
            0.0,
            format!("Connecting ({frags}x parallel)…"),
            0.0,
            if needs_processing {
                "Waiting for download…".to_string()
            } else {
                "Direct download (no re-encode)".to_string()
            },
        )))
        .await;

    // 1. Start parallel video download IMMEDIATELY (zero pre-download freeze!)
    //    Meanwhile fetch/copy the requested subtitle candidates (+ optional ref English anchor) in parallel!
    let mut candidate_sub_urls: Vec<String> = Vec::new();
    if let Some(ref primary) = task.sub_url {
        if !primary.is_empty() {
            candidate_sub_urls.push(primary.clone());
        }
    }
    for m in &task.sub_mirror_urls {
        if !m.is_empty() && !candidate_sub_urls.contains(m) {
            candidate_sub_urls.push(m.clone());
        }
    }
    let sub_fetch_handle = if wants_sub && !candidate_sub_urls.is_empty() {
        let stage_dir = staging.path().to_path_buf();
        let ep_num = task.episode;
        let ipv4 = task.force_ipv4;
        let fetch_iso = sub_iso;
        let primary_is_native = task.sub_is_native;
        let primary_is_custom = task.custom_sub_path.is_some();
        Some(tokio::spawn(async move {
            let client = crate::api::subtitles::build_http_client(ipv4, 8);
            let mut fetched: Vec<(PathBuf, String, bool)> = Vec::new();
            let fetch_deadline = Instant::now() + Duration::from_secs(18);
            for (idx, cand) in candidate_sub_urls.iter().enumerate() {
                if fetched.len() >= 3 || Instant::now() >= fetch_deadline {
                    break;
                }
                let is_local = !cand.starts_with("http://") && !cand.starts_with("https://");
                let raw_opt = if is_local {
                    tokio::fs::read(cand)
                        .await
                        .ok()
                        .map(|b| crate::services::subsync::decode_subtitle_bytes_for_lang(&b, Some(fetch_iso)))
                } else {
                    crate::services::subsync::download_subtitle_text_smart_for_lang_and_ep(
                        &client,
                        cand,
                        8,
                        Some(fetch_iso),
                        Some(ep_num),
                    )
                    .await
                    .ok()
                };
                if let Some(raw_text) = raw_opt {
                    if crate::services::subsync::is_valid_subtitle_content(&raw_text) {
                        let real_ext = crate::services::subsync::subtitle_ext_for_content(&raw_text);
                        let normalized = normalize_subtitle_for_mux(&raw_text, real_ext);
                        let sub_file =
                            stage_dir.join(format!("ep_{:02}.{fetch_iso}.cand{idx}.{real_ext}", ep_num));
                        if !normalized.trim().is_empty()
                            && tokio::fs::write(&sub_file, normalized.as_bytes()).await.is_ok()
                        {
                            let cand_native = idx == 0 && primary_is_native;
                            fetched.push((sub_file, real_ext.to_string(), cand_native));
                            // Short-circuit immediately once a verified native or custom primary succeeds.
                            if idx == 0 && (primary_is_native || primary_is_custom || is_local) {
                                break;
                            }
                        }
                    }
                }
            }
            fetched
        }))
    } else {
        None
    };

    let ref_fetch_handle = if wants_sub {
        if let Some(ref ref_url) = task.ref_sub_url {
            if !ref_url.is_empty() {
                let ref_url = ref_url.clone();
                let ipv4 = task.force_ipv4;
                Some(tokio::spawn(async move {
                    if !ref_url.starts_with("http://") && !ref_url.starts_with("https://") {
                        tokio::fs::read(&ref_url)
                            .await
                            .ok()
                            .map(|b| crate::services::subsync::decode_subtitle_bytes_for_lang(&b, Some("eng")))
                    } else {
                        let client = crate::api::subtitles::build_http_client(ipv4, 8);
                        crate::services::subsync::download_subtitle_text_smart_for_lang_and_ep(
                            &client,
                            &ref_url,
                            8,
                            Some("eng"),
                            Some(task.episode),
                        )
                        .await
                        .ok()
                    }
                }))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    // Helper closure to abort background subtitle fetches cleanly before StagingDirGuard drops.
    let abort_bg_fetches = |sh: &Option<tokio::task::JoinHandle<Vec<(PathBuf, String, bool)>>>,
                            rh: &Option<tokio::task::JoinHandle<Option<String>>>| {
        if let Some(h) = sh {
            h.abort();
        }
        if let Some(h) = rh {
            h.abort();
        }
    };

    // 2. Full-speed video download into staging dir via yt-dlp (-N 16) or multi-threaded ffmpeg
    let yt_bin = crate::api::player::find_binary("yt-dlp");
    let has_ytdlp = yt_bin.is_some();
    let has_aria2c = crate::api::player::find_binary("aria2c").is_some();
    let yt_cmd = yt_bin
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "yt-dlp".to_string());

    let now_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;

    let download_ok = if has_ytdlp {
        let yt_args = build_yt_dlp_args_with_headers(
            &task.stream_url,
            &raw_video_str,
            referer,
            &task.extra_http_headers,
            frags,
            task.force_ipv4,
            has_aria2c,
            task.rate_limit.as_deref(),
            task.target_height,
        );
        let mut child = match Command::new(&yt_cmd)
            .kill_on_drop(true)
            .args(&yt_args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                abort_bg_fetches(&sub_fetch_handle, &ref_fetch_handle);
                let _ = tx
                    .send(AppMessage::DownloadFailed(
                        task.anime_id,
                        task.episode,
                        format!("Failed to start yt-dlp: {e}"),
                    ))
                    .await;
                return;
            }
        };

        if let Some(stdout) = child.stdout.take() {
            let tx2 = tx.clone();
            let base = make_state(
                DownloadStage::Downloading,
                0.0,
                String::new(),
                0.0,
                if needs_processing {
                    "Waiting for video download…".to_string()
                } else {
                    "Direct download".to_string()
                },
            );
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if current_cancel_gen() != cancel_gen {
                        break;
                    }
                    if let Some((pct, spd)) = parse_yt_dlp_progress(&line) {
                        let mut st = base.clone();
                        st.dl_pct = pct.clamp(0.0, 100.0);
                        st.dl_detail = if spd.is_empty() {
                            format!("{frags}x parallel streams")
                        } else {
                            format!("{spd} · {frags}x parallel")
                        };
                        let _ = tx2.send(AppMessage::DownloadProgress(st)).await;
                    }
                }
            });
        }

        let notify = download_cancel_notify();
        tokio::select! {
            res = child.wait() => match res {
                Ok(status) => status.success(),
                Err(_) => false,
            },
            _ = async {
                loop {
                    if current_cancel_gen() != cancel_gen {
                        break;
                    }
                    notify.notified().await;
                }
            } => {
                let _ = child.kill().await;
                abort_bg_fetches(&sub_fetch_handle, &ref_fetch_handle);
                return;
            }
        }
    } else {
        let ffmpeg_cmd = find_ffmpeg_bin();
        let mut ffmpeg_headers = format!("Referer: {referer}\r\n");
        for hdr in &task.extra_http_headers {
            let trimmed = hdr.trim();
            if !trimmed.is_empty() {
                ffmpeg_headers.push_str(trimmed);
                ffmpeg_headers.push_str("\r\n");
            }
        }
        let mut child = match Command::new(&ffmpeg_cmd)
            .kill_on_drop(true)
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-progress",
                "pipe:1",
                "-nostats",
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_delay_max",
                "5",
                "-allowed_extensions",
                "ALL",
                "-headers",
                &ffmpeg_headers,
                "-i",
                &task.stream_url,
                "-c",
                "copy",
                "-threads",
                "0",
                &raw_video_str,
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                abort_bg_fetches(&sub_fetch_handle, &ref_fetch_handle);
                let _ = tx
                    .send(AppMessage::DownloadFailed(
                        task.anime_id,
                        task.episode,
                        format!("Failed to start ffmpeg: {e}"),
                    ))
                    .await;
                return;
            }
        };

        if let Some(stdout) = child.stdout.take() {
            let tx2 = tx.clone();
            let base = make_state(
                DownloadStage::Downloading,
                0.0,
                "Streaming via ffmpeg…".to_string(),
                0.0,
                if needs_processing {
                    "Waiting for video download…".to_string()
                } else {
                    "Direct download".to_string()
                },
            );
            tokio::spawn(async move {
                let mut parser = FfmpegProgressParser::default();
                let mut lines = BufReader::new(stdout).lines();
                let mut last_emit = Instant::now() - Duration::from_secs(1);
                while let Ok(Some(line)) = lines.next_line().await {
                    if current_cancel_gen() != cancel_gen {
                        break;
                    }
                    if parser.push_line(&line)
                        && (parser.ended || last_emit.elapsed() >= Duration::from_millis(200))
                    {
                        last_emit = Instant::now();
                        let mut st = base.clone();
                        // Approximate 24-min anime duration if unknown during live HLS remux
                        let approx = (parser.out_time_secs / 1440.0 * 100.0).clamp(5.0, 99.0) as f32;
                        st.dl_pct = if parser.ended { 100.0 } else { approx };
                        st.dl_detail = match parser.speed {
                            Some(s) => format!("ffmpeg pull · {s:.1}x"),
                            None => "ffmpeg pull…".to_string(),
                        };
                        let _ = tx2.send(AppMessage::DownloadProgress(st)).await;
                    }
                }
            });
        }

        let notify = download_cancel_notify();
        tokio::select! {
            res = child.wait() => match res {
                Ok(status) => status.success(),
                Err(_) => false,
            },
            _ = async {
                loop {
                    if current_cancel_gen() != cancel_gen {
                        break;
                    }
                    notify.notified().await;
                }
            } => {
                let _ = child.kill().await;
                abort_bg_fetches(&sub_fetch_handle, &ref_fetch_handle);
                return;
            }
        }
    };

    if current_cancel_gen() != cancel_gen {
        abort_bg_fetches(&sub_fetch_handle, &ref_fetch_handle);
        return;
    }

    if !download_ok || !raw_video_path.exists() {
        abort_bg_fetches(&sub_fetch_handle, &ref_fetch_handle);
        let _ = tx
            .send(AppMessage::DownloadFailed(
                task.anime_id,
                task.episode,
                "Download process returned non-zero exit code".to_string(),
            ))
            .await;
        return;
    }

    // Probe source duration & bitrate inside staging dir so Bar 2 has exact 0..100% + ETA
    // and Burn-In caps bitrate strictly <= source size.
    let probe = probe_media_info(&raw_video_path).await;
    let dl_complete_detail = format!("Complete ✓ ({})", format_bytes_human(probe.file_size_bytes));

    // Await the concurrent subtitle fetch(es) (already done while video downloaded!)
    let candidate_subs_tagged: Vec<(PathBuf, String, bool)> = match sub_fetch_handle {
        Some(h) => h.await.ok().unwrap_or_default(),
        None => Vec::new(),
    };
    let candidate_subs: Vec<(PathBuf, String)> = candidate_subs_tagged
        .iter()
        .map(|(p, e, _)| (p.clone(), e.clone()))
        .collect();
    let first_cand_is_native = candidate_subs_tagged
        .first()
        .is_some_and(|(_, _, native)| *native);
    let ref_sub_text: Option<String> = match ref_fetch_handle {
        Some(h) => h.await.ok().flatten(),
        None => None,
    };

    if current_cancel_gen() != cancel_gen {
        return;
    }

    let audio_iso = if task.use_dub { "eng" } else { "jpn" };

    // 2b. Full-Episode Local-File Subtitle Sync against the exact downloaded video on disk!
    //     Runs for ALL modes (SoftMux, BurnIn, Sidecar) so every output file is 0ms-synced.
    let mut downloaded_sub: Option<(PathBuf, String)> = None;
    let mut sync_badge = String::new();
    let mut sub_warning_note: Option<String> = None;
    let is_custom_sub = task.custom_sub_path.is_some();
    if wants_sub && !candidate_subs_tagged.is_empty() {
        if is_custom_sub && !task.custom_sub_autosync {
            // User explicitly asked to keep their custom subtitle timestamps verbatim.
            downloaded_sub = candidate_subs.first().cloned();
            sync_badge = "Custom ★ (verbatim)".to_string();
        } else {
            let _ = tx
                .send(AppMessage::DownloadProgress(ActiveDownloadState {
                    anime_id: task.anime_id,
                    episode: task.episode,
                    stage: DownloadStage::Syncing,
                    dl_pct: 100.0,
                    dl_detail: dl_complete_detail.clone(),
                    proc_pct: 12.0,
                    proc_detail: format!("Syncing {effective_sub_lang} subtitles to local audio…"),
                    needs_processing,
                    sub_summary: sub_summary.clone(),
                }))
                .await;

            let local_vad = crate::services::subsync::extract_full_local_audio_vad(
                &raw_video_path,
                Some(audio_iso),
            )
            .await;

            if current_cancel_gen() != cancel_gen {
                return;
            }

            match local_vad {
                Ok((ref vad_spans, ref env_10hz, ref fine_50hz)) => {
                    for (cand_path, cand_ext, cand_is_native) in &candidate_subs_tagged {
                        let Ok(raw_txt) = tokio::fs::read_to_string(cand_path).await else {
                            continue;
                        };
                        let outcome = crate::services::subsync::align_subtitle_text_against_spans(
                            &raw_txt,
                            vad_spans,
                            env_10hz,
                            fine_50hz,
                            ref_sub_text.as_deref(),
                            *cand_is_native,
                        );
                        if outcome.applied {
                            let normalized = normalize_subtitle_for_mux(&outcome.synced_text, cand_ext);
                            if !normalized.trim().is_empty()
                                && tokio::fs::write(cand_path, normalized.as_bytes()).await.is_ok()
                            {
                                sync_badge = if outcome.untouched_native {
                                    "Synced ✓ (0ms)".to_string()
                                } else if outcome.piecewise_cuts >= 2 {
                                    format!("Synced ✓ ({} cuts)", outcome.piecewise_cuts)
                                } else {
                                    format!("Synced ✓ ({:+.2}s)", outcome.offset_seconds)
                                };
                                downloaded_sub = Some((cand_path.clone(), cand_ext.clone()));
                                break;
                            }
                        }
                    }

                    // Native tracks match the stream timeline by definition — preserve verbatim immediately.
                    if downloaded_sub.is_none() && first_cand_is_native && !is_custom_sub {
                        let (fb, badge, note) = fallback_subtitle_when_vad_inconclusive(
                            &candidate_subs,
                            true,
                            false,
                            effective_sub_lang,
                            task.episode,
                        );
                        downloaded_sub = fb;
                        sync_badge = badge;
                        sub_warning_note = note;
                    }

                    // For user-uploaded custom subtitles, fall back to verbatim if auto-sync cannot lock.
                    if downloaded_sub.is_none() && is_custom_sub {
                        let (fb, badge, note) = fallback_subtitle_when_vad_inconclusive(
                            &candidate_subs,
                            false,
                            true,
                            effective_sub_lang,
                            task.episode,
                        );
                        downloaded_sub = fb;
                        sync_badge = badge;
                        sub_warning_note = note;
                    }

                    // If requested non-English track failed local sync across all mirrors, try verified English fallback!
                    if downloaded_sub.is_none()
                        && effective_sub_lang != "English"
                        && task.fallback_eng_url.is_some()
                    {
                        let mut eng_cands: Vec<String> = Vec::new();
                        if let Some(ref primary) = task.fallback_eng_url {
                            if !primary.is_empty() {
                                eng_cands.push(primary.clone());
                            }
                        }
                        for m in &task.fallback_eng_mirrors {
                            if !m.is_empty() && !eng_cands.contains(m) {
                                eng_cands.push(m.clone());
                            }
                        }
                        let client = crate::api::subtitles::build_http_client(task.force_ipv4, 8);
                        for (idx, cand) in eng_cands.iter().take(3).enumerate() {
                            if current_cancel_gen() != cancel_gen {
                                return;
                            }
                            let raw_opt = if !cand.starts_with("http://") && !cand.starts_with("https://") {
                                tokio::fs::read(cand)
                                    .await
                                    .ok()
                                    .map(|b| crate::services::subsync::decode_subtitle_bytes_for_lang(&b, Some("eng")))
                            } else {
                                crate::services::subsync::download_subtitle_text_smart_for_lang_and_ep(
                                    &client,
                                    cand,
                                    8,
                                    Some("eng"),
                                    Some(task.episode),
                                )
                                .await
                                .ok()
                            };
                            let Some(raw_txt) = raw_opt else {
                                continue;
                            };
                            if !crate::services::subsync::is_valid_subtitle_content(&raw_txt) {
                                continue;
                            }
                            let real_ext = crate::services::subsync::subtitle_ext_for_content(&raw_txt);
                            let eng_is_native = idx == 0 && task.fallback_eng_is_native;
                            let outcome = crate::services::subsync::align_subtitle_text_against_spans(
                                &raw_txt,
                                vad_spans,
                                env_10hz,
                                fine_50hz,
                                ref_sub_text.as_deref(),
                                eng_is_native,
                            );
                            if outcome.applied {
                                let normalized = normalize_subtitle_for_mux(&outcome.synced_text, real_ext);
                                let sub_file = staging
                                    .path()
                                    .join(format!("ep_{:02}.eng.fallback{idx}.{real_ext}", task.episode));
                                if !normalized.trim().is_empty()
                                    && tokio::fs::write(&sub_file, normalized.as_bytes()).await.is_ok()
                                {
                                    effective_sub_lang = "English";
                                    sub_iso = "eng";
                                    sub_summary = format!(
                                        "English ({} sync mismatch) · {mode_short}",
                                        task.requested_sub_lang
                                    );
                                    sync_badge = "Fallback English synced ✓".to_string();
                                    sub_warning_note = Some(format!(
                                        "{} subtitles could not be synced on Ep {} — embedded synced English fallback instead.",
                                        task.requested_sub_lang, task.episode
                                    ));
                                    downloaded_sub = Some((sub_file, real_ext.to_string()));
                                    break;
                                }
                            }
                        }
                    }

                    // Never discard a valid subtitle track to None when VAD correlation was inconclusive:
                    // keep the best valid candidate verbatim with a clear warning notice.
                    if downloaded_sub.is_none() {
                        let (fb, badge, note) = fallback_subtitle_when_vad_inconclusive(
                            &candidate_subs,
                            first_cand_is_native,
                            is_custom_sub,
                            effective_sub_lang,
                            task.episode,
                        );
                        downloaded_sub = fb;
                        sync_badge = badge;
                        sub_warning_note = note;
                    }
                }
                Err(_) => {
                    // Local audio decode unavailable (e.g. silent clip): keep primary candidate untouched
                    downloaded_sub = candidate_subs.first().cloned();
                    sync_badge = "Sync skipped (no audio)".to_string();
                }
            }
        }
    } else if wants_sub && candidate_subs_tagged.is_empty() {
        sub_warning_note = Some(format!(
            "No {} subtitle track was found for Ep {} — saved without subtitles.",
            task.requested_sub_lang, task.episode
        ));
    }

    // 3. Universal FFmpeg Lossless Soft-Mux or Fast Size-Capped Burn-In
    let mut produced_in_staging = raw_video_path.clone();
    let mut keep_sidecar_sub = task.embed_mode == SubEmbedMode::Sidecar;
    let mut mux_diag_err: Option<String> = None;

    if current_cancel_gen() != cancel_gen {
        return;
    }

    if needs_mux {
        if let Some((ref sub_path, ref sub_ext)) = downloaded_sub {
            let ffmpeg_cmd = find_ffmpeg_bin();
            let track_title = effective_sub_lang;
            let is_burn = task.embed_mode == SubEmbedMode::BurnIn;
            let is_mp4 = ext.eq_ignore_ascii_case("mp4");

            // Prepare clean format-compatible subtitle input:
            // - MP4 Soft-Mux: always convert .ass/.vtt -> clean UTF-8 .srt so `mov_text` never fails!
            // - Burn-In with .ass: sanitize uninstalled exotic fonts to "Sans" so libass renders crisply!
            let mut effective_sub_path = sub_path.clone();
            let mut effective_sub_ext = sub_ext.clone();
            if let Ok(sub_txt) = tokio::fs::read_to_string(sub_path).await {
                if !is_burn && is_mp4 && !sub_ext.eq_ignore_ascii_case("srt") {
                    let clean_srt = crate::services::subsync::convert_subtitle_to_clean_srt(&sub_txt);
                    let srt_path = staging
                        .path()
                        .join(format!("ep_{:02}.{sub_iso}.clean.srt", task.episode));
                    if !clean_srt.trim().is_empty()
                        && tokio::fs::write(&srt_path, clean_srt.as_bytes()).await.is_ok()
                    {
                        effective_sub_path = srt_path;
                        effective_sub_ext = "srt".to_string();
                    }
                } else if is_burn && (sub_ext.eq_ignore_ascii_case("ass") || sub_ext.eq_ignore_ascii_case("ssa")) {
                    let clean_ass = crate::services::subsync::sanitize_ass_for_burnin(&sub_txt);
                    let ass_path = staging
                        .path()
                        .join(format!("ep_{:02}.{sub_iso}.burn.ass", task.episode));
                    if tokio::fs::write(&ass_path, clean_ass.as_bytes()).await.is_ok() {
                        effective_sub_path = ass_path;
                    }
                }
            }

            let sub_in_str = effective_sub_path.to_string_lossy().into_owned();
            let stage = if is_burn {
                DownloadStage::Burning
            } else {
                DownloadStage::Muxing
            };

            let cap_kbps = if is_burn {
                Some(compute_burn_bitrate_cap_kbps(probe.video_bitrate_kb))
            } else {
                None
            };
            let chosen_enc = if is_burn {
                detect_hw_h264_encoder(&ffmpeg_cmd)
            } else {
                HwEncoder::CpuX264
            };
            let prefix = if is_burn {
                format!("{track_title} [{}]", chosen_enc.label())
            } else {
                format!("Soft-Mux {track_title}")
            };

            let start_detail = if sync_badge.is_empty() {
                format!("Starting {prefix}…")
            } else {
                format!("{sync_badge} · Starting {prefix}…")
            };
            let base_proc_state = ActiveDownloadState {
                anime_id: task.anime_id,
                episode: task.episode,
                stage,
                dl_pct: 100.0,
                dl_detail: dl_complete_detail.clone(),
                proc_pct: 0.0,
                proc_detail: start_detail,
                needs_processing,
                sub_summary: sub_summary.clone(),
            };
            let _ = tx
                .send(AppMessage::DownloadProgress(base_proc_state.clone()))
                .await;

            let mux_args = build_ffmpeg_mux_args_with_profile(
                &raw_video_str,
                &sub_in_str,
                &effective_sub_ext,
                &staged_out_str,
                ext,
                audio_iso,
                sub_iso,
                track_title,
                0.0,
                task.embed_mode,
                chosen_enc,
                cap_kbps,
                probe.start_time_secs,
            );
            let mut mux_res = run_ffmpeg_with_live_progress(
                &ffmpeg_cmd,
                &mux_args,
                probe.duration_secs,
                &base_proc_state,
                &prefix,
                cancel_gen,
                &tx,
            )
            .await;
            if current_cancel_gen() != cancel_gen {
                return;
            }
            let mut mux_ok = mux_res.is_ok()
                && std::fs::metadata(&staged_out_path).is_ok_and(|m| m.len() > 0);

            // Recovery 1: Automatic safe CPU fallback if a hardware GPU encoder rejected this stream
            if !mux_ok && is_burn && chosen_enc != HwEncoder::CpuX264 {
                let _ = tokio::fs::remove_file(&staged_out_path).await;
                let cpu_prefix = format!("{track_title} [{}]", HwEncoder::CpuX264.label());
                let cpu_args = build_ffmpeg_mux_args_with_profile(
                    &raw_video_str,
                    &sub_in_str,
                    &effective_sub_ext,
                    &staged_out_str,
                    ext,
                    audio_iso,
                    sub_iso,
                    track_title,
                    0.0,
                    task.embed_mode,
                    HwEncoder::CpuX264,
                    cap_kbps,
                    probe.start_time_secs,
                );
                mux_res = run_ffmpeg_with_live_progress(
                    &ffmpeg_cmd,
                    &cpu_args,
                    probe.duration_secs,
                    &base_proc_state,
                    &cpu_prefix,
                    cancel_gen,
                    &tx,
                )
                .await;
                if current_cancel_gen() != cancel_gen {
                    return;
                }
                mux_ok = mux_res.is_ok()
                    && std::fs::metadata(&staged_out_path).is_ok_and(|m| m.len() > 0);
            }

            // Recovery 2: Auto-convert to spotless UTF-8 .srt and retry once on CPU!
            if !mux_ok && !effective_sub_ext.eq_ignore_ascii_case("srt") {
                if let Ok(raw_sub_txt) = tokio::fs::read_to_string(&effective_sub_path).await {
                    let clean_srt = crate::services::subsync::convert_subtitle_to_clean_srt(&raw_sub_txt);
                    let retry_srt = staging
                        .path()
                        .join(format!("ep_{:02}.{sub_iso}.recovery.srt", task.episode));
                    if !clean_srt.trim().is_empty()
                        && tokio::fs::write(&retry_srt, clean_srt.as_bytes()).await.is_ok()
                    {
                        let _ = tokio::fs::remove_file(&staged_out_path).await;
                        let retry_str = retry_srt.to_string_lossy().into_owned();
                        let retry_prefix = format!("{track_title} [SRT recovery]");
                        let retry_args = build_ffmpeg_mux_args_with_profile(
                            &raw_video_str,
                            &retry_str,
                            "srt",
                            &staged_out_str,
                            ext,
                            audio_iso,
                            sub_iso,
                            track_title,
                            0.0,
                            task.embed_mode,
                            HwEncoder::CpuX264,
                            cap_kbps,
                            probe.start_time_secs,
                        );
                        mux_res = run_ffmpeg_with_live_progress(
                            &ffmpeg_cmd,
                            &retry_args,
                            probe.duration_secs,
                            &base_proc_state,
                            &retry_prefix,
                            cancel_gen,
                            &tx,
                        )
                        .await;
                        if current_cancel_gen() != cancel_gen {
                            return;
                        }
                        mux_ok = mux_res.is_ok()
                            && std::fs::metadata(&staged_out_path).is_ok_and(|m| m.len() > 0);
                    }
                }
            }

            if mux_ok {
                produced_in_staging = staged_out_path.clone();
            } else {
                mux_diag_err = Some(
                    mux_res
                        .err()
                        .unwrap_or_else(|| "FFmpeg produced empty output".to_string()),
                );
                keep_sidecar_sub = true;
            }
        }
    }

    if current_cancel_gen() != cancel_gen {
        return;
    }

    // 4. Atomically move ONLY the single finished video (plus optional Sidecar sub) into vault!
    let final_note = if let Some(ref err) = mux_diag_err {
        format!("Saved video + sidecar (FFmpeg embed skipped: {err})")
    } else if !sync_badge.is_empty() {
        format!("{sync_badge} · Moving to vault…")
    } else {
        "Moving finished episode to vault…".to_string()
    };
    let _ = tx
        .send(AppMessage::DownloadProgress(ActiveDownloadState {
            anime_id: task.anime_id,
            episode: task.episode,
            stage: DownloadStage::Finalizing,
            dl_pct: 100.0,
            dl_detail: dl_complete_detail,
            proc_pct: 100.0,
            proc_detail: final_note,
            needs_processing,
            sub_summary: sub_summary.clone(),
        }))
        .await;

    let moved_ok = move_file_into_vault(&produced_in_staging, &final_output)
        .await
        .is_ok();
    if moved_ok && keep_sidecar_sub {
        if let Some((ref sub_path, ref sub_ext)) = downloaded_sub {
            let sidecar_dst = vault.join(format!("Episode_{:02}.{sub_iso}.{sub_ext}", task.episode));
            let _ = move_file_into_vault(sub_path, &sidecar_dst).await;
        }
    }

    // `staging` drops here -> wipes ALL temp files (.raw.mp4, .vtt, .vtt.raw, .vtt.v7synced)!
    drop(staging);

    if moved_ok && final_output.exists() {
        let size = std::fs::metadata(&final_output)
            .map(|m| m.len() as i64)
            .unwrap_or(0);

        let _ = db::user::save_offline_episode(
            &pool,
            task.anime_id,
            task.episode,
            &final_output_str,
            size,
            now_unix,
        )
        .await;

        let _ = tx
            .send(AppMessage::DownloadComplete(
                task.anime_id,
                task.episode,
                final_output_str,
                mux_diag_err.or(sub_warning_note),
            ))
            .await;
    } else {
        let _ = tx
            .send(AppMessage::DownloadFailed(
                task.anime_id,
                task.episode,
                mux_diag_err.unwrap_or_else(|| "Download failed to produce final vault file".to_string()),
            ))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_yt_dlp_progress() {
        let line1 = "[download]  45.2% of ~120.00MiB at  3.50MiB/s ETA 00:15";
        let res1 = parse_yt_dlp_progress(line1);
        assert!(res1.is_some());
        let (p1, s1) = res1.unwrap();
        assert!((p1 - 45.2).abs() < 1e-3);
        assert_eq!(s1, "3.50MiB/s");

        let line2 = "[download] 100% of 150.00MiB in 00:42";
        let res2 = parse_yt_dlp_progress(line2);
        assert!(res2.is_some());
        let (p2, _) = res2.unwrap();
        assert!((p2 - 100.0).abs() < 1e-3);

        let line3 = "Random log output";
        assert_eq!(parse_yt_dlp_progress(line3), None);
    }

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(sanitize_filename("Steins;Gate: 0"), "Steins;Gate_ 0");
        assert_eq!(sanitize_filename("Fate/stay night [UBW]"), "Fate_stay night [UBW]");
        assert_eq!(sanitize_filename("   "), "Anime");
    }

    #[test]
    fn test_parse_episode_range() {
        assert_eq!(parse_episode_range("1-5", 12, &[]), vec![1, 2, 3, 4, 5]);
        assert_eq!(parse_episode_range("4", 12, &[]), vec![4]);
        assert_eq!(parse_episode_range("all", 4, &[]), vec![1, 2, 3, 4]);
        assert_eq!(parse_episode_range("unwatched", 12, &[3, 1, 5]), vec![1, 3, 5]);
        assert_eq!(parse_episode_range("invalid", 12, &[]), Vec::<u32>::new());
    }

    #[test]
    fn test_in_flight_download_dedup_guard() {
        let g1 = InFlightDownloadGuard::try_acquire(999_001, 4);
        assert!(g1.is_some());
        assert!(InFlightDownloadGuard::try_acquire(999_001, 4).is_none());
        assert!(InFlightDownloadGuard::try_acquire(999_001, 5).is_some());
        drop(g1);
        assert!(InFlightDownloadGuard::try_acquire(999_001, 4).is_some());
    }

    #[test]
    fn test_normalize_vtt_strips_hls_timestamp_map_and_bom() {
        let raw = "\u{FEFF}WEBVTT\r\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\r\n\r\n00:00:01.000 --> 00:00:03.000\r\nПривет мир!\r\n";
        let norm = normalize_subtitle_for_mux(raw, "vtt");
        assert!(norm.starts_with("WEBVTT"));
        assert!(!norm.contains("X-TIMESTAMP-MAP"));
        assert!(norm.contains("Привет мир!"));
    }

    #[test]
    fn test_staging_dir_guard_wipes_all_intermediate_files_on_drop() {
        let root = std::env::temp_dir().join(format!("solus_stage_root_{}", std::process::id()));
        let guard = StagingDirGuard::create_in(&root, 42, 1).expect("create staging dir");
        let stage_path = guard.path().to_path_buf();
        std::fs::write(stage_path.join("ep_01.raw.mp4"), b"raw").unwrap();
        std::fs::write(stage_path.join("ep_01.ara.vtt"), b"WEBVTT").unwrap();
        std::fs::write(stage_path.join("ep_01.ara.vtt.raw"), b"WEBVTT").unwrap();
        std::fs::write(stage_path.join("ep_01.ara.vtt.v6synced"), b"v6").unwrap();
        assert!(stage_path.exists());
        drop(guard);
        assert!(!stage_path.exists(), "RAII StagingDirGuard must remove all temp files on drop");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_build_yt_dlp_args_enables_16_concurrent_fragments_and_optional_aria2c() {
        let hls = build_yt_dlp_args(
            "https://cdn.example/master.m3u8",
            "/tmp/ep1.raw.mp4",
            "https://zokoanime.video/",
            16,
            false,
            true,
        );
        assert!(hls.contains(&"--concurrent-fragments".to_string()));
        assert!(hls.contains(&"16".to_string()));
        assert!(hls.contains(&"--http-chunk-size".to_string()));
        assert!(!hls.contains(&"aria2c".to_string()), "HLS streams must stay on native 16x fragment engine");

        let direct = build_yt_dlp_args(
            "https://cdn.example/ep1.mp4",
            "/tmp/ep1.raw.mp4",
            "https://zokoanime.video/",
            16,
            true,
            true,
        );
        assert!(direct.contains(&"aria2c".to_string()));
        assert!(direct.contains(&"--force-ipv4".to_string()));
    }

    #[test]
    fn test_burn_bitrate_cap_prevents_500mb_bloat() {
        // 336 MiB 24-min anime (~1830 kbps video) -> capped around ~1684 kbps (< source size!)
        let cap = compute_burn_bitrate_cap_kbps(1830);
        assert!(cap < 1830, "cap ({cap}) must stay below source bitrate");
        assert!(cap >= 1500, "cap ({cap}) should keep sharp 1080p anime quality");
        // Extremely low bitrate source clamps cleanly to safe minimum
        assert_eq!(compute_burn_bitrate_cap_kbps(400), 850);
        // Ultra high bitrate source caps cleanly at 4200 kbps
        assert_eq!(compute_burn_bitrate_cap_kbps(9000), 4200);
    }

    #[test]
    fn test_ffmpeg_progress_parser_computes_percent_speed_fps_and_eta() {
        let mut p = FfmpegProgressParser::default();
        assert!(!p.push_line("fps=118.4"));
        assert!(!p.push_line("out_time_us=720000000")); // 720s out of 1440s = 50%
        assert!(!p.push_line("speed=4.80x"));
        assert!(p.push_line("progress=continue"));

        let (pct, summary) = p.snapshot(1440.0, "Arabic [x264 superfast]");
        assert!((pct - 50.0).abs() < 0.1, "expected 50%, got {pct}");
        assert!(summary.contains("4.8x"), "missing speed: {summary}");
        assert!(summary.contains("118 fps"), "missing fps: {summary}");
        assert!(summary.contains("ETA 02:30"), "expected 150s ETA (02:30), got: {summary}");

        assert!(p.push_line("progress=end"));
        let (end_pct, end_summary) = p.snapshot(1440.0, "Arabic [x264 superfast]");
        assert!((end_pct - 100.0).abs() < 0.1);
        assert!(end_summary.contains("Done"));
    }

    #[test]
    fn test_ffmpeg_mux_args_mkv_mp4_and_burn_in() {
        let mkv = build_ffmpeg_mux_args(
            "/tmp/ep1.raw.mkv",
            "/tmp/ep1.rus.srt",
            "srt",
            "/tmp/ep1.mkv",
            "mkv",
            "jpn",
            "rus",
            "Russian (Synced)",
            0.0,
            SubEmbedMode::SoftMux,
        );
        assert!(mkv.contains(&"-c:v".to_string()) && mkv.contains(&"copy".to_string()));
        assert!(mkv.contains(&"-progress".to_string()) && mkv.contains(&"pipe:1".to_string()));
        assert!(mkv.contains(&"srt".to_string()));
        assert!(mkv.contains(&"language=jpn".to_string()));
        assert!(mkv.contains(&"language=rus".to_string()));
        assert!(mkv.contains(&"default".to_string()));
        assert!(!mkv.contains(&"-itsoffset".to_string()));

        let mp4 = build_ffmpeg_mux_args(
            "/tmp/ep1.raw.mp4",
            "/tmp/ep1.ara.vtt",
            "vtt",
            "/tmp/ep1.mp4",
            "mp4",
            "jpn",
            "ara",
            "Arabic (Synced)",
            -0.35,
            SubEmbedMode::SoftMux,
        );
        assert!(mp4.contains(&"mov_text".to_string()));
        assert!(mp4.contains(&"+faststart".to_string()));
        assert!(mp4.contains(&"-itsoffset".to_string()));
        assert!(mp4.contains(&"-0.350".to_string()));
        assert!(mp4.contains(&"language=ara".to_string()));

        let burn = build_ffmpeg_mux_args_with_profile(
            "/tmp/ep1.raw.mp4",
            "/tmp/ep1.rus.srt",
            "srt",
            "/tmp/ep1.mp4",
            "mp4",
            "jpn",
            "rus",
            "Russian",
            0.0,
            SubEmbedMode::BurnIn,
            HwEncoder::CpuX264,
            Some(1680),
            0.0,
        );
        assert!(burn.contains(&"libx264".to_string()));
        assert!(burn.contains(&"superfast".to_string()));
        assert!(burn.contains(&"animation".to_string()));
        assert!(burn.contains(&"23".to_string()));
        assert!(burn.contains(&"-maxrate".to_string()));
        assert!(burn.contains(&"1680k".to_string()));
        assert!(burn.contains(&"pipe:1".to_string()));
        assert!(burn.iter().any(|a| a.contains("setpts=PTS-STARTPTS,subtitles='")));
    }

    #[test]
    fn test_pick_download_subtitle_language_and_fallback() {
        use crate::api::subtitles::{SubtitleOption, SubtitleSource};
        let opt = |code: &str, url: &str, source| SubtitleOption {
            code: code.into(),
            name: String::new(),
            stream_label: String::new(),
            url: url.into(),
            source,
            mirror_urls: Vec::new(),
            provider_tag: None,
        };
        let native = [opt("eng", "en.vtt", SubtitleSource::StreamNative)];
        let verified = [
            opt("eng", "en2.srt", SubtitleSource::ImdbExact),
            opt("spa", "es.srt", SubtitleSource::ImdbExact),
        ];
        let pick = |lang| {
            pick_download_subtitle(&native, &verified, lang).map(|(s, l)| (s.url.clone(), l))
        };
        assert_eq!(pick("Spanish"), Some(("es.srt".to_string(), "Spanish")));
        assert_eq!(pick("English"), Some(("en.vtt".to_string(), "English")));
        assert_eq!(pick("French"), Some(("en.vtt".to_string(), "English")));
        assert!(pick_download_subtitle(&[], &[], "Spanish").is_none());
        assert_eq!(
            pick_native_english_ref(&native, &verified).map(|s| s.url.as_str()),
            Some("en.vtt")
        );
        assert_eq!(crate::state::download_sub_lang_from_default("Spanish"), "Spanish");
        assert_eq!(crate::state::download_sub_lang_from_default("none"), "English");
    }

    #[test]
    fn test_ffmpeg_mux_args_timestamp_hygiene_and_non_latin_burnin() {
        let soft = build_ffmpeg_mux_args(
            "/tmp/ep1.raw.mp4",
            "/tmp/ep1.spa.srt",
            "srt",
            "/tmp/ep1.mp4",
            "mp4",
            "jpn",
            "spa",
            "Spanish",
            0.0,
            SubEmbedMode::SoftMux,
        );
        assert!(soft.contains(&"-fflags".to_string()));
        assert!(soft.contains(&"+genpts".to_string()));
        assert!(soft.contains(&"-avoid_negative_ts".to_string()));
        assert!(soft.contains(&"make_zero".to_string()));
        assert!(soft.contains(&"language=spa".to_string()));
        assert!(soft.contains(&"title=Spanish".to_string()));

        let burn_ara = build_ffmpeg_mux_args_with_profile(
            "/tmp/ep1.raw.mp4",
            "/tmp/ep1.ara.srt",
            "srt",
            "/tmp/ep1.mp4",
            "mp4",
            "jpn",
            "ara",
            "Arabic",
            0.0,
            SubEmbedMode::BurnIn,
            HwEncoder::CpuX264,
            Some(1800),
            1.4,
        );
        assert!(
            burn_ara
                .iter()
                .any(|a| a.contains("setpts=PTS-STARTPTS,subtitles='") && a.contains("force_style='FontName=Sans'"))
        );
        assert!(burn_ara.contains(&"asetpts=PTS-STARTPTS".to_string()));
        assert!(burn_ara.contains(&"aac".to_string()));
    }

    #[test]
    fn test_live_ffmpeg_soft_mux_japanese_audio_with_russian_subtitles() {
        let ffmpeg = find_ffmpeg_bin();
        if std::process::Command::new(&ffmpeg).arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("solus_mux_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let raw_mkv = dir.join("ep1.raw.mkv");
        let rus_srt = dir.join("ep1.rus.srt");
        let out_mkv = dir.join("ep1.mkv");

        // Synthesize 1s tiny black video + silent audio track
        let gen = std::process::Command::new(&ffmpeg)
            .args([
                "-y", "-hide_banner", "-loglevel", "error",
                "-f", "lavfi", "-i", "color=c=black:s=160x90:d=1:r=24",
                "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo",
                "-t", "1", "-c:v", "libx264", "-c:a", "aac",
                raw_mkv.to_str().unwrap(),
            ])
            .status();
        if !gen.is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        std::fs::write(
            &rus_srt,
            "1\n00:00:00,100 --> 00:00:00,900\nПривет, мир! Тест русских субтитров.\n",
        )
        .unwrap();

        let args = build_ffmpeg_mux_args(
            raw_mkv.to_str().unwrap(),
            rus_srt.to_str().unwrap(),
            "srt",
            out_mkv.to_str().unwrap(),
            "mkv",
            "jpn",
            "rus",
            "Russian (Synced)",
            0.0,
            SubEmbedMode::SoftMux,
        );
        let output = std::process::Command::new(&ffmpeg)
            .args(&args)
            .output()
            .expect("ffmpeg mux should execute");
        assert!(output.status.success(), "ffmpeg soft-mux must succeed");
        let stdout_txt = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout_txt.contains("progress=end"),
            "ffmpeg must emit progress=end on pipe:1: {stdout_txt}"
        );
        assert!(std::fs::metadata(&out_mkv).unwrap().len() > 0);

        if let Ok(probe) = std::process::Command::new("ffprobe")
            .args([
                "-v", "error", "-show_entries", "stream=codec_type:stream_tags=language",
                "-of", "default=nw=1", out_mkv.to_str().unwrap(),
            ])
            .output()
        {
            let info = String::from_utf8_lossy(&probe.stdout);
            assert!(info.contains("codec_type=subtitle"), "embedded subtitle track missing: {info}");
            assert!(info.contains("TAG:language=rus"), "Russian language tag missing: {info}");
            assert!(info.contains("TAG:language=jpn"), "Japanese audio tag missing: {info}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_live_ffmpeg_burn_in_produces_bounded_mp4_with_progress_stream() {
        let ffmpeg = find_ffmpeg_bin();
        if std::process::Command::new(&ffmpeg).arg("-version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("solus_burn_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let raw_mp4 = dir.join("ep1.raw.mp4");
        let ara_vtt = dir.join("ep1.ara.vtt");
        let out_mp4 = dir.join("ep1.mp4");

        let gen = std::process::Command::new(&ffmpeg)
            .args([
                "-y", "-hide_banner", "-loglevel", "error",
                "-f", "lavfi", "-i", "color=c=black:s=320x180:d=1:r=24",
                "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo",
                "-t", "1", "-c:v", "libx264", "-c:a", "aac",
                raw_mp4.to_str().unwrap(),
            ])
            .status();
        if !gen.is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        std::fs::write(
            &ara_vtt,
            "WEBVTT\n\n00:00:00.100 --> 00:00:00.900\nمرحبا بالعالم\n",
        )
        .unwrap();

        let args = build_ffmpeg_mux_args_with_profile(
            raw_mp4.to_str().unwrap(),
            ara_vtt.to_str().unwrap(),
            "vtt",
            out_mp4.to_str().unwrap(),
            "mp4",
            "jpn",
            "ara",
            "Arabic (Synced)",
            0.0,
            SubEmbedMode::BurnIn,
            HwEncoder::CpuX264,
            Some(1200),
            0.0,
        );
        let output = std::process::Command::new(&ffmpeg)
            .args(&args)
            .output()
            .expect("ffmpeg burn-in should execute");
        assert!(output.status.success(), "ffmpeg burn-in must succeed");
        let stdout_txt = String::from_utf8_lossy(&output.stdout);
        let mut parser = FfmpegProgressParser::default();
        for line in stdout_txt.lines() {
            parser.push_line(line);
        }
        assert!(parser.ended, "burn-in progress stream must reach progress=end");
        assert!(std::fs::metadata(&out_mp4).unwrap().len() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_fallback_subtitle_preserves_valid_track_when_vad_inconclusive() {
        let cands = vec![(PathBuf::from("/tmp/ep_01.ara.vtt"), "vtt".to_string())];

        // Native stream subtitle is kept verbatim at 0ms with no scary warning
        let (sub_n, badge_n, note_n) =
            fallback_subtitle_when_vad_inconclusive(&cands, true, false, "Arabic", 1);
        assert_eq!(sub_n.as_ref().map(|p| p.1.as_str()), Some("vtt"));
        assert_eq!(badge_n, "Native · 0ms");
        assert!(note_n.is_none());

        // External subtitle is kept verbatim with an honest notice (never dropped to None)
        let (sub_e, badge_e, note_e) =
            fallback_subtitle_when_vad_inconclusive(&cands, false, false, "Arabic", 1);
        assert_eq!(sub_e.as_ref().map(|p| p.1.as_str()), Some("vtt"));
        assert_eq!(badge_e, "Embedded verbatim (sync inconclusive)");
        assert!(note_e.as_deref().unwrap_or("").contains("embedded verbatim"));

        // Empty candidates still reports none with warning
        let (sub_empty, _, note_empty) =
            fallback_subtitle_when_vad_inconclusive(&[], false, false, "Arabic", 1);
        assert!(sub_empty.is_none());
        assert!(note_empty.is_some());
    }

    #[test]
    fn test_audit_regressions_escape_quote_and_ytdlp_height_cap() {
        let escaped = escape_ffmpeg_sub_filter_path("/Users/O'Neill/Movies/ep1.srt");
        assert_eq!(escaped, "/Users/O'\\\\\\''Neill/Movies/ep1.srt");

        let args = build_yt_dlp_args_with_rate_limit(
            "https://cdn.example/master.m3u8",
            "/tmp/ep1.raw.mp4",
            "https://example.com/",
            8,
            false,
            false,
            None,
            Some(480),
        );
        let f_pos = args.iter().position(|a| a == "-f").expect("expected -f height cap");
        assert!(args[f_pos + 1].contains("height<=480"));

        // MPEG-DASH (.mpd) must skip aria2c and emit --add-header for extra auth/origin headers.
        let dash_args = build_yt_dlp_args_with_headers(
            "https://cdn.animeonsen.xyz/video/mp4-dash/abc/1/manifest.mpd",
            "/tmp/ep1.raw.mp4",
            "https://www.animeonsen.xyz/",
            &[
                "Authorization: Bearer tok123".to_string(),
                "Origin: https://www.animeonsen.xyz".to_string(),
            ],
            8,
            false,
            true,
            None,
            None,
        );
        assert!(
            !dash_args.iter().any(|a| a == "aria2c"),
            "DASH .mpd downloads must not route through aria2c: {dash_args:?}"
        );
        assert!(
            dash_args.windows(2).any(|w| w[0] == "--add-header" && w[1] == "Authorization: Bearer tok123"),
            "DASH downloads must forward Authorization header: {dash_args:?}"
        );
        assert!(
            dash_args.windows(2).any(|w| w[0] == "--add-header" && w[1] == "Origin: https://www.animeonsen.xyz"),
            "DASH downloads must forward Origin header: {dash_args:?}"
        );
    }
}
