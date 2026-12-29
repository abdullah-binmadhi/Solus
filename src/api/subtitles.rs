//! Subtitle and video stream detection module.
//! Dynamically fetches verified stream resolutions, master playlists, and subtitle tracks for a specific anime episode.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const XOR_KEY: [u8; 14] = [111, 116, 97, 107, 117, 45, 101, 109, 98, 101, 100, 45, 118, 49]; // "otaku-embed-v1"
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct QualityOption {
    pub label: String,
    pub url: String,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub tbr_kbps: Option<u32>,
    #[serde(default)]
    pub fps_x10: Option<u32>,
    #[serde(default)]
    pub audio_urls: Vec<String>,
    #[serde(default)]
    pub has_demuxed_audio: bool,
    #[serde(default)]
    pub needs_hls_proxy: bool,
}

impl QualityOption {
    pub fn simple(label: impl Into<String>, url: impl Into<String>) -> Self {
        let label = label.into();
        let height = parse_height_from_label(&label);
        Self {
            label,
            url: url.into(),
            height,
            tbr_kbps: None,
            fps_x10: None,
            audio_urls: Vec::new(),
            has_demuxed_audio: false,
            needs_hls_proxy: false,
        }
    }

    pub fn display_with_bitrate(&self) -> String {
        if let Some(tbr) = self.tbr_kbps.filter(|&k| k > 0) {
            if tbr >= 1000 {
                format!("{} · {:.1}M", self.label, tbr as f64 / 1000.0)
            } else {
                format!("{} · {}k", self.label, tbr)
            }
        } else {
            self.label.clone()
        }
    }
}

/// Video variant parsed from an HLS `#EXT-X-STREAM-INF` master playlist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedVideoVariant {
    pub label: String,
    pub url: String,
    pub height: u32,
    pub fps_x10: u32,
    pub tbr_kbps: u32,
    pub vcodec: Option<String>,
    pub audio_group: Option<String>,
}

/// Audio rendition parsed from an HLS `#EXT-X-MEDIA:TYPE=AUDIO` directive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedAudioVariant {
    pub group_id: String,
    pub code: String,
    pub name: String,
    pub uri: Option<String>,
    pub is_default: bool,
}

/// Pre-resolved HLS variant ladder cached per `(anime_id, episode, is_dub)` for instant Auto-ABR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ResolvedStreamLadder {
    pub anime_id: i64,
    pub episode: u32,
    pub is_dub: bool,
    pub master_url: Option<String>,
    pub resolved_at_unix: i64,
    pub video_variants: Vec<ResolvedVideoVariant>,
    pub audio_variants: Vec<ResolvedAudioVariant>,
}

pub fn parse_height_from_label(label: &str) -> Option<u32> {
    let digits: String = label.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

pub fn estimate_tbr_kbps_for_height(height: u32) -> u32 {
    if height >= 1080 {
        3200
    } else if height >= 720 {
        1600
    } else if height >= 480 {
        850
    } else {
        500
    }
}

pub fn parse_url_expire_unix(url: &str) -> Option<i64> {
    let query = url.split('?').nth(1)?;
    let query = query.split('#').next().unwrap_or(query);
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let key = parts.next()?.trim().to_ascii_lowercase();
        let val = parts.next().unwrap_or("").trim();
        if matches!(key.as_str(), "exp" | "expire" | "expires" | "e") {
            if let Ok(ts) = val.parse::<i64>() {
                if ts > 1_600_000_000 {
                    return Some(ts);
                }
            }
        }
    }
    None
}

fn codec_efficiency_rank(vcodec: Option<&str>) -> u8 {
    let c = vcodec.unwrap_or("").to_ascii_lowercase();
    if c.contains("av01") || c.contains("av1") {
        0
    } else if c.contains("vp9") || c.contains("vp09") || c.contains("hev1") || c.contains("hvc1") {
        1
    } else if c.contains("avc1") || c.contains("h264") {
        2
    } else {
        3
    }
}

impl ResolvedStreamLadder {
    pub fn is_fresh(&self, now_unix: i64) -> bool {
        if self.video_variants.is_empty() {
            return false;
        }
        if now_unix.saturating_sub(self.resolved_at_unix) >= 600 {
            return false;
        }
        for v in &self.video_variants {
            if let Some(exp) = parse_url_expire_unix(&v.url) {
                if exp - now_unix <= 120 {
                    return false;
                }
            }
        }
        if let Some(ref m) = self.master_url {
            if let Some(exp) = parse_url_expire_unix(m) {
                if exp - now_unix <= 120 {
                    return false;
                }
            }
        }
        true
    }

    pub fn audio_uri_for(&self, variant: &ResolvedVideoVariant, is_dub: bool) -> Option<String> {
        if let Some(ref group) = variant.audio_group {
            let group_matches: Vec<&ResolvedAudioVariant> = self
                .audio_variants
                .iter()
                .filter(|a| a.group_id == *group && a.uri.is_some())
                .collect();
            let chosen = if is_dub {
                group_matches
                    .iter()
                    .find(|a| a.code.starts_with("eng") || a.code == "en")
                    .or_else(|| group_matches.iter().find(|a| a.is_default))
                    .or_else(|| group_matches.first())
            } else {
                group_matches
                    .iter()
                    .find(|a| a.code.starts_with("jpn") || a.code == "ja")
                    .or_else(|| group_matches.iter().find(|a| a.is_default))
                    .or_else(|| group_matches.first())
            };
            if let Some(uri) = chosen.and_then(|a| a.uri.clone()) {
                return Some(uri);
            }
        }
        if let Some(pos) = variant.url.rfind("/index.m3u8") {
            let prefix = &variant.url[..pos];
            if let Some(parent_end) = prefix.rfind('/') {
                return Some(format!("{}/master.m3u8", &prefix[..parent_end]));
            }
        }
        None
    }

    pub fn select_best_variant(
        &self,
        preferred_height: Option<u32>,
        mode: crate::config::NetworkMode,
    ) -> Option<&ResolvedVideoVariant> {
        if self.video_variants.is_empty() {
            return None;
        }
        let effective_cap = match (preferred_height, mode.max_height_cap()) {
            (Some(p), Some(m)) => Some(p.min(m)),
            (Some(p), None) => Some(p),
            (None, Some(m)) => Some(m),
            (None, None) => None,
        };
        let fps_cap_x10 = mode.max_fps_cap().map(|f| f * 10 + 5);

        let candidates: Vec<&ResolvedVideoVariant> = if let Some(cap) = effective_cap {
            let under: Vec<&ResolvedVideoVariant> = self
                .video_variants
                .iter()
                .filter(|v| v.height <= cap)
                .collect();
            if under.is_empty() {
                // Fall back to the lowest available height if every stream exceeds cap.
                let min_h = self.video_variants.iter().map(|v| v.height).min().unwrap_or(0);
                self.video_variants
                    .iter()
                    .filter(|v| v.height == min_h)
                    .collect()
            } else {
                under
            }
        } else {
            self.video_variants.iter().collect()
        };

        let best_height = candidates.iter().map(|v| v.height).max()?;
        let at_best: Vec<&ResolvedVideoVariant> = candidates
            .into_iter()
            .filter(|v| v.height == best_height)
            .collect();

        let fps_filtered: Vec<&ResolvedVideoVariant> = if let Some(max_fps) = fps_cap_x10 {
            let under_fps: Vec<&ResolvedVideoVariant> = at_best
                .iter()
                .copied()
                .filter(|v| v.fps_x10 <= max_fps)
                .collect();
            if under_fps.is_empty() {
                at_best
            } else {
                under_fps
            }
        } else {
            at_best
        };

        if mode.is_congested() {
            fps_filtered.into_iter().min_by_key(|v| {
                (
                    codec_efficiency_rank(v.vcodec.as_deref()),
                    v.tbr_kbps,
                )
            })
        } else {
            fps_filtered.into_iter().max_by_key(|v| v.tbr_kbps)
        }
    }

    pub fn select_lower_tier(
        &self,
        current_height: u32,
        current_fps_x10: u32,
        current_tbr_kbps: u32,
    ) -> Option<&ResolvedVideoVariant> {
        if self.video_variants.is_empty() {
            return None;
        }
        let eff_tbr = if current_tbr_kbps > 0 {
            current_tbr_kbps
        } else {
            estimate_tbr_kbps_for_height(current_height)
        };

        // Step 1: Same resolution with lower FPS (<= 30.5fps) or noticeably lower bitrate.
        if current_fps_x10 > 400 {
            let max_tbr = (eff_tbr * 85) / 100;
            let same_h_lower_fps: Vec<&ResolvedVideoVariant> = self
                .video_variants
                .iter()
                .filter(|v| v.height == current_height && v.fps_x10 <= 305 && v.tbr_kbps <= max_tbr)
                .collect();
            if let Some(best) = same_h_lower_fps.into_iter().min_by_key(|v| {
                (codec_efficiency_rank(v.vcodec.as_deref()), v.tbr_kbps)
            }) {
                return Some(best);
            }
        }
        let same_h_lower_tbr: Vec<&ResolvedVideoVariant> = self
            .video_variants
            .iter()
            .filter(|v| v.height == current_height && v.tbr_kbps > 0 && v.tbr_kbps <= (eff_tbr * 80) / 100)
            .collect();
        if let Some(best) = same_h_lower_tbr.into_iter().min_by_key(|v| {
            (codec_efficiency_rank(v.vcodec.as_deref()), v.tbr_kbps)
        }) {
            return Some(best);
        }

        // Step 2: Highest resolution strictly below `current_height`, preferring <= 30.5fps & efficient codecs.
        let lower_height = self
            .video_variants
            .iter()
            .filter(|v| v.height < current_height)
            .map(|v| v.height)
            .max()?;
        let at_lower: Vec<&ResolvedVideoVariant> = self
            .video_variants
            .iter()
            .filter(|v| v.height == lower_height)
            .collect();
        let low_fps: Vec<&ResolvedVideoVariant> = at_lower
            .iter()
            .copied()
            .filter(|v| v.fps_x10 <= 305)
            .collect();
        let pool = if low_fps.is_empty() { at_lower } else { low_fps };
        pool.into_iter().min_by_key(|v| {
            (codec_efficiency_rank(v.vcodec.as_deref()), v.tbr_kbps)
        })
    }

    pub fn ladder_summary_rungs(&self, current_height: Option<u32>) -> Vec<(u32, bool)> {
        let mut heights: Vec<u32> = self.video_variants.iter().map(|v| v.height).collect();
        heights.sort_by(|a, b| b.cmp(a));
        heights.dedup();
        heights
            .into_iter()
            .map(|h| (h, current_height == Some(h)))
            .collect()
    }
}

pub fn build_http_client(force_ipv4: bool, timeout_secs: u64) -> reqwest::Client {
    let (active_proxy, _) = crate::services::proxy::active_app_proxy();
    let mut builder = crate::services::proxy::apply_runtime_app_proxy(
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(timeout_secs.clamp(4, 6)))
            .timeout(Duration::from_secs(timeout_secs.clamp(8, 15))),
    );
    // Only bind local IPv4 when connecting directly; forcing 0.0.0.0 breaks IPv6 local proxies
    // (e.g. socks5h://[::1]:1080) and is unnecessary when a proxy owns the upstream socket.
    if force_ipv4 && active_proxy.is_none() {
        builder = builder.local_address(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
    }
    builder.build().unwrap_or_default()
}

/// Provenance / verification tier of a subtitle track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubtitleSource {
    /// Delivered directly by the streaming provider alongside the exact video stream (0ms frame-accurate).
    #[default]
    StreamNative,
    /// Matched via exact IMDb ID + Season + Episode and verified against the 0ms stream anchor.
    ImdbExact,
    /// Matched via strictly title + season + episode verified external search.
    ExternalVerified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleOption {
    pub code: String,
    pub name: String,
    pub stream_label: String,
    pub url: String,
    #[serde(default)]
    pub source: SubtitleSource,
    #[serde(default)]
    pub mirror_urls: Vec<String>,
    #[serde(default)]
    pub provider_tag: Option<String>,
}

/// Explicit subtitle preference for launch intent, queue persistence, and profile defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubtitleSelection {
    None,
    Track {
        code: String,
        name: String,
        url: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrackOption {
    pub code: String,
    pub name: String,
    pub stream_label: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EmbeddedSubtitleKind {
    #[default]
    None,
    HardsubEn,
    SoftMuxed,
}

impl EmbeddedSubtitleKind {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::None => "Clean",
            Self::HardsubEn => "Hardsub EN",
            Self::SoftMuxed => "Muxed Sub",
        }
    }

    pub fn has_baked_english(self) -> bool {
        matches!(self, Self::HardsubEn)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderOption {
    pub id: String,
    pub name: String,
    pub server_label: String,
    pub master_url: Option<String>,
    pub qualities: Vec<QualityOption>,
    pub subtitles: Vec<SubtitleOption>,
    pub supports_sub: bool,
    pub supports_dub: bool,
    #[serde(default)]
    pub is_verified: bool,
    #[serde(default)]
    pub verified_res: Option<String>,
    #[serde(default)]
    pub referer: Option<String>,
    #[serde(default)]
    pub extra_http_headers: Vec<String>,
    #[serde(default)]
    pub needs_hls_proxy: bool,
    #[serde(default)]
    pub embedded_sub: EmbeddedSubtitleKind,
}

/// Canonical multi-alias identity passed to stream providers so we never prompt the user
/// for a playback query and never match spin-offs / OVAs by mistake.
#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct AnimeSearchIdentity {
    pub anilist_id: i64,
    pub mal_id: Option<i64>,
    pub title_english: Option<String>,
    pub title_romaji: String,
    pub title_native: Option<String>,
    pub synonyms: Vec<String>,
    pub season_year: Option<i64>,
    pub expected_episodes: Option<u32>,
    pub format: Option<String>,
}

impl AnimeSearchIdentity {
    pub fn from_query(anilist_id: i64, mal_id: Option<i64>, query: &str) -> Self {
        Self {
            anilist_id,
            mal_id,
            title_english: Some(query.to_string()),
            title_romaji: query.to_string(),
            title_native: None,
            synonyms: Vec::new(),
            season_year: None,
            expected_episodes: None,
            format: None,
        }
    }

    pub fn primary_query(&self) -> String {
        self.title_english
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .map(|t| t.trim().to_string())
            .unwrap_or_else(|| self.title_romaji.trim().to_string())
    }

    /// Deduplicated Latin-script aliases ordered by specificity for HTML/API search endpoints.
    pub fn ordered_aliases(&self) -> Vec<String> {
        let mut aliases: Vec<String> = Vec::new();
        let mut push_alias = |raw: &str| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return;
            }
            if !trimmed.chars().any(|c| c.is_ascii_alphanumeric()) {
                return;
            }
            if !aliases.iter().any(|a| a.eq_ignore_ascii_case(trimmed)) {
                aliases.push(trimmed.to_string());
            }
        };

        if let Some(ref eng) = self.title_english {
            push_alias(eng);
        }
        push_alias(&self.title_romaji);
        for syn in &self.synonyms {
            push_alias(syn);
        }
        aliases
    }
}

pub fn default_providers() -> Vec<ProviderOption> {
    vec![
        ProviderOption {
            id: "zoko".to_string(),
            name: "ZokoAnime".to_string(),
            server_label: "ZokoAnime".to_string(),
            master_url: None,
            qualities: vec![
                QualityOption::simple("1080p", ""),
                QualityOption::simple("720p", ""),
                QualityOption::simple("480p", ""),
                QualityOption::simple("360p", ""),
            ],
            subtitles: vec![SubtitleOption::default_english()],
            supports_sub: true,
            supports_dub: true,
            is_verified: false,
            verified_res: None,
            referer: Some("https://zokoanime.video/".to_string()),
            extra_http_headers: Vec::new(),
            needs_hls_proxy: false,
            embedded_sub: EmbeddedSubtitleKind::None,
        },
        ProviderOption {
            id: "hd1".to_string(),
            name: "MegaPlay HD-1".to_string(),
            server_label: "HD-1".to_string(),
            master_url: None,
            qualities: vec![
                QualityOption::simple("1080p", ""),
                QualityOption::simple("720p", ""),
                QualityOption::simple("480p", ""),
            ],
            subtitles: vec![SubtitleOption::default_english()],
            supports_sub: true,
            supports_dub: true,
            is_verified: false,
            verified_res: None,
            referer: Some("https://megaplay.buzz/".to_string()),
            extra_http_headers: Vec::new(),
            needs_hls_proxy: false,
            embedded_sub: EmbeddedSubtitleKind::None,
        },
        ProviderOption {
            id: "animegg".to_string(),
            name: "AnimeGG Direct".to_string(),
            server_label: "AnimeGG".to_string(),
            master_url: None,
            qualities: vec![
                QualityOption::simple("1080p", ""),
                QualityOption::simple("720p", ""),
                QualityOption::simple("480p", ""),
                QualityOption::simple("360p", ""),
            ],
            subtitles: vec![SubtitleOption::default_english()],
            supports_sub: true,
            supports_dub: true,
            is_verified: false,
            verified_res: None,
            referer: Some("https://www.animegg.org/".to_string()),
            extra_http_headers: Vec::new(),
            needs_hls_proxy: false,
            embedded_sub: EmbeddedSubtitleKind::HardsubEn,
        },
    ]
}

/// Filter out providers that did not verify available playable streams for this episode & audio mode.
pub fn filter_verified_providers(providers: Vec<ProviderOption>) -> Vec<ProviderOption> {
    providers
        .into_iter()
        .filter(|p| p.is_verified && p.master_url.as_deref().is_some_and(|u| !u.is_empty()))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub master_url: Option<String>,
    pub qualities: Vec<QualityOption>,
    pub subtitles: Vec<SubtitleOption>,
    #[serde(default)]
    pub audio_tracks: Vec<AudioTrackOption>,
    pub providers: Vec<ProviderOption>,
    pub dub_available: bool,
    #[serde(default)]
    pub ladder: Option<ResolvedStreamLadder>,
}

impl StreamInfo {
    #[allow(dead_code)]
    pub fn fallback() -> Self {
        Self {
            master_url: None,
            qualities: vec![
                QualityOption::simple("1080p", ""),
                QualityOption::simple("720p", ""),
            ],
            subtitles: vec![SubtitleOption::default_english()],
            audio_tracks: Vec::new(),
            providers: default_providers(),
            dub_available: false,
            ladder: None,
        }
    }
}

impl SubtitleOption {
    pub fn default_english() -> Self {
        Self {
            code: "eng".to_string(),
            name: "English".to_string(),
            stream_label: "English".to_string(),
            url: String::new(),
            source: SubtitleSource::StreamNative,
            mirror_urls: Vec::new(),
            provider_tag: Some("Native".to_string()),
        }
    }

    pub fn source_badge(&self) -> String {
        if let Some(ref tag) = self.provider_tag {
            if !tag.trim().is_empty() {
                return tag.clone();
            }
        }
        match self.source {
            SubtitleSource::StreamNative => "Native · 0ms".to_string(),
            SubtitleSource::ImdbExact => "OpenSubtitles".to_string(),
            SubtitleSource::ExternalVerified => "Verified".to_string(),
        }
    }

    pub fn is_stream_native(&self) -> bool {
        self.source == SubtitleSource::StreamNative && !self.url.is_empty() && !self.is_none()
    }

    /// Extract a clean keyword suitable for ani-cli's ANI_CLI_SUB_LANG matching
    pub fn lang_keyword(&self) -> &str {
        if self.code.starts_with("ara") {
            "Arabic"
        } else if self.code.starts_with("rus") {
            "Russian"
        } else if self.code.starts_with("hin") {
            "Hindi"
        } else if self.code.starts_with("ind") {
            "Indonesian"
        } else if self.code.starts_with("urd") {
            "Urdu"
        } else if self.code.starts_with("spa") {
            "Spanish"
        } else if self.code.starts_with("fra") {
            "French"
        } else if self.code.starts_with("ger") || self.code.starts_with("deu") {
            "German"
        } else if self.code.starts_with("ita") {
            "Italian"
        } else if self.code.starts_with("por") {
            "Portuguese"
        } else if self.code.starts_with("tur") {
            "Turkish"
        } else if self.code.starts_with("vie") {
            "Vietnamese"
        } else if self.code.starts_with("jpn") {
            "Japanese"
        } else if self.code.starts_with("zho") || self.code.starts_with("chi") {
            "Chinese"
        } else if self.code.starts_with("kor") {
            "Korean"
        } else if self.code.starts_with("pol") {
            "Polish"
        } else if self.code.starts_with("tha") {
            "Thai"
        } else if self.code.starts_with("nld") || self.code.starts_with("dut") {
            "Dutch"
        } else if self.code.starts_with("swe") {
            "Swedish"
        } else if self.code.starts_with("ell") || self.code.starts_with("gre") {
            "Greek"
        } else if self.code.starts_with("heb") {
            "Hebrew"
        } else if self.code.starts_with("fas") || self.code.starts_with("per") {
            "Persian"
        } else if self.code.starts_with("fil") || self.code.starts_with("tgl") {
            "Tagalog"
        } else if self.code.starts_with("ukr") {
            "Ukrainian"
        } else if self.code.starts_with("ces") || self.code.starts_with("cze") {
            "Czech"
        } else if self.code.starts_with("hun") {
            "Hungarian"
        } else if self.code.starts_with("ron") || self.code.starts_with("rum") {
            "Romanian"
        } else if self.code.starts_with("dan") {
            "Danish"
        } else if self.code.starts_with("fin") {
            "Finnish"
        } else if self.code.starts_with("nor") {
            "Norwegian"
        } else if self.code.starts_with("msa") || self.code.starts_with("may") {
            "Malay"
        } else if self.code.starts_with("eng") {
            "English"
        } else if self.is_none() {
            "none"
        } else {
            // First alphabetic word from stream_label
            self.stream_label
                .split(|c: char| !c.is_alphabetic())
                .next()
                .filter(|w| !w.is_empty())
                .unwrap_or("English")
        }
    }

    /// Synthetic option representing explicit "No subtitles".
    pub fn none_option() -> Self {
        Self {
            code: "none".to_string(),
            name: "No subtitles".to_string(),
            stream_label: "Off".to_string(),
            url: String::new(),
            source: SubtitleSource::StreamNative,
            mirror_urls: Vec::new(),
            provider_tag: None,
        }
    }

    /// True if this entry disables subtitles explicitly.
    pub fn is_none(&self) -> bool {
        self.code.eq_ignore_ascii_case("none")
    }

    /// Convert this option into an explicit `SubtitleSelection`.
    pub fn to_selection(&self) -> SubtitleSelection {
        if self.is_none() {
            SubtitleSelection::None
        } else {
            SubtitleSelection::Track {
                code: self.code.clone(),
                name: self.name.clone(),
                url: (!self.url.is_empty()).then(|| self.url.clone()),
            }
        }
    }

    /// Ensure `"No subtitles"` is present once at index `0` of `subtitles`.
    pub fn ensure_none_option_first(subtitles: &mut Vec<SubtitleOption>) {
        subtitles.retain(|s| !s.is_none());
        subtitles.insert(0, Self::none_option());
    }

    /// Select preferred subtitle index, falling back to English (then first track) if missing.
    /// Returns `(selected_index, used_english_fallback)`.
    pub fn select_index_with_english_fallback(
        subtitles: &[SubtitleOption],
        preferred: &str,
    ) -> (usize, bool) {
        let pref_lower = preferred.trim().to_ascii_lowercase();
        if matches!(pref_lower.as_str(), "none" | "off" | "no" | "no subtitles") {
            return (0, false);
        }

        if !pref_lower.is_empty() {
            if let Some((idx, _)) = subtitles.iter().enumerate().find(|(_, s)| {
                !s.is_none()
                    && (s.name.to_lowercase().contains(&pref_lower)
                        || s.code.to_lowercase().starts_with(&pref_lower)
                        || s.lang_keyword().eq_ignore_ascii_case(&pref_lower)
                        || s.stream_label.to_lowercase().contains(&pref_lower))
            }) {
                return (idx, false);
            }
        }

        if let Some((eng_idx, _)) = subtitles.iter().enumerate().find(|(_, s)| {
            !s.is_none()
                && (s.code.to_ascii_lowercase().starts_with("en")
                    || s.name.to_ascii_lowercase().contains("english")
                    || s.lang_keyword().eq_ignore_ascii_case("english"))
        }) {
            let fell_back = !pref_lower.is_empty()
                && !pref_lower.starts_with("en")
                && !pref_lower.contains("english");
            return (eng_idx, fell_back);
        }

        if let Some((first_idx, _)) = subtitles.iter().enumerate().find(|(_, s)| !s.is_none()) {
            return (first_idx, false);
        }

        (0, false)
    }
}

/// Prioritize core languages at the top of the subtitle track list:
/// 1. English
/// 2. Arabic
/// 3. Russian
/// 4. Indonesian (Bahasa Indonesia)
/// 5. Remaining languages in original order
pub fn prioritize_subtitles(subtitles: &mut [SubtitleOption]) {
    let lang_priority = |code: &str| -> usize {
        if code.starts_with("eng") {
            0
        } else if code.starts_with("ara") {
            1
        } else if code.starts_with("rus") {
            2
        } else if code.starts_with("ind") {
            3
        } else {
            4
        }
    };

    subtitles.sort_by_key(|s| lang_priority(&s.code));
}

fn resolve_hls_uri(base_url: &str, stream_path: &str) -> String {
    if stream_path.starts_with("http://") || stream_path.starts_with("https://") {
        stream_path.to_string()
    } else {
        format!("{}/{}", base_url, stream_path.trim_start_matches('/'))
    }
}

/// Parse complete video & audio variant ladder from an HLS master playlist.
pub fn parse_m3u8_ladder(
    master_url: &str,
    m3u8_content: &str,
    anime_id: i64,
    episode: u32,
    is_dub: bool,
    now_unix: i64,
) -> ResolvedStreamLadder {
    let base_url = match master_url.rfind('/') {
        Some(idx) => &master_url[..idx],
        None => master_url,
    };

    let mut audio_variants = Vec::new();
    let mut video_variants = Vec::new();
    let lines: Vec<&str> = m3u8_content.lines().map(|l| l.trim()).collect();

    for line in &lines {
        if !line.starts_with("#EXT-X-MEDIA:") {
            continue;
        }
        let media_type = extract_hls_attr(line, "TYPE").unwrap_or_default();
        if !media_type.eq_ignore_ascii_case("AUDIO") {
            continue;
        }
        let group_id = extract_hls_attr(line, "GROUP-ID").unwrap_or_default();
        let name_attr = extract_hls_attr(line, "NAME").unwrap_or_default();
        let lang_attr = extract_hls_attr(line, "LANGUAGE").unwrap_or_default();
        let is_default = extract_hls_attr(line, "DEFAULT")
            .is_some_and(|v| v.eq_ignore_ascii_case("YES"));
        let uri = extract_hls_attr(line, "URI")
            .filter(|u| !u.is_empty())
            .map(|u| resolve_hls_uri(base_url, &u));
        let (code, resolved_name) = resolve_lang_meta(&name_attr, &lang_attr);
        audio_variants.push(ResolvedAudioVariant {
            group_id,
            code,
            name: if !name_attr.is_empty() { name_attr } else { resolved_name },
            uri,
            is_default,
        });
    }

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with("#EXT-X-STREAM-INF:") {
            let height = extract_hls_attr(line, "RESOLUTION")
                .and_then(|dim| dim.split('x').nth(1).map(|s| s.to_string()))
                .and_then(|h| h.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u32>().ok())
                .unwrap_or(1080);

            let bw_bps = extract_hls_attr(line, "AVERAGE-BANDWIDTH")
                .or_else(|| extract_hls_attr(line, "BANDWIDTH"))
                .and_then(|v| v.trim_matches(|c: char| !c.is_ascii_digit()).parse::<u64>().ok())
                .unwrap_or(0);
            let tbr_kbps = if bw_bps > 0 {
                ((bw_bps + 500) / 1000).max(1) as u32
            } else {
                estimate_tbr_kbps_for_height(height)
            };

            let fps_x10 = extract_hls_attr(line, "FRAME-RATE")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|&f| f > 0.0 && f < 240.0)
                .map(|f| (f * 10.0).round() as u32)
                .unwrap_or(240);

            let vcodec = extract_hls_attr(line, "CODECS").filter(|s| !s.is_empty());
            let audio_group = extract_hls_attr(line, "AUDIO").filter(|s| !s.is_empty());

            let mut j = i + 1;
            while j < lines.len() && (lines[j].starts_with('#') || lines[j].is_empty()) {
                j += 1;
            }
            if j < lines.len() {
                let full_url = resolve_hls_uri(base_url, lines[j]);
                video_variants.push(ResolvedVideoVariant {
                    label: format!("{}p", height),
                    url: full_url,
                    height,
                    fps_x10,
                    tbr_kbps,
                    vcodec,
                    audio_group,
                });
            }
        }
        i += 1;
    }

    video_variants.sort_by_key(|v| std::cmp::Reverse((v.height, v.tbr_kbps)));

    if video_variants.is_empty() && !master_url.is_empty() {
        video_variants.push(ResolvedVideoVariant {
            label: "1080p".to_string(),
            url: master_url.to_string(),
            height: 1080,
            fps_x10: 240,
            tbr_kbps: estimate_tbr_kbps_for_height(1080),
            vcodec: None,
            audio_group: None,
        });
    }

    ResolvedStreamLadder {
        anime_id,
        episode,
        is_dub,
        master_url: (!master_url.is_empty()).then(|| master_url.to_string()),
        resolved_at_unix: now_unix,
        video_variants,
        audio_variants,
    }
}

/// Parse actual available video resolutions and explicit demuxed audio renditions from an HLS master playlist.
pub fn parse_m3u8_qualities_for_mode(
    master_url: &str,
    m3u8_content: &str,
    is_dub: bool,
) -> Vec<QualityOption> {
    let ladder = parse_m3u8_ladder(master_url, m3u8_content, 0, 0, is_dub, 0);
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for variant in ladder.video_variants {
        if !seen.insert(variant.label.clone()) {
            continue;
        }
        let mut audio_urls = Vec::new();
        let mut has_demuxed_audio = false;
        if let Some(ref group) = variant.audio_group {
            let mut matched: Vec<&ResolvedAudioVariant> = ladder
                .audio_variants
                .iter()
                .filter(|a| a.group_id == *group && a.uri.is_some())
                .collect();
            if !matched.is_empty() {
                has_demuxed_audio = true;
                matched.sort_by_key(|a| {
                    let is_eng = a.code.starts_with("eng") || a.code == "en";
                    let is_jpn = a.code.starts_with("jpn") || a.code == "ja";
                    if is_dub {
                        if is_eng { 0 } else if is_jpn { 1 } else if a.is_default { 2 } else { 3 }
                    } else if is_jpn {
                        0
                    } else if is_eng {
                        1
                    } else if a.is_default {
                        2
                    } else {
                        3
                    }
                });
                let mut seen_a = HashSet::new();
                for a in matched {
                    if let Some(ref uri) = a.uri {
                        if seen_a.insert(uri.clone()) {
                            audio_urls.push(uri.clone());
                        }
                    }
                }
            }
        }
        result.push(QualityOption {
            label: variant.label,
            url: variant.url,
            height: Some(variant.height),
            tbr_kbps: Some(variant.tbr_kbps),
            fps_x10: Some(variant.fps_x10),
            audio_urls,
            has_demuxed_audio,
            needs_hls_proxy: false,
        });
    }
    result
}

