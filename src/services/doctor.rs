//! `solus doctor` CLI & bug-report diagnostics:
//! Probes external media tools with READY / BROKEN / MISSING detection (including shared-library
//! mismatch advice), OS/distro/compositor detection, `mpv.conf` presence check (without reading
//! contents), side-effect-free terminal graphics classification, GPU/VO/Vulkan/Wayland status,
//! Proxy & MPRIS status, and active Config/DB/Log paths.

use crate::api::player::{detect_dependencies, find_binary, find_mpv_binary};
use crate::config::Config;
use crate::services::platform::{detect_device_profile, detect_player_capabilities};
#[cfg(unix)]
use ratatui_image::picker::Picker;
use std::path::Path;
use std::process::Stdio;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolProbe {
    Missing,
    Ready(String),
    Broken { code: Option<i32>, detail: String },
}

fn clip_detail(raw: &str, max_chars: usize) -> String {
    let mut clipped: String = raw.chars().take(max_chars).collect();
    if raw.chars().count() > max_chars {
        clipped.push_str("...");
    }
    clipped
}

pub fn probe_tool(bin_path: Option<&Path>, arg: &str) -> ToolProbe {
    let Some(path) = bin_path else {
        return ToolProbe::Missing;
    };
    let output = match std::process::Command::new(path)
        .arg(arg)
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) => {
            return ToolProbe::Broken {
                code: None,
                detail: clip_detail(&e.to_string(), 120),
            };
        }
    };
    if output.status.success() {
        let ver = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .or_else(|| {
                String::from_utf8_lossy(&output.stderr)
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .map(|_| "")
            })
            .unwrap_or("")
            .to_string();
        let ver = if ver.is_empty() {
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_string()
        } else {
            ver
        };
        return ToolProbe::Ready(ver);
    }
    let stderr_line = String::from_utf8_lossy(&output.stderr)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.to_string());
    let stdout_line = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|s| s.to_string());
    let detail = stderr_line
        .or(stdout_line)
        .map(|s| clip_detail(&s, 120))
        .unwrap_or_else(|| "failed to start".to_string());
    ToolProbe::Broken {
        code: output.status.code(),
        detail,
    }
}

pub fn format_tool_probe(probe: &ToolProbe, missing_msg: &str) -> String {
    match probe {
        ToolProbe::Ready(v) if !v.is_empty() => format!("READY ({})", trim_version_line(v)),
        ToolProbe::Ready(_) => "READY".to_string(),
        ToolProbe::Broken { code, detail } => {
            let mut out = match code {
                Some(c) => format!("BROKEN (exit {c}: {detail})"),
                None => format!("BROKEN ({detail})"),
            };
            if detail.contains("error while loading shared libraries")
                || detail.contains("cannot open shared object file")
                || detail.contains("Library not loaded")
            {
                out.push_str(" — update/reinstall system package");
            }
            out
        }
        ToolProbe::Missing => missing_msg.to_string(),
    }
}

/// Strip noisy copyright / build-target suffixes from tool `--version` first lines.
pub fn trim_version_line(raw: &str) -> String {
    let s = raw.split(" Copyright").next().unwrap_or(raw).trim();
    let s = s.split(" (stable").next().unwrap_or(s).trim();
    let s = s.split(" built with").next().unwrap_or(s).trim();
    s.to_string()
}

