//! Cross-platform hardware, `libmpv` capability, power, and thermal intelligence.
//!
//! Probes macOS, Windows, and Linux once per process (`OnceLock`) so Solus selects
//! zero-copy hardware decoders, gates `vo=gpu-next` (`libplacebo`) and `--glsl-shader-opts`
//! (`//!PARAM`) flags by actual binary support, and exposes live power/thermal snapshots for
//! the Control Hub Inspector and System Doctor.

use crate::api::player::find_binary;
use std::process::Command;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

/// Graduated auto-recovery tiers for Wayland surface / color-management disconnects
/// (e.g., Hyprland + `mpv 0.42` + Vulkan `VK_ERROR_SURFACE_LOST_KHR` / duplicate CM surface).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum WaylandCompatTier {
    #[default]
    Standard,
    /// Switches to `--force-window=yes` + `--target-colorspace-hint=no` while keeping Vulkan + `gpu-next`.
    SafeColorSurface,
    /// Switches to `--force-window=yes` + `--target-colorspace-hint=no` + `--gpu-api=opengl`.
    OpenGlFallback,
}

impl WaylandCompatTier {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::SafeColorSurface => "SafeColorSurface",
            Self::OpenGlFallback => "OpenGlFallback",
        }
    }

    pub const fn next_fallback(self) -> Option<Self> {
        match self {
            Self::Standard => Some(Self::SafeColorSurface),
            Self::SafeColorSurface => Some(Self::OpenGlFallback),
            Self::OpenGlFallback => None,
        }
    }

    /// Compute the next automatic Wayland recovery tier respecting the user's explicit GPU backend.
    pub const fn next_fallback_for(self, pref: crate::config::GpuBackendPreference) -> Option<Self> {
        use crate::config::GpuBackendPreference;
        match pref {
            GpuBackendPreference::SafeWayland => None,
            GpuBackendPreference::OpenGl | GpuBackendPreference::Vulkan => match self {
                Self::Standard => Some(Self::SafeColorSurface),
                Self::SafeColorSurface | Self::OpenGlFallback => None,
            },
            GpuBackendPreference::Auto => self.next_fallback(),
        }
    }
}

/// Detect whether the current Linux session is running under Hyprland.
pub fn is_hyprland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            return true;
        }
        std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .is_some_and(|d| d.to_ascii_lowercase().contains("hyprland"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Detect whether the current session is running under Wayland.
pub fn is_wayland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
            || std::env::var("XDG_SESSION_TYPE")
                .ok()
                .is_some_and(|v| v.eq_ignore_ascii_case("wayland"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Returns true when `stderr_text` contains an unmistakable Wayland protocol disconnect error.
pub fn is_hard_wayland_protocol_error(stderr_text: &str) -> bool {
    stderr_text.contains("CM Surface already exists")
        || (stderr_text.contains("wp_color_management_surface")
            && stderr_text.contains("already exists"))
        || (stderr_text.contains("wl_display") && stderr_text.contains("protocol error"))
}

/// Detect Wayland `wp_color_management_v1` duplicate-surface disconnects and early Vulkan
/// swapchain surface loss (`mpv 0.42` + Vulkan on Hyprland/Wayland compositors).
pub fn is_wayland_color_surface_crash_with_elapsed(
    stderr_text: &str,
    elapsed_ms: Option<u64>,
) -> bool {
    if is_hard_wayland_protocol_error(stderr_text) {
        return true;
    }
    if !stderr_text.contains("VK_ERROR_SURFACE_LOST_KHR") {
        return false;
    }
    if elapsed_ms.is_some_and(|ms| ms < 12_000) {
        return true;
    }
    !(stderr_text.contains("Exiting... (Quit)")
        || stderr_text.contains("Exiting... (End of file)"))
}

/// Convenience wrapper when process lifetime is unavailable.
pub fn is_wayland_color_surface_crash(stderr_text: &str) -> bool {
    is_wayland_color_surface_crash_with_elapsed(stderr_text, None)
}

/// Session-wide runtime GPU fallback stage if `mpv` fails to initialize its GPU context:
/// - `0`: Normal probed defaults (`vo=gpu-next`, `gpu-api=auto/vulkan/...`)
/// - `1`: Force `gpu-api=opengl`
/// - `2`: Force `vo=gpu` + `gpu-api=opengl`
static GPU_FALLBACK_STAGE: AtomicU8 = AtomicU8::new(0);

/// Returns the active runtime GPU fallback stage (`0`, `1`, or `2`).
pub fn gpu_fallback_stage() -> u8 {
    GPU_FALLBACK_STAGE.load(Ordering::Relaxed)
}

/// Advances the runtime GPU fallback stage (`0 -> 1 -> 2`), returning `Some(new_stage)`
/// or `None` if all fallbacks have already been exhausted.
pub fn advance_gpu_fallback_stage() -> Option<u8> {
    let mut cur = GPU_FALLBACK_STAGE.load(Ordering::Relaxed);
    loop {
        if cur >= 2 {
            return None;
        }
        let next = cur + 1;
        match GPU_FALLBACK_STAGE.compare_exchange_weak(
            cur,
            next,
            Ordering::SeqCst,
            Ordering::Relaxed,
        ) {
            Ok(_) => return Some(next),
            Err(actual) => cur = actual,
        }
    }
}

/// Returns true if playback stderr logs indicate a GPU / video output context failure.
pub fn has_gpu_context_init_error(logs: &[String]) -> bool {
    logs.iter().any(|line| {
        line.contains("Failed initializing any suitable GPU context")
            || line.contains("Error opening/initializing the selected video_out")
            || line.contains("Could not initialize video chain")
            || (line.contains("[vo/gpu") && (line.contains("Failed") || line.contains("Error")))
    })
}

/// Checks whether at least one Vulkan ICD manifest exists on Linux so `mpv` doesn't
/// crash trying `--gpu-api=vulkan` on systems without Vulkan drivers (e.g. minimal Asahi/VMs).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn has_linux_vulkan_icd() -> bool {
    for var in ["VK_ICD_FILENAMES", "VK_DRIVER_FILES"] {
        if let Ok(val) = std::env::var(var) {
            for entry in std::env::split_paths(&val) {
                if entry.is_file() {
                    return true;
                }
            }
        }
    }
    let icd_dirs = [
        "/usr/share/vulkan/icd.d",
        "/etc/vulkan/icd.d",
        "/usr/local/share/vulkan/icd.d",
        "/run/opengl-driver/share/vulkan/icd.d",
    ];
    for dir in icd_dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Cross-platform thermal pressure classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[allow(dead_code)]
pub enum ThermalLevel {
    #[default]
    Nominal,
    Fair,
    Serious,
    Critical,
}

#[allow(dead_code)]
impl ThermalLevel {
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Nominal => 0,
            Self::Fair => 1,
            Self::Serious => 2,
            Self::Critical => 3,
        }
    }

    pub const fn short_badge(self) -> &'static str {
        match self {
            Self::Nominal => "COOL",
            Self::Fair => "WARM",
            Self::Serious => "HOT",
            Self::Critical => "CRIT",
        }
    }

    pub fn from_celsius(temp_c: f32) -> Self {
        if temp_c >= 90.0 {
            Self::Critical
        } else if temp_c >= 82.0 {
            Self::Serious
        } else if temp_c >= 70.0 {
            Self::Fair
        } else {
            Self::Nominal
        }
    }
}

/// Primary GPU vendor identified on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(dead_code)]
pub enum GpuVendor {
    Apple,
    Nvidia,
    Amd,
    Intel,
    #[default]
    Unknown,
}

/// Static hardware & OS decoder capability snapshot detected once per session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct DeviceProfile {
    pub os_label: String,
    pub display_server: String,
    pub gpu_vendor: GpuVendor,
    pub gpu_label: String,
    pub ram_gb: Option<u32>,
    pub hw_av1_decode: bool,
    pub hw_vp9_decode: bool,
    pub hw_hevc_decode: bool,
    pub recommended_hwdec: &'static str,
    pub recommended_gpu_api: &'static str,
    pub is_laptop_or_handheld: bool,
}

