//! Playback options overlay.
//! Allows selecting video stream quality and dynamic subtitle language.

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
    pub player_chip_rect:  Rect,
    pub audio_chip_rect:   Rect,
    pub anime4k_chip_rect: Rect,
    pub network_chip_rect: Rect,
    pub pip_chip_rect:     Rect,
    pub corner_chip_rect:  Rect,
    pub autofs_chip_rect:  Rect,
    pub hud_chip_rect:     Rect,
    pub player_rect:       Rect,
    pub provider_rect:     Rect,
    pub quality_rect:      Rect,
    pub subtitle_rect:     Rect,
    pub footer_rect:       Rect,
    pub launch_btn_rect:   Rect,
    pub back_btn_rect:     Rect,
}

/// Compute invariant modal geometry from the full terminal frame.
pub fn compute_layout(area: Rect) -> PlaybackOptionsLayout {
    compute_layout_for(area, crate::config::ModalProportion::default(), false)
}

/// Compute modal geometry honoring `ModalProportion` & Sprout/Savage mode.
pub fn compute_layout_for(
    area: Rect,
    proportion: crate::config::ModalProportion,
    is_sprout: bool,
) -> PlaybackOptionsLayout {
    let modal_rect = crate::state::modal_rect_for(
        area,
        &crate::state::Screen::PlaybackOptions,
        proportion,
        is_sprout,
    );
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(5), // Header info + network telemetry bar
            Constraint::Min(0),    // 4-column body (Player + Provider + Quality + Subtitles)
            Constraint::Length(3), // Footer hints
        ])
        .split(modal_rect);

    let header_rect = chunks[0];
    let body_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(20),
            Constraint::Percentage(24),
            Constraint::Percentage(22),
            Constraint::Percentage(34),
        ])
        .split(chunks[1]);
    let footer_rect = chunks[2];

    let header_bar_row = header_rect.y.saturating_add(2);
    let inner_x = header_rect.x.saturating_add(1);
    let inner_w = header_rect.width.saturating_sub(2);
    let third = (inner_w / 3).max(1);
    let player_chip_rect = Rect {
        x: inner_x,
        y: header_bar_row,
        width: third.min(inner_w),
        height: 1,
    };
    let audio_chip_rect = Rect {
        x: inner_x.saturating_add(third),
        y: header_bar_row,
        width: third.min(inner_w.saturating_sub(third)),
        height: 1,
    };
    let a4k_x = inner_x.saturating_add(third.saturating_mul(2));
    let anime4k_chip_rect = Rect {
        x: a4k_x,
        y: header_bar_row,
        width: inner_x.saturating_add(inner_w).saturating_sub(a4k_x),
        height: 1,
    };
    let net_row = header_rect.y.saturating_add(3);
    let network_chip_rect = Rect {
        x: inner_x,
        y: net_row,
        width: 24.min(inner_w),
        height: 1,
    };
    let pip_x = inner_x.saturating_add(25);
    let pip_chip_rect = Rect {
        x: pip_x,
        y: net_row,
        width: 10.min(inner_x.saturating_add(inner_w).saturating_sub(pip_x)),
        height: 1,
    };
    let corner_x = pip_x.saturating_add(11);
    let corner_chip_rect = Rect {
        x: corner_x,
        y: net_row,
        width: 9.min(inner_x.saturating_add(inner_w).saturating_sub(corner_x)),
        height: 1,
    };
    let autofs_x = corner_x.saturating_add(10);
    let autofs_chip_rect = Rect {
        x: autofs_x,
        y: net_row,
        width: 13.min(inner_x.saturating_add(inner_w).saturating_sub(autofs_x)),
        height: 1,
    };
    let hud_x = autofs_x.saturating_add(14);
    let hud_chip_rect = Rect {
        x: hud_x,
        y: net_row,
        width: 8.min(inner_x.saturating_add(inner_w).saturating_sub(hud_x)),
        height: 1,
    };

    let f_inner_h = footer_rect.height.min(3);
    let launch_w = 18.min(footer_rect.width);
    let back_w = 16.min(footer_rect.width);
    let launch_btn_rect = Rect {
        x: footer_rect.x,
        y: footer_rect.y,
        width: launch_w,
        height: f_inner_h,
    };
    let back_btn_rect = Rect {
        x: footer_rect.right().saturating_sub(back_w),
        y: footer_rect.y,
        width: back_w,
        height: f_inner_h,
    };

    PlaybackOptionsLayout {
        modal_rect,
        header_rect,
        header_bar_row,
        player_chip_rect,
        audio_chip_rect,
        anime4k_chip_rect,
        network_chip_rect,
        pip_chip_rect,
        corner_chip_rect,
        autofs_chip_rect,
        hud_chip_rect,
        player_rect: body_cols[0],
        provider_rect: body_cols[1],
        quality_rect: body_cols[2],
        subtitle_rect: body_cols[3],
        footer_rect,
        launch_btn_rect,
        back_btn_rect,
    }
}

