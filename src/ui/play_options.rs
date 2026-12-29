//! Playback options overlay.
//! 2-column asymmetric Bento layout for selecting streaming provider,
//! video quality, media player, and dynamic subtitle language.

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph},
    Frame,
};

use crate::state::AppState;

/// Exact geometry for every interactive region in the Playback Options modal.
/// Shared by both `render_overlay` and mouse hit-testing so click coordinates
/// never drift across terminal sizes or loading/loaded state transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackOptionsLayout {
    pub modal_rect:        Rect,
    pub header_rect:       Rect,
    pub header_bar_row:    u16,
    pub audio_chip_rect:   Rect,
    pub anime4k_chip_rect: Rect,
    pub network_chip_rect: Rect,
    pub pip_chip_rect:     Rect,
    pub corner_chip_rect:  Rect,
    pub autofs_chip_rect:  Rect,
    pub hud_chip_rect:     Rect,
    pub delay_chip_rect:   Rect,
    pub launch_btn_rect:   Rect,
    pub player_rect:       Rect,
    pub provider_rect:     Rect,
    pub quality_rect:      Rect,
    pub subtitle_rect:     Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderPillId {
    Audio,
    Anime4K,
    Network,
    PiP,
    Corner,
    AutoFS,
    Hud,
    Delay,
}

struct HeaderPillSpec {
    id:           HeaderPillId,
    full_label:   String,
    compact_label: String,
    style:        Style,
    priority:     u8,
}

struct BuiltHeaderRow2 {
    line:              Line<'static>,
    audio_chip_rect:   Rect,
    anime4k_chip_rect: Rect,
    network_chip_rect: Rect,
    pip_chip_rect:     Rect,
    corner_chip_rect:  Rect,
    autofs_chip_rect:  Rect,
    hud_chip_rect:     Rect,
    delay_chip_rect:   Rect,
    launch_btn_rect:   Rect,
}