#[allow(dead_code)]
impl DeviceProfile {
    pub fn has_any_hw_decode(&self) -> bool {
        self.hw_av1_decode || self.hw_vp9_decode || self.hw_hevc_decode
    }

    pub fn decode_summary(&self) -> String {
        let mut caps = Vec::new();
        if self.hw_av1_decode {
            caps.push("AV1");
        }
        if self.hw_vp9_decode {
            caps.push("VP9");
        }
        if self.hw_hevc_decode {
            caps.push("HEVC");
        }
        caps.push("H264");
        format!("HW {} ({})", caps.join("+"), self.recommended_hwdec)
    }

    pub fn inspector_header(&self) -> String {
        match self.ram_gb {
            Some(gb) => format!(
                "{} · {} ({}GB) · {}",
                self.os_label, self.gpu_label, gb, self.display_server
            ),
            None => format!("{} · {} · {}", self.os_label, self.gpu_label, self.display_server),
        }
    }
}

/// Probed software capabilities of the installed `mpv` / `libmpv` player binary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub struct PlayerCapabilities {
    pub binary_name: String,
    pub version_str: String,
    pub has_gpu_next: bool,
    pub has_shader_opts: bool,
    pub has_perceptual_gamut: bool,
    pub has_hdr_contrast_recovery: bool,
    pub has_gpu_shader_cache_dir: bool,
    pub has_vulkan: bool,
    pub has_d3d11: bool,
    pub has_opengl: bool,
    pub has_wayland_app_id: bool,
    pub has_vd_queue: bool,
}

#[allow(dead_code)]
impl PlayerCapabilities {
    pub fn conservative_fallback() -> Self {
        Self {
            binary_name: "mpv".to_string(),
            version_str: "unknown".to_string(),
            has_gpu_next: false,
            has_shader_opts: false,
            has_perceptual_gamut: false,
            has_hdr_contrast_recovery: false,
            has_gpu_shader_cache_dir: false,
            has_vulkan: false,
            has_d3d11: cfg!(target_os = "windows"),
            has_opengl: true,
            has_wayland_app_id: false,
            has_vd_queue: false,
        }
    }

