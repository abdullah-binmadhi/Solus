//! In-app self-updater & plain-English "What's New & Fixed" transparency modal.
//!
//! Displays clear, jargon-free summaries of what changed and what was fixed:
//! 1. **Available**: Before updating, shows version diff + plain-English "What's New & Fixed".
//! 2. **Downloading**: While updating, shows live download gauge alongside the plain-English summary.
//! 3. **RestartRequired**: After atomic swap, summarizes what was installed and prompts restart.
//! 4. **PostUpdateWelcome**: On first launch after an update (including silent auto-installs),
//!    welcomes the user with a friendly overview of what changed.

use crate::services::updater::{default_current_release_notes, simplify_release_notes};
use crate::state::{AppState, UpdateModalPhase};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph, Wrap},
    Frame,
};

const EMERALD: Color = Color::Rgb(80, 250, 123);
const CYAN: Color = Color::Rgb(0, 210, 255);
const AMBER: Color = Color::Rgb(251, 191, 36);
const CORAL: Color = Color::Rgb(255, 80, 80);

/// Render the Update Modal overlay centered on top of the current screen with
/// scrollable 2-tab `[1 · What's New]` / `[2 · Shoutouts]` support.
pub fn render_overlay(frame: &mut Frame, state: &mut AppState) {
    state.update_modal_tab_hitboxes = [None, None];
    state.update_modal_preview_hitboxes = [None; UPDATE_MODAL_PAGER_SLOTS];
    state.update_modal_action_hitbox = None;
    let Some(phase) = state.update_modal_phase.clone() else {
        return;
    };

    let area = crate::state::modal_rect_for(
        frame.area(),
        &crate::state::Screen::UpdateModal,
        state.modal_proportion,
        state.is_sprout_mode(),
    );
    frame.render_widget(Clear, area);

    let theme = state.theme();
    let active_tab = state.update_modal_tab % 2;
    let mut scroll = state.update_modal_scroll;
    let border_color = match &phase {
        UpdateModalPhase::Available { .. } => theme.primary,
        UpdateModalPhase::Downloading { .. } => CYAN,
        UpdateModalPhase::RestartRequired { .. } => EMERALD,
        UpdateModalPhase::PostUpdateWelcome { .. } => EMERALD,
        UpdateModalPhase::Failed { .. } => CORAL,
    };

    let title = match &phase {
        UpdateModalPhase::Available { .. } => " ❖ Solus Update Available ❖ ".to_string(),
        UpdateModalPhase::Downloading { .. } => " ❖ Downloading Solus Update ❖ ".to_string(),
        UpdateModalPhase::RestartRequired { .. } => " ❖ Update Successfully Applied ❖ ".to_string(),
        UpdateModalPhase::PostUpdateWelcome { version_label, .. } => {
            format!(" ❖ Solus Just Got Better! ({}) ❖ ", version_label)
        }
        UpdateModalPhase::Failed { .. } => " ⚠ Solus Update Notice ⚠ ".to_string(),
    };

    let block = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));

    let inner = block.inner(area).inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    frame.render_widget(block, area);

    match &phase {
        UpdateModalPhase::Available { info } => {
            render_available(frame, inner, info, border_color, active_tab, &mut scroll, state);
        }
        UpdateModalPhase::Downloading {
            info,
            progress_pct,
            speed,
        } => {
            render_downloading(frame, inner, info.as_ref(), *progress_pct, speed, border_color, &mut scroll);
        }
        UpdateModalPhase::RestartRequired {
            new_version,
            simple_notes,
        } => {
            render_restart_required(frame, inner, new_version, simple_notes, border_color, &mut scroll, &mut state.update_modal_action_hitbox);
        }
        UpdateModalPhase::PostUpdateWelcome {
            version_label,
            simple_notes,
        } => {
            render_post_update_welcome(frame, inner, version_label, simple_notes, border_color, active_tab, &mut scroll, state);
        }
        UpdateModalPhase::Failed { error } => {
            render_failed(frame, inner, error, border_color);
        }
    }
    state.update_modal_scroll = scroll;
}

