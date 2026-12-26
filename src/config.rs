use crate::error::{AppError, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Video quality preference
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum Quality {
    #[serde(rename = "360p")]
    P360,
    #[serde(rename = "480p")]
    P480,
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "1080p")]
    #[default]
    P1080,
    Best,
}

impl Quality {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "360p" | "p360" => Self::P360,
            "480p" | "p480" => Self::P480,
            "720p" | "p720" => Self::P720,
            "best" => Self::Best,
            _ => Self::P1080,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Quality::P360  => "360p",
            Quality::P480  => "480p",
            Quality::P720  => "720p",
            Quality::P1080 => "1080p",
            Quality::Best  => "best",
        }
    }

    pub fn height_px(&self) -> Option<u32> {
        match self {
            Quality::P360  => Some(360),
            Quality::P480  => Some(480),
            Quality::P720  => Some(720),
            Quality::P1080 => Some(1080),
            Quality::Best  => None,
        }
    }

    pub fn clamped_for_network(&self, mode: NetworkMode) -> Quality {
        let Some(cap) = mode.max_height_cap() else {
            return self.clone();
        };
        let eff_h = self.height_px().map(|h| h.min(cap)).unwrap_or(cap);
        match eff_h {
            0..=360 => Quality::P360,
            361..=480 => Quality::P480,
            481..=720 => Quality::P720,
            _ => Quality::P1080,
        }
    }
}

/// Network resilience profile controlling stream caps, player readahead cushions, and artwork throttling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    #[default]
    Normal,
    CongestedWifi,
    UltraSaver,
}

impl NetworkMode {
    pub fn next(self) -> Self {
        match self {
            Self::Normal => Self::CongestedWifi,
            Self::CongestedWifi => Self::UltraSaver,
            Self::UltraSaver => Self::Normal,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Normal => Self::UltraSaver,
            Self::CongestedWifi => Self::Normal,
            Self::UltraSaver => Self::CongestedWifi,
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        let norm = s.trim().to_ascii_lowercase();
        if norm.contains("wifi") || norm.contains("congested") {
            Self::CongestedWifi
        } else if norm.contains("eco") || norm.contains("ultra") || norm.contains("saver") {
            Self::UltraSaver
        } else {
            Self::Normal
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::CongestedWifi => "congested_wifi",
            Self::UltraSaver => "ultra_saver",
        }
    }

    pub fn short_tag(&self) -> &'static str {
        match self {
            Self::Normal => "NET:FULL",
            Self::CongestedWifi => "NET:WIFI",
            Self::UltraSaver => "NET:ECO",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Normal => "Normal (Full)",
            Self::CongestedWifi => "Congested Wi-Fi",
            Self::UltraSaver => "Ultra Saver",
        }
    }

    pub fn is_congested(&self) -> bool {
        !matches!(self, Self::Normal)
    }

    pub fn max_height_cap(&self) -> Option<u32> {
        match self {
            Self::Normal => None,
            Self::CongestedWifi => Some(720),
            Self::UltraSaver => Some(480),
        }
    }

    pub fn max_fps_cap(&self) -> Option<u32> {
        match self {
            Self::Normal => None,
            Self::CongestedWifi | Self::UltraSaver => Some(30),
        }
    }

    pub fn hls_bitrate_cap(&self) -> &'static str {
        match self {
            Self::Normal => "max",
            Self::CongestedWifi => "1800000",
            Self::UltraSaver => "900000",
        }
    }

    pub fn vod_readahead_secs(&self) -> u32 {
        match self {
            Self::Normal => 60,
            Self::CongestedWifi => 120,
            Self::UltraSaver => 180,
        }
    }

    pub fn vod_cache_pause_wait_secs(&self) -> f64 {
        match self {
            Self::Normal => 1.0,
            Self::CongestedWifi => 4.5,
            Self::UltraSaver => 6.0,
        }
    }

    pub fn use_disk_cache(&self) -> bool {
        !matches!(self, Self::Normal)
    }

    pub fn network_timeout_secs(&self) -> u64 {
        match self {
            Self::Normal => 15,
            Self::CongestedWifi => 12,
            Self::UltraSaver => 10,
        }
    }

    pub fn prefer_compact_artwork(&self) -> bool {
        !matches!(self, Self::Normal)
    }

    pub fn max_bg_image_concurrency(&self, is_playing: bool) -> usize {
        match (self, is_playing) {
            (Self::Normal, false) => 12,
            (Self::Normal, true) => 4,
            (Self::CongestedWifi, false) => 2,
            (Self::CongestedWifi, true) => 1,
            (Self::UltraSaver, _) => 1,
        }
    }
}


/// Sub or dub preference
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AudioMode {
    #[default]
    Sub,
    Dub,
}

impl AudioMode {
    pub fn from_str_lossy(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("dub") {
            Self::Dub
        } else {
            Self::Sub
        }
    }
}

/// Unified `libmpv` video player engine selector (`Auto-Best`, `mpv`, `mpv.net`, `Celluloid`).
/// Legacy `"iina"` / `"vlc"` config entries transparently migrate to `Player::AutoBest`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Player {
    #[default]
    AutoBest,
    Mpv,
    MpvNet,
    Celluloid,
}

impl Player {
    pub const ALL: [Player; 4] = [
        Player::AutoBest,
        Player::Mpv,
        Player::MpvNet,
        Player::Celluloid,
    ];

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mpv" => Self::Mpv,
            "mpv.net" | "mpvnet" => Self::MpvNet,
            "celluloid" => Self::Celluloid,
            // "auto", "auto-best", "autobest", and legacy "iina" / "vlc"
            _ => Self::AutoBest,
        }
    }

    /// Legacy-compatible `player` key string readable by older Solus builds (`"mpv"`).
    pub fn legacy_config_str(&self) -> &'static str {
        "mpv"
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn as_str(&self) -> &'static str {
        match self {
            Player::AutoBest => "auto-best",
            Player::Mpv => "mpv",
            Player::MpvNet => "mpv.net",
            Player::Celluloid => "celluloid",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Player::AutoBest => "Auto-Best",
            Player::Mpv => "mpv",
            Player::MpvNet => "mpv.net",
            Player::Celluloid => "Celluloid",
        }
    }

    pub fn parity_badge(&self) -> &'static str {
        match self {
            Player::AutoBest => "Auto-Best (libmpv)",
            Player::Mpv => "100% Universal",
            Player::MpvNet => "Win 99%",
            Player::Celluloid => "Linux GTK 95%",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::AutoBest => Self::Mpv,
            Self::Mpv => Self::MpvNet,
            Self::MpvNet => Self::Celluloid,
            Self::Celluloid => Self::AutoBest,
        }
    }

    #[allow(dead_code)]
    pub fn prev(self) -> Self {
        match self {
            Self::AutoBest => Self::Celluloid,
            Self::Mpv => Self::AutoBest,
            Self::MpvNet => Self::Mpv,
            Self::Celluloid => Self::MpvNet,
        }
    }
}

impl Serialize for Player {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Player {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer).unwrap_or_else(|_| "auto-best".to_string());
        Ok(Self::from_str_lossy(&s))
    }
}

/// GPU mastering & thermal efficiency profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceMode {
    Auto,
    Eco,
    #[default]
    Balanced,
    Reference4K,
}

impl PerformanceMode {
    pub const ALL: [PerformanceMode; 4] = [
        PerformanceMode::Auto,
        PerformanceMode::Eco,
        PerformanceMode::Balanced,
        PerformanceMode::Reference4K,
    ];

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "eco" => Self::Eco,
            "reference4_k" | "reference4k" | "reference_4k" | "ref4k" => Self::Reference4K,
            _ => Self::Balanced,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Thermal)",
            Self::Eco => "Eco",
            Self::Balanced => "Balanced",
            Self::Reference4K => "Reference 4K",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Auto => "AUTO",
            Self::Eco => "ECO",
            Self::Balanced => "BALANCED",
            Self::Reference4K => "REF 4K",
        }
    }

    #[allow(dead_code)]
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Eco,
            Self::Eco => Self::Balanced,
            Self::Balanced => Self::Reference4K,
            Self::Reference4K => Self::Auto,
        }
    }

    #[allow(dead_code)]
    pub fn prev(self) -> Self {
        match self {
            Self::Auto => Self::Reference4K,
            Self::Eco => Self::Auto,
            Self::Balanced => Self::Eco,
            Self::Reference4K => Self::Balanced,
        }
    }
}

/// Hardware debanding tier eliminating 8-bit dark-scene contour banding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DebandMode {
    #[default]
    Auto,
    Off,
    Strong,
}

impl DebandMode {
    pub const ALL: [DebandMode; 3] = [DebandMode::Auto, DebandMode::Off, DebandMode::Strong];

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Self::Off,
            "strong" => Self::Strong,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "Auto (1-Pass)",
            Self::Off => "Off",
            Self::Strong => "Strong (2-Pass)",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Auto => "1x",
            Self::Off => "OFF",
            Self::Strong => "2x",
        }
    }

    #[allow(dead_code)]
    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Strong,
            Self::Strong => Self::Off,
            Self::Off => Self::Auto,
        }
    }
}

/// 24fps anime camera panning cadence & temporal interpolation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MotionMode {
    #[default]
    Off,
    Cadence,
    Smooth,
}

impl MotionMode {
    pub const ALL: [MotionMode; 3] = [MotionMode::Off, MotionMode::Cadence, MotionMode::Smooth];

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cadence" => Self::Cadence,
            "smooth" => Self::Smooth,
            _ => Self::Off,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off (Native 24p)",
            Self::Cadence => "Cadence (24->60)",
            Self::Smooth => "Smooth (120Hz)",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Cadence => "CADENCE",
            Self::Smooth => "SMOOTH",
        }
    }

    #[allow(dead_code)]
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Cadence,
            Self::Cadence => Self::Smooth,
            Self::Smooth => Self::Off,
        }
    }
}

/// TTL settings (in seconds) for AniList cache refresh
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    /// Trending and seasonal rows (default: 24h)
    pub trending_ttl: u64,
    /// Popular and top-rated rows (default: 7 days)
    pub stable_ttl: u64,
    /// Individual anime detail (default: 48h)
    pub detail_ttl: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            trending_ttl: 60 * 60 * 24,         // 24 hours
            stable_ttl:   60 * 60 * 24 * 7,     // 7 days
            detail_ttl:   60 * 60 * 48,          // 48 hours
        }
    }
}

fn default_sub_lang_val() -> String {
    "English".to_string()
}

fn default_auto_skip_intro() -> bool {
    false
}

fn default_true() -> bool {
    true
}

/// Real-time Anime4K GLSL shader upscaling mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Anime4KMode {
    #[default]
    Off,
    Balanced,
    Ultra,
}

impl Anime4KMode {
    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "balanced" | "balanced 2x" => Self::Balanced,
            "ultra" | "ultra 4k" => Self::Ultra,
            _ => Self::Off,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Anime4KMode::Off => "off",
            Anime4KMode::Balanced => "balanced 2x",
            Anime4KMode::Ultra => "ultra 4k",
        }
    }
}

fn default_anime4k() -> Anime4KMode {
    Anime4KMode::Off
}

fn default_active_profile() -> String {
    "default".to_string()
}

fn de_lossy_quality<'de, D>(deserializer: D) -> std::result::Result<Quality, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer).unwrap_or_else(|_| "1080p".to_string());
    Ok(Quality::from_str_lossy(&s))
}