fn clamp_label(text: &str, max_chars: usize) -> String {
    crate::ui::bidi::truncate_to_width(text, max_chars)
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

/// Render the playback options overlay on top of the detail screen.
pub fn render_overlay(frame: &mut Frame, state: &AppState) {
    let layout = compute_layout_for(frame.area(), state.modal_proportion, state.is_sprout_mode());
    frame.render_widget(Clear, layout.modal_rect);
    let theme = state.theme();

    let audio_label = if state.pending_dub {
        "Dub"
    } else {
        "Sub"
    };

    let (header_icon, title_suffix) = match state.playback_options_purpose {
        crate::state::PlaybackOptionsPurpose::LaunchNow => ("  ", String::new()),
        crate::state::PlaybackOptionsPurpose::EnqueueSingle => (" ◈ ADD TO QUEUE: ", String::new()),
        crate::state::PlaybackOptionsPurpose::EditQueueItem { .. } => (" ◈ EDIT QUEUE ENTRY: ", String::new()),
    };

    let title_budget = (layout.header_rect.width as usize).saturating_sub(36).max(10);
    let title_line = state
        .selected_anime
        .as_ref()
        .map(|a| {
            let ep = state.selected_episode.unwrap_or(1);
            let raw = format!("{} • Ep {}{}", a.short_title(), ep, title_suffix);
            clamp_label(&raw, title_budget)
        })
        .unwrap_or_else(|| "Choose options before launch".to_string());

    let (dub_badge_text, dub_badge_style) = match state.dub_available {
        Some(true) => (" [Sub + Dub] ", Style::default().fg(Color::Rgb(100, 255, 120)).add_modifier(Modifier::BOLD)),
        Some(false) => (" [Sub only] ", Style::default().fg(Color::Rgb(255, 160, 80)).add_modifier(Modifier::BOLD)),
        None => ("", Style::default()),
    };

    let season_year = state.selected_anime.as_ref().and_then(|a| a.season_year);
    let era = crate::services::shaders::AnimeEra::from_year(season_year);
    let era_text = match season_year {
        Some(y) => format!(" [{} • {}] ", era.short_badge(), y),
        None => format!(" [{}] ", era.short_badge()),
    };
    let era_style = match era {
        crate::services::shaders::AnimeEra::RetroCel => Style::default().fg(Color::Rgb(255, 190, 90)).add_modifier(Modifier::BOLD),
        crate::services::shaders::AnimeEra::ModernDigital => Style::default().fg(Color::Rgb(90, 210, 255)).add_modifier(Modifier::BOLD),
    };

    let player_badge = if state.selected_player() == crate::config::Player::AutoBest {
        let eff = if state.has_mpv {
            "mpv"
        } else if cfg!(windows) && state.has_mpvnet {
            "mpv.net"
        } else if cfg!(target_os = "linux") && state.has_celluloid {
            "Celluloid"
        } else {
            "mpv"
        };
        format!(" Auto-Best ({eff}) ")
    } else {
        format!(" {} ", state.selected_player().label())
    };
    let header = Paragraph::new(vec![
        Line::from(vec![
            Span::styled(
                header_icon,
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                title_line,
                Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(dub_badge_text, dub_badge_style),
            Span::styled(era_text, era_style),
        ]),
        Line::from(vec![
            Span::styled(" Player: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("[{}]", player_badge.trim()),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled("([p] toggle)", Style::default().fg(theme.text_dim)),
            Span::raw("   "),
            Span::styled("Audio: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("[{}]", audio_label),
                Style::default()
                    .fg(if state.pending_dub { theme.secondary } else { Color::White })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                if state.dub_available == Some(false) {
                    "([a] Sub only)"
                } else {
                    "([a] toggle)"
                },
                Style::default().fg(if state.dub_available == Some(false) { Color::Rgb(220, 120, 80) } else { theme.text_dim }),
            ),
            Span::raw("   "),
            Span::styled("Anime4K: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("[{}]", state.anime4k_mode.as_str()),
                Style::default()
                    .fg(match state.anime4k_mode {
                        crate::config::Anime4KMode::Off => theme.text_dim,
                        crate::config::Anime4KMode::Balanced => theme.secondary,
                        crate::config::Anime4KMode::Ultra => theme.primary,
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled("([u])", Style::default().fg(theme.text_dim)),
            Span::raw("   "),
            Span::styled("Delay: ", Style::default().fg(theme.text_dim)),
            {
                let extreme_delay = state.subtitle_delay_ms.abs() > 15_000;
                let text = if state.subtitle_delay_ms == 0 {
                    "[0ms]".to_string()
                } else if extreme_delay {
                    format!("[{:+}ms [0]]", state.subtitle_delay_ms)
                } else {
                    format!("[{:+}ms]", state.subtitle_delay_ms)
                };
                let fg = if state.subtitle_delay_ms == 0 {
                    theme.text_dim
                } else if extreme_delay {
                    Color::Rgb(248, 189, 56)
                } else {
                    theme.accent
                };
                Span::styled(text, Style::default().fg(fg).add_modifier(Modifier::BOLD))
            },
        ]),
        {
            let net_fg = match state.network_mode {
                crate::config::NetworkMode::Normal => theme.primary,
                crate::config::NetworkMode::CongestedWifi => Color::Rgb(245, 185, 66),
                crate::config::NetworkMode::UltraSaver => Color::Rgb(80, 220, 145),
            };
            let cap_desc = match state.network_mode {
                crate::config::NetworkMode::Normal => "Uncapped · 45s buf · Auto-ABR",
                crate::config::NetworkMode::CongestedWifi => "<=720p30 · 120s Disk · Compact Thumbs",
                crate::config::NetworkMode::UltraSaver => "<=480p30 · 180s Disk · Low Bandwidth",
            };
            let pip_on = state.live_playback.pip_mode || state.auto_pip;
            let pip_pill = if pip_on { "[PiP:ON]" } else { "[PiP:OFF]" };
            let autofs_pill = if state.auto_fullscreen { "[AutoFS:ON]" } else { "[AutoFS:OFF]" };
            let mut row3 = vec![
                Span::styled(" Network: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("[{}]", state.network_mode.short_tag()),
                    Style::default().fg(net_fg).add_modifier(Modifier::BOLD),
                ),
                Span::styled(" [n] ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!(" {pip_pill} "),
                    Style::default()
                        .fg(if pip_on { theme.primary } else { theme.text_dim })
                        .add_modifier(if pip_on { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(
                    " [Corner] ",
                    Style::default().fg(if pip_on { theme.accent } else { theme.text_dim }),
                ),
                Span::styled(
                    format!(" {autofs_pill} "),
                    Style::default()
                        .fg(if state.auto_fullscreen { theme.secondary } else { theme.text_dim })
                        .add_modifier(if state.auto_fullscreen { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(" [i HUD] ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            ];
            if state.live_playback.started_at.is_some() {
                row3.push(Span::styled(" · ", Style::default().fg(theme.divider)));
                row3.push(Span::styled(
                    state.live_playback.compact_status_text(),
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                ));
            } else {
                row3.push(Span::styled(" · ", Style::default().fg(theme.divider)));
                row3.push(Span::styled(cap_desc, Style::default().fg(theme.text_dim)));
            }
            Line::from(row3)
        },
    ])
    .block(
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

    // ── Col 0: Media Player Selection ────────────────────────────────────
    let pl_focused = state.playback_focus_column == 0;
    let pl_border_style = if pl_focused {
        Style::default().fg(theme.border_focus)
    } else {
        Style::default().fg(theme.border_idle)
    };

    let pl_block = Block::default()
        .title(Span::styled(
            if pl_focused { " 󰐊 Player (Active) " } else { " 󰐊 Player " },
            Style::default()
                .fg(if pl_focused { theme.border_focus } else { theme.text_dim })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(pl_border_style);

    let pl_inner = pl_block.inner(layout.player_rect);
    frame.render_widget(pl_block, layout.player_rect);

    let pl_budget = (pl_inner.width as usize).saturating_sub(7).max(4);
    let pl_items: Vec<ListItem> = state
        .playback_players
        .iter()
        .enumerate()
        .map(|(i, player)| {
            let is_selected = i == state.playback_player_cursor;
            let radio = if is_selected { " [●] " } else { " [○] " };
            let (name, is_avail) = match player {
                crate::config::Player::AutoBest => ("Auto-Best (libmpv)", state.has_any_player()),
                crate::config::Player::Mpv => ("mpv (100%)", state.has_mpv),
                crate::config::Player::MpvNet => {
                    if cfg!(windows) {
                        ("mpv.net (Win 99%)", state.has_mpvnet)
                    } else {
                        ("mpv.net (Win)", false)
                    }
                }
                crate::config::Player::Celluloid => {
                    if cfg!(target_os = "linux") {
                        ("Celluloid (GTK 95%)", state.has_celluloid)
                    } else {
                        ("Celluloid (Linux)", false)
                    }
                }
            };

            let style = if !is_avail {
                Style::default().fg(Color::Rgb(110, 110, 125))
            } else if is_selected {
                Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(170, 170, 185))
            };

            let radio_style = if is_selected {
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };

            ListItem::new(Line::from(vec![
                Span::styled(radio, radio_style),
                Span::styled(clamp_label(name, pl_budget), style),
            ]))
        })
        .collect();

    let mut pl_state = ListState::default().with_selected(Some(state.playback_player_cursor));
    frame.render_stateful_widget(List::new(pl_items), pl_inner, &mut pl_state);

    // ── Col 1: Streaming Provider Selection ──────────────────────────────
    let p_focused = state.playback_focus_column == 1;
    let p_border_style = if p_focused {
        Style::default().fg(theme.border_focus)
    } else {
        Style::default().fg(theme.border_idle)
    };
    let spinner_idx = state
        .stream_load_started_at
        .map(|t| (t.elapsed().as_millis() / 120) as usize)
        .unwrap_or(0);

    let p_pct = state.provider_load_pct.min(100);
    let p_empty_done = p_pct >= 100 && state.playback_providers.is_empty();
    let p_title = if layout.provider_rect.width >= 30 {
        if p_focused { " 󰢹 Provider (Active) " } else { " 󰢹 Provider " }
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
                .fg(if p_focused { theme.border_focus } else { theme.text_dim })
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

    let p_budget = (p_list_area.width as usize).saturating_sub(7).max(4);
    let p_items: Vec<ListItem> = if (state.is_loading_subs || p_pct < 100) && state.playback_providers.is_empty() {
        let probe_msg = if state.provider_retrying_dual_stack {
            "Retrying dual-stack…"
        } else {
            "Probing sources…"
        };
        vec![ListItem::new(Line::from(vec![
            Span::styled(" ⟳ ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(clamp_label(probe_msg, p_budget), Style::default().fg(theme.text_dim)),
        ]))]
    } else if state.playback_providers.is_empty() {
        vec![
            ListItem::new(Line::from(vec![
                Span::styled(" ✗ ", Style::default().fg(Color::Rgb(255, 110, 110)).add_modifier(Modifier::BOLD)),
                Span::styled(clamp_label("No source for Ep", p_budget), Style::default().fg(Color::Rgb(255, 130, 130))),
            ])),
            ListItem::new(Line::from(vec![
                Span::styled(" ↻ ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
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
                let radio = if is_selected { " [●] " } else { " [○] " };
                let is_unsupported_dub = state.pending_dub && !provider.supports_dub;
                let style = if is_unsupported_dub {
                    Style::default().fg(Color::Rgb(90, 90, 105))
                } else if is_selected {
                    Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Rgb(160, 160, 175))
                };
                let radio_style = if is_selected {
                    Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                };
                if is_unsupported_dub {
                    ListItem::new(Line::from(vec![
                        Span::styled(radio, radio_style),
                        Span::styled(clamp_label(&format!("{} (No Dub)", provider.name), p_budget), style),
                    ]))
                } else {
                    let (tag_str, tag_color) = match provider.embedded_sub {
                        crate::api::subtitles::EmbeddedSubtitleKind::None => {
                            let r = provider.verified_res.as_deref().unwrap_or("✓");
                            (format!("[CLN {r}]"), Color::Rgb(80, 220, 145))
                        }
                        crate::api::subtitles::EmbeddedSubtitleKind::HardsubEn => {
                            let r = provider.verified_res.as_deref().unwrap_or("SD");
                            (format!("[EN {r}]"), Color::Rgb(248, 189, 56))
                        }
                        crate::api::subtitles::EmbeddedSubtitleKind::SoftMuxed => {
                            let r = provider.verified_res.as_deref().unwrap_or("✓");
                            (format!("[MUX {r}]"), Color::Rgb(110, 210, 255))
                        }
                    };
                    let tag_len = tag_str.chars().count();
                    let name_budget = p_budget.saturating_sub(tag_len + 1).max(3);
                    let tag_style = Style::default().fg(tag_color).add_modifier(Modifier::BOLD);
                    let name_style = if !is_selected && provider.embedded_sub.has_baked_english() {
                        Style::default().fg(Color::Rgb(245, 190, 95))
                    } else {
                        style
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(radio, radio_style),
                        Span::styled(tag_str, tag_style),
                        Span::raw(" "),
                        Span::styled(clamp_label(&provider.name, name_budget), name_style),
                    ]))
                }
            })
            .collect()
    };

    let mut p_state = ListState::default().with_selected(Some(
        state.playback_provider_cursor.min(p_items.len().saturating_sub(1)),
    ));
    frame.render_stateful_widget(List::new(p_items), p_list_area, &mut p_state);
    if let Some(bar_rect) = p_bar_area {
        let p_detail = if state.provider_retrying_dual_stack {
            format!("retry {}/{}", state.provider_load_done, state.provider_load_total.max(1))
        } else {
            format!("{}/{}", state.provider_load_done, state.provider_load_total.max(1))
        };
        let bar_line = render_inline_progress_bar(p_pct, &p_detail, bar_rect.width, &theme);
        frame.render_widget(Paragraph::new(bar_line), bar_rect);
    }

    // ── Col 2: Quality Selection ──────────────────────────────────────────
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
    let q_title = if q_focused {
        format!(" 󰗃 Quality{q_cap_tag} (Active) ")
    } else {
        format!(" 󰗃 Quality{q_cap_tag} ")
    };

    let q_block = Block::default()
        .title(Span::styled(
            q_title,
            Style::default()
                .fg(if q_focused { theme.border_focus } else { theme.text_dim })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(q_border_style);

    let q_inner = q_block.inner(layout.quality_rect);
    frame.render_widget(q_block, layout.quality_rect);

    let q_budget = (q_inner.width as usize).saturating_sub(7).max(4);
    let (q_items, q_sel): (Vec<ListItem>, usize) = if state.is_loading_subs && state.playback_qualities.is_empty() {
        (
            vec![
                ListItem::new(Line::from(vec![
                    Span::styled(" [·] ", Style::default().fg(theme.primary)),
                    Span::styled(clamp_label("Detecting resolutions...", q_budget), Style::default().fg(theme.text_dim)),
                ])),
                ListItem::new(Line::from(vec![
                    Span::styled("     ", Style::default()),
                    Span::styled(clamp_label("Verifying codecs...", q_budget), Style::default().fg(theme.text_dim)),
                ])),
            ],
            0,
        )
    } else if state.playback_qualities.is_empty() {
        (
            vec![ListItem::new(Line::from(vec![
                Span::styled(" [●] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled(clamp_label("Default Stream", q_budget), Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
            ]))],
            0,
        )
    } else {
        let items: Vec<ListItem> = state
            .playback_qualities
            .iter()
            .enumerate()
            .map(|(i, quality)| {
                let is_selected = i == state.playback_quality_cursor;
                let radio = if is_selected { " [●] " } else { " [○] " };
                let style = if is_selected {
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Rgb(160, 160, 175))
                };
                let radio_style = if is_selected {
                    Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                };
                ListItem::new(Line::from(vec![
                    Span::styled(radio, radio_style),
                    Span::styled(clamp_label(&quality.display_with_bitrate(), q_budget), style),
                ]))
            })
            .collect();
        let sel = state.playback_quality_cursor.min(items.len().saturating_sub(1));
        (items, sel)
    };

    let mut q_state = ListState::default().with_selected(Some(q_sel));
    frame.render_stateful_widget(List::new(q_items), q_inner, &mut q_state);

    // ── Col 3: Subtitle Language Selection ───────────────────────────────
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
        && layout.subtitle_rect.width >= 38
    {
        Some(lang_count)
    } else {
        None
    };
    let sub_title = if layout.subtitle_rect.width >= 36 {
        if sub_focused { " 󰨖 Subtitles (Active) " } else { " 󰨖 Available Subtitles " }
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
                .fg(if sub_focused { theme.border_focus } else { theme.text_dim })
                .add_modifier(Modifier::BOLD),
        )))
        .title_top(sub_badge)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(sub_border_style);

    let sub_inner = sub_block.inner(layout.subtitle_rect);
    frame.render_widget(sub_block, layout.subtitle_rect);

    let (sub_list_area, sub_bar_area) = if !active_prov_hardsub && sub_pct < 100 && sub_inner.height >= 2 {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(sub_inner);
        (split[0], Some(split[1]))
    } else {
        (sub_inner, None)
    };

    let sub_budget = (sub_list_area.width as usize).saturating_sub(7).max(4);
    let (sub_items, sub_sel): (Vec<ListItem>, usize) = if active_prov_hardsub {
        (
            vec![ListItem::new(Line::from(vec![
                Span::styled(" [●] ", Style::default().fg(Color::Rgb(248, 189, 56)).add_modifier(Modifier::BOLD)),
                Span::styled(
                    clamp_label("Embedded EN (Hardsub only)", sub_budget),
                    Style::default().fg(Color::Rgb(248, 189, 56)).add_modifier(Modifier::BOLD),
                ),
            ]))],
            0,
        )
    } else if state.is_loading_subs && state.playback_sub_languages.len() <= 2 {
        (
            vec![
                ListItem::new(Line::from(vec![
                    Span::styled(" [·] ", Style::default().fg(theme.primary)),
                    Span::styled(clamp_label("No subtitles", sub_budget), Style::default().fg(theme.text_dim)),
                ])),
                ListItem::new(Line::from(vec![
                    Span::styled("     ", Style::default()),
                    Span::styled(clamp_label("Detecting subtitle tracks...", sub_budget), Style::default().fg(theme.text_dim)),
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
                let radio = if is_selected { " [●] " } else { " [○] " };
                let style = if is_selected {
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Rgb(170, 170, 185))
                };
                let radio_style = if is_selected {
                    Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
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

    // ── Footer: Width-Budgeted Pure Ink Keymap Bar (zero mid-token slicing!) ──
    let enter_label = match state.playback_options_purpose {
        crate::state::PlaybackOptionsPurpose::LaunchNow => "Launch",
        crate::state::PlaybackOptionsPurpose::EnqueueSingle => "Save Queue",
        crate::state::PlaybackOptionsPurpose::EditQueueItem { .. } => "Apply",
    };
    let mut chips: Vec<(&str, &str, Color, u8)> = vec![
        ("[Enter]", enter_label, Color::White, 0),
    ];
    if state.playback_options_purpose == crate::state::PlaybackOptionsPurpose::LaunchNow {
        chips.push(("[e]", "Enqueue", theme.accent, 2));
    }
    let retry_prio: u8 = if state.playback_providers.is_empty() && !state.is_loading_subs {
        0
    } else {
        3
    };
    chips.extend([
        ("[Tab/h/l]", "Col", theme.primary, 1),
        ("[j/k]", "Pick", theme.primary, 1),
        ("[r]", "Retry", theme.accent, retry_prio),
        ("[p]", "Player", theme.primary, 2),
        ("[a]", "Audio", theme.primary, 1),
        ("[n/N]", "Net", theme.primary, 3),
        ("[w/W]", "PiP", theme.accent, 4),
        ("[f]", "FS", theme.secondary, 4),
        ("[i/I]", "HUD", theme.primary, 5),
        ("[/]", "Delay", theme.primary, 5),
        ("[c]", "Upload Sub", theme.accent, 2),
        ("[Esc/q]", "Back", theme.text_dim, 0),
    ]);

    let footer_inner_w = layout.footer_rect.width.saturating_sub(4) as usize;
    let chip_w = |(k, l, _, _): &(&str, &str, Color, u8)| -> usize {
        crate::ui::bidi::display_width(k) + 1 + crate::ui::bidi::display_width(l)
    };
    // Select complete chips by priority until width budget is full, then emit in original visual order
    let mut order: Vec<usize> = (0..chips.len()).collect();
    order.sort_by_key(|&idx| (chips[idx].3, idx));
    let mut keep = vec![false; chips.len()];
    let mut used = 0usize;
    let mut kept_count = 0usize;
    for idx in order {
        let sep = if kept_count == 0 { 0 } else { 2 };
        let w = chip_w(&chips[idx]);
        if used + sep + w <= footer_inner_w {
            keep[idx] = true;
            used += sep + w;
            kept_count += 1;
        }
    }

    let mut footer_spans: Vec<Span<'static>> = vec![Span::raw(" ")];
    let mut first = true;
    for (idx, (key, lbl, color, _)) in chips.into_iter().enumerate() {
        if !keep[idx] {
            continue;
        }
        if !first {
            footer_spans.push(Span::raw("  "));
        }
        first = false;
        footer_spans.push(Span::styled(
            key.to_string(),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
        footer_spans.push(Span::styled(
            format!(" {lbl}"),
            Style::default().fg(theme.text_dim),
        ));
    }
    let footer = Paragraph::new(Line::from(footer_spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border_focus)),
    );
    frame.render_widget(footer, layout.footer_rect);

    if state.custom_sub_import.open
        && state.custom_sub_import.target == crate::state::CustomSubImportTarget::PlayOptions
    {
        crate::ui::download::render_custom_sub_import_modal(frame, frame.area(), state);
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_play_options_modal_geometry_identical_between_loading_and_loaded() {
        for &(w, h) in &[(84u16, 28u16), (90, 28), (120, 36)] {
            let area = Rect::new(0, 0, w, h);
            let layout_loading = compute_layout(area);
            let layout_loaded = compute_layout(area);
            assert_eq!(layout_loading, layout_loaded);

            // Ensure loading state renders without overlapping or shifting box geometry.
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
            loaded_state.playback_providers = vec![crate::api::subtitles::ProviderOption {
                id: "hd1".into(),
                name: "HD-1 Very Long Stream Provider Label Name".into(),
                server_label: "HD-1".into(),
                supports_sub: true,
                supports_dub: true,
                is_verified: true,
                verified_res: Some("1080p".into()),
                master_url: None,
                qualities: vec![],
                subtitles: vec![],
                referer: None,
                needs_hls_proxy: false,
                embedded_sub: crate::api::subtitles::EmbeddedSubtitleKind::None,
            }];
            loaded_state.playback_qualities = vec![
                crate::api::subtitles::QualityOption::simple("1080p", ""),
                crate::api::subtitles::QualityOption::simple("720p", ""),
            ];
            loaded_state.playback_sub_languages = vec![
                crate::api::subtitles::SubtitleOption::none_option(),
                crate::api::subtitles::SubtitleOption {
                    name: "English (US) [Official]".into(),
                    code: "eng".into(),
                    url: "https://example.com/en.vtt".into(),
                    stream_label: "Primary".into(),
                    source: crate::api::subtitles::SubtitleSource::StreamNative,
                    mirror_urls: Vec::new(),
                    provider_tag: None,
                },
                crate::api::subtitles::SubtitleOption {
                    name: "Arabic [Auto-Synced]".into(),
                    code: "ara".into(),
                    url: "https://example.com/ar.vtt".into(),
                    stream_label: "Auto-Synced".into(),
                    source: crate::api::subtitles::SubtitleSource::ImdbExact,
                    mirror_urls: Vec::new(),
                    provider_tag: None,
                },
            ];

            let mut term_loading = Terminal::new(TestBackend::new(w, h)).unwrap();
            term_loading
                .draw(|f| render_overlay(f, &loading_state))
                .unwrap();

            let mut term_loaded = Terminal::new(TestBackend::new(w, h)).unwrap();
            term_loaded
                .draw(|f| render_overlay(f, &loaded_state))
                .unwrap();

            // Verify header top border and column border x-positions match identically.
            let buf_loading = term_loading.backend().buffer();
            let buf_loaded = term_loaded.backend().buffer();
            let body_top_y = layout_loading.provider_rect.y;
            for rect in [
                layout_loading.player_rect,
                layout_loading.provider_rect,
                layout_loading.quality_rect,
                layout_loading.subtitle_rect,
            ] {
                assert_eq!(rect.y, body_top_y);
                assert_eq!(
                    buf_loading.cell((rect.x, rect.y)).unwrap().symbol(),
                    buf_loaded.cell((rect.x, rect.y)).unwrap().symbol()
                );
                assert_eq!(
                    buf_loading.cell((rect.right() - 1, rect.bottom() - 1)).unwrap().symbol(),
                    buf_loaded.cell((rect.right() - 1, rect.bottom() - 1)).unwrap().symbol()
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
        let layout = compute_layout(area);
        assert_eq!(layout.network_chip_rect.height, 1);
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
    fn test_play_options_footer_never_slices_tokens() {
        let mut state = AppState::new();
        state.selected_episode = Some(1);
        state.open_playback_options("Reincarnated as a Sword".to_string(), 0, false, crate::config::Player::Mpv);
        state.is_loading_subs = false;

        for w in [96u16, 114, 132, 160] {
            let mut term = Terminal::new(TestBackend::new(w, 34)).unwrap();
            term.draw(|f| render_overlay(f, &state)).unwrap();
            let buf = term.backend().buffer();
            let layout = compute_layout(Rect::new(0, 0, w, 34));
            let fy = layout.footer_rect.y + 1;
            let mut footer_text = String::new();
            for x in layout.footer_rect.x..layout.footer_rect.right() {
                footer_text.push_str(buf[(x, fy)].symbol());
            }
            assert!(footer_text.contains("[Enter]"), "missing [Enter] at w={w}: {footer_text}");
            assert!(footer_text.contains("[Esc/q]"), "missing [Esc/q] at w={w}: {footer_text}");
            if footer_text.contains("[i/I") {
                assert!(footer_text.contains("[i/I] HUD"), "sliced [i/I token at w={w}: {footer_text}");
            }
        }
    }

    #[test]
    fn test_play_options_progress_badges_and_bottom_bars_transition_to_100_pct() {
        let mut state = AppState::new();
        state.selected_episode = Some(1);
        state.open_playback_options("Monster".to_string(), 0, false, crate::config::Player::Mpv);
        state.apply_stream_load_progress(crate::api::subtitles::StreamLoadProgress {
            provider_done: 3,
            provider_total: 6,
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
        assert!(mid_text.contains("3/6"), "provider 3/6 bar detail missing: {mid_text}");
        assert!(mid_text.contains("79%"), "subtitle 79% badge missing: {mid_text}");
        assert!(mid_text.contains("7/12 subs"), "subtitle 7/12 bar detail missing: {mid_text}");

        // Now complete loading -> both badges lock to ✓ 100% and bottom progress bars disappear.
        state.is_loading_subs = false;
        state.playback_providers = vec![crate::api::subtitles::ProviderOption {
            id: "zoko".into(),
            name: "ZokoAnime".into(),
            server_label: "Zoko".into(),
            supports_sub: true,
            supports_dub: false,
            is_verified: true,
            verified_res: Some("1080p".into()),
            master_url: Some("https://example.com/master.m3u8".into()),
            qualities: vec![],
            subtitles: vec![],
            referer: None,
            needs_hls_proxy: false,
            embedded_sub: crate::api::subtitles::EmbeddedSubtitleKind::None,
        }];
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
        assert!(!done_text.contains("3/6"), "provider bottom bar should collapse at 100%");
        assert!(!done_text.contains("7/12 subs"), "subtitle bottom bar should collapse at 100%");
    }

    #[test]
    fn test_play_options_hardsub_and_empty_provider_badges() {
        let mut state = AppState::new();
        state.selected_episode = Some(1);
        state.open_playback_options("Monster".to_string(), 0, false, crate::config::Player::Mpv);
        // Hardsub provider selected while subtitles are still scanning -> subtitle pane immediately ✓ 100%
        state.playback_providers = vec![crate::api::subtitles::ProviderOption {
            id: "animeheaven".into(),
            name: "AnimeHeaven".into(),
            server_label: "AH".into(),
            supports_sub: true,
            supports_dub: false,
            is_verified: true,
            verified_res: Some("1080p".into()),
            master_url: Some("https://example.com/v.mp4".into()),
            qualities: vec![],
            subtitles: vec![],
            referer: None,
            needs_hls_proxy: false,
            embedded_sub: crate::api::subtitles::EmbeddedSubtitleKind::HardsubEn,
        }];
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