fn build_header_row2(
    header_rect: Rect,
    state: &AppState,
    theme: &crate::ui::theme::ThemePalette,
) -> BuiltHeaderRow2 {
    let row_y = header_rect.y.saturating_add(2);
    let inner_x = header_rect.x.saturating_add(1);
    let inner_w = header_rect.width.saturating_sub(2) as usize;
    let mut out = BuiltHeaderRow2 {
        line: Line::default(),
        audio_chip_rect: Rect::default(),
        anime4k_chip_rect: Rect::default(),
        network_chip_rect: Rect::default(),
        pip_chip_rect: Rect::default(),
        corner_chip_rect: Rect::default(),
        autofs_chip_rect: Rect::default(),
        hud_chip_rect: Rect::default(),
        delay_chip_rect: Rect::default(),
        launch_btn_rect: Rect::default(),
    };

    if inner_w < 8 || header_rect.height < 4 {
        return out;
    }

    let audio_text = if state.pending_dub { "[Dub]" } else { "[Sub]" };
    let audio_style = if state.pending_dub {
        Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)
    } else if state.dub_available == Some(false) {
        Style::default().fg(Color::Rgb(255, 160, 80)).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
    };

    let (a4k_full, a4k_compact, a4k_style) = match state.anime4k_mode {
        crate::config::Anime4KMode::Off => (
            "[Anime4K: Off]".to_string(),
            "[4K: Off]".to_string(),
            Style::default().fg(theme.text_dim),
        ),
        crate::config::Anime4KMode::Balanced => (
            "[Anime4K: Bal]".to_string(),
            "[4K: Bal]".to_string(),
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
        ),
        crate::config::Anime4KMode::Ultra => (
            "[Anime4K: Ultra]".to_string(),
            "[4K: Ultra]".to_string(),
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
        ),
    };

    let net_tag = format!("[{}]", state.network_mode.short_tag());
    let net_fg = match state.network_mode {
        crate::config::NetworkMode::Normal => theme.primary,
        crate::config::NetworkMode::CongestedWifi => Color::Rgb(245, 185, 66),
        crate::config::NetworkMode::UltraSaver => Color::Rgb(80, 220, 145),
    };
    let net_style = Style::default().fg(net_fg).add_modifier(Modifier::BOLD);

    let pip_on = state.live_playback.pip_mode || state.auto_pip;
    let pip_text = if pip_on { "[PiP:On]" } else { "[PiP:Off]" };
    let pip_style = if pip_on {
        Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text_dim)
    };

    let autofs_full = if state.auto_fullscreen { "[AutoFS:On]" } else { "[AutoFS:Off]" };
    let autofs_compact = if state.auto_fullscreen { "[FS:On]" } else { "[FS:Off]" };
    let autofs_style = if state.auto_fullscreen {
        Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text_dim)
    };

    let extreme_delay = state.subtitle_delay_ms.abs() > 15_000;
    let (delay_full, delay_compact) = if state.subtitle_delay_ms == 0 {
        ("[Delay: 0ms]".to_string(), "[0ms]".to_string())
    } else {
        (
            format!("[Delay: {:+}ms]", state.subtitle_delay_ms),
            format!("[{:+}ms]", state.subtitle_delay_ms),
        )
    };
    let delay_style = if state.subtitle_delay_ms == 0 {
        Style::default().fg(theme.text_dim)
    } else if extreme_delay {
        Style::default().fg(Color::Rgb(248, 189, 56)).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
    };

    let mut pills = vec![
        HeaderPillSpec {
            id: HeaderPillId::Audio,
            full_label: audio_text.to_string(),
            compact_label: audio_text.to_string(),
            style: audio_style,
            priority: 0,
        },
        HeaderPillSpec {
            id: HeaderPillId::Anime4K,
            full_label: a4k_full,
            compact_label: a4k_compact,
            style: a4k_style,
            priority: 1,
        },
        HeaderPillSpec {
            id: HeaderPillId::Network,
            full_label: net_tag.clone(),
            compact_label: net_tag,
            style: net_style,
            priority: 1,
        },
        HeaderPillSpec {
            id: HeaderPillId::PiP,
            full_label: pip_text.to_string(),
            compact_label: pip_text.to_string(),
            style: pip_style,
            priority: 2,
        },
    ];
    if pip_on {
        pills.push(HeaderPillSpec {
            id: HeaderPillId::Corner,
            full_label: "[Corner]".to_string(),
            compact_label: "[Corner]".to_string(),
            style: Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            priority: 2,
        });
    }
    pills.extend([
        HeaderPillSpec {
            id: HeaderPillId::AutoFS,
            full_label: autofs_full.to_string(),
            compact_label: autofs_compact.to_string(),
            style: autofs_style,
            priority: 3,
        },
        HeaderPillSpec {
            id: HeaderPillId::Hud,
            full_label: "[HUD]".to_string(),
            compact_label: "[HUD]".to_string(),
            style: Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            priority: 3,
        },
        HeaderPillSpec {
            id: HeaderPillId::Delay,
            full_label: delay_full,
            compact_label: delay_compact,
            style: delay_style,
            priority: if state.subtitle_delay_ms != 0 { 1 } else { 2 },
        },
    ]);

    let (launch_full, launch_compact, launch_style) = match state.playback_options_purpose {
        crate::state::PlaybackOptionsPurpose::LaunchNow => (
            "[ ▶ Play ]",
            "[▶ Play]",
            Style::default()
                .fg(Color::Rgb(80, 220, 145))
                .add_modifier(Modifier::BOLD),
        ),
        crate::state::PlaybackOptionsPurpose::EnqueueSingle => (
            "[ + Queue ]",
            "[+ Queue]",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        crate::state::PlaybackOptionsPurpose::EditQueueItem { .. } => (
            "[ ✓ Apply ]",
            "[✓ Apply]",
            Style::default()
                .fg(Color::Rgb(80, 220, 145))
                .add_modifier(Modifier::BOLD),
        ),
    };

    // Reserve 1 leading space and 1 trailing space inside the header border.
    let usable_w = inner_w.saturating_sub(2);
    let launch_full_w = crate::ui::bidi::display_width(launch_full);
    let launch_compact_w = crate::ui::bidi::display_width(launch_compact);

    let total_width_for = |compact: bool, sep: usize| -> usize {
        pills
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let s = if compact { &p.compact_label } else { &p.full_label };
                (if i == 0 { 0 } else { sep }) + crate::ui::bidi::display_width(s)
            })
            .sum()
    };

    // Choose the roomiest layout mode where all pills + launch button fit cleanly.
    let (use_compact, sep, launch_label, show_launch) =
        if total_width_for(false, 2) + 2 + launch_full_w <= usable_w {
            (false, 2usize, launch_full, true)
        } else if total_width_for(false, 1) + 2 + launch_full_w <= usable_w {
            (false, 1usize, launch_full, true)
        } else if total_width_for(true, 2) + 2 + launch_full_w <= usable_w {
            (true, 2usize, launch_full, true)
        } else if total_width_for(true, 1) + 2 + launch_full_w <= usable_w {
            (true, 1usize, launch_full, true)
        } else if total_width_for(true, 1) + 1 + launch_compact_w <= usable_w {
            (true, 1usize, launch_compact, true)
        } else if usable_w >= launch_compact_w + 10 {
            (true, 1usize, launch_compact, true)
        } else {
            (true, 1usize, "", false)
        };

    let launch_w = if show_launch {
        crate::ui::bidi::display_width(launch_label)
    } else {
        0
    };
    let left_budget = if show_launch {
        usable_w.saturating_sub(launch_w + 1)
    } else {
        usable_w
    };

    // Select complete pills by priority until `left_budget` is full, preserving visual order.
    let mut order: Vec<usize> = (0..pills.len()).collect();
    order.sort_by_key(|&idx| (pills[idx].priority, idx));
    let mut keep = vec![false; pills.len()];
    let mut used = 0usize;
    let mut kept_count = 0usize;
    for idx in order {
        let label = if use_compact {
            &pills[idx].compact_label
        } else {
            &pills[idx].full_label
        };
        let w = crate::ui::bidi::display_width(label);
        let gap = if kept_count == 0 { 0 } else { sep };
        if used + gap + w <= left_budget {
            keep[idx] = true;
            used += gap + w;
            kept_count += 1;
        }
    }

    let mut spans: Vec<Span<'static>> = vec![Span::raw(" ")];
    let mut cursor_x = inner_x.saturating_add(1);
    let mut rendered_left_w = 0usize;
    let mut first = true;

    for (idx, pill) in pills.into_iter().enumerate() {
        if !keep[idx] {
            continue;
        }
        if !first {
            spans.push(Span::raw(" ".repeat(sep)));
            cursor_x = cursor_x.saturating_add(sep as u16);
            rendered_left_w += sep;
        }
        first = false;
        let label = if use_compact {
            pill.compact_label
        } else {
            pill.full_label
        };
        let w = crate::ui::bidi::display_width(&label);
        let rect = Rect {
            x: cursor_x,
            y: row_y,
            width: w as u16,
            height: 1,
        };
        match pill.id {
            HeaderPillId::Audio => out.audio_chip_rect = rect,
            HeaderPillId::Anime4K => out.anime4k_chip_rect = rect,
            HeaderPillId::Network => out.network_chip_rect = rect,
            HeaderPillId::PiP => out.pip_chip_rect = rect,
            HeaderPillId::Corner => out.corner_chip_rect = rect,
            HeaderPillId::AutoFS => out.autofs_chip_rect = rect,
            HeaderPillId::Hud => out.hud_chip_rect = rect,
            HeaderPillId::Delay => out.delay_chip_rect = rect,
        }
        spans.push(Span::styled(label, pill.style));
        cursor_x = cursor_x.saturating_add(w as u16);
        rendered_left_w += w;
    }

    if show_launch && launch_w > 0 && rendered_left_w + 1 + launch_w <= usable_w {
        let gap = usable_w.saturating_sub(rendered_left_w + launch_w);
        spans.push(Span::raw(" ".repeat(gap)));
        cursor_x = cursor_x.saturating_add(gap as u16);
        out.launch_btn_rect = Rect {
            x: cursor_x,
            y: row_y,
            width: launch_w as u16,
            height: 1,
        };
        spans.push(Span::styled(launch_label.to_string(), launch_style));
        spans.push(Span::raw(" "));
    }

    out.line = Line::from(spans);
    out
}

/// Compute modal geometry from the full terminal frame using default modal settings.
pub fn compute_layout(area: Rect) -> PlaybackOptionsLayout {
    let default_state = AppState::new();
    compute_layout_for_state(area, &default_state)
}

/// Compute modal geometry honoring `ModalProportion` & Sprout/Savage mode.
/// For pixel-exact header pill hitboxes, prefer `compute_layout_for_state`.
pub fn compute_layout_for(
    area: Rect,
    proportion: crate::config::ModalProportion,
    is_sprout: bool,
) -> PlaybackOptionsLayout {
    let default_state = AppState::new();
    compute_layout_inner(area, proportion, is_sprout, &default_state).0
}

/// Compute exact 2-column asymmetric Bento geometry & header pill hitboxes from `AppState`.
pub fn compute_layout_for_state(area: Rect, state: &AppState) -> PlaybackOptionsLayout {
    compute_layout_inner(area, state.modal_proportion, state.is_sprout_mode(), state).0
}

