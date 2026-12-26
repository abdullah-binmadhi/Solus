//! Dual-Mode Transparent Proxy & Tunnel Modal (`Screen::ProxyModal`):
//! - Quick Tab (Casual / Sprout): One-Click Auto-Detect & Connect, Proxy Address, Scope, Remote DNS, Presets
//! - Manual Tab (Pro / Savage): Full structured Protocol, Host, Port, masked Auth, Scope, Stream Override,
//!   yt-dlp Route, no_proxy Bypass, Bridge Port, Timeout, and System Env controls

use crate::config::{Config, PROXY_PRESETS};
use crate::state::{AppState, ProxyHealthStatus, ProxyHit, ProxyModalTab};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
    Frame,
};

pub fn modal_rect(area: Rect) -> Rect {
    let w = area.width.clamp(56, 86).min(area.width.saturating_sub(4));
    let h = area.height.clamp(20, 26).min(area.height.saturating_sub(2));
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

pub fn render(frame: &mut Frame, state: &mut AppState, cfg: &Config) {
    state.proxy_modal.hitboxes.clear();
    let theme = state.theme();
    let area = modal_rect(frame.area());
    frame.render_widget(Clear, area);

    let tab = state.proxy_modal.tab;
    let prefix = " ◈ PROXY & TUNNEL   ";
    let (quick_lbl, gap_lbl, manual_lbl) = match tab {
        ProxyModalTab::Quick => ("[ Quick ]", "  ", "Manual"),
        ProxyModalTab::Manual => (" Quick ", "  ", "[ Manual ]"),
    };
    let tab_title = format!("{prefix}{quick_lbl}{gap_lbl}{manual_lbl} ");

    let title_x = area.x.saturating_add(1);
    let quick_x = title_x.saturating_add(crate::ui::bidi::display_width(prefix) as u16);
    let quick_w = crate::ui::bidi::display_width(quick_lbl) as u16;
    let manual_x = quick_x
        .saturating_add(quick_w)
        .saturating_add(crate::ui::bidi::display_width(gap_lbl) as u16);
    let manual_w = crate::ui::bidi::display_width(manual_lbl) as u16;
    if manual_x.saturating_add(manual_w) < area.right() {
        state
            .proxy_modal
            .hitboxes
            .push((Rect::new(quick_x, area.y, quick_w, 1), ProxyHit::Tab(ProxyModalTab::Quick)));
        state
            .proxy_modal
            .hitboxes
            .push((Rect::new(manual_x, area.y, manual_w, 1), ProxyHit::Tab(ProxyModalTab::Manual)));
    }

    let outer = Block::default()
        .title(Span::styled(
            tab_title,
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.secondary));

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 32 || inner.height < 12 {
        if inner.width >= 10 && inner.height >= 1 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "Window too small — resize or press [Esc] to close.",
                    Style::default().fg(theme.text_dim),
                )))
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true }),
                inner,
            );
        }
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(2), // Live status & bridge banner
            Constraint::Min(10),   // Quick or Manual body
            Constraint::Length(2), // Footer keybinds
        ])
        .split(inner);

    let pm = &state.proxy_modal;
    let pcfg = &cfg.proxy;

    let (status_dot, status_color, status_text) = if pm.is_detecting {
        (
            "●",
            theme.accent,
            "Scanning OS env & local ports (Clash, V2Ray, Sing-box, Hiddify, Tor, SSH)..."
                .to_string(),
        )
    } else if pm.is_testing {
        (
            "●",
            theme.accent,
            "Testing AniList & upstream reachability through proxy...".to_string(),
        )
    } else if !pcfg.enabled {
        ("○", theme.text_dim, "Direct Connection (Proxy OFF)".to_string())
    } else {
        match &pm.health {
            ProxyHealthStatus::Connected { latency_ms, detail } => (
                "●",
                Color::Rgb(52, 211, 153),
                format!(
                    "Connected · {} · {}ms · {}",
                    pcfg.protocol().label(),
                    latency_ms,
                    detail
                ),
            ),
            ProxyHealthStatus::Error(err) => (
                "●",
                Color::Rgb(248, 113, 113),
                format!("Error · {err}"),
            ),
            ProxyHealthStatus::Idle => {
                let target = if !pcfg.redacted_display_url().is_empty() {
                    pcfg.redacted_display_url()
                } else if pcfg.follow_system_env {
                    "System / Env Proxy".to_string()
                } else {
                    "(no address set)".to_string()
                };
                (
                    "●",
                    theme.accent,
                    format!(
                        "Active (untested) · {} · {} · press [t] to test",
                        pcfg.scope.label(),
                        target
                    ),
                )
            }
        }
    };

    let bridge_line = if pcfg.enabled && pcfg.scope.includes_mpv() {
        if let Some(ref baddr) = pm.bridge_addr {
            format!("Streams: hls_proxy -> proxy · mpv SOCKS5 bridge on {baddr}")
        } else if pcfg.parsed_mpv().map(|p| p.protocol.is_socks5()).unwrap_or(false) {
            "Streams: hls_proxy -> SOCKS5 · starting local mpv bridge...".to_string()
        } else if pcfg.effective_mpv_proxy_url().is_some() {
            "Streams: hls_proxy & mpv routed via HTTP proxy".to_string()
        } else {
            "Streams: No proxy address configured".to_string()
        }
    } else if pcfg.enabled {
        "Streams: Direct (Scope set to App Only · LAN Cast & Remote stay direct)".to_string()
    } else {
        "Streams: Direct · Press [a] for 1-click auto-setup".to_string()
    };

    let status_lines = vec![
        Line::from(vec![
            Span::styled(" Status: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{status_dot} "),
                Style::default().fg(status_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                status_text,
                Style::default().fg(status_color).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("         ", Style::default().fg(theme.text_dim)),
            Span::styled(bridge_line, Style::default().fg(theme.text_dim)),
        ]),
    ];
    frame.render_widget(Paragraph::new(status_lines), chunks[0]);

    let editing = state.proxy_modal.editing;
    match tab {
        ProxyModalTab::Quick => render_quick_body(frame, chunks[1], state, cfg),
        ProxyModalTab::Manual => render_manual_body(frame, chunks[1], state, cfg),
    }

    let footer_spans = if editing {
        vec![
            Span::styled(" [Enter] Save ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled("· ", Style::default().fg(theme.divider)),
            Span::styled("[Esc] Cancel Edit ", Style::default().fg(theme.text_dim)),
            Span::styled("· ", Style::default().fg(theme.divider)),
            Span::styled("[Ctrl+U] Clear ", Style::default().fg(theme.text_dim)),
        ]
    } else {
        match tab {
            ProxyModalTab::Quick => vec![
                Span::styled(" [a] Auto-Setup ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Enter] Toggle/Edit ", Style::default().fg(theme.accent)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[p] Preset ", Style::default().fg(theme.secondary)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[t] Test ", Style::default().fg(theme.accent)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Tab] Manual (Pro) ", Style::default().fg(theme.text)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Esc] Close ", Style::default().fg(theme.text_dim)),
            ],
            ProxyModalTab::Manual => vec![
                Span::styled(" [Enter] Edit/Cycle ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[a] Auto-Detect ", Style::default().fg(theme.primary)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[t] Test ", Style::default().fg(theme.accent)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[r] Reset ", Style::default().fg(theme.text_dim)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Tab] Quick ", Style::default().fg(theme.text)),
                Span::styled("· ", Style::default().fg(theme.divider)),
                Span::styled("[Esc] Close ", Style::default().fg(theme.text_dim)),
            ],
        }
    };
    frame.render_widget(
        Paragraph::new(Line::from(footer_spans))
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        chunks[2],
    );
}