/// Privacy-safe OS / distro / kernel summary (no hostnames or usernames).
pub fn detect_os_summary() -> String {
    #[cfg(target_os = "linux")]
    {
        let distro = std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|txt| {
                txt.lines().find_map(|l| {
                    l.strip_prefix("PRETTY_NAME=")
                        .map(|v| v.trim().trim_matches('"').to_string())
                })
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Linux".to_string());
        let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        match kernel {
            Some(k) => format!("{distro} (kernel {k}, {})", std::env::consts::ARCH),
            None => format!("{distro} ({})", std::env::consts::ARCH),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let ver = std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
        match ver {
            Some(v) => format!("macOS {v} ({})", std::env::consts::ARCH),
            None => format!("macOS ({})", std::env::consts::ARCH),
        }
    }
    #[cfg(target_os = "windows")]
    {
        format!("Windows ({})", std::env::consts::ARCH)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH)
    }
}

/// Privacy-safe display server & compositor summary (never includes socket paths or signatures).
pub fn detect_display_summary() -> String {
    #[cfg(target_os = "linux")]
    {
        let session = if std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE")
                .is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
        {
            "Wayland"
        } else if std::env::var_os("DISPLAY").is_some() {
            "X11"
        } else {
            "Headless/TTY"
        };
        let desktop = std::env::var("XDG_CURRENT_DESKTOP")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let compositor = if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
            || desktop
                .as_deref()
                .is_some_and(|d| d.to_ascii_lowercase().contains("hyprland"))
        {
            let ver = std::process::Command::new("hyprctl")
                .arg("version")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| {
                    let s = String::from_utf8_lossy(&o.stdout);
                    s.lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .map(|l| {
                            let clean = l.split(" built from ").next().unwrap_or(l).trim();
                            clip_detail(clean, 48)
                        })
                });
            match ver {
                Some(v) if v.to_ascii_lowercase().starts_with("hyprland") => v,
                Some(v) => format!("Hyprland ({v})"),
                None => "Hyprland".to_string(),
            }
        } else if std::env::var_os("SWAYSOCK").is_some() {
            let ver = std::process::Command::new("sway")
                .arg("--version")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .next()
                        .map(|l| clip_detail(l.trim(), 48))
                });
            ver.unwrap_or_else(|| "Sway".to_string())
        } else {
            desktop.clone().unwrap_or_else(|| "unknown".to_string())
        };
        match desktop {
            Some(d) if !compositor.to_ascii_lowercase().contains(&d.to_ascii_lowercase()) => {
                format!("{session} · {compositor} (desktop={d})")
            }
            _ => format!("{session} · {compositor}"),
        }
    }
    #[cfg(target_os = "macos")]
    {
        "macOS Quartz / Metal".to_string()
    }
    #[cfg(target_os = "windows")]
    {
        "Windows DWM / D3D11".to_string()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        "unknown".to_string()
    }
}

/// Check whether a user `mpv.conf` exists (counts active non-comment lines only; NEVER reads values).
pub fn detect_user_mpv_conf_status() -> String {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(mpv_home) = std::env::var("MPV_HOME") {
        let trimmed = mpv_home.trim();
        if !trimmed.is_empty() {
            candidates.push(std::path::PathBuf::from(trimmed).join("mpv.conf"));
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            candidates.push(std::path::PathBuf::from(trimmed).join("mpv/mpv.conf"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            candidates.push(std::path::PathBuf::from(trimmed).join(".config/mpv/mpv.conf"));
        }
    }
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            candidates.push(std::path::PathBuf::from(appdata).join("mpv").join("mpv.conf"));
        }
    }
    for path in candidates {
        if path.is_file() {
            let active_lines = std::fs::read_to_string(&path)
                .map(|txt| {
                    txt.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with('#'))
                        .count()
                })
                .unwrap_or(0);
            return format!("Present ({active_lines} active lines)");
        }
    }
    "None detected".to_string()
}

/// Side-effect-free terminal graphics protocol classification from environment variables.
pub fn classify_graphics_protocol(
    term_env: &str,
    term_prog: Option<&str>,
    has_kitty_window_id: bool,
    has_wezterm_exec: bool,
    in_tmux: bool,
    in_screen: bool,
    in_zellij: bool,
) -> &'static str {
    classify_graphics_protocol_ext(
        term_env,
        term_prog,
        has_kitty_window_id,
        has_wezterm_exec,
        false,
        in_tmux,
        in_screen,
        in_zellij,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn classify_graphics_protocol_ext(
    term_env: &str,
    term_prog: Option<&str>,
    has_kitty_window_id: bool,
    has_wezterm_exec: bool,
    is_konsole: bool,
    in_tmux: bool,
    in_screen: bool,
    in_zellij: bool,
) -> &'static str {
    if in_tmux || in_screen || in_zellij {
        "Halfblocks (multiplexer)"
    } else if has_kitty_window_id
        || term_env.contains("kitty")
        || crate::should_force_ghostty_kitty(term_prog, Some(term_env), in_tmux, in_screen, in_zellij)
    {
        "Kitty Graphics"
    } else if is_konsole {
        "Konsole / iTerm2 (OSC 1337)"
    } else if has_wezterm_exec
        || term_prog.is_some_and(|p| p.eq_ignore_ascii_case("wezterm"))
        || term_prog.is_some_and(|p| p.eq_ignore_ascii_case("iTerm.app"))
    {
        "iTerm2 Inline Images"
    } else {
        "Halfblocks / Sixel (auto)"
    }
}