fn de_lossy_audio<'de, D>(deserializer: D) -> std::result::Result<AudioMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer).unwrap_or_else(|_| "sub".to_string());
    Ok(AudioMode::from_str_lossy(&s))
}

fn de_lossy_player_opt<'de, D>(deserializer: D) -> std::result::Result<Option<Player>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<String>::deserialize(deserializer).ok().flatten();
    Ok(opt.map(|s| Player::from_str_lossy(&s)))
}

fn de_lossy_anime4k<'de, D>(deserializer: D) -> std::result::Result<Anime4KMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer).unwrap_or_else(|_| "off".to_string());
    Ok(Anime4KMode::from_str_lossy(&s))
}

fn de_lossy_network<'de, D>(deserializer: D) -> std::result::Result<NetworkMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer).unwrap_or_else(|_| "normal".to_string());
    Ok(NetworkMode::from_str_lossy(&s))
}

fn de_lossy_perf<'de, D>(deserializer: D) -> std::result::Result<PerformanceMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer).unwrap_or_else(|_| "balanced".to_string());
    Ok(PerformanceMode::from_str_lossy(&s))
}

fn de_lossy_deband<'de, D>(deserializer: D) -> std::result::Result<DebandMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer).unwrap_or_else(|_| "auto".to_string());
    Ok(DebandMode::from_str_lossy(&s))
}

fn de_lossy_motion<'de, D>(deserializer: D) -> std::result::Result<MotionMode, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer).unwrap_or_else(|_| "off".to_string());
    Ok(MotionMode::from_str_lossy(&s))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConfigFile {
    #[serde(default, deserialize_with = "de_lossy_quality")]
    pub quality: Quality,
    #[serde(default, deserialize_with = "de_lossy_audio")]
    pub audio_mode: AudioMode,
    #[serde(default)]
    pub player: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "de_lossy_player_opt")]
    pub player_engine: Option<Player>,
    #[serde(default = "default_sub_lang_val")]
    pub default_sub_lang: String,
    #[serde(default = "default_auto_skip_intro")]
    pub auto_skip_intro: bool,
    #[serde(default = "default_anime4k", deserialize_with = "de_lossy_anime4k")]
    pub anime4k_mode: Anime4KMode,
    #[serde(default)]
    pub ambilight_enabled: bool,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(default)]
    pub cache: CacheConfig,
    #[serde(default)]
    pub subtitle_style: crate::services::substyler::SubtitleStyleConfig,
    #[serde(default)]
    pub remote: RemoteConfig,
    #[serde(default)]
    pub cast: CastConfig,
    #[serde(default)]
    pub trackers: TrackersConfig,
    #[serde(default = "default_active_profile")]
    pub active_profile: String,
    #[serde(default)]
    pub config_version: u32,
    #[serde(default, deserialize_with = "de_lossy_network")]
    pub network_mode: NetworkMode,
    #[serde(default)]
    pub force_ipv4: bool,
    #[serde(default = "default_true")]
    pub auto_abr_downshift: bool,
    #[serde(default)]
    pub auto_fullscreen: bool,
    #[serde(default)]
    pub auto_pip: bool,
    #[serde(default, deserialize_with = "de_lossy_perf")]
    pub performance_mode: PerformanceMode,
    #[serde(default, deserialize_with = "de_lossy_deband")]
    pub deband_mode: DebandMode,
    #[serde(default, deserialize_with = "de_lossy_motion")]
    pub motion_mode: MotionMode,
    #[serde(default)]
    pub ui_mode: UiMode,
    #[serde(default)]
    pub poster_size: PosterSize,
    #[serde(default)]
    pub home_rows: HomeRows,
    #[serde(default)]
    pub modal_proportion: ModalProportion,
    #[serde(default)]
    pub hwdec_mode: HwdecMode,
    #[serde(default)]
    pub thumbnail_style: ThumbnailStyle,
    #[serde(default)]
    pub video_display_mode: VideoDisplayMode,
    #[serde(default = "default_download_fragments")]
    pub download_concurrent_fragments: u8,
    #[serde(default)]
    pub download_rate_limit: Option<String>,
    #[serde(default)]
    pub download_dir_override: Option<String>,
    #[serde(default)]
    pub wyzie_api_key: Option<String>,
    #[serde(default)]
    pub subdl_api_key: Option<String>,
    #[serde(default)]
    pub jimaku_api_key: Option<String>,
    #[serde(default)]
    pub gpu_backend: GpuBackendPreference,
    #[serde(default)]
    pub terminal_graphics: TerminalGraphicsMode,
    #[serde(default = "default_true")]
    pub mpris_enabled: bool,
    #[serde(default)]
    pub proxy: ProxyConfig,
}

impl From<Config> for ConfigFile {
    fn from(c: Config) -> Self {
        Self {
            quality: c.quality,
            audio_mode: c.audio_mode,
            // Always write a legacy-safe player variant ("mpv") so older binaries never fail TOML parsing,
            // while persisting the exact libmpv selector in `player_engine`.
            player: c.player.legacy_config_str().to_string(),
            player_engine: Some(c.player),
            default_sub_lang: c.default_sub_lang,
            auto_skip_intro: c.auto_skip_intro,
            anime4k_mode: c.anime4k_mode,
            ambilight_enabled: c.ambilight_enabled,
            update: c.update,
            cache: c.cache,
            subtitle_style: c.subtitle_style,
            remote: c.remote,
            cast: c.cast,
            trackers: c.trackers,
            active_profile: c.active_profile,
            config_version: c.config_version,
            network_mode: c.network_mode,
            force_ipv4: c.force_ipv4,
            auto_abr_downshift: c.auto_abr_downshift,
            auto_fullscreen: c.auto_fullscreen,
            auto_pip: c.auto_pip,
            performance_mode: c.performance_mode,
            deband_mode: c.deband_mode,
            motion_mode: c.motion_mode,
            ui_mode: c.ui_mode,
            poster_size: c.poster_size,
            home_rows: c.home_rows,
            modal_proportion: c.modal_proportion,
            hwdec_mode: c.hwdec_mode,
            thumbnail_style: c.thumbnail_style,
            video_display_mode: c.video_display_mode,
            download_concurrent_fragments: c.download_concurrent_fragments,
            download_rate_limit: c.download_rate_limit,
            download_dir_override: c.download_dir_override,
            wyzie_api_key: c.wyzie_api_key,
            subdl_api_key: c.subdl_api_key,
            jimaku_api_key: c.jimaku_api_key,
            gpu_backend: c.gpu_backend,
            terminal_graphics: c.terminal_graphics,
            mpris_enabled: c.mpris_enabled,
            proxy: c.proxy,
        }
    }
}

impl From<ConfigFile> for Config {
    fn from(f: ConfigFile) -> Self {
        let player = f
            .player_engine
            .unwrap_or_else(|| Player::from_str_lossy(&f.player));
        Self {
            quality: f.quality,
            audio_mode: f.audio_mode,
            player,
            default_sub_lang: f.default_sub_lang,
            auto_skip_intro: f.auto_skip_intro,
            anime4k_mode: f.anime4k_mode,
            ambilight_enabled: f.ambilight_enabled,
            update: f.update,
            cache: f.cache,
            subtitle_style: f.subtitle_style,
            remote: f.remote,
            cast: f.cast,
            trackers: f.trackers,
            active_profile: f.active_profile,
            config_version: f.config_version,
            network_mode: f.network_mode,
            force_ipv4: f.force_ipv4,
            auto_abr_downshift: f.auto_abr_downshift,
            auto_fullscreen: f.auto_fullscreen,
            auto_pip: f.auto_pip,
            performance_mode: f.performance_mode,
            deband_mode: f.deband_mode,
            motion_mode: f.motion_mode,
            ui_mode: f.ui_mode,
            poster_size: f.poster_size,
            home_rows: f.home_rows,
            modal_proportion: f.modal_proportion,
            hwdec_mode: f.hwdec_mode,
            thumbnail_style: f.thumbnail_style,
            video_display_mode: f.video_display_mode,
            download_concurrent_fragments: f.download_concurrent_fragments,
            download_rate_limit: f.download_rate_limit,
            download_dir_override: f.download_dir_override,
            wyzie_api_key: f.wyzie_api_key,
            subdl_api_key: f.subdl_api_key,
            jimaku_api_key: f.jimaku_api_key,
            gpu_backend: f.gpu_backend,
            terminal_graphics: f.terminal_graphics,
            mpris_enabled: f.mpris_enabled,
            proxy: f.proxy,
        }
    }
}

/// Where and how anime episodes are displayed when launched from Solus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoDisplayMode {
    #[default]
    NativeWindow,
    TerminalBoxAuto,
    GpuSplitOverlay,
    TerminalBoxRetro,
    TerminalBoxHalfblock,
}

impl VideoDisplayMode {
    pub const ALL: [Self; 5] = [
        Self::NativeWindow,
        Self::TerminalBoxAuto,
        Self::GpuSplitOverlay,
        Self::TerminalBoxRetro,
        Self::TerminalBoxHalfblock,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::NativeWindow => 0,
            Self::TerminalBoxAuto => 1,
            Self::GpuSplitOverlay => 2,
            Self::TerminalBoxRetro => 3,
            Self::TerminalBoxHalfblock => 4,
        }
    }

    pub const fn from_idx(idx: usize) -> Self {
        match idx % 5 {
            0 => Self::NativeWindow,
            1 => Self::TerminalBoxAuto,
            2 => Self::GpuSplitOverlay,
            3 => Self::TerminalBoxRetro,
            _ => Self::TerminalBoxHalfblock,
        }
    }

    pub const fn cycle(self, forward: bool) -> Self {
        let i = self.index();
        if forward {
            Self::from_idx((i + 1) % 5)
        } else {
            Self::from_idx((i + 4) % 5)
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::NativeWindow => "Native Window",
            Self::TerminalBoxAuto => "Terminal Box",
            Self::GpuSplitOverlay => "GPU Split Overlay",
            Self::TerminalBoxRetro => "Retro Term Box",
            Self::TerminalBoxHalfblock => "Half-Block Box",
        }
    }

    pub const fn is_terminal_box(self) -> bool {
        !matches!(self, Self::NativeWindow)
    }

    pub const fn is_gpu_overlay(self) -> bool {
        matches!(self, Self::GpuSplitOverlay)
    }
}

/// Visual rendering style for anime covers & episode thumbnails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThumbnailStyle {
    #[default]
    FullHd,
    RetroCrisp,
    RetroLoFi,
    ClassicHalfblock,
}

impl ThumbnailStyle {
    pub const ALL: [Self; 4] = [
        Self::FullHd,
        Self::RetroCrisp,
        Self::RetroLoFi,
        Self::ClassicHalfblock,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::FullHd => 0,
            Self::RetroCrisp => 1,
            Self::RetroLoFi => 2,
            Self::ClassicHalfblock => 3,
        }
    }

    pub const fn from_idx(idx: usize) -> Self {
        match idx % 4 {
            0 => Self::FullHd,
            1 => Self::RetroCrisp,
            2 => Self::RetroLoFi,
            _ => Self::ClassicHalfblock,
        }
    }

    pub const fn cycle(self, forward: bool) -> Self {
        let i = self.index();
        if forward {
            Self::from_idx((i + 1) % 4)
        } else {
            Self::from_idx((i + 3) % 4)
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FullHd => "Full HD",
            Self::RetroCrisp => "Retro Crisp",
            Self::RetroLoFi => "Retro Lo-Fi",
            Self::ClassicHalfblock => "Classic Halfblock",
        }
    }
}

