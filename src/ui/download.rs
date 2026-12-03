//! 2-Step Offline Anime Vault Downloader Modal (`Shift+D`):
//! Step 1: Configure Scope (Current / Range / Unwatched), Resolution, Container (MP4/MKV),
//! Audio (Sub/Dub), and Embed Subtitles with full keyboard & mouse support.
//! Step 2: Live Gauge progress bar, speed, and background/cancel controls.

use crate::state::{AppState, DownloadHit, DownloadModalStep};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph, Wrap},
    Frame,
};

const DL_QUALITIES: [&str; 4] = ["Best", "1080p", "720p", "480p"];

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

pub fn render_download_modal(frame: &mut Frame, state: &mut AppState) {
    state.download_hitboxes.clear();
    let area = {
        let mut r = centered_rect(72, 72, frame.area());
        let min_h = 20u16.min(frame.area().height.saturating_sub(2));
        if r.height < min_h {
            let y = frame.area().y + frame.area().height.saturating_sub(min_h) / 2;
            r = Rect::new(r.x, y, r.width, min_h);
        }
        r
    };
    frame.render_widget(Clear, area);

    let theme = state.theme();
    let title = match state.download_modal_step {
        DownloadModalStep::Configure => " ⬇ OFFLINE ANIME DOWNLOADER (STEP 1/2: CONFIGURE) ",
        DownloadModalStep::Progress => " ⬇ DOWNLOADING TO VAULT (STEP 2/2: PROGRESS) ",
    };

    let outer = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.accent));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 28 || inner.height < 10 {
        return;
    }

    match state.download_modal_step {
        DownloadModalStep::Configure => render_configure_step(frame, inner, state),
        DownloadModalStep::Progress => render_progress_step(frame, inner, state),
    }
}

fn render_configure_step(frame: &mut Frame, inner: Rect, state: &mut AppState) {
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let anime_title = state
        .selected_anime
        .as_ref()
        .map(|a| a.display_title().to_string())
        .unwrap_or_else(|| "Anime".to_string());
    let selected_ep = state.selected_episode.unwrap_or(1);
    let max_aired = state
        .selected_anime
        .as_ref()
        .map(|a| a.aired_episodes())
        .unwrap_or(1);
    let unwatched_count = (1..=max_aired)
        .filter(|ep| !state.watched_episodes.contains(ep))
        .count();

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(2)
        .vertical_margin(1)
        .constraints([
            Constraint::Length(3), // 0: Target header
            Constraint::Min(9),    // 1: Options list
            Constraint::Length(2), // 2: Vault path
            Constraint::Length(1), // 3: Footer hints
        ])
        .split(inner);

    let trunc_title = crate::ui::bidi::truncate_to_width(
        &anime_title,
        rows[0].width.saturating_sub(14) as usize,
    );
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(
                    "[ANIME] ",
                    Style::default().fg(emerald).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    trunc_title,
                    Style::default()
                        .fg(theme.text)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("Offline Ready: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{} / {} episodes saved", state.offline_episodes.len(), max_aired),
                    Style::default().fg(Color::Rgb(241, 250, 140)),
                ),
            ]),
        ]),
        rows[0],
    );

    let scope_value = match state.download_modal_mode {
        0 => format!("Current Episode (Ep {selected_ep})"),
        1 => {
            if state.download_range_input.is_empty() {
                "Range: type e.g. 1-12_".to_string()
            } else {
                format!("Range: {}_", state.download_range_input)
            }
        }
        _ => format!("All Unwatched ({unwatched_count} eps)"),
    };
    let quality_lbl = DL_QUALITIES[state.download_quality_idx % DL_QUALITIES.len()];
    let container_lbl = state.download_container.label();
    let audio_lbl = if state.download_dub {
        "Dub (English)"
    } else {
        "Sub (Original JP)"
    };
    let sub_mode_lbl = state.download_sub_embed_mode.label();

    let entries: [(&str, String); 5] = [
        ("Episodes Scope", scope_value),
        ("Resolution", quality_lbl.to_string()),
        ("File Format", container_lbl.to_string()),
        ("Audio Track", audio_lbl.to_string()),
        ("English Subs", sub_mode_lbl.to_string()),
    ];

    let row_step: u16 = if rows[1].height >= 13 { 2 } else { 1 };
    let val_budget = rows[1].width.saturating_sub(26) as usize;
    let mut opt_lines: Vec<Line<'static>> = Vec::new();
    let mut cur_y = rows[1].y;
    for (idx, (label, value)) in entries.into_iter().enumerate() {
        let focused = state.download_modal_cursor == idx;
        if cur_y < rows[1].bottom() {
            state.download_hitboxes.push((
                Rect::new(rows[1].x, cur_y, rows[1].width, 1),
                DownloadHit::Row(idx),
            ));
        }
        let marker = if focused { " ▸ " } else { "   " };
        let lbl_style = if focused {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let val_style = if focused {
            Style::default().fg(emerald).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let shaped_val = crate::ui::bidi::truncate_to_width(&value, val_budget);
        opt_lines.push(Line::from(vec![
            Span::styled(marker.to_string(), lbl_style),
            Span::styled(format!("{label:<16}"), lbl_style),
            Span::styled(format!("◀  {shaped_val}  ▶"), val_style),
        ]));
        if row_step == 2 {
            opt_lines.push(Line::from(""));
        }
        cur_y = cur_y.saturating_add(row_step);
    }

    let start_focused = state.download_modal_cursor == 5;
    if cur_y < rows[1].bottom() {
        state.download_hitboxes.push((
            Rect::new(rows[1].x, cur_y, rows[1].width, 1),
            DownloadHit::StartDownload,
        ));
    }
    opt_lines.push(Line::from(Span::styled(
        if start_focused {
            "   ▶ [ ⬇ Start Offline Download ] ◀"
        } else {
            "     [ ⬇ Start Offline Download ]"
        },
        Style::default()
            .fg(if start_focused { emerald } else { theme.primary })
            .add_modifier(Modifier::BOLD),
    )));
    frame.render_widget(Paragraph::new(opt_lines), rows[1]);

    let dest = crate::services::downloader::get_vault_dir(&anime_title);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Save to: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                dest.to_string_lossy().into_owned(),
                Style::default().fg(theme.secondary),
            ),
        ]))
        .wrap(Wrap { trim: true }),
        rows[2],
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[↑/↓] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Move · ", Style::default().fg(theme.text_dim)),
            Span::styled("[←/→] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Change · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Enter / Click] ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled("Start · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Cancel", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        rows[3],
    );
}