/// Build the full privacy-safe doctor diagnostic summary (shared by `solus doctor` and bug reports).
pub fn format_doctor_report(cfg: &Config) -> String {
    let d = detect_dependencies();
    let dev = detect_device_profile();
    let caps = detect_player_capabilities();

    let mpv_bin = find_mpv_binary();
    let mpv_ver = format_tool_probe(
        &probe_tool(mpv_bin.as_deref(), "--version"),
        "MISSING (install mpv)",
    );
    let ytdlp_bin = find_binary("yt-dlp");
    let ytdlp_ver = format_tool_probe(
        &probe_tool(ytdlp_bin.as_deref(), "--version"),
        "optional (recommended for turbo offline downloads)",
    );
    let aria2_bin = find_binary("aria2c");
    let aria2_ver = format_tool_probe(
        &probe_tool(aria2_bin.as_deref(), "--version"),
        "optional (16x direct-MP4 download accelerator)",
    );
    let ffmpeg_bin = find_binary("ffmpeg");
    let ffmpeg_ver = format_tool_probe(
        &probe_tool(ffmpeg_bin.as_deref(), "-version"),
        "MISSING (needed for downloads & Zero-Delay SubSync)",
    );
    let anicli_bin = find_binary("ani-cli");
    let anicli_ver = format_tool_probe(
        &probe_tool(anicli_bin.as_deref(), "-V"),
        "optional (built-in providers active)",
    );

    let term_env = std::env::var("TERM").unwrap_or_else(|_| "unknown".to_string());
    let term_prog = std::env::var("TERM_PROGRAM").ok();
    let in_tmux = std::env::var_os("TMUX").is_some();
    let in_screen = std::env::var_os("STY").is_some();
    let in_zellij =
        std::env::var_os("ZELLIJ").is_some() || std::env::var_os("ZELLIJ_SESSION_NAME").is_some();
    let is_konsole = std::env::var_os("KONSOLE_VERSION").is_some()
        || std::env::var_os("KONSOLE_DBUS_WINDOW").is_some()
        || term_prog
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case("konsole"));
    let proto_guess = classify_graphics_protocol_ext(
        &term_env,
        term_prog.as_deref(),
        std::env::var_os("KITTY_WINDOW_ID").is_some(),
        std::env::var_os("WEZTERM_EXECUTABLE").is_some(),
        is_konsole,
        in_tmux,
        in_screen,
        in_zellij,
    );

    #[cfg(unix)]
    let cell_info = Picker::from_termios()
        .map(|p| format!("cell {}x{}px, ", p.font_size.0, p.font_size.1))
        .unwrap_or_default();
    #[cfg(not(unix))]
    let cell_info = String::new();

    let term_gfx = if let Some(ref tp) = term_prog {
        format!(
            "{proto_guess} [pref: {}] ({cell_info}TERM={term_env}, TERM_PROGRAM={tp})",
            cfg.terminal_graphics.label()
        )
    } else {
        format!(
            "{proto_guess} [pref: {}] ({cell_info}TERM={term_env})",
            cfg.terminal_graphics.label()
        )
    };

    let cfg_path = Config::config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let db_path_str = Config::db_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let log_path_str = Config::app_log_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());

    let proxy_status = if cfg.proxy.enabled {
        format!(
            "ENABLED ({} · {})",
            cfg.proxy.protocol_badge(),
            cfg.proxy.scope.label()
        )
    } else {
        "Direct (OFF)".to_string()
    };

    let mut lines = vec![
        format!(
            "Solus v{} ({}) · Install: {}",
            env!("CARGO_PKG_VERSION"),
            crate::services::updater::short_sha(crate::services::updater::current_build_sha()),
            crate::services::updater::detect_install_channel().label()
        ),
        format!("  OS / Env  : {} · {}", detect_os_summary(), detect_display_summary()),
        format!("  mpv       : {mpv_ver}"),
        format!("  mpv.conf  : {}", detect_user_mpv_conf_status()),
    ];
    #[cfg(windows)]
    lines.push(format!(
        "  mpv.net   : {}",
        if d.has_mpvnet { "READY" } else { "not installed" }
    ));
    #[cfg(target_os = "linux")]
    lines.push(format!(
        "  Celluloid : {}",
        if d.has_celluloid { "READY" } else { "not installed" }
    ));
    let _ = &d;
    lines.push(format!("  ani-cli   : {anicli_ver}"));
    lines.push(format!("  yt-dlp    : {ytdlp_ver}"));
    lines.push(format!("  ffmpeg    : {ffmpeg_ver}"));
    lines.push(format!("  aria2c    : {aria2_ver}"));
    lines.push(format!(
        "  GPU / VO  : {} · {} · vo={} · gpu-api={} (pref: {})",
        dev.gpu_label,
        dev.decode_summary(),
        caps.effective_vo(),
        caps.effective_gpu_api_with_pref(
            dev,
            cfg.gpu_backend,
            crate::services::platform::WaylandCompatTier::Standard
        ),
        cfg.gpu_backend.label()
    ));
    #[cfg(target_os = "linux")]
    lines.push(format!(
        "  Vulkan ICD: {}",
        if crate::services::platform::has_linux_vulkan_icd() {
            "DETECTED"
        } else {
            "not found (OpenGL fallback active)"
        }
    ));
    #[cfg(target_os = "linux")]
    lines.push(format!(
        "  MPRIS     : {}",
        if cfg.mpris_enabled {
            "Enabled (Linux D-Bus)"
        } else {
            "Disabled"
        }
    ));
    lines.push(format!("  Proxy     : {proxy_status}"));
    lines.push(format!("  Graphics  : {term_gfx}"));
    lines.push(format!("  Config    : {cfg_path}"));
    lines.push(format!("  Database  : {db_path_str}"));
    lines.push(format!("  Logs      : {log_path_str}"));
    lines.join("\n")
}