/// Parse actual available video resolutions from an HLS master playlist.
pub fn parse_m3u8_qualities(master_url: &str, m3u8_content: &str) -> Vec<QualityOption> {
    parse_m3u8_qualities_for_mode(master_url, m3u8_content, false)
}

/// Prioritize audio tracks: Japanese original first, English dub second,
/// then major dub languages followed by remaining tracks in original order.
pub fn prioritize_audio_tracks(tracks: &mut [AudioTrackOption]) {
    let lang_priority = |code: &str| -> usize {
        if code.starts_with("jpn") || code == "ja" {
            0
        } else if code.starts_with("eng") || code == "en" {
            1
        } else if code.starts_with("ara") {
            2
        } else if code.starts_with("spa") {
            3
        } else if code.starts_with("por") {
            4
        } else if code.starts_with("fra") || code.starts_with("fre") {
            5
        } else if code.starts_with("ger") || code.starts_with("deu") {
            6
        } else if code.starts_with("rus") {
            7
        } else if code.starts_with("ind") {
            8
        } else {
            9
        }
    };

    tracks.sort_by_key(|t| lang_priority(&t.code));
}

fn extract_hls_attr(line: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    let mut search_from = 0;
    while let Some(rel_idx) = line[search_from..].find(&needle) {
        let abs_idx = search_from + rel_idx;
        let boundary_ok = abs_idx == 0
            || matches!(
                line.as_bytes()[abs_idx - 1],
                b':' | b',' | b' ' | b'\t'
            );
        if boundary_ok {
            let val_part = &line[abs_idx + needle.len()..];
            if let Some(after_quote) = val_part.strip_prefix('"') {
                if let Some(end_q) = after_quote.find('"') {
                    return Some(after_quote[..end_q].trim().to_string());
                }
            } else {
                let end = val_part.find(',').unwrap_or(val_part.len());
                return Some(val_part[..end].trim().to_string());
            }
        }
        search_from = abs_idx + needle.len();
    }
    None
}

/// Parse actual available audio / dub language tracks from `#EXT-X-MEDIA:TYPE=AUDIO` entries in an HLS master playlist.
pub fn parse_m3u8_audio_tracks(m3u8_content: &str) -> Vec<AudioTrackOption> {
    let mut tracks = Vec::new();
    let mut seen_codes = HashSet::new();

    for raw_line in m3u8_content.lines() {
        let line = raw_line.trim();
        if !line.starts_with("#EXT-X-MEDIA:") {
            continue;
        }
        let media_type = extract_hls_attr(line, "TYPE").unwrap_or_default();
        if !media_type.eq_ignore_ascii_case("AUDIO") {
            continue;
        }

        let name_attr = extract_hls_attr(line, "NAME").unwrap_or_default();
        let lang_attr = extract_hls_attr(line, "LANGUAGE").unwrap_or_default();
        let is_default = extract_hls_attr(line, "DEFAULT")
            .is_some_and(|v| v.eq_ignore_ascii_case("YES"));

        let (code, resolved_name) = resolve_lang_meta(&name_attr, &lang_attr);
        if seen_codes.insert(code.clone()) {
            tracks.push(AudioTrackOption {
                code,
                name: resolved_name.clone(),
                stream_label: if !name_attr.is_empty() {
                    name_attr
                } else {
                    resolved_name
                },
                is_default,
            });
        }
    }

    prioritize_audio_tracks(&mut tracks);
    tracks
}

/// Dynamically fetch verified stream info (qualities, subtitles, and direct master URL)
/// for a specific anime episode. Automatically queries and merges community multi-language
/// subtitle tracks (Arabic, Spanish, French, German, Italian, etc.) if not already present in the stream.
pub async fn fetch_stream_info(
    anilist_id: i64,
    query_title: &str,
    episode: u32,
    is_dub: bool,
) -> StreamInfo {
    fetch_stream_info_with_mal(anilist_id, None, query_title, episode, is_dub).await
}

/// Variant of `fetch_stream_info` that reuses a cached MyAnimeList ID when available
/// to skip the AniList GraphQL `idMal` roundtrip.
pub async fn fetch_stream_info_with_mal(
    anilist_id: i64,
    mal_id_hint: Option<i64>,
    query_title: &str,
    episode: u32,
    is_dub: bool,
) -> StreamInfo {
    fetch_stream_info_with_network(
        anilist_id,
        mal_id_hint,
        query_title,
        episode,
        is_dub,
        false,
        5,
    )
    .await
}

/// Dynamically fetch verified stream info (qualities, subtitles, master URL, and strictly filtered
/// verified providers) for a specific anime episode from a single search title.
pub async fn fetch_stream_info_with_network(
    anilist_id: i64,
    mal_id_hint: Option<i64>,
    query_title: &str,
    episode: u32,
    is_dub: bool,
    force_ipv4: bool,
    timeout_secs: u64,
) -> StreamInfo {
    let identity = AnimeSearchIdentity::from_query(anilist_id, mal_id_hint, query_title);
    fetch_stream_info_with_identity(&identity, episode, is_dub, force_ipv4, timeout_secs).await
}

/// Inspect segment 0 of an HLS playlist to verify the CDN is actually serving valid media bytes
/// (not HTTP 403/404 or HTML) and detect disguised fake PNG/GIF/JPEG segment prefixes.
/// Returns `(is_reachable, needs_hls_proxy)`.
async fn probe_hls_segment_health(
    client: &reqwest::Client,
    playlist_url: &str,
    referer: &str,
) -> (bool, bool) {
    if playlist_url.is_empty() {
        return (false, false);
    }
    let Ok(resp) = client
        .get(playlist_url)
        .header("Referer", referer)
        .timeout(Duration::from_secs(4))
        .send()
        .await
    else {
        return (false, false);
    };
    if !resp.status().is_success() {
        return (false, false);
    }
    let Ok(body) = resp.text().await else {
        return (false, false);
    };
    if !body.contains("#EXTM3U") {
        return (false, false);
    }

    let base_url = playlist_url.rfind('/').map(|i| &playlist_url[..i]).unwrap_or(playlist_url);
    let mut first_target: Option<String> = None;
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        first_target = Some(resolve_hls_uri(base_url, line));
        break;
    }
    let Some(target_url) = first_target else {
        return (false, false);
    };

    // If caller handed us a master playlist, recurse one level into the first variant.
    let target_clean = target_url.split('?').next().unwrap_or(&target_url);
    if target_clean.to_ascii_lowercase().ends_with(".m3u8") {
        let Ok(v_resp) = client
            .get(&target_url)
            .header("Referer", referer)
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            return (false, false);
        };
        if !v_resp.status().is_success() {
            return (false, false);
        }
        let Ok(v_body) = v_resp.text().await else {
            return (false, false);
        };
        let v_base = target_url.rfind('/').map(|i| &target_url[..i]).unwrap_or(&target_url);
        let seg0 = v_body
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| resolve_hls_uri(v_base, l));
        let Some(seg0_url) = seg0 else {
            return (false, false);
        };
        return probe_segment_zero_bytes(client, &seg0_url, referer).await;
    }

    probe_segment_zero_bytes(client, &target_url, referer).await
}

fn is_html_or_text_error_payload(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    // Valid MPEG-TS sync byte (0x47) or disguised image header (PNG/JPEG/GIF/WEBP) is real media.
    if bytes[0] == 0x47
        || crate::services::hls_proxy::detect_disguised_image_prefix(bytes).is_some()
    {
        return false;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(128)])
        .trim_start()
        .to_ascii_lowercase();
    head.starts_with("<!doctype")
        || head.starts_with("<html")
        || head.contains("<html")
        || head.contains("<!doctype")
        || head.starts_with("{\"error\"")
        || head.starts_with("403 forbidden")
        || head.starts_with("404 not found")
        || head.starts_with("access denied")
}

async fn read_up_to_64k(mut resp: reqwest::Response) -> Option<Vec<u8>> {
    const LIMIT: usize = 65_536;
    let mut buf = Vec::with_capacity(LIMIT);
    while buf.len() < LIMIT {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                let take = (LIMIT - buf.len()).min(chunk.len());
                buf.extend_from_slice(&chunk[..take]);
            }
            Ok(None) => break,
            Err(_) => {
                if buf.is_empty() {
                    return None;
                }
                break;
            }
        }
    }
    Some(buf)
}

async fn probe_segment_zero_bytes(
    client: &reqwest::Client,
    seg_url: &str,
    referer: &str,
) -> (bool, bool) {
    let t0 = std::time::Instant::now();
    let resp = match client
        .get(seg_url)
        .header("Referer", referer)
        .header("Range", "bytes=0-65535")
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return (false, false),
    };

    // Some HLS edge CDNs reject Range headers (403/405/416) OR ignore Range and stream a full 20MB
    // segment with 200 OK; always cap reads at 64 KiB so healthy CDNs never time out the probe.
    let bytes: Vec<u8> = if resp.status().is_success() {
        let Some(b) = read_up_to_64k(resp).await else {
            return (false, false);
        };
        b
    } else if matches!(resp.status().as_u16(), 403 | 405 | 416) {
        let Ok(full_resp) = client
            .get(seg_url)
            .header("Referer", referer)
            .timeout(Duration::from_secs(5))
            .send()
            .await
        else {
            return (false, false);
        };
        if !full_resp.status().is_success() {
            return (false, false);
        }
        let Some(b) = read_up_to_64k(full_resp).await else {
            return (false, false);
        };
        b
    } else {
        return (false, false);
    };

    if is_html_or_text_error_payload(&bytes) {
        return (false, false);
    }
    // Measure actual video CDN throughput (KiB/s) so throttled CDNs (e.g. 69 KiB/s) are
    // demoted below fast mirrors even if their HTML metadata page scraped quickly.
    if bytes.len() >= 16_384 {
        let secs = t0.elapsed().as_secs_f64().max(0.015);
        let kbps = ((bytes.len() as f64 / 1024.0) / secs).round() as u64;
        if let Some(fam) = provider_family_from_referer(referer) {
            record_provider_cdn_speed(fam, kbps);
        }
    }
    let needs_proxy = crate::services::hls_proxy::detect_disguised_image_prefix(&bytes).is_some();
    (true, needs_proxy)
}

fn slice_at_most_bytes(s: &str, start: usize, max_len: usize) -> &str {
    let mut lo = start.min(s.len());
    while lo < s.len() && !s.is_char_boundary(lo) {
        lo += 1;
    }
    let mut hi = lo.saturating_add(max_len).min(s.len());
    while hi > lo && !s.is_char_boundary(hi) {
        hi -= 1;
    }
    &s[lo..hi]
}

fn parse_total_bytes_from_headers(headers: &reqwest::header::HeaderMap, status: reqwest::StatusCode) -> Option<u64> {
    if let Some(cr) = headers.get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok()) {
        if let Some((_, total_str)) = cr.rsplit_once('/') {
            if let Ok(total) = total_str.trim().parse::<u64>() {
                return Some(total);
            }
        }
    }
    if status == reqwest::StatusCode::OK {
        if let Some(cl) = headers.get(reqwest::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()) {
            if let Ok(total) = cl.trim().parse::<u64>() {
                return Some(total);
            }
        }
    }
    None
}

async fn verify_mp4_stream(
    client: &reqwest::Client,
    mp4_url: &str,
    referer: &str,
    min_total_bytes: u64,
) -> bool {
    if mp4_url.is_empty() {
        return false;
    }
    if let Ok(resp) = client
        .get(mp4_url)
        .header("Referer", referer)
        .header("Range", "bytes=0-63")
        .timeout(Duration::from_secs(4))
        .send()
        .await
    {
        let status = resp.status();
        if status.is_success() {
            if let Some(total) = parse_total_bytes_from_headers(resp.headers(), status) {
                if total > 0 && total < min_total_bytes {
                    return false;
                }
            }
            if let Ok(bytes) = resp.bytes().await {
                if bytes.len() >= 8 {
                    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(32)]).to_ascii_lowercase();
                    if head.contains("<html") || head.contains("<!doctype") {
                        return false;
                    }
                    let is_mp4_box = bytes.get(4..8) == Some(b"ftyp")
                        || bytes.get(4..8) == Some(b"moov")
                        || bytes.get(4..8) == Some(b"mdat")
                        || bytes.starts_with(b"\x1a\x45\xdf\xa3");
                    return is_mp4_box || min_total_bytes == 0;
                }
            }
        }
    }
    false
}

#[allow(dead_code)]
async fn verify_mp4_reachable(
    client: &reqwest::Client,
    mp4_url: &str,
    referer: &str,
) -> bool {
    verify_mp4_stream(client, mp4_url, referer, 0).await
}

fn normalize_stream_dedup_key(url: &str) -> String {
    let without_query = url.split('?').next().unwrap_or(url);
    without_query
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .to_ascii_lowercase()
}

fn m3u8_has_embedded_subtitles(m3u8_content: &str) -> bool {
    m3u8_content.lines().any(|line| {
        let trimmed = line.trim();
        trimmed.starts_with("#EXT-X-MEDIA:")
            && extract_hls_attr(trimmed, "TYPE").is_some_and(|t| t.eq_ignore_ascii_case("SUBTITLES"))
    })
}

/// Rank providers for a desired subtitle language: when the user wants a non-English/non-Off
/// track (e.g. Arabic), prioritize `Clean` raw-video streams ahead of `HardsubEn` streams.
pub fn sort_providers_for_sub_lang(providers: &mut [ProviderOption], sub_lang_or_code: &str) {
    let lower = sub_lang_or_code.trim().to_ascii_lowercase();
    let wants_non_english = !lower.is_empty()
        && lower != "none"
        && lower != "off"
        && !lower.starts_with("eng")
        && lower != "en";
    providers.sort_by_key(|p| {
        let embed_penalty: u8 = if wants_non_english && p.embedded_sub.has_baked_english() {
            1
        } else {
            0
        };
        (embed_penalty, provider_speed_sort_key(&p.id))
    });
}

#[derive(Debug, Clone, Copy)]
struct ProviderSpeedStats {
    avg_ms: u64,
    /// Measured real video segment CDN throughput in KiB/s (takes precedence over HTML scrape RTT).
    cdn_kbps: Option<u64>,
    consecutive_failures: u8,
    last_fail_at: Option<std::time::Instant>,
}

fn provider_speed_table() -> &'static std::sync::Mutex<HashMap<String, ProviderSpeedStats>> {
    static TABLE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, ProviderSpeedStats>>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn provider_family_key(id: &str) -> &'static str {
    if id.starts_with("megaplay") {
        "megaplay"
    } else if id.starts_with("anizone") {
        "anizone"
    } else if id.starts_with("animeonsen") {
        "animeonsen"
    } else if id.starts_with("vidmoly") || id.contains("9anime") {
        "9anime"
    } else if id.starts_with("hd") || id.contains("hianime") {
        "hianime"
    } else if id.starts_with("zoko") {
        "zoko"
    } else if id.starts_with("animeheaven") {
        "animeheaven"
    } else if id.starts_with("animegg") {
        "animegg"
    } else {
        "other"
    }
}

fn provider_family_from_referer(referer: &str) -> Option<&'static str> {
    let r = referer.to_ascii_lowercase();
    if r.contains("megaplay") {
        Some("megaplay")
    } else if r.contains("anizone") || r.contains("vid-cdn.xyz") {
        Some("anizone")
    } else if r.contains("animeonsen") {
        Some("animeonsen")
    } else if r.contains("zokoanime") {
        Some("zoko")
    } else if r.contains("vidmoly") || r.contains("9anime") {
        Some("9anime")
    } else if r.contains("hianime") {
        Some("hianime")
    } else if r.contains("animeheaven") {
        Some("animeheaven")
    } else if r.contains("animegg") {
        Some("animegg")
    } else {
        None
    }
}

/// Record real video segment CDN throughput (KiB/s) measured during health probing or playback.
pub fn record_provider_cdn_speed(family: &str, kbps: u64) {
    if let Ok(mut map) = provider_speed_table().lock() {
        let clamped = kbps.clamp(1, 100_000);
        let entry = map.entry(family.to_string()).or_insert(ProviderSpeedStats {
            avg_ms: 1500,
            cdn_kbps: Some(clamped),
            consecutive_failures: 0,
            last_fail_at: None,
        });
        entry.cdn_kbps = Some(match entry.cdn_kbps {
            Some(prev) => (prev * 2 + clamped) / 3,
            None => clamped,
        });
    }
}

const PROVIDER_COOLDOWN_THRESHOLD: u8 = 4;
const PROVIDER_COOLDOWN_WINDOW: Duration = Duration::from_secs(45);

/// Record a provider probe outcome (milliseconds on success, or failure) so Solus avoids stalling
/// on repeatedly dead mirrors without creating a self-perpetuating cooldown loop.
pub fn record_provider_probe_result(family: &str, elapsed_ms: u64, succeeded: bool) {
    if let Ok(mut map) = provider_speed_table().lock() {
        let entry = map.entry(family.to_string()).or_insert(ProviderSpeedStats {
            avg_ms: elapsed_ms.clamp(100, 10_000),
            cdn_kbps: None,
            consecutive_failures: 0,
            last_fail_at: None,
        });
        if succeeded {
            entry.avg_ms = ((entry.avg_ms * 3) + elapsed_ms.clamp(50, 10_000)) / 4;
            entry.consecutive_failures = 0;
            entry.last_fail_at = None;
        } else {
            let already_cooling = entry.consecutive_failures >= PROVIDER_COOLDOWN_THRESHOLD
                && entry
                    .last_fail_at
                    .is_some_and(|t| t.elapsed() < PROVIDER_COOLDOWN_WINDOW);
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            // Never endlessly extend an active cooldown window when a shortened probe fails;
            // once the 45s window elapses, the next probe gets a full timeout to recover cleanly.
            if !already_cooling {
                entry.last_fail_at = Some(std::time::Instant::now());
            }
        }
    }
}

/// Clear all provider failure counters and cooldown windows (used by `[r] Retry` and dual-stack fallback).
pub fn reset_provider_cooldowns() {
    if let Ok(mut map) = provider_speed_table().lock() {
        for st in map.values_mut() {
            st.consecutive_failures = 0;
            st.last_fail_at = None;
        }
    }
}

fn provider_in_cooldown(family: &str) -> bool {
    let Ok(mut map) = provider_speed_table().lock() else {
        return false;
    };
    let Some(st) = map.get_mut(family) else {
        return false;
    };
    if st.consecutive_failures < PROVIDER_COOLDOWN_THRESHOLD {
        return false;
    }
    match st.last_fail_at {
        Some(t) if t.elapsed() < PROVIDER_COOLDOWN_WINDOW => true,
        _ => {
            // Cooldown expired: grant a clean full-timeout probe so recovered providers aren't starved.
            st.consecutive_failures = 0;
            st.last_fail_at = None;
            false
        }
    }
}

/// Sort key combining real video CDN throughput tier with clean-stream quality priority.
/// Fast CDNs (>=500 KiB/s) preserve natural quality order (MegaPlay > Vidmoly > AnimeHeaven > Zoko),
/// whereas throttled CDNs (<250 KiB/s, e.g. 69 KiB/s) are automatically demoted below healthy mirrors.
pub fn provider_speed_sort_key(id: &str) -> (u8, u64, u8) {
    let family = provider_family_key(id);
    let base = provider_rank_priority(id);
    if let Ok(map) = provider_speed_table().lock() {
        if let Some(st) = map.get(family) {
            if st.consecutive_failures >= PROVIDER_COOLDOWN_THRESHOLD {
                return (3, st.consecutive_failures as u64, base);
            }
            if let Some(kbps) = st.cdn_kbps {
                let tier = if kbps >= 500 {
                    0 // Fast CDN
                } else if kbps >= 250 {
                    1 // Moderate CDN
                } else {
                    2 // Throttled CDN (demote below healthy mirrors)
                };
                return (tier, base as u64, base);
            }
        }
    }
    (0, base as u64, base)
}

fn provider_rank_priority(id: &str) -> u8 {
    match id {
        "megaplay_mal" | "hd1" => 0,
        "anizone" => 1,
        "animeonsen" => 2,
        "vidmoly" => 3,
        "animeheaven" => 4,
        "animegg" => 5,
        "zoko" => 6,
        "megaplay_hsub" => 7,
        "hd2" => 8,
        _ => 9,
    }
}

#[derive(Default)]
struct ProgressiveProbeAccumulator {
    zoko_res: Option<StreamInfo>,
    zoko_dub: bool,
    zoko_proxy: bool,
    zoko_hsub: bool,
    combined_hls_provs: Vec<(StreamInfo, ProviderOption)>,
    animeheaven_prov: Option<ProviderOption>,
    animegg_prov: Option<ProviderOption>,
    ext_subs: Vec<SubtitleOption>,
}

impl ProgressiveProbeAccumulator {
    fn assemble_snapshot(
        &self,
        identity: &AnimeSearchIdentity,
        episode: u32,
        is_dub: bool,
        verified_subs_override: Option<Vec<SubtitleOption>>,
    ) -> StreamInfo {
        let mut info = if let Some((best_hls, _)) = self.combined_hls_provs.first() {
            let mut cloned = best_hls.clone();
            cloned.dub_available = cloned.dub_available || self.zoko_dub || is_dub;
            cloned
        } else if let Some(ref z_info) = self.zoko_res {
            let mut cloned = z_info.clone();
            cloned.dub_available = cloned.dub_available || self.zoko_dub || is_dub;
            cloned
        } else if let Some(ref ah) = self.animeheaven_prov {
            StreamInfo {
                master_url: ah.master_url.clone(),
                qualities: ah.qualities.clone(),
                subtitles: vec![SubtitleOption::default_english()],
                audio_tracks: Vec::new(),
                providers: Vec::new(),
                dub_available: is_dub || ah.supports_dub,
                ladder: None,
            }
        } else if let Some(ref agg) = self.animegg_prov {
            StreamInfo {
                master_url: agg.master_url.clone(),
                qualities: agg.qualities.clone(),
                subtitles: vec![SubtitleOption::default_english()],
                audio_tracks: Vec::new(),
                providers: Vec::new(),
                dub_available: is_dub || agg.supports_dub,
                ladder: None,
            }
        } else {
            StreamInfo {
                master_url: None,
                qualities: Vec::new(),
                subtitles: vec![SubtitleOption::default_english()],
                audio_tracks: Vec::new(),
                providers: Vec::new(),
                dub_available: false,
                ladder: None,
            }
        };

        if let Some(ref mut ladder) = info.ladder {
            ladder.anime_id = identity.anilist_id;
            ladder.episode = episode;
            ladder.is_dub = is_dub;
        }

        // Merge subtitles discovered across all resolved sources (StreamNative prioritized)
        let mut existing_idx: HashMap<String, usize> = HashMap::new();
        for (idx, sub) in info.subtitles.iter().enumerate() {
            existing_idx.insert(sub.code.clone(), idx);
        }
        let mut merge_sub = |sub: SubtitleOption| {
            if sub.url.is_empty() {
                return;
            }
            if let Some(&idx) = existing_idx.get(&sub.code) {
                let slot = &mut info.subtitles[idx];
                if slot.url.is_empty() {
                    *slot = sub;
                } else if slot.source != SubtitleSource::StreamNative
                    && sub.source == SubtitleSource::StreamNative
                {
                    let old_url = slot.url.clone();
                    let mut mirrors = sub.mirror_urls.clone();
                    if !old_url.is_empty() && old_url != sub.url && !mirrors.contains(&old_url) {
                        mirrors.push(old_url);
                    }
                    for m in &slot.mirror_urls {
                        if m != &sub.url && !mirrors.contains(m) && mirrors.len() < 4 {
                            mirrors.push(m.clone());
                        }
                    }
                    *slot = sub;
                    slot.mirror_urls = mirrors;
                } else {
                    if sub.url != slot.url
                        && !slot.mirror_urls.contains(&sub.url)
                        && slot.mirror_urls.len() < 4
                    {
                        slot.mirror_urls.push(sub.url);
                    }
                    for m in sub.mirror_urls {
                        if m != slot.url && !slot.mirror_urls.contains(&m) && slot.mirror_urls.len() < 4
                        {
                            slot.mirror_urls.push(m);
                        }
                    }
                }
            } else {
                let idx = info.subtitles.len();
                existing_idx.insert(sub.code.clone(), idx);
                info.subtitles.push(sub);
            }
        };
        if let Some(ref z_info) = self.zoko_res {
            for sub in &z_info.subtitles {
                merge_sub(sub.clone());
            }
        }
        for (hi_info, _) in &self.combined_hls_provs {
            for sub in &hi_info.subtitles {
                merge_sub(sub.clone());
            }
        }
        for ext in &self.ext_subs {
            merge_sub(ext.clone());
        }

        if let Some(verified_subs) = verified_subs_override {
            info.subtitles = verified_subs;
            SubtitleOption::ensure_none_option_first(&mut info.subtitles);
        } else {
            info.subtitles = crate::services::subsync::quick_prepare_stream_native_subtitles(&info.subtitles);
        }

        let mut all_subtitles = info.subtitles.clone();
        SubtitleOption::ensure_none_option_first(&mut all_subtitles);
        let dub_avail = info.dub_available
            || (!self.combined_hls_provs.is_empty()
                && self.combined_hls_provs.iter().any(|(_, p)| p.supports_dub))
            || self.animeheaven_prov.as_ref().is_some_and(|p| p.supports_dub)
            || self.animegg_prov.as_ref().is_some_and(|p| p.supports_dub);

        let mut verified_providers: Vec<ProviderOption> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut seen_stream_keys: HashSet<String> = HashSet::new();

        if let Some(ref z_info) = self.zoko_res {
            if let Some(ref m_url) = z_info.master_url {
                if !m_url.is_empty() && !z_info.qualities.is_empty() {
                    let best_res = z_info.qualities.first().map(|q| q.label.clone());
                    verified_providers.push(ProviderOption {
                        id: "zoko".to_string(),
                        name: if self.zoko_hsub {
                            "ZokoAnime (Hardsub)".to_string()
                        } else {
                            "ZokoAnime".to_string()
                        },
                        server_label: if self.zoko_proxy {
                            "ZokoAnime Direct (Proxy)".to_string()
                        } else {
                            "ZokoAnime Direct".to_string()
                        },
                        master_url: Some(m_url.clone()),
                        qualities: z_info.qualities.clone(),
                        subtitles: if self.zoko_hsub {
                            Vec::new()
                        } else {
                            all_subtitles.clone()
                        },
                        supports_sub: true,
                        supports_dub: self.zoko_dub || dub_avail,
                        is_verified: true,
                        verified_res: best_res,
                        referer: Some("https://zokoanime.video/".to_string()),
                        extra_http_headers: Vec::new(),
                        needs_hls_proxy: self.zoko_proxy,
                        embedded_sub: if self.zoko_hsub {
                            EmbeddedSubtitleKind::HardsubEn
                        } else {
                            EmbeddedSubtitleKind::None
                        },
                    });
                    seen_ids.insert("zoko".to_string());
                    seen_stream_keys.insert(normalize_stream_dedup_key(m_url));
                }
            }
        }

        for (hi_info, hi_prov_ref) in &self.combined_hls_provs {
            let mut hi_prov = hi_prov_ref.clone();
            let Some(ref m_url) = hi_prov.master_url else {
                continue;
            };
            if m_url.is_empty() {
                continue;
            }
            let dedup_key = normalize_stream_dedup_key(m_url);
            if !seen_ids.insert(hi_prov.id.clone()) || !seen_stream_keys.insert(dedup_key) {
                continue;
            }
            if hi_prov.qualities.is_empty() {
                hi_prov.qualities = hi_info.qualities.clone();
            }
            hi_prov.subtitles = if hi_prov.embedded_sub.has_baked_english() {
                Vec::new()
            } else {
                all_subtitles.clone()
            };
            hi_prov.is_verified = true;
            hi_prov.verified_res = hi_prov.qualities.first().map(|q| q.label.clone());
            verified_providers.push(hi_prov);
        }

        if let Some(mut ah_prov) = self.animeheaven_prov.clone() {
            if ah_prov.master_url.as_deref().is_some_and(|u| !u.is_empty())
                && seen_ids.insert(ah_prov.id.clone())
            {
                ah_prov.subtitles = if ah_prov.embedded_sub.has_baked_english() {
                    Vec::new()
                } else {
                    all_subtitles.clone()
                };
                ah_prov.is_verified = true;
                verified_providers.push(ah_prov);
            }
        }

        if let Some(mut agg_prov) = self.animegg_prov.clone() {
            if agg_prov.master_url.as_deref().is_some_and(|u| !u.is_empty())
                && seen_ids.insert(agg_prov.id.clone())
            {
                agg_prov.subtitles = if agg_prov.embedded_sub.has_baked_english() {
                    Vec::new()
                } else {
                    all_subtitles.clone()
                };
                agg_prov.is_verified = true;
                verified_providers.push(agg_prov);
            }
        }

        if !verified_providers.is_empty()
            && verified_providers.iter().all(|p| p.embedded_sub.has_baked_english())
        {
            info.subtitles = Vec::new();
        }

        verified_providers.sort_by_key(|p| provider_speed_sort_key(&p.id));
        info.providers = filter_verified_providers(verified_providers);
        info.dub_available = dub_avail;
        info
    }

    fn collect_raw_subtitles(&self, identity: &AnimeSearchIdentity, episode: u32, is_dub: bool) -> Vec<SubtitleOption> {
        let mut raw: Vec<SubtitleOption> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        let mut push_sub = |sub: SubtitleOption| {
            if sub.url.is_empty() {
                return;
            }
            if let Some(&idx) = seen.get(&sub.code) {
                let slot = &mut raw[idx];
                if slot.source != SubtitleSource::StreamNative && sub.source == SubtitleSource::StreamNative {
                    let old_url = slot.url.clone();
                    let mut mirrors = sub.mirror_urls.clone();
                    if !old_url.is_empty() && old_url != sub.url && !mirrors.contains(&old_url) {
                        mirrors.push(old_url);
                    }
                    *slot = sub;
                    slot.mirror_urls = mirrors;
                } else if sub.url != slot.url
                    && !slot.mirror_urls.contains(&sub.url)
                    && slot.mirror_urls.len() < 4
                {
                    slot.mirror_urls.push(sub.url);
                }
            } else {
                let idx = raw.len();
                seen.insert(sub.code.clone(), idx);
                raw.push(sub);
            }
        };
        if let Some(ref z) = self.zoko_res {
            for s in &z.subtitles {
                push_sub(s.clone());
            }
        }
        for (hi, _) in &self.combined_hls_provs {
            for s in &hi.subtitles {
                push_sub(s.clone());
            }
        }
        for ext in &self.ext_subs {
            push_sub(ext.clone());
        }
        let _ = (identity, episode, is_dub);
        raw
    }
}

/// Total independent provider tasks launched per progressive discovery pass
/// (`zoko`, `megaplay`, `9anime`, `hianime`, `animeheaven`, `animegg`, `anizone`, `animeonsen`).
pub const PROVIDER_PROBE_TOTAL: u8 = 8;

/// Current phase of subtitle track discovery & 3-gate verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubLoadStage {
    #[default]
    Scanning,
    Verifying,
    Ready,
}