fn compute_layout_inner(
    area: Rect,
    proportion: crate::config::ModalProportion,
    is_sprout: bool,
    state: &AppState,
) -> (PlaybackOptionsLayout, Line<'static>) {
    let modal_rect = crate::state::modal_rect_for(
        area,
        &crate::state::Screen::PlaybackOptions,
        proportion,
        is_sprout,
    );

    // 4-row compact header + full-height Bento body (bottom keybind bar removed).
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(0),
        ])
        .split(modal_rect);

    let header_rect = chunks[0];
    let body_rect = chunks[1];

    // 2-column asymmetric Bento grid: 56% Left (Provider over Quality+Player) / 44% Right (Subtitles).
    let body_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(56),
            Constraint::Percentage(44),
        ])
        .split(body_rect);

    let left_col = body_cols[0];
    let subtitle_rect = body_cols[1];

    let left_rows = if left_col.height >= 13 {
        let prov_h = ((left_col.height as u32 * 58) / 100)
            .max(7)
            .min(left_col.height.saturating_sub(6) as u32) as u16;
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(prov_h), Constraint::Min(0)])
            .split(left_col)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
            .split(left_col)
    };

    let provider_rect = left_rows[0];
    let left_bottom = left_rows[1];

    let bottom_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(48),
            Constraint::Percentage(52),
        ])
        .split(left_bottom);

    let quality_rect = bottom_cols[0];
    let player_rect = bottom_cols[1];

    let theme = state.theme();
    let row2 = build_header_row2(header_rect, state, &theme);

    (
        PlaybackOptionsLayout {
            modal_rect,
            header_rect,
            header_bar_row: header_rect.y.saturating_add(2),
            audio_chip_rect: row2.audio_chip_rect,
            anime4k_chip_rect: row2.anime4k_chip_rect,
            network_chip_rect: row2.network_chip_rect,
            pip_chip_rect: row2.pip_chip_rect,
            corner_chip_rect: row2.corner_chip_rect,
            autofs_chip_rect: row2.autofs_chip_rect,
            hud_chip_rect: row2.hud_chip_rect,
            delay_chip_rect: row2.delay_chip_rect,
            launch_btn_rect: row2.launch_btn_rect,
            player_rect,
            provider_rect,
            quality_rect,
            subtitle_rect,
        },
        row2.line,
    )
}

fn clamp_label(text: &str, max_chars: usize) -> String {
    crate::ui::bidi::truncate_words_width(text, max_chars)
}