const WHATS_NEW_V3_2_1_PLAYBACK_CONFIG_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v3_2_1_playback_config.jpg");
const WHATS_NEW_V3_1_PROGRESS_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v3_1_loading_progress.jpg");
const WHATS_NEW_V3_1_LAIN_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v3_1_loader_lain.jpg");
const WHATS_NEW_V3_1_MISA_REM_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v3_1_loader_misa_rem.jpg");
const WHATS_NEW_V3_1_CHROLLO_JPG: &[u8] =
    include_bytes!("../../assets/whats_new_v3_1_loader_chrollo.jpg");

pub const UPDATE_MODAL_SLIDE_COUNT: usize = 5;
pub const UPDATE_MODAL_PAGER_SLOTS: usize = UPDATE_MODAL_SLIDE_COUNT + 2;

fn render_notes_with_gallery(
    frame: &mut Frame,
    area: Rect,
    notes_lines: Vec<Line<'static>>,
    scroll: &mut u16,
    accent: Color,
    show_gallery: bool,
    state: &mut AppState,
) {
    state.update_modal_preview_hitboxes = [None; UPDATE_MODAL_PAGER_SLOTS];

    if show_gallery && area.width >= 82 && area.height >= 12 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(52),
                Constraint::Length(1),
                Constraint::Percentage(48),
            ])
            .split(area);

        clamp_wrapped_scroll(&notes_lines, cols[0], scroll);
        frame.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((*scroll, 0)),
            cols[0],
        );

        let slides: [(&str, &str, &'static [u8]); UPDATE_MODAL_SLIDE_COUNT] = [
            (
                " Preview 1/5 · Redesigned Playback Configuration ",
                "__whats_new_v3_2_1_playback_config__",
                WHATS_NEW_V3_2_1_PLAYBACK_CONFIG_JPG,
            ),
            (
                " Preview 2/5 · Live Provider & Subtitle Progress ",
                "__whats_new_v3_1_loading_progress__",
                WHATS_NEW_V3_1_PROGRESS_JPG,
            ),
            (
                " Preview 3/5 · Lain — Connecting to the Wired ",
                "__whats_new_v3_1_loader_lain__",
                WHATS_NEW_V3_1_LAIN_JPG,
            ),
            (
                " Preview 4/5 · Misa & Rem — Gothic Arch ",
                "__whats_new_v3_1_loader_misa_rem__",
                WHATS_NEW_V3_1_MISA_REM_JPG,
            ),
            (
                " Preview 5/5 · Chrollo — Gilded Requiem ",
                "__whats_new_v3_1_loader_chrollo__",
                WHATS_NEW_V3_1_CHROLLO_JPG,
            ),
        ];

        let idx = state.update_modal_slide % UPDATE_MODAL_SLIDE_COUNT;
        let (title, cache_id, bytes) = slides[idx];

        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(8), Constraint::Length(2)])
            .split(cols[2]);

        let max_title_w = right_chunks[0].width.saturating_sub(2) as usize;
        let fitted_title = crate::ui::bidi::truncate_to_width(title, max_title_w);

        let box_block = Block::default()
            .title(Span::styled(
                fitted_title,
                Style::default().fg(accent).add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Rgb(85, 95, 118)));
        let img_area = box_block.inner(right_chunks[0]);
        frame.render_widget(box_block, right_chunks[0]);
        crate::ui::components::cover::render_embedded_image_preview(
            frame, img_area, cache_id, bytes, state,
        );

        // Interactive clickable gallery pager:  ◀ [1] 2 3 4 5 ▶
        let pager_area = right_chunks[1];
        let parts: [&str; UPDATE_MODAL_PAGER_SLOTS] = [
            "◀",
            if idx == 0 { "[1]" } else { "1" },
            if idx == 1 { "[2]" } else { "2" },
            if idx == 2 { "[3]" } else { "3" },
            if idx == 3 { "[4]" } else { "4" },
            if idx == 4 { "[5]" } else { "5" },
            "▶",
        ];
        let gap: u16 = 1;
        let total_w: u16 = parts
            .iter()
            .map(|s| s.chars().count() as u16)
            .sum::<u16>()
            + gap * (UPDATE_MODAL_PAGER_SLOTS.saturating_sub(1) as u16);
        let mut cx = pager_area.x + pager_area.width.saturating_sub(total_w) / 2;
        let py = pager_area.y;
        let mut spans: Vec<Span<'static>> = Vec::with_capacity(UPDATE_MODAL_PAGER_SLOTS * 2);
        let last_slot = UPDATE_MODAL_PAGER_SLOTS - 1;
        for (i, lbl) in parts.iter().enumerate() {
            let w = lbl.chars().count() as u16;
            state.update_modal_preview_hitboxes[i] = Some(Rect::new(cx, py, w, 1));
            cx = cx.saturating_add(w + gap);
            let style = if i == 0 || i == last_slot {
                Style::default().fg(CYAN).add_modifier(Modifier::BOLD)
            } else if i - 1 == idx {
                Style::default().fg(EMERALD).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Rgb(150, 155, 175))
            };
            spans.push(Span::styled((*lbl).to_string(), style));
            if i < last_slot {
                spans.push(Span::raw(" "));
            }
        }
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(spans),
                Line::from(Span::styled(
                    "Press ← / → or click 1–5 to flip previews",
                    Style::default().fg(Color::Rgb(135, 142, 165)),
                )),
            ])
            .alignment(Alignment::Center),
            pager_area,
        );
    } else {
        clamp_wrapped_scroll(&notes_lines, area, scroll);
        frame.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((*scroll, 0)),
            area,
        );
    }
}