    pub fn effective_vo(&self) -> &'static str {
        if gpu_fallback_stage() >= 2 {
            "gpu"
        } else if self.has_gpu_next {
            "gpu-next"
        } else {
            "gpu"
        }
    }

    pub fn effective_gpu_api(&self, dev: &DeviceProfile) -> &'static str {
        if gpu_fallback_stage() >= 1 {
            return if self.has_opengl { "opengl" } else { "auto" };
        }
        self.resolve_gpu_api_for_os(dev, cfg!(target_os = "linux"))
    }

    pub fn effective_gpu_api_with_pref(
        &self,
        dev: &DeviceProfile,
        pref: crate::config::GpuBackendPreference,
        wayland_tier: WaylandCompatTier,
    ) -> &'static str {
        use crate::config::GpuBackendPreference;
        if wayland_tier == WaylandCompatTier::OpenGlFallback
            || matches!(
                pref,
                GpuBackendPreference::OpenGl | GpuBackendPreference::SafeWayland
            )
            || gpu_fallback_stage() >= 1
        {
            return if self.has_opengl { "opengl" } else { "auto" };
        }
        if pref == GpuBackendPreference::Vulkan && self.has_vulkan {
            return "vulkan";
        }
        self.resolve_gpu_api_for_os(dev, cfg!(target_os = "linux"))
    }

    pub fn resolve_gpu_api_for_os(&self, dev: &DeviceProfile, is_linux: bool) -> &'static str {
        match dev.recommended_gpu_api {
            "d3d11" if self.has_d3d11 => "d3d11",
            "opengl" if self.has_opengl => "opengl",
            "vulkan" if self.has_vulkan => "vulkan",
            "auto" => "auto",
            _ if is_linux => {
                if self.has_opengl {
                    "opengl"
                } else {
                    "auto"
                }
            }
            _ if self.has_vulkan => "vulkan",
            _ if self.has_d3d11 => "d3d11",
            _ => "auto",
        }
    }

    pub fn inspector_summary(&self) -> String {
        let vo = self.effective_vo();
        let param_flag = if self.has_shader_opts { "Live" } else { "Static" };
        let plc_flag = if self.has_perceptual_gamut && self.has_hdr_contrast_recovery {
            "libplacebo Full"
        } else if self.has_gpu_next {
            "libplacebo"
        } else {
            "Legacy GL"
        };
        format!(
            "{} {} · vo={} · //!PARAM: {} · {}",
            self.binary_name, self.version_str, vo, param_flag, plc_flag
        )
    }
}

/// Live cross-platform power and thermal snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[allow(dead_code)]
pub struct PowerThermalSnapshot {
    pub on_battery: bool,
    pub battery_pct: Option<u8>,
    pub battery_saver: bool,
    pub temp_celsius: Option<f32>,
    pub thermal_level: ThermalLevel,
}

#[allow(dead_code)]
impl PowerThermalSnapshot {
    pub fn effective_thermal_tier(&self) -> u8 {
        let mut tier = self.thermal_level.as_u8();
        if self.battery_saver || (self.on_battery && self.battery_pct.is_some_and(|p| p < 25)) {
            tier = tier.max(2);
        } else if self.on_battery {
            tier = tier.max(1);
        }
        tier.min(3)
    }

    pub fn status_badge(&self) -> String {
        let pwr = match (self.on_battery, self.battery_pct, self.battery_saver) {
            (true, Some(pct), true) => format!("BATT {pct}% SAVER"),
            (true, Some(pct), false) => format!("BATT {pct}%"),
            (true, None, _) => "BATTERY".to_string(),
            (false, Some(pct), _) => format!("AC {pct}%"),
            (false, None, _) => "AC".to_string(),
        };
        match self.temp_celsius {
            Some(c) => format!("{pwr} · {c:.0}C {}", self.thermal_level.short_badge()),
            None => format!("{pwr} · {}", self.thermal_level.short_badge()),
        }
    }
}

static DEVICE_PROFILE_CACHE: OnceLock<DeviceProfile> = OnceLock::new();
static PLAYER_CAPS_CACHE: OnceLock<PlayerCapabilities> = OnceLock::new();

/// Cached hardware & OS capability profile (probed once per session).
pub fn detect_device_profile() -> &'static DeviceProfile {
    DEVICE_PROFILE_CACHE.get_or_init(probe_device_profile_uncached)
}

/// Cached installed `mpv` / `libmpv` binary capabilities.
pub fn detect_player_capabilities() -> &'static PlayerCapabilities {
    PLAYER_CAPS_CACHE.get_or_init(probe_player_capabilities_uncached)
}

fn mem_bytes_to_gb(mem_bytes: Option<u64>) -> Option<u32> {
    mem_bytes
        .filter(|&b| b > 0)
        .map(|b| ((b as f64) / (1024.0 * 1024.0 * 1024.0)).round().max(1.0) as u32)
}