/// Real-time, non-faked completion progress for both Provider and Subtitle discovery panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamLoadProgress {
    pub provider_done: u8,
    pub provider_total: u8,
    pub provider_pct: u8,
    pub sub_done: u16,
    pub sub_total: u16,
    pub sub_pct: u8,
    pub sub_stage: SubLoadStage,
    pub retrying_dual_stack: bool,
}

impl Default for StreamLoadProgress {
    fn default() -> Self {
        Self {
            provider_done: 0,
            provider_total: PROVIDER_PROBE_TOTAL,
            provider_pct: 0,
            sub_done: 0,
            sub_total: 0,
            sub_pct: 0,
            sub_stage: SubLoadStage::Scanning,
            retrying_dual_stack: false,
        }
    }
}

/// Compute honest provider completion percentage (`0..=100`).
pub fn compute_provider_pct(done: u8, total: u8) -> u8 {
    if total == 0 {
        return 100;
    }
    (((done as u32) * 100) / (total as u32)).min(100) as u8
}

/// Compute honest subtitle discovery & verification percentage (`0..=100`):
/// - `Scanning`: provider-native scan (`0..=15%`) + external subtitle search (`+25%`, max `40%`)
/// - `Verifying`: 0ms anchor ready (`50%`) + per-track 3-gate checks (`50%..=100%`)
/// - `Ready`: `100%`
pub fn compute_sub_pct(
    provider_done: u8,
    provider_total: u8,
    ext_subs_done: bool,
    stage: SubLoadStage,
    anchor_ready: bool,
    sub_done: u16,
    sub_total: u16,
) -> u8 {
    match stage {
        SubLoadStage::Ready => 100,
        SubLoadStage::Scanning => {
            let prov_part = if provider_total == 0 {
                15
            } else {
                (((provider_done as u32) * 15) / (provider_total as u32)).min(15) as u8
            };
            let ext_part = if ext_subs_done { 25 } else { 0 };
            (prov_part + ext_part).min(40)
        }
        SubLoadStage::Verifying => {
            if !anchor_ready {
                40
            } else if sub_total == 0 {
                100
            } else {
                let verify_part = (((sub_done as u32) * 50) / (sub_total as u32)).min(50) as u8;
                (50 + verify_part).min(100)
            }
        }
    }
}

enum ProbeBatch {
    Zoko(Option<StreamInfo>, bool, bool, bool),
    MalSkipped,
    Hls(&'static str, Vec<(StreamInfo, ProviderOption)>),
    AnimeHeaven(Option<ProviderOption>),
    AnimeGg(Option<ProviderOption>),
    ExternalSubs(Vec<SubtitleOption>),
}

/// Fastest-first progressive stream discovery across all independent verified providers.
/// Fires every provider concurrently at `t = 0ms` (never blocking non-MAL sources on `fetch_mal_id`)
/// and invokes `on_update(snapshot, still_probing)` the instant the first healthy provider resolves,
/// then streams additional providers and finally 3-gate verified subtitles without freezing the UI.
///
/// If `force_ipv4` is enabled and all providers return empty (e.g., IPv6-only Wi-Fi or broken IPv4 NAT),
/// automatically retries once on dual-stack (`force_ipv4 = false`) before giving up.
#[allow(dead_code)]
pub async fn fetch_stream_info_progressive<F>(
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
    force_ipv4: bool,
    timeout_secs: u64,
    on_update: F,
) -> StreamInfo
where
    F: FnMut(StreamInfo, bool) + Send,
{
    fetch_stream_info_progressive_with_progress(
        identity,
        episode,
        is_dub,
        force_ipv4,
        timeout_secs,
        on_update,
        |_| {},
    )
    .await
}

/// Progressive stream discovery with real-time `0% -> 100%` progress notifications for both
/// Provider probing and 3-gate Subtitle verification.
pub async fn fetch_stream_info_progressive_with_progress<F, P>(
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
    force_ipv4: bool,
    timeout_secs: u64,
    mut on_update: F,
    on_progress: P,
) -> StreamInfo
where
    F: FnMut(StreamInfo, bool) + Send,
    P: Fn(StreamLoadProgress) + Send + Sync,
{
    let first = fetch_stream_info_progressive_once(
        identity,
        episode,
        is_dub,
        force_ipv4,
        timeout_secs,
        false,
        force_ipv4,
        &mut on_update,
        &on_progress,
    )
    .await;

    if first.providers.is_empty() && force_ipv4 {
        crate::services::diagnostics::log_warn(
            "PROVIDER",
            &format!(
                "0 providers resolved with force_ipv4=true for '{}' (anilist={} mal={:?} ep={} dub={}) — retrying dual-stack",
                identity.primary_query(),
                identity.anilist_id,
                identity.mal_id,
                episode,
                is_dub
            ),
        );
        reset_provider_cooldowns();
        on_progress(StreamLoadProgress {
            retrying_dual_stack: true,
            ..Default::default()
        });
        return fetch_stream_info_progressive_once(
            identity,
            episode,
            is_dub,
            false,
            timeout_secs,
            true,
            false,
            &mut on_update,
            &on_progress,
        )
        .await;
    }

    first
}

#[allow(clippy::too_many_arguments)]
async fn fetch_stream_info_progressive_once<F, P>(
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
    force_ipv4: bool,
    timeout_secs: u64,
    retrying_dual_stack: bool,
    will_retry_on_empty: bool,
    on_update: &mut F,
    on_progress: &P,
) -> StreamInfo
where
    F: FnMut(StreamInfo, bool) + Send,
    P: Fn(StreamLoadProgress) + Send + Sync,
{
    // Give multi-hop API providers (MegaPlay Direct / Zoko / 9anime / HiAnime / AnimeHeaven)
    // realistic headroom (10–14s) while `StreamInfoPartial` still unlocks the UI in 1–2s!
    let client = build_http_client(force_ipv4, timeout_secs.clamp(8, 14));
    let probe_timeout = Duration::from_secs(timeout_secs.clamp(10, 14));
    let query_title = identity.primary_query();
    let (batch_tx, mut batch_rx) = tokio::sync::mpsc::channel::<ProbeBatch>(16);
    let probe_started = std::time::Instant::now();

    on_progress(StreamLoadProgress {
        retrying_dual_stack,
        ..Default::default()
    });

    // 1. MAL-based providers (Zoko + MegaPlay Direct): resolve MAL ID inside this branch only!
    {
        let c = client.clone();
        let tx = batch_tx.clone();
        let mal_opt = identity.mal_id;
        let anilist_id = identity.anilist_id;
        tokio::spawn(async move {
            let resolved_mal = match mal_opt {
                Some(mid) => Some(mid),
                None => tokio::time::timeout(
                    Duration::from_millis(4000),
                    fetch_mal_id(&c, anilist_id),
                )
                .await
                .ok()
                .flatten(),
            };
            let Some(mid) = resolved_mal else {
                crate::services::diagnostics::log_warn(
                    "PROVIDER",
                    &format!("MAL ID lookup failed for anilist_id={anilist_id}; skipping Zoko/MegaPlay Direct"),
                );
                let _ = tx.send(ProbeBatch::MalSkipped).await;
                return;
            };
            let c_z = c.clone();
            let tx_z = tx.clone();
            let zoko_task = tokio::spawn(async move {
                let t0 = std::time::Instant::now();
                let z_timeout = if provider_in_cooldown("zoko") {
                    Duration::from_secs(6)
                } else {
                    probe_timeout
                };
                let res = tokio::time::timeout(z_timeout, async {
                    let (mut res, dub_avail) = tokio::join!(
                        fetch_stream_for_mal_with_mode(&c_z, mid, episode, is_dub),
                        check_mal_dub_available(&c_z, mid, episode)
                    );
                    if let Ok((ref mut z_info, used_hsub)) = res {
                        let probe_url = z_info
                            .qualities
                            .first()
                            .map(|q| q.url.as_str())
                            .filter(|u| !u.is_empty())
                            .or(z_info.master_url.as_deref())
                            .unwrap_or("");
                        let (ok, needs_proxy) =
                            probe_hls_segment_health(&c_z, probe_url, "https://zokoanime.video/")
                                .await;
                        if !ok {
                            crate::services::diagnostics::log_debug(
                                "PROVIDER",
                                &format!("zoko health probe rejected mal={mid} ep={episode}"),
                            );
                            return (None, dub_avail, false, false);
                        }
                        for q in &mut z_info.qualities {
                            q.needs_hls_proxy = needs_proxy;
                        }
                        return (Some(z_info.clone()), dub_avail, needs_proxy, used_hsub);
                    }
                    (None, dub_avail, false, false)
                })
                .await
                .unwrap_or((None, false, false, false));
                record_provider_probe_result("zoko", t0.elapsed().as_millis() as u64, res.0.is_some());
                let _ = tx_z.send(ProbeBatch::Zoko(res.0, res.1, res.2, res.3)).await;
            });

            let c_m = c.clone();
            let tx_m = tx.clone();
            let mp_task = tokio::spawn(async move {
                let t0 = std::time::Instant::now();
                let mp_timeout = if provider_in_cooldown("megaplay") {
                    Duration::from_secs(6)
                } else {
                    probe_timeout
                };
                let provs = tokio::time::timeout(
                    mp_timeout,
                    fetch_megaplay_direct_providers(&c_m, mid, episode, is_dub),
                )
                .await
                .unwrap_or_default();
                record_provider_probe_result(
                    "megaplay",
                    t0.elapsed().as_millis() as u64,
                    !provs.is_empty(),
                );
                let _ = tx_m.send(ProbeBatch::Hls("megaplay", provs)).await;
            });
            let _ = tokio::join!(zoko_task, mp_task);
        });
    }

    // 2. 9anime / Vidmoly Direct (starts at t = 0ms)
    {
        let c = client.clone();
        let id = identity.clone();
        let tx = batch_tx.clone();
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let to = if provider_in_cooldown("9anime") {
                Duration::from_secs(7)
            } else {
                probe_timeout
            };
            let provs = tokio::time::timeout(
                to,
                fetch_9anime_and_vidmoly_providers(&c, &id, episode, is_dub),
            )
            .await
            .unwrap_or_default();
            record_provider_probe_result("9anime", t0.elapsed().as_millis() as u64, !provs.is_empty());
            let _ = tx.send(ProbeBatch::Hls("9anime", provs)).await;
        });
    }

    // 3. HiAnime.fm (starts at t = 0ms)
    {
        let c = client.clone();
        let id = identity.clone();
        let tx = batch_tx.clone();
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let to = if provider_in_cooldown("hianime") {
                Duration::from_secs(7)
            } else {
                probe_timeout
            };
            let provs = tokio::time::timeout(
                to,
                fetch_all_hianime_providers_identity(&c, &id, episode, is_dub),
            )
            .await
            .unwrap_or_default();
            record_provider_probe_result("hianime", t0.elapsed().as_millis() as u64, !provs.is_empty());
            let _ = tx.send(ProbeBatch::Hls("hianime", provs)).await;
        });
    }

    // 4. AnimeHeaven Direct (starts at t = 0ms)
    {
        let c = client.clone();
        let id = identity.clone();
        let tx = batch_tx.clone();
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let to = if provider_in_cooldown("animeheaven") {
                Duration::from_secs(6)
            } else {
                Duration::from_secs(9)
            };
            let prov = tokio::time::timeout(
                to,
                fetch_animeheaven_provider(&c, &id, episode, is_dub),
            )
            .await
            .ok()
            .flatten();
            record_provider_probe_result("animeheaven", t0.elapsed().as_millis() as u64, prov.is_some());
            let _ = tx.send(ProbeBatch::AnimeHeaven(prov)).await;
        });
    }

    // 5. AnimeGG Direct (starts at t = 0ms)
    {
        let c = client.clone();
        let id = identity.clone();
        let tx = batch_tx.clone();
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let to = if provider_in_cooldown("animegg") {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(8)
            };
            let prov = tokio::time::timeout(
                to,
                fetch_animegg_provider(&c, &id, episode, is_dub),
            )
            .await
            .ok()
            .flatten();
            record_provider_probe_result("animegg", t0.elapsed().as_millis() as u64, prov.is_some());
            let _ = tx.send(ProbeBatch::AnimeGg(prov)).await;
        });
    }

    // 5b. AniZone Direct (independent clean HLS + multi-audio Sub/Dub + native .ass softsubs)
    {
        let c = client.clone();
        let id = identity.clone();
        let tx = batch_tx.clone();
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let to = if provider_in_cooldown("anizone") {
                Duration::from_secs(6)
            } else {
                probe_timeout
            };
            let res = tokio::time::timeout(
                to,
                fetch_anizone_provider(&c, &id, episode, is_dub),
            )
            .await
            .ok()
            .flatten();
            record_provider_probe_result("anizone", t0.elapsed().as_millis() as u64, res.is_some());
            let provs = res.into_iter().collect();
            let _ = tx.send(ProbeBatch::Hls("anizone", provs)).await;
        });
    }

    // 5c. AnimeOnsen Direct (independent clean MPEG-DASH + native [Erai-raws] .ass softsubs)
    {
        let c = client.clone();
        let id = identity.clone();
        let tx = batch_tx.clone();
        tokio::spawn(async move {
            let t0 = std::time::Instant::now();
            let to = if provider_in_cooldown("animeonsen") {
                Duration::from_secs(6)
            } else {
                probe_timeout
            };
            let res = tokio::time::timeout(
                to,
                fetch_animeonsen_provider(&c, &id, episode, is_dub),
            )
            .await
            .ok()
            .flatten();
            if !is_dub {
                record_provider_probe_result("animeonsen", t0.elapsed().as_millis() as u64, res.is_some());
            }
            let provs = res.into_iter().collect();
            let _ = tx.send(ProbeBatch::Hls("animeonsen", provs)).await;
        });
    }

    // 6. External Subtitles (starts at t = 0ms, capped at 6s)
    {
        let c = client.clone();
        let tx = batch_tx.clone();
        let aid = identity.anilist_id;
        let q = query_title.clone();
        tokio::spawn(async move {
            let keys = configured_subtitle_provider_keys();
            let subs = tokio::time::timeout(
                Duration::from_millis(6000),
                fetch_external_subtitles_with_keys(&c, aid, &q, episode, &keys),
            )
            .await
            .unwrap_or_default();
            let _ = tx.send(ProbeBatch::ExternalSubs(subs)).await;
        });
    }

    drop(batch_tx);

    let mut acc = ProgressiveProbeAccumulator::default();
    let mut emitted_provider_count = 0usize;
    let mut provider_done: u8 = 0;
    let mut ext_subs_done = false;
    let mut diag_parts: Vec<String> = Vec::new();
    let overall_provider_deadline =
        tokio::time::Instant::now() + probe_timeout + Duration::from_secs(2);

    loop {
        match tokio::time::timeout_at(overall_provider_deadline, batch_rx.recv()).await {
            Ok(Some(batch)) => {
                let mut got_new_provider = false;
                match batch {
                    ProbeBatch::Zoko(z_res, z_dub, z_proxy, z_hsub) => {
                        provider_done = provider_done.saturating_add(1).min(PROVIDER_PROBE_TOTAL);
                        diag_parts.push(format!("zoko={}", if z_res.is_some() { 1 } else { 0 }));
                        if z_res.is_some() {
                            got_new_provider = true;
                        }
                        acc.zoko_res = z_res;
                        acc.zoko_dub = z_dub;
                        acc.zoko_proxy = z_proxy;
                        acc.zoko_hsub = z_hsub;
                    }
                    ProbeBatch::MalSkipped => {
                        // Both Zoko and MegaPlay depend on MAL ID; count both complete so progress reaches 100%.
                        provider_done = provider_done.saturating_add(2).min(PROVIDER_PROBE_TOTAL);
                        diag_parts.push("mal=skipped".to_string());
                    }
                    ProbeBatch::Hls(fam, provs) => {
                        provider_done = provider_done.saturating_add(1).min(PROVIDER_PROBE_TOTAL);
                        diag_parts.push(format!("{fam}={}", provs.len()));
                        if !provs.is_empty() {
                            got_new_provider = true;
                            acc.combined_hls_provs.extend(provs);
                        }
                    }
                    ProbeBatch::AnimeHeaven(prov) => {
                        provider_done = provider_done.saturating_add(1).min(PROVIDER_PROBE_TOTAL);
                        diag_parts.push(format!("animeheaven={}", if prov.is_some() { 1 } else { 0 }));
                        if prov.is_some() {
                            got_new_provider = true;
                            acc.animeheaven_prov = prov;
                        }
                    }
                    ProbeBatch::AnimeGg(prov) => {
                        provider_done = provider_done.saturating_add(1).min(PROVIDER_PROBE_TOTAL);
                        diag_parts.push(format!("animegg={}", if prov.is_some() { 1 } else { 0 }));
                        if prov.is_some() {
                            got_new_provider = true;
                            acc.animegg_prov = prov;
                        }
                    }
                    ProbeBatch::ExternalSubs(subs) => {
                        ext_subs_done = true;
                        diag_parts.push(format!("ext_subs={}", subs.len()));
                        acc.ext_subs = subs;
                    }
                }
                let p_pct = compute_provider_pct(provider_done, PROVIDER_PROBE_TOTAL);
                let s_pct = compute_sub_pct(
                    provider_done,
                    PROVIDER_PROBE_TOTAL,
                    ext_subs_done,
                    SubLoadStage::Scanning,
                    false,
                    0,
                    0,
                );
                on_progress(StreamLoadProgress {
                    provider_done,
                    provider_total: PROVIDER_PROBE_TOTAL,
                    provider_pct: p_pct,
                    sub_done: 0,
                    sub_total: 0,
                    sub_pct: s_pct,
                    sub_stage: SubLoadStage::Scanning,
                    retrying_dual_stack,
                });
                if got_new_provider {
                    let snap = acc.assemble_snapshot(identity, episode, is_dub, None);
                    if !snap.providers.is_empty() && snap.providers.len() != emitted_provider_count {
                        emitted_provider_count = snap.providers.len();
                        on_update(snap, provider_done < PROVIDER_PROBE_TOTAL);
                    }
                }
            }
            Ok(None) => break,
            Err(_) => {
                diag_parts.push("overall_deadline=hit".to_string());
                break;
            }
        }
    }

    // If every provider returned empty on an IPv4-only pass and caller will immediately retry
    // dual-stack, return early without wasting up to 8s verifying subtitles or flashing 100%.
    let pre_snap = acc.assemble_snapshot(identity, episode, is_dub, None);
    if emitted_provider_count == 0 && pre_snap.providers.is_empty() && will_retry_on_empty {
        return pre_snap;
    }

    // All provider probes are finished (or overall deadline hit) -> Provider pane is now 100%.
    let raw_subs = acc.collect_raw_subtitles(identity, episode, is_dub);
    let raw_sub_total = raw_subs
        .iter()
        .filter(|s| !s.is_none() && !s.url.is_empty())
        .count()
        .min(u16::MAX as usize) as u16;

    // Emit all discovered providers immediately before running 3-gate subtitle pre-baking so the
    // UI never waits on subtitle downloads to unlock provider/quality selection!
    if emitted_provider_count == 0 && !pre_snap.providers.is_empty() {
        on_update(pre_snap, false);
    }

    let verified_subs = if raw_sub_total == 0 {
        on_progress(StreamLoadProgress {
            provider_done: PROVIDER_PROBE_TOTAL,
            provider_total: PROVIDER_PROBE_TOTAL,
            provider_pct: 100,
            sub_done: 0,
            sub_total: 0,
            sub_pct: 100,
            sub_stage: SubLoadStage::Ready,
            retrying_dual_stack,
        });
        Vec::new()
    } else {
        on_progress(StreamLoadProgress {
            provider_done: PROVIDER_PROBE_TOTAL,
            provider_total: PROVIDER_PROBE_TOTAL,
            provider_pct: 100,
            sub_done: 0,
            sub_total: raw_sub_total,
            sub_pct: compute_sub_pct(
                PROVIDER_PROBE_TOTAL,
                PROVIDER_PROBE_TOTAL,
                true,
                SubLoadStage::Verifying,
                false,
                0,
                raw_sub_total,
            ),
            sub_stage: SubLoadStage::Verifying,
            retrying_dual_stack,
        });
        crate::services::subsync::verify_and_prebake_subtitles_with_progress(
            &client,
            identity.anilist_id,
            episode,
            raw_subs,
            |done, total, anchor_ready| {
                let done_u16 = done.min(u16::MAX as usize) as u16;
                let total_u16 = total.min(u16::MAX as usize) as u16;
                let stage = if anchor_ready && done >= total {
                    SubLoadStage::Ready
                } else {
                    SubLoadStage::Verifying
                };
                let pct = compute_sub_pct(
                    PROVIDER_PROBE_TOTAL,
                    PROVIDER_PROBE_TOTAL,
                    true,
                    stage,
                    anchor_ready,
                    done_u16,
                    total_u16,
                );
                on_progress(StreamLoadProgress {
                    provider_done: PROVIDER_PROBE_TOTAL,
                    provider_total: PROVIDER_PROBE_TOTAL,
                    provider_pct: 100,
                    sub_done: done_u16,
                    sub_total: total_u16,
                    sub_pct: pct,
                    sub_stage: stage,
                    retrying_dual_stack,
                });
            },
        )
        .await
    };

    on_progress(StreamLoadProgress {
        provider_done: PROVIDER_PROBE_TOTAL,
        provider_total: PROVIDER_PROBE_TOTAL,
        provider_pct: 100,
        sub_done: raw_sub_total,
        sub_total: raw_sub_total,
        sub_pct: 100,
        sub_stage: SubLoadStage::Ready,
        retrying_dual_stack,
    });

    let final_snap = acc.assemble_snapshot(identity, episode, is_dub, Some(verified_subs));
    let elapsed_ms = probe_started.elapsed().as_millis();
    let summary = format!(
        "'{}' (anilist={} mal={:?} ep={} dub={} ipv4={}) -> {} providers, {} subs in {}ms [{}]",
        identity.primary_query(),
        identity.anilist_id,
        identity.mal_id,
        episode,
        is_dub,
        force_ipv4,
        final_snap.providers.len(),
        final_snap.subtitles.len().saturating_sub(1),
        elapsed_ms,
        diag_parts.join(", ")
    );
    if final_snap.providers.is_empty() {
        crate::services::diagnostics::log_warn("PROVIDER", &summary);
    } else {
        crate::services::diagnostics::log_debug("PROVIDER", &summary);
    }
    final_snap
}

/// Zero-prompt multi-alias stream discovery across independent verified providers:
/// MegaPlay Direct MAL, Vidmoly Direct (9anime), AnimeHeaven Direct, AnimeGG Direct,
/// ZokoAnime (sub/hsub), MegaPlay Hardsub, and HiAnime.fm.
pub async fn fetch_stream_info_with_identity(
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
    force_ipv4: bool,
    timeout_secs: u64,
) -> StreamInfo {
    fetch_stream_info_progressive(identity, episode, is_dub, force_ipv4, timeout_secs, |_, _| {})
        .await
}

async fn check_mal_dub_available(client: &reqwest::Client, mal_id: i64, episode: u32) -> bool {
    let url = format!("https://zokoanime.video/stream/mal/{}/{}/dub", mal_id, episode);
    if let Ok(resp) = client.get(&url).timeout(Duration::from_secs(3)).send().await {
        if let Ok(text) = resp.text().await {
            return text.contains("window.__P=\"");
        }
    }
    false
}

/// Probe all working HiAnime server embeds using ordered multi-alias search on `hianime.fm`.
async fn fetch_all_hianime_providers_identity(
    client: &reqwest::Client,
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
) -> Vec<(StreamInfo, ProviderOption)> {
    let aliases = identity.ordered_aliases();
    let mut anime_id: Option<String> = None;
    for alias in aliases.iter().take(3) {
        let Ok(search_resp) = client
            .get(format!("https://hianime.fm/search?keyword={}", urlencoding::encode(alias)))
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            continue;
        };
        if let Ok(search_html) = search_resp.text().await {
            if let Some(aid) = extract_best_anime_id_scored(&search_html, identity) {
                anime_id = Some(aid);
                break;
            }
        }
    }
    let Some(anime_id) = anime_id else {
        return Vec::new();
    };

    let Ok(ep_resp) = client
        .get(format!("https://hianime.fm/api/theme/episode/list/{}", anime_id))
        .timeout(Duration::from_secs(3))
        .send()
        .await
    else {
        return Vec::new();
    };
    let Ok(ep_json) = ep_resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    let ep_html = ep_json.get("html").and_then(|v| v.as_str()).unwrap_or("");
    let Some(ep_id) = extract_episode_id_strict(ep_html, episode) else {
        return Vec::new();
    };

    let Ok(srv_resp) = client
        .get(format!("https://hianime.fm/api/theme/episode/servers?episodeId={}", ep_id))
        .timeout(Duration::from_secs(3))
        .send()
        .await
    else {
        return Vec::new();
    };
    let Ok(srv_json) = srv_resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    let srv_html = srv_json.get("html").and_then(|v| v.as_str()).unwrap_or("");
    let has_dub_srv = srv_html.contains("data-type=\"dub\"");
    let has_sub_srv = srv_html.contains("data-type=\"sub\"") || srv_html.contains("data-type=\"hsub\"");

    let mut embeds: Vec<(String, String, String, EmbeddedSubtitleKind)> = Vec::new();
    for block in srv_html.split("server-item") {
        let is_hsub_blk = block.contains("data-type=\"hsub\"");
        let is_matching_mode = if is_dub {
            block.contains("data-type=\"dub\"")
        } else {
            block.contains("data-type=\"sub\"") || is_hsub_blk
        };
        if !is_matching_mode {
            continue;
        }
        if let Some(hash_idx) = block.find("data-hash=\"") {
            let after = &block[hash_idx + 11..];
            if let Some(end_idx) = after.find('"') {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&after[..end_idx]) {
                    if let Ok(url) = String::from_utf8(bytes) {
                        if url.starts_with("http://") || url.starts_with("https://") {
                            let label = if block.contains("ZokoAnime") {
                                ("zoko", "ZokoAnime")
                            } else if block.contains("HD-1") || url.contains("megaplay.buzz") {
                                ("hd1", "MegaPlay HD-1")
                            } else if block.contains("HD-2") {
                                ("hd2", "MegaPlay HD-2")
                            } else {
                                ("hianime", "HiAnime Alt")
                            };
                            let embed_kind = if is_hsub_blk {
                                EmbeddedSubtitleKind::HardsubEn
                            } else {
                                EmbeddedSubtitleKind::None
                            };
                            embeds.push((label.0.to_string(), label.1.to_string(), url, embed_kind));
                        }
                    }
                }
            }
        }
    }

    let embed_futs = embeds.into_iter().map(|(pid, pname, embed_url, embed_kind)| {
        let client = client.clone();
        async move {
            let resp = client
                .get(&embed_url)
                .header("Referer", "https://hianime.fm/")
                .timeout(Duration::from_secs(4))
                .send()
                .await
                .ok()?;
            let html = resp.text().await.ok()?;
            let (mut st_info, referer_hdr) = if embed_url.contains("megaplay.buzz") {
                let info = parse_megaplay_embed(&client, &embed_url, &html, is_dub).await.ok()?;
                (info, "https://megaplay.buzz/".to_string())
            } else {
                let info = parse_stream_embed(&client, &html, is_dub).await.ok()?;
                (info, "https://zokoanime.video/".to_string())
            };
            if st_info.master_url.as_deref().is_some_and(|u| !u.is_empty())
                && !st_info.qualities.is_empty()
            {
                let probe_url = st_info
                    .qualities
                    .first()
                    .map(|q| q.url.as_str())
                    .filter(|u| !u.is_empty())
                    .or(st_info.master_url.as_deref())
                    .unwrap_or("");
                let (ok, needs_proxy) = probe_hls_segment_health(&client, probe_url, &referer_hdr).await;
                if !ok {
                    return None;
                }
                for q in &mut st_info.qualities {
                    q.needs_hls_proxy = needs_proxy;
                }
                st_info.dub_available = st_info.dub_available || has_dub_srv;
                let best_res = st_info.qualities.first().map(|q| q.label.clone());
                let prov = ProviderOption {
                    id: pid,
                    name: pname.clone(),
                    server_label: pname,
                    master_url: st_info.master_url.clone(),
                    qualities: st_info.qualities.clone(),
                    subtitles: if embed_kind.has_baked_english() {
                        Vec::new()
                    } else {
                        st_info.subtitles.clone()
                    },
                    supports_sub: has_sub_srv,
                    supports_dub: has_dub_srv,
                    is_verified: true,
                    verified_res: best_res,
                    referer: Some(referer_hdr),
                    extra_http_headers: Vec::new(),
                    needs_hls_proxy: needs_proxy,
                    embedded_sub: embed_kind,
                };
                return Some((st_info, prov));
            }
            None
        }
    });

    futures_util::future::join_all(embed_futs)
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// Probe all working HiAnime server embeds for the exact episode & audio mode (`sub`/`dub`).
async fn fetch_all_hianime_providers(
    client: &reqwest::Client,
    query: &str,
    episode: u32,
    is_dub: bool,
) -> Vec<(StreamInfo, ProviderOption)> {
    let identity = AnimeSearchIdentity::from_query(0, None, query);
    fetch_all_hianime_providers_identity(client, &identity, episode, is_dub).await
}

/// Decrypt MegaPlay `enc` payload (AES-256-CBC with zero-padded UTF-8 key and IV).
pub fn decrypt_megaplay_enc(enc_b64url: &str) -> Option<String> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

    let mut normalized = enc_b64url.trim().replace('-', "+").replace('_', "/");
    let rem = normalized.len() % 4;
    if rem != 0 {
        normalized.push_str(&"===="[rem..]);
    }
    let mut buf = base64::engine::general_purpose::STANDARD.decode(&normalized).ok()?;

    let mut key = [0u8; 32];
    let raw_key = b"i?LMTAx0Q6,:}50U";
    key[..raw_key.len()].copy_from_slice(raw_key);

    let iv_slice = b"W0;27ToaUpl_P%'c";
    let mut iv = [0u8; 16];
    iv.copy_from_slice(iv_slice);

    let pt = Aes256CbcDec::new(&key.into(), &iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .ok()?;
    let json_str = std::str::from_utf8(pt).ok()?;
    let val: serde_json::Value = serde_json::from_str(json_str).ok()?;
    val.get("file")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
        .map(|s| s.to_string())
}