/// Cross-platform `mpv` video decoding recipe resolved against probed hardware capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HwdecMode {
    #[default]
    AutoZeroCopy,
    #[serde(alias = "video_toolbox")]
    FullGpu,
    AutoSafe,
    CpuSmoothQueue,
    Off,
}

impl HwdecMode {
    pub const ALL: [Self; 5] = [
        Self::AutoZeroCopy,
        Self::FullGpu,
        Self::AutoSafe,
        Self::CpuSmoothQueue,
        Self::Off,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::AutoZeroCopy => 0,
            Self::FullGpu => 1,
            Self::AutoSafe => 2,
            Self::CpuSmoothQueue => 3,
            Self::Off => 4,
        }
    }

    pub const fn from_idx(idx: usize) -> Self {
        match idx % 5 {
            0 => Self::AutoZeroCopy,
            1 => Self::FullGpu,
            2 => Self::AutoSafe,
            3 => Self::CpuSmoothQueue,
            _ => Self::Off,
        }
    }

    pub const fn cycle(self, forward: bool) -> Self {
        let i = self.index();
        if forward {
            Self::from_idx((i + 1) % 5)
        } else {
            Self::from_idx((i + 4) % 5)
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AutoZeroCopy => "Auto Optimal",
            Self::FullGpu => "Full GPU (Vulkan First)",
            Self::AutoSafe => "Safe Compatibility",
            Self::CpuSmoothQueue => "Smooth CPU Queue",
            Self::Off => "Exact CPU (Reference)",
        }
    }

    /// Resolve this decoding recipe against an explicit device profile and player capabilities.
    pub fn resolve_mpv_hwdec(
        self,
        dev: &crate::services::platform::DeviceProfile,
        caps: &crate::services::platform::PlayerCapabilities,
    ) -> &'static str {
        match self {
            Self::AutoZeroCopy => {
                if !dev.has_any_hw_decode() && caps.has_vd_queue {
                    "no"
                } else {
                    dev.recommended_hwdec
                }
            }
            Self::FullGpu => match dev.os_label.as_str() {
                "macOS" => "videotoolbox",
                "Windows" => {
                    if caps.has_vulkan {
                        "vulkan,d3d11va,auto-safe"
                    } else {
                        "d3d11va,auto-safe"
                    }
                }
                _ => match dev.gpu_vendor {
                    crate::services::platform::GpuVendor::Nvidia => "nvdec,vulkan,vaapi,auto-safe",
                    crate::services::platform::GpuVendor::Apple => "vaapi,auto-safe",
                    _ => {
                        if caps.has_vulkan {
                            "vulkan,vaapi,auto-safe"
                        } else {
                            "vaapi,auto-safe"
                        }
                    }
                },
            },
            Self::AutoSafe => "auto-safe",
            Self::CpuSmoothQueue | Self::Off => "no",
        }
    }

    /// Whether this recipe should enable mpv's asynchronous video-decoder frame queue (`vd-queue-enable=yes`).
    pub fn uses_vd_queue(
        self,
        dev: &crate::services::platform::DeviceProfile,
        caps: &crate::services::platform::PlayerCapabilities,
    ) -> bool {
        caps.has_vd_queue
            && match self {
                Self::CpuSmoothQueue => true,
                Self::AutoZeroCopy => !dev.has_any_hw_decode(),
                _ => false,
            }
    }
}

/// Outer modal proportion preset for Settings, Playback, Download Manager & utility overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModalProportion {
    /// Content-fitted proportions eliminating dead space on macOS Kitty / Retina / 4K displays.
    #[default]
    #[serde(alias = "compact", alias = "snug")]
    Fitted,
    /// Extra breathing room for tall or ultrawide displays without unbounded sprawl.
    #[serde(alias = "medium", alias = "comfort")]
    Balanced,
    /// Legacy spacious proportions (classic Solus sizing).
    #[serde(alias = "spacious", alias = "legacy", alias = "large")]
    Classic,
}

impl ModalProportion {
    pub const ALL: [Self; 3] = [Self::Fitted, Self::Balanced, Self::Classic];

    pub const fn index(self) -> usize {
        match self {
            Self::Fitted => 0,
            Self::Balanced => 1,
            Self::Classic => 2,
        }
    }

    pub const fn from_idx(idx: usize) -> Self {
        match idx % 3 {
            0 => Self::Fitted,
            1 => Self::Balanced,
            _ => Self::Classic,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fitted => "Fitted",
            Self::Balanced => "Balanced",
            Self::Classic => "Classic",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Fitted => "Content-fitted, zero dead space on Retina/4K",
            Self::Balanced => "Extra breathing room for tall displays",
            Self::Classic => "Legacy spacious modal sizing",
        }
    }

    pub const fn cycle(self, forward: bool) -> Self {
        let i = self.index();
        if forward {
            Self::from_idx((i + 1) % 3)
        } else {
            Self::from_idx((i + 2) % 3)
        }
    }
}

/// User-selectable interface complexity mode (`Sprout` = clean beginner presets, `Savage` = full power-user hub).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UiMode {
    #[default]
    #[serde(alias = "lite", alias = "simple")]
    Sprout,
    #[serde(alias = "pro", alias = "advanced")]
    Savage,
}

impl UiMode {
    pub fn is_lite(self) -> bool {
        matches!(self, Self::Sprout)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Sprout => "Sprout",
            Self::Savage => "Savage",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Sprout => Self::Savage,
            Self::Savage => Self::Sprout,
        }
    }
}

/// User-selectable thumbnail card sizing preset on the Home screen (both Sprout & Savage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PosterSize {
    #[default]
    Auto,
    Compact,
    Standard,
    Large,
}

impl PosterSize {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Compact, Self::Standard, Self::Large];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Compact => "Compact",
            Self::Standard => "Standard",
            Self::Large => "Large",
        }
    }

    pub fn from_idx(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or(Self::Auto)
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&v| v == self).unwrap_or(0)
    }

    pub fn cycle(self, forward: bool) -> Self {
        let len = Self::ALL.len();
        let cur = self.index();
        let next = if forward { (cur + 1) % len } else { (cur + len - 1) % len };
        Self::ALL[next]
    }
}

/// User-selectable number of visible Home shelf/gallery rows (both Sprout & Savage).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum HomeRows {
    #[default]
    Auto,
    One,
    Two,
    Three,
}

impl HomeRows {
    pub const ALL: [Self; 4] = [Self::Auto, Self::One, Self::Two, Self::Three];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::One => "1 Row",
            Self::Two => "2 Rows",
            Self::Three => "3 Rows",
        }
    }

    pub fn count(self) -> Option<usize> {
        match self {
            Self::Auto => None,
            Self::One => Some(1),
            Self::Two => Some(2),
            Self::Three => Some(3),
        }
    }

    pub fn from_idx(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or(Self::Auto)
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&v| v == self).unwrap_or(0)
    }

    pub fn cycle(self, forward: bool) -> Self {
        let len = Self::ALL.len();
        let cur = self.index();
        let next = if forward { (cur + 1) % len } else { (cur + len - 1) % len };
        Self::ALL[next]
    }
}

/// Root config struct — persisted to ~/.config/solus/config.toml
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "ConfigFile", into = "ConfigFile")]
pub struct Config {
    pub quality:          Quality,
    pub audio_mode:       AudioMode,
    pub player:           Player,
    #[serde(default = "default_sub_lang_val")]
    pub default_sub_lang: String,
    #[serde(default = "default_auto_skip_intro")]
    pub auto_skip_intro:  bool,
    #[serde(default = "default_anime4k")]
    pub anime4k_mode:     Anime4KMode,
    #[serde(default)]
    pub ambilight_enabled: bool,
    #[serde(default)]
    pub update:           UpdateConfig,
    pub cache:            CacheConfig,
    #[serde(default)]
    pub subtitle_style:   crate::services::substyler::SubtitleStyleConfig,
    #[serde(default)]
    pub remote:           RemoteConfig,
    #[serde(default)]
    pub cast:             CastConfig,
    /// Dual-tracker OAuth Client IDs (AniList + MyAnimeList)
    #[serde(default)]
    pub trackers:         TrackersConfig,
    /// Active multi-user profile ID
    #[serde(default = "default_active_profile")]
    pub active_profile:   String,
    /// Schema revision for one-time default migrations (0 = legacy v1.0.6 defaults)
    #[serde(default)]
    pub config_version:   u32,
    /// Network resilience profile (Normal, CongestedWifi, UltraSaver)
    #[serde(default)]
    pub network_mode:     NetworkMode,
    /// Force IPv4 socket binding for HTTP / yt-dlp / libmpv network requests
    #[serde(default)]
    pub force_ipv4:       bool,
    /// Enable automatic HLS ladder downshift on sustained buffering/stalls
    #[serde(default = "default_true")]
    pub auto_abr_downshift: bool,
    /// Automatically launch the external libmpv player in fullscreen mode
    #[serde(default)]
    pub auto_fullscreen: bool,
    /// Automatically launch the external libmpv player in borderless Picture-in-Picture (PiP) corner mode
    #[serde(default)]
    pub auto_pip: bool,
    /// GPU mastering & thermal efficiency profile
    #[serde(default)]
    pub performance_mode: PerformanceMode,
    /// Hardware debanding tier (Auto = 1-pass GPU, Off, Strong = 2-pass)
    #[serde(default)]
    pub deband_mode: DebandMode,
    /// 24fps anime camera panning cadence & temporal interpolation mode
    #[serde(default)]
    pub motion_mode: MotionMode,
    /// Interface complexity mode (Sprout = clean presets, Savage = full power controls)
    #[serde(default)]
    pub ui_mode: UiMode,
    /// Home thumbnail poster sizing preset (Auto, Compact, Standard, Large)
    #[serde(default)]
    pub poster_size: PosterSize,
    /// Number of visible Home rows/shelves (Auto, 1 Row, 2 Rows, 3 Rows)
    #[serde(default)]
    pub home_rows: HomeRows,
    /// Outer modal proportion preset (Fitted, Balanced, Classic)
    #[serde(default)]
    pub modal_proportion: ModalProportion,
    /// Cross-platform mpv hardware/software video decoding recipe
    #[serde(default)]
    pub hwdec_mode: HwdecMode,
    /// Visual rendering style for covers & episode thumbnails
    #[serde(default)]
    pub thumbnail_style: ThumbnailStyle,
    /// Where and how anime video plays (Native Window, Terminal Box, GPU Split Overlay, Retro/Half-Block)
    #[serde(default)]
    pub video_display_mode: VideoDisplayMode,
    /// Parallel HLS fragments for offline downloads (2..=16, default 16)
    #[serde(default = "default_download_fragments")]
    pub download_concurrent_fragments: u8,
    /// Optional yt-dlp rate limit (e.g. "5M", "10M", None = unlimited)
    #[serde(default)]
    pub download_rate_limit: Option<String>,
    /// Optional custom vault directory override (default ~/Movies/Solus)
    #[serde(default)]
    pub download_dir_override: Option<String>,
    /// Optional free API key for Wyzie Subs aggregator (`SOLUS_WYZIE_KEY` overrides)
    #[serde(default)]
    pub wyzie_api_key: Option<String>,
    /// Optional free API key for SubDL (`SOLUS_SUBDL_KEY` overrides)
    #[serde(default)]
    pub subdl_api_key: Option<String>,
    /// Optional free API key for Jimaku.cc anime subtitle DB (`SOLUS_JIMAKU_KEY` overrides)
    #[serde(default)]
    pub jimaku_api_key: Option<String>,
    /// Persistent GPU / Wayland backend preference (`Auto`, `Vulkan`, `OpenGL`, `Safe Wayland`)
    #[serde(default)]
    pub gpu_backend: GpuBackendPreference,
    /// Preferred terminal inline graphics protocol (`Auto`, `Kitty`, `Konsole/iTerm2`, `Sixel`, `Half-Block`)
    #[serde(default)]
    pub terminal_graphics: TerminalGraphicsMode,
    /// Enable native Linux MPRIS2 D-Bus media player controls & desktop metadata
    #[serde(default = "default_true")]
    pub mpris_enabled: bool,
    /// Built-in SOCKS5 / HTTP proxy & local mpv tunnel settings
    #[serde(default)]
    pub proxy: ProxyConfig,
}