fn parse_apple_m_generation(lower: &str) -> Option<u32> {
    let idx = lower.find("apple m")?;
    let rest = &lower[idx + "apple m".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok()
}

pub fn parse_macos_chip_profile(
    brand: &str,
    mem_bytes: Option<u64>,
    has_battery: bool,
) -> DeviceProfile {
    let trimmed = brand.trim();
    let lower = trimmed.to_ascii_lowercase();
    let apple_gen = parse_apple_m_generation(&lower);
    let is_apple = apple_gen.is_some() || lower.contains("apple");
    let hw_av1 = apple_gen.is_some_and(|g| g >= 3);

    let gpu_label = if trimmed.is_empty() {
        "Apple Graphics".to_string()
    } else if is_apple {
        trimmed.to_string()
    } else {
        format!("Intel Mac ({trimmed})")
    };

    DeviceProfile {
        os_label: "macOS".to_string(),
        display_server: "Metal".to_string(),
        gpu_vendor: if is_apple {
            GpuVendor::Apple
        } else {
            GpuVendor::Intel
        },
        gpu_label,
        ram_gb: mem_bytes_to_gb(mem_bytes),
        hw_av1_decode: hw_av1,
        hw_vp9_decode: true,
        hw_hevc_decode: true,
        recommended_hwdec: "videotoolbox",
        recommended_gpu_api: "vulkan",
        is_laptop_or_handheld: has_battery,
    }
}

#[allow(dead_code)]
fn extract_first_model_number(haystack: &str, prefix: &str) -> Option<u32> {
    let idx = haystack.find(prefix)?;
    let rest = &haystack[idx + prefix.len()..];
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse::<u32>().ok()
}

#[allow(dead_code)]
fn classify_gpu_av1_support(lower: &str, vendor: GpuVendor) -> bool {
    match vendor {
        GpuVendor::Apple => parse_apple_m_generation(lower).is_some_and(|g| g >= 3),
        GpuVendor::Nvidia => {
            extract_first_model_number(lower, "rtx ").is_some_and(|n| n >= 3000)
                || lower.contains("ada")
                || lower.contains("blackwell")
        }
        GpuVendor::Amd => {
            if let Some(rx_num) = extract_first_model_number(lower, "rx ") {
                return rx_num >= 6600 || ((700..1000).contains(&rx_num) && rx_num != 700);
            }
            ["680m", "740m", "760m", "780m", "880m", "890m"]
                .iter()
                .any(|apu| lower.contains(apu))
                || lower.contains("rdna3")
                || lower.contains("rdna 3")
                || lower.contains("rdna4")
        }
        GpuVendor::Intel => {
            lower.contains("arc")
                || lower.contains("iris xe")
                || lower.contains("core ultra")
                || extract_first_model_number(lower, "uhd graphics ").is_some_and(|n| n >= 730)
        }
        GpuVendor::Unknown => false,
    }
}

#[allow(dead_code)]
fn infer_gpu_vendor(lower: &str, drm_vendor_hex: Option<&str>) -> GpuVendor {
    if let Some(hex) = drm_vendor_hex.map(|s| s.trim().to_ascii_lowercase()) {
        if hex == "0x10de" {
            return GpuVendor::Nvidia;
        } else if hex == "0x1002" {
            return GpuVendor::Amd;
        } else if hex == "0x8086" {
            return GpuVendor::Intel;
        }
    }
    if lower.contains("nvidia") || lower.contains("geforce") || lower.contains("rtx") || lower.contains("gtx") {
        GpuVendor::Nvidia
    } else if lower.contains("amd") || lower.contains("radeon") || lower.contains("rx ") {
        GpuVendor::Amd
    } else if lower.contains("intel") || lower.contains("iris") || lower.contains("uhd") || lower.contains("arc") {
        GpuVendor::Intel
    } else if lower.contains("apple") {
        GpuVendor::Apple
    } else {
        GpuVendor::Unknown
    }
}

#[allow(dead_code)]
pub fn parse_windows_gpu_profile(
    gpu_name: &str,
    mem_bytes: Option<u64>,
    has_battery: bool,
) -> DeviceProfile {
    let trimmed = gpu_name.trim();
    let lower = trimmed.to_ascii_lowercase();
    let vendor = infer_gpu_vendor(&lower, None);
    let hw_av1 = classify_gpu_av1_support(&lower, vendor);
    let hw_vp9 = !lower.contains("basic display") && vendor != GpuVendor::Unknown;
    let hw_hevc = hw_vp9;

    DeviceProfile {
        os_label: "Windows".to_string(),
        display_server: "D3D11".to_string(),
        gpu_vendor: vendor,
        gpu_label: if trimmed.is_empty() {
            "Windows GPU".to_string()
        } else {
            trimmed.to_string()
        },
        ram_gb: mem_bytes_to_gb(mem_bytes),
        hw_av1_decode: hw_av1,
        hw_vp9_decode: hw_vp9,
        hw_hevc_decode: hw_hevc,
        recommended_hwdec: "d3d11va",
        recommended_gpu_api: "d3d11",
        is_laptop_or_handheld: has_battery,
    }
}

#[allow(dead_code)]
pub fn parse_linux_profile(
    vainfo_out: Option<&str>,
    drm_vendor_hex: Option<&str>,
    gpu_name: Option<&str>,
    is_wayland: bool,
    mem_bytes: Option<u64>,
    has_battery: bool,
) -> DeviceProfile {
    let gpu_raw = gpu_name.unwrap_or("").trim();
    let lower = gpu_raw.to_ascii_lowercase();
    let vendor = infer_gpu_vendor(&lower, drm_vendor_hex);

    let (hw_av1, hw_vp9, hw_hevc) = if let Some(va) = vainfo_out {
        let has_va_profile = |needle: &str| {
            va.lines()
                .any(|l| l.contains(needle) && l.contains("VAEntrypointVLD"))
        };
        if vendor == GpuVendor::Apple {
            (
                has_va_profile("VAProfileAV1"),
                has_va_profile("VAProfileVP9"),
                has_va_profile("VAProfileHEVC"),
            )
        } else {
            (
                has_va_profile("VAProfileAV1") || classify_gpu_av1_support(&lower, vendor),
                has_va_profile("VAProfileVP9") || vendor != GpuVendor::Unknown,
                has_va_profile("VAProfileHEVC") || vendor != GpuVendor::Unknown,
            )
        }
    } else if vendor == GpuVendor::Apple {
        (false, false, false)
    } else {
        (
            classify_gpu_av1_support(&lower, vendor),
            vendor != GpuVendor::Unknown,
            vendor != GpuVendor::Unknown,
        )
    };

    let (hwdec, gpu_api) = match vendor {
        GpuVendor::Nvidia => ("nvdec,vulkan,vaapi,auto-safe", "vulkan"),
        GpuVendor::Amd | GpuVendor::Intel => ("vaapi,vulkan,auto-safe", "vulkan"),
        GpuVendor::Apple => {
            if hw_av1 || hw_vp9 || hw_hevc {
                // On Asahi Linux (Apple AVD + asahi-va-driver), Vulkan DMABUF import
                // misreads the NV12/P010 UV chroma plane offset (green/magenta shifted
                // colors), whereas OpenGL uses zero-copy EGL DMABUF interop cleanly
                // for 8-bit SDR and 10-bit HDR alike.
                ("vaapi,auto-safe", "opengl")
            } else {
                ("auto-safe", "vulkan")
            }
        }
        GpuVendor::Unknown => ("auto-safe", "auto"),
    };

    let default_gpu_label = match vendor {
        GpuVendor::Nvidia => "NVIDIA GPU",
        GpuVendor::Amd => "AMD Radeon GPU",
        GpuVendor::Intel => "Intel Graphics",
        GpuVendor::Apple => "Apple Silicon (Asahi AGX)",
        _ => "Linux GPU",
    };

    DeviceProfile {
        os_label: "Linux".to_string(),
        display_server: if is_wayland {
            "Wayland".to_string()
        } else {
            "X11".to_string()
        },
        gpu_vendor: vendor,
        gpu_label: if gpu_raw.is_empty() {
            default_gpu_label.to_string()
        } else {
            gpu_raw.to_string()
        },
        ram_gb: mem_bytes_to_gb(mem_bytes),
        hw_av1_decode: hw_av1,
        hw_vp9_decode: hw_vp9,
        hw_hevc_decode: hw_hevc,
        recommended_hwdec: hwdec,
        recommended_gpu_api: gpu_api,
        is_laptop_or_handheld: has_battery,
    }
}

pub fn parse_mpv_capabilities(
    binary_name: &str,
    version_out: &str,
    vo_help: &str,
    gpu_api_help: &str,
    list_options: &str,
) -> PlayerCapabilities {
    let version_str = version_out
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("mpv ")
                .and_then(|rest| rest.split_whitespace().next())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "unknown".to_string());

    let has_opt = |flag: &str| list_options.contains(flag);
    let has_word = |hay: &str, token: &str| {
        hay.lines()
            .any(|line| line.split_whitespace().any(|w| w.trim_end_matches(':') == token))
    };

    PlayerCapabilities {
        binary_name: binary_name.to_string(),
        version_str,
        has_gpu_next: has_word(vo_help, "gpu-next"),
        has_shader_opts: has_opt("--glsl-shader-opts"),
        has_perceptual_gamut: has_opt("--gamut-mapping-mode"),
        has_hdr_contrast_recovery: has_opt("--hdr-contrast-recovery"),
        has_gpu_shader_cache_dir: has_opt("--gpu-shader-cache-dir"),
        has_vulkan: has_word(gpu_api_help, "vulkan"),
        has_d3d11: has_word(gpu_api_help, "d3d11"),
        has_opengl: has_word(gpu_api_help, "opengl"),
        has_wayland_app_id: has_opt("--wayland-app-id"),
        has_vd_queue: has_opt("--vd-queue-enable"),
    }
}