async fn parse_megaplay_embed(
    client: &reqwest::Client,
    embed_url: &str,
    html: &str,
    is_dub: bool,
) -> Result<StreamInfo, ()> {
    let data_id = extract_attr_digits(html, "data-id=\"").ok_or(())?;
    let api_url = format!("https://megaplay.buzz/stream/getSources?id={data_id}");
    let resp = client
        .get(&api_url)
        .header("Referer", embed_url)
        .header("X-Requested-With", "XMLHttpRequest")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .map_err(|_| ())?;
    let json: serde_json::Value = resp.json().await.map_err(|_| ())?;

    let master_url = json
        .get("enc")
        .and_then(|v| v.as_str())
        .and_then(decrypt_megaplay_enc)
        .or_else(|| {
            json.pointer("/sources/file")
                .or_else(|| json.pointer("/sources/0/file"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .ok_or(())?;

    let subtitles = json
        .get("tracks")
        .and_then(|v| v.as_array())
        .map(|arr| {
            let mut opts = Vec::new();
            let mut seen = HashSet::new();
            for item in arr {
                let kind = item.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                if !kind.is_empty()
                    && !kind.eq_ignore_ascii_case("captions")
                    && !kind.eq_ignore_ascii_case("subtitles")
                {
                    continue;
                }
                let src = item.get("file").and_then(|v| v.as_str()).unwrap_or("").trim();
                let label = item.get("label").and_then(|v| v.as_str()).unwrap_or("").trim();
                if src.is_empty() || label.eq_ignore_ascii_case("thumbnails") {
                    continue;
                }
                let (code, name) = resolve_lang_meta(label, "");
                if seen.insert(code.clone()) {
                    opts.push(SubtitleOption {
                        code,
                        name: name.clone(),
                        stream_label: if label.is_empty() { name } else { label.to_string() },
                        url: src.to_string(),
                        source: SubtitleSource::StreamNative,
                        mirror_urls: Vec::new(),
                        provider_tag: Some("Native · 0ms".to_string()),
                    });
                }
            }
            prioritize_subtitles(&mut opts);
            opts
        })
        .unwrap_or_default();

    let mut qualities = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut ladder = None;
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if let Ok(m_resp) = client
        .get(&master_url)
        .header("Referer", "https://megaplay.buzz/")
        .timeout(Duration::from_secs(4))
        .send()
        .await
    {
        if let Ok(text) = m_resp.text().await {
            if text.contains("#EXTM3U") {
                ladder = Some(parse_m3u8_ladder(&master_url, &text, 0, 0, is_dub, now_unix));
                qualities = parse_m3u8_qualities_for_mode(&master_url, &text, is_dub);
                audio_tracks = parse_m3u8_audio_tracks(&text);
            }
        }
    }
    if qualities.is_empty() {
        qualities.push(QualityOption::simple("1080p", master_url.clone()));
    }

    Ok(StreamInfo {
        master_url: Some(master_url),
        qualities,
        subtitles,
        audio_tracks,
        providers: Vec::new(),
        dub_available: false,
        ladder,
    })
}

fn extract_attr_digits(html: &str, marker: &str) -> Option<String> {
    let idx = html.find(marker)?;
    let after = &html[idx + marker.len()..];
    let end = after.find('"')?;
    let val = &after[..end];
    (!val.is_empty() && val.chars().all(|c| c.is_ascii_digit())).then(|| val.to_string())
}

/// Parse `{file: "...", label: "..."}` video entries from an AnimeGG `/embed/...` page.
pub fn parse_animegg_video_sources(html: &str) -> Vec<QualityOption> {
    let mut out = Vec::new();
    let mut seen_res = HashSet::new();
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find("/play/") {
        let abs = pos + rel;
        let quote_char = html[..abs]
            .rfind(|c| c == '"' || c == '\'')
            .map(|i| html.as_bytes()[i] as char)
            .unwrap_or('"');
        if let Some(end_rel) = html[abs..].find(quote_char) {
            let file_path = &html[abs..abs + end_rel];
            let full_url = if file_path.starts_with("http") {
                file_path.to_string()
            } else {
                format!("https://www.animegg.org{file_path}")
            };
            let tail = slice_at_most_bytes(html, abs + end_rel, 120);
            let label = tail
                .find("label:")
                .and_then(|li| {
                    let after = tail[li + 6..].trim_start();
                    let q = after.chars().next()?;
                    if q == '"' || q == '\'' {
                        after[1..].split(q).next().map(|s| s.trim().to_string())
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| "1080p".to_string());
            if seen_res.insert(label.clone()) {
                out.push(QualityOption::simple(label, full_url));
            }
            pos = abs + end_rel;
        } else {
            break;
        }
    }
    out.sort_by_key(|q| std::cmp::Reverse(parse_height_from_label(&q.label).unwrap_or(0)));
    out
}

/// Score a candidate slug or series title against `AnimeSearchIdentity` aliases while strictly
/// rejecting unrelated OVAs, movies, spin-offs, or sequels when searching for a base TV series.
pub fn score_candidate_title(candidate: &str, identity: &AnimeSearchIdentity) -> i32 {
    let norm = |s: &str| -> String {
        s.to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
            .collect()
    };

    let cand_clean = candidate
        .trim()
        .trim_start_matches("/series/")
        .trim_end_matches('/')
        .replace('-', " ");
    let cand_norm = norm(&cand_clean);
    let cand_words: Vec<&str> = cand_norm.split_whitespace().collect();
    if cand_words.is_empty() {
        return i32::MIN;
    }

    let aliases = identity.ordered_aliases();
    let combined_aliases = aliases.join(" ").to_ascii_lowercase();
    let wants_sequel = combined_aliases.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        matches!(
            w,
            "2" | "2nd" | "ii" | "iii" | "iv" | "3" | "3rd" | "cour" | "part" | "season"
                | "final" | "re" | "root" | "shippuden" | "brotherhood"
        )
    });
    let wants_spinoff = identity
        .format
        .as_deref()
        .is_some_and(|f| matches!(f, "OVA" | "ONA" | "MOVIE" | "SPECIAL"))
        || combined_aliases.contains("ova")
        || combined_aliases.contains("movie")
        || combined_aliases.contains("jack")
        || combined_aliases.contains("pinto")
        || combined_aliases.contains("special")
        || combined_aliases.contains("mini");

    let mut best_alias_score = i32::MIN / 2;
    for alias in &aliases {
        let a_norm = norm(alias);
        let a_words: Vec<&str> = a_norm.split_whitespace().collect();
        if a_words.is_empty() {
            continue;
        }
        if cand_words == a_words {
            best_alias_score = best_alias_score.max(120);
            continue;
        }
        let mut matched = 0i32;
        for w in &a_words {
            if w.len() >= 2 && cand_words.iter().any(|cw| cw == w) {
                matched += 1;
            }
        }
        if matched == 0 {
            continue;
        }
        let extra = (cand_words.len() as i32 - matched).max(0);
        let missing = (a_words.len() as i32 - matched).max(0);
        let score = matched * 15 - extra * 8 - missing * 6;
        best_alias_score = best_alias_score.max(score);
    }

    if !wants_sequel
        && cand_words.iter().any(|w| {
            matches!(
                *w,
                "2" | "2nd" | "ii" | "iii" | "3" | "season" | "cour" | "part" | "re" | "ghoulre"
            )
        })
    {
        best_alias_score -= 45;
    }
    if !wants_spinoff
        && cand_words.iter().any(|w| {
            matches!(
                *w,
                "ova" | "movie" | "special" | "specials" | "jack" | "pinto" | "mini" | "recap" | "picture" | "drama"
            )
        })
    {
        best_alias_score -= 55;
    }

    best_alias_score
}

/// Probe AnimeGG directly for verified subbed/dubbed MP4 streams across multi-alias titles.
async fn fetch_animegg_provider(
    client: &reqwest::Client,
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
) -> Option<ProviderOption> {
    let aliases = identity.ordered_aliases();
    let mut best_slug: Option<(i32, String)> = None;

    for alias in aliases.iter().take(2) {
        let search_url = format!("https://www.animegg.org/search/?q={}", urlencoding::encode(alias));
        let Ok(resp) = client.get(&search_url).timeout(Duration::from_secs(5)).send().await else {
            continue;
        };
        let Ok(search_html) = resp.text().await else {
            continue;
        };
        let mut scan_pos = 0usize;
        while let Some(rel) = search_html[scan_pos..].find("href=\"/series/") {
            let abs = scan_pos + rel + 6;
            if let Some(end_rel) = search_html[abs..].find('"') {
                let slug = &search_html[abs..abs + end_rel];
                let score = score_candidate_title(slug, identity);
                if best_slug.as_ref().is_none_or(|(bs, _)| score > *bs) {
                    best_slug = Some((score, slug.to_string()));
                }
                scan_pos = abs + end_rel;
            } else {
                break;
            }
        }
        if best_slug.as_ref().is_some_and(|(s, _)| *s >= 25) {
            break;
        }
    }

    // Refuse weak / OVA-mismatched candidates rather than streaming the wrong anime
    let (best_score, series_path) = best_slug?;
    if best_score < 15 {
        return None;
    }
    let series_slug = series_path.trim_start_matches("/series/").trim_end_matches('/');
    let ep_page_url = format!("https://www.animegg.org/{series_slug}-episode-{episode}");
    let ep_html = client
        .get(&ep_page_url)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;

    let has_dub = ep_html.contains("dubbed") || ep_html.contains("#dubbed");
    if is_dub && !has_dub {
        return None;
    }

    // Collect /embed/<id> URLs, choosing dubbed slice when is_dub is requested
    let target_slice = if is_dub {
        ep_html
            .find("id=\"dubbed\"")
            .or_else(|| ep_html.find("Dubbed"))
            .map(|i| &ep_html[i..])
            .unwrap_or(&ep_html)
    } else {
        ep_html.as_str()
    };

    let embed_rel = target_slice.find("src=\"/embed/").and_then(|i| {
        let after = &target_slice[i + 5..];
        after.find('"').map(|e| after[..e].to_string())
    })?;
    let embed_url = format!("https://www.animegg.org{embed_rel}");
    let embed_html = client
        .get(&embed_url)
        .header("Referer", &ep_page_url)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;

    let quals = parse_animegg_video_sources(&embed_html);
    let best_url = quals.first().map(|q| q.url.clone())?;
    if !verify_mp4_stream(client, &best_url, "https://www.animegg.org/", 512_000).await {
        return None;
    }
    let best_res = quals.first().map(|q| q.label.clone());

    Some(ProviderOption {
        id: "animegg".to_string(),
        name: "AnimeGG Direct".to_string(),
        server_label: "AnimeGG".to_string(),
        master_url: Some(best_url),
        qualities: quals,
        subtitles: Vec::new(),
        supports_sub: true,
        supports_dub: has_dub,
        is_verified: true,
        verified_res: best_res,
        referer: Some("https://www.animegg.org/".to_string()),
        extra_http_headers: Vec::new(),
        needs_hls_proxy: false,
        embedded_sub: if is_dub {
            EmbeddedSubtitleKind::None
        } else {
            EmbeddedSubtitleKind::HardsubEn
        },
    })
}

/// Extract `(path, alt_title)` candidates from AnimeHeaven `search.php` HTML.
pub fn parse_animeheaven_search_candidates(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find("anime.php?") {
        let abs = pos + rel;
        let tail = slice_at_most_bytes(html, abs, 260);
        let path_end = tail.find(|c| c == '\'' || c == '"' || c == ' ' || c == '>').unwrap_or(0);
        if path_end > 10 {
            let path = &tail[..path_end];
            if let Some(alt_idx) = tail.find("alt='").or_else(|| tail.find("alt=\"")) {
                let quote = tail.as_bytes()[alt_idx + 4] as char;
                let after_alt = &tail[alt_idx + 5..];
                if let Some(end_alt) = after_alt.find(quote) {
                    let title = after_alt[..end_alt].trim().to_string();
                    if !title.is_empty() && seen.insert(path.to_string()) {
                        out.push((path.to_string(), title));
                    }
                }
            }
            pos = abs + path_end;
        } else {
            pos = abs + 10;
        }
    }
    out
}

/// Extract the hex `key` parameter for a specific `episode` from an AnimeHeaven `anime.php` page.
pub fn parse_animeheaven_episode_gate_key(html: &str, episode: u32) -> Option<String> {
    let target_ep = episode.to_string();
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find("gatea(") {
        let abs = pos + rel + 6;
        let tail = slice_at_most_bytes(html, abs, 320);
        if let Some(q1) = tail.find('"').or_else(|| tail.find('\'')) {
            let quote = tail.as_bytes()[q1] as char;
            let after_q = &tail[q1 + 1..];
            if let Some(q2) = after_q.find(quote) {
                let hex_key = after_q[..q2].trim();
                if let Some(w2_idx) = tail.find("watch2") {
                    let after_w2 = &tail[w2_idx..];
                    if let Some(gt) = after_w2.find('>') {
                        let ep_slice = &after_w2[gt + 1..];
                        if let Some(lt) = ep_slice.find('<') {
                            if ep_slice[..lt].trim() == target_ep && !hex_key.is_empty() {
                                return Some(hex_key.to_string());
                            }
                        }
                    }
                }
            }
        }
        pos = abs;
    }
    None
}

fn animeheaven_cdn_priority(url: &str) -> u8 {
    let lower = url.to_ascii_lowercase();
    if lower.contains("//co.animeheaven.") {
        0
    } else if lower.contains("//rk.animeheaven.") {
        1
    } else if lower.contains("//ci.animeheaven.") {
        2
    } else if lower.contains("//cx.animeheaven.") {
        3
    } else {
        4
    }
}

/// Extract playable `.mp4` `<source src='...'>` URLs from AnimeHeaven `gate.php` HTML,
/// rejecting `ax.animeheaven.me` 3-second decoys, `&error`/`&bot` anti-bot traps, and mismatched episode keys.
pub fn parse_animeheaven_gate_videos_for_key(html: &str, expected_hex_key: Option<&str>) -> Vec<String> {
    let mut candidates = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find("<source") {
        let abs = pos + rel;
        let tail = slice_at_most_bytes(html, abs, 320);
        if let Some(src_idx) = tail.find("src='").or_else(|| tail.find("src=\"")) {
            let q = tail.as_bytes()[src_idx + 4] as char;
            let after = &tail[src_idx + 5..];
            if let Some(end) = after.find(q) {
                let url = after[..end].trim().to_string();
                let lower = url.to_ascii_lowercase();
                let is_http = lower.starts_with("http://") || lower.starts_with("https://");
                let is_decoy = lower.contains("//ax.animeheaven.")
                    || lower.contains("2c523c8cd9cc129bd13fc7407fa81220")
                    || lower.contains("&bot")
                    || lower.contains("?bot")
                    || lower.contains("bot=");
                let is_error = lower.contains("&error");
                let key_ok = expected_hex_key.is_none_or(|k| url.contains(k));
                if is_http && !is_decoy && !is_error && key_ok && !candidates.contains(&url) {
                    candidates.push(url);
                }
            }
        }
        pos = abs + 7;
    }
    candidates.sort_by_key(|u| animeheaven_cdn_priority(u));
    candidates
}

/// Backwards-compatible wrapper for extracting AnimeHeaven MP4 candidates without explicit key check.
pub fn parse_animeheaven_gate_videos(html: &str) -> Vec<String> {
    parse_animeheaven_gate_videos_for_key(html, None)
}

/// Probe AnimeHeaven directly for independent direct MP4 streams.
async fn fetch_animeheaven_provider(
    client: &reqwest::Client,
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
) -> Option<ProviderOption> {
    let aliases = identity.ordered_aliases();
    let mut best_match: Option<(i32, String, bool)> = None;

    for alias in aliases.iter().take(2) {
        let search_url = format!("https://animeheaven.me/search.php?s={}", urlencoding::encode(alias));
        let Ok(resp) = client
            .get(&search_url)
            .header("Referer", "https://animeheaven.me/")
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            continue;
        };
        let Ok(search_html) = resp.text().await else {
            continue;
        };
        for (path, title) in parse_animeheaven_search_candidates(&search_html) {
            let is_dub_entry = title.to_ascii_lowercase().contains("(dub)")
                || title.to_ascii_lowercase().ends_with(" dub");
            if is_dub != is_dub_entry && !title.to_ascii_lowercase().contains("dub") && is_dub {
                continue;
            }
            let mut score = score_candidate_title(&title, identity);
            if !is_dub && is_dub_entry {
                score -= 60;
            }
            if best_match.as_ref().is_none_or(|(bs, _, _)| score > *bs) {
                best_match = Some((score, path, is_dub_entry));
            }
        }
        if best_match.as_ref().is_some_and(|(s, _, _)| *s >= 25) {
            break;
        }
    }

    let (best_score, anime_path, supports_dub) = best_match?;
    if best_score < 15 {
        return None;
    }

    let page_url = format!("https://animeheaven.me/{anime_path}");
    let page_html = client
        .get(&page_url)
        .header("Referer", "https://animeheaven.me/")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    let hex_key = parse_animeheaven_episode_gate_key(&page_html, episode)?;

    let gate_html = client
        .get("https://animeheaven.me/gate.php")
        .header("Referer", &page_url)
        .header("Cookie", format!("key={hex_key}"))
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    let mp4s = parse_animeheaven_gate_videos_for_key(&gate_html, Some(&hex_key));
    let probe_futs = mp4s.into_iter().map(|candidate_url| {
        let client = client.clone();
        async move {
            // Real episodes are >= 4 MB; anti-bot decoy MP4 clips are typically ~2.3 MB.
            if verify_mp4_stream(&client, &candidate_url, "https://animeheaven.me/", 4_000_000).await {
                Some(candidate_url)
            } else {
                None
            }
        }
    });
    let verified_mirrors: Vec<String> = futures_util::future::join_all(probe_futs)
        .await
        .into_iter()
        .flatten()
        .collect();
    let best_url = verified_mirrors.first()?.clone();
    let mut quals = Vec::new();
    for (idx, m_url) in verified_mirrors.into_iter().take(3).enumerate() {
        let label = if idx == 0 {
            "1080p".to_string()
        } else {
            format!("1080p · Mirror {}", idx + 1)
        };
        quals.push(QualityOption::simple(label, m_url));
    }

    Some(ProviderOption {
        id: "animeheaven".to_string(),
        name: "AnimeHeaven Direct".to_string(),
        server_label: "AnimeHeaven".to_string(),
        master_url: Some(best_url),
        qualities: quals,
        subtitles: Vec::new(),
        supports_sub: !supports_dub,
        supports_dub,
        is_verified: true,
        verified_res: Some("1080p".to_string()),
        referer: Some("https://animeheaven.me/".to_string()),
        extra_http_headers: Vec::new(),
        needs_hls_proxy: false,
        embedded_sub: if is_dub || supports_dub {
            EmbeddedSubtitleKind::None
        } else {
            EmbeddedSubtitleKind::HardsubEn
        },
    })
}

/// Unescape a single-quoted JavaScript string literal (e.g., `\u0022`, `\/`, `\\uXXXX`, `\'`)
/// one level so the resulting payload can be parsed directly with `serde_json`.
fn unescape_js_single_quoted(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('\'') => out.push('\''),
            Some('"') => out.push('"'),
            Some('/') => out.push('/'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let mut hex = String::with_capacity(4);
                for _ in 0..4 {
                    if let Some(h) = chars.next() {
                        hex.push(h);
                    }
                }
                if let Ok(code) = u16::from_str_radix(&hex, 16) {
                    if (0xD800..=0xDBFF).contains(&code) {
                        // Possible UTF-16 surrogate pair
                        let mut pair_ok = false;
                        if chars.peek() == Some(&'\\') {
                            let mut look = chars.clone();
                            look.next();
                            if look.next() == Some('u') {
                                let mut hex2 = String::with_capacity(4);
                                for _ in 0..4 {
                                    if let Some(h) = look.next() {
                                        hex2.push(h);
                                    }
                                }
                                if let Ok(low) = u16::from_str_radix(&hex2, 16) {
                                    if (0xDC00..=0xDFFF).contains(&low) {
                                        let combined = 0x10000
                                            + (((code as u32 - 0xD800) << 10)
                                                | (low as u32 - 0xDC00));
                                        if let Some(c) = char::from_u32(combined) {
                                            out.push(c);
                                            chars = look;
                                            pair_ok = true;
                                        }
                                    }
                                }
                            }
                        }
                        if !pair_ok {
                            out.push('\u{FFFD}');
                        }
                    } else if let Some(c) = char::from_u32(code as u32) {
                        out.push(c);
                    }
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => break,
        }
    }
    out
}

/// Extract all `JSON.parse('...')` payloads whose single-quoted body starts with `starts_with`.
fn extract_anizone_json_payloads(html: &str, starts_with: char) -> Vec<serde_json::Value> {
    let mut results = Vec::new();
    let needle = format!("JSON.parse('{starts_with}");
    let mut offset = 0usize;
    while let Some(rel) = html[offset..].find(&needle) {
        let start = offset + rel + "JSON.parse('".len();
        let bytes = html.as_bytes();
        let mut i = start;
        let mut escaped = false;
        while i < bytes.len() {
            let b = bytes[i];
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'\'' {
                break;
            }
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'\'' {
            let raw_js = &html[start..i];
            let decoded = unescape_js_single_quoted(raw_js);
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&decoded) {
                results.push(val);
            }
            offset = i + 1;
        } else {
            break;
        }
    }
    results
}

#[derive(Debug, Clone)]
struct AniZoneSearchCandidate {
    slug: String,
    main_title: String,
    all_titles: Vec<String>,
    media_type: Option<String>,
}

fn parse_anizone_search_candidates(html: &str) -> Vec<AniZoneSearchCandidate> {
    let mut out = Vec::new();
    for val in extract_anizone_json_payloads(html, '[') {
        let Some(arr) = val.as_array() else {
            continue;
        };
        for item in arr {
            let Some(slug) = item.get("slug").and_then(|v| v.as_str()).map(str::trim) else {
                continue;
            };
            if slug.is_empty() {
                continue;
            }
            let main_title = item
                .get("main_title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let mut all_titles = Vec::new();
            if !main_title.is_empty() {
                all_titles.push(main_title.clone());
            }
            if let Some(tmap) = item.get("title_list").and_then(|v| v.as_object()) {
                for v in tmap.values() {
                    if let Some(t) = v.as_str().map(str::trim).filter(|t| !t.is_empty()) {
                        if !all_titles.iter().any(|e| e.eq_ignore_ascii_case(t)) {
                            all_titles.push(t.to_string());
                        }
                    }
                }
            }
            let media_type = item
                .get("type")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string());
            out.push(AniZoneSearchCandidate {
                slug: slug.to_string(),
                main_title,
                all_titles,
                media_type,
            });
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

fn parse_anizone_episode_player(html: &str) -> Option<(String, Vec<SubtitleOption>)> {
    for val in extract_anizone_json_payloads(html, '{') {
        let Some(src) = val
            .get("src")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|u| is_valid_http_url(u) && u.contains(".m3u8"))
        else {
            continue;
        };

        // Prefer non-CC full dialogue tracks and default tracks ahead of CC/signs tracks.
        let mut raw_tracks: Vec<(u8, String, String, String)> = Vec::new();
        if let Some(arr) = val.get("subtitles").and_then(|v| v.as_array()) {
            for item in arr {
                let Some(file) = item
                    .get("file")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|u| is_valid_http_url(u))
                else {
                    continue;
                };
                let title = item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let lang = item
                    .get("language")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let is_default = item
                    .get("default")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let title_lower = title.to_ascii_lowercase();
                let is_cc_or_signs = title_lower.contains("(cc)")
                    || title_lower.contains("signs")
                    || title_lower.contains("songs only");
                let rank = match (is_cc_or_signs, is_default) {
                    (false, true) => 0,
                    (false, false) => 1,
                    (true, true) => 2,
                    (true, false) => 3,
                };
                raw_tracks.push((rank, title, lang, file.to_string()));
            }
        }
        raw_tracks.sort_by_key(|t| t.0);

        let mut subs: Vec<SubtitleOption> = Vec::new();
        let mut code_to_idx: HashMap<String, usize> = HashMap::new();
        for (_, title, lang, url) in raw_tracks {
            let (code, name) = resolve_lang_meta(&title, &lang);
            if let Some(&idx) = code_to_idx.get(&code) {
                let slot = &mut subs[idx];
                if slot.url != url && !slot.mirror_urls.contains(&url) && slot.mirror_urls.len() < 3 {
                    slot.mirror_urls.push(url);
                }
            } else {
                let idx = subs.len();
                code_to_idx.insert(code.clone(), idx);
                subs.push(SubtitleOption {
                    code,
                    name: name.clone(),
                    stream_label: if title.is_empty() { name } else { title },
                    url,
                    source: SubtitleSource::StreamNative,
                    mirror_urls: Vec::new(),
                    provider_tag: Some("AniZone".to_string()),
                });
            }
        }
        prioritize_subtitles(&mut subs);
        return Some((src.to_string(), subs));
    }
    None
}

/// Independent clean-video HLS + multi-audio Sub/Dub + native `.ass` softsub provider via `anizone.to`.
async fn fetch_anizone_provider(
    client: &reqwest::Client,
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
) -> Option<(StreamInfo, ProviderOption)> {
    let aliases = identity.ordered_aliases();
    let mut best_match: Option<(i32, String)> = None;
    let want_movie = identity
        .format
        .as_deref()
        .is_some_and(|f| f.eq_ignore_ascii_case("MOVIE"));

    for alias in aliases.iter().take(2) {
        let search_url = format!(
            "https://anizone.to/anime?search={}",
            urlencoding::encode(alias)
        );
        let Ok(resp) = client
            .get(&search_url)
            .header("Referer", "https://anizone.to/")
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(html) = resp.text().await else {
            continue;
        };
        for cand in parse_anizone_search_candidates(&html) {
            let mut score = cand
                .all_titles
                .iter()
                .map(|t| score_candidate_title(t, identity))
                .max()
                .unwrap_or(-100);
            if let Some(ref mt) = cand.media_type {
                let mt_l = mt.to_ascii_lowercase();
                if want_movie {
                    if mt_l.contains("movie") {
                        score += 8;
                    } else if mt_l.contains("tv") {
                        score -= 10;
                    }
                } else if mt_l.contains("movie") || mt_l.contains("ova") || mt_l.contains("special") {
                    score -= 12;
                }
            }
            if let Some(year) = identity.season_year {
                let y_tag = format!("({year})");
                if cand.main_title.contains(&y_tag) {
                    score += 12;
                } else if let Some(pos) = cand.main_title.rfind('(') {
                    let tail = &cand.main_title[pos + 1..];
                    let tb = tail.as_bytes();
                    if tb.len() >= 5
                        && tb[4] == b')'
                        && tb[..4].iter().all(u8::is_ascii_digit)
                    {
                        if let Ok(other_y) = std::str::from_utf8(&tb[..4])
                            .unwrap_or("")
                            .parse::<i64>()
                        {
                            if (other_y - year).abs() >= 1 {
                                score -= 14;
                            }
                        }
                    }
                }
            }
            if best_match.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best_match = Some((score, cand.slug));
            }
        }
        if best_match.as_ref().is_some_and(|(s, _)| *s >= 28) {
            break;
        }
    }

    let (best_score, slug) = best_match?;
    if best_score < 15 {
        return None;
    }

    let ep_url = format!("https://anizone.to/anime/{slug}/{episode}");
    let ep_resp = client
        .get(&ep_url)
        .header("Referer", format!("https://anizone.to/anime/{slug}"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    if !ep_resp.status().is_success() {
        return None;
    }
    let ep_html = ep_resp.text().await.ok()?;
    let (master_url, subtitles) = parse_anizone_episode_player(&ep_html)?;

    let m3u8_resp = client
        .get(&master_url)
        .header("Referer", "https://anizone.to/")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !m3u8_resp.status().is_success() {
        return None;
    }
    let m3u8_text = m3u8_resp.text().await.ok()?;
    if !m3u8_text.contains("#EXTM3U") {
        return None;
    }

    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let ladder = parse_m3u8_ladder(
        &master_url,
        &m3u8_text,
        identity.anilist_id,
        episode,
        is_dub,
        now_unix,
    );
    let has_en_audio = ladder.audio_variants.iter().any(|a| {
        let c = a.code.to_ascii_lowercase();
        c == "en" || c.starts_with("en-") || c.starts_with("eng")
    });
    let has_ja_audio = ladder.audio_variants.iter().any(|a| {
        let c = a.code.to_ascii_lowercase();
        c == "ja" || c.starts_with("ja-") || c.starts_with("jpn")
    });
    if is_dub && !has_en_audio {
        return None;
    }

    let mut qualities = parse_m3u8_qualities_for_mode(&master_url, &m3u8_text, is_dub);
    if qualities.is_empty() {
        qualities.push(QualityOption::simple("1080p", master_url.clone()));
    }
    // Keep at most 2 audio renditions (preferred + fallback) so mpv never opens 9 playlists at startup.
    for q in &mut qualities {
        if q.audio_urls.len() > 2 {
            q.audio_urls.truncate(2);
        }
    }

    let probe_url = qualities
        .first()
        .map(|q| q.url.as_str())
        .unwrap_or(&master_url);
    let (ok, needs_proxy) = probe_hls_segment_health(client, probe_url, "https://anizone.to/").await;
    if !ok {
        crate::services::diagnostics::log_debug(
            "PROVIDER",
            &format!("anizone health probe rejected slug={slug} ep={episode}"),
        );
        return None;
    }
    for q in &mut qualities {
        q.needs_hls_proxy = needs_proxy;
    }

    let best_res = qualities.first().map(|q| q.label.clone());
    let audio_tracks = parse_m3u8_audio_tracks(&m3u8_text);
    let info = StreamInfo {
        master_url: Some(master_url.clone()),
        qualities: qualities.clone(),
        subtitles: subtitles.clone(),
        audio_tracks,
        providers: Vec::new(),
        dub_available: has_en_audio,
        ladder: Some(ladder),
    };
    let prov = ProviderOption {
        id: "anizone".to_string(),
        name: "AniZone".to_string(),
        server_label: "AniZone HLS".to_string(),
        master_url: Some(master_url),
        qualities,
        subtitles,
        supports_sub: has_ja_audio || !has_en_audio,
        supports_dub: has_en_audio,
        is_verified: true,
        verified_res: best_res,
        referer: Some("https://anizone.to/".to_string()),
        extra_http_headers: Vec::new(),
        needs_hls_proxy: needs_proxy,
        embedded_sub: EmbeddedSubtitleKind::None,
    };
    Some((info, prov))
}

fn percent_decode_ascii(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decode AnimeOnsen's public guest `ao.session` cookie into its Bearer JWT token.
fn decode_animeonsen_session_cookie(encoded_cookie: &str) -> Option<String> {
    let unescaped = percent_decode_ascii(encoded_cookie.trim());
    if unescaped.is_empty() {
        return None;
    }
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(unescaped.as_bytes())
        .ok()?;
    let raw = String::from_utf8(decoded).ok()?;
    let mut tok = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let shifted = char::from_u32((ch as u32).checked_add(1)?)?;
        tok.push(shifted);
    }
    if tok.len() < 16 {
        return None;
    }
    Some(tok)
}

fn animeonsen_token_cache() -> &'static std::sync::Mutex<Option<(String, std::time::Instant)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<(String, std::time::Instant)>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

async fn get_animeonsen_guest_token(
    client: &reqwest::Client,
    content_id: &str,
    force_refresh: bool,
) -> Option<String> {
    if !force_refresh {
        if let Ok(guard) = animeonsen_token_cache().lock() {
            if let Some((ref tok, fetched_at)) = *guard {
                if fetched_at.elapsed() < Duration::from_secs(900) {
                    return Some(tok.clone());
                }
            }
        }
    }
    let watch_url = format!("https://www.animeonsen.xyz/watch/{content_id}");
    let resp = client
        .get(&watch_url)
        .header("Referer", "https://www.animeonsen.xyz/")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    for hdr in resp.headers().get_all(reqwest::header::SET_COOKIE) {
        let Ok(cookie_str) = hdr.to_str() else {
            continue;
        };
        if let Some(after) = cookie_str.split("ao.session=").nth(1) {
            let val = after.split(';').next().unwrap_or("");
            if let Some(tok) = decode_animeonsen_session_cookie(val) {
                if let Ok(mut guard) = animeonsen_token_cache().lock() {
                    *guard = Some((tok.clone(), std::time::Instant::now()));
                }
                return Some(tok);
            }
        }
    }
    None
}

fn extract_xml_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
}

/// Parse available video resolutions & first segment URL from an MPEG-DASH `manifest.mpd`.
fn parse_dash_mpd_qualities(mpd_url: &str, mpd_xml: &str) -> (Vec<QualityOption>, Option<String>) {
    let mut best_height: Option<u32> = None;
    let mut best_kbps: Option<u32> = None;
    let mut first_video_rep_id: Option<String> = None;
    let mut first_video_rep_pos: Option<usize> = None;

    let mut pos = 0usize;
    while let Some(rel) = mpd_xml[pos..].find("<Representation") {
        let abs = pos + rel;
        let Some(end_rel) = mpd_xml[abs..].find('>') else {
            break;
        };
        let tag = &mpd_xml[abs..abs + end_rel + 1];
        pos = abs + end_rel + 1;

        let is_video = extract_xml_attr(tag, "mimeType")
            .is_some_and(|m| m.to_ascii_lowercase().contains("video"))
            || extract_xml_attr(tag, "height").is_some();
        if !is_video {
            continue;
        }
        if first_video_rep_id.is_none() {
            first_video_rep_id = extract_xml_attr(tag, "id").map(|s| s.to_string());
            first_video_rep_pos = Some(abs);
        }
        if let Some(h) = extract_xml_attr(tag, "height").and_then(|v| v.parse::<u32>().ok()) {
            if best_height.is_none_or(|bh| h > bh) {
                best_height = Some(h);
                best_kbps = extract_xml_attr(tag, "bandwidth")
                    .and_then(|v| v.parse::<u32>().ok())
                    .map(|b| b / 1000)
                    .filter(|&k| k >= 100);
            }
        }
    }

    let height = best_height.unwrap_or(720);
    let label = format!("{height}p");
    let mut q = QualityOption::simple(label, mpd_url);
    q.height = Some(height);
    q.tbr_kbps = best_kbps;

    // Derive first init/media segment URL scoped to the video AdaptationSet (so a leading
    // audio AdaptationSet's SegmentTemplate never overrides the video init segment).
    let base_url = mpd_url.rfind('/').map(|i| &mpd_url[..i]).unwrap_or(mpd_url);
    let rep_id = first_video_rep_id.as_deref().unwrap_or("0");
    let video_scope = first_video_rep_pos
        .map(|rep_pos| {
            let start = mpd_xml[..rep_pos].rfind("<AdaptationSet").unwrap_or(0);
            let end = mpd_xml[rep_pos..]
                .find("</AdaptationSet>")
                .map(|rel| rep_pos + rel)
                .unwrap_or(mpd_xml.len());
            &mpd_xml[start..end]
        })
        .unwrap_or(mpd_xml);
    let find_init_in = |scope: &str| -> Option<String> {
        scope.find("<SegmentTemplate").and_then(|s| {
            let end = scope[s..].find('>')?;
            let tpl = &scope[s..s + end + 1];
            extract_xml_attr(tpl, "initialization").map(|init| {
                let resolved_name = init.replace("$RepresentationID$", rep_id);
                resolve_hls_uri(base_url, &resolved_name)
            })
        })
    };
    let init_seg = find_init_in(video_scope).or_else(|| find_init_in(mpd_xml));

    (vec![q], init_seg)
}

/// Independent clean MPEG-DASH + native `[Erai-raws]` `.ass` softsub provider via `animeonsen.xyz`.
async fn fetch_animeonsen_provider(
    client: &reqwest::Client,
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
) -> Option<(StreamInfo, ProviderOption)> {
    // AnimeOnsen provides Japanese audio + multi-language softsubs (no English Dub).
    if is_dub {
        return None;
    }

    let aliases = identity.ordered_aliases();
    let mut best_match: Option<(i32, String)> = None;

    for alias in aliases.iter().take(2) {
        let search_url = format!(
            "https://api.animeonsen.xyz/v4/search/{}",
            urlencoding::encode(alias)
        );
        let Ok(resp) = client
            .get(&search_url)
            .header("Referer", "https://www.animeonsen.xyz/")
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(json) = resp.json::<serde_json::Value>().await else {
            continue;
        };
        let Some(items) = json.get("result").and_then(|v| v.as_array()) else {
            continue;
        };
        for item in items {
            let Some(cid) = item
                .get("content_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let t_jp = item
                .get("content_title")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let t_en = item
                .get("content_title_en")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let score = score_candidate_title(t_jp, identity)
                .max(score_candidate_title(t_en, identity));
            if best_match.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best_match = Some((score, cid.to_string()));
            }
        }
        if best_match.as_ref().is_some_and(|(s, _)| *s >= 28) {
            break;
        }
    }

    let (best_score, content_id) = best_match?;
    if best_score < 15 {
        return None;
    }

    let mut token = get_animeonsen_guest_token(client, &content_id, false).await?;
    let video_api_url = format!(
        "https://api.animeonsen.xyz/v4/content/{content_id}/video/{episode}"
    );
    let mut vid_resp = client
        .get(&video_api_url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Referer", "https://www.animeonsen.xyz/")
        .header("Origin", "https://www.animeonsen.xyz")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if vid_resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        token = get_animeonsen_guest_token(client, &content_id, true).await?;
        vid_resp = client
            .get(&video_api_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Referer", "https://www.animeonsen.xyz/")
            .header("Origin", "https://www.animeonsen.xyz")
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .ok()?;
    }
    if !vid_resp.status().is_success() {
        return None;
    }
    let vid_json = vid_resp.json::<serde_json::Value>().await.ok()?;
    let uri = vid_json.get("uri")?;
    let stream_url = uri
        .get("stream")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|u| is_valid_http_url(u))?
        .to_string();

    // Fetch & verify the MPEG-DASH manifest.mpd
    let mpd_resp = client
        .get(&stream_url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Referer", "https://www.animeonsen.xyz/")
        .header("Origin", "https://www.animeonsen.xyz")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !mpd_resp.status().is_success() {
        return None;
    }
    let mpd_xml = mpd_resp.text().await.ok()?;
    if !mpd_xml.contains("<MPD") {
        return None;
    }

    let (qualities, init_seg_opt) = parse_dash_mpd_qualities(&stream_url, &mpd_xml);
    if let Some(ref seg_url) = init_seg_opt {
        let t0 = std::time::Instant::now();
        let seg_resp = client
            .get(seg_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Referer", "https://www.animeonsen.xyz/")
            .header("Origin", "https://www.animeonsen.xyz")
            .header("Range", "bytes=0-65535")
            .timeout(Duration::from_secs(4))
            .send()
            .await
            .ok()?;
        if !seg_resp.status().is_success() {
            return None;
        }
        let bytes = read_up_to_64k(seg_resp).await?;
        if bytes.is_empty() || is_html_or_text_error_payload(&bytes) {
            return None;
        }
        if bytes.len() >= 1024 {
            let secs = t0.elapsed().as_secs_f64().max(0.015);
            let kbps = ((bytes.len() as f64 / 1024.0) / secs).round() as u64;
            record_provider_cdn_speed("animeonsen", kbps);
        }
    }

    let mut subtitles: Vec<SubtitleOption> = Vec::new();
    let mut code_to_idx: HashMap<String, usize> = HashMap::new();
    if let Some(sub_map) = uri.get("subtitles").and_then(|v| v.as_object()) {
        for (lang_key, url_val) in sub_map {
            let Some(sub_url) = url_val
                .as_str()
                .map(str::trim)
                .filter(|u| is_valid_http_url(u))
            else {
                continue;
            };
            let (code, name) = resolve_lang_meta("", lang_key);
            if let Some(&idx) = code_to_idx.get(&code) {
                let slot = &mut subtitles[idx];
                if slot.url != sub_url
                    && !slot.mirror_urls.iter().any(|m| m == sub_url)
                    && slot.mirror_urls.len() < 3
                {
                    slot.mirror_urls.push(sub_url.to_string());
                }
            } else {
                let idx = subtitles.len();
                code_to_idx.insert(code.clone(), idx);
                subtitles.push(SubtitleOption {
                    code,
                    name: name.clone(),
                    stream_label: name,
                    url: sub_url.to_string(),
                    source: SubtitleSource::StreamNative,
                    mirror_urls: Vec::new(),
                    provider_tag: Some("AnimeOnsen".to_string()),
                });
            }
        }
    }
    prioritize_subtitles(&mut subtitles);

    let best_res = qualities.first().map(|q| q.label.clone());
    let extra_headers = vec![
        format!("Authorization: Bearer {token}"),
        "Origin: https://www.animeonsen.xyz".to_string(),
    ];
    let info = StreamInfo {
        master_url: Some(stream_url.clone()),
        qualities: qualities.clone(),
        subtitles: subtitles.clone(),
        audio_tracks: Vec::new(),
        providers: Vec::new(),
        dub_available: false,
        ladder: None,
    };
    let prov = ProviderOption {
        id: "animeonsen".to_string(),
        name: "AnimeOnsen".to_string(),
        server_label: "AnimeOnsen DASH".to_string(),
        master_url: Some(stream_url),
        qualities,
        subtitles,
        supports_sub: true,
        supports_dub: false,
        is_verified: true,
        verified_res: best_res,
        referer: Some("https://www.animeonsen.xyz/".to_string()),
        extra_http_headers: extra_headers,
        needs_hls_proxy: false,
        embedded_sub: EmbeddedSubtitleKind::None,
    };
    Some((info, prov))
}

#[allow(dead_code)]
async fn resolve_primary_stream(
    client: &reqwest::Client,
    anilist_id: i64,
    mal_id_hint: Option<i64>,
    query_title: &str,
    episode: u32,
    is_dub: bool,
) -> Option<StreamInfo> {
    let mal_id = match mal_id_hint {
        Some(mid) => Some(mid),
        None => fetch_mal_id(client, anilist_id).await,
    };
    if let Some(mal_id) = mal_id {
        let (mal_res, dub_avail) = tokio::join!(
            fetch_stream_for_mal(client, mal_id, episode, is_dub),
            check_mal_dub_available(client, mal_id, episode)
        );
        if let Ok(mut info) = mal_res {
            if !info.subtitles.is_empty() || !info.qualities.is_empty() {
                info.dub_available = info.dub_available || dub_avail || is_dub;
                return Some(info);
            }
        }
    }
    let all = fetch_all_hianime_providers(client, query_title, episode, is_dub).await;
    all.into_iter().next().map(|(i, _)| i)
}

#[derive(Debug, Deserialize)]
struct AniZipMappingData {
    mappings: Option<AniZipMappingDetails>,
    #[serde(default)]
    titles: HashMap<String, String>,
    #[serde(default)]
    episodes: HashMap<String, AniZipEpDetails>,
}

#[derive(Debug, Deserialize)]
struct AniZipMappingDetails {
    imdb_id: Option<String>,
    themoviedb_id: Option<serde_json::Value>,
    #[serde(rename = "type")]
    media_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AniZipEpDetails {
    season_number: Option<u32>,
    episode_number: Option<u32>,
    absolute_episode_number: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct StremioSubtitlesPayload {
    #[serde(default)]
    subtitles: Vec<StremioSubtitleItem>,
}

#[derive(Debug, Deserialize)]
struct StremioSubtitleItem {
    url: Option<String>,
    lang: Option<String>,
    #[serde(rename = "subtitleFileName")]
    subtitle_file_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenSubtitlesItem {
    #[serde(rename = "SubLanguageID")]
    sub_language_id: Option<String>,
    #[serde(rename = "SeriesSeason")]
    series_season: Option<String>,
    #[serde(rename = "SeriesEpisode")]
    series_episode: Option<String>,
    #[serde(rename = "SeriesIMDBParent")]
    series_imdb_parent: Option<String>,
    #[serde(rename = "IDMovieImdb")]
    id_movie_imdb: Option<String>,
    #[serde(rename = "MovieName")]
    movie_name: Option<String>,
    #[serde(rename = "MovieReleaseName")]
    movie_release_name: Option<String>,
    #[serde(rename = "SubFileName")]
    sub_file_name: Option<String>,
    #[serde(rename = "SubDownloadLink")]
    sub_download_link: Option<String>,
    #[serde(rename = "SubDownloadsCnt")]
    sub_downloads_cnt: Option<String>,
    #[serde(rename = "SubFormat")]
    sub_format: Option<String>,
}

/// Normalize an IMDb ID string (`"tt15483602"`, `"015483602"`, `"15483602"`) to canonical digits.
pub fn normalize_imdb_digits(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches("tt")
        .trim_start_matches("TT")
        .trim_start_matches('0');
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Extract an explicit season number from a subtitle filename (e.g. `S02E01`, `Season 2`, `2nd Season`).
fn extract_explicit_season_from_filename(filename: &str) -> Option<u32> {
    let lower = filename.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b's' && i + 2 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'e' && j + 1 < bytes.len() && bytes[j + 1].is_ascii_digit() {
                    if let Ok(s) = lower[i + 1..j].parse::<u32>() {
                        if (1..=30).contains(&s) {
                            return Some(s);
                        }
                    }
                }
            }
        }
    }
    for (needle, s) in [
        ("season 1", 1), ("1st season", 1),
        ("season 2", 2), ("2nd season", 2),
        ("season 3", 3), ("3rd season", 3),
        ("season 4", 4), ("4th season", 4),
        ("season 5", 5), ("5th season", 5),
    ] {
        if lower.contains(needle) {
            return Some(s);
        }
    }
    None
}

/// Extract distinctive non-generic title tokens so shared anime phrases ("Reincarnated as a",
/// "Tensei Shitara", "Season 2") never cross-match different series (e.g. Slime vs Sword).
fn distinctive_title_tokens(title: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "a", "an", "of", "in", "on", "to", "as", "is", "are", "was", "my", "no", "wa",
        "ga", "ni", "de", "wo", "to", "that", "time", "got", "i", "reincarnated", "tensei",
        "shitara", "datta", "deshita", "season", "part", "cour", "2nd", "3rd", "4th", "ii",
        "iii", "iv", "s1", "s2", "s3", "s4", "tv", "ova", "movie", "anime", "sub", "dub",
        "world", "life", "another", "story", "chronicles",
    ];
    title
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 3 && !w.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(w))
        .map(|w| w.to_string())
        .collect()
}

/// Strict Identity-Lock verifier for external OpenSubtitles items.
/// Prevents cross-anime contamination (e.g. Slime S02E13 leaking into Sword S02E01) and wrong-season leaks.
#[allow(clippy::too_many_arguments)]
pub fn verify_external_subtitle_candidate(
    expected_imdb_digits: Option<&str>,
    expected_season: u32,
    expected_ep: u32,
    expected_abs_ep: u32,
    allowed_titles: &[String],
    item_imdb_parent: Option<&str>,
    item_imdb_movie: Option<&str>,
    item_season: Option<&str>,
    item_episode: Option<&str>,
    item_movie_name: Option<&str>,
    item_filename: &str,
) -> bool {
    let parent_digits = item_imdb_parent.and_then(normalize_imdb_digits);
    let movie_digits = item_imdb_movie.and_then(normalize_imdb_digits);
    let imdb_verified = match expected_imdb_digits {
        Some(exp) => {
            if let Some(ref p) = parent_digits {
                if p != exp {
                    // Explicit different parent series IMDb -> HARD REJECT (e.g. Slime != Sword)
                    return false;
                }
                true
            } else if let Some(ref m) = movie_digits {
                m == exp
            } else {
                false
            }
        }
        None => false,
    };

    // Season consistency check
    let parsed_item_season = item_season
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&s| s > 0);
    let filename_season = extract_explicit_season_from_filename(item_filename);
    let item_ep_num = item_episode.and_then(|e| e.trim().parse::<u32>().ok());
    let is_abs_match = expected_abs_ep != expected_ep
        && (item_ep_num == Some(expected_abs_ep) || matches_episode(item_episode.unwrap_or(""), item_filename, expected_abs_ep));

    if let Some(s) = parsed_item_season {
        if s != expected_season && !(imdb_verified && is_abs_match) {
            return false;
        }
    }
    if let Some(fs) = filename_season {
        if fs != expected_season && !(imdb_verified && is_abs_match) {
            return false;
        }
    }

    // Episode consistency check
    let ep_matched = if expected_season >= 2 && expected_abs_ep != expected_ep {
        let exact_s_e = matches_episode(item_episode.unwrap_or(""), item_filename, expected_ep)
            && (parsed_item_season == Some(expected_season)
                || filename_season == Some(expected_season)
                || imdb_verified);
        exact_s_e || (is_abs_match && (imdb_verified || parsed_item_season != Some(1)))
    } else {
        matches_episode(item_episode.unwrap_or(""), item_filename, expected_ep)
    };
    if !ep_matched {
        return false;
    }

    // If IMDb parent matched strictly, identity is already cryptographically guaranteed
    if imdb_verified {
        return true;
    }

    // Otherwise require distinctive franchise title anchor overlap (blocks Slime vs Sword!)
    let mut anchors: HashSet<String> = HashSet::new();
    for t in allowed_titles {
        for tok in distinctive_title_tokens(t) {
            anchors.insert(tok);
        }
    }
    if anchors.is_empty() {
        return false;
    }
    let hay = format!(
        "{} {}",
        item_movie_name.unwrap_or(""),
        item_filename
    )
    .to_ascii_lowercase();
    let hay_tokens: HashSet<String> = hay
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 3)
        .map(|w| w.to_string())
        .collect();

    anchors.iter().any(|a| hay_tokens.contains(a))
}

/// Matches an episode number against SeriesEpisode tag or common anime fansub filename conventions.
pub fn matches_episode(series_ep: &str, filename: &str, target_ep: u32) -> bool {
    if let Ok(ep) = series_ep.trim().parse::<u32>() {
        if ep == target_ep {
            return true;
        }
    }

    let lower = filename.to_lowercase();
    let target_str = target_ep.to_string();
    let target_pad = format!("{:02}", target_ep);

    let patterns = [
        format!("e{}", target_str),
        format!("e{}", target_pad),
        format!("ep{}", target_str),
        format!("ep{}", target_pad),
        format!("ep.{}", target_str),
        format!("ep.{}", target_pad),
        format!("ep {}", target_str),
        format!("ep {}", target_pad),
        format!("episode {}", target_str),
        format!("episode {}", target_pad),
        format!("layer {}", target_str),
        format!("layer {}", target_pad),
        format!("layer{}", target_pad),
        format!(" - {}", target_str),
        format!(" - {}", target_pad),
        format!("-{}", target_pad),
        format!(" {}", target_pad),
        format!("_{}_", target_pad),
        format!("_{}", target_pad),
    ];

    for p in &patterns {
        if let Some(pos) = lower.find(p) {
            let end = pos + p.len();
            if end >= lower.len() || !lower.as_bytes()[end].is_ascii_digit() {
                return true;
            }
        }
    }

    false
}

static CONFIGURED_SUB_KEYS: std::sync::OnceLock<
    std::sync::RwLock<crate::config::SubtitleProviderKeys>,
> = std::sync::OnceLock::new();

pub fn sync_subtitle_provider_keys(keys: crate::config::SubtitleProviderKeys) {
    let lock = CONFIGURED_SUB_KEYS.get_or_init(|| {
        std::sync::RwLock::new(crate::config::SubtitleProviderKeys::default())
    });
    if let Ok(mut guard) = lock.write() {
        *guard = keys;
    }
}

pub fn configured_subtitle_provider_keys() -> crate::config::SubtitleProviderKeys {
    let lock = CONFIGURED_SUB_KEYS.get_or_init(|| {
        std::sync::RwLock::new(crate::config::SubtitleProviderKeys::default())
    });
    lock.read().map(|g| g.clone()).unwrap_or_default()
}

/// Sanitize decorative anime title symbols (`★`, `☆`, `♥`, `♪`, `・`, `×`) for search fallbacks
/// so titles like `Lovely★Complex` become `Lovely Complex`.
pub fn sanitize_subtitle_search_title(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '★' | '☆' | '♥' | '❤' | '♪' | '♫' | '・' | '×' | '◆' | '◇' | '●' | '○'
            | '※' | '～' | '〜' => ' ',
            _ => c,
        })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_tmdb_id(val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::Number(n) => n.as_u64().map(|v| v.to_string()),
        serde_json::Value::String(s) => {
            let t = s.trim();
            if !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()) {
                Some(t.to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn is_valid_http_url(u: &str) -> bool {
    let t = u.trim();
    t.starts_with("http://") || t.starts_with("https://")
}

fn is_valid_imdb_id(id: &str) -> bool {
    id.strip_prefix("tt")
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

/// Detect an explicit delimited language tag inside a Jimaku subtitle filename (e.g. `.en.srt`, `[EN]`).
/// Returns `None` for normal Japanese anime filenames so title words never hijack the language.
fn detect_jimaku_explicit_lang(fname: &str) -> Option<(String, String)> {
    let stem = std::path::Path::new(fname)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(fname);
    for tok in stem
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .rev()
        .take(4)
    {
        let t = tok.to_ascii_lowercase();
        match t.as_str() {
            "en" | "eng" | "english" => return Some(("eng".to_string(), "English".to_string())),
            "ar" | "ara" | "arabic" => return Some(("ara".to_string(), "Arabic (العربية)".to_string())),
            "es" | "spa" | "spanish" => return Some(("spa".to_string(), "Spanish (Español)".to_string())),
            "fr" | "fra" | "fre" | "french" => return Some(("fra".to_string(), "French (Français)".to_string())),
            "de" | "ger" | "deu" | "german" => return Some(("ger".to_string(), "German (Deutsch)".to_string())),
            "pt-br" | "pob" => return Some(("por-br".to_string(), "Portuguese (Brazil)".to_string())),
            "pt" | "por" | "portuguese" => return Some(("por".to_string(), "Portuguese (Português)".to_string())),
            "ru" | "rus" | "russian" => return Some(("rus".to_string(), "Russian (Русский)".to_string())),
            "zh" | "zho" | "chs" | "sc" => return Some(("zho".to_string(), "Chinese (Simplified / 简体中文)".to_string())),
            "zht" | "cht" | "tc" => return Some(("zho-tw".to_string(), "Chinese (Traditional / 繁體中文)".to_string())),
            "ko" | "kor" | "korean" => return Some(("kor".to_string(), "Korean (한국어)".to_string())),
            "ja" | "jp" | "jpn" | "japanese" => return Some(("jpn".to_string(), "Japanese (日本語)".to_string())),
            _ => {}
        }
    }
    None
}

/// Parse Wyzie Subs JSON response (`GET https://sub.wyzie.io/search`).
pub fn parse_wyzie_json(body: &serde_json::Value) -> Vec<(String, String, String)> {
    let Some(arr) = body.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(url) = item
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| is_valid_http_url(s))
        else {
            continue;
        };
        let lang = item
            .get("language")
            .and_then(|v| v.as_str())
            .unwrap_or("eng");
        let display = item
            .get("display")
            .and_then(|v| v.as_str())
            .unwrap_or(lang);
        let (code, name) = resolve_lang_meta(display, lang);
        out.push((code, name, url.to_string()));
    }
    out
}

/// Parse SubDL API JSON response (`GET https://api.subdl.com/api/v1/subtitles`).
pub fn parse_subdl_json(body: &serde_json::Value) -> Vec<(String, String, String)> {
    let Some(arr) = body.get("subtitles").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut single_ep = Vec::new();
    let mut multi_ep = Vec::new();
    for item in arr {
        let Some(raw_url) = item
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let full_url = if is_valid_http_url(raw_url) {
            raw_url.to_string()
        } else if raw_url.starts_with('/') {
            format!("https://dl.subdl.com{raw_url}")
        } else if !raw_url.contains("://") && !raw_url.starts_with("file:") {
            format!("https://dl.subdl.com/{raw_url}")
        } else {
            continue;
        };
        let is_full_season = item
            .get("full_season")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let ep_from = item.get("episode_from").and_then(|v| v.as_u64());
        let ep_end = item.get("episode_end").and_then(|v| v.as_u64());
        let is_multi_range = match (ep_from, ep_end) {
            (Some(a), Some(b)) if b > a => true,
            _ => false,
        };
        let lang_code = item
            .get("language")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let lang_name = item
            .get("lang")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // Never pass `release_name` as the language label (torrent words hijack substring matching).
        let label = lang_name.or(lang_code).unwrap_or("eng");
        let code_in = lang_code.or(lang_name).unwrap_or("eng");
        let (code, name) = resolve_lang_meta(label, code_in);
        if is_full_season || is_multi_range {
            multi_ep.push((code, name, full_url));
        } else {
            single_ep.push((code, name, full_url));
        }
    }
    // Always prioritize single-episode SubDL archives ahead of full-season packs.
    single_ep.extend(multi_ep);
    single_ep
}

/// Parse Jimaku.cc entry files JSON (`GET /api/entries/{id}/files?episode={ep}`).
pub fn parse_jimaku_files_json(body: &serde_json::Value) -> Vec<(String, String, String)> {
    let Some(arr) = body.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(url) = item
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| is_valid_http_url(s))
        else {
            continue;
        };
        let fname = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(url);
        let lower = fname.to_ascii_lowercase();
        let is_sub = lower.ends_with(".srt")
            || lower.ends_with(".ass")
            || lower.ends_with(".ssa")
            || lower.ends_with(".vtt");
        if !is_sub {
            continue;
        }
        // Jimaku is primarily Japanese anime subtitles; only override on explicit delimited lang tags.
        let (code, name) = detect_jimaku_explicit_lang(fname)
            .unwrap_or_else(|| ("jpn".to_string(), "Japanese (日本語)".to_string()));
        out.push((code, name, url.to_string()));
    }
    out
}

async fn fetch_wyzie_subtitles(
    client: &reqwest::Client,
    imdb_id: Option<&str>,
    tmdb_id: Option<&str>,
    season: u32,
    episode: u32,
    is_movie: bool,
    api_key: &str,
) -> Vec<(String, String, String)> {
    let valid_imdb = imdb_id.filter(|id| is_valid_imdb_id(id));
    let Some(id) = valid_imdb.or(tmdb_id) else {
        return Vec::new();
    };
    let season_s = season.to_string();
    let ep_s = episode.to_string();
    let mut params: Vec<(&str, &str)> = vec![("id", id), ("key", api_key)];
    if !is_movie {
        params.push(("season", &season_s));
        params.push(("episode", &ep_s));
    }
    let Ok(resp) = client
        .get("https://sub.wyzie.io/search")
        .query(&params)
        .header("X-API-Key", api_key)
        .timeout(Duration::from_secs(3))
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(json) = resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    parse_wyzie_json(&json)
}

async fn fetch_subdl_subtitles(
    client: &reqwest::Client,
    imdb_id: Option<&str>,
    tmdb_id: Option<&str>,
    season: u32,
    episode: u32,
    is_movie: bool,
    api_key: &str,
) -> Vec<(String, String, String)> {
    let valid_imdb = imdb_id.filter(|id| is_valid_imdb_id(id));
    let season_s = season.to_string();
    let ep_s = episode.to_string();
    let mut params: Vec<(&str, &str)> = vec![("api_key", api_key)];
    if let Some(imdb) = valid_imdb {
        params.push(("imdb_id", imdb));
    } else if let Some(tmdb) = tmdb_id {
        params.push(("tmdb_id", tmdb));
    } else {
        return Vec::new();
    }
    if is_movie {
        params.push(("type", "movie"));
    } else {
        params.push(("season_number", &season_s));
        params.push(("episode_number", &ep_s));
        params.push(("type", "tv"));
    }
    let Ok(resp) = client
        .get("https://api.subdl.com/api/v1/subtitles")
        .query(&params)
        .timeout(Duration::from_secs(3))
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(json) = resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    parse_subdl_json(&json)
}

async fn fetch_jimaku_subtitles(
    client: &reqwest::Client,
    anilist_id: i64,
    episode: u32,
    api_key: &str,
) -> Vec<(String, String, String)> {
    let aid_s = anilist_id.to_string();
    let Ok(resp) = client
        .get("https://jimaku.cc/api/entries/search")
        .query(&[("anilist_id", aid_s.as_str())])
        .header("Authorization", api_key)
        .timeout(Duration::from_secs(2))
        .send()
        .await
    else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(entries) = resp.json::<serde_json::Value>().await else {
        return Vec::new();
    };
    let Some(entry_id) = entries
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|e| e.get("id"))
        .and_then(|v| v.as_i64())
    else {
        return Vec::new();
    };
    let files_base = format!("https://jimaku.cc/api/entries/{entry_id}/files");
    let ep_s = episode.to_string();
    let Ok(fresp) = client
        .get(&files_base)
        .query(&[("episode", ep_s.as_str())])
        .header("Authorization", api_key)
        .timeout(Duration::from_secs(2))
        .send()
        .await
    else {
        return Vec::new();
    };
    if fresp.status().is_success() {
        if let Ok(files_json) = fresp.json::<serde_json::Value>().await {
            let parsed = parse_jimaku_files_json(&files_json);
            if !parsed.is_empty() || episode > 1 {
                return parsed;
            }
        }
    }
    // Movie fallback: Jimaku movie entries store files without an episode number.
    if episode == 1 {
        if let Ok(mresp) = client
            .get(&files_base)
            .header("Authorization", api_key)
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
            if mresp.status().is_success() {
                if let Ok(files_json) = mresp.json::<serde_json::Value>().await {
                    return parse_jimaku_files_json(&files_json);
                }
            }
        }
    }
    Vec::new()
}