fn push_shoutouts_section(lines: &mut Vec<Line<'static>>) {
    lines.push(Line::from(Span::styled(
        "Community Shoutouts & Contributors:",
        Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));
    for (name, credit) in crate::services::updater::COMMUNITY_SHOUTOUTS {
        lines.push(Line::from(vec![
            Span::styled("  ★ ", Style::default().fg(AMBER).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("{name}: "),
                Style::default().fg(EMERALD).add_modifier(Modifier::BOLD),
            ),
            Span::styled((*credit).to_string(), Style::default().fg(Color::White)),
        ]));
        lines.push(Line::from(""));
    }
}

fn render_tab_bar(
    frame: &mut Frame,
    area: Rect,
    active_tab: usize,
    accent: Color,
    tab_hitboxes: &mut [Option<Rect>; 2],
) {
    let t0 = if active_tab == 0 {
        " [1 · What's New] "
    } else {
        "  1 · What's New  "
    };
    let t1 = if active_tab == 1 {
        " [2 · Shoutouts] "
    } else {
        "  2 · Shoutouts  "
    };
    let total_w = (t0.len() + 2 + t1.len()) as u16;
    let start_x = area.x + area.width.saturating_sub(total_w) / 2;
    let r0 = Rect::new(start_x, area.y, t0.len() as u16, 1);
    let r1 = Rect::new(start_x + t0.len() as u16 + 2, area.y, t1.len() as u16, 1);
    *tab_hitboxes = [Some(r0), Some(r1)];

    let s0 = if active_tab == 0 {
        Style::default().fg(accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Rgb(165, 170, 190))
    };
    let s1 = if active_tab == 1 {
        Style::default().fg(AMBER).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Rgb(165, 170, 190))
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(t0, s0),
            Span::raw("  "),
            Span::styled(t1, s1),
        ]))
        .alignment(Alignment::Center),
        area,
    );
}

fn notes_for_info(info: &crate::services::updater::UpdateInfo) -> Vec<String> {
    let mut notes = if !info.simple_notes.is_empty() {
        info.simple_notes.clone()
    } else if let Some(ref raw) = info.release_notes {
        simplify_release_notes(raw)
    } else {
        default_current_release_notes()
    };

    if notes.len() < 4 {
        for fallback in default_current_release_notes() {
            if fallback.starts_with("[SECTION]") {
                continue;
            }
            if notes.len() >= 8 {
                break;
            }
            let prefix = fallback
                .split_once(':')
                .map(|(head, _)| head.to_ascii_lowercase())
                .unwrap_or_else(|| fallback.to_ascii_lowercase());
            let already_present = notes.iter().any(|existing| {
                let ex_prefix = existing
                    .split_once(':')
                    .map(|(head, _)| head.to_ascii_lowercase())
                    .unwrap_or_else(|| existing.to_ascii_lowercase());
                ex_prefix == prefix || existing.eq_ignore_ascii_case(&fallback)
            });
            if !already_present {
                notes.push(fallback);
            }
        }
    }

    notes
}