pub fn parse_macos_pmset_batt(out: &str) -> (bool, Option<u8>) {
    let lower = out.to_ascii_lowercase();
    let on_battery = lower.contains("'battery power'");
    let pct = out.lines().find_map(|line| {
        if !line.contains('%') {
            return None;
        }
        line.split(|c: char| !c.is_ascii_digit() && c != '%')
            .find_map(|tok| tok.strip_suffix('%').and_then(|d| d.parse::<u8>().ok()))
            .map(|p| p.min(100))
    });
    (on_battery, pct)
}

pub fn parse_macos_pmset_therm(out: &str) -> ThermalLevel {
    let lower = out.to_ascii_lowercase();
    if lower.contains("no thermal warning") {
        return ThermalLevel::Nominal;
    }
    if lower.contains("critical") {
        return ThermalLevel::Critical;
    }
    if lower.contains("serious") || lower.contains("heavy") {
        return ThermalLevel::Serious;
    }
    if lower.contains("cpu_speed_limit") {
        for line in lower.lines() {
            if line.contains("cpu_speed_limit") {
                if let Some(val) = line
                    .split('=')
                    .nth(1)
                    .and_then(|s| s.trim().parse::<u32>().ok())
                {
                    if val <= 65 {
                        return ThermalLevel::Critical;
                    } else if val <= 85 {
                        return ThermalLevel::Serious;
                    } else if val < 100 {
                        return ThermalLevel::Fair;
                    }
                }
            }
        }
    }
    if lower.contains("fair") || lower.contains("moderate") {
        return ThermalLevel::Fair;
    }
    ThermalLevel::Nominal
}

fn run_cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    let mut txt = String::from_utf8_lossy(&out.stdout).into_owned();
    if txt.trim().is_empty() && !out.stderr.is_empty() {
        txt = String::from_utf8_lossy(&out.stderr).into_owned();
    }
    Some(txt)
}