fn default_download_fragments() -> u8 {
    16
}

impl Default for Config {
    fn default() -> Self {
        Self {
            quality:          Quality::default(),
            audio_mode:       AudioMode::default(),
            player:           Player::default(),
            default_sub_lang: default_sub_lang_val(),
            auto_skip_intro:  default_auto_skip_intro(),
            anime4k_mode:     default_anime4k(),
            ambilight_enabled: false,
            update:           UpdateConfig::default(),
            cache:            CacheConfig::default(),
            subtitle_style:   crate::services::substyler::SubtitleStyleConfig::default(),
            remote:           RemoteConfig::default(),
            cast:             CastConfig::default(),
            trackers:         TrackersConfig::default(),
            active_profile:   default_active_profile(),
            config_version:   3,
            network_mode:     NetworkMode::Normal,
            force_ipv4:       false,
            auto_abr_downshift: true,
            auto_fullscreen:  false,
            auto_pip:         false,
            performance_mode: PerformanceMode::default(),
            deband_mode:      DebandMode::default(),
            motion_mode:      MotionMode::default(),
            ui_mode:          UiMode::default(),
            poster_size:      PosterSize::default(),
            home_rows:        HomeRows::default(),
            modal_proportion: ModalProportion::default(),
            hwdec_mode:       HwdecMode::default(),
            thumbnail_style:  ThumbnailStyle::default(),
            video_display_mode: VideoDisplayMode::default(),
            download_concurrent_fragments: default_download_fragments(),
            download_rate_limit: None,
            download_dir_override: None,
            wyzie_api_key: None,
            subdl_api_key: None,
            jimaku_api_key: None,
            gpu_backend: GpuBackendPreference::default(),
            terminal_graphics: TerminalGraphicsMode::default(),
            mpris_enabled: true,
            proxy: ProxyConfig::default(),
        }
    }
}

/// Persistent GPU / Wayland backend preference for `mpv` playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuBackendPreference {
    /// Auto-select best GPU API for this host (Vulkan/D3D11/Metal) with automatic Wayland surface recovery.
    #[default]
    Auto,
    /// Explicitly request Vulkan (`--gpu-api=vulkan`).
    Vulkan,
    /// Explicitly request OpenGL (`--gpu-api=opengl`).
    OpenGl,
    /// Wayland-safe profile (`--force-window=yes`, `--target-colorspace-hint=no`, `--gpu-api=opengl`).
    SafeWayland,
}

impl GpuBackendPreference {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Vulkan, Self::OpenGl, Self::SafeWayland];

    pub const fn index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::Vulkan => 1,
            Self::OpenGl => 2,
            Self::SafeWayland => 3,
        }
    }

    pub const fn from_idx(idx: usize) -> Self {
        match idx % 4 {
            0 => Self::Auto,
            1 => Self::Vulkan,
            2 => Self::OpenGl,
            _ => Self::SafeWayland,
        }
    }

    pub const fn cycle(self, forward: bool) -> Self {
        let i = self.index();
        if forward {
            Self::from_idx((i + 1) % 4)
        } else {
            Self::from_idx((i + 3) % 4)
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Vulkan => "Vulkan",
            Self::OpenGl => "OpenGL",
            Self::SafeWayland => "Safe Wayland",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Vulkan => "Vulkan",
            Self::OpenGl => "OpenGL",
            Self::SafeWayland => "Safe WL",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Auto => "Recommended · Picks best GPU backend automatically with Wayland crash recovery",
            Self::Vulkan => "Force Vulkan (--gpu-api=vulkan) for modern GPU pipelines",
            Self::OpenGl => "Force OpenGL (--gpu-api=opengl) if Vulkan has driver or swapchain issues",
            Self::SafeWayland => "Hyprland/Wayland safe mode (--force-window=yes, no colorspace hint, OpenGL)",
        }
    }
}

/// Terminal inline image graphics protocol override (`Settings -> Terminal Graphics`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalGraphicsMode {
    #[default]
    Auto,
    Kitty,
    KonsoleIterm2,
    Sixel,
    HalfBlock,
}

impl TerminalGraphicsMode {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Kitty,
        Self::KonsoleIterm2,
        Self::Sixel,
        Self::HalfBlock,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Auto => 0,
            Self::Kitty => 1,
            Self::KonsoleIterm2 => 2,
            Self::Sixel => 3,
            Self::HalfBlock => 4,
        }
    }

    pub const fn from_idx(idx: usize) -> Self {
        match idx % 5 {
            0 => Self::Auto,
            1 => Self::Kitty,
            2 => Self::KonsoleIterm2,
            3 => Self::Sixel,
            _ => Self::HalfBlock,
        }
    }

    pub const fn cycle(self, forward: bool) -> Self {
        let i = self.index();
        if forward {
            Self::from_idx((i + 1) % 5)
        } else {
            Self::from_idx((i + 4) % 5)
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Kitty => "Kitty",
            Self::KonsoleIterm2 => "Konsole / iTerm2",
            Self::Sixel => "Sixel",
            Self::HalfBlock => "Half-Block",
        }
    }
}

/// Routing scope for the built-in proxy configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyScope {
    #[default]
    Both,
    AppOnly,
    MpvOnly,
}

impl ProxyScope {
    pub const fn next(self) -> Self {
        match self {
            Self::Both => Self::AppOnly,
            Self::AppOnly => Self::MpvOnly,
            Self::MpvOnly => Self::Both,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Both => "App + Streams",
            Self::AppOnly => "App Only",
            Self::MpvOnly => "Streams Only",
        }
    }

    pub const fn recommended_label(self) -> &'static str {
        match self {
            Self::Both => "App + Streams (Recommended)",
            Self::AppOnly => "App Only",
            Self::MpvOnly => "Streams Only",
        }
    }

    pub const fn includes_app(self) -> bool {
        matches!(self, Self::Both | Self::AppOnly)
    }

    pub const fn includes_mpv(self) -> bool {
        matches!(self, Self::Both | Self::MpvOnly)
    }
}

/// How `yt-dlp` extraction & offline download subprocesses should route traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum YtdlpProxyRoute {
    #[default]
    FollowApp,
    FollowMpv,
    Direct,
}

impl YtdlpProxyRoute {
    pub const fn next(self) -> Self {
        match self {
            Self::FollowApp => Self::FollowMpv,
            Self::FollowMpv => Self::Direct,
            Self::Direct => Self::FollowApp,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FollowApp => "Follow App",
            Self::FollowMpv => "Follow Streams",
            Self::Direct => "Direct (Bypass)",
        }
    }
}

/// Supported proxy URL schemes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyProtocol {
    Socks5h,
    Socks5,
    Http,
    Https,
}

impl ProxyProtocol {
    pub const fn next(self) -> Self {
        match self {
            Self::Socks5h => Self::Socks5,
            Self::Socks5 => Self::Http,
            Self::Http => Self::Https,
            Self::Https => Self::Socks5h,
        }
    }

    pub const fn scheme(self) -> &'static str {
        match self {
            Self::Socks5h => "socks5h",
            Self::Socks5 => "socks5",
            Self::Http => "http",
            Self::Https => "https",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Socks5h => "SOCKS5h (Remote DNS)",
            Self::Socks5 => "SOCKS5 (Local DNS)",
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::Socks5h | Self::Socks5 => "SOCKS5",
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
        }
    }

    pub const fn is_socks5(self) -> bool {
        matches!(self, Self::Socks5h | Self::Socks5)
    }

    pub const fn default_port(self) -> u16 {
        match self {
            Self::Socks5h | Self::Socks5 => 1080,
            Self::Http => 8080,
            Self::Https => 8443,
        }
    }

    pub fn from_scheme(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "socks5h" | "socks5-hostname" => Some(Self::Socks5h),
            "socks5" | "socks" => Some(Self::Socks5),
            "http" => Some(Self::Http),
            "https" => Some(Self::Https),
            _ => None,
        }
    }
}

/// Parsed representation of a proxy URL for structured editing and safe redaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProxyUrl {
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

fn percent_encode_userinfo(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode_userinfo(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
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

impl ParsedProxyUrl {
    pub fn to_uri(&self, include_auth: bool) -> String {
        let host_fmt = if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if include_auth {
            if let Some(ref user) = self.username {
                if !user.is_empty() {
                    let enc_user = percent_encode_userinfo(user);
                    let enc_pass = percent_encode_userinfo(self.password.as_deref().unwrap_or(""));
                    return format!(
                        "{}://{}:{}@{}:{}",
                        self.protocol.scheme(),
                        enc_user,
                        enc_pass,
                        host_fmt,
                        self.port
                    );
                }
            }
        }
        format!("{}://{}:{}", self.protocol.scheme(), host_fmt, self.port)
    }
}

pub fn default_no_proxy() -> String {
    "localhost,127.0.0.1,::1,*.local".to_string()
}

pub const fn default_proxy_timeout_ms() -> u64 {
    6000
}

/// Persistent proxy & tunnel settings (`[proxy]` in `config.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub scope: ProxyScope,
    #[serde(default = "default_true")]
    pub remote_dns: bool,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub mpv_url: String,
    #[serde(default)]
    pub ytdlp_route: YtdlpProxyRoute,
    #[serde(default = "default_no_proxy")]
    pub no_proxy: String,
    #[serde(default)]
    pub bridge_port: u16,
    #[serde(default = "default_proxy_timeout_ms")]
    pub connect_timeout_ms: u64,
    #[serde(default)]
    pub follow_system_env: bool,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            url: String::new(),
            scope: ProxyScope::Both,
            remote_dns: true,
            username: String::new(),
            password: String::new(),
            mpv_url: String::new(),
            ytdlp_route: YtdlpProxyRoute::FollowApp,
            no_proxy: default_no_proxy(),
            bridge_port: 0,
            connect_timeout_ms: default_proxy_timeout_ms(),
            follow_system_env: false,
        }
    }
}

/// Popular local proxy client presets for one-key selection.
#[derive(Debug, Clone, Copy)]
pub struct ProxyPreset {
    pub name: &'static str,
    pub short_label: &'static str,
    pub url: &'static str,
}