fn render_progress_step(frame: &mut Frame, inner: Rect, state: &mut AppState) {
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(241, 250, 140);
    let cyan = theme.secondary;

    let (ep_label, stage, dl_pct, dl_detail, proc_pct, proc_detail, needs_processing, sub_summary) =
        if let Some(ref dl) = state.active_download {
            (
                format!("Episode {}", dl.episode),
                dl.stage,
                dl.dl_pct.clamp(0.0, 100.0),
                dl.dl_detail.clone(),
                dl.proc_pct.clamp(0.0, 100.0),
                dl.proc_detail.clone(),
                dl.needs_processing,
                dl.sub_summary.clone(),
            )
        } else {
            (
                "Queued / Resolving stream…".to_string(),
                crate::state::DownloadStage::Resolving,
                0.0,
                "Connecting…".to_string(),
                0.0,
                "Waiting…".to_string(),
                state.download_sub_embed_mode != crate::state::SubEmbedMode::Off,
                String::new(),
            )
        };

    let batch_txt = if state.download_batch_total > 1 {
        format!(
            " ({}/{} episodes completed)",
            state.download_batch_done, state.download_batch_total
        )
    } else {
        String::new()
    };

    let compact = inner.height < 18;
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(2)
        .vertical_margin(if compact { 0 } else { 1 })
        .constraints([
            Constraint::Length(if compact { 2 } else { 3 }), // 0: Active + Target
            Constraint::Length(1),                           // 1: Bar 1 header
            Constraint::Length(3),                           // 2: Bar 1 Gauge (0..100%)
            Constraint::Length(if compact { 0 } else { 1 }), // 3: Spacer
            Constraint::Length(1),                           // 4: Bar 2 header
            Constraint::Length(3),                           // 5: Bar 2 Gauge (0..100%)
            Constraint::Min(1),                              // 6: Clean vault + bg notice
            Constraint::Length(1),                           // 7: Footer hint
        ])
        .split(inner);

    let target_line = if sub_summary.is_empty() {
        format!(
            "{} · {} · {}",
            DL_QUALITIES[state.download_quality_idx % DL_QUALITIES.len()],
            state.download_container.label(),
            if state.download_dub { "Dub" } else { "Sub" }
        )
    } else {
        format!(
            "{} · {} · {} · {}",
            DL_QUALITIES[state.download_quality_idx % DL_QUALITIES.len()],
            state.download_container.ext().to_uppercase(),
            if state.download_dub { "Dub" } else { "Sub" },
            sub_summary
        )
    };
    let target_budget = rows[0].width.saturating_sub(10) as usize;
    let target_trunc = crate::ui::bidi::truncate_to_width(&target_line, target_budget);

    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled("Active : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{ep_label}{batch_txt}"),
                    Style::default()
                        .fg(theme.text)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("Target : ", Style::default().fg(theme.text_dim)),
                Span::styled(target_trunc, Style::default().fg(cyan)),
            ]),
        ]),
        rows[0],
    );

    // ── Bar 1: Turbo Stream Download (0% -> 100%) ──────────────────────────────
    let dl_hdr_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
        .split(rows[1]);
    let dl_done = dl_pct >= 99.95;
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            if dl_done {
                "1. Stream Download ✓"
            } else {
                "1. Stream Download"
            },
            Style::default()
                .fg(if dl_done { emerald } else { theme.primary })
                .add_modifier(Modifier::BOLD),
        ))),
        dl_hdr_cols[0],
    );
    let dl_detail_trunc = crate::ui::bidi::truncate_to_width(
        if dl_detail.is_empty() { "Connecting…" } else { &dl_detail },
        dl_hdr_cols[1].width as usize,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            dl_detail_trunc,
            Style::default().fg(if dl_done { emerald } else { amber }),
        )))
        .alignment(Alignment::Right),
        dl_hdr_cols[1],
    );

    let dl_gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if dl_done { emerald } else { theme.border_idle })),
        )
        .gauge_style(Style::default().fg(emerald))
        .use_unicode(true)
        .percent(dl_pct.round() as u16)
        .label(format!("{dl_pct:.1}%"));
    frame.render_widget(dl_gauge, rows[2]);

    // ── Bar 2: Zero-Delay Sync & FFmpeg Processing / Burn-In (0% -> 100%) ──────
    let proc_hdr_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(rows[4]);
    let proc_active = matches!(
        stage,
        crate::state::DownloadStage::Syncing
            | crate::state::DownloadStage::Muxing
            | crate::state::DownloadStage::Burning
            | crate::state::DownloadStage::Finalizing
    );
    let proc_done = proc_pct >= 99.95;
    let proc_color = if !needs_processing {
        theme.text_dim
    } else if proc_done {
        emerald
    } else if stage == crate::state::DownloadStage::Burning {
        amber
    } else if proc_active {
        cyan
    } else {
        theme.text_dim
    };
    let proc_title = if !needs_processing {
        "2. Processing (Skipped · Direct)"
    } else if proc_done {
        "2. Sync & Embed Complete ✓"
    } else {
        stage.proc_title()
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            proc_title,
            Style::default()
                .fg(proc_color)
                .add_modifier(Modifier::BOLD),
        ))),
        proc_hdr_cols[0],
    );
    let proc_detail_trunc = crate::ui::bidi::truncate_to_width(
        if proc_detail.is_empty() { "Waiting…" } else { &proc_detail },
        proc_hdr_cols[1].width as usize,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            proc_detail_trunc,
            Style::default().fg(if proc_active || proc_done { proc_color } else { theme.text_dim }),
        )))
        .alignment(Alignment::Right),
        proc_hdr_cols[1],
    );

    let bar2_pct = if !needs_processing {
        if dl_done { 100.0 } else { 0.0 }
    } else {
        proc_pct
    };
    let bar2_label = if !needs_processing {
        if dl_done {
            "Direct Save · Ready ✓".to_string()
        } else {
            "Not required".to_string()
        }
    } else if !proc_active && !proc_done {
        "Waiting for download…".to_string()
    } else {
        format!("{bar2_pct:.1}%")
    };
    let proc_gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if proc_active || proc_done {
                    proc_color
                } else {
                    theme.border_idle
                })),
        )
        .gauge_style(Style::default().fg(if proc_active || proc_done {
            proc_color
        } else {
            theme.text_dim
        }))
        .use_unicode(true)
        .percent(bar2_pct.round() as u16)
        .label(Span::styled(
            bar2_label,
            Style::default().fg(if proc_active || proc_done {
                theme.text
            } else {
                theme.text_dim
            }),
        ));
    frame.render_widget(proc_gauge, rows[5]);

    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                "Staging: isolated temp workspace — vault receives only the single finished video.",
                Style::default().fg(theme.text_dim),
            )),
            Line::from(Span::styled(
                "Downloads continue safely in the background if you close this modal.",
                Style::default().fg(theme.text_dim),
            )),
        ])
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true }),
        rows[6],
    );

    state
        .download_hitboxes
        .push((rows[7], DownloadHit::Close));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[Esc / Enter / Click] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Run in Background", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        rows[7],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ActiveDownloadState, DownloadModalStep, DownloadStage};
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_dual_progress_step_renders_download_and_processing_bars() {
        let mut state = AppState::new();
        state.download_modal_step = DownloadModalStep::Progress;
        state.active_download = Some(ActiveDownloadState {
            anime_id: 1,
            episode: 1,
            stage: DownloadStage::Burning,
            dl_pct: 100.0,
            dl_detail: "Complete ✓ (336.3 MiB)".to_string(),
            proc_pct: 42.5,
            proc_detail: "Arabic [x264 superfast] · 4.8x · 115 fps · ETA 00:28".to_string(),
            needs_processing: true,
            sub_summary: "Arabic (العربية) · Burn-In".to_string(),
        });

        for (w, h) in [(120u16, 34u16), (88u16, 24u16)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|f| render_download_modal(f, &mut state))
                .expect("dual progress modal should render without panic");
            let buf = terminal.backend().buffer().clone();
            let full: String = (0..h)
                .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(full.contains("1. Stream Download"), "missing Bar 1 header at {w}x{h}");
            assert!(full.contains("100.0%"), "missing Bar 1 100.0% at {w}x{h}");
            assert!(full.contains("2. Hardsub Burn-In"), "missing Bar 2 header at {w}x{h}");
            assert!(full.contains("42.5%"), "missing Bar 2 42.5% at {w}x{h}");
        }
    }
}