/// Fast live key check for the Settings -> Subtitle Providers API Key Box.
pub async fn verify_subtitle_provider_key(
    client: &reqwest::Client,
    provider: crate::config::SubtitleApiProvider,
    api_key: &str,
) -> Result<String, String> {
    let key: String = api_key.trim().chars().filter(|c| !c.is_control()).collect();
    if key.is_empty() {
        return Err("API key cannot be empty".to_string());
    }
    let req = match provider {
        crate::config::SubtitleApiProvider::Wyzie => client
            .get("https://sub.wyzie.io/search")
            .query(&[
                ("id", "tt0944947"),
                ("season", "1"),
                ("episode", "1"),
                ("key", key.as_str()),
            ])
            .header("X-API-Key", key.as_str()),
        crate::config::SubtitleApiProvider::SubDl => client
            .get("https://api.subdl.com/api/v1/subtitles")
            .query(&[
                ("api_key", key.as_str()),
                ("imdb_id", "tt0944947"),
                ("season_number", "1"),
                ("episode_number", "1"),
                ("type", "tv"),
            ]),
        crate::config::SubtitleApiProvider::Jimaku => client
            .get("https://jimaku.cc/api/entries/search")
            .query(&[("anilist_id", "1")])
            .header("Authorization", key.as_str()),
    };
    let resp = req
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "Request timed out (check connection)".to_string()
            } else {
                format!("Network error: {e}")
            }
        })?;
    let code = resp.status().as_u16();
    if !resp.status().is_success() {
        return if code == 401 || code == 403 {
            Err(format!("Invalid API key (HTTP {code})"))
        } else {
            Err(format!("Provider returned HTTP {code}"))
        };
    }
    let json = resp
        .json::<serde_json::Value>()
        .await
        .map_err(|_| "Unexpected non-JSON response from provider".to_string())?;
    match provider {
        crate::config::SubtitleApiProvider::SubDl => {
            if json.get("status").and_then(|v| v.as_bool()) == Some(true) {
                Ok(format!("Verified {} key", provider.label()))
            } else {
                let err_msg = json
                    .get("error")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Invalid SubDL API key");
                Err(err_msg.to_string())
            }
        }
        crate::config::SubtitleApiProvider::Wyzie | crate::config::SubtitleApiProvider::Jimaku => {
            if json.is_array() {
                Ok(format!("Verified {} key", provider.label()))
            } else {
                let err_msg = json
                    .get("error")
                    .or_else(|| json.get("message"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Unexpected response payload");
                Err(err_msg.to_string())
            }
        }
    }
}

/// Fetch verified community multi-language subtitle tracks using built-in zero-key Tier-1 sources only.
pub async fn fetch_external_subtitles(
    client: &reqwest::Client,
    anilist_id: i64,
    query_title: &str,
    episode: u32,
) -> Vec<SubtitleOption> {
    fetch_external_subtitles_with_keys(
        client,
        anilist_id,
        query_title,
        episode,
        &crate::config::SubtitleProviderKeys::default(),
    )
    .await
}

/// Fetch verified community multi-language subtitle tracks via Tier-1 built-in zero-key providers
/// (Stremio OpenSubtitles v3 + OpenSubtitles REST) plus optional Tier-2 API-key providers
/// (Wyzie Subs, SubDL, Jimaku.cc) whenever the user has configured a key or env var.
pub async fn fetch_external_subtitles_with_keys(
    client: &reqwest::Client,
    anilist_id: i64,
    query_title: &str,
    episode: u32,
    keys: &crate::config::SubtitleProviderKeys,
) -> Vec<SubtitleOption> {
    let mut options: Vec<SubtitleOption> = Vec::new();
    let mut code_to_idx: HashMap<String, usize> = HashMap::new();
    let mut per_provider_counts: HashMap<(String, String), usize> = HashMap::new();
    let mut push_candidate = |code: String, name: String, url: String, source: SubtitleSource, provider_tag: &str| {
        let url = url.trim().to_string();
        if !is_valid_http_url(&url) {
            return;
        }
        let prov_key = (code.clone(), provider_tag.to_string());
        let prov_cnt = per_provider_counts.entry(prov_key).or_insert(0);
        if *prov_cnt >= 2 {
            return;
        }
        if let Some(&idx) = code_to_idx.get(&code) {
            let slot = &mut options[idx];
            if slot.url != url && !slot.mirror_urls.contains(&url) && slot.mirror_urls.len() < 6 {
                slot.mirror_urls.push(url);
                *prov_cnt += 1;
            }
        } else {
            let idx = options.len();
            code_to_idx.insert(code.clone(), idx);
            *prov_cnt += 1;
            options.push(SubtitleOption {
                code,
                name: name.clone(),
                stream_label: name,
                url,
                source,
                mirror_urls: Vec::new(),
                provider_tag: Some(provider_tag.to_string()),
            });
        }
    };

    // Launch Jimaku immediately at t=0 concurrently with ani.zip + IMDB/TMDB providers!
    let jimaku_fut = async {
        if let Some(ref key) = keys.jimaku {
            tokio::time::timeout(
                Duration::from_millis(3800),
                fetch_jimaku_subtitles(client, anilist_id, episode, key),
            )
            .await
            .unwrap_or_default()
        } else {
            Vec::new()
        }
    };

    let anizip_pipeline_fut = async {
        let anizip_url = format!("https://api.ani.zip/mappings?anilist_id={}", anilist_id);
        let parsed_opt = match tokio::time::timeout(
            Duration::from_millis(2200),
            client.get(&anizip_url).timeout(Duration::from_millis(2200)).send(),
        )
        .await
        {
            Ok(Ok(resp)) => resp.json::<AniZipMappingData>().await.ok(),
            _ => None,
        };
        let Some(parsed) = parsed_opt else {
            return None;
        };

        let mut mapped_season = 1u32;
        let mut mapped_ep = episode;
        let mut mapped_abs_ep = episode;
        if let Some(ep_info) = parsed.episodes.get(&episode.to_string()) {
            mapped_season = ep_info.season_number.unwrap_or(1);
            mapped_ep = ep_info.episode_number.unwrap_or(episode);
            mapped_abs_ep = ep_info.absolute_episode_number.unwrap_or(mapped_ep);
        }

        let imdb_id = parsed
            .mappings
            .as_ref()
            .and_then(|m| m.imdb_id.clone())
            .filter(|id| is_valid_imdb_id(id));
        let tmdb_id = parsed
            .mappings
            .as_ref()
            .and_then(|m| m.themoviedb_id.as_ref())
            .and_then(parse_tmdb_id);
        let imdb_digits = imdb_id.as_deref().and_then(normalize_imdb_digits);
        let is_movie = parsed
            .mappings
            .as_ref()
            .and_then(|m| m.media_type.as_deref())
            .map(|t| t.eq_ignore_ascii_case("movie"))
            .unwrap_or(false);

        let mut search_titles = Vec::new();
        if !query_title.is_empty() {
            search_titles.push(query_title.to_string());
            let sanitized = sanitize_subtitle_search_title(query_title);
            if !sanitized.is_empty() && !search_titles.contains(&sanitized) {
                search_titles.push(sanitized);
            }
        }
        if let Some(en) = parsed.titles.get("en").filter(|s| !s.is_empty()) {
            if !search_titles.contains(en) {
                search_titles.push(en.clone());
            }
            let sanitized = sanitize_subtitle_search_title(en);
            if !sanitized.is_empty() && !search_titles.contains(&sanitized) {
                search_titles.push(sanitized);
            }
        }
        if let Some(xjat) = parsed.titles.get("x-jat").filter(|s| !s.is_empty()) {
            if !search_titles.contains(xjat) {
                search_titles.push(xjat.clone());
            }
        }

        let stremio_fut = async {
            let Some(ref imdb_id_str) = imdb_id else {
                return Vec::new();
            };
            let query_url = if is_movie {
                format!("https://opensubtitles-v3.strem.io/subtitles/movie/{}.json", imdb_id_str)
            } else {
                format!(
                    "https://opensubtitles-v3.strem.io/subtitles/series/{}:{}:{}.json",
                    imdb_id_str, mapped_season, mapped_ep
                )
            };
            let mut out = Vec::new();
            if let Ok(Ok(sub_resp)) = tokio::time::timeout(
                Duration::from_millis(3000),
                client.get(&query_url).timeout(Duration::from_millis(3000)).send(),
            )
            .await
            {
                if let Ok(sub_data) = sub_resp.json::<StremioSubtitlesPayload>().await {
                    for item in sub_data.subtitles {
                        let Some(url) = item.url.filter(|u| is_valid_http_url(u)) else {
                            continue;
                        };
                        let lang = item.lang.as_deref().unwrap_or("eng");
                        let label = item.subtitle_file_name.as_deref().unwrap_or(lang);
                        let (code, name) = resolve_lang_meta(label, lang);
                        out.push((code, name, url));
                    }
                }
            }
            out
        };

        let os_rest_fut = async {
            let mut query_urls = Vec::new();
            if let Some(ref digits) = imdb_digits {
                if is_movie {
                    query_urls.push(format!("https://rest.opensubtitles.org/search/imdbid-{digits}"));
                    for lf in ["sublanguageid-ara", "sublanguageid-rus", "sublanguageid-spa", "sublanguageid-ind"] {
                        query_urls.push(format!("https://rest.opensubtitles.org/search/imdbid-{digits}/{lf}"));
                    }
                } else {
                    query_urls.push(format!(
                        "https://rest.opensubtitles.org/search/episode-{mapped_ep}/imdbid-{digits}/season-{mapped_season}"
                    ));
                    for lf in ["sublanguageid-ara", "sublanguageid-rus", "sublanguageid-spa", "sublanguageid-fra", "sublanguageid-ind"] {
                        query_urls.push(format!(
                            "https://rest.opensubtitles.org/search/episode-{mapped_ep}/imdbid-{digits}/season-{mapped_season}/{lf}"
                        ));
                    }
                }
            }
            let search_futs = query_urls.into_iter().map(|query_path| {
                let client = client.clone();
                async move {
                    let req = client
                        .get(&query_path)
                        .header("User-Agent", "TemporaryUserAgent")
                        .timeout(Duration::from_millis(2800));
                    if let Ok(resp) = req.send().await {
                        if let Ok(items) = resp.json::<Vec<OpenSubtitlesItem>>().await {
                            return items;
                        }
                    }
                    Vec::new()
                }
            });
            let mut all_items: Vec<OpenSubtitlesItem> = tokio::time::timeout(
                Duration::from_millis(3000),
                futures_util::future::join_all(search_futs),
            )
            .await
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();
            all_items.sort_by_key(|it| {
                let fmt_bonus: i64 = match it.sub_format.as_deref().unwrap_or("") {
                    "srt" | "vtt" => 10_000,
                    _ => 0,
                };
                let dl_cnt = it
                    .sub_downloads_cnt
                    .as_deref()
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                std::cmp::Reverse(dl_cnt.saturating_add(fmt_bonus))
            });
            all_items
        };

        let wyzie_fut = async {
            if let Some(ref key) = keys.wyzie {
                tokio::time::timeout(
                    Duration::from_millis(3000),
                    fetch_wyzie_subtitles(
                        client,
                        imdb_id.as_deref(),
                        tmdb_id.as_deref(),
                        mapped_season,
                        mapped_ep,
                        is_movie,
                        key,
                    ),
                )
                .await
                .unwrap_or_default()
            } else {
                Vec::new()
            }
        };

        let subdl_fut = async {
            if let Some(ref key) = keys.subdl {
                tokio::time::timeout(
                    Duration::from_millis(3000),
                    fetch_subdl_subtitles(
                        client,
                        imdb_id.as_deref(),
                        tmdb_id.as_deref(),
                        mapped_season,
                        mapped_ep,
                        is_movie,
                        key,
                    ),
                )
                .await
                .unwrap_or_default()
            } else {
                Vec::new()
            }
        };

        let (stremio_items, all_items, wyzie_items, subdl_items) =
            tokio::join!(stremio_fut, os_rest_fut, wyzie_fut, subdl_fut);
        Some((
            stremio_items,
            all_items,
            wyzie_items,
            subdl_items,
            imdb_digits,
            is_movie,
            mapped_season,
            mapped_ep,
            mapped_abs_ep,
            search_titles,
        ))
    };

    let (pipeline_res, jimaku_items) = tokio::join!(anizip_pipeline_fut, jimaku_fut);

    if let Some((
        stremio_items,
        all_items,
        wyzie_items,
        subdl_items,
        imdb_digits,
        is_movie,
        mapped_season,
        mapped_ep,
        mapped_abs_ep,
        search_titles,
    )) = pipeline_res
    {
        for (code, name, url) in stremio_items {
            push_candidate(code, name, url, SubtitleSource::ImdbExact, "OpenSubtitles");
        }

        let src_tier = if imdb_digits.is_some() {
            SubtitleSource::ImdbExact
        } else {
            SubtitleSource::ExternalVerified
        };

        for it in all_items {
            let fn_str = it.sub_file_name.as_deref().unwrap_or("");
            let Some(dl_url) = it.sub_download_link.filter(|u| is_valid_http_url(u)) else {
                continue;
            };
            let ok = if is_movie {
                imdb_digits.is_some()
                    || verify_external_subtitle_candidate(
                        imdb_digits.as_deref(),
                        1,
                        1,
                        1,
                        &search_titles,
                        it.series_imdb_parent.as_deref(),
                        it.id_movie_imdb.as_deref(),
                        Some("1"),
                        Some("1"),
                        it.movie_name.as_deref().or(it.movie_release_name.as_deref()),
                        fn_str,
                    )
            } else {
                verify_external_subtitle_candidate(
                    imdb_digits.as_deref(),
                    mapped_season,
                    mapped_ep,
                    mapped_abs_ep,
                    &search_titles,
                    it.series_imdb_parent.as_deref(),
                    it.id_movie_imdb.as_deref(),
                    it.series_season.as_deref(),
                    it.series_episode.as_deref(),
                    it.movie_name.as_deref().or(it.movie_release_name.as_deref()),
                    fn_str,
                )
            };
            if !ok {
                continue;
            }
            let lang_id = it.sub_language_id.as_deref().unwrap_or("eng");
            let (code, name) = resolve_lang_meta(fn_str, lang_id);
            push_candidate(code, name, dl_url, src_tier, "OpenSubtitles");
        }

        for (code, name, url) in wyzie_items {
            push_candidate(code, name, url, SubtitleSource::ImdbExact, "Wyzie");
        }
        for (code, name, url) in subdl_items {
            push_candidate(code, name, url, SubtitleSource::ImdbExact, "SubDL");
        }
    }

    for (code, name, url) in jimaku_items {
        push_candidate(code, name, url, SubtitleSource::ExternalVerified, "Jimaku");
    }

    prioritize_subtitles(&mut options);
    options
}

/// Download and cache a remote subtitle URL to ~/.cache/solus/subs/ and return the local path.
/// If the subtitle is already local or download fails, returns the input URL.
#[allow(dead_code)]
pub async fn ensure_cached_subtitle(
    client: &reqwest::Client,
    sub_url: &str,
    anime_id: i64,
    episode: u32,
    code: &str,
) -> String {
    if !sub_url.starts_with("http://") && !sub_url.starts_with("https://") {
        return sub_url.to_string();
    }

    let cache_dir = crate::config::Config::cache_dir()
        .map(|dir| dir.join("subs"))
        .unwrap_or_else(|_| std::env::temp_dir().join("solus-subs"));

    if std::fs::create_dir_all(&cache_dir).is_err() {
        return sub_url.to_string();
    }

    let clean_code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let ext = if sub_url.contains(".vtt") { "vtt" } else { "srt" };
    let filename = format!("{}_{}_{}.{}", anime_id, episode, if clean_code.is_empty() { "sub" } else { &clean_code }, ext);
    let file_path = cache_dir.join(&filename);

    if file_path.is_file() {
        if let Ok(metadata) = std::fs::metadata(&file_path) {
            if metadata.len() > 0 {
                return file_path.to_string_lossy().into_owned();
            }
        }
    }

    if let Ok(resp) = client.get(sub_url).timeout(Duration::from_secs(6)).send().await {
        if let Ok(bytes) = resp.bytes().await {
            if !bytes.is_empty()
                && std::fs::write(&file_path, &bytes).is_ok() {
                    return file_path.to_string_lossy().into_owned();
                }
        }
    }

    sub_url.to_string()
}

/// Backwards compatibility wrapper for subtitle detection.
#[allow(dead_code)]
pub async fn fetch_available_subtitles(
    anilist_id: i64,
    query_title: &str,
    episode: u32,
) -> Vec<SubtitleOption> {
    fetch_stream_info(anilist_id, query_title, episode, false).await.subtitles
}

/// Query AniList GraphQL for MyAnimeList ID (idMal)
async fn fetch_mal_id(client: &reqwest::Client, anilist_id: i64) -> Option<i64> {
    let query = r#"query($id: Int) { Media(id: $id) { idMal } }"#;
    let body = serde_json::json!({
        "query": query,
        "variables": { "id": anilist_id }
    });

    let resp = client
        .post("https://graphql.anilist.co")
        .json(&body)
        .send()
        .await
        .ok()?;

    let json: serde_json::Value = resp.json().await.ok()?;
    json.pointer("/data/Media/idMal")?.as_i64()
}

/// Fetch and parse stream info using MAL ID directly on ZokoAnime embed (`sub` + `hsub` concurrently),
/// returning `(StreamInfo, used_hardsub_fallback)`.
async fn fetch_stream_for_mal_with_mode(
    client: &reqwest::Client,
    mal_id: i64,
    episode: u32,
    is_dub: bool,
) -> Result<(StreamInfo, bool), ()> {
    let fetch_one = |mode_str: &'static str| {
        let client = client.clone();
        async move {
            let url = format!("https://zokoanime.video/stream/mal/{}/{}/{}", mal_id, episode, mode_str);
            let resp = client.get(&url).timeout(Duration::from_secs(5)).send().await.ok()?;
            let html = resp.text().await.ok()?;
            parse_stream_embed(&client, &html, is_dub).await.ok()
        }
    };

    if is_dub {
        return fetch_one("dub").await.map(|info| (info, false)).ok_or(());
    }

    let (sub_res, hsub_res) = tokio::join!(fetch_one("sub"), fetch_one("hsub"));
    if let Some(info) = sub_res {
        Ok((info, false))
    } else if let Some(info) = hsub_res {
        Ok((info, true))
    } else {
        Err(())
    }
}