fn render_quick_body(frame: &mut Frame, area: Rect, state: &mut AppState, cfg: &Config) {
    let theme = state.theme();
    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4), // Hero Auto-Detect card
            Constraint::Length(1),
            Constraint::Min(5),    // 4 Quick rows
            Constraint::Length(3), // Quick presets strip
        ])
        .split(area);

    state
        .proxy_modal
        .hitboxes
        .push((sections[0], ProxyHit::AutoDetect));

    let editing = state.proxy_modal.editing;
    let quick_cursor = state.proxy_modal.quick_cursor;
    let edit_buf = state.proxy_modal.edit_buf.clone();
    let is_detecting = state.proxy_modal.is_detecting;
    let last_detected_source = state.proxy_modal.last_detected_source.clone();
    let pcfg = &cfg.proxy;

    let hero_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if is_detecting {
            theme.accent
        } else {
            theme.primary
        }));
    let hero_inner = hero_block.inner(sections[0]);
    frame.render_widget(hero_block, sections[0]);

    let hero_lines = vec![
        Line::from(vec![
            Span::styled(
                " [a] ◈ ONE-CLICK AUTO-DETECT & CONNECT ",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            ),
            if let Some(ref src) = last_detected_source {
                Span::styled(format!(" ({src})"), Style::default().fg(theme.text_dim))
            } else {
                Span::raw("")
            },
        ]),
        Line::from(Span::styled(
            "     Scans Clash, V2Ray, Sing-box, Hiddify, Tor, SSH & OS proxy for App + Streams.",
            Style::default().fg(theme.text_dim),
        )),
    ];
    frame.render_widget(Paragraph::new(hero_lines).wrap(Wrap { trim: false }), hero_inner);

    let display_url = if editing && quick_cursor == 2 {
        format!("{edit_buf}▎")
    } else if !pcfg.redacted_display_url().is_empty() {
        let mut s = pcfg.redacted_display_url();
        if !pcfg.username.trim().is_empty() {
            s.push_str("  [auth]");
        }
        s
    } else {
        "(empty — press [a] Auto-Detect or [Enter] to type)".to_string()
    };

    let rows: [(&str, String); 4] = [
        (
            "Enable Proxy",
            if pcfg.enabled { "[ ON ]" } else { "[ OFF ]" }.to_string(),
        ),
        ("Route Scope", format!("[ {} ▾ ]", pcfg.scope.recommended_label())),
        ("Proxy Address", display_url),
        (
            "Remote DNS (Leak Guard)",
            if pcfg.remote_dns { "[ ON ]" } else { "[ OFF ]" }.to_string(),
        ),
    ];

    let mut row_lines = Vec::with_capacity(rows.len());
    for (idx, (label, value)) in rows.iter().enumerate() {
        let sel = idx == quick_cursor;
        let is_edit = sel && editing;
        let marker = if sel { " ▸ " } else { "   " };
        let label_st = if sel {
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let val_st = if is_edit {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else if idx == 0 {
            Style::default()
                .fg(if pcfg.enabled {
                    Color::Rgb(52, 211, 153)
                } else {
                    theme.text_dim
                })
                .add_modifier(Modifier::BOLD)
        } else if sel {
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.secondary)
        };
        row_lines.push(Line::from(vec![
            Span::styled(marker, label_st),
            Span::styled(format!("{label:<25}"), label_st),
            Span::styled(value.clone(), val_st),
        ]));
        if (idx as u16) < sections[2].height {
            state.proxy_modal.hitboxes.push((
                Rect::new(sections[2].x, sections[2].y + idx as u16, sections[2].width, 1),
                ProxyHit::QuickRow(idx),
            ));
        }
    }
    frame.render_widget(Paragraph::new(row_lines), sections[2]);

    // Quick Presets strip
    let mut preset_spans = vec![Span::styled(
        " Presets [p]: ",
        Style::default().fg(theme.text_dim),
    )];
    for (idx, preset) in PROXY_PRESETS.iter().take(5).enumerate() {
        let active = pcfg.url.eq_ignore_ascii_case(preset.url);
        let st = if active {
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        preset_spans.push(Span::styled(format!("[{}] ", preset.short_label), st));
        let _ = idx;
    }
    let preset_block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(theme.divider));
    frame.render_widget(
        Paragraph::new(Line::from(preset_spans))
            .block(preset_block)
            .wrap(Wrap { trim: true }),
        sections[3],
    );
}