fn push_plain_english_section(lines: &mut Vec<Line<'static>>, notes: &[String], header: &str) {
    lines.push(Line::from(Span::styled(
        header.to_string(),
        Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(""));
    for (idx, note) in notes.iter().enumerate() {
        let trimmed = note.trim();
        if let Some(sec) = trimmed.strip_prefix("[SECTION]") {
            if idx > 0 {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(vec![
                Span::styled("  ── ✦ ", Style::default().fg(CYAN)),
                Span::styled(
                    sec.trim().to_string(),
                    Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ──", Style::default().fg(CYAN)),
            ]));
            lines.push(Line::from(""));
        } else {
            lines.push(format_plain_english_bullet(trimmed));
            if idx + 1 < notes.len() {
                lines.push(Line::from(""));
            }
        }
    }
}

fn append_body_with_how_to_use(spans: &mut Vec<Span<'static>>, body: &str) {
    let (lead, rest) = match body.split_once(':') {
        Some((title, after)) if title.len() <= 54 && !title.contains("How to use") => {
            (Some(format!("{title}:")), after)
        }
        _ => (None, body),
    };
    if let Some(headline) = lead {
        spans.push(Span::styled(
            headline,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ));
    }

    if let Some((desc, guide)) = rest.split_once("How to use:") {
        if !desc.is_empty() {
            spans.push(Span::styled(
                desc.to_string(),
                Style::default().fg(Color::Rgb(220, 224, 238)),
            ));
        }
        spans.push(Span::styled(
            "How to use:",
            Style::default().fg(AMBER).add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            guide.to_string(),
            Style::default().fg(Color::Rgb(185, 225, 215)),
        ));
    } else if !rest.is_empty() {
        spans.push(Span::styled(
            rest.to_string(),
            Style::default().fg(Color::Rgb(220, 224, 238)),
        ));
    }
}

fn format_plain_english_bullet(note: &str) -> Line<'static> {
    let trimmed = note.trim();
    for (badge, color) in [("[NEW]", EMERALD), ("[FIXED]", CYAN), ("[IMPROVED]", AMBER)] {
        if let Some(rest) = trimmed.strip_prefix(badge) {
            let mut spans = vec![
                Span::styled("  • ", Style::default().fg(color)),
                Span::styled(
                    format!("{badge} "),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
            ];
            append_body_with_how_to_use(&mut spans, rest.trim());
            return Line::from(spans);
        }
    }

    let mut spans = vec![Span::styled("  • ", Style::default().fg(CYAN))];
    append_body_with_how_to_use(&mut spans, trimmed);
    Line::from(spans)
}

/// Estimate wrapped visual line count and clamp `scroll` so the user never overscrolls into void.
fn clamp_wrapped_scroll(lines: &[Line<'_>], area: Rect, scroll: &mut u16) {
    let w = area.width.max(1) as usize;
    let total_rows: usize = lines
        .iter()
        .map(|l| {
            let lw = l.width();
            if lw == 0 { 1 } else { lw.div_ceil(w) }
        })
        .sum();
    let max_scroll = total_rows.saturating_sub(area.height as usize) as u16;
    if *scroll > max_scroll {
        *scroll = max_scroll;
    }
}

#[allow(clippy::too_many_arguments)]
fn render_available(
    frame: &mut Frame,
    area: Rect,
    info: &crate::services::updater::UpdateInfo,
    accent: Color,
    active_tab: usize,
    scroll: &mut u16,
    state: &mut AppState,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Tab bar
            Constraint::Length(2), // Version diff
            Constraint::Min(6),    // Scrollable highlights or Shoutouts
            Constraint::Length(1), // Reassurance line
            Constraint::Length(2), // Action buttons
        ])
        .split(area);

    render_tab_bar(frame, chunks[0], active_tab, accent, &mut state.update_modal_tab_hitboxes);

    let version_lines = vec![Line::from(vec![
        Span::styled("Current Version: ", Style::default().fg(Color::Rgb(160, 160, 180))),
        Span::styled(
            &info.current_version,
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ),
        Span::styled("   ──►   ", Style::default().fg(accent).add_modifier(Modifier::BOLD)),
        Span::styled("New Version: ", Style::default().fg(Color::Rgb(160, 160, 180))),
        Span::styled(
            &info.latest_version,
            Style::default().fg(EMERALD).add_modifier(Modifier::BOLD),
        ),
    ])];
    frame.render_widget(
        Paragraph::new(version_lines).alignment(Alignment::Center),
        chunks[1],
    );

    let mut notes_lines = Vec::new();
    if active_tab == 1 {
        push_shoutouts_section(&mut notes_lines);
    } else {
        let notes = notes_for_info(info);
        push_plain_english_section(&mut notes_lines, &notes, "What's New & Fixed:");
    }
    render_notes_with_gallery(
        frame,
        chunks[2],
        notes_lines,
        scroll,
        accent,
        active_tab == 0,
        state,
    );

    let safety = Paragraph::new(Line::from(Span::styled(
        "[Tab / 1-2] Tabs · [←/→] Previews · [j/k / Wheel] Scroll",
        Style::default().fg(Color::Rgb(150, 155, 175)),
    )))
    .alignment(Alignment::Center);
    frame.render_widget(safety, chunks[3]);

    let action_line = if info.is_externally_managed() {
        let hint = info
            .external_upgrade_hint()
            .unwrap_or_else(|| "Update via your package manager".to_string());
        Line::from(vec![
            Span::styled("[Esc] ", Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("Close  ({hint})"),
                Style::default().fg(Color::Rgb(200, 200, 220)),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled(
                " [Enter / u] Update Now ",
                Style::default()
                    .fg(EMERALD)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("   ", Style::default()),
            Span::styled("[b] ", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
            Span::styled("Background   ", Style::default().fg(Color::White)),
            Span::styled("[Esc] ", Style::default().fg(AMBER).add_modifier(Modifier::BOLD)),
            Span::styled("Remind Me Later", Style::default().fg(Color::Rgb(180, 180, 195))),
        ])
    };
    state.update_modal_action_hitbox = Some(chunks[4]);
    frame.render_widget(
        Paragraph::new(vec![action_line]).alignment(Alignment::Center),
        chunks[4],
    );
}

fn render_downloading(
    frame: &mut Frame,
    area: Rect,
    info: Option<&crate::services::updater::UpdateInfo>,
    pct: f32,
    speed: &str,
    accent: Color,
    scroll: &mut u16,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // Header
            Constraint::Length(3), // Progress gauge
            Constraint::Length(2), // Speed & details
            Constraint::Min(5),    // What's New & Fixed during download
            Constraint::Length(2), // Background hint
        ])
        .split(area);

    let target_label = info
        .map(|i| format!("Updating Solus: {}  ──►  {}", i.current_version, i.latest_version))
        .unwrap_or_else(|| "Downloading & installing latest Solus update...".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            target_label,
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        )))
        .alignment(Alignment::Center),
        chunks[0],
    );

    let clamped_pct = pct.clamp(0.0, 100.0);
    let gauge = Gauge::default()
        .block(
            Block::default()
                .title(" Download Progress ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(accent)),
        )
        .gauge_style(Style::default().fg(accent))
        .percent(clamped_pct as u16)
        .label(Span::styled(
            format!("{:.1}%", clamped_pct),
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ));
    frame.render_widget(gauge, chunks[1]);

    let details = Paragraph::new(vec![Line::from(vec![
        Span::styled("Speed: ", Style::default().fg(Color::Rgb(140, 140, 160))),
        Span::styled(speed, Style::default().fg(EMERALD).add_modifier(Modifier::BOLD)),
        Span::styled("   •   ", Style::default().fg(Color::Rgb(80, 80, 100))),
        Span::styled(
            "Your watch history and queue stay safe during the update",
            Style::default().fg(Color::Rgb(180, 180, 200)),
        ),
    ])])
    .alignment(Alignment::Center);
    frame.render_widget(details, chunks[2]);

    let notes = info
        .map(notes_for_info)
        .unwrap_or_else(default_current_release_notes);
    let mut notes_lines = Vec::new();
    push_plain_english_section(
        &mut notes_lines,
        &notes,
        "What's New & Fixed in This Update:",
    );
    clamp_wrapped_scroll(&notes_lines, chunks[3], scroll);
    frame.render_widget(
        Paragraph::new(notes_lines)
            .wrap(Wrap { trim: false })
            .scroll((*scroll, 0)),
        chunks[3],
    );

    let footer = Paragraph::new(Line::from(vec![
        Span::styled("[b / Esc] ", Style::default().fg(CYAN).add_modifier(Modifier::BOLD)),
        Span::styled(
            "Finish Quietly in Background",
            Style::default().fg(Color::Rgb(170, 175, 195)),
        ),
    ]))
    .alignment(Alignment::Center);
    frame.render_widget(footer, chunks[4]);
}

fn render_restart_required(
    frame: &mut Frame,
    area: Rect,
    new_version: &str,
    simple_notes: &[String],
    accent: Color,
    scroll: &mut u16,
    action_hitbox: &mut Option<Rect>,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // Success banner
            Constraint::Min(5),    // What's included
            Constraint::Length(2), // Safety note
            Constraint::Length(2), // Action prompt
        ])
        .split(area);

    let success_banner = Paragraph::new(vec![Line::from(Span::styled(
        format!("✓ Solus has been updated to {} and is ready!", new_version),
        Style::default().fg(accent).add_modifier(Modifier::BOLD),
    ))])
    .alignment(Alignment::Center);
    frame.render_widget(success_banner, chunks[0]);

    let notes = if simple_notes.is_empty() {
        default_current_release_notes()
    } else {
        simple_notes.to_vec()
    };
    let mut notes_lines = Vec::new();
    push_plain_english_section(&mut notes_lines, &notes, "What's Included in This Update:");
    clamp_wrapped_scroll(&notes_lines, chunks[1], scroll);
    frame.render_widget(
        Paragraph::new(notes_lines)
            .wrap(Wrap { trim: false })
            .scroll((*scroll, 0)),
        chunks[1],
    );

    let instructions = Paragraph::new(Line::from(Span::styled(
        "Your anime progress, queue, playlists, and settings are safely preserved.",
        Style::default().fg(Color::Rgb(160, 160, 180)),
    )))
    .alignment(Alignment::Center);
    frame.render_widget(instructions, chunks[2]);

    *action_hitbox = Some(chunks[3]);
    let actions = Paragraph::new(vec![Line::from(vec![
        Span::styled(
            "[ Enter ] ",
            Style::default().fg(EMERALD).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "Exit Solus to Relaunch",
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ),
        Span::styled("          ", Style::default().fg(Color::Reset)),
        Span::styled(
            "[ Esc ] ",
            Style::default().fg(Color::Rgb(160, 160, 180)).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "Continue Current Session",
            Style::default().fg(Color::Rgb(160, 160, 180)),
        ),
    ])])
    .alignment(Alignment::Center);
    frame.render_widget(actions, chunks[3]);
}