#[allow(dead_code)]
/// Fetch and parse stream info using MAL ID directly on ZokoAnime embed (`sub` -> `hsub` fallback).
async fn fetch_stream_for_mal(
    client: &reqwest::Client,
    mal_id: i64,
    episode: u32,
    is_dub: bool,
) -> Result<StreamInfo, ()> {
    fetch_stream_for_mal_with_mode(client, mal_id, episode, is_dub)
        .await
        .map(|(info, _)| info)
}

#[allow(dead_code)]
/// Fallback: search HiAnime, find episode ID and embed
async fn fetch_stream_via_hianime(
    client: &reqwest::Client,
    query: &str,
    episode: u32,
    is_dub: bool,
) -> Result<StreamInfo, ()> {
    let all = fetch_all_hianime_providers(client, query, episode, is_dub).await;
    all.into_iter().next().map(|(i, _)| i).ok_or(())
}

async fn parse_stream_embed(
    client: &reqwest::Client,
    html: &str,
    is_dub: bool,
) -> Result<StreamInfo, ()> {
    let marker = "window.__P=\"";
    let start = html.find(marker).ok_or(())? + marker.len();
    let rest = &html[start..];
    let end = rest.find('"').ok_or(())?;
    let b64_blob = &rest[..end];

    let json_str = deobfuscate_blob(b64_blob).ok_or(())?;
    let parsed: serde_json::Value = serde_json::from_str(&json_str).map_err(|_| ())?;

    let master_url = parsed.get("src").and_then(|v| v.as_str()).map(|s| s.to_string());
    let subs = parsed.get("subtitles").and_then(|v| v.as_array());
    let subtitles = subs.map(|arr| map_subtitles(arr)).unwrap_or_else(|| vec![SubtitleOption::default_english()]);

    let mut qualities = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut ladder = None;
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    if let Some(ref m_url) = master_url {
        if let Ok(resp) = client
            .get(m_url)
            .header("Referer", "https://zokoanime.video/")
            .timeout(Duration::from_secs(5))
            .send()
            .await
        {
            if let Ok(text) = resp.text().await {
                let parsed_ladder = parse_m3u8_ladder(m_url, &text, 0, 0, is_dub, now_unix);
                qualities = parse_m3u8_qualities_for_mode(m_url, &text, is_dub);
                audio_tracks = parse_m3u8_audio_tracks(&text);
                ladder = Some(parsed_ladder);
            }
        }
        if qualities.is_empty() {
            qualities.push(QualityOption::simple("1080p", m_url.clone()));
        }
    }

    let mut providers = default_providers();
    if let Some(ref m_url) = master_url {
        if let Some(p0) = providers.get_mut(0) {
            p0.master_url = Some(m_url.clone());
        }
    }

    let dub_available = audio_tracks.iter().any(|t| !t.code.starts_with("jpn"));

    Ok(StreamInfo {
        master_url,
        qualities,
        subtitles,
        audio_tracks,
        providers,
        dub_available,
        ladder,
    })
}

fn deobfuscate_blob(blob_b64: &str) -> Option<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(blob_b64)
        .ok()?;

    let mut out = Vec::with_capacity(bytes.len());
    for (i, b) in bytes.iter().enumerate() {
        out.push(b ^ XOR_KEY[i % XOR_KEY.len()]);
    }

    String::from_utf8(out).ok()
}

pub fn resolve_lang_meta(label: &str, lang: &str) -> (String, String) {
    let l_lower = label.trim().to_lowercase();
    let lang_lower = if lang.trim().is_empty() {
        l_lower.clone()
    } else {
        lang.trim().to_lowercase().replace('_', "-")
    };
    let lang_base = lang_lower.split('-').next().unwrap_or(lang_lower.as_str());

    // Specific regional checks first
    if l_lower.contains("latin") || l_lower.contains("latam") || l_lower.contains("es-419") || lang_lower == "es-419" || lang_lower == "es-la" {
        return ("spa-419".to_string(), "Spanish (Latin America)".to_string());
    }
    if l_lower.contains("espana") || l_lower.contains("españa") || l_lower.contains("castilian") || l_lower.contains("castellano") || l_lower.contains("spain") || lang_lower == "es-es" {
        return ("spa-es".to_string(), "Spanish (Castilian/Spain)".to_string());
    }
    if l_lower.contains("brasil") || l_lower.contains("brazil") || lang_lower == "pt-br" || lang_lower == "br-pt" || lang_lower == "pob" || lang_lower.contains("brazil") {
        return ("por-br".to_string(), "Portuguese (Brazil)".to_string());
    }
    if l_lower.contains("portugal") || lang_lower == "pt-pt" {
        return ("por-pt".to_string(), "Portuguese (Portugal)".to_string());
    }
    if l_lower.contains("traditional") || lang_lower == "zht" || lang_lower == "zh-tw" || lang_lower == "zh-hant" || lang_lower == "zh-hk" {
        return ("zho-tw".to_string(), "Chinese (Traditional / 繁體中文)".to_string());
    }
    if lang_lower == "zh-cn" || lang_lower == "zh-hans" || lang_lower == "zh-bg" {
        return ("zho".to_string(), "Chinese (Simplified / 简体中文)".to_string());
    }

    // General language checks (match ISO-639-1/2 base subtag, full language names, and label hints)
    if l_lower.contains("arab") || l_lower.contains("العربية") || lang_base == "ar" || lang_base == "ara" || lang_lower.contains("arab") {
        ("ara".to_string(), "Arabic (العربية)".to_string())
    } else if l_lower.contains("russ") || l_lower.contains("русский") || lang_base == "ru" || lang_base == "rus" || lang_lower.contains("russ") {
        ("rus".to_string(), "Russian (Русский)".to_string())
    } else if l_lower.contains("hind") || l_lower.contains("हिन्दी") || lang_base == "hi" || lang_base == "hin" || lang_lower.contains("hind") {
        ("hin".to_string(), "Hindi (हिन्दी)".to_string())
    } else if l_lower.contains("indo") || l_lower.contains("bahasa indonesia") || lang_base == "id" || lang_base == "ind" || lang_lower.contains("indo") {
        ("ind".to_string(), "Indonesian (Bahasa Indonesia)".to_string())
    } else if l_lower.contains("urdu") || l_lower.contains("اردو") || lang_base == "ur" || lang_base == "urd" || lang_lower.contains("urdu") {
        ("urd".to_string(), "Urdu (اردو)".to_string())
    } else if l_lower.contains("engl") || lang_base == "en" || lang_base == "eng" || lang_lower.contains("engl") {
        ("eng".to_string(), "English".to_string())
    } else if l_lower.contains("span") || l_lower.contains("espanol") || l_lower.contains("español") || lang_base == "es" || lang_base == "spa" || lang_lower.contains("span") {
        ("spa".to_string(), "Spanish (Español)".to_string())
    } else if l_lower.contains("fren") || l_lower.contains("francais") || l_lower.contains("français") || lang_base == "fr" || lang_base == "fra" || lang_base == "fre" || lang_lower.contains("fren") {
        ("fra".to_string(), "French (Français)".to_string())
    } else if l_lower.contains("germ") || l_lower.contains("deutsch") || lang_base == "de" || lang_base == "ger" || lang_base == "deu" || lang_lower.contains("germ") {
        ("ger".to_string(), "German (Deutsch)".to_string())
    } else if l_lower.contains("ital") || lang_base == "it" || lang_base == "ita" || lang_lower.contains("ital") {
        ("ita".to_string(), "Italian (Italiano)".to_string())
    } else if l_lower.contains("port") || lang_base == "pt" || lang_base == "por" || lang_lower.contains("port") {
        ("por".to_string(), "Portuguese (Português)".to_string())
    } else if l_lower.contains("turk") || l_lower.contains("türk") || lang_base == "tr" || lang_base == "tur" || lang_lower.contains("turk") {
        ("tur".to_string(), "Turkish (Türkçe)".to_string())
    } else if l_lower.contains("viet") || l_lower.contains("việt") || lang_base == "vi" || lang_base == "vie" || lang_lower.contains("viet") {
        ("vie".to_string(), "Vietnamese (Tiếng Việt)".to_string())
    } else if l_lower.contains("japan") || l_lower.contains("日本語") || lang_base == "ja" || lang_base == "jpn" || lang_lower.contains("japan") {
        ("jpn".to_string(), "Japanese (日本語)".to_string())
    } else if l_lower.contains("chin") || l_lower.contains("mandarin") || l_lower.contains("中文") || lang_base == "zh" || lang_base == "zho" || lang_base == "chi" || lang_lower.contains("chin") {
        ("zho".to_string(), "Chinese (Simplified / 简体中文)".to_string())
    } else if l_lower.contains("kore") || l_lower.contains("한국어") || lang_base == "ko" || lang_base == "kor" || lang_lower.contains("kore") {
        ("kor".to_string(), "Korean (한국어)".to_string())
    } else if l_lower.contains("poli") || l_lower.contains("polsk") || lang_base == "pl" || lang_base == "pol" || lang_lower.contains("poli") {
        ("pol".to_string(), "Polish (Polski)".to_string())
    } else if l_lower.contains("thai") || l_lower.contains("ไทย") || lang_base == "th" || lang_base == "tha" || lang_lower.contains("thai") {
        ("tha".to_string(), "Thai (ไทย)".to_string())
    } else if l_lower.contains("dutc") || l_lower.contains("neder") || lang_base == "nl" || lang_base == "nld" || lang_base == "dut" || lang_lower.contains("dutc") {
        ("nld".to_string(), "Dutch (Nederlands)".to_string())
    } else if l_lower.contains("swed") || l_lower.contains("svensk") || lang_base == "sv" || lang_base == "swe" || lang_lower.contains("swed") {
        ("swe".to_string(), "Swedish (Svenska)".to_string())
    } else if l_lower.contains("gree") || l_lower.contains("ελλην") || lang_base == "el" || lang_base == "ell" || lang_base == "gre" || lang_lower.contains("gree") {
        ("ell".to_string(), "Greek (Ελληνικά)".to_string())
    } else if l_lower.contains("hebr") || l_lower.contains("עברי") || lang_base == "he" || lang_base == "heb" || lang_lower.contains("hebr") {
        ("heb".to_string(), "Hebrew (עברית)".to_string())
    } else if l_lower.contains("pers") || l_lower.contains("fars") || l_lower.contains("فارسی") || lang_base == "fa" || lang_base == "fas" || lang_base == "per" || lang_lower.contains("pers") || lang_lower.contains("fars") {
        ("fas".to_string(), "Persian (فارسی)".to_string())
    } else if l_lower.contains("taga") || l_lower.contains("fili") || lang_base == "tl" || lang_base == "tgl" || lang_base == "fil" {
        ("fil".to_string(), "Tagalog".to_string())
    } else if l_lower.contains("ukra") || l_lower.contains("україн") || lang_base == "uk" || lang_base == "ukr" || lang_lower.contains("ukra") {
        ("ukr".to_string(), "Ukrainian (Українська)".to_string())
    } else if l_lower.contains("czec") || l_lower.contains("češ") || lang_base == "cs" || lang_base == "ces" || lang_base == "cze" || lang_lower.contains("czec") {
        ("ces".to_string(), "Czech (Čeština)".to_string())
    } else if l_lower.contains("hung") || l_lower.contains("magy") || lang_base == "hu" || lang_base == "hun" || lang_lower.contains("hung") {
        ("hun".to_string(), "Hungarian (Magyar)".to_string())
    } else if l_lower.contains("roma") || l_lower.contains("româ") || lang_base == "ro" || lang_base == "ron" || lang_base == "rum" || lang_lower.contains("roma") {
        ("ron".to_string(), "Romanian (Română)".to_string())
    } else if l_lower.contains("dani") || l_lower.contains("dansk") || lang_base == "da" || lang_base == "dan" || lang_lower.contains("dani") {
        ("dan".to_string(), "Danish (Dansk)".to_string())
    } else if l_lower.contains("finn") || l_lower.contains("suom") || lang_base == "fi" || lang_base == "fin" || lang_lower.contains("finn") {
        ("fin".to_string(), "Finnish (Suomi)".to_string())
    } else if l_lower.contains("norw") || l_lower.contains("norsk") || lang_base == "no" || lang_base == "nor" || lang_lower.contains("norw") {
        ("nor".to_string(), "Norwegian (Norsk)".to_string())
    } else if l_lower.contains("mala") || l_lower.contains("melayu") || lang_base == "ms" || lang_base == "msa" || lang_base == "may" {
        ("msa".to_string(), "Malay (Bahasa Melayu)".to_string())
    } else if l_lower.contains("serb") || lang_base == "sr" || lang_base == "srp" || lang_base == "scc" || lang_lower.contains("serb") {
        ("srp".to_string(), "Serbian (Srpski)".to_string())
    } else if l_lower.contains("bulg") || lang_base == "bg" || lang_base == "bul" || lang_lower.contains("bulg") {
        ("bul".to_string(), "Bulgarian (Български)".to_string())
    } else if l_lower.contains("croat") || lang_base == "hr" || lang_base == "hrv" || lang_base == "scr" || lang_lower.contains("croat") {
        ("hrv".to_string(), "Croatian (Hrvatski)".to_string())
    } else if l_lower.contains("tami") || lang_base == "ta" || lang_base == "tam" || lang_lower.contains("tami") {
        ("tam".to_string(), "Tamil (தமிழ்)".to_string())
    } else if l_lower.contains("beng") || lang_base == "bn" || lang_base == "ben" || lang_lower.contains("beng") {
        ("ben".to_string(), "Bengali (বাংলা)".to_string())
    } else if l_lower.contains("malayalam") || lang_base == "ml" || lang_base == "mal" {
        ("mal".to_string(), "Malayalam (മലയാളം)".to_string())
    } else if l_lower.contains("alba") || lang_base == "sq" || lang_base == "alb" || lang_base == "sqi" || lang_lower.contains("alba") {
        ("sqi".to_string(), "Albanian (Shqip)".to_string())
    } else if l_lower.contains("slovak") || lang_base == "sk" || lang_base == "slk" || lang_base == "slo" || lang_lower.contains("slovak") {
        ("slk".to_string(), "Slovak (Slovenčina)".to_string())
    } else if l_lower.contains("sloven") || lang_base == "sl" || lang_base == "slv" || lang_lower.contains("sloven") {
        ("slv".to_string(), "Slovenian (Slovenščina)".to_string())
    } else {
        // Fallback: Never drop a valid subtitle track, but sanitize scraped anime filenames
        // (e.g. "That Time I Got Reincarnated as a Slime...") so the language picker stays clean.
        let code = if !lang_lower.is_empty() && lang_lower.len() <= 8 {
            lang_lower
        } else {
            let filtered: String = l_lower.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
            if filtered.is_empty() { "sub".to_string() } else { filtered }
        };
        let trimmed_label = label.trim();
        let looks_like_episode_title = trimmed_label.len() > 26
            && trimmed_label.split_whitespace().count() >= 4;
        let display_name = if !trimmed_label.is_empty() && !looks_like_episode_title {
            trimmed_label.to_string()
        } else if !lang.trim().is_empty() && lang.trim().len() <= 16 {
            lang.trim().to_string()
        } else {
            "External Sub".to_string()
        };
        (code, display_name)
    }
}