fn probe_device_profile_uncached() -> DeviceProfile {
    #[cfg(target_os = "macos")]
    {
        let brand = run_cmd_stdout("sysctl", &["-n", "machdep.cpu.brand_string"]).unwrap_or_default();
        let mem_bytes = run_cmd_stdout("sysctl", &["-n", "hw.memsize"])
            .and_then(|s| s.trim().parse::<u64>().ok());
        let batt = run_cmd_stdout("pmset", &["-g", "batt"]).unwrap_or_default();
        let has_battery = batt.to_ascii_lowercase().contains("internalbattery");
        parse_macos_chip_profile(&brand, mem_bytes, has_battery)
    }

    #[cfg(target_os = "windows")]
    {
        let reg_out = run_cmd_stdout(
            "reg",
            &[
                "query",
                r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000",
                "/v",
                "DriverDesc",
            ],
        )
        .unwrap_or_default();
        let gpu_name = reg_out
            .lines()
            .find_map(|l| {
                let idx = l.find("REG_SZ")?;
                Some(l[idx + "REG_SZ".len()..].trim().to_string())
            })
            .unwrap_or_default();
        parse_windows_gpu_profile(&gpu_name, None, false)
    }

    #[cfg(target_os = "linux")]
    {
        let mut vainfo_out = run_cmd_stdout("vainfo", &[]);
        // If a V4L2-Request / Asahi VA-API driver exists on disk but `vainfo` isn't installed,
        // synthesize VP9/HEVC readiness so Apple AVD hardware decode activates automatically.
        if vainfo_out.is_none() && linux_has_asahi_va_driver() {
            vainfo_out = Some(
                "VAProfileVP9Profile0 : VAEntrypointVLD\nVAProfileHEVCMain : VAEntrypointVLD\n"
                    .to_string(),
            );
        }
        let drm_vendor = (0..4).find_map(|i| {
            std::fs::read_to_string(format!("/sys/class/drm/card{i}/device/vendor")).ok()
        });
        let gpu_name = run_cmd_stdout("nvidia-smi", &["--query-gpu=name", "--format=csv,noheader"])
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                run_cmd_stdout("lspci", &[]).and_then(|out| {
                    out.lines()
                        .find(|l| {
                            l.contains("VGA compatible controller")
                                || l.contains("3D controller")
                                || l.contains("Display controller")
                        })
                        .and_then(|l| l.split(": ").nth(1))
                        .map(|s| s.trim().to_string())
                })
            })
            .or_else(|| {
                let model = std::fs::read_to_string("/proc/device-tree/model")
                    .ok()
                    .map(|s| s.trim_matches('\0').trim().to_string())
                    .filter(|s| !s.is_empty());
                let is_asahi = (0..4).any(|i| {
                    std::fs::read_to_string(format!("/sys/class/drm/card{i}/device/uevent"))
                        .is_ok_and(|u| u.contains("DRIVER=asahi"))
                });
                resolve_asahi_device_tree_name(model.as_deref(), is_asahi)
            });
        let mem_bytes = std::fs::read_to_string("/proc/meminfo").ok().and_then(|txt| {
            txt.lines().find_map(|l| {
                let kb = l
                    .strip_prefix("MemTotal:")?
                    .trim()
                    .strip_suffix("kB")?
                    .trim()
                    .parse::<u64>()
                    .ok()?;
                Some(kb * 1024)
            })
        });
        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
        let has_battery = std::fs::read_dir("/sys/class/power_supply")
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| {
                let name = e.file_name().to_string_lossy().to_ascii_uppercase();
                name.starts_with("BAT") || name.contains("BATTERY")
            });
        parse_linux_profile(
            vainfo_out.as_deref(),
            drm_vendor.as_deref(),
            gpu_name.as_deref(),
            is_wayland,
            mem_bytes,
            has_battery,
        )
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        DeviceProfile {
            os_label: std::env::consts::OS.to_string(),
            display_server: "Unknown".to_string(),
            gpu_vendor: GpuVendor::Unknown,
            gpu_label: "Generic GPU".to_string(),
            ram_gb: None,
            hw_av1_decode: false,
            hw_vp9_decode: false,
            hw_hevc_decode: false,
            recommended_hwdec: "auto-safe",
            recommended_gpu_api: "auto",
            is_laptop_or_handheld: false,
        }
    }
}

#[allow(dead_code)]
pub fn resolve_asahi_device_tree_name(model: Option<&str>, is_asahi: bool) -> Option<String> {
    let clean = model
        .map(|s| s.trim_matches('\0').trim())
        .filter(|s| !s.is_empty());
    match (clean, is_asahi) {
        (Some(m), true) => Some(format!("{m} (Asahi AGX)")),
        (Some(m), false) => Some(m.to_string()),
        (None, true) => Some("Apple Silicon GPU (Asahi AGX)".to_string()),
        (None, false) => None,
    }
}

#[allow(dead_code)]
pub fn parse_linux_sysfs_power_thermal(
    ac_online: Option<&str>,
    bat_status: Option<&str>,
    bat_capacity: Option<&str>,
    temps_millic: &[i64],
    platform_profile: Option<&str>,
) -> PowerThermalSnapshot {
    let pct = bat_capacity
        .and_then(|s| s.trim().parse::<u8>().ok())
        .map(|p| p.min(100));
    let on_battery = if let Some(st) = bat_status {
        let lower = st.trim().to_ascii_lowercase();
        if lower == "discharging" {
            true
        } else if lower == "charging" || lower == "full" || lower == "not charging" {
            false
        } else {
            ac_online.is_some_and(|v| v.trim() == "0")
        }
    } else {
        ac_online.is_some_and(|v| v.trim() == "0")
    };
    let battery_saver = platform_profile
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("low-power"));
    let max_c = temps_millic
        .iter()
        .filter_map(|&mc| {
            let c = mc as f32 / 1000.0;
            if (10.0..=125.0).contains(&c) {
                Some(c)
            } else {
                None
            }
        })
        .fold(None::<f32>, |acc, c| Some(acc.map_or(c, |prev| prev.max(c))));
    let thermal_level = match max_c {
        Some(c) if c >= 92.0 => ThermalLevel::Critical,
        Some(c) if c >= 80.0 => ThermalLevel::Serious,
        Some(c) if c >= 68.0 => ThermalLevel::Fair,
        _ => ThermalLevel::Nominal,
    };
    PowerThermalSnapshot {
        on_battery,
        battery_pct: pct,
        battery_saver,
        temp_celsius: max_c,
        thermal_level,
    }
}

#[allow(dead_code)]
fn has_asahi_va_driver_in_dirs(dirs: &[std::path::PathBuf]) -> bool {
    const NAMES: [&str; 2] = ["asahi_drv_video.so", "v4l2_request_drv_video.so"];
    dirs.iter()
        .any(|dir| NAMES.iter().any(|name| dir.join(name).exists()))
}

#[cfg(target_os = "linux")]
fn linux_has_asahi_va_driver() -> bool {
    let mut dirs = Vec::new();
    if let Some(custom) = std::env::var_os("LIBVA_DRIVERS_PATH") {
        dirs.extend(std::env::split_paths(&custom));
    }
    for std_dir in [
        "/usr/lib/dri",
        "/usr/lib64/dri",
        "/usr/lib/aarch64-linux-gnu/dri",
        "/usr/lib/x86_64-linux-gnu/dri",
    ] {
        dirs.push(std::path::PathBuf::from(std_dir));
    }
    has_asahi_va_driver_in_dirs(&dirs)
}