fn render_manual_body(frame: &mut Frame, area: Rect, state: &mut AppState, cfg: &Config) {
    let theme = state.theme();
    let editing = state.proxy_modal.editing;
    let manual_cursor = state.proxy_modal.manual_cursor;
    let edit_buf = state.proxy_modal.edit_buf.clone();
    let pcfg = &cfg.proxy;

    let edit_or = |idx: usize, fallback: String| -> String {
        if editing && manual_cursor == idx {
            format!("{edit_buf}▎")
        } else {
            fallback
        }
    };

    let pass_display = if editing && manual_cursor == 5 {
        format!("{}▎", "•".repeat(edit_buf.chars().count()))
    } else if pcfg.password.is_empty() {
        "(none)".to_string()
    } else {
        "••••••••".to_string()
    };

    let rows: [(&str, String); 11] = [
        ("Enable Proxy", if pcfg.enabled { "[ ON ]" } else { "[ OFF ]" }.to_string()),
        ("Protocol", format!("[ {} ▾ ]", pcfg.protocol().label())),
        ("Host", edit_or(2, pcfg.host())),
        ("Port", edit_or(3, pcfg.port().to_string())),
        (
            "Username (Optional)",
            edit_or(
                4,
                if pcfg.username.is_empty() {
                    "(none)".to_string()
                } else {
                    pcfg.username.clone()
                },
            ),
        ),
        ("Password (Optional)", pass_display),
        ("Route Scope", format!("[ {} ▾ ]", pcfg.scope.label())),
        (
            "Stream Proxy Override",
            edit_or(
                7,
                if pcfg.redacted_mpv_display_url().is_empty() {
                    "(inherit primary)".to_string()
                } else {
                    pcfg.redacted_mpv_display_url()
                },
            ),
        ),
        ("yt-dlp Download Route", format!("[ {} ▾ ]", pcfg.ytdlp_route.label())),
        ("Bypass (no_proxy)", edit_or(9, pcfg.no_proxy.clone())),
        (
            "Follow System Env",
            if pcfg.follow_system_env { "[ ON ]" } else { "[ OFF ]" }.to_string(),
        ),
    ];

    let visible_h = area.height as usize;
    let scroll = if manual_cursor >= visible_h {
        manual_cursor + 1 - visible_h
    } else {
        0
    };

    let mut lines = Vec::new();
    for (vis_idx, (idx, (label, val))) in rows.iter().enumerate().skip(scroll).take(visible_h).enumerate() {
        let sel = idx == manual_cursor;
        let is_edit = sel && editing;
        let marker = if sel { " ▸ " } else { "   " };
        let l_st = if sel {
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let v_st = if is_edit {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else if sel {
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.secondary)
        };
        lines.push(Line::from(vec![
            Span::styled(marker, l_st),
            Span::styled(format!("{label:<24}"), l_st),
            Span::styled(val.clone(), v_st),
        ]));
        state.proxy_modal.hitboxes.push((
            Rect::new(area.x, area.y + vis_idx as u16, area.width, 1),
            ProxyHit::ManualRow(idx),
        ));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_proxy_modal_renders_normal_and_small_without_panic() {
        let cfg = Config::default();
        for (w, h) in [(100, 32), (30, 10)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            let mut st = AppState::new();
            terminal.draw(|f| render(f, &mut st, &cfg)).unwrap();
        }
    }
}