/// Normalize any user-facing language label or code into a standard 3-letter ISO-639-2 code
/// suitable for `ffmpeg -metadata:s:s:0 language=...` track tagging in MKV/MP4 containers.
pub fn iso639_2_for_lang(lang: &str) -> &'static str {
    let lower = lang.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return "und";
    }
    if lower.starts_with("en") || lower.contains("english") {
        "eng"
    } else if lower.starts_with("ar") || lower.contains("arab") || lang.contains("العربية") {
        "ara"
    } else if lower.starts_with("ru") || lower.contains("russ") || lang.contains("Русский") {
        "rus"
    } else if lower.starts_with("ja") || lower.starts_with("jp") || lower.contains("japan") {
        "jpn"
    } else if lower.starts_with("es") || lower.starts_with("sp") || lower.contains("span") || lower.contains("españ") {
        "spa"
    } else if lower.starts_with("fr") || lower.contains("fren") || lower.contains("franç") {
        "fra"
    } else if lower.starts_with("de") || lower.starts_with("ger") || lower.contains("germ") || lower.contains("deut") {
        "deu"
    } else if lower.starts_with("pt") || lower.starts_with("por") || lower.contains("portug") {
        "por"
    } else if lower.starts_with("id") || lower.starts_with("ind") || lower.contains("indon") {
        "ind"
    } else if lower.starts_with("it") || lower.contains("ital") {
        "ita"
    } else if lower.starts_with("tr") || lower.starts_with("tur") || lower.contains("turk") || lower.contains("türk") {
        "tur"
    } else if lower.starts_with("zh") || lower.starts_with("chi") || lower.starts_with("zho") || lower.contains("chin") {
        "zho"
    } else if lower.starts_with("vi") || lower.contains("viet") {
        "vie"
    } else if lower.starts_with("th") || lower.contains("thai") {
        "tha"
    } else if lower.starts_with("ko") || lower.contains("kore") {
        "kor"
    } else if lower.starts_with("pl") || lower.starts_with("pol") || lower.contains("poli") {
        "pol"
    } else if lower.starts_with("nl") || lower.starts_with("dut") || lower.starts_with("nld") || lower.contains("dutc") {
        "nld"
    } else if lower.starts_with("uk") || lower.contains("ukra") {
        "ukr"
    } else if lower.starts_with("he") || lower.contains("hebr") {
        "heb"
    } else if lower.starts_with("fa") || lower.starts_with("per") || lower.starts_with("fas") || lower.contains("pers") {
        "fas"
    } else {
        "und"
    }
}

fn map_subtitles(subs: &[serde_json::Value]) -> Vec<SubtitleOption> {
    let mut options = Vec::new();
    let mut seen_codes = HashSet::new();

    for s in subs {
        let label = s.get("label").and_then(|v| v.as_str()).unwrap_or("").trim();
        let lang = s.get("lang").and_then(|v| v.as_str()).unwrap_or("").trim();
        let src = s.get("src").and_then(|v| v.as_str()).unwrap_or("").trim();
        if src.is_empty() {
            continue;
        }

        let (code, name) = resolve_lang_meta(label, lang);

        if seen_codes.insert(code.clone()) {
            options.push(SubtitleOption {
                code,
                name: name.clone(),
                stream_label: if !label.is_empty() { label.to_string() } else { name },
                url: src.to_string(),
                source: SubtitleSource::StreamNative,
                mirror_urls: Vec::new(),
                provider_tag: Some("Native · 0ms".to_string()),
            });
        }
    }

    // Ensure English is first if present
    if let Some(pos) = options.iter().position(|o| o.code.starts_with("eng")) {
        let eng = options.remove(pos);
        options.insert(0, eng);
    } else {
        options.insert(0, SubtitleOption::default_english());
    }

    prioritize_subtitles(&mut options);

    options
}

/// Score HiAnime search cards against `AnimeSearchIdentity` and return the strongest matching numeric anime ID.
fn extract_best_anime_id_scored(html: &str, identity: &AnimeSearchIdentity) -> Option<String> {
    let mut best: Option<(i32, String)> = None;
    for part in html.split("film-name").skip(1) {
        let slice = slice_at_most_bytes(part, 0, 500);
        if let Some(href_idx) = slice.find("href=\"") {
            let after = &slice[href_idx + 6..];
            if let Some(end_idx) = after.find('"') {
                let url = &after[..end_idx];
                let slug = url.split('/').next_back().unwrap_or("");
                if let Some(last_dash) = slug.rfind('-') {
                    let id_part = &slug[last_dash + 1..];
                    if id_part.chars().all(|c| c.is_ascii_digit()) && !id_part.is_empty() {
                        let title = slice
                            .find('>')
                            .and_then(|gt| {
                                let after_gt = &slice[gt + 1..];
                                after_gt.find('<').map(|lt| after_gt[..lt].trim())
                            })
                            .unwrap_or(slug);
                        let score = score_candidate_title(title, identity)
                            .max(score_candidate_title(&slug[..last_dash], identity));
                        if best.as_ref().is_none_or(|(bs, _)| score > *bs) {
                            best = Some((score, id_part.to_string()));
                        }
                    }
                }
            }
        }
    }
    if let Some((score, id)) = best {
        if score >= 5 {
            return Some(id);
        }
    }
    extract_anime_id(html)
}

/// Fast direct MAL-ID lookup on MegaPlay (`/sub` + `/hsub` or `/dub`) without scraping HiAnime search.
async fn fetch_megaplay_direct_providers(
    client: &reqwest::Client,
    mal_id: i64,
    episode: u32,
    is_dub: bool,
) -> Vec<(StreamInfo, ProviderOption)> {
    let specs: Vec<(&str, &str, &str)> = if is_dub {
        vec![("dub", "megaplay_mal", "MegaPlay Direct")]
    } else {
        vec![
            ("sub", "megaplay_mal", "MegaPlay Direct"),
            ("hsub", "megaplay_hsub", "MegaPlay (Hardsub)"),
        ]
    };

    let futs = specs.into_iter().map(|(mode, pid, pname)| {
        let client = client.clone();
        async move {
            let embed_url = format!("https://megaplay.buzz/stream/mal/{mal_id}/{episode}/{mode}");
            let html = client
                .get(&embed_url)
                .header("Referer", "https://megaplay.buzz/")
                .timeout(Duration::from_secs(4))
                .send()
                .await
                .ok()?
                .text()
                .await
                .ok()?;
            let mut st_info = parse_megaplay_embed(&client, &embed_url, &html, is_dub).await.ok()?;
            let master = st_info.master_url.as_deref().filter(|u| !u.is_empty())?;
            if st_info.qualities.is_empty() {
                return None;
            }
            let probe_url = st_info
                .qualities
                .first()
                .map(|q| q.url.as_str())
                .filter(|u| !u.is_empty())
                .unwrap_or(master);
            let (ok, needs_proxy) = probe_hls_segment_health(&client, probe_url, "https://megaplay.buzz/").await;
            if !ok {
                return None;
            }
            for q in &mut st_info.qualities {
                q.needs_hls_proxy = needs_proxy;
            }
            let best_res = st_info.qualities.first().map(|q| q.label.clone());
            let prov = ProviderOption {
                id: pid.to_string(),
                name: pname.to_string(),
                server_label: pname.to_string(),
                master_url: Some(master.to_string()),
                qualities: st_info.qualities.clone(),
                subtitles: if mode == "hsub" {
                    Vec::new()
                } else {
                    st_info.subtitles.clone()
                },
                supports_sub: !is_dub,
                supports_dub: is_dub,
                is_verified: true,
                verified_res: best_res,
                referer: Some("https://megaplay.buzz/".to_string()),
                extra_http_headers: Vec::new(),
                needs_hls_proxy: needs_proxy,
                embedded_sub: if mode == "hsub" {
                    EmbeddedSubtitleKind::HardsubEn
                } else {
                    EmbeddedSubtitleKind::None
                },
            };
            Some((st_info, prov))
        }
    });

    futures_util::future::join_all(futs)
        .await
        .into_iter()
        .flatten()
        .collect()
}

/// Decode base64 `<option value="...">Label</option>` player tabs from a `9anime.org.lv` episode page.
pub fn parse_9anime_player_tabs(html: &str) -> Vec<(String, String)> {
    let mut tabs = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find("<option") {
        let abs = pos + rel;
        let tail = slice_at_most_bytes(html, abs, 900);
        if let Some(val_idx) = tail.find("value=\"") {
            let after_val = &tail[val_idx + 7..];
            if let Some(end_val) = after_val.find('"') {
                let raw_val = after_val[..end_val].trim();
                let label = tail[val_idx + 7 + end_val..]
                    .find('>')
                    .and_then(|gt| {
                        let after_gt = &tail[val_idx + 7 + end_val + gt + 1..];
                        after_gt.find("</option>").map(|lt| after_gt[..lt].trim().to_string())
                    })
                    .unwrap_or_default();
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(raw_val) {
                    if let Ok(decoded) = String::from_utf8(bytes) {
                        if let Some(src_idx) = decoded.find("src=\"")
                            .or_else(|| decoded.find("src='"))
                        {
                            let q = decoded.as_bytes()[src_idx + 4] as char;
                            let after_src = &decoded[src_idx + 5..];
                            if let Some(end_src) = after_src.find(q) {
                                let mut src = after_src[..end_src].trim().to_string();
                                if src.starts_with("//") {
                                    src = format!("https:{src}");
                                }
                                if src.starts_with("http://") || src.starts_with("https://") {
                                    tabs.push((label, src));
                                }
                            }
                        }
                    }
                }
            }
        }
        pos = abs + 7;
    }
    tabs
}

/// Extract the direct HLS `master.m3u8` URL embedded in a `vidmoly.biz` / `vidmoly.net` embed page.
pub fn parse_vidmoly_master_m3u8(html: &str) -> Option<String> {
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find("master.m3u8") {
        let abs = pos + rel;
        let prefix = &html[..abs];
        if let Some(http_idx) = prefix.rfind("https://").or_else(|| prefix.rfind("http://")) {
            let after_http = &html[http_idx..];
            let end_rel = after_http
                .find(|c: char| matches!(c, '"' | '\'' | '<' | '>' | ' ' | '\n' | '\r' | ')'))
                .unwrap_or(after_http.len());
            let candidate = after_http[..end_rel].trim();
            if candidate.contains(".m3u8") {
                return Some(candidate.to_string());
            }
        }
        pos = abs + 11;
    }
    None
}

async fn resolve_vidmoly_provider(
    client: &reqwest::Client,
    embed_url: &str,
    is_dub: bool,
) -> Option<(StreamInfo, ProviderOption)> {
    let embed_html = client
        .get(embed_url)
        .header("Referer", "https://9anime.org.lv/")
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    let master_url = parse_vidmoly_master_m3u8(&embed_html)?;
    let referer = if embed_url.contains("vidmoly.net") {
        "https://vidmoly.net/"
    } else {
        "https://vidmoly.biz/"
    };
    let m3u8_text = client
        .get(&master_url)
        .header("Referer", referer)
        .timeout(Duration::from_secs(4))
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    if !m3u8_text.contains("#EXTM3U") {
        return None;
    }
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let ladder = parse_m3u8_ladder(&master_url, &m3u8_text, 0, 0, is_dub, now_unix);
    let mut qualities = parse_m3u8_qualities_for_mode(&master_url, &m3u8_text, is_dub);
    if qualities.is_empty() {
        qualities.push(QualityOption::simple("900p", master_url.clone()));
    }
    let probe_url = qualities
        .first()
        .map(|q| q.url.as_str())
        .unwrap_or(&master_url);
    let (ok, needs_proxy) = probe_hls_segment_health(client, probe_url, referer).await;
    if !ok {
        return None;
    }
    for q in &mut qualities {
        q.needs_hls_proxy = needs_proxy;
    }
    let best_res = qualities.first().map(|q| q.label.clone());
    let info = StreamInfo {
        master_url: Some(master_url.clone()),
        qualities: qualities.clone(),
        subtitles: Vec::new(),
        audio_tracks: parse_m3u8_audio_tracks(&m3u8_text),
        providers: Vec::new(),
        dub_available: is_dub,
        ladder: Some(ladder),
    };
    let prov = ProviderOption {
        id: "vidmoly".to_string(),
        name: "Vidmoly Direct".to_string(),
        server_label: "Vidmoly".to_string(),
        master_url: Some(master_url),
        qualities,
        subtitles: Vec::new(),
        supports_sub: !is_dub,
        supports_dub: is_dub,
        is_verified: true,
        verified_res: best_res,
        referer: Some(referer.to_string()),
        extra_http_headers: Vec::new(),
        needs_hls_proxy: needs_proxy,
        embedded_sub: if is_dub {
            EmbeddedSubtitleKind::None
        } else {
            EmbeddedSubtitleKind::HardsubEn
        },
    };
    let _ = m3u8_has_embedded_subtitles(&m3u8_text);
    Some((info, prov))
}

/// Probe `9anime.org.lv` to harvest clean `Vidmoly Direct` (`vmpx.online`/`vmget.online`)
/// and fallback `HD-1`/`HD-2` MegaPlay streams.
async fn fetch_9anime_and_vidmoly_providers(
    client: &reqwest::Client,
    identity: &AnimeSearchIdentity,
    episode: u32,
    is_dub: bool,
) -> Vec<(StreamInfo, ProviderOption)> {
    let aliases = identity.ordered_aliases();
    let mut best_series: Option<(i32, String)> = None;

    for alias in aliases.iter().take(2) {
        let search_url = format!("https://9anime.org.lv/?s={}", urlencoding::encode(alias));
        let Ok(resp) = client.get(&search_url).timeout(Duration::from_secs(4)).send().await else {
            continue;
        };
        let Ok(html) = resp.text().await else {
            continue;
        };
        let mut pos = 0usize;
        while let Some(rel) = html[pos..].find("https://9anime.org.lv/anime/") {
            let abs = pos + rel;
            let rest = &html[abs..];
            let end_rel = rest.find('"').unwrap_or(0);
            if end_rel > 28 {
                let series_url = &rest[..end_rel];
                let slug = series_url
                    .trim_start_matches("https://9anime.org.lv/anime/")
                    .trim_end_matches('/');
                let is_dub_slug = slug.ends_with("-dub");
                if is_dub == is_dub_slug {
                    let clean_slug = slug.trim_end_matches("-dub");
                    let score = score_candidate_title(clean_slug, identity);
                    if best_series.as_ref().is_none_or(|(bs, _)| score > *bs) {
                        best_series = Some((score, slug.to_string()));
                    }
                }
                pos = abs + end_rel;
            } else {
                pos = abs + 28;
            }
        }
        if best_series.as_ref().is_some_and(|(s, _)| *s >= 25) {
            break;
        }
    }

    let Some((best_score, series_slug)) = best_series else {
        return Vec::new();
    };
    if best_score < 15 {
        return Vec::new();
    }

    let ep_url = format!("https://9anime.org.lv/{series_slug}-episode-{episode}/");
    let ep_html = match client.get(&ep_url).timeout(Duration::from_secs(4)).send().await {
        Ok(r) if r.status().is_success() => r.text().await.unwrap_or_default(),
        _ => String::new(),
    };
    if ep_html.is_empty() {
        return Vec::new();
    }

    let tabs = parse_9anime_player_tabs(&ep_html);
    let futs = tabs.into_iter().map(|(label, src_url)| {
        let client = client.clone();
        async move {
            if src_url.contains("vidmoly.") {
                return resolve_vidmoly_provider(&client, &src_url, is_dub).await;
            }
            if src_url.contains("gogoanime.me.uk/newplayer.php") {
                let sub_html = client
                    .get(&src_url)
                    .header("Referer", "https://9anime.org.lv/")
                    .timeout(Duration::from_secs(4))
                    .send()
                    .await
                    .ok()?
                    .text()
                    .await
                    .ok()?;
                let iframe_idx = sub_html.find("https://megaplay.buzz/")?;
                let after = &sub_html[iframe_idx..];
                let end_rel = after.find('"').or_else(|| after.find('\''))?;
                let mp_url = &after[..end_rel];
                let mp_html = client
                    .get(mp_url)
                    .header("Referer", "https://gogoanime.me.uk/")
                    .timeout(Duration::from_secs(4))
                    .send()
                    .await
                    .ok()?
                    .text()
                    .await
                    .ok()?;
                let mut st_info = parse_megaplay_embed(&client, mp_url, &mp_html, is_dub).await.ok()?;
                let master = st_info.master_url.as_deref().filter(|u| !u.is_empty())?;
                let probe_url = st_info.qualities.first().map(|q| q.url.as_str()).unwrap_or(master);
                let (ok, needs_proxy) = probe_hls_segment_health(&client, probe_url, "https://megaplay.buzz/").await;
                if !ok {
                    return None;
                }
                for q in &mut st_info.qualities {
                    q.needs_hls_proxy = needs_proxy;
                }
                let (pid, pname) = if label.eq_ignore_ascii_case("HD-2") {
                    ("hd2", "MegaPlay HD-2")
                } else {
                    ("hd1", "MegaPlay HD-1")
                };
                let best_res = st_info.qualities.first().map(|q| q.label.clone());
                let prov = ProviderOption {
                    id: pid.to_string(),
                    name: pname.to_string(),
                    server_label: label,
                    master_url: Some(master.to_string()),
                    qualities: st_info.qualities.clone(),
                    subtitles: st_info.subtitles.clone(),
                    supports_sub: !is_dub,
                    supports_dub: is_dub,
                    is_verified: true,
                    verified_res: best_res,
                    referer: Some("https://megaplay.buzz/".to_string()),
                    extra_http_headers: Vec::new(),
                    needs_hls_proxy: needs_proxy,
                    embedded_sub: EmbeddedSubtitleKind::None,
                };
                return Some((st_info, prov));
            }
            None
        }
    });

    futures_util::future::join_all(futs)
        .await
        .into_iter()
        .flatten()
        .collect()
}