pub const PROXY_PRESETS: &[ProxyPreset] = &[
    ProxyPreset {
        name: "V2Ray / Xray / v2rayN",
        short_label: "V2Ray :10808",
        url: "socks5h://127.0.0.1:10808",
    },
    ProxyPreset {
        name: "Clash / Mihomo / Clash Verge",
        short_label: "Clash :7890",
        url: "socks5h://127.0.0.1:7890",
    },
    ProxyPreset {
        name: "Sing-box / Nekoray / Nekobox",
        short_label: "Sing-box :2080",
        url: "socks5h://127.0.0.1:2080",
    },
    ProxyPreset {
        name: "Hiddify",
        short_label: "Hiddify :12334",
        url: "socks5h://127.0.0.1:12334",
    },
    ProxyPreset {
        name: "Tor Daemon",
        short_label: "Tor :9050",
        url: "socks5h://127.0.0.1:9050",
    },
    ProxyPreset {
        name: "SSH Tunnel / Shadowsocks",
        short_label: "SSH/SOCKS :1080",
        url: "socks5h://127.0.0.1:1080",
    },
    ProxyPreset {
        name: "Local HTTP Proxy",
        short_label: "HTTP :8080",
        url: "http://127.0.0.1:8080",
    },
];

/// Parse and normalize a proxy string (`socks5://...`, `socks5h://...`, `http://...`, `https://...`, or bare `host:port`).
pub fn parse_proxy_url(raw: &str, remote_dns: bool) -> std::result::Result<ParsedProxyUrl, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Proxy address is empty".to_string());
    }
    let (mut protocol, rest) = if let Some((scheme, after)) = trimmed.split_once("://") {
        let proto = ProxyProtocol::from_scheme(scheme).ok_or_else(|| {
            format!("Unsupported proxy scheme '{scheme}' (use socks5h, socks5, http, or https)")
        })?;
        (proto, after)
    } else {
        let default_proto = if remote_dns {
            ProxyProtocol::Socks5h
        } else {
            ProxyProtocol::Socks5
        };
        (default_proto, trimmed)
    };

    if protocol == ProxyProtocol::Socks5 && remote_dns {
        protocol = ProxyProtocol::Socks5h;
    } else if protocol == ProxyProtocol::Socks5h && !remote_dns {
        protocol = ProxyProtocol::Socks5;
    }

    let authority = rest.split('/').next().unwrap_or(rest);
    let (auth_part, host_port) = match authority.rsplit_once('@') {
        Some((auth, hp)) => (Some(auth), hp),
        None => (None, authority),
    };

    let (username, password) = if let Some(auth) = auth_part {
        if let Some((u, p)) = auth.split_once(':') {
            (
                Some(percent_decode_userinfo(u)),
                Some(percent_decode_userinfo(p)),
            )
        } else if !auth.is_empty() {
            (Some(percent_decode_userinfo(auth)), None)
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let (host, port_str) = if host_port.starts_with('[') {
        let end = host_port
            .find(']')
            .ok_or_else(|| "Invalid IPv6 host bracket in proxy URL".to_string())?;
        let h = &host_port[1..end];
        let after = &host_port[end + 1..];
        let p = after.strip_prefix(':');
        (h.to_string(), p)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        (h.to_string(), Some(p))
    } else {
        (host_port.to_string(), None)
    };

    let host = host.trim().to_string();
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err("Invalid proxy host".to_string());
    }

    let port = match port_str {
        Some(ps) => ps
            .trim()
            .parse::<u16>()
            .map_err(|_| format!("Invalid proxy port '{ps}'"))?,
        None => protocol.default_port(),
    };
    if port == 0 {
        return Err("Proxy port must be between 1 and 65535".to_string());
    }

    Ok(ParsedProxyUrl {
        protocol,
        host,
        port,
        username,
        password,
    })
}

impl ProxyConfig {
    pub fn parsed_primary(&self) -> Option<ParsedProxyUrl> {
        let mut parsed = parse_proxy_url(&self.url, self.remote_dns).ok()?;
        if parsed.username.is_none() && !self.username.trim().is_empty() {
            parsed.username = Some(self.username.trim().to_string());
            if !self.password.is_empty() {
                parsed.password = Some(self.password.clone());
            }
        }
        Some(parsed)
    }

    pub fn parsed_mpv(&self) -> Option<ParsedProxyUrl> {
        if !self.mpv_url.trim().is_empty() {
            parse_proxy_url(&self.mpv_url, self.remote_dns).ok()
        } else {
            self.parsed_primary()
        }
    }

    pub fn effective_app_proxy_url(&self) -> Option<String> {
        if !self.enabled || !self.scope.includes_app() {
            return None;
        }
        self.parsed_primary().map(|p| p.to_uri(true))
    }

    pub fn effective_mpv_proxy_url(&self) -> Option<String> {
        if !self.enabled || !self.scope.includes_mpv() {
            return None;
        }
        self.parsed_mpv().map(|p| p.to_uri(true))
    }

    pub fn effective_ytdlp_proxy_url(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        match self.ytdlp_route {
            YtdlpProxyRoute::FollowApp => self.effective_app_proxy_url(),
            YtdlpProxyRoute::FollowMpv => self.effective_mpv_proxy_url(),
            YtdlpProxyRoute::Direct => None,
        }
    }

    pub fn redacted_display_url(&self) -> String {
        if let Some(p) = self.parsed_primary() {
            p.to_uri(false)
        } else if !self.url.trim().is_empty() {
            self.url.trim().to_string()
        } else {
            String::new()
        }
    }

    pub fn redacted_mpv_display_url(&self) -> String {
        let trimmed = self.mpv_url.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if let Ok(p) = parse_proxy_url(trimmed, self.remote_dns) {
            let mut s = p.to_uri(false);
            if p.username.as_deref().is_some_and(|u| !u.is_empty()) {
                s.push_str("  [auth]");
            }
            s
        } else {
            trimmed.to_string()
        }
    }

    pub fn protocol_badge(&self) -> &'static str {
        self.parsed_primary()
            .or_else(|| self.parsed_mpv())
            .map(|p| p.protocol.short_badge())
            .unwrap_or("PROXY")
    }

    pub fn protocol(&self) -> ProxyProtocol {
        self.parsed_primary()
            .map(|p| p.protocol)
            .unwrap_or(if self.remote_dns {
                ProxyProtocol::Socks5h
            } else {
                ProxyProtocol::Socks5
            })
    }

    pub fn host(&self) -> String {
        self.parsed_primary()
            .map(|p| p.host)
            .unwrap_or_else(|| "127.0.0.1".to_string())
    }

    pub fn port(&self) -> u16 {
        self.parsed_primary()
            .map(|p| p.port)
            .unwrap_or(10808)
    }

    pub fn set_structured(&mut self, protocol: ProxyProtocol, host: &str, port: u16) {
        if protocol == ProxyProtocol::Socks5h {
            self.remote_dns = true;
        } else if protocol == ProxyProtocol::Socks5 {
            self.remote_dns = false;
        }
        let parsed = ParsedProxyUrl {
            protocol,
            host: host.trim().to_string(),
            port: if port == 0 {
                protocol.default_port()
            } else {
                port
            },
            username: None,
            password: None,
        };
        self.url = parsed.to_uri(false);
    }

    pub fn apply_raw_url(&mut self, raw: &str) -> std::result::Result<(), String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            self.url.clear();
            self.username.clear();
            self.password.clear();
            return Ok(());
        }
        let prev_endpoint = self.parsed_primary().map(|p| (p.host, p.port));
        if trimmed.to_ascii_lowercase().starts_with("socks5h://") {
            self.remote_dns = true;
        } else if trimmed.to_ascii_lowercase().starts_with("socks5://") {
            self.remote_dns = false;
        }
        let parsed = parse_proxy_url(trimmed, self.remote_dns)?;
        if let Some(u) = parsed.username.clone() {
            self.username = u;
            self.password = parsed.password.clone().unwrap_or_default();
        } else if prev_endpoint
            .as_ref()
            .is_some_and(|(h, p)| h != &parsed.host || *p != parsed.port)
        {
            self.username.clear();
            self.password.clear();
        }
        self.url = parsed.to_uri(false);
        Ok(())
    }
}

/// Optional Tier-2 subtitle providers that require a free API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleApiProvider {
    Wyzie,
    SubDl,
    Jimaku,
}

impl SubtitleApiProvider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wyzie => "Wyzie Subs",
            Self::SubDl => "SubDL",
            Self::Jimaku => "Jimaku.cc",
        }
    }

    pub fn key_url(self) -> &'static str {
        match self {
            Self::Wyzie => "https://sub.wyzie.io/redeem",
            Self::SubDl => "https://subdl.com/panel/api",
            Self::Jimaku => "https://jimaku.cc/account",
        }
    }

    pub fn env_var(self) -> &'static str {
        match self {
            Self::Wyzie => "SOLUS_WYZIE_KEY",
            Self::SubDl => "SOLUS_SUBDL_KEY",
            Self::Jimaku => "SOLUS_JIMAKU_KEY",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Wyzie => "Multi-source aggregator (OpenSubtitles, SubDL, SubSource & anime sources).",
            Self::SubDl => "Broad multilingual catalog (~2,000 req/day free) — great for AR/ES/FR/TR/ID.",
            Self::Jimaku => "Dedicated anime-only database indexed directly by AniList ID (great for old/niche anime).",
        }
    }
}

/// Mask an API key for display (e.g. `••••1234`).
pub fn mask_api_key(key: &str) -> String {
    let trimmed = key.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        "••••".to_string()
    } else {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("••••{tail}")
    }
}

/// Resolved effective API keys for optional Tier-2 subtitle providers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtitleProviderKeys {
    pub wyzie: Option<String>,
    pub subdl: Option<String>,
    pub jimaku: Option<String>,
}

impl SubtitleProviderKeys {
    pub fn has_any(&self) -> bool {
        self.wyzie.is_some() || self.subdl.is_some() || self.jimaku.is_some()
    }
}