fn render_progress_badge(
    pct: u8,
    empty_done: bool,
    count_suffix: Option<usize>,
    spinner_idx: usize,
    theme: &crate::ui::theme::ThemePalette,
) -> Line<'static> {
    const SPINNER: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
    let pct = pct.min(100);
    if pct < 100 {
        let glyph = SPINNER[spinner_idx % SPINNER.len()];
        Line::from(Span::styled(
            format!(" {glyph} {pct}% "),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .right_aligned()
    } else if empty_done {
        Line::from(Span::styled(
            " ✗ 100% ".to_string(),
            Style::default()
                .fg(Color::Rgb(255, 110, 110))
                .add_modifier(Modifier::BOLD),
        ))
        .right_aligned()
    } else {
        let label = match count_suffix {
            Some(n) => format!(" ✓ 100% ({n}) "),
            None => " ✓ 100% ".to_string(),
        };
        Line::from(Span::styled(
            label,
            Style::default()
                .fg(Color::Rgb(80, 220, 145))
                .add_modifier(Modifier::BOLD),
        ))
        .right_aligned()
    }
}

fn render_inline_progress_bar(
    pct: u8,
    detail: &str,
    width: u16,
    theme: &crate::ui::theme::ThemePalette,
) -> Line<'static> {
    let pct = pct.min(100);
    let full_suffix = if detail.is_empty() {
        format!(" {pct}%")
    } else {
        format!(" {pct}% · {detail}")
    };
    let short_suffix = format!(" {pct}%");
    let avail = width as usize;

    let full_w = crate::ui::bidi::display_width(&full_suffix);
    let (suffix, suffix_w) = if avail >= full_w + 7 {
        (full_suffix, full_w)
    } else {
        let short_w = crate::ui::bidi::display_width(&short_suffix);
        (short_suffix, short_w)
    };

    let bar_w = avail.saturating_sub(suffix_w + 2);
    if bar_w < 4 {
        return Line::from(vec![
            Span::raw(" "),
            Span::styled(
                clamp_label(suffix.trim_start(), avail.saturating_sub(1).max(1)),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
    }

    let filled = ((bar_w * pct as usize) + 50) / 100;
    let filled = filled.min(bar_w);
    let empty = bar_w.saturating_sub(filled);
    Line::from(vec![
        Span::raw(" "),
        Span::styled(
            "━".repeat(filled),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("─".repeat(empty), Style::default().fg(theme.border_idle)),
        Span::styled(
            suffix,
            Style::default()
                .fg(theme.text_dim)
                .add_modifier(Modifier::BOLD),
        ),
    ])
}

/// Format right-aligned provider badge cleanly (borderless colored `CLN · 1080p` / `EN · 1080p` / `MUX · 1080p`).
fn format_provider_badge(provider: &crate::api::subtitles::ProviderOption) -> (String, Color) {
    let (kind, fallback_res, color) = match provider.embedded_sub {
        crate::api::subtitles::EmbeddedSubtitleKind::None => ("CLN", "✓", Color::Rgb(80, 220, 145)),
        crate::api::subtitles::EmbeddedSubtitleKind::HardsubEn => ("EN", "SD", Color::Rgb(248, 189, 56)),
        crate::api::subtitles::EmbeddedSubtitleKind::SoftMuxed => ("MUX", "✓", Color::Rgb(110, 210, 255)),
    };
    let res = provider.verified_res.as_deref().unwrap_or(fallback_res);
    let badge = if res.ends_with('p') && res.len() <= 5 {
        format!("{kind:>3} · {res:>5}")
    } else {
        format!("{kind:>3} · {res}")
    };
    (badge, color)
}

/// Render the playback options overlay on top of the detail screen.
pub fn render_overlay(frame: &mut Frame, state: &AppState) {
    let (layout, row2_line) = compute_layout_inner(
        frame.area(),
        state.modal_proportion,
        state.is_sprout_mode(),
        state,
    );
    frame.render_widget(Clear, layout.modal_rect);
    let theme = state.theme();

    // ── Header (Row 1: Title + Right Badges, Row 2: Clickable Control Pills) ──
    let header_inner_w = layout.header_rect.width.saturating_sub(2) as usize;
    let header_icon = match state.playback_options_purpose {
        crate::state::PlaybackOptionsPurpose::LaunchNow => "  ",
        crate::state::PlaybackOptionsPurpose::EnqueueSingle => " ◈ ADD TO QUEUE: ",
        crate::state::PlaybackOptionsPurpose::EditQueueItem { .. } => " ◈ EDIT QUEUE: ",
    };

    let (dub_badge_text, dub_badge_style) = match state.dub_available {
        Some(true) => (
            "[Sub + Dub]",
            Style::default()
                .fg(Color::Rgb(100, 255, 120))
                .add_modifier(Modifier::BOLD),
        ),
        Some(false) => (
            "[Sub only]",
            Style::default()
                .fg(Color::Rgb(255, 160, 80))
                .add_modifier(Modifier::BOLD),
        ),
        None => ("", Style::default()),
    };

    let season_year = state.selected_anime.as_ref().and_then(|a| a.season_year);
    let era = crate::services::shaders::AnimeEra::from_year(season_year);
    let era_short = match era {
        crate::services::shaders::AnimeEra::RetroCel => "RETRO",
        crate::services::shaders::AnimeEra::ModernDigital => "MODERN",
    };
    let era_text = match season_year {
        Some(y) => format!("[{era_short} · {y}]"),
        None => format!("[{era_short}]"),
    };
    let era_style = match era {
        crate::services::shaders::AnimeEra::RetroCel => Style::default()
            .fg(Color::Rgb(255, 190, 90))
            .add_modifier(Modifier::BOLD),
        crate::services::shaders::AnimeEra::ModernDigital => Style::default()
            .fg(Color::Rgb(90, 210, 255))
            .add_modifier(Modifier::BOLD),
    };

    let icon_w = crate::ui::bidi::display_width(header_icon);
    let dub_w = crate::ui::bidi::display_width(dub_badge_text);
    let era_w = crate::ui::bidi::display_width(&era_text);
    let both_badges_w = if dub_w > 0 { dub_w + 2 + era_w } else { era_w };

    // Decide which right-aligned badges fit while keeping at least 14 cols for the title.
    let (show_dub, show_era, right_w) =
        if header_inner_w >= icon_w + 14 + 2 + both_badges_w + 1 {
            (dub_w > 0, true, both_badges_w)
        } else if dub_w > 0 && header_inner_w >= icon_w + 14 + 2 + dub_w + 1 {
            (true, false, dub_w)
        } else if header_inner_w >= icon_w + 14 + 2 + era_w + 1 {
            (false, true, era_w)
        } else {
            (false, false, 0)
        };

    let title_budget = if right_w > 0 {
        header_inner_w.saturating_sub(icon_w + right_w + 3).max(8)
    } else {
        header_inner_w.saturating_sub(icon_w + 1).max(8)
    };

    let raw_title = state
        .selected_anime
        .as_ref()
        .map(|a| {
            let ep = state.selected_episode.unwrap_or(1);
            format!("{} · Ep {}", a.short_title(), ep)
        })
        .unwrap_or_else(|| "Choose options before launch".to_string());
    let title_line = clamp_label(&raw_title, title_budget);
    let rendered_title_w = crate::ui::bidi::display_width(&title_line);

    let mut row1_spans = vec![
        Span::styled(
            header_icon,
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            title_line,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if right_w > 0 {
        let gap = header_inner_w
            .saturating_sub(icon_w + rendered_title_w + right_w + 1)
            .max(1);
        row1_spans.push(Span::raw(" ".repeat(gap)));
        if show_dub {
            row1_spans.push(Span::styled(dub_badge_text, dub_badge_style));
            if show_era {
                row1_spans.push(Span::raw("  "));
            }
        }
        if show_era {
            row1_spans.push(Span::styled(era_text, era_style));
        }
        row1_spans.push(Span::raw(" "));
    }

    let header = Paragraph::new(vec![Line::from(row1_spans), row2_line]).block(
        Block::default()
            .title(Span::styled(
                "  Playback Configuration ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border_focus)),
    );
    frame.render_widget(header, layout.header_rect);

    let spinner_idx = state
        .stream_load_started_at
        .map(|t| (t.elapsed().as_millis() / 120) as usize)
        .unwrap_or(0);

    // ── Left Top (Col 1): Streaming Provider Selection ───────────────────
    let p_focused = state.playback_focus_column == 1;
    let p_border_style = if p_focused {
        Style::default().fg(theme.border_focus)
    } else {
        Style::default().fg(theme.border_idle)
    };

    let p_pct = state.provider_load_pct.min(100);
    let p_empty_done = p_pct >= 100 && state.playback_providers.is_empty();
    let p_title = if layout.provider_rect.width >= 32 {
        if p_focused {
            " 󰢹 Provider (Active) "
        } else {
            " 󰢹 Provider "
        }
    } else if layout.provider_rect.width >= 22 {
        " 󰢹 Provider "
    } else {
        " 󰢹 Prov "
    };
    let p_badge = render_progress_badge(p_pct, p_empty_done, None, spinner_idx, &theme);
    let p_block = Block::default()
        .title_top(Line::from(Span::styled(
            p_title,
            Style::default()
                .fg(if p_focused {
                    theme.border_focus
                } else {
                    theme.text_dim
                })
                .add_modifier(Modifier::BOLD),
        )))
        .title_top(p_badge)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(p_border_style);

    let p_inner = p_block.inner(layout.provider_rect);
    frame.render_widget(p_block, layout.provider_rect);

    let (p_list_area, p_bar_area) = if p_pct < 100 && p_inner.height >= 2 {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(p_inner);
        (split[0], Some(split[1]))
    } else {
        (p_inner, None)
    };

    let p_inner_w = p_list_area.width as usize;
    let p_budget = p_inner_w.saturating_sub(4).max(4);
    let p_items: Vec<ListItem> = if (state.is_loading_subs || p_pct < 100)
        && state.playback_providers.is_empty()
    {
        let probe_msg = if state.provider_retrying_dual_stack {
            "Retrying dual-stack…"
        } else {
            "Probing sources…"
        };
        vec![ListItem::new(Line::from(vec![
            Span::styled(
                " ⟳ ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                clamp_label(probe_msg, p_budget),
                Style::default().fg(theme.text_dim),
            ),
        ]))]
    } else if state.playback_providers.is_empty() {
        vec![
            ListItem::new(Line::from(vec![
                Span::styled(
                    " ✗ ",
                    Style::default()
                        .fg(Color::Rgb(255, 110, 110))
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    clamp_label("No source for Ep", p_budget),
                    Style::default().fg(Color::Rgb(255, 130, 130)),
                ),
            ])),
            ListItem::new(Line::from(vec![
                Span::styled(
                    " ↻ ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    clamp_label(
                        if p_budget >= 18 {
                            "Press [r] to retry"
                        } else {
                            "[r] Retry"
                        },
                        p_budget,
                    ),
                    Style::default().fg(theme.text_dim),
                ),
            ])),
        ]
    } else {
        state
            .playback_providers
            .iter()
            .enumerate()
            .map(|(i, provider)| {
                let is_selected = i == state.playback_provider_cursor;
                let radio = if is_selected { " ● " } else { " ○ " };
                let is_unsupported_dub = state.pending_dub && !provider.supports_dub;
                let radio_style = if is_selected {
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                };

                let (badge_str, badge_style, name_style) = if is_unsupported_dub {
                    (
                        "No Dub".to_string(),
                        Style::default().fg(Color::Rgb(110, 110, 125)),
                        Style::default().fg(Color::Rgb(100, 100, 115)),
                    )
                } else {
                    let (tag, color) = format_provider_badge(provider);
                    let n_style = if is_selected {
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD)
                    } else if provider.embedded_sub.has_baked_english() {
                        Style::default().fg(Color::Rgb(245, 190, 95))
                    } else {
                        Style::default().fg(Color::Rgb(185, 185, 200))
                    };
                    (
                        tag,
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                        n_style,
                    )
                };

                let badge_w = crate::ui::bidi::display_width(&badge_str);
                let min_gap = 2usize;
                let name_budget = p_inner_w.saturating_sub(3 + badge_w + 1 + min_gap).max(4);
                let rendered_name = clamp_label(&provider.name, name_budget);
                let name_w = crate::ui::bidi::display_width(&rendered_name);
                let pad = p_inner_w.saturating_sub(3 + name_w + badge_w + 1).max(1);

                ListItem::new(Line::from(vec![
                    Span::styled(radio, radio_style),
                    Span::styled(rendered_name, name_style),
                    Span::raw(" ".repeat(pad)),
                    Span::styled(badge_str, badge_style),
                    Span::raw(" "),
                ]))
            })
            .collect()
    };

    let mut p_state = ListState::default().with_selected(Some(
        state
            .playback_provider_cursor
            .min(p_items.len().saturating_sub(1)),
    ));
    frame.render_stateful_widget(List::new(p_items), p_list_area, &mut p_state);
    if let Some(bar_rect) = p_bar_area {
        let p_detail = if state.provider_retrying_dual_stack {
            format!(
                "retry {}/{}",
                state.provider_load_done,
                state.provider_load_total.max(1)
            )
        } else {
            format!(
                "{}/{}",
                state.provider_load_done,
                state.provider_load_total.max(1)
            )
        };
        let bar_line = render_inline_progress_bar(p_pct, &p_detail, bar_rect.width, &theme);
        frame.render_widget(Paragraph::new(bar_line), bar_rect);
    }

    // ── Left Bottom-Left (Col 2): Quality Selection ──────────────────────
    let q_focused = state.playback_focus_column == 2;
    let q_border_style = if q_focused {
        Style::default().fg(theme.border_focus)
    } else {
        Style::default().fg(theme.border_idle)
    };

    let q_cap_tag = state
        .network_mode
        .max_height_cap()
        .map(|h| format!(" (<={h}p)"))
        .unwrap_or_default();
    let q_title = if q_focused && layout.quality_rect.width >= 24 {
        format!(" 󰗃 Quality{q_cap_tag} (Active) ")
    } else {
        format!(" 󰗃 Quality{q_cap_tag} ")
    };

    let q_block = Block::default()
        .title(Span::styled(
            q_title,
            Style::default()
                .fg(if q_focused {
                    theme.border_focus
                } else {
                    theme.text_dim
                })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(q_border_style);

    let q_inner = q_block.inner(layout.quality_rect);
    frame.render_widget(q_block, layout.quality_rect);

    let q_budget = (q_inner.width as usize).saturating_sub(4).max(4);
    let (q_items, q_sel): (Vec<ListItem>, usize) = if state.is_loading_subs
        && state.playback_qualities.is_empty()
    {
        (
            vec![
                ListItem::new(Line::from(vec![
                    Span::styled(" · ", Style::default().fg(theme.primary)),
                    Span::styled(
                        clamp_label("Detecting resolutions…", q_budget),
                        Style::default().fg(theme.text_dim),
                    ),
                ])),
                ListItem::new(Line::from(vec![
                    Span::raw("   "),
                    Span::styled(
                        clamp_label("Verifying codecs…", q_budget),
                        Style::default().fg(theme.text_dim),
                    ),
                ])),
            ],
            0,
        )
    } else if state.playback_qualities.is_empty() {
        (
            vec![ListItem::new(Line::from(vec![
                Span::styled(
                    " ● ",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    clamp_label("Default Stream", q_budget),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
            ]))],
            0,
        )
    } else {
        let has_wide_res = state
            .playback_qualities
            .iter()
            .any(|q| q.label.starts_with("1080p") || q.label.starts_with("2160p"));
        let items: Vec<ListItem> = state
            .playback_qualities
            .iter()
            .enumerate()
            .map(|(i, quality)| {
                let is_selected = i == state.playback_quality_cursor;
                let radio = if is_selected { " ● " } else { " ○ " };
                let style = if is_selected {
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Rgb(175, 175, 190))
                };
                let radio_style = if is_selected {
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                };
                let raw = quality.display_with_bitrate();
                let aligned = if has_wide_res
                    && (raw.starts_with("720p")
                        || raw.starts_with("480p")
                        || raw.starts_with("360p"))
                    && q_budget >= crate::ui::bidi::display_width(&raw) + 1
                {
                    format!(" {raw}")
                } else {
                    clamp_label(&raw, q_budget)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(radio, radio_style),
                    Span::styled(aligned, style),
                ]))
            })
            .collect();
        let sel = state
            .playback_quality_cursor
            .min(items.len().saturating_sub(1));
        (items, sel)
    };

    let mut q_state = ListState::default().with_selected(Some(q_sel));
    frame.render_stateful_widget(List::new(q_items), q_inner, &mut q_state);

    // ── Left Bottom-Right (Col 0): Media Player Selection ────────────────
    let pl_focused = state.playback_focus_column == 0;
    let pl_border_style = if pl_focused {
        Style::default().fg(theme.border_focus)
    } else {
        Style::default().fg(theme.border_idle)
    };

    let pl_title = if pl_focused && layout.player_rect.width >= 24 {
        " 󰐊 Player (Active) "
    } else {
        " 󰐊 Player "
    };
    let pl_block = Block::default()
        .title(Span::styled(
            pl_title,
            Style::default()
                .fg(if pl_focused {
                    theme.border_focus
                } else {
                    theme.text_dim
                })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(pl_border_style);

    let pl_inner = pl_block.inner(layout.player_rect);
    frame.render_widget(pl_block, layout.player_rect);

    let eff_auto_player = if state.has_mpv {
        "mpv"
    } else if cfg!(windows) && state.has_mpvnet {
        "mpv.net"
    } else if cfg!(target_os = "linux") && state.has_celluloid {
        "Celluloid"
    } else {
        "mpv"
    };
    let pl_budget = (pl_inner.width as usize).saturating_sub(4).max(4);
    let pl_items: Vec<ListItem> = state
        .playback_players
        .iter()
        .enumerate()
        .map(|(i, player)| {
            let is_selected = i == state.playback_player_cursor;
            let radio = if is_selected { " ● " } else { " ○ " };
            let (name, is_avail) = match player {
                crate::config::Player::AutoBest => (
                    format!("Auto-Best ({eff_auto_player})"),
                    state.has_any_player(),
                ),
                crate::config::Player::Mpv => ("mpv".to_string(), state.has_mpv),
                crate::config::Player::MpvNet => {
                    if cfg!(windows) {
                        ("mpv.net".to_string(), state.has_mpvnet)
                    } else {
                        ("mpv.net (Win)".to_string(), false)
                    }
                }
                crate::config::Player::Celluloid => {
                    if cfg!(target_os = "linux") {
                        ("Celluloid (GTK)".to_string(), state.has_celluloid)
                    } else {
                        ("Celluloid (Linux)".to_string(), false)
                    }
                }
            };

            let style = if !is_avail {
                Style::default().fg(Color::Rgb(110, 110, 125))
            } else if is_selected {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(175, 175, 190))
            };

            let radio_style = if is_selected {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };

            ListItem::new(Line::from(vec![
                Span::styled(radio, radio_style),
                Span::styled(clamp_label(&name, pl_budget), style),
            ]))
        })
        .collect();

    let mut pl_state = ListState::default().with_selected(Some(state.playback_player_cursor));
    frame.render_stateful_widget(List::new(pl_items), pl_inner, &mut pl_state);

    // ── Right Full-Height (Col 3): Subtitle Language Selection ───────────
    let sub_focused = state.playback_focus_column == 3;
    let sub_border_style = if sub_focused {
        Style::default().fg(theme.border_focus)
    } else {
        Style::default().fg(theme.border_idle)
    };

    let active_prov_hardsub = state
        .playback_providers
        .get(state.playback_provider_cursor)
        .is_some_and(|p| p.embedded_sub.has_baked_english());
    let sub_pct = if active_prov_hardsub {
        100
    } else {
        state.sub_load_pct.min(100)
    };
    let lang_count = state
        .playback_sub_languages
        .iter()
        .filter(|s| !s.is_none())
        .count();
    let sub_count_suffix = if !active_prov_hardsub
        && sub_pct >= 100
        && lang_count > 0
        && layout.subtitle_rect.width >= 40
    {
        Some(lang_count)
    } else {
        None
    };
    let sub_title = if layout.subtitle_rect.width >= 36 {
        if sub_focused {
            " 󰨖 Subtitles (Active) "
        } else {
            " 󰨖 Available Subtitles "
        }
    } else if layout.subtitle_rect.width >= 24 {
        " 󰨖 Subtitles "
    } else {
        " 󰨖 Subs "
    };
    let sub_badge = render_progress_badge(sub_pct, false, sub_count_suffix, spinner_idx, &theme);
    let sub_block = Block::default()
        .title_top(Line::from(Span::styled(
            sub_title,
            Style::default()
                .fg(if sub_focused {
                    theme.border_focus
                } else {
                    theme.text_dim
                })
                .add_modifier(Modifier::BOLD),
        )))
        .title_top(sub_badge)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(sub_border_style);

    let sub_inner = sub_block.inner(layout.subtitle_rect);
    frame.render_widget(sub_block, layout.subtitle_rect);

    let (sub_list_area, sub_bar_area) =
        if !active_prov_hardsub && sub_pct < 100 && sub_inner.height >= 2 {
            let split = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Min(1), Constraint::Length(1)])
                .split(sub_inner);
            (split[0], Some(split[1]))
        } else {
            (sub_inner, None)
        };

    let sub_budget = (sub_list_area.width as usize).saturating_sub(4).max(4);
    let (sub_items, sub_sel): (Vec<ListItem>, usize) = if active_prov_hardsub {
        (
            vec![ListItem::new(Line::from(vec![
                Span::styled(
                    " ● ",
                    Style::default()
                        .fg(Color::Rgb(248, 189, 56))
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    clamp_label("Embedded EN (Hardsub only)", sub_budget),
                    Style::default()
                        .fg(Color::Rgb(248, 189, 56))
                        .add_modifier(Modifier::BOLD),
                ),
            ]))],
            0,
        )
    } else if state.is_loading_subs && state.playback_sub_languages.len() <= 2 {
        (
            vec![
                ListItem::new(Line::from(vec![
                    Span::styled(" · ", Style::default().fg(theme.primary)),
                    Span::styled(
                        clamp_label("No subtitles", sub_budget),
                        Style::default().fg(theme.text_dim),
                    ),
                ])),
                ListItem::new(Line::from(vec![
                    Span::raw("   "),
                    Span::styled(
                        clamp_label("Detecting subtitle tracks…", sub_budget),
                        Style::default().fg(theme.text_dim),
                    ),
                ])),
            ],
            0,
        )
    } else {
        let items: Vec<ListItem> = state
            .playback_sub_languages
            .iter()
            .enumerate()
            .map(|(i, sub)| {
                let is_selected = i == state.playback_sub_cursor;
                let radio = if is_selected { " ● " } else { " ○ " };
                let style = if is_selected {
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Rgb(175, 175, 190))
                };
                let radio_style = if is_selected {
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                };

                ListItem::new(Line::from(vec![
                    Span::styled(radio, radio_style),
                    Span::styled(clamp_label(&sub.name, sub_budget), style),
                ]))
            })
            .collect();
        let sel = state.playback_sub_cursor.min(items.len().saturating_sub(1));
        (items, sel)
    };

    let mut sub_state = ListState::default().with_selected(Some(sub_sel));
    frame.render_stateful_widget(List::new(sub_items), sub_list_area, &mut sub_state);
    if let Some(bar_rect) = sub_bar_area {
        let sub_detail = match state.sub_load_stage {
            crate::api::subtitles::SubLoadStage::Scanning => "Scanning".to_string(),
            crate::api::subtitles::SubLoadStage::Verifying => {
                if state.sub_load_total > 0 {
                    format!("{}/{} subs", state.sub_load_done, state.sub_load_total)
                } else {
                    "Verifying".to_string()
                }
            }
            crate::api::subtitles::SubLoadStage::Ready => String::new(),
        };
        let bar_line = render_inline_progress_bar(sub_pct, &sub_detail, bar_rect.width, &theme);
        frame.render_widget(Paragraph::new(bar_line), bar_rect);
    }

    if state.custom_sub_import.open
        && state.custom_sub_import.target == crate::state::CustomSubImportTarget::PlayOptions
    {
        crate::ui::download::render_custom_sub_import_modal(frame, frame.area(), state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    fn make_provider(
        id: &str,
        name: &str,
        res: &str,
        embedded_sub: crate::api::subtitles::EmbeddedSubtitleKind,
    ) -> crate::api::subtitles::ProviderOption {
        crate::api::subtitles::ProviderOption {
            id: id.into(),
            name: name.into(),
            server_label: id.into(),
            supports_sub: true,
            supports_dub: true,
            is_verified: true,
            verified_res: Some(res.into()),
            master_url: Some("https://example.com/master.m3u8".into()),
            qualities: vec![],
            subtitles: vec![],
            referer: None,
            extra_http_headers: Vec::new(),
            needs_hls_proxy: false,
            embedded_sub,
        }
    }

    #[test]
    fn test_play_options_modal_geometry_identical_between_loading_and_loaded() {
        for &(w, h) in &[(84u16, 26u16), (90, 28), (120, 36)] {
            let area = Rect::new(0, 0, w, h);

            let mut loading_state = AppState::new();
            loading_state.selected_episode = Some(13);
            loading_state.open_playback_options(
                "Hunter x Hunter (2011)".to_string(),
                0,
                true,
                crate::config::Player::Mpv,
            );

            let mut loaded_state = AppState::new();
            loaded_state.selected_episode = Some(13);
            loaded_state.open_playback_options(
                "Hunter x Hunter (2011)".to_string(),
                0,
                true,
                crate::config::Player::Mpv,
            );
            loaded_state.is_loading_subs = false;
            loaded_state.playback_providers = vec![make_provider(
                "hd1",
                "MegaPlay Direct",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::None,
            )];
            loaded_state.playback_qualities = vec![
                crate::api::subtitles::QualityOption::simple("1080p", ""),
                crate::api::subtitles::QualityOption::simple("720p", ""),
            ];
            loaded_state.playback_sub_languages = vec![
                crate::api::subtitles::SubtitleOption::none_option(),
                crate::api::subtitles::SubtitleOption::default_english(),
            ];

            let layout_loading = compute_layout_for_state(area, &loading_state);
            let layout_loaded = compute_layout_for_state(area, &loaded_state);
            assert_eq!(layout_loading, layout_loaded);

            // Verify 2-column Bento layout invariants & zero bottom footer.
            assert_eq!(layout_loading.header_rect.height, 4);
            assert_eq!(
                layout_loading.provider_rect.y,
                layout_loading.header_rect.bottom()
            );
            assert_eq!(
                layout_loading.subtitle_rect.y,
                layout_loading.header_rect.bottom()
            );
            assert_eq!(
                layout_loading.subtitle_rect.bottom(),
                layout_loading.modal_rect.bottom()
            );
            assert_eq!(
                layout_loading.quality_rect.y,
                layout_loading.provider_rect.bottom()
            );
            assert_eq!(
                layout_loading.player_rect.y,
                layout_loading.provider_rect.bottom()
            );
            assert_eq!(
                layout_loading.quality_rect.bottom(),
                layout_loading.modal_rect.bottom()
            );
            assert_eq!(
                layout_loading.player_rect.bottom(),
                layout_loading.modal_rect.bottom()
            );

            let mut term_loading = Terminal::new(TestBackend::new(w, h)).unwrap();
            term_loading
                .draw(|f| render_overlay(f, &loading_state))
                .unwrap();

            let mut term_loaded = Terminal::new(TestBackend::new(w, h)).unwrap();
            term_loaded
                .draw(|f| render_overlay(f, &loaded_state))
                .unwrap();

            let buf_loading = term_loading.backend().buffer();
            let buf_loaded = term_loaded.backend().buffer();
            for rect in [
                layout_loading.provider_rect,
                layout_loading.quality_rect,
                layout_loading.player_rect,
                layout_loading.subtitle_rect,
            ] {
                assert_eq!(
                    buf_loading.cell((rect.x, rect.y)).unwrap().symbol(),
                    buf_loaded.cell((rect.x, rect.y)).unwrap().symbol()
                );
                assert_eq!(
                    buf_loading
                        .cell((rect.right() - 1, rect.bottom() - 1))
                        .unwrap()
                        .symbol(),
                    buf_loaded
                        .cell((rect.right() - 1, rect.bottom() - 1))
                        .unwrap()
                        .symbol()
                );
            }
        }
    }

    #[test]
    fn test_play_options_network_chip_and_capped_quality_render() {
        let mut state = AppState::new();
        state.selected_episode = Some(4);
        state.network_mode = crate::config::NetworkMode::CongestedWifi;
        state.open_playback_options("Frieren".to_string(), 0, false, crate::config::Player::Mpv);
        state.is_loading_subs = false;
        state.playback_qualities = vec![crate::api::subtitles::QualityOption {
            label: "720p".into(),
            url: String::new(),
            height: Some(720),
            tbr_kbps: Some(1600),
            fps_x10: Some(240),
            audio_urls: Vec::new(),
            has_demuxed_audio: false,
            needs_hls_proxy: false,
        }];
        let area = Rect::new(0, 0, 120, 36);
        let layout = compute_layout_for_state(area, &state);
        assert_eq!(layout.network_chip_rect.height, 1);
        assert!(layout.network_chip_rect.width > 0);
        let mut term = Terminal::new(TestBackend::new(120, 36)).unwrap();
        term.draw(|f| render_overlay(f, &state)).unwrap();
        let mut text = String::new();
        let buf = term.backend().buffer();
        for y in 0..36 {
            for x in 0..120 {
                text.push_str(buf[(x, y)].symbol());
            }
        }
        assert!(text.contains("NET:WIFI"));
        assert!(text.contains("(<=720p)"));
        assert!(text.contains("720p · 1.6M"));
    }

    #[test]
    fn test_play_options_header_chips_never_overflow_or_slice() {
        let mut state = AppState::new();
        state.selected_episode = Some(7);
        state.anime4k_mode = crate::config::Anime4KMode::Ultra;
        state.open_playback_options(
            "Serial Experiments Lain".to_string(),
            0,
            false,
            crate::config::Player::AutoBest,
        );
        state.dub_available = Some(true);
        state.is_loading_subs = false;

        for w in [76u16, 84, 96, 110, 130] {
            let area = Rect::new(0, 0, w, 28);
            let layout = compute_layout_for_state(area, &state);
            let mut term = Terminal::new(TestBackend::new(w, 28)).unwrap();
            term.draw(|f| render_overlay(f, &state)).unwrap();
            let buf = term.backend().buffer();

            let row2_y = layout.header_bar_row;
            let mut row2_text = String::new();
            for x in (layout.header_rect.x + 1)..layout.header_rect.right().saturating_sub(1) {
                row2_text.push_str(buf[(x, row2_y)].symbol());
            }

            // Never slices `[Delay: 0ms]` / `[0ms]` into `[0m` and brackets stay balanced.
            assert!(
                !row2_text.contains("[0m "),
                "sliced delay pill at w={w}: {row2_text}"
            );
            assert!(
                row2_text.contains("[Delay: 0ms]") || row2_text.contains("[0ms]"),
                "missing intact delay pill at w={w}: {row2_text}"
            );
            assert_eq!(
                row2_text.matches('[').count(),
                row2_text.matches(']').count(),
                "unbalanced brackets at w={w}: {row2_text}"
            );
            assert!(
                row2_text.contains("[ ▶ Play ]") || row2_text.contains("[▶ Play]"),
                "missing right-aligned Play pill at w={w}: {row2_text}"
            );

            // Verify every rendered chip hitbox stays strictly inside header inner bounds.
            let inner_left = layout.header_rect.x + 1;
            let inner_right = layout.header_rect.right().saturating_sub(1);
            for chip in [
                layout.audio_chip_rect,
                layout.anime4k_chip_rect,
                layout.network_chip_rect,
                layout.pip_chip_rect,
                layout.corner_chip_rect,
                layout.autofs_chip_rect,
                layout.hud_chip_rect,
                layout.delay_chip_rect,
                layout.launch_btn_rect,
            ] {
                if chip.width > 0 {
                    assert_eq!(chip.y, row2_y);
                    assert!(chip.x >= inner_left, "chip out of left bound at w={w}: {chip:?}");
                    assert!(
                        chip.right() <= inner_right,
                        "chip out of right bound at w={w}: {chip:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_play_options_provider_and_player_names_never_truncated_mid_word() {
        let mut state = AppState::new();
        state.has_mpv = true;
        state.has_celluloid = true;
        state.selected_episode = Some(7);
        state.open_playback_options(
            "Serial Experiments Lain".to_string(),
            0,
            false,
            crate::config::Player::AutoBest,
        );
        state.is_loading_subs = false;
        state.finish_stream_loading();
        state.playback_providers = vec![
            make_provider(
                "megaplay",
                "MegaPlay Direct",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::None,
            ),
            make_provider(
                "animeonsen",
                "AnimeOnsen",
                "720p",
                crate::api::subtitles::EmbeddedSubtitleKind::None,
            ),
            make_provider(
                "zoko",
                "ZokoAnime",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::None,
            ),
            make_provider(
                "anizone",
                "AniZone",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::None,
            ),
            make_provider(
                "animegg",
                "AnimeGG Direct",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::HardsubEn,
            ),
            make_provider(
                "animeheaven",
                "AnimeHeaven Direct",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::HardsubEn,
            ),
            make_provider(
                "vidmoly",
                "Vidmoly Direct",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::None,
            ),
            make_provider(
                "megaplay-hd1",
                "MegaPlay HD-1",
                "1080p",
                crate::api::subtitles::EmbeddedSubtitleKind::None,
            ),
        ];

        for &(w, h) in &[(84u16, 26u16), (100, 30)] {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| render_overlay(f, &state)).unwrap();
            let buf = term.backend().buffer();
            let mut full_text = String::new();
            for y in 0..h {
                for x in 0..w {
                    full_text.push_str(buf[(x, y)].symbol());
                }
                full_text.push('\n');
            }

            for expected_provider in [
                "MegaPlay Direct",
                "AnimeOnsen",
                "ZokoAnime",
                "AniZone",
                "AnimeGG Direct",
                "AnimeHeaven Direct",
                "Vidmoly Direct",
                "MegaPlay HD-1",
            ] {
                assert!(
                    full_text.contains(expected_provider),
                    "provider '{expected_provider}' truncated at {w}x{h}:\n{full_text}"
                );
            }

            assert!(
                full_text.contains("CLN · 1080p"),
                "clean right badge missing at {w}x{h}:\n{full_text}"
            );
            assert!(
                full_text.contains("EN · 1080p"),
                "hardsub right badge missing at {w}x{h}:\n{full_text}"
            );
            assert!(
                full_text.contains("Auto-Best (mpv)"),
                "Auto-Best (mpv) truncated at {w}x{h}:\n{full_text}"
            );
            #[cfg(target_os = "linux")]
            assert!(
                full_text.contains("Celluloid (GTK)"),
                "Celluloid (GTK) truncated at {w}x{h}:\n{full_text}"
            );
            // Bottom keybind footer is completely removed.
            assert!(
                !full_text.contains("[Tab/h/l]"),
                "old footer bar should be removed at {w}x{h}:\n{full_text}"
            );
        }
    }

    #[test]
    fn test_play_options_progress_badges_and_bottom_bars_transition_to_100_pct() {
        let mut state = AppState::new();
        state.selected_episode = Some(1);
        state.open_playback_options("Monster".to_string(), 0, false, crate::config::Player::Mpv);
        state.apply_stream_load_progress(crate::api::subtitles::StreamLoadProgress {
            provider_done: 3,
            provider_total: 8,
            provider_pct: 50,
            sub_done: 7,
            sub_total: 12,
            sub_pct: 79,
            sub_stage: crate::api::subtitles::SubLoadStage::Verifying,
            retrying_dual_stack: false,
        });

        let mut term = Terminal::new(TestBackend::new(124, 34)).unwrap();
        term.draw(|f| render_overlay(f, &state)).unwrap();
        let buf = term.backend().buffer();
        let mut mid_text = String::new();
        for y in 0..34 {
            for x in 0..124 {
                mid_text.push_str(buf[(x, y)].symbol());
            }
        }
        assert!(mid_text.contains("50%"), "provider 50% badge missing: {mid_text}");
        assert!(mid_text.contains("3/8"), "provider 3/8 bar detail missing: {mid_text}");
        assert!(mid_text.contains("79%"), "subtitle 79% badge missing: {mid_text}");
        assert!(mid_text.contains("7/12 subs"), "subtitle 7/12 bar detail missing: {mid_text}");

        // Complete loading -> both badges lock to ✓ 100% and bottom progress bars collapse.
        state.is_loading_subs = false;
        state.playback_providers = vec![make_provider(
            "zoko",
            "ZokoAnime",
            "1080p",
            crate::api::subtitles::EmbeddedSubtitleKind::None,
        )];
        state.playback_sub_languages = vec![
            crate::api::subtitles::SubtitleOption::none_option(),
            crate::api::subtitles::SubtitleOption::default_english(),
        ];
        state.finish_stream_loading();

        let mut term_done = Terminal::new(TestBackend::new(124, 34)).unwrap();
        term_done.draw(|f| render_overlay(f, &state)).unwrap();
        let buf_done = term_done.backend().buffer();
        let mut done_text = String::new();
        for y in 0..34 {
            for x in 0..124 {
                done_text.push_str(buf_done[(x, y)].symbol());
            }
        }
        assert!(done_text.contains("✓ 100%"), "100% checkmark badge missing");
        assert!(!done_text.contains("3/8"), "provider bottom bar should collapse at 100%");
        assert!(!done_text.contains("7/12 subs"), "subtitle bottom bar should collapse at 100%");
    }

    #[test]
    fn test_play_options_hardsub_and_empty_provider_badges() {
        let mut state = AppState::new();
        state.selected_episode = Some(1);
        state.open_playback_options("Monster".to_string(), 0, false, crate::config::Player::Mpv);
        state.playback_providers = vec![make_provider(
            "animeheaven",
            "AnimeHeaven",
            "1080p",
            crate::api::subtitles::EmbeddedSubtitleKind::HardsubEn,
        )];
        state.sub_load_pct = 25;
        let mut term = Terminal::new(TestBackend::new(110, 30)).unwrap();
        term.draw(|f| render_overlay(f, &state)).unwrap();
        let buf = term.backend().buffer();
        let mut txt = String::new();
        for y in 0..30 {
            for x in 0..110 {
                txt.push_str(buf[(x, y)].symbol());
            }
        }
        assert!(txt.contains("Embedded EN (Hardsub only)"));
        assert!(txt.contains("✓ 100%"));

        // 0 providers at 100% -> ✗ 100% badge
        state.playback_providers.clear();
        state.is_loading_subs = false;
        state.finish_stream_loading();
        let mut term_empty = Terminal::new(TestBackend::new(110, 30)).unwrap();
        term_empty.draw(|f| render_overlay(f, &state)).unwrap();
        let buf_e = term_empty.backend().buffer();
        let mut txt_e = String::new();
        for y in 0..30 {
            for x in 0..110 {
                txt_e.push_str(buf_e[(x, y)].symbol());
            }
        }
        assert!(txt_e.contains("✗ 100%"));
        assert!(txt_e.contains("[r]"));
    }
}