/// Execute `solus doctor` and print a clean, pipe-safe diagnostic summary.
pub fn run_doctor() {
    let cfg = Config::load().unwrap_or_default();
    println!("{}", format_doctor_report(&cfg));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_trim_version_line_and_graphics_classification() {
        assert_eq!(
            trim_version_line("mpv v0.42.0 Copyright © 2000-2026 mpv/MPlayer projects"),
            "mpv v0.42.0"
        );
        assert_eq!(
            trim_version_line("ffmpeg version n7.1 Copyright (c) 2000-2026 FFmpeg"),
            "ffmpeg version n7.1"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-kitty", None, true, false, false, false, false),
            "Kitty Graphics"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-256color", Some("ghostty"), false, false, false, false, false),
            "Kitty Graphics"
        );
        assert_eq!(
            classify_graphics_protocol_ext("xterm-256color", None, false, false, true, false, false, false),
            "Konsole / iTerm2 (OSC 1337)"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-256color", Some("iTerm.app"), false, false, false, false, false),
            "iTerm2 Inline Images"
        );
        assert_eq!(
            classify_graphics_protocol("xterm-kitty", Some("kitty"), true, false, true, false, false),
            "Halfblocks (multiplexer)"
        );
    }

    #[test]
    fn test_format_tool_probe_broken_shared_library() {
        let broken = ToolProbe::Broken {
            code: Some(127),
            detail: "mpv: error while loading shared libraries: libx265.so.209: cannot open shared object file".to_string(),
        };
        let formatted = format_tool_probe(&broken, "MISSING");
        assert!(formatted.starts_with("BROKEN (exit 127:"));
        assert!(formatted.contains("update/reinstall system package"));
    }
}