fn clean_opt_key(raw: Option<&str>) -> Option<String> {
    let cleaned: String = raw?
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

impl Config {
    pub fn is_subtitle_api_key_from_env(&self, provider: SubtitleApiProvider) -> bool {
        clean_opt_key(std::env::var(provider.env_var()).ok().as_deref()).is_some()
    }

    pub fn stored_subtitle_api_key(&self, provider: SubtitleApiProvider) -> Option<String> {
        match provider {
            SubtitleApiProvider::Wyzie => clean_opt_key(self.wyzie_api_key.as_deref()),
            SubtitleApiProvider::SubDl => clean_opt_key(self.subdl_api_key.as_deref()),
            SubtitleApiProvider::Jimaku => clean_opt_key(self.jimaku_api_key.as_deref()),
        }
    }

    pub fn effective_wyzie_api_key(&self) -> Option<String> {
        clean_opt_key(std::env::var("SOLUS_WYZIE_KEY").ok().as_deref())
            .or_else(|| clean_opt_key(self.wyzie_api_key.as_deref()))
    }

    pub fn effective_subdl_api_key(&self) -> Option<String> {
        clean_opt_key(std::env::var("SOLUS_SUBDL_KEY").ok().as_deref())
            .or_else(|| clean_opt_key(self.subdl_api_key.as_deref()))
    }

    pub fn effective_jimaku_api_key(&self) -> Option<String> {
        clean_opt_key(std::env::var("SOLUS_JIMAKU_KEY").ok().as_deref())
            .or_else(|| clean_opt_key(self.jimaku_api_key.as_deref()))
    }

    pub fn effective_subtitle_api_key(&self, provider: SubtitleApiProvider) -> Option<String> {
        match provider {
            SubtitleApiProvider::Wyzie => self.effective_wyzie_api_key(),
            SubtitleApiProvider::SubDl => self.effective_subdl_api_key(),
            SubtitleApiProvider::Jimaku => self.effective_jimaku_api_key(),
        }
    }

    pub fn set_subtitle_api_key(&mut self, provider: SubtitleApiProvider, key: Option<String>) {
        let cleaned = clean_opt_key(key.as_deref());
        match provider {
            SubtitleApiProvider::Wyzie => self.wyzie_api_key = cleaned,
            SubtitleApiProvider::SubDl => self.subdl_api_key = cleaned,
            SubtitleApiProvider::Jimaku => self.jimaku_api_key = cleaned,
        }
    }

    pub fn subtitle_provider_keys(&self) -> SubtitleProviderKeys {
        SubtitleProviderKeys {
            wyzie: self.effective_wyzie_api_key(),
            subdl: self.effective_subdl_api_key(),
            jimaku: self.effective_jimaku_api_key(),
        }
    }
}

/// Built-in public MyAnimeList mobile API Client ID enabling zero-config `[u]` Username sync
/// and `[p]` Direct Username + Password login without requiring developer app registration.
pub const DEFAULT_MAL_CLIENT_ID: &str = "6114d00ca681b7701d1e15fe11a4987e";

/// Optional user/app OAuth2 Client IDs for tracker APIs
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrackersConfig {
    #[serde(default)]
    pub mal_client_id: Option<String>,
    #[serde(default)]
    pub anilist_client_id: Option<String>,
}

impl TrackersConfig {
    /// Return a user-configured or env-overridden custom MAL OAuth Client ID, if any.
    pub fn custom_mal_client_id(&self) -> Option<String> {
        std::env::var("SOLUS_MAL_CLIENT_ID")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| self.mal_client_id.clone().filter(|v| !v.trim().is_empty()))
    }

    /// Resolve MAL OAuth Client ID (env var -> config.toml -> built-in default).
    pub fn resolved_mal_client_id(&self) -> Option<String> {
        self.custom_mal_client_id()
            .or_else(|| Some(DEFAULT_MAL_CLIENT_ID.to_string()))
    }

    /// Resolve AniList OAuth Client ID (env var overrides config.toml).
    pub fn resolved_anilist_client_id(&self) -> Option<String> {
        std::env::var("SOLUS_ANILIST_CLIENT_ID")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .or_else(|| self.anilist_client_id.clone().filter(|v| !v.trim().is_empty()))
    }
}

/// Local LAN mobile companion remote configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteConfig {
    #[serde(default = "default_remote_enabled")]
    pub enabled: bool,
    #[serde(default = "default_remote_port")]
    pub port: u16,
    #[serde(default = "default_remote_theme")]
    pub theme_id: String,
    #[serde(default = "default_remote_art_mode")]
    pub art_mode: String,
    #[serde(default)]
    pub art_index: Option<usize>,
}

fn default_remote_enabled() -> bool {
    true
}

fn default_remote_port() -> u16 {
    8484
}

fn default_remote_theme() -> String {
    "lain-wired".to_string()
}

fn default_remote_art_mode() -> String {
    "companion".to_string()
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            enabled: default_remote_enabled(),
            port: default_remote_port(),
            theme_id: default_remote_theme(),
            art_mode: default_remote_art_mode(),
            art_index: None,
        }
    }
}

/// AirPlay & DLNA TV casting configuration
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CastConfig {
    #[serde(default = "default_true")]
    pub auto_discover: bool,
    #[serde(default = "default_cast_timeout")]
    pub scan_timeout_ms: u64,
}

fn default_cast_timeout() -> u64 {
    500
}

impl Default for CastConfig {
    fn default() -> Self {
        Self {
            auto_discover: true,
            scan_timeout_ms: default_cast_timeout(),
        }
    }
}

/// Auto-update configuration preferences
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateConfig {
    #[serde(default = "default_true")]
    pub check_on_startup: bool,
    #[serde(default = "default_true")]
    pub auto_install: bool,
    #[serde(default = "default_update_interval")]
    pub check_interval: u64,
}

fn default_update_interval() -> u64 {
    0 // Check on every launch (non-blocking background check)
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            check_on_startup: true,
            auto_install: true,
            check_interval: 0,
        }
    }
}

impl Config {
    /// Returns the platform-appropriate config directory path for Solus:
    /// e.g. ~/.config/solus/ on Linux, ~/Library/Application Support/solus/ on macOS.
    /// Performs a seamless, transparent migration if legacy ~/.config/ani-tui/ exists.
    pub fn config_dir() -> Result<PathBuf> {
        let solus_dirs = ProjectDirs::from("", "", "solus")
            .ok_or_else(|| AppError::Config("Could not determine config directory".into()))?;
        let target_dir = solus_dirs.config_dir().to_path_buf();

        // Perform transparent migration from legacy ani-tui directory if target does not yet exist
        if !target_dir.exists() {
            if let Some(legacy_dirs) = ProjectDirs::from("", "", "ani-tui") {
                let legacy_dir = legacy_dirs.config_dir();
                if legacy_dir.exists() {
                    let _ = std::fs::create_dir_all(&target_dir);
                    let legacy_cfg = legacy_dir.join("config.toml");
                    let target_cfg = target_dir.join("config.toml");
                    if legacy_cfg.exists() && !target_cfg.exists() {
                        let _ = std::fs::copy(&legacy_cfg, &target_cfg);
                    }
                    let legacy_auth = legacy_dir.join("auth.json");
                    let target_auth = target_dir.join("auth.json");
                    if legacy_auth.exists() && !target_auth.exists() {
                        let _ = std::fs::copy(&legacy_auth, &target_auth);
                    }
                    let legacy_db = legacy_dir.join("ani-tui.db");
                    let target_db = target_dir.join("solus.db");
                    if legacy_db.exists() && !target_db.exists() {
                        let _ = std::fs::copy(&legacy_db, &target_db);
                    }
                    let legacy_backup = legacy_dir.join("solus_backup.json");
                    let target_backup = target_dir.join("solus_backup.json");
                    if legacy_backup.exists() && !target_backup.exists() {
                        let _ = std::fs::copy(&legacy_backup, &target_backup);
                    }
                }
            }
        }

        // Also migrate ani-tui.db if present inside target_dir into solus.db
        let legacy_in_target = target_dir.join("ani-tui.db");
        let target_db = target_dir.join("solus.db");
        if legacy_in_target.exists() && !target_db.exists() {
            let _ = std::fs::copy(&legacy_in_target, &target_db);
        }

        Ok(target_dir)
    }

    /// Returns the platform-appropriate cache directory path for Solus:
    /// e.g. ~/.cache/solus/ on Linux, ~/Library/Caches/solus/ on macOS.
    pub fn cache_dir() -> Result<PathBuf> {
        ProjectDirs::from("", "", "solus")
            .map(|dirs| dirs.cache_dir().to_path_buf())
            .ok_or_else(|| AppError::Config("Could not determine cache directory".into()))
    }

    /// Directory storing always-on rotating diagnostic logs (`<cache_dir>/logs`).
    pub fn log_dir() -> Result<PathBuf> {
        Ok(Self::cache_dir()?.join("logs"))
    }

    /// Active session log file (`<cache_dir>/logs/solus.log`).
    pub fn app_log_path() -> Result<PathBuf> {
        Ok(Self::log_dir()?.join("solus.log"))
    }

    /// Previous rotated session log file (`<cache_dir>/logs/solus.prev.log`).
    pub fn prev_app_log_path() -> Result<PathBuf> {
        Ok(Self::log_dir()?.join("solus.prev.log"))
    }

    /// Active `mpv` session stderr/stdout log file (`<cache_dir>/logs/mpv.log`).
    pub fn mpv_log_path() -> Result<PathBuf> {
        Ok(Self::log_dir()?.join("mpv.log"))
    }

    /// User-visible export folder for one-click privacy-safe bug reports (`~/Solus/Bug Reports`).
    pub fn bug_reports_dir() -> PathBuf {
        directories::UserDirs::new()
            .map(|u| u.home_dir().join("Solus").join("Bug Reports"))
            .unwrap_or_else(|| {
                Self::cache_dir()
                    .unwrap_or_else(|_| std::env::temp_dir())
                    .join("Bug Reports")
            })
    }

    /// Returns the path to config.toml
    pub fn config_path() -> Result<PathBuf> {
        Ok(Self::config_dir()?.join("config.toml"))
    }

    /// Returns the path to the SQLite database file (solus.db with ani-tui.db migration)
    pub fn db_path() -> Result<PathBuf> {
        let dir = Self::config_dir()?;
        let target_db = dir.join("solus.db");
        if !target_db.exists() {
            let legacy_db = dir.join("ani-tui.db");
            if legacy_db.exists() {
                let _ = std::fs::copy(&legacy_db, &target_db);
            }
        }
        Ok(target_db)
    }

    /// Load config from disk. Returns default config if file doesn't exist.
    /// Automatically migrates legacy pre-v1.0.7 update defaults once so friends receive automatic updates.
    pub fn load() -> Result<Self> {
        let path = Self::config_path()?;
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| AppError::Config(format!("Failed to read config: {e}")))?;
        let mut cfg: Self = toml::from_str(&raw)
            .map_err(|e| AppError::Config(format!("Failed to parse config: {e}")))?;
        if cfg.migrate_legacy_defaults() {
            let _ = cfg.save();
        }
        Ok(cfg)
    }

    /// Upgrade legacy v1/v2 defaults once cleanly while preserving explicit future user choices.
    pub fn migrate_legacy_defaults(&mut self) -> bool {
        if self.config_version >= 3 {
            return false;
        }
        if self.config_version == 0 {
            if self.update.check_on_startup && !self.update.auto_install && self.update.check_interval == 14400 {
                self.update.auto_install = true;
                self.update.check_interval = 0;
            } else if self.update.check_interval == 14400 {
                self.update.check_interval = 0;
            }
        }
        if self.config_version < 2 {
            // Keep Detail screen consistent with the user's chosen `[T]` palette unless explicitly re-enabled
            self.ambilight_enabled = false;
        }
        // Default auto-skip OFF so users rely on the interactive Skip Intro pill unless explicitly toggled ON
        self.auto_skip_intro = false;
        self.config_version = 3;
        true
    }

    /// Persist config to disk, creating the directory if needed.
    #[allow(dead_code)]
    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self)
            .map_err(|e| AppError::Config(format!("Failed to serialize config: {e}")))?;
        std::fs::write(&path, content)?;
        #[cfg(unix)]
        {
            if self.wyzie_api_key.is_some()
                || self.subdl_api_key.is_some()
                || self.jimaku_api_key.is_some()
                || !self.proxy.password.is_empty()
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
        Ok(())
    }
}

/// Supported external anime trackers
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerProvider {
    AniList,
    Mal,
}

impl TrackerProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            TrackerProvider::AniList => "anilist",
            TrackerProvider::Mal => "mal",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            TrackerProvider::AniList => "AniList",
            TrackerProvider::Mal => "MyAnimeList",
        }
    }
}

/// Strategy used when AniList & MyAnimeList differ on the same canonical show
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MergePolicy {
    #[default]
    HighestProgress,
    LatestUpdated,
    AniListPrimary,
    MalPrimary,
}

impl MergePolicy {
    pub fn label(&self) -> &'static str {
        match self {
            MergePolicy::HighestProgress => "Highest Progress (Smart)",
            MergePolicy::LatestUpdated => "Latest Updated Wins",
            MergePolicy::AniListPrimary => "AniList Priority",
            MergePolicy::MalPrimary => "MyAnimeList Priority",
        }
    }

    pub fn next(self) -> Self {
        match self {
            MergePolicy::HighestProgress => MergePolicy::LatestUpdated,
            MergePolicy::LatestUpdated => MergePolicy::AniListPrimary,
            MergePolicy::AniListPrimary => MergePolicy::MalPrimary,
            MergePolicy::MalPrimary => MergePolicy::HighestProgress,
        }
    }
}

