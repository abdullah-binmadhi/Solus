//! 2-Tab Offline Anime Download Manager & Vault Library (`Shift+D`):
//! - Tab 1 (`Download & Queue`):
//!   - Step 1: Configure Scope (Current / Range / Unwatched), Resolution, Container (MP4/MKV),
//!     Audio (Sub/Dub), and Embed Subtitles with full keyboard & mouse support.
//!   - Step 2: Live Dual-Bar Progress (Stream Download + Zero-Delay Sync/Mux/Burn-In)
//!     plus visible Pending Queue (`[c] Clear Queue`, `[x] Cancel Active`).
//! - Tab 2 (`Offline Library`):
//!   - Browse all downloaded episodes across every anime in the vault with file sizes,
//!     `[Enter]` Play Offline directly, and `[x]` / `[Del]` Delete File from disk & DB.

use crate::state::{AppState, DownloadHit, DownloadModalStep};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph, Wrap},
    Frame,
};

const DL_QUALITIES: [&str; 4] = ["Best", "1080p", "720p", "480p"];

fn format_bytes_human(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else {
        format!("{:.1} MB", b / MIB)
    }
}

pub fn render_download_modal(frame: &mut Frame, state: &mut AppState) {
    render_download_modal_with_vault(frame, state, None);
}