fn extract_anime_id(html: &str) -> Option<String> {
    // Look for href="...-[0-9]+"
    for part in html.split("film-name") {
        if let Some(href_idx) = part.find("href=\"") {
            let after = &part[href_idx + 6..];
            if let Some(end_idx) = after.find('"') {
                let url = &after[..end_idx];
                let slug = url.split('/').next_back().unwrap_or("");
                if let Some(last_dash) = slug.rfind('-') {
                    let id_part = &slug[last_dash + 1..];
                    if id_part.chars().all(|c| c.is_ascii_digit()) && !id_part.is_empty() {
                        return Some(id_part.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Strict episode extraction — returns `None` if the requested episode does NOT exist on the provider.
fn extract_episode_id_strict(html: &str, ep_target: u32) -> Option<String> {
    let target_str = format!("data-number=\"{}\"", ep_target);
    for item in html.split("<a ") {
        if item.contains(&target_str) {
            if let Some(id_idx) = item.find("data-id=\"") {
                let after = &item[id_idx + 9..];
                if let Some(end_idx) = after.find('"') {
                    let id_str = &after[..end_idx];
                    if id_str.chars().all(|c| c.is_ascii_digit()) && !id_str.is_empty() {
                        return Some(id_str.to_string());
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
fn extract_episode_id(html: &str, ep_target: u32) -> Option<String> {
    extract_episode_id_strict(html, ep_target)
}

#[allow(dead_code)]
fn extract_zoko_embed_url(html: &str, is_dub: bool) -> Option<String> {
    let mode_attr = if is_dub { "data-type=\"dub\"" } else { "data-type=\"sub\"" };
    for server_block in html.split("server-item") {
        if server_block.contains("ZokoAnime") && server_block.contains(mode_attr) {
            if let Some(hash_idx) = server_block.find("data-hash=\"") {
                let after = &server_block[hash_idx + 11..];
                if let Some(end_idx) = after.find('"') {
                    let hash_b64 = &after[..end_idx];
                    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(hash_b64) {
                        if let Ok(url) = String::from_utf8(bytes) {
                            return Some(url);
                        }
                    }
                }
            }
        }
    }
    None
}

mod urlencoding {
    pub fn encode(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' || b == b'~' {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resolve_lang_meta_arabic() {
        let (code, name) = resolve_lang_meta("Arabic", "");
        assert_eq!(code, "ara");
        assert_eq!(name, "Arabic (العربية)");
    }

    #[test]
    fn test_resolve_lang_meta_spanish_variants() {
        let (code1, name1) = resolve_lang_meta("Spanish (- Espanol)", "");
        assert_eq!(code1, "spa");
        assert_eq!(name1, "Spanish (Español)");

        let (code2, name2) = resolve_lang_meta("Spanish (- Espanol (Latin American))", "");
        assert_eq!(code2, "spa-419");
        assert_eq!(name2, "Spanish (Latin America)");

        let (code3, name3) = resolve_lang_meta("Spanish (- Espanol(Espana))", "");
        assert_eq!(code3, "spa-es");
        assert_eq!(name3, "Spanish (Castilian/Spain)");
    }

    #[test]
    fn test_resolve_lang_meta_community_codes() {
        let (c_ar, n_ar) = resolve_lang_meta("ara", "");
        assert_eq!(c_ar, "ara");
        assert_eq!(n_ar, "Arabic (العربية)");

        let (c_pt, n_pt) = resolve_lang_meta("pob", "");
        assert_eq!(c_pt, "por-br");
        assert_eq!(n_pt, "Portuguese (Brazil)");

        let (c_ja, n_ja) = resolve_lang_meta("jpn", "");
        assert_eq!(c_ja, "jpn");
        assert_eq!(n_ja, "Japanese (日本語)");

        let (c_ru, n_ru) = resolve_lang_meta("rus", "");
        assert_eq!(c_ru, "rus");
        assert_eq!(n_ru, "Russian (Русский)");
    }

    #[test]
    fn test_map_subtitles_ensures_english_first() {
        let json = serde_json::json!([
            {"label": "Arabic", "src": "https://example.com/ar.vtt"},
            {"label": "English", "src": "https://example.com/en.vtt"},
            {"label": "French (- Francais(France))", "src": "https://example.com/fr.vtt"}
        ]);
        let options = map_subtitles(json.as_array().unwrap());
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].code, "eng");
        assert_eq!(options[0].lang_keyword(), "English");
        assert_eq!(options[1].code, "ara");
        assert_eq!(options[1].lang_keyword(), "Arabic");
        assert_eq!(options[2].code, "fra");
        assert_eq!(options[2].lang_keyword(), "French");
    }

    #[test]
    fn test_lang_keywords_for_ani_cli() {
        let opt_ara = SubtitleOption {
            code: "ara".to_string(),
            name: "Arabic (العربية)".to_string(),
            stream_label: "Arabic".to_string(),
            url: "https://example.com/ar.vtt".to_string(),
            source: SubtitleSource::StreamNative,
            mirror_urls: Vec::new(),
            provider_tag: None,
        };
        assert_eq!(opt_ara.lang_keyword(), "Arabic");

        let opt_spa = SubtitleOption {
            code: "spa-419".to_string(),
            name: "Spanish (Latin America)".to_string(),
            stream_label: "Spanish (- Latin American)".to_string(),
            url: "https://example.com/es.vtt".to_string(),
            source: SubtitleSource::StreamNative,
            mirror_urls: Vec::new(),
            provider_tag: None,
        };
        assert_eq!(opt_spa.lang_keyword(), "Spanish");
    }

    #[test]
    fn test_extract_episode_id_order_independent() {
        let html1 = r##"<a title="Episode 1" class="ssl-item ep-item" data-number="1" data-id="3086" href="#">"##;
        assert_eq!(extract_episode_id(html1, 1), Some("3086".to_string()));

        let html2 = r##"<a data-id="9999" data-number="2" class="ssl-item" href="#">"##;
        assert_eq!(extract_episode_id(html2, 2), Some("9999".to_string()));
        // Missing episodes MUST return None (no fallback to wrong episode!)
        assert_eq!(extract_episode_id_strict(html2, 99), None);
    }

    #[test]
    fn test_filter_verified_providers_removes_unavailable_sources() {
        let mut raw = default_providers();
        raw[0].master_url = Some("https://cdn.example.com/master.m3u8".into());
        raw[0].is_verified = true;
        // raw[1..4] have is_verified = false or master_url = None
        let filtered = filter_verified_providers(raw);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "zoko");
    }

    #[test]
    fn test_parse_m3u8_qualities_only_actual_resolutions() {
        let m3u8_jjk = "#EXTM3U\n#EXT-X-VERSION:4\n#EXT-X-STREAM-INF:BANDWIDTH=5300000,RESOLUTION=1920x1080\n1080/index.m3u8\n";
        let quals = parse_m3u8_qualities("https://cdn.example.com/stream/master.m3u8", m3u8_jjk);
        assert_eq!(quals.len(), 1);
        assert_eq!(quals[0].label, "1080p");
        assert_eq!(quals[0].url, "https://cdn.example.com/stream/1080/index.m3u8");

        let m3u8_multi = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=640x360\n360/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720\n720/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=5300000,RESOLUTION=1920x1080\n1080/index.m3u8\n";
        let quals_multi = parse_m3u8_qualities("https://cdn.example.com/stream/master.m3u8", m3u8_multi);
        assert_eq!(quals_multi.len(), 3);
        assert_eq!(quals_multi[0].label, "1080p");
        assert_eq!(quals_multi[1].label, "720p");
        assert_eq!(quals_multi[2].label, "360p");

        let m3u8_older = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1500000,RESOLUTION=1056x800\n800/index.m3u8\n";
        let quals_older = parse_m3u8_qualities("https://cdn.example.com/stream/master.m3u8", m3u8_older);
        assert_eq!(quals_older.len(), 1);
        assert_eq!(quals_older[0].label, "800p");
    }

    #[test]
    fn test_prioritize_subtitles_orders_core_languages_first() {
        let mut subs = vec![
            SubtitleOption { code: "spa".to_string(), name: "Spanish".to_string(), stream_label: "Spanish".to_string(), url: "spa.vtt".to_string(), source: SubtitleSource::StreamNative, mirror_urls: Vec::new(), provider_tag: None },
            SubtitleOption { code: "rus".to_string(), name: "Russian".to_string(), stream_label: "Russian".to_string(), url: "rus.srt".to_string(), source: SubtitleSource::StreamNative, mirror_urls: Vec::new(), provider_tag: None },
            SubtitleOption { code: "fre".to_string(), name: "French".to_string(), stream_label: "French".to_string(), url: "fre.vtt".to_string(), source: SubtitleSource::StreamNative, mirror_urls: Vec::new(), provider_tag: None },
            SubtitleOption { code: "eng".to_string(), name: "English".to_string(), stream_label: "English".to_string(), url: "eng.vtt".to_string(), source: SubtitleSource::StreamNative, mirror_urls: Vec::new(), provider_tag: None },
            SubtitleOption { code: "ind".to_string(), name: "Indonesian".to_string(), stream_label: "Indonesian".to_string(), url: "ind.srt".to_string(), source: SubtitleSource::StreamNative, mirror_urls: Vec::new(), provider_tag: None },
            SubtitleOption { code: "ara".to_string(), name: "Arabic".to_string(), stream_label: "Arabic".to_string(), url: "ara.vtt".to_string(), source: SubtitleSource::StreamNative, mirror_urls: Vec::new(), provider_tag: None },
        ];

        prioritize_subtitles(&mut subs);

        let codes: Vec<&str> = subs.iter().map(|s| s.code.as_str()).collect();
        assert_eq!(codes, vec!["eng", "ara", "rus", "ind", "spa", "fre"]);
    }

    #[test]
    fn test_matches_episode() {
        assert!(matches_episode("0", "[Para Exo] Serial Experiments Lain 01 [BD].ass", 1));
        assert!(!matches_episode("0", "[Para Exo] Serial Experiments Lain 02 [BD].ass", 1));
        assert!(matches_episode("0", "Serial.Experiments.Lain.Layer01.AR.srt", 1));
        assert!(matches_episode("0", "Welcome To The NHK - 01.ass", 1));
        assert!(!matches_episode("0", "Welcome To The NHK - 11.ass", 1));
        assert!(matches_episode("1", "random_filename.srt", 1));
        assert!(!matches_episode("2", "random_filename.srt", 1));
    }

    #[tokio::test]
    async fn test_fetch_external_subtitles_finds_arabic_for_lain() {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let subs = fetch_external_subtitles(&client, 339, "Serial Experiments Lain", 1).await;
        let has_ara = subs.iter().any(|s| s.code.starts_with("ara"));
        assert!(has_ara, "Expected Arabic subtitle for Serial Experiments Lain Ep 1");
    }

    #[tokio::test]
    async fn test_fetch_external_subtitles_finds_languages_for_nhk() {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let subs = fetch_external_subtitles(&client, 1210, "Welcome to the N.H.K", 1).await;
        let has_ara = subs.iter().any(|s| s.code.starts_with("ara"));
        let has_rus = subs.iter().any(|s| s.code.starts_with("rus"));
        assert!(has_ara || has_rus, "Expected Arabic or Russian subtitle for Welcome to the N.H.K Ep 1");
    }

    #[test]
    fn test_parse_m3u8_audio_tracks_and_prioritization() {
        let manifest = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aud",NAME="Spanish (Latin America)",LANGUAGE="es-419",DEFAULT=NO,AUTOSELECT=YES,URI="audio/es-419/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aud",NAME="English",LANGUAGE="en",DEFAULT=NO,AUTOSELECT=YES,URI="audio/eng/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aud",NAME="French (France)",LANGUAGE="fr",DEFAULT=NO,AUTOSELECT=YES,URI="audio/fra/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aud",NAME="Japanese",LANGUAGE="ja",DEFAULT=YES,AUTOSELECT=YES,URI="audio/jpn/index.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=5300000,RESOLUTION=1920x1080,AUDIO="aud"
1080/index.m3u8
"#;
        let tracks = parse_m3u8_audio_tracks(manifest);
        assert_eq!(tracks.len(), 4);
        assert_eq!(tracks[0].code, "jpn");
        assert!(tracks[0].is_default);
        assert_eq!(tracks[1].code, "eng");
        assert_eq!(tracks[2].code, "spa-419");
        assert_eq!(tracks[3].code, "fra");
    }

    #[test]
    fn test_parse_m3u8_ladder_and_two_step_downshift() {
        let manifest = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aud",NAME="Japanese",LANGUAGE="ja",DEFAULT=YES,URI="audio/jpn/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aud",NAME="English",LANGUAGE="en",DEFAULT=NO,URI="audio/eng/index.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=6400000,AVERAGE-BANDWIDTH=5600000,RESOLUTION=1920x1080,FRAME-RATE=60.000,CODECS="avc1.64002a",AUDIO="aud"
1080_60/index.m3u8?exp=2000000000
#EXT-X-STREAM-INF:BANDWIDTH=3400000,RESOLUTION=1920x1080,FRAME-RATE=23.976,CODECS="vp09.00.41.08",AUDIO="aud"
1080_24/index.m3u8?exp=2000000000
#EXT-X-STREAM-INF:BANDWIDTH=1800000,RESOLUTION=1280x720,FRAME-RATE=23.976,CODECS="av01.0.05M.08",AUDIO="aud"
720/index.m3u8?exp=2000000000
#EXT-X-STREAM-INF:BANDWIDTH=850000,RESOLUTION=854x480,FRAME-RATE=24.000,CODECS="avc1.4d401f",AUDIO="aud"
480/index.m3u8?exp=2000000000
"#;
        let ladder = parse_m3u8_ladder(
            "https://cdn.example.com/v1/master.m3u8",
            manifest,
            154587,
            12,
            false,
            1_900_000_000,
        );
        assert!(ladder.is_fresh(1_900_000_100));
        assert!(!ladder.is_fresh(1_900_000_700)); // > 600s TTL
        assert!(!ladder.is_fresh(1_999_999_950)); // < 120s before exp=2000000000
        assert_eq!(ladder.video_variants.len(), 4);
        assert_eq!(ladder.audio_variants.len(), 2);

        // Normal selects highest 1080p/60fps
        let best_full = ladder.select_best_variant(None, crate::config::NetworkMode::Normal).unwrap();
        assert_eq!(best_full.height, 1080);
        assert_eq!(best_full.fps_x10, 600);
        assert_eq!(best_full.tbr_kbps, 5600);

        // CongestedWifi clamps to <=720p and <=30fps
        let best_wifi = ladder.select_best_variant(None, crate::config::NetworkMode::CongestedWifi).unwrap();
        assert_eq!(best_wifi.height, 720);

        // Step 1 downshift from 1080p60 drops to 1080p24 first (same height, lower FPS & bitrate)
        let step1 = ladder.select_lower_tier(1080, 600, 5600).unwrap();
        assert_eq!(step1.height, 1080);
        assert_eq!(step1.fps_x10, 240);
        assert_eq!(step1.tbr_kbps, 3400);

        // Step 2 downshift from 1080p24 drops to 720p
        let step2 = ladder.select_lower_tier(1080, 240, 3400).unwrap();
        assert_eq!(step2.height, 720);
        assert_eq!(step2.tbr_kbps, 1800);

        // Step 3 drops to 480p
        let step3 = ladder.select_lower_tier(720, 240, 1800).unwrap();
        assert_eq!(step3.height, 480);

        // Bottom rung returns None
        assert!(ladder.select_lower_tier(480, 240, 850).is_none());

        // Audio URI resolution respects dub vs sub
        assert_eq!(
            ladder.audio_uri_for(step2, false).as_deref(),
            Some("https://cdn.example.com/v1/audio/jpn/index.m3u8")
        );
        assert_eq!(
            ladder.audio_uri_for(step2, true).as_deref(),
            Some("https://cdn.example.com/v1/audio/eng/index.m3u8")
        );
    }

    #[test]
    fn test_decrypt_megaplay_enc_roundtrip() {
        use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        type Aes256CbcEnc = cbc::Encryptor<aes::Aes256>;

        let payload = br#"{"file":"https://fetch.nexabloom.top/anime/abc/master.m3u8"}"#;
        let mut buf = vec![0u8; payload.len() + 32];
        buf[..payload.len()].copy_from_slice(payload);

        let mut key = [0u8; 32];
        key[..16].copy_from_slice(b"i?LMTAx0Q6,:}50U");
        let mut iv = [0u8; 16];
        iv.copy_from_slice(b"W0;27ToaUpl_P%'c");

        let ct = Aes256CbcEnc::new(&key.into(), &iv.into())
            .encrypt_padded_mut::<Pkcs7>(&mut buf, payload.len())
            .unwrap();
        let b64 = base64::engine::general_purpose::STANDARD
            .encode(ct)
            .replace('+', "-")
            .replace('/', "_")
            .trim_end_matches('=')
            .to_string();

        assert_eq!(
            decrypt_megaplay_enc(&b64).as_deref(),
            Some("https://fetch.nexabloom.top/anime/abc/master.m3u8")
        );
    }

    #[test]
    fn test_parse_animegg_video_sources() {
        let html = r#"videoSources = [{file: "/play/1/video.mp4?for=1", label: "360p"}, {file: "/play/2/video.mp4?for=2", label: "1080p"}];"#;
        let quals = parse_animegg_video_sources(html);
        assert_eq!(quals.len(), 2);
        assert_eq!(quals[0].label, "1080p");
        assert_eq!(quals[0].url, "https://www.animegg.org/play/2/video.mp4?for=2");
        assert_eq!(quals[1].label, "360p");
    }

    #[test]
    fn test_select_subtitle_index_with_english_fallback() {
        let subs = vec![
            SubtitleOption::none_option(),
            SubtitleOption::default_english(),
            SubtitleOption {
                code: "ara".into(),
                name: "Arabic".into(),
                stream_label: "Arabic".into(),
                url: "https://example.com/ar.vtt".into(),
                source: SubtitleSource::StreamNative,
                mirror_urls: Vec::new(),
                provider_tag: None,
            },
        ];
        assert_eq!(
            SubtitleOption::select_index_with_english_fallback(&subs, "Arabic"),
            (2, false)
        );
        // Preferred Spanish missing -> falls back to English at index 1 with fell_back=true
        assert_eq!(
            SubtitleOption::select_index_with_english_fallback(&subs, "Spanish"),
            (1, true)
        );
        assert_eq!(
            SubtitleOption::select_index_with_english_fallback(&subs, "none"),
            (0, false)
        );
    }

    #[test]
    fn test_megaplay_demuxed_audio_urls_ordered_by_mode() {
        let manifest = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac",NAME="English",DEFAULT=NO,AUTOSELECT=NO,LANGUAGE="en",URI="audio/en/index.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac",NAME="Japanese",DEFAULT=YES,AUTOSELECT=YES,LANGUAGE="ja",URI="audio/ja/index.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=5500000,RESOLUTION=1920x1080,AUDIO="aac"
index-f1.m3u8
"#;
        let sub_q = parse_m3u8_qualities_for_mode("https://fetch.nexabloom.top/a/master.m3u8", manifest, false);
        assert!(sub_q[0].has_demuxed_audio);
        assert_eq!(
            sub_q[0].audio_urls,
            vec![
                "https://fetch.nexabloom.top/a/audio/ja/index.m3u8",
                "https://fetch.nexabloom.top/a/audio/en/index.m3u8",
            ]
        );

        let dub_q = parse_m3u8_qualities_for_mode("https://fetch.nexabloom.top/a/master.m3u8", manifest, true);
        assert_eq!(
            dub_q[0].audio_urls,
            vec![
                "https://fetch.nexabloom.top/a/audio/en/index.m3u8",
                "https://fetch.nexabloom.top/a/audio/ja/index.m3u8",
            ]
        );

        // Muxed Zoko manifest -> has_demuxed_audio == false and empty audio_urls
        let zoko_m3u8 = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=5300000,RESOLUTION=1920x1080\n1080/index.m3u8\n";
        let zoko_q = parse_m3u8_qualities_for_mode("https://hls.dramahot.top/p/master.m3u8", zoko_m3u8, false);
        assert!(!zoko_q[0].has_demuxed_audio);
        assert!(zoko_q[0].audio_urls.is_empty());
    }

    #[test]
    fn test_score_candidate_title_rejects_ova_spinoff_and_matches_romaji_synonym() {
        let identity = AnimeSearchIdentity {
            anilist_id: 20605,
            mal_id: Some(22319),
            title_english: Some("Tokyo Ghoul".to_string()),
            title_romaji: "Tokyo Ghoul".to_string(),
            title_native: None,
            synonyms: vec!["Tokyo Kushu".to_string()],
            season_year: Some(2014),
            expected_episodes: Some(12),
            format: Some("TV".to_string()),
        };

        let s_main_romaji = score_candidate_title("/series/tokyo-kushu", &identity);
        let s_ova_jack = score_candidate_title("/series/tokyo-ghoul-jack", &identity);
        let s_sequel = score_candidate_title("/series/tokyo-ghoul-2nd-season", &identity);
        assert!(s_main_romaji > 50);
        assert!(s_ova_jack < 0, "Expected OVA slug negative score, got {s_ova_jack}");
        assert!(s_sequel < 0, "Expected sequel slug negative score, got {s_sequel}");
    }

    #[test]
    fn test_parse_animeheaven_html_extractors() {
        let search_html = r#"<div class='p1'><a href='anime.php?igr7m'><img src='img.jpg' alt='Tokyo Ghoul'></a>"#;
        let cands = parse_animeheaven_search_candidates(search_html);
        assert_eq!(cands, vec![("anime.php?igr7m".to_string(), "Tokyo Ghoul".to_string())]);

        let anime_html = r#"<a onclick='gatea( "da771e28ce0dd889bf882843a7cd07fe")' href='gate.php'><div class='trackep'><div class='watch2 bc'>1</div></div></a>"#;
        assert_eq!(
            parse_animeheaven_episode_gate_key(anime_html, 1).as_deref(),
            Some("da771e28ce0dd889bf882843a7cd07fe")
        );
        assert_eq!(parse_animeheaven_episode_gate_key(anime_html, 2), None);

        let gate_html = r#"<video><source src='https://ax.animeheaven.me/video.mp4?2c523c8cd9cc129bd13fc7407fa81220&eed805517af9a226eed805517af9a226'><source src='https://ct.animeheaven.me/video.mp4?abc&error'><source src='https://rk.animeheaven.me/video.mp4?abc&token=1'><source src='https://co.animeheaven.me/video.mp4?abc&token=2'></video>"#;
        let videos = parse_animeheaven_gate_videos_for_key(gate_html, Some("abc"));
        assert_eq!(videos.len(), 2);
        assert_eq!(videos[0], "https://co.animeheaven.me/video.mp4?abc&token=2");
        assert_eq!(videos[1], "https://rk.animeheaven.me/video.mp4?abc&token=1");
    }

    #[test]
    fn test_animeheaven_utf8_boundary_safety() {
        let padding = format!("{}{}", "x".repeat(200), "√".repeat(50));
        let search_html = format!("<div class='p1'><a href='anime.php?igr7m'><img src='i.jpg' alt='Tokyo Ghoul'>{padding}</a>");
        let cands = parse_animeheaven_search_candidates(&search_html);
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].0, "anime.php?igr7m");

        let padding_gate = "√".repeat(120);
        let anime_html = format!("<a onclick='gatea(\"deadbeef\")' href='gate.php'><div class='watch2'>1</div>{padding_gate}</a>");
        assert_eq!(parse_animeheaven_episode_gate_key(&anime_html, 1).as_deref(), Some("deadbeef"));
    }

    #[test]
    fn test_parse_9anime_tabs_and_vidmoly_m3u8() {
        let iframe_b64 = base64::engine::general_purpose::STANDARD.encode(r#"<iframe src="https://vidmoly.biz/embed-giz7ij75xqy3.html"></iframe>"#);
        let ep_html = format!(r#"<select><option value="{iframe_b64}">Omega</option></select>"#);
        let tabs = parse_9anime_player_tabs(&ep_html);
        assert_eq!(tabs, vec![("Omega".to_string(), "https://vidmoly.biz/embed-giz7ij75xqy3.html".to_string())]);

        let vidmoly_html = r#"sources: [{file:"https://prx-1566-ant-r.vmpx.online/hls2/02/02585/giz7ij75xqy3_,n,l,.urlset/master.m3u8?t=abc"}]"#;
        assert_eq!(
            parse_vidmoly_master_m3u8(vidmoly_html).as_deref(),
            Some("https://prx-1566-ant-r.vmpx.online/hls2/02/02585/giz7ij75xqy3_,n,l,.urlset/master.m3u8?t=abc")
        );
    }

    #[test]
    fn test_extract_best_anime_id_scored_prefers_exact_title() {
        let html = r#"
            <div class="film-name"><a href="/tokyo-ghoul-a-891">Tokyo Ghoul √A</a></div>
            <div class="film-name"><a href="/tokyo-ghoul-890">Tokyo Ghoul</a></div>
        "#;
        let id = AnimeSearchIdentity::from_query(20605, Some(22319), "Tokyo Ghoul");
        assert_eq!(extract_best_anime_id_scored(html, &id).as_deref(), Some("890"));
    }

    #[test]
    fn test_sort_providers_prefers_clean_for_arabic() {
        let mut provs = vec![
            ProviderOption {
                id: "vidmoly".into(),
                name: "Vidmoly Direct".into(),
                server_label: "Vidmoly".into(),
                master_url: Some("https://cdn.example/v.m3u8".into()),
                qualities: vec![],
                subtitles: vec![],
                supports_sub: true,
                supports_dub: false,
                is_verified: true,
                verified_res: Some("900p".into()),
                referer: None,
                extra_http_headers: Vec::new(),
                needs_hls_proxy: false,
                embedded_sub: EmbeddedSubtitleKind::HardsubEn,
            },
            ProviderOption {
                id: "zoko".into(),
                name: "ZokoAnime".into(),
                server_label: "ZokoAnime".into(),
                master_url: Some("https://cdn.example/z.m3u8".into()),
                qualities: vec![],
                subtitles: vec![],
                supports_sub: true,
                supports_dub: false,
                is_verified: true,
                verified_res: Some("1080p".into()),
                referer: None,
                extra_http_headers: Vec::new(),
                needs_hls_proxy: false,
                embedded_sub: EmbeddedSubtitleKind::None,
            },
        ];
        sort_providers_for_sub_lang(&mut provs, "ara");
        assert_eq!(provs[0].id, "zoko");
        assert_eq!(provs[1].id, "vidmoly");

        sort_providers_for_sub_lang(&mut provs, "eng");
        assert_eq!(provs[0].id, "vidmoly");
    }

    #[test]
    fn test_verify_external_subtitle_blocks_slime_s02e13_for_sword_s02e01() {
        let titles = vec![
            "Reincarnated as a Sword Season 2".to_string(),
            "Reincarnated as a Sword II".to_string(),
            "tenken s2".to_string(),
        ];

        // Real-world contamination case: Slime S02E13 MUST be rejected even with matching abs_ep=13
        assert!(!verify_external_subtitle_candidate(
            Some("15483602"),
            2,
            1,
            13,
            &titles,
            Some("9054364"), // Slime's parent IMDb
            None,
            Some("2"),
            Some("13"),
            Some("\"That Time I Got Reincarnated as a Slime\" The Visitor"),
            "[Judas] Tensei Shitara Slime Datta Ken - S02E13.ass",
        ));

        // Even WITHOUT IMDb ID, Slime S02E13 MUST be rejected by distinctive title anchor lock!
        assert!(!verify_external_subtitle_candidate(
            None,
            2,
            1,
            13,
            &titles,
            None,
            None,
            Some("2"),
            Some("13"),
            Some("\"That Time I Got Reincarnated as a Slime\" The Visitor"),
            "[Judas] Tensei Shitara Slime Datta Ken - S02E13.ass",
        ));

        // Season 1 Ep 1 of Sword MUST be rejected when searching Season 2 Ep 1!
        assert!(!verify_external_subtitle_candidate(
            Some("15483602"),
            2,
            1,
            13,
            &titles,
            Some("15483602"),
            None,
            Some("1"),
            Some("1"),
            Some("\"Reincarnated as a Sword\" Catgirl Meets Sword"),
            "[HiDive] Reincarnated as a Sword S01E01.ass",
        ));

        // Real Sword S02E01 MUST be accepted!
        assert!(verify_external_subtitle_candidate(
            Some("15483602"),
            2,
            1,
            13,
            &titles,
            Some("15483602"),
            None,
            Some("2"),
            Some("1"),
            Some("\"Reincarnated as a Sword\" Sora ni Ukanderu no wa Shima Deshita"),
            "Reincarnated as a Sword - S02E01.en.srt",
        ));
    }

    #[test]
    fn test_provider_ranking_demotes_throttled_cdn_even_with_fast_html_probe() {
        // Fast HTML scrape (300ms) on a severely throttled video CDN (69 KiB/s)
        record_provider_probe_result("zoko", 300, true);
        record_provider_cdn_speed("zoko", 69);

        // Slower API handshake (6500ms) on a high-throughput video CDN (2400 KiB/s)
        record_provider_probe_result("megaplay", 6500, true);
        record_provider_cdn_speed("megaplay", 2400);

        let megaplay_key = provider_speed_sort_key("megaplay_mal");
        let zoko_key = provider_speed_sort_key("zoko");
        assert!(
            megaplay_key < zoko_key,
            "Fast video CDN (MegaPlay) must rank ahead of throttled 69 KiB/s CDN (Zoko): {:?} vs {:?}",
            megaplay_key,
            zoko_key
        );
    }

    #[test]
    fn test_sanitize_subtitle_search_title_strips_decorative_symbols() {
        assert_eq!(sanitize_subtitle_search_title("Lovely★Complex"), "Lovely Complex");
        assert_eq!(sanitize_subtitle_search_title("K-ON!♪ ★ Special☆"), "K-ON! Special");
        assert_eq!(sanitize_subtitle_search_title("Hunter×Hunter"), "Hunter Hunter");
    }

    #[test]
    fn test_tier2_subtitle_json_parsers() {
        let wyzie = serde_json::json!([
            {"url": "https://sub.wyzie.io/dl/1.srt", "language": "ar", "display": "Arabic"},
            {"url": "https://sub.wyzie.io/dl/2.vtt", "language": "en", "display": "English"}
        ]);
        let w = parse_wyzie_json(&wyzie);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].0, "ara");
        assert_eq!(w[0].2, "https://sub.wyzie.io/dl/1.srt");

        let subdl = serde_json::json!({
            "status": true,
            "subtitles": [
                {"url": "/subtitle/12345.zip", "lang": "AR", "release_name": "Lovely.Complex.E01.Arabic"}
            ]
        });
        let s = parse_subdl_json(&subdl);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].0, "ara");
        assert_eq!(s[0].2, "https://dl.subdl.com/subtitle/12345.zip");

        let jimaku = serde_json::json!([
            {"name": "Lovely.Complex.01.ass", "url": "https://jimaku.cc/dl/ep1.ass"},
            {"name": "readme.txt", "url": "https://jimaku.cc/dl/readme.txt"}
        ]);
        let j = parse_jimaku_files_json(&jimaku);
        assert_eq!(j.len(), 1);
        assert_eq!(j[0].2, "https://jimaku.cc/dl/ep1.ass");
    }

    #[test]
    fn test_audit_regressions_subdl_jimaku_and_lang_meta() {
        // SubDL full language name + torrent release_name with misleading substrings + season pack deprioritized
        let subdl = serde_json::json!({
            "status": true,
            "subtitles": [
                {
                    "url": "/subtitle/season-pack.zip",
                    "lang": "english",
                    "language": "EN",
                    "full_season": true,
                    "release_name": "Romance.Behind.The.Window.S01.1080p"
                },
                {
                    "url": "/subtitle/ep1.zip",
                    "lang": "arabic",
                    "language": "AR",
                    "episode_from": 1,
                    "episode_end": 1,
                    "release_name": "Hospital.Report.S01E01.BluRay"
                },
                {
                    "url": "/etc/passwd",
                    "lang": "english",
                    "language": "EN"
                }
            ]
        });
        let s = parse_subdl_json(&subdl);
        assert_eq!(s[0].0, "ara", "single-ep Arabic must rank first and not be hijacked by 'Hospital'/'Report'");
        assert_eq!(s[0].2, "https://dl.subdl.com/subtitle/ep1.zip");
        assert_eq!(s[1].0, "eng", "full-season pack must sort after single-ep entries");

        // Jimaku title words like 'Persona' or 'Romance' must stay Japanese unless explicit lang tag exists
        let jimaku = serde_json::json!([
            {"name": "Persona.5.Romance.01.ass", "url": "https://jimaku.cc/dl/p5.ass"},
            {"name": "Persona.5.01.en.srt", "url": "https://jimaku.cc/dl/p5.en.srt"},
            {"name": "evil.srt", "url": "/etc/passwd"}
        ]);
        let j = parse_jimaku_files_json(&jimaku);
        assert_eq!(j.len(), 2, "non-HTTP URLs must be rejected");
        assert_eq!(j[0].0, "jpn");
        assert_eq!(j[1].0, "eng");

        // BCP-47 regional tags, 2-letter codes, and Slovak vs Slovenian
        assert_eq!(resolve_lang_meta("", "pt-BR").0, "por-br");
        assert_eq!(resolve_lang_meta("", "zh-TW").0, "zho-tw");
        assert_eq!(resolve_lang_meta("", "en-US").0, "eng");
        assert_eq!(resolve_lang_meta("", "ar-SA").0, "ara");
        assert_eq!(resolve_lang_meta("Slovak", "sk").0, "slk");
        assert_eq!(resolve_lang_meta("Slovenian", "sl").0, "slv");
        assert_eq!(resolve_lang_meta("", "sr").0, "srp");
    }

    #[test]
    fn test_animeheaven_rejects_bot_decoy_urls() {
        let gate_html = r#"<video><source src='https://ct.animeheaven.me/video.mp4?abc123&bot'><source src='https://ci.animeheaven.me/video.mp4?abc123&token=ok'></video>"#;
        let videos = parse_animeheaven_gate_videos_for_key(gate_html, Some("abc123"));
        assert_eq!(videos, vec!["https://ci.animeheaven.me/video.mp4?abc123&token=ok"]);
    }

    #[test]
    fn test_html_error_detector_allows_mpegts_and_rejects_html() {
        let mut ts_packet = vec![0x47, 0x40, 0x00, 0x10];
        ts_packet.extend_from_slice(b"error_inside_binary_payload");
        assert!(!is_html_or_text_error_payload(&ts_packet));
        assert!(is_html_or_text_error_payload(b"<!DOCTYPE html><html>403</html>"));
        assert!(is_html_or_text_error_payload(b"{\"error\":\"expired\"}"));
    }

    #[test]
    fn test_reset_provider_cooldowns_clears_failure_state() {
        for _ in 0..5 {
            record_provider_probe_result("test_cooldown_fam", 3000, false);
        }
        assert!(provider_in_cooldown("test_cooldown_fam"));
        reset_provider_cooldowns();
        assert!(!provider_in_cooldown("test_cooldown_fam"));
    }

    #[test]
    fn test_stream_load_progress_math_monotonic_and_complete() {
        assert_eq!(compute_provider_pct(0, 6), 0);
        assert_eq!(compute_provider_pct(1, 6), 16);
        assert_eq!(compute_provider_pct(2, 6), 33); // e.g. MAL skipped (+2)
        assert_eq!(compute_provider_pct(3, 6), 50);
        assert_eq!(compute_provider_pct(6, 6), 100);
        assert_eq!(compute_provider_pct(9, 6), 100);

        // Scanning: provider scan up to 15%, external subs adds +25% (max 40%)
        assert_eq!(compute_sub_pct(0, 6, false, SubLoadStage::Scanning, false, 0, 0), 0);
        assert_eq!(compute_sub_pct(6, 6, false, SubLoadStage::Scanning, false, 0, 0), 15);
        assert_eq!(compute_sub_pct(6, 6, true, SubLoadStage::Scanning, false, 0, 0), 40);
        // Verifying: before anchor = 40%, anchor ready = 50%, half tracks = 75%, all tracks = 100%
        assert_eq!(compute_sub_pct(6, 6, true, SubLoadStage::Verifying, false, 0, 10), 40);
        assert_eq!(compute_sub_pct(6, 6, true, SubLoadStage::Verifying, true, 0, 10), 50);
        assert_eq!(compute_sub_pct(6, 6, true, SubLoadStage::Verifying, true, 5, 10), 75);
        assert_eq!(compute_sub_pct(6, 6, true, SubLoadStage::Verifying, true, 10, 10), 100);
        assert_eq!(compute_sub_pct(0, 6, false, SubLoadStage::Ready, false, 0, 0), 100);
        assert_eq!(PROVIDER_PROBE_TOTAL, 8);
        assert_eq!(compute_provider_pct(4, PROVIDER_PROBE_TOTAL), 50);
        assert_eq!(compute_provider_pct(8, PROVIDER_PROBE_TOTAL), 100);
    }

    #[test]
    fn test_anizone_search_and_episode_json_parsing() {
        let search_html = r#"<script>init(JSON.parse('[{\u0022slug\u0022:\u0022mdkytdqp\u0022,\u0022main_title\u0022:\u0022Sousou no Frieren\u0022,\u0022title_list\u0022:{\u00221\u0022:\u0022Frieren: Beyond Journey`s End\u0022,\u00228\u0022:\u0022\\u846c\\u9001\\u306e\\u30d5\\u30ea\\u30fc\\u30ec\\u30f3\u0022},\u0022type\u0022:\u0022TV Series\u0022}]'))</script>"#;
        let cands = parse_anizone_search_candidates(search_html);
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].slug, "mdkytdqp");
        assert_eq!(cands[0].main_title, "Sousou no Frieren");
        assert!(cands[0].all_titles.iter().any(|t| t.contains("Frieren: Beyond")));
        assert!(cands[0].all_titles.iter().any(|t| t.contains("葬送のフリーレン")));

        let ep_html = r#"<script>mkPlayer(JSON.parse('{\u0022src\u0022:\u0022https:\\\/\\\/seiryuu.vid-cdn.xyz\\\/abc\\\/master.m3u8\u0022,\u0022subtitles\u0022:[{\u0022title\u0022:\u0022English (CC)\u0022,\u0022format\u0022:\u0022ass\u0022,\u0022language\u0022:\u0022en\u0022,\u0022default\u0022:false,\u0022file\u0022:\u0022https:\\\/\\\/seiryuu.vid-cdn.xyz\\\/abc\\\/4_en.ass\u0022},{\u0022title\u0022:\u0022English (US)\u0022,\u0022format\u0022:\u0022ass\u0022,\u0022language\u0022:\u0022en\u0022,\u0022default\u0022:true,\u0022file\u0022:\u0022https:\\\/\\\/seiryuu.vid-cdn.xyz\\\/abc\\\/3_en.ass\u0022},{\u0022title\u0022:\u0022Arabic (Saudi Arabia)\u0022,\u0022format\u0022:\u0022ass\u0022,\u0022language\u0022:\u0022ar\u0022,\u0022default\u0022:false,\u0022file\u0022:\u0022https:\\\/\\\/seiryuu.vid-cdn.xyz\\\/abc\\\/0_ar.ass\u0022}]}'))</script>"#;
        let (src, subs) = parse_anizone_episode_player(ep_html).expect("should parse AniZone player");
        assert_eq!(src, "https://seiryuu.vid-cdn.xyz/abc/master.m3u8");
        let en = subs.iter().find(|s| s.code == "eng").expect("English track");
        assert_eq!(en.url, "https://seiryuu.vid-cdn.xyz/abc/3_en.ass", "non-CC default English should be primary");
        assert!(subs.iter().any(|s| s.code == "ara" && s.url.ends_with("0_ar.ass")));
    }

    #[test]
    fn test_animeonsen_cookie_decode_and_mpd_parsing() {
        // Encode "eyJhbGciOiJSUzI1NiJ9" shifted by -1 per char, then base64 + percent-encoded '='
        let target_jwt = "eyJhbGciOiJSUzI1NiJ9.payload_test";
        let shifted_down: String = target_jwt
            .chars()
            .map(|c| char::from_u32(c as u32 - 1).unwrap())
            .collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(shifted_down.as_bytes());
        let cookie_val = b64.replace('=', "%3D");
        assert_eq!(
            decode_animeonsen_session_cookie(&cookie_val).as_deref(),
            Some(target_jwt)
        );

        let mpd_xml = r#"<?xml version="1.0"?><MPD><Period><AdaptationSet contentType="audio"><Representation id="1" mimeType="audio/mp4" bandwidth="128000"><SegmentTemplate initialization="audio_init$RepresentationID$.m4s" /></Representation></AdaptationSet><AdaptationSet contentType="video"><Representation id="0" mimeType="video/mp4" width="1280" height="720" bandwidth="1500000"><SegmentTemplate initialization="stream_init$RepresentationID$.m4s" /></Representation></AdaptationSet></Period></MPD>"#;
        let (quals, init_seg) = parse_dash_mpd_qualities(
            "https://cdn.animeonsen.xyz/video/mp4-dash/abc/1/manifest.mpd",
            mpd_xml,
        );
        assert_eq!(quals.len(), 1);
        assert_eq!(quals[0].label, "720p");
        assert_eq!(quals[0].height, Some(720));
        assert_eq!(quals[0].tbr_kbps, Some(1500));
        assert_eq!(
            init_seg.as_deref(),
            Some("https://cdn.animeonsen.xyz/video/mp4-dash/abc/1/stream_init0.m4s")
        );
        assert_eq!(resolve_lang_meta("", "ar-ME").0, "ara");
        assert_eq!(resolve_lang_meta("", "es-LA").0, "spa-419");
        assert_eq!(provider_family_key("anizone"), "anizone");
        assert_eq!(provider_family_key("animeonsen"), "animeonsen");
        assert_eq!(provider_family_from_referer("https://anizone.to/"), Some("anizone"));
        assert_eq!(provider_family_from_referer("https://www.animeonsen.xyz/"), Some("animeonsen"));
    }

    #[tokio::test]
    #[ignore]
    async fn test_live_anizone_and_animeonsen_resolve_frieren_ep1() {
        let client = build_http_client(false, 12);
        let identity = AnimeSearchIdentity {
            anilist_id: 154587,
            mal_id: Some(52991),
            title_english: Some("Frieren: Beyond Journey's End".to_string()),
            title_romaji: "Sousou no Frieren".to_string(),
            title_native: Some("葬送のフリーレン".to_string()),
            synonyms: vec!["Frieren".to_string()],
            season_year: Some(2023),
            expected_episodes: Some(28),
            format: Some("TV".to_string()),
        };

        let (az_sub, az_dub, ao_sub) = tokio::join!(
            fetch_anizone_provider(&client, &identity, 1, false),
            fetch_anizone_provider(&client, &identity, 1, true),
            fetch_animeonsen_provider(&client, &identity, 1, false),
        );

        let (az_info, az_prov) = az_sub.expect("AniZone Sub should resolve Frieren Ep 1");
        println!(
            "LIVE AniZone Sub: res={:?} quals={} subs={} dub_avail={}",
            az_prov.verified_res,
            az_prov.qualities.len(),
            az_info.subtitles.len(),
            az_prov.supports_dub
        );
        assert!(az_prov.is_verified);
        assert!(!az_prov.qualities.is_empty());
        assert!(az_info.subtitles.iter().any(|s| s.code == "eng"));
        assert!(az_info.subtitles.iter().any(|s| s.code == "ara"));

        let (_, az_dub_prov) = az_dub.expect("AniZone Dub should resolve Frieren Ep 1");
        println!(
            "LIVE AniZone Dub: res={:?} audio_urls={:?}",
            az_dub_prov.verified_res,
            az_dub_prov.qualities.first().map(|q| &q.audio_urls)
        );
        assert!(az_dub_prov.supports_dub);

        let (ao_info, ao_prov) = ao_sub.expect("AnimeOnsen Sub should resolve Frieren Ep 1");
        println!(
            "LIVE AnimeOnsen Sub: res={:?} quals={} subs={} headers={}",
            ao_prov.verified_res,
            ao_prov.qualities.len(),
            ao_info.subtitles.len(),
            ao_prov.extra_http_headers.len()
        );
        assert!(ao_prov.is_verified);
        assert!(!ao_prov.extra_http_headers.is_empty());
        assert!(ao_info.subtitles.iter().any(|s| s.code == "eng"));
        assert!(ao_info.subtitles.iter().any(|s| s.code == "ara"));
    }
}