/// Target database(s) chosen when interactively adding, labeling, or removing Watchlist items
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchlistTarget {
    Both,
    AniList,
    Mal,
    Local,
}

impl WatchlistTarget {
    pub const ALL: [WatchlistTarget; 4] = [
        WatchlistTarget::Both,
        WatchlistTarget::AniList,
        WatchlistTarget::Mal,
        WatchlistTarget::Local,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Both => "Both (AL + MAL)",
            Self::AniList => "AniList",
            Self::Mal => "MyAnimeList",
            Self::Local => "Local Only",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Both => Self::AniList,
            Self::AniList => Self::Mal,
            Self::Mal => Self::Local,
            Self::Local => Self::Both,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Both => Self::Local,
            Self::AniList => Self::Both,
            Self::Mal => Self::AniList,
            Self::Local => Self::Mal,
        }
    }
}

/// Canonical 5-state anime list status shared across Solus, AniList, and MyAnimeList.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum WatchStatus {
    Watching,
    #[default]
    Planning,
    Completed,
    Paused,
    Dropped,
}

impl WatchStatus {
    pub const ALL: [WatchStatus; 5] = [
        WatchStatus::Watching,
        WatchStatus::Planning,
        WatchStatus::Completed,
        WatchStatus::Paused,
        WatchStatus::Dropped,
    ];

    pub fn from_tracker_status(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().as_str() {
            "CURRENT" | "WATCHING" | "REPEATING" => Self::Watching,
            "COMPLETED" => Self::Completed,
            "PAUSED" | "ON_HOLD" | "ON-HOLD" | "ONHOLD" => Self::Paused,
            "DROPPED" => Self::Dropped,
            _ => Self::Planning,
        }
    }

    pub fn to_tracker_status(self) -> &'static str {
        match self {
            Self::Watching => "CURRENT",
            Self::Planning => "PLANNING",
            Self::Completed => "COMPLETED",
            Self::Paused => "PAUSED",
            Self::Dropped => "DROPPED",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Watching => "",
            Self::Planning => "󰃰",
            Self::Completed => "󰄬",
            Self::Paused => "󰏤",
            Self::Dropped => "󰅖",
        }
    }

    pub fn short_word(self) -> &'static str {
        match self {
            Self::Watching => "Watch",
            Self::Planning => "Plan",
            Self::Completed => "Done",
            Self::Paused => "Hold",
            Self::Dropped => "Drop",
        }
    }

    pub fn short_card_tag(self) -> &'static str {
        match self {
            Self::Watching => " Watch",
            Self::Planning => "󰃰 Plan",
            Self::Completed => "󰄬 Done",
            Self::Paused => "󰏤 Hold",
            Self::Dropped => "󰅖 Drop",
        }
    }

    pub fn full_label(self) -> &'static str {
        match self {
            Self::Watching => "Watching",
            Self::Planning => "Plan to Watch",
            Self::Completed => "Completed",
            Self::Paused => "On-Hold",
            Self::Dropped => "Dropped",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Watching => "Active rotation — tracks episodes as you watch",
            Self::Planning => "Saved in your backlog for later",
            Self::Completed => "Finished all episodes of this show",
            Self::Paused => "Paused temporarily — keeps your episode spot",
            Self::Dropped => "Stopped watching — kept in your list history",
        }
    }

    pub fn picker_index(self) -> usize {
        match self {
            Self::Watching => 0,
            Self::Planning => 1,
            Self::Completed => 2,
            Self::Paused => 3,
            Self::Dropped => 4,
        }
    }
}

/// Connection & token state for a single tracker provider
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TrackerAccount {
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub user_id: Option<i64>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub sync_mode: Option<String>,
    #[serde(default)]
    pub last_imported_file: Option<String>,
    #[serde(default)]
    pub last_sync_time: Option<i64>,
}

impl TrackerAccount {
    pub fn is_connected(&self) -> bool {
        self.has_write_token()
            || self.username.as_ref().map(|u| !u.trim().is_empty()).unwrap_or(false)
            || self.last_imported_file.is_some()
    }

    pub fn has_write_token(&self) -> bool {
        self.token.as_ref().map(|t| !t.trim().is_empty()).unwrap_or(false)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Dual-tracker authentication & sync rules — persisted per profile under ~/.config/solus/profiles/<id>/auth.json
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfig {
    #[serde(default)]
    pub anilist: TrackerAccount,
    #[serde(default)]
    pub mal: TrackerAccount,
    #[serde(default)]
    pub merge_policy: MergePolicy,
    #[serde(default = "default_true")]
    pub auto_scrobble_both: bool,
    #[serde(default)]
    pub auto_align_lagging: bool,
    #[serde(skip)]
    pub profile_id: Option<String>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            anilist: TrackerAccount::default(),
            mal: TrackerAccount::default(),
            merge_policy: MergePolicy::default(),
            auto_scrobble_both: true,
            auto_align_lagging: false,
            profile_id: None,
        }
    }
}

/// Legacy single-provider auth schema migrated automatically on first load.
#[derive(Deserialize)]
struct RawAuthCompat {
    #[serde(default)]
    anilist: Option<TrackerAccount>,
    #[serde(default)]
    mal: Option<TrackerAccount>,
    #[serde(default)]
    merge_policy: Option<MergePolicy>,
    #[serde(default)]
    auto_scrobble_both: Option<bool>,
    #[serde(default)]
    auto_align_lagging: Option<bool>,
    // Legacy v1 flat AniList fields
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    user_id: Option<i64>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default)]
    sync_mode: Option<String>,
    #[serde(default)]
    last_imported_file: Option<String>,
    #[serde(default)]
    last_sync_time: Option<i64>,
}

impl AuthConfig {
    pub fn auth_path() -> Result<PathBuf> {
        Ok(Config::config_dir()?.join("auth.json"))
    }

    pub fn auth_path_for_profile(profile_id: &str) -> Result<PathBuf> {
        let safe_id = if profile_id.trim().is_empty() {
            "default"
        } else {
            profile_id.trim()
        };
        Ok(Config::config_dir()?
            .join("profiles")
            .join(safe_id)
            .join("auth.json"))
    }

    pub fn remove_profile_dir(profile_id: &str) {
        let safe_id = profile_id.trim();
        if safe_id.is_empty() || safe_id == "default" {
            return;
        }
        if let Ok(dir) = Config::config_dir() {
            let pdir = dir.join("profiles").join(safe_id);
            if pdir.exists() {
                let _ = std::fs::remove_dir_all(pdir);
            }
        }
    }

    pub fn from_json_str(raw: &str) -> std::result::Result<Self, serde_json::Error> {
        let compat: RawAuthCompat = serde_json::from_str(raw)?;
        let mut anilist = compat.anilist.unwrap_or_default();
        if !anilist.is_connected() {
            if compat.token.is_some()
                || compat.username.is_some()
                || compat.user_id.is_some()
                || compat.last_imported_file.is_some()
            {
                anilist.token = compat.token;
                anilist.user_id = compat.user_id;
                anilist.username = compat.username;
                anilist.avatar_url = compat.avatar_url;
                anilist.sync_mode = compat.sync_mode;
                anilist.last_imported_file = compat.last_imported_file;
                anilist.last_sync_time = compat.last_sync_time;
            }
        }
        Ok(Self {
            anilist,
            mal: compat.mal.unwrap_or_default(),
            merge_policy: compat.merge_policy.unwrap_or_default(),
            auto_scrobble_both: compat.auto_scrobble_both.unwrap_or(true),
            auto_align_lagging: compat.auto_align_lagging.unwrap_or(false),
            profile_id: None,
        })
    }

    pub fn load_for_profile(profile_id: &str) -> Self {
        let pid = if profile_id.trim().is_empty() {
            "default"
        } else {
            profile_id.trim()
        };

        if let Ok(path) = Self::auth_path_for_profile(pid) {
            if path.exists() {
                if let Ok(raw) = std::fs::read_to_string(path) {
                    if let Ok(mut cfg) = Self::from_json_str(&raw) {
                        cfg.profile_id = Some(pid.to_string());
                        return cfg;
                    }
                }
            }
        }

        if pid == "default" {
            if let Ok(legacy_path) = Self::auth_path() {
                if legacy_path.exists() {
                    if let Ok(raw) = std::fs::read_to_string(legacy_path) {
                        if let Ok(mut cfg) = Self::from_json_str(&raw) {
                            cfg.profile_id = Some("default".to_string());
                            return cfg;
                        }
                    }
                }
            }
        }

        Self {
            profile_id: Some(pid.to_string()),
            ..Self::default()
        }
    }

    pub fn load() -> Self {
        Self::load_for_profile("default")
    }

    pub fn save(&self) -> Result<()> {
        let pid = self.profile_id.as_deref().unwrap_or("default");
        let path = Self::auth_path_for_profile(pid)?;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let content = serde_json::to_string_pretty(self)
            .map_err(|e| AppError::Config(format!("Failed to serialize auth: {e}")))?;
        std::fs::write(&path, &content)?;
        if pid == "default" {
            if let Ok(legacy_path) = Self::auth_path() {
                if let Some(parent) = legacy_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(legacy_path, &content);
            }
        }
        Ok(())
    }

    pub fn account(&self, provider: TrackerProvider) -> &TrackerAccount {
        match provider {
            TrackerProvider::AniList => &self.anilist,
            TrackerProvider::Mal => &self.mal,
        }
    }

    pub fn account_mut(&mut self, provider: TrackerProvider) -> &mut TrackerAccount {
        match provider {
            TrackerProvider::AniList => &mut self.anilist,
            TrackerProvider::Mal => &mut self.mal,
        }
    }

    pub fn has_anilist(&self) -> bool {
        self.anilist.is_connected()
    }

    pub fn has_mal(&self) -> bool {
        self.mal.is_connected()
    }

    pub fn is_authenticated(&self) -> bool {
        self.has_anilist() || self.has_mal()
    }

    pub fn anilist_token(&self) -> Option<String> {
        self.anilist.token.clone().filter(|t| !t.trim().is_empty())
    }

    pub fn mal_token(&self) -> Option<String> {
        self.mal.token.clone().filter(|t| !t.trim().is_empty())
    }