pub fn render_download_modal_with_vault(
    frame: &mut Frame,
    state: &mut AppState,
    vault_override: Option<&str>,
) {
    state.download_hitboxes.clear();
    let area = crate::state::download_modal_rect_for(frame.area(), state.modal_proportion);
    state.download_modal_rect = Some(area);
    frame.render_widget(Clear, area);

    let theme = state.theme();
    let title = if state.download_modal_tab == 1 {
        " ⬇ OFFLINE ANIME VAULT · LIBRARY "
    } else {
        match state.download_modal_step {
            DownloadModalStep::Configure if state.selected_anime.is_some() => {
                " ⬇ OFFLINE ANIME DOWNLOADER (CONFIGURE) "
            }
            _ => " ⬇ DOWNLOAD MANAGER & QUEUE ",
        }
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

    let tab_area = Rect::new(inner.x, inner.y, inner.width, 1);
    let body_area = Rect::new(
        inner.x,
        inner.y + 1,
        inner.width,
        inner.height.saturating_sub(1),
    );

    let q_count = state.download_queue.len() + usize::from(state.active_download.is_some());
    let lib_count = state.offline_library_present().len();
    let t0_active = state.download_modal_tab == 0;
    let t0 = if t0_active {
        format!("[1] Download & Queue ({q_count})")
    } else {
        format!(" 1  Download & Queue ({q_count}) ")
    };
    let t1 = if !t0_active {
        format!("[2] Offline Library ({lib_count})")
    } else {
        format!(" 2  Offline Library ({lib_count}) ")
    };

    // Register clickable hitboxes for the two top tabs
    let half_w = tab_area.width / 2;
    state.download_hitboxes.push((
        Rect::new(tab_area.x, tab_area.y, half_w, 1),
        DownloadHit::Tab(0),
    ));
    state.download_hitboxes.push((
        Rect::new(tab_area.x + half_w, tab_area.y, tab_area.width.saturating_sub(half_w), 1),
        DownloadHit::Tab(1),
    ));

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                t0,
                Style::default()
                    .fg(if t0_active { theme.primary } else { theme.text_dim })
                    .add_modifier(if t0_active { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::raw("   "),
            Span::styled(
                t1,
                Style::default()
                    .fg(if !t0_active { theme.primary } else { theme.text_dim })
                    .add_modifier(if !t0_active { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::styled("   [Tab] Switch", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        tab_area,
    );

    if state.download_modal_tab == 1 {
        render_offline_library_tab(frame, body_area, state);
    } else if state.download_modal_step == DownloadModalStep::Configure
        && state.selected_anime.is_some()
    {
        render_configure_step(frame, body_area, state, vault_override);
    } else {
        render_progress_step(frame, body_area, state);
    }
}

fn render_offline_library_tab(frame: &mut Frame, inner: Rect, state: &mut AppState) {
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let entries: Vec<(i64, String, u32, String, u64)> = state
        .offline_library_present()
        .into_iter()
        .map(|e| {
            let sz = std::fs::metadata(&e.file_path)
                .map(|m| m.len())
                .unwrap_or_else(|_| e.file_size.max(0) as u64);
            (e.anime_id, e.anime_title.clone(), e.episode, e.file_path.clone(), sz)
        })
        .collect();
    let total_bytes: u64 = state.offline_library_total_bytes();

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(2)
        .vertical_margin(1)
        .constraints([
            Constraint::Length(1), // 0: Vault summary
            Constraint::Min(4),    // 1: Scrollable offline list
            Constraint::Length(1), // 2: Footer hints
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Vault: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{} episode(s) ready", entries.len()),
                Style::default().fg(emerald).add_modifier(Modifier::BOLD),
            ),
            Span::styled(" · ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format_bytes_human(total_bytes),
                Style::default().fg(theme.secondary),
            ),
        ])),
        rows[0],
    );

    if entries.is_empty() {
        frame.render_widget(
            Paragraph::new(
                "No offline episodes downloaded yet.\nOpen any anime and press [Shift+D] (or press [Tab] to configure a download).",
            )
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true })
            .style(Style::default().fg(theme.text_dim)),
            rows[1],
        );
    } else {
        let cur = state.download_library_cursor.min(entries.len().saturating_sub(1));
        let vis_h = rows[1].height as usize;
        let scroll = if cur >= vis_h { cur + 1 - vis_h } else { 0 };
        let mut lines: Vec<Line<'static>> = Vec::new();
        for (row_offset, (idx, (_aid, title, ep, _path, sz))) in
            entries.iter().enumerate().skip(scroll).take(vis_h).enumerate()
        {
            let sel = idx == cur;
            let row_y = rows[1].y.saturating_add(row_offset as u16);
            if row_y < rows[1].bottom() {
                state.download_hitboxes.push((
                    Rect::new(rows[1].x, row_y, rows[1].width, 1),
                    DownloadHit::LibraryItem(idx),
                ));
            }
            let size_lbl = format_bytes_human(*sz);
            let label = format!("{title} · Ep {ep:02}");
            let max_name = rows[1].width.saturating_sub(24) as usize;
            lines.push(Line::from(vec![
                Span::styled(
                    if sel { "▸ " } else { "  " },
                    Style::default()
                        .fg(if sel { theme.primary } else { theme.text_dim })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "[OK] ",
                    Style::default().fg(emerald).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    crate::ui::bidi::truncate_to_width(&label, max_name),
                    Style::default()
                        .fg(if sel { theme.primary } else { theme.text })
                        .add_modifier(if sel { Modifier::BOLD } else { Modifier::empty() }),
                ),
                Span::styled(format!("  ({size_lbl})"), Style::default().fg(theme.text_dim)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), rows[1]);
    }

    state
        .download_hitboxes
        .push((rows[2], DownloadHit::Close));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[Enter] ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled("Play Offline · ", Style::default().fg(theme.text_dim)),
            Span::styled("[x] ", Style::default().fg(Color::Rgb(248, 113, 113)).add_modifier(Modifier::BOLD)),
            Span::styled("Delete File · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Tab] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Queue · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Close", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        rows[2],
    );
}

fn render_configure_step(
    frame: &mut Frame,
    inner: Rect,
    state: &mut AppState,
    vault_override: Option<&str>,
) {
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

    let entries: [(&str, String); 6] = [
        ("Episodes Scope", scope_value),
        ("Resolution", quality_lbl.to_string()),
        ("File Format", container_lbl.to_string()),
        ("Audio Track", audio_lbl.to_string()),
        (
            "Subs Language",
            if state.download_sub_embed_mode == crate::state::SubEmbedMode::Off {
                "—".to_string()
            } else {
                state.download_sub_lang.to_string()
            },
        ),
        ("Subs Mode", sub_mode_lbl.to_string()),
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

    let start_focused = state.download_modal_cursor == 6;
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

    let dest = crate::services::downloader::get_vault_dir_with_override(&anime_title, vault_override);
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
            Span::styled("[Enter] ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled("Start · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Tab] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Library · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("Close", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        rows[3],
    );
}

fn render_progress_step(frame: &mut Frame, inner: Rect, state: &mut AppState) {
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let amber = Color::Rgb(241, 250, 140);
    let danger = Color::Rgb(248, 113, 113);
    let cyan = theme.secondary;

    if state.active_download.is_none() && state.download_queue.is_empty() {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .horizontal_margin(2)
            .vertical_margin(1)
            .constraints([Constraint::Min(4), Constraint::Length(1)])
            .split(inner);
        frame.render_widget(
            Paragraph::new(
                "No active or queued downloads.\nOpen any anime and press [Shift+D] to configure a download, or press [Tab] to browse your Offline Library.",
            )
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true })
            .style(Style::default().fg(theme.text_dim)),
            rows[0],
        );
        state
            .download_hitboxes
            .push((rows[1], DownloadHit::Close));
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("[Tab] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled("Offline Library · ", Style::default().fg(theme.text_dim)),
                Span::styled("[Esc] ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled("Close", Style::default().fg(theme.text_dim)),
            ]))
            .alignment(Alignment::Center),
            rows[1],
        );
        return;
    }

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
            Constraint::Min(2),                              // 6: Pending Queue / staging notice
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

    // ── Pending Queue or Clean Staging Notice ─────────────────────────────────
    if !state.download_queue.is_empty() {
        let mut q_lines: Vec<Line<'static>> = Vec::new();
        q_lines.push(Line::from(vec![
            Span::styled(
                format!("Pending Queue ({}) ", state.download_queue.len()),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("— [c] Clear Queue", Style::default().fg(theme.text_dim)),
        ]));
        let max_rows = rows[6].height.saturating_sub(1) as usize;
        for (qi, item) in state.download_queue.iter().take(max_rows.min(4)).enumerate() {
            let label = format!("{} · Ep {:02}", item.anime.display_title(), item.episode);
            q_lines.push(Line::from(vec![
                Span::styled(
                    format!("  [WAIT #{}] ", qi + 1),
                    Style::default().fg(amber).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    crate::ui::bidi::truncate_to_width(
                        &label,
                        rows[6].width.saturating_sub(14) as usize,
                    ),
                    Style::default().fg(theme.text),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(q_lines), rows[6]);
    } else {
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
    }

    // Footer action hints + clickable hitboxes
    let mut footer_spans: Vec<Span<'static>> = Vec::new();
    let mut hit_x = rows[7].x;
    if state.active_download.is_some() {
        footer_spans.push(Span::styled(
            "[x] ",
            Style::default().fg(danger).add_modifier(Modifier::BOLD),
        ));
        footer_spans.push(Span::styled("Cancel Active · ", Style::default().fg(theme.text_dim)));
        state.download_hitboxes.push((
            Rect::new(hit_x, rows[7].y, 20.min(rows[7].width), 1),
            DownloadHit::CancelActive,
        ));
        hit_x = hit_x.saturating_add(20);
    }
    if !state.download_queue.is_empty() {
        footer_spans.push(Span::styled(
            "[c] ",
            Style::default().fg(amber).add_modifier(Modifier::BOLD),
        ));
        footer_spans.push(Span::styled("Clear Queue · ", Style::default().fg(theme.text_dim)));
        state.download_hitboxes.push((
            Rect::new(hit_x, rows[7].y, 18.min(rows[7].bottom().saturating_sub(rows[7].y) + 18), 1),
            DownloadHit::ClearQueue,
        ));
    }
    footer_spans.push(Span::styled(
        "[Tab] ",
        Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
    ));
    footer_spans.push(Span::styled("Library · ", Style::default().fg(theme.text_dim)));
    footer_spans.push(Span::styled(
        "[Esc] ",
        Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
    ));
    footer_spans.push(Span::styled("Run in Background", Style::default().fg(theme.text_dim)));

    state
        .download_hitboxes
        .push((rows[7], DownloadHit::Close));
    frame.render_widget(
        Paragraph::new(Line::from(footer_spans)).alignment(Alignment::Center),
        rows[7],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::cache::Anime;
    use crate::db::user::OfflineLibraryEntry;
    use crate::state::{ActiveDownloadState, DownloadModalStep, DownloadStage, QueuedDownloadItem, SubEmbedMode};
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
            assert!(full.contains("Download & Queue"), "missing tab 1 header at {w}x{h}");
            assert!(full.contains("Offline Library"), "missing tab 2 header at {w}x{h}");
        }
    }

    #[test]
    fn test_pending_queue_and_offline_library_tab_render() {
        let mut state = AppState::new();
        let tmp = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(tmp.path(), vec![0u8; 2 * 1024 * 1024]).unwrap();

        state.download_modal_step = DownloadModalStep::Progress;
        state.active_download = Some(ActiveDownloadState {
            anime_id: 42,
            episode: 1,
            stage: DownloadStage::Downloading,
            dl_pct: 35.0,
            dl_detail: "4.2 MiB/s".to_string(),
            proc_pct: 0.0,
            proc_detail: String::new(),
            needs_processing: false,
            sub_summary: "No Subtitles".to_string(),
        });
        state.download_queue.push_back(QueuedDownloadItem {
            anime: Anime {
                id: 42,
                title_romaji: "Frieren".to_string(),
                title_english: Some("Frieren: Beyond Journey's End".to_string()),
                ..Default::default()
            },
            episode: 2,
            target_height: Some(1080),
            embed_mode: SubEmbedMode::SoftMux,
            sub_lang: "Spanish",
            use_dub: false,
            container_ext: "mp4".to_string(),
        });
        state.offline_library.push(OfflineLibraryEntry {
            anime_id: 42,
            anime_title: "Frieren: Beyond Journey's End".to_string(),
            episode: 1,
            file_path: tmp.path().to_string_lossy().into_owned(),
            file_size: 2 * 1024 * 1024,
            downloaded_at: 1_700_000_000,
        });

        let backend = TestBackend::new(110, 32);
        let mut terminal = Terminal::new(backend).unwrap();

        // Tab 0 shows Pending Queue
        state.download_modal_tab = 0;
        terminal.draw(|f| render_download_modal(f, &mut state)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let tab0: String = (0..32)
            .map(|y| (0..110).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(tab0.contains("Pending Queue (1)"));
        assert!(tab0.contains("[WAIT #1]"));
        assert!(tab0.contains("Ep 02"));

        // Tab 1 shows Offline Library entry with size
        state.download_modal_tab = 1;
        terminal.draw(|f| render_download_modal(f, &mut state)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let tab1: String = (0..32)
            .map(|y| (0..110).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(tab1.contains("Offline Library (1)"));
        assert!(tab1.contains("Frieren"));
        assert!(tab1.contains("2.0 MB"));
        assert!(tab1.contains("Play Offline"));
    }
}