fn probe_player_capabilities_uncached() -> PlayerCapabilities {
    let bin_path = find_binary("mpv")
        .or_else(|| find_binary("mpvnet"))
        .or_else(|| find_binary("mpv.net"));
    let Some(path) = bin_path else {
        return PlayerCapabilities::conservative_fallback();
    };
    let bin = path.to_string_lossy().into_owned();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "mpv".to_string());

    let ver = run_cmd_stdout(&bin, &["--version"]).unwrap_or_default();
    let vo_help = run_cmd_stdout(&bin, &["--vo=help"]).unwrap_or_default();
    let api_help = run_cmd_stdout(&bin, &["--vo=gpu-next", "--gpu-api=help"])
        .filter(|s| !s.is_empty())
        .or_else(|| run_cmd_stdout(&bin, &["--gpu-api=help"]))
        .unwrap_or_default();
    let list_opts = run_cmd_stdout(&bin, &["--list-options"]).unwrap_or_default();

    let mut caps = parse_mpv_capabilities(&name, &ver, &vo_help, &api_help, &list_opts);
    #[cfg(target_os = "linux")]
    {
        caps.has_vulkan = caps.has_vulkan && has_linux_vulkan_icd();
    }
    caps
}

/// Synchronously sample current host power & thermal snapshot cleanly.
#[allow(dead_code)]
pub fn sample_power_thermal() -> PowerThermalSnapshot {
    #[cfg(target_os = "macos")]
    {
        let batt_out = run_cmd_stdout("pmset", &["-g", "batt"]).unwrap_or_default();
        let therm_out = run_cmd_stdout("pmset", &["-g", "therm"]).unwrap_or_default();
        let (on_battery, battery_pct) = parse_macos_pmset_batt(&batt_out);
        let thermal_level = parse_macos_pmset_therm(&therm_out);
        PowerThermalSnapshot {
            on_battery,
            battery_pct,
            battery_saver: false,
            temp_celsius: None,
            thermal_level,
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut ac_online = None;
        let mut bat_status = None;
        let mut bat_cap = None;
        if let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let upper = name.to_ascii_uppercase();
                let base = entry.path();
                if upper.starts_with("AC")
                    || upper.starts_with("ADP")
                    || upper.ends_with("-AC")
                    || upper == "AC"
                {
                    if let Ok(v) = std::fs::read_to_string(base.join("online")) {
                        ac_online = Some(v);
                    }
                } else if (upper.starts_with("BAT") || upper.contains("BATTERY"))
                    && bat_cap.is_none()
                {
                    bat_status = std::fs::read_to_string(base.join("status")).ok();
                    bat_cap = std::fs::read_to_string(base.join("capacity")).ok();
                }
            }
        }
        let mut temps = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/sys/class/thermal") {
            for entry in rd.flatten() {
                if let Ok(raw) = std::fs::read_to_string(entry.path().join("temp")) {
                    if let Ok(millic) = raw.trim().parse::<i64>() {
                        temps.push(millic);
                    }
                }
            }
        }
        if let Ok(hw_rd) = std::fs::read_dir("/sys/class/hwmon") {
            for hw in hw_rd.flatten() {
                if let Ok(f_rd) = std::fs::read_dir(hw.path()) {
                    for f in f_rd.flatten() {
                        let fname = f.file_name().to_string_lossy().into_owned();
                        if fname.starts_with("temp") && fname.ends_with("_input") {
                            if let Ok(raw) = std::fs::read_to_string(f.path()) {
                                if let Ok(millic) = raw.trim().parse::<i64>() {
                                    temps.push(millic);
                                }
                            }
                        }
                    }
                }
            }
        }
        let plat = std::fs::read_to_string("/sys/firmware/acpi/platform_profile").ok();
        parse_linux_sysfs_power_thermal(
            ac_online.as_deref(),
            bat_status.as_deref(),
            bat_cap.as_deref(),
            &temps,
            plat.as_deref(),
        )
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        PowerThermalSnapshot::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_macos_silicon_and_capabilities() {
        let m2 = parse_macos_chip_profile("Apple M2", Some(16 * 1024 * 1024 * 1024), true);
        assert_eq!(m2.gpu_vendor, GpuVendor::Apple);
        assert!(!m2.hw_av1_decode);
        assert!(m2.hw_vp9_decode);
        assert_eq!(m2.recommended_hwdec, "videotoolbox");
        assert_eq!(m2.ram_gb, Some(16));

        let m3 = parse_macos_chip_profile("Apple M3 Pro", Some(18 * 1024 * 1024 * 1024), true);
        assert!(m3.hw_av1_decode);

        let caps = parse_mpv_capabilities(
            "mpv",
            "mpv 0.39.0 Copyright ...",
            "Valid values for option vo are:\n  gpu\n  gpu-next\n",
            "Available GPU APIs:\n  auto\n  vulkan\n",
            " --glsl-shader-opts\n --gamut-mapping-mode\n --hdr-contrast-recovery\n --gpu-shader-cache-dir\n",
        );
        assert_eq!(caps.effective_vo(), "gpu-next");
        assert!(caps.has_shader_opts);
        assert!(caps.has_perceptual_gamut);
    }

    #[test]
    fn test_parse_legacy_mpv_capabilities_falls_back_to_gpu() {
        let caps = parse_mpv_capabilities(
            "mpv",
            "mpv 0.34.1",
            "  gpu\n",
            "  opengl\n",
            "",
        );
        assert_eq!(caps.effective_vo(), "gpu");
        assert!(!caps.has_shader_opts);
    }

    #[test]
    fn test_parse_macos_pmset_batt_and_therm() {
        let (on_batt, pct) = parse_macos_pmset_batt(
            "Now drawing from 'Battery Power'\n -InternalBattery-0\t48%; discharging; 2:45",
        );
        assert!(on_batt);
        assert_eq!(pct, Some(48));
        assert_eq!(
            parse_macos_pmset_therm("Note: No thermal warning level has been recorded"),
            ThermalLevel::Nominal
        );
        assert_eq!(
            parse_macos_pmset_therm("CPU_Speed_Limit = 72"),
            ThermalLevel::Serious
        );
    }

    #[test]
    fn test_live_host_probe_succeeds() {
        let dev = detect_device_profile();
        assert!(!dev.os_label.is_empty());
        assert!(!dev.decode_summary().is_empty());
        let caps = detect_player_capabilities();
        assert!(!caps.inspector_summary().is_empty());
    }

    #[test]
    fn test_linux_gpu_api_respects_auto_and_missing_vulkan() {
        let caps_with_vk = PlayerCapabilities {
            binary_name: "mpv".to_string(),
            version_str: "0.42.0".to_string(),
            has_gpu_next: true,
            has_shader_opts: true,
            has_perceptual_gamut: true,
            has_hdr_contrast_recovery: true,
            has_gpu_shader_cache_dir: true,
            has_vulkan: true,
            has_d3d11: false,
            has_opengl: true,
            has_wayland_app_id: true,
            has_vd_queue: true,
        };
        let asahi_no_avd = parse_linux_profile(None, None, Some("Apple GPU"), true, None, true);
        assert_eq!(caps_with_vk.resolve_gpu_api_for_os(&asahi_no_avd, true), "vulkan");

        let asahi_avd = parse_linux_profile(
            Some("VAProfileHEVCMain : VAEntrypointVLD\nVAProfileVP9Profile0 : VAEntrypointVLD\n"),
            None,
            Some("Apple MacBook Air (Asahi AGX)"),
            true,
            Some(16 * 1024 * 1024 * 1024),
            true,
        );
        assert_eq!(asahi_avd.gpu_vendor, GpuVendor::Apple);
        assert_eq!(asahi_avd.recommended_hwdec, "vaapi,auto-safe");
        assert_eq!(asahi_avd.recommended_gpu_api, "opengl");
        assert_eq!(caps_with_vk.resolve_gpu_api_for_os(&asahi_avd, true), "opengl");

        let mut caps_no_vk = caps_with_vk.clone();
        caps_no_vk.has_vulkan = false;
        let amd_dev = parse_linux_profile(None, Some("0x1002"), Some("Radeon"), true, None, false);
        assert_eq!(caps_no_vk.resolve_gpu_api_for_os(&amd_dev, true), "opengl");
        assert_eq!(caps_with_vk.resolve_gpu_api_for_os(&amd_dev, true), "vulkan");
    }

    #[test]
    fn test_has_asahi_va_driver_in_dirs_multi_distro() {
        let base = std::env::temp_dir().join(format!(
            "solus_dri_probe_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let arch_dir = base.join("usr/lib/dri");
        let fedora_dir = base.join("usr/lib64/dri");
        let debian_dir = base.join("usr/lib/aarch64-linux-gnu/dri");
        std::fs::create_dir_all(&arch_dir).unwrap();
        std::fs::create_dir_all(&fedora_dir).unwrap();
        std::fs::create_dir_all(&debian_dir).unwrap();

        let all_dirs = [arch_dir.clone(), fedora_dir.clone(), debian_dir.clone()];
        assert!(!has_asahi_va_driver_in_dirs(&all_dirs));

        let fedora_so = fedora_dir.join("asahi_drv_video.so");
        std::fs::write(&fedora_so, b"").unwrap();
        assert!(has_asahi_va_driver_in_dirs(&all_dirs));
        std::fs::remove_file(&fedora_so).unwrap();

        let debian_so = debian_dir.join("v4l2_request_drv_video.so");
        std::fs::write(&debian_so, b"").unwrap();
        assert!(has_asahi_va_driver_in_dirs(&all_dirs));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_detects_gpu_context_init_errors() {
        let logs = vec![
            "[vo/gpu-next] Failed initializing any suitable GPU context!".to_string(),
            "Error opening/initializing the selected video_out (--vo) device.".to_string(),
        ];
        assert!(has_gpu_context_init_error(&logs));
        assert!(!has_gpu_context_init_error(&["VO: [gpu-next] 1920x1080".to_string()]));
    }

    #[test]
    fn test_asahi_device_tree_and_linux_power_thermal_parsing() {
        let dt_name = resolve_asahi_device_tree_name(
            Some("Apple MacBook Air (13-inch, M2, 2022)\0"),
            true,
        );
        assert_eq!(
            dt_name.as_deref(),
            Some("Apple MacBook Air (13-inch, M2, 2022) (Asahi AGX)")
        );
        let prof = parse_linux_profile(
            Some("VAProfileH264Main : VAEntrypointVLD\nVAProfileHEVCMain : VAEntrypointVLD\n"),
            None,
            dt_name.as_deref(),
            true,
            Some(16 * 1024 * 1024 * 1024),
            true,
        );
        assert_eq!(prof.gpu_vendor, GpuVendor::Apple);
        assert_eq!(prof.recommended_hwdec, "vaapi,auto-safe");
        assert_eq!(prof.recommended_gpu_api, "opengl");

        let snap = parse_linux_sysfs_power_thermal(
            Some("0"),
            Some("Discharging\n"),
            Some("74\n"),
            &[46_500, 71_000],
            None,
        );
        assert!(snap.on_battery);
        assert_eq!(snap.battery_pct, Some(74));
        assert_eq!(snap.thermal_level, ThermalLevel::Fair);
        assert!((snap.temp_celsius.unwrap() - 71.0).abs() < 0.01);
    }
}