#[allow(clippy::too_many_arguments)]
fn render_post_update_welcome(
    frame: &mut Frame,
    area: Rect,
    _version_label: &str,
    simple_notes: &[String],
    accent: Color,
    active_tab: usize,
    scroll: &mut u16,
    state: &mut AppState,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Tab bar
            Constraint::Length(2), // Greeting
            Constraint::Min(6),    // Plain-English What's New or Shoutouts
            Constraint::Length(1), // Tip
            Constraint::Length(2), // Close button
        ])
        .split(area);

    render_tab_bar(frame, chunks[0], active_tab, accent, &mut state.update_modal_tab_hitboxes);

    let display_ver = if _version_label.trim().is_empty() {
        "v3.2.1"
    } else {
        _version_label.trim()
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            format!("Welcome to Solus {display_ver} — here's what's new for you:"),
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        )))
        .alignment(Alignment::Center),
        chunks[1],
    );

    let mut notes_lines = Vec::new();
    if active_tab == 1 {
        push_shoutouts_section(&mut notes_lines);
    } else {
        let notes = if simple_notes.is_empty() {
            default_current_release_notes()
        } else {
            simple_notes.to_vec()
        };
        push_plain_english_section(&mut notes_lines, &notes, "What's New & Fixed:");
    }
    render_notes_with_gallery(
        frame,
        chunks[2],
        notes_lines,
        scroll,
        accent,
        active_tab == 0,
        state,
    );

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "[Tab / 1-2] Tabs · [←/→] Previews · [j/k / Wheel] Scroll · Settings [s]",
            Style::default().fg(Color::Rgb(150, 155, 175)),
        )))
        .alignment(Alignment::Center),
        chunks[3],
    );

    state.update_modal_action_hitbox = Some(chunks[4]);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " [ Enter / Space / Esc / Click ] Continue ",
                Style::default()
                    .fg(EMERALD)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .alignment(Alignment::Center),
        chunks[4],
    );
}