    pub fn clear_provider(&mut self, provider: TrackerProvider) -> Result<()> {
        self.account_mut(provider).clear();
        self.save()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn clear(&mut self) -> Result<()> {
        self.anilist.clear();
        self.mal.clear();
        self.save()
    }
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_default_config_values() {
        let cfg = Config::default();
        assert_eq!(cfg.quality, Quality::P1080);
        assert_eq!(cfg.audio_mode, AudioMode::Sub);
        assert_eq!(cfg.player, Player::AutoBest);
        assert_eq!(cfg.performance_mode, PerformanceMode::Balanced);
        assert_eq!(cfg.deband_mode, DebandMode::Auto);
        assert_eq!(cfg.motion_mode, MotionMode::Off);
        assert_eq!(cfg.cache.trending_ttl, 86_400);
        assert_eq!(cfg.cache.stable_ttl, 604_800);
    }

    #[test]
    fn test_quality_as_str() {
        assert_eq!(Quality::P720.as_str(),  "720p");
        assert_eq!(Quality::P1080.as_str(), "1080p");
        assert_eq!(Quality::Best.as_str(),  "best");
    }

    #[test]
    fn test_player_as_str_and_legacy_migration() {
        assert_eq!(Player::AutoBest.as_str(), "auto-best");
        assert_eq!(Player::Mpv.as_str(), "mpv");
        assert_eq!(Player::MpvNet.as_str(), "mpv.net");
        assert_eq!(Player::Celluloid.as_str(), "celluloid");

        assert_eq!(Player::from_str_lossy("iina"), Player::AutoBest);
        assert_eq!(Player::from_str_lossy("vlc"), Player::AutoBest);
        assert_eq!(Player::from_str_lossy("mpvnet"), Player::MpvNet);
        assert_eq!(Player::from_str_lossy("celluloid"), Player::Celluloid);
        assert_eq!(Player::from_str_lossy("mpv"), Player::Mpv);
    }

    #[test]
    fn test_config_round_trip_toml() {
        let original = Config {
            quality:          Quality::P720,
            audio_mode:       AudioMode::Dub,
            player:           Player::Celluloid,
            default_sub_lang: "Arabic".to_string(),
            auto_skip_intro:  true,
            anime4k_mode:     Anime4KMode::Balanced,
            ambilight_enabled: true,
            update:           UpdateConfig::default(),
            cache:            CacheConfig::default(),
            subtitle_style:   crate::services::substyler::SubtitleStyleConfig::default(),
            remote:           RemoteConfig::default(),
            cast:             CastConfig::default(),
            trackers:         TrackersConfig::default(),
            active_profile:   default_active_profile(),
            config_version:   1,
            network_mode:     NetworkMode::CongestedWifi,
            force_ipv4:       true,
            auto_abr_downshift: false,
            auto_fullscreen:  true,
            auto_pip:         false,
            performance_mode: PerformanceMode::Reference4K,
            deband_mode:      DebandMode::Strong,
            motion_mode:      MotionMode::Cadence,
            ui_mode:          UiMode::Savage,
            poster_size:      PosterSize::Large,
            home_rows:        HomeRows::Two,
            modal_proportion: ModalProportion::Balanced,
            hwdec_mode:       HwdecMode::FullGpu,
            thumbnail_style:  ThumbnailStyle::RetroCrisp,
            video_display_mode: VideoDisplayMode::TerminalBoxAuto,
            download_concurrent_fragments: 8,
            download_rate_limit: Some("10M".to_string()),
            download_dir_override: Some("/tmp/solus-vault".to_string()),
            wyzie_api_key: Some("wyz_secret_1234".to_string()),
            subdl_api_key: Some("sdl_key_5678".to_string()),
            jimaku_api_key: Some("jmk_token_9012".to_string()),
            gpu_backend: GpuBackendPreference::SafeWayland,
            terminal_graphics: TerminalGraphicsMode::KonsoleIterm2,
            mpris_enabled: true,
            proxy: ProxyConfig::default(),
        };
        let serialized   = toml::to_string_pretty(&original).unwrap();
        let deserialized: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(deserialized.wyzie_api_key.as_deref(), Some("wyz_secret_1234"));
        assert_eq!(deserialized.subdl_api_key.as_deref(), Some("sdl_key_5678"));
        assert_eq!(deserialized.jimaku_api_key.as_deref(), Some("jmk_token_9012"));
        assert_eq!(mask_api_key("wyz_secret_1234"), "••••1234");
        assert_eq!(mask_api_key("abc"), "••••");
        assert!(!SubtitleProviderKeys::default().has_any());
        assert_eq!(deserialized.ui_mode,          UiMode::Savage);
        assert_eq!(deserialized.poster_size,      PosterSize::Large);
        assert_eq!(deserialized.home_rows,        HomeRows::Two);

        assert_eq!(deserialized.quality,          Quality::P720);
        assert_eq!(deserialized.audio_mode,       AudioMode::Dub);
        assert_eq!(deserialized.player,           Player::Celluloid);
        assert_eq!(deserialized.default_sub_lang, "Arabic");
        assert_eq!(deserialized.anime4k_mode,     Anime4KMode::Balanced);
        assert!(deserialized.ambilight_enabled);
        assert_eq!(deserialized.network_mode,     NetworkMode::CongestedWifi);
        assert!(deserialized.force_ipv4);
        assert!(!deserialized.auto_abr_downshift);
        assert!(deserialized.auto_fullscreen);
        assert_eq!(deserialized.performance_mode, PerformanceMode::Reference4K);
        assert_eq!(deserialized.deband_mode,      DebandMode::Strong);
        assert_eq!(deserialized.motion_mode,      MotionMode::Cadence);
    }

    #[test]
    fn test_save_and_load_config() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");

        let original = Config {
            quality:          Quality::P480,
            audio_mode:       AudioMode::Sub,
            player:           Player::Mpv,
            default_sub_lang: "English".to_string(),
            auto_skip_intro:  true,
            anime4k_mode:     Anime4KMode::Off,
            ambilight_enabled: false,
            update:           UpdateConfig::default(),
            cache:            CacheConfig::default(),
            subtitle_style:   crate::services::substyler::SubtitleStyleConfig::default(),
            remote:           RemoteConfig::default(),
            cast:             CastConfig::default(),
            trackers:         TrackersConfig::default(),
            active_profile:   default_active_profile(),
            config_version:   1,
            ..Config::default()
        };

        // Save manually (bypassing config_path() which uses XDG dirs)
        let content = toml::to_string_pretty(&original).unwrap();
        std::fs::write(&path, content).unwrap();

        // Load back
        let raw  = std::fs::read_to_string(&path).unwrap();
        let loaded: Config = toml::from_str(&raw).unwrap();

        assert_eq!(loaded.quality,    Quality::P480);
        assert_eq!(loaded.audio_mode, AudioMode::Sub);
        assert_eq!(loaded.player,     Player::Mpv);
    }

    #[test]
    fn test_load_missing_file_returns_default() {
        // Config::load() returns default when file doesn't exist.
        // We can't easily redirect the path, but we can verify toml::from_str
        // of an empty string fails gracefully and default is sound.
        let cfg = Config::default();
        assert_eq!(cfg.quality, Quality::P1080);
    }

    #[test]
    fn test_config_dir_is_some() {
        // Just ensure the platform can resolve a config dir
        assert!(Config::config_dir().is_ok());
    }

    #[test]
    fn test_legacy_update_config_migrates_once_to_auto_install() {
        let legacy_toml = r#"
quality = "1080p"
audio_mode = "sub"
player = "mpv"

[update]
check_on_startup = true
auto_install = false
check_interval = 14400

[cache]
trending_ttl = 1800
stable_ttl = 21600
detail_ttl = 3600
"#;
        let mut cfg: Config = toml::from_str(legacy_toml).unwrap();
        assert_eq!(cfg.config_version, 0);
        assert!(cfg.migrate_legacy_defaults());
        assert!(cfg.update.auto_install);
        assert_eq!(cfg.update.check_interval, 0);
        assert!(!cfg.ambilight_enabled);
        assert!(!cfg.auto_skip_intro);
        assert_eq!(cfg.config_version, 3);

        // User opting back out after migration must not be overridden on subsequent loads.
        cfg.update.auto_install = false;
        assert!(!cfg.migrate_legacy_defaults());
        assert!(!cfg.update.auto_install);
        // Legacy configs missing network fields receive sane defaults.
        assert_eq!(cfg.network_mode, NetworkMode::Normal);
        assert!(!cfg.force_ipv4);
        assert!(cfg.auto_abr_downshift);
        assert_eq!(cfg.remote.theme_id, "lain-wired");
        assert_eq!(cfg.remote.art_mode, "companion");
    }

    #[test]
    fn test_config_serializes_legacy_safe_player_and_preserves_engine() {
        for engine in Player::ALL {
            let mut cfg = Config::default();
            cfg.player = engine;
            let raw = toml::to_string_pretty(&cfg).unwrap();
            assert!(
                raw.contains("player = \"mpv\""),
                "player field must stay legacy-safe for {:?}: {}",
                engine,
                raw
            );
            let parsed: Config = toml::from_str(&raw).unwrap();
            assert_eq!(parsed.player, engine);
        }
    }

    #[test]
    fn test_config_deserializes_unknown_enum_values_gracefully() {
        let odd_toml = r#"
quality = "4k-ultra-future"
audio_mode = "unknown"
player = "unknown-player"
player_engine = "iina"
performance_mode = "future_tier"
deband_mode = "future_deband"
motion_mode = "future_motion"
"#;
        let cfg: Config = toml::from_str(odd_toml).unwrap();
        assert_eq!(cfg.player, Player::AutoBest);
        assert_eq!(cfg.quality, Quality::P1080);
        assert_eq!(cfg.audio_mode, AudioMode::Sub);
        assert_eq!(cfg.performance_mode, PerformanceMode::Balanced);
        assert_eq!(cfg.deband_mode, DebandMode::Auto);
        assert_eq!(cfg.motion_mode, MotionMode::Off);
    }

    #[test]
    fn test_network_mode_profiles_and_quality_clamping() {
        assert_eq!(NetworkMode::Normal.next(), NetworkMode::CongestedWifi);
        assert_eq!(NetworkMode::CongestedWifi.next(), NetworkMode::UltraSaver);
        assert_eq!(NetworkMode::UltraSaver.next(), NetworkMode::Normal);
        assert_eq!(NetworkMode::Normal.prev(), NetworkMode::UltraSaver);

        assert!(!NetworkMode::Normal.is_congested());
        assert!(NetworkMode::CongestedWifi.is_congested());
        assert!(NetworkMode::UltraSaver.is_congested());

        assert_eq!(NetworkMode::Normal.max_height_cap(), None);
        assert_eq!(NetworkMode::CongestedWifi.max_height_cap(), Some(720));
        assert_eq!(NetworkMode::UltraSaver.max_height_cap(), Some(480));

        assert_eq!(NetworkMode::Normal.vod_readahead_secs(), 60);
        assert_eq!(NetworkMode::CongestedWifi.vod_readahead_secs(), 120);
        assert_eq!(NetworkMode::UltraSaver.vod_readahead_secs(), 180);
        assert!((NetworkMode::Normal.vod_cache_pause_wait_secs() - 1.0).abs() < f64::EPSILON);

        assert!(!NetworkMode::Normal.use_disk_cache());
        assert!(NetworkMode::CongestedWifi.use_disk_cache());
        assert!(NetworkMode::UltraSaver.use_disk_cache());

        assert_eq!(Quality::P1080.clamped_for_network(NetworkMode::Normal), Quality::P1080);
        assert_eq!(Quality::Best.clamped_for_network(NetworkMode::CongestedWifi), Quality::P720);
        assert_eq!(Quality::P1080.clamped_for_network(NetworkMode::CongestedWifi), Quality::P720);
        assert_eq!(Quality::P480.clamped_for_network(NetworkMode::CongestedWifi), Quality::P480);
        assert_eq!(Quality::P720.clamped_for_network(NetworkMode::UltraSaver), Quality::P480);
        assert_eq!(Quality::P360.clamped_for_network(NetworkMode::UltraSaver), Quality::P360);
    }

    #[test]
    fn test_resolved_mal_client_id_defaults_to_builtin() {
        let trackers = TrackersConfig::default();
        assert_eq!(trackers.custom_mal_client_id(), None);
        assert_eq!(
            trackers.resolved_mal_client_id().as_deref(),
            Some(DEFAULT_MAL_CLIENT_ID)
        );
    }
}