fn render_failed(frame: &mut Frame, area: Rect, error: &str, accent: Color) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2), // Header
            Constraint::Min(4),    // Error message
            Constraint::Length(2), // Close prompt
        ])
        .split(area);

    let header = Paragraph::new(vec![Line::from(Span::styled(
        "Automatic update could not be completed right now.",
        Style::default().fg(accent).add_modifier(Modifier::BOLD),
    ))])
    .alignment(Alignment::Center);
    frame.render_widget(header, chunks[0]);

    let err_msg = Paragraph::new(vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("Details: {}", error),
            Style::default().fg(Color::Rgb(255, 160, 160)),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Your current Solus installation was not modified.",
            Style::default().fg(Color::Rgb(170, 175, 195)),
        )),
    ])
    .alignment(Alignment::Center)
    .wrap(Wrap { trim: false });
    frame.render_widget(err_msg, chunks[1]);

    let actions = Paragraph::new(vec![Line::from(vec![
        Span::styled("[Enter / Esc] ", Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
        Span::styled("Dismiss", Style::default().fg(Color::Rgb(180, 180, 180))),
    ])])
    .alignment(Alignment::Center);
    frame.render_widget(actions, chunks[2]);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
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
        .split(vert[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::updater::UpdateInfo;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn test_update_modal_shows_plain_english_notes_across_all_phases() {
        let mut state = AppState::new();
        let info = UpdateInfo {
            current_version: "v1.0.7 (4d9ef06)".to_string(),
            latest_version: "v1.0.8 (87f9ca4)".to_string(),
            download_url: "https://example.com/solus".to_string(),
            asset_name: "solus-macos-aarch64".to_string(),
            sha256sums_url: None,
            release_notes: Some("Automated build for commit `87f9ca4`: feat: add auto_fullscreen toggle".to_string()),
            simple_notes: vec![
                "[NEW] Added an Auto-Fullscreen setting in the Control Hub.".to_string(),
                "[FIXED] Episodes stay in your queue until 90% completion.".to_string(),
            ],
            is_homebrew: false,
            install_channel: crate::services::updater::InstallChannel::Standalone,
        };

        // 1. Available phase
        state.open_update_modal(info.clone());
        let mut terminal = Terminal::new(TestBackend::new(140, 42)).unwrap();
        terminal.draw(|f| render_overlay(f, &mut state)).unwrap();
        let avail_text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(avail_text.contains("Update Now"));
        assert!(avail_text.contains("What's New & Fixed:"));
        assert!(!avail_text.contains("Plain English"));
        assert!(avail_text.contains("Auto-Fullscreen"));

        // 2. Downloading phase still displays plain-English notes
        state.update_modal_phase = Some(UpdateModalPhase::Downloading {
            info: Some(info.clone()),
            progress_pct: 64.0,
            speed: "8.2 MB/s".to_string(),
        });
        terminal.draw(|f| render_overlay(f, &mut state)).unwrap();
        let dl_text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(dl_text.contains("64.0%"));
        assert!(dl_text.contains("Episodes stay in your queue until 90% completion"));

        // 3. PostUpdateWelcome phase (Tab 1 What's New + 5-slide preview gallery + Tab 2 Shoutouts)
        state.open_post_update_welcome("v3.2.1".to_string(), default_current_release_notes());
        state.update_modal_tab = 0;
        for (idx, expected) in [
            (0, "Preview 1/5"),
            (1, "Preview 2/5"),
            (2, "Preview 3/5"),
            (3, "Preview 4/5"),
            (4, "Preview 5/5"),
        ] {
            state.update_modal_slide = idx;
            terminal.draw(|f| render_overlay(f, &mut state)).unwrap();
            let welcome_text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
            assert!(welcome_text.contains("Solus Just Got Better! (v3.2.1)"));
            assert!(welcome_text.contains(expected), "missing {expected}");
            assert!(welcome_text.contains("Continue"));
            assert!(state.update_modal_tab_hitboxes[0].is_some());
            assert!(state.update_modal_tab_hitboxes[1].is_some());
            assert!(
                state.update_modal_preview_hitboxes.iter().all(|h| h.is_some()),
                "all 7 preview pager hitboxes should be populated"
            );
        }

        state.update_modal_tab = 1;
        terminal.draw(|f| render_overlay(f, &mut state)).unwrap();
        let shout_text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(shout_text.contains("Community Shoutouts"));
        assert!(shout_text.contains("@AleReb"));
        assert!(shout_text.contains("second contribution"));
    }
}
