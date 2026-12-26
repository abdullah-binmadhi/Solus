//! Detail screen — Pure Ink & Frame distinct Sprout Cinema Grid vs. Savage Pro Split-Deck,
//! plus a dedicated scrollable Synopsis & Info popup (`[i]`).

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
    Frame,
};

use crate::{
    db::cache::Anime,
    state::{AppState, DetailHit, EpisodeViewMode},
    ui::components::cover::HalfblockCover,
};

/// Height of the Detail bottom footer (0 = removed; Back & Help [?] live cleanly in Top Bar).
pub const DETAIL_FOOTER_HEIGHT: u16 = 0;

/// Helper to format miniature progress bar: [━━━━━━────]
pub fn format_mini_bar(pos: f64, dur: f64, width: usize) -> String {
    if dur <= 0.0 || width == 0 {
        return String::new();
    }
    let ratio = (pos / dur).clamp(0.0, 1.0);
    let filled = (ratio * width as f64).round() as usize;
    let unfilled = width.saturating_sub(filled);
    format!("[{}{}]", "━".repeat(filled), "─".repeat(unfilled))
}

/// Centered bounds for the transparent Synopsis & Info popup (`[i]`).
pub fn synopsis_modal_rect(area: Rect) -> Rect {
    let pct_x = if area.width < 92 { 92 } else { 74 };
    let pct_y = if area.height < 28 { 86 } else { 74 };
    let w = ((area.width as u32 * pct_x as u32) / 100).clamp(36.min(area.width as u32), area.width as u32) as u16;
    let h = ((area.height as u32 * pct_y as u32) / 100).clamp(12.min(area.height as u32), area.height as u32) as u16;
    Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    )
}

/// Render the detail screen.
pub fn render(frame: &mut Frame, state: &mut AppState) {
    render_with_image_policy(frame, state, true);
}

/// Render the detail screen while optionally suppressing Kitty image placements
/// (prevents `Clear` overlays like `PlaybackOptions`, `Download`, or `Synopsis` from leaving ghost art).
pub fn render_with_image_policy(frame: &mut Frame, state: &mut AppState, allow_kitty_images: bool) {
    state.detail_hitboxes.clear();
    let Some(anime) = state.selected_anime.clone() else {
        return;
    };
    let show_images = allow_kitty_images
        && !state.is_download_modal_open
        && !state.is_batch_queue_modal_open
        && !state.synopsis_modal_open;

    let full = frame.area();
    state.last_terminal_size = (full.width, full.height);
    let area = state.screen_area.unwrap_or(full);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Pure Ink context top bar with clickable Back & Help [?]
            Constraint::Min(0),    // Full-canvas mode-distinct Detail workspace (0 bottom footer!)
        ])
        .split(area);

    render_top_bar(frame, chunks[0], state, &anime);

    if state.is_sprout_mode() {
        render_sprout_detail(frame, chunks[1], state, &anime, show_images);
    } else {
        render_savage_detail(frame, chunks[1], state, &anime, show_images);
    }

    if state.synopsis_modal_open {
        render_synopsis_modal(frame, state, &anime);
    }
}

/// Top 1-line Pure Ink navigation bar (clickable Back, mode indicator, theme, Help [?]).
fn render_top_bar(frame: &mut Frame, area: Rect, state: &mut AppState, anime: &Anime) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let is_sprout = state.is_sprout_mode();

    let back_label = " ← [Esc] Back ";
    let back_w = crate::ui::bidi::display_width(back_label) as u16;
    state
        .detail_hitboxes
        .push((Rect::new(area.x, area.y, back_w, 1), DetailHit::Back));

    let ctx_label = if is_sprout {
        "◈ Sprout · "
    } else {
        "✦ SAVAGE DETAIL · "
    };
    let ctx_fg = if is_sprout { emerald } else { theme.primary };

    let mut right_items: Vec<(String, Style, Option<DetailHit>)> = Vec::new();
    if is_sprout {
        right_items.push((
            "[p] Quality".to_string(),
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
            Some(DetailHit::OptionsBtn),
        ));
    } else {
        if !state.queue.is_empty() {
            right_items.push((
                format!("◆ Queue:{}", state.queue.len()),
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
                None,
            ));
        }
        let net_fg = match state.network_mode {
            crate::config::NetworkMode::Normal => theme.text_dim,
            crate::config::NetworkMode::CongestedWifi => Color::Rgb(245, 185, 66),
            crate::config::NetworkMode::UltraSaver => Color::Rgb(80, 220, 145),
        };
        if area.width >= 108 {
            right_items.push((
                format!("[{}]", state.network_mode.short_tag()),
                Style::default().fg(net_fg).add_modifier(Modifier::BOLD),
                None,
            ));
            right_items.push((
                format!("◈ {}", theme.name),
                Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
                None,
            ));
        }
    }
    right_items.push((
        "[s] Settings".to_string(),
        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        Some(DetailHit::SettingsBtn),
    ));
    right_items.push((
        "❖ Notes".to_string(),
        Style::default().fg(emerald).add_modifier(Modifier::BOLD),
        Some(DetailHit::NotesBtn),
    ));
    right_items.push((
        "[?]".to_string(),
        Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        Some(DetailHit::HelpBtn),
    ));

    let right_w: u16 = right_items
        .iter()
        .enumerate()
        .map(|(i, (s, _, _))| {
            crate::ui::bidi::display_width(s) as u16 + if i == 0 { 0 } else { 3 }
        })
        .sum::<u16>()
        .saturating_add(1);

    let ctx_w = crate::ui::bidi::display_width(ctx_label) as u16;
    let fixed_left = back_w + 2 + ctx_w;
    let title_budget = area
        .width
        .saturating_sub(fixed_left + right_w + 2)
        .max(8) as usize;
    let clamped_title = crate::ui::bidi::truncate_to_width(anime.display_title(), title_budget);
    let title_w = crate::ui::bidi::display_width(&clamped_title) as u16;

    let mut spans = vec![
        Span::styled(back_label, Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD)),
        Span::raw("  "),
        Span::styled(ctx_label, Style::default().fg(ctx_fg).add_modifier(Modifier::BOLD)),
        Span::styled(clamped_title, Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
    ];

    let used_left = fixed_left + title_w;
    let gap = area.width.saturating_sub(used_left + right_w) as usize;
    if gap > 0 {
        spans.push(Span::raw(" ".repeat(gap)));
    }

    let mut rx = area.x.saturating_add(used_left).saturating_add(gap as u16);
    for (idx, (lbl, style, hit_opt)) in right_items.into_iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" · ", Style::default().fg(theme.divider)));
            rx = rx.saturating_add(3);
        }
        let w = crate::ui::bidi::display_width(&lbl) as u16;
        if let Some(hit) = hit_opt {
            state.detail_hitboxes.push((Rect::new(rx, area.y, w, 1), hit));
        }
        spans.push(Span::styled(lbl, style));
        rx = rx.saturating_add(w);
    }
    spans.push(Span::raw(" "));

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Shared helper to render the anime portrait cover frame (clickable to play immediately).
fn render_cover_frame(
    frame: &mut Frame,
    rect: Rect,
    state: &mut AppState,
    anime: &Anime,
    show_images: bool,
    border_color: Color,
) {
    let cover_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));
    let cover_inner = cover_block.inner(rect);
    frame.render_widget(cover_block, rect);
    state.detail_hitboxes.push((rect, DetailHit::CoverPlay));

    if cover_inner.width == 0 || cover_inner.height == 0 {
        return;
    }

    if show_images && state.has_image_support() {
        if let Some(cover) =
            state.resolve_cover_protocol(anime.id, cover_inner.width, cover_inner.height, 0.15, true)
        {
            frame.render_stateful_widget(crate::ui::components::cover::hd_image_widget(), cover_inner, cover);
            return;
        }
        if state.cover_anime_id == Some(anime.id) {
            let label = if state.cover_failed_anime_id == Some(anime.id) {
                "N/A"
            } else {
                "…"
            };
            frame.render_widget(
                Paragraph::new(label)
                    .style(Style::default().fg(Color::Rgb(160, 160, 180)))
                    .alignment(Alignment::Center),
                cover_inner,
            );
            return;
        }
    }
    frame.render_widget(
        HalfblockCover {
            anime_id: anime.id,
            title: anime.display_title(),
        },
        cover_inner,
    );
}

/// Helper to lay out a single-line row of clickable ink-only buttons and record `DetailHit` rects.
fn render_ink_action_row(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    buttons: Vec<(String, Style, DetailHit)>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mut x = area.x;
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (idx, (lbl, style, hit)) in buttons.into_iter().enumerate() {
        let w = crate::ui::bidi::display_width(&lbl) as u16;
        let gap: u16 = if idx == 0 { 0 } else { 2 };
        if x + gap + w > area.right() {
            break;
        }
        if gap > 0 {
            spans.push(Span::raw("  "));
            x = x.saturating_add(gap);
        }
        state.detail_hitboxes.push((Rect::new(x, area.y, w, 1), hit));
        spans.push(Span::styled(lbl, style));
        x = x.saturating_add(w);
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// ══════════════════════════════════════════════════════════════════════════════
/// A. SPROUT MODE DETAIL — Clean Cinema Card & Airy 2D Visual Episode Tile Grid
/// ══════════════════════════════════════════════════════════════════════════════
fn render_sprout_detail(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    anime: &Anime,
    show_images: bool,
) {
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let header_h: u16 = if area.height >= 22 { 8 } else { 6 };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),        // Hairline top divider
            Constraint::Length(header_h), // Clean Cinema Card (Cover + Curated Meta + Ink Actions)
            Constraint::Length(1),        // Episode Grid header bar
            Constraint::Min(4),           // Spacious 2D Episode Tile Grid (or clean list)
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "─".repeat(chunks[0].width as usize),
            Style::default().fg(theme.border_idle),
        )),
        chunks[0],
    );

    // ── Compact Clean Cinema Header ──────────────────────────────────────────
    let hdr_pad = Rect::new(
        chunks[1].x.saturating_add(2),
        chunks[1].y,
        chunks[1].width.saturating_sub(4),
        chunks[1].height,
    );
    let cover_w = if hdr_pad.width >= 50 { 14 } else { 10 };
    let hcols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(cover_w),
            Constraint::Length(2),
            Constraint::Min(0),
        ])
        .split(hdr_pad);

    render_cover_frame(frame, hcols[0], state, anime, show_images, emerald);

    let meta_area = hcols[2];
    let meta_w = meta_area.width as usize;
    let max_aired = anime.aired_episodes();
    let selected_ep = state.selected_episode.unwrap_or(1);

    let title = anime.display_title();
    let native = anime.title_native.as_deref().unwrap_or("");
    let score = anime
        .score
        .map(|s| format!(" {:.1}", s as f32 / 10.0))
        .unwrap_or_else(|| " N/A".to_string());
    let total_eps_str = anime
        .episodes
        .map(|e| format!("{} Episodes", e))
        .unwrap_or_else(|| format!("{} Episodes", max_aired.max(1)));
    let fmt = anime.format.as_deref().unwrap_or("TV");
    let year = anime.season_year.map(|y| y.to_string()).unwrap_or_default();
    let status = anime.status.as_deref().unwrap_or("Airing");
    let dub_tag = if anime.has_dub() { "Sub + Dub" } else { "Sub Only" };

    // Row 0: Title + Native
    let mut row0 = vec![Span::styled(
        crate::ui::bidi::truncate_to_width(title, meta_w.saturating_sub(4)),
        Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
    )];
    if !native.is_empty()
        && crate::ui::bidi::display_width(title) + crate::ui::bidi::display_width(native) + 5 <= meta_w
    {
        row0.push(Span::styled("  ·  ", Style::default().fg(theme.divider)));
        row0.push(Span::styled(
            native.to_string(),
            Style::default().fg(theme.text_dim).add_modifier(Modifier::ITALIC),
        ));
    }

    // Row 1: Clean human specs
    let row1 = Line::from(vec![
        Span::styled(score, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
        Span::styled("  ·  ", Style::default().fg(theme.divider)),
        Span::styled(total_eps_str, Style::default().fg(theme.text)),
        Span::styled("  ·  ", Style::default().fg(theme.divider)),
        Span::styled(format!("{} {}", fmt, year).trim().to_string(), Style::default().fg(theme.text_dim)),
        Span::styled("  ·  ", Style::default().fg(theme.divider)),
        Span::styled(status.to_string(), Style::default().fg(emerald)),
        Span::styled("  ·  ", Style::default().fg(theme.divider)),
        Span::styled(dub_tag, Style::default().fg(theme.text_dim)),
    ]);

    // Row 2: Max 4 curated genres (no 22-tag wall!)
    let genres_curated: Vec<String> = anime.genre_list().into_iter().take(4).collect();
    let row2 = Line::from(Span::styled(
        crate::ui::bidi::truncate_to_width(&genres_curated.join("  ·  "), meta_w),
        Style::default().fg(emerald),
    ));

    // Row 3: 1-line teaser + clickable `[i] Read Synopsis ▸`
    let syn_link = " [i] Read Synopsis ▸";
    let syn_link_w = crate::ui::bidi::display_width(syn_link);
    let raw_desc = anime.description.as_deref().unwrap_or("No synopsis available.");
    let cleaned = crate::services::tailored::clean_synopsis_single_line(raw_desc);
    let teaser_budget = meta_w.saturating_sub(syn_link_w + 3);
    let teaser = if teaser_budget >= 16 {
        format!("\"{}\"", crate::ui::bidi::truncate_to_width(&cleaned, teaser_budget))
    } else {
        String::new()
    };
    let teaser_w = crate::ui::bidi::display_width(&teaser) as u16;
    if meta_area.height >= 4 {
        state.detail_hitboxes.push((
            Rect::new(
                meta_area.x.saturating_add(teaser_w),
                meta_area.y.saturating_add(3),
                syn_link_w as u16,
                1,
            ),
            DetailHit::SynopsisBtn,
        ));
    }
    let row3 = Line::from(vec![
        Span::styled(teaser, Style::default().fg(theme.text_dim)),
        Span::styled(syn_link, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
    ]);

    let info_h = meta_area.height.saturating_sub(2);
    frame.render_widget(
        Paragraph::new(vec![Line::from(row0), row1, row2, row3]),
        Rect::new(meta_area.x, meta_area.y, meta_area.width, info_h),
    );

    // Bottom Action Row inside Header (Pure Ink clickable buttons)
    let play_lbl = if selected_ep > max_aired {
        format!("[ 󰌾 Ep {} Unaired ]", selected_ep)
    } else {
        format!("[  Play Ep {} ]", selected_ep)
    };
    let wl_lbl = if state.in_watchlist {
        "[ 󰄬 In Watchlist ]".to_string()
    } else {
        "[ + Watchlist ]".to_string()
    };
    let action_y = meta_area.bottom().saturating_sub(1);
    render_ink_action_row(
        frame,
        Rect::new(meta_area.x, action_y, meta_area.width, 1),
        state,
        vec![
            (play_lbl, Style::default().fg(Color::White).add_modifier(Modifier::BOLD), DetailHit::PlayBtn),
            (wl_lbl, Style::default().fg(emerald).add_modifier(Modifier::BOLD), DetailHit::WatchlistBtn),
            ("[p] Audio & Quality".to_string(), Style::default().fg(theme.secondary), DetailHit::OptionsBtn),
            ("[D] Download".to_string(), Style::default().fg(theme.text), DetailHit::DownloadBtn),
            ("[i] Synopsis".to_string(), Style::default().fg(theme.primary), DetailHit::SynopsisBtn),
        ],
    );

    // ── Episode Section Header ───────────────────────────────────────────────
    let total_items = state.episode_list.len();
    let mode_lbl = match state.episode_view_mode {
        EpisodeViewMode::Split => "[v] List View",
        EpisodeViewMode::List => "[v] Tile Grid",
    };
    let left_ep = format!("  ──  Episodes ({}) ", total_items);
    let right_ep = format!(" {}  ·  [ {}/{} ] ──  ", mode_lbl, selected_ep.min(total_items as u32), total_items);
    let mode_lbl_w = crate::ui::bidi::display_width(mode_lbl) as u16;
    let right_ep_w = crate::ui::bidi::display_width(&right_ep) as u16;
    let sep_n = (chunks[2].width as usize)
        .saturating_sub(crate::ui::bidi::display_width(&left_ep) + right_ep_w as usize);
    let mode_x = chunks[2].right().saturating_sub(right_ep_w).saturating_add(1);
    state
        .detail_hitboxes
        .push((Rect::new(mode_x, chunks[2].y, mode_lbl_w, 1), DetailHit::ToggleEpisodeView));

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(left_ep, Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled("─".repeat(sep_n), Style::default().fg(theme.divider)),
            Span::styled(format!(" {} ", mode_lbl), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("·  [ {}/{} ] ──  ", selected_ep.min(total_items as u32), total_items),
                Style::default().fg(theme.text_dim),
            ),
        ])),
        chunks[2],
    );

    // ── Episode Selector Body (2D Visual Tile Grid or Clean Single-Column List) ──
    if state.episode_list.is_empty() {
        frame.render_widget(
            Paragraph::new("No episodes available yet.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim)),
            chunks[3],
        );
        return;
    }

    if state.episode_view_mode == EpisodeViewMode::List {
        render_sprout_clean_list(frame, chunks[3], state, anime);
    } else {
        render_sprout_episode_grid(frame, chunks[3], state, anime);
    }
}

/// Sprout 2D Visual Episode Tile Grid: airy rounded cards (3 cols wide / 2 cols medium), 0 jargon.
fn render_sprout_episode_grid(frame: &mut Frame, area: Rect, state: &mut AppState, anime: &Anime) {
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let max_aired = anime.aired_episodes();
    let selected_ep = state.selected_episode.unwrap_or(1);

    let grid_area = Rect::new(
        area.x.saturating_add(2),
        area.y,
        area.width.saturating_sub(4),
        area.height,
    );
    let has_sb = area.width >= 44;
    let usable_w = grid_area.width.saturating_sub(if has_sb { 2 } else { 0 });

    let cols: usize = if usable_w >= 112 {
        3
    } else if usable_w >= 68 {
        2
    } else {
        1
    };
    state.sprout_ep_grid_cols = cols;

    let col_gap: u16 = 2;
    let total_gaps = (cols.saturating_sub(1) as u16) * col_gap;
    let tile_w = (usable_w.saturating_sub(total_gaps) / cols as u16).max(20);
    let tile_h: u16 = 4;
    let vis_rows = (grid_area.height / tile_h).max(1) as usize;

    let total_items = state.episode_list.len();
    let total_rows = total_items.div_ceil(cols);
    let cur_idx = state
        .episode_list
        .iter()
        .position(|&e| e == selected_ep)
        .unwrap_or(0);
    let cur_row = cur_idx / cols;

    let mut scroll_row = state.episode_offset / cols;
    if cur_row < scroll_row {
        scroll_row = cur_row;
    } else if cur_row >= scroll_row + vis_rows {
        scroll_row = cur_row + 1 - vis_rows;
    }
    scroll_row = scroll_row.min(total_rows.saturating_sub(vis_rows));
    state.episode_offset = scroll_row * cols;

    let start_idx = scroll_row * cols;
    let end_idx = (start_idx + vis_rows * cols).min(total_items);
    let slice: Vec<u32> = state.episode_list[start_idx..end_idx].to_vec();

    for (slot, ep) in slice.into_iter().enumerate() {
        let r = slot / cols;
        let c = slot % cols;
        let x = grid_area.x + (c as u16) * (tile_w + col_gap);
        let y = grid_area.y + (r as u16) * tile_h;
        if y + tile_h > grid_area.bottom() || x + tile_w > grid_area.right() {
            continue;
        }
        let tile_rect = Rect::new(x, y, tile_w, tile_h);
        let is_sel = ep == selected_ep;
        let is_aired = ep <= max_aired;
        let is_watched = state.watched_episodes.contains(&ep);
        let is_offline = state.offline_episodes.contains_key(&ep);

        state.detail_hitboxes.push((tile_rect, DetailHit::Episode(ep)));
        state.ui_hitboxes.push((
            tile_rect,
            crate::state::ContextTarget::DetailEpisode {
                anime: anime.clone(),
                episode: ep,
            },
        ));

        let border_col = if is_sel {
            emerald
        } else if !is_aired {
            theme.divider
        } else {
            theme.border_idle
        };

        let header_badge = if is_sel {
            format!(" ▸ E{:02} · PLAY ", ep)
        } else if is_watched {
            format!(" 󰄬 E{:02} ", ep)
        } else if !is_aired {
            format!(" 󰌾 E{:02} ", ep)
        } else {
            format!(" E{:02} ", ep)
        };
        let header_fg = if is_sel {
            emerald
        } else if is_watched {
            Color::Rgb(110, 210, 145)
        } else if !is_aired {
            theme.text_dim
        } else {
            theme.text
        };

        let blk = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_col))
            .title(Span::styled(
                header_badge,
                Style::default()
                    .fg(header_fg)
                    .add_modifier(if is_sel || is_watched { Modifier::BOLD } else { Modifier::empty() }),
            ));
        let inner = blk.inner(tile_rect);
        frame.render_widget(blk, tile_rect);

        let ep_title = state
            .episode_titles
            .get(&ep)
            .cloned()
            .unwrap_or_else(|| format!("Episode {}", ep));
        let title_fit = truncate_queue_title(&ep_title, inner.width.saturating_sub(2) as usize);

        let status_line = if !is_aired {
            Line::from(Span::styled(" Unaired", Style::default().fg(theme.text_dim)))
        } else if let Some(&(pos, dur)) = state.anime_progress.get(&ep) {
            if dur > 0.0 && pos > 5.0 && pos / dur < 0.85 {
                let bar = format_mini_bar(pos, dur, 8);
                Line::from(Span::styled(
                    format!(" {} {:02}:{:02}", bar, (pos as u64) / 60, (pos as u64) % 60),
                    Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
                ))
            } else if is_watched {
                Line::from(Span::styled(" Watched · 24m", Style::default().fg(emerald)))
            } else {
                Line::from(Span::styled(" Ready · 24m", Style::default().fg(theme.text_dim)))
            }
        } else if is_offline {
            Line::from(Span::styled(" 󰇚 Offline · 24m", Style::default().fg(emerald)))
        } else if is_watched {
            Line::from(Span::styled(" Watched · 24m", Style::default().fg(Color::Rgb(110, 210, 145))))
        } else {
            Line::from(Span::styled(" Ready · 24m", Style::default().fg(theme.text_dim)))
        };

        let line0 = Line::from(Span::styled(
            format!(" {}", title_fit),
            Style::default()
                .fg(if is_sel { Color::White } else if !is_aired { theme.text_dim } else { theme.text })
                .add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }),
        ));
        frame.render_widget(Paragraph::new(vec![line0, status_line]), inner);
    }

    // Subtle right-edge scrollbar
    if has_sb && total_rows > vis_rows && grid_area.height >= 4 {
        let sb_x = area.right().saturating_sub(2);
        let sb_h = grid_area.height as usize;
        let thumb_h = ((sb_h * vis_rows) / total_rows.max(1)).clamp(2, sb_h);
        let max_scroll = total_rows.saturating_sub(vis_rows).max(1);
        let thumb_top = (scroll_row * sb_h.saturating_sub(thumb_h)) / max_scroll;
        let mut sb_lines = Vec::with_capacity(sb_h);
        for ry in 0..sb_h {
            if ry >= thumb_top && ry < thumb_top + thumb_h {
                sb_lines.push(Line::from(Span::styled("█", Style::default().fg(emerald))));
            } else {
                sb_lines.push(Line::from(Span::styled("│", Style::default().fg(theme.border_idle))));
            }
        }
        frame.render_widget(
            Paragraph::new(sb_lines),
            Rect::new(sb_x, grid_area.y, 1, grid_area.height),
        );
    }
}

/// Clean minimalist 1-column episode list for Sprout mode (`[v]` toggle).
fn render_sprout_clean_list(frame: &mut Frame, area: Rect, state: &mut AppState, anime: &Anime) {
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let max_aired = anime.aired_episodes();
    let selected_ep = state.selected_episode.unwrap_or(1);
    state.sprout_ep_grid_cols = 1;

    let list_area = Rect::new(
        area.x.saturating_add(2),
        area.y,
        area.width.saturating_sub(4),
        area.height,
    );
    let vis_rows = list_area.height as usize;
    let total_items = state.episode_list.len();
    let cur_idx = state.episode_list.iter().position(|&e| e == selected_ep).unwrap_or(0);
    if cur_idx < state.episode_offset {
        state.episode_offset = cur_idx;
    } else if cur_idx >= state.episode_offset + vis_rows {
        state.episode_offset = cur_idx + 1 - vis_rows.max(1);
    }
    let end_idx = (state.episode_offset + vis_rows).min(total_items);
    let visible: Vec<u32> = state.episode_list[state.episode_offset..end_idx].to_vec();

    let mut lines = Vec::with_capacity(visible.len());
    for (idx, ep) in visible.into_iter().enumerate() {
        let row_rect = Rect::new(list_area.x, list_area.y + idx as u16, list_area.width, 1);
        state.detail_hitboxes.push((row_rect, DetailHit::Episode(ep)));
        state.ui_hitboxes.push((
            row_rect,
            crate::state::ContextTarget::DetailEpisode {
                anime: anime.clone(),
                episode: ep,
            },
        ));
        let is_sel = ep == selected_ep;
        let is_aired = ep <= max_aired;
        let is_watched = state.watched_episodes.contains(&ep);
        let default_title = format!("Episode {}", ep);
        let ep_title = state.episode_titles.get(&ep).unwrap_or(&default_title);
        let title_budget = (list_area.width as usize).saturating_sub(24).max(12);
        let fit_title = truncate_queue_title(ep_title, title_budget);
        let status = if !is_aired {
            "Unaired"
        } else if is_watched {
            "󰄬 Watched"
        } else {
            "24m"
        };
        lines.push(Line::from(vec![
            Span::styled(
                if is_sel { " ▸ " } else { "   " },
                Style::default().fg(emerald).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("E{:02}  ", ep),
                Style::default()
                    .fg(if is_sel { emerald } else { theme.text_dim })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:<width$}", fit_title, width = title_budget),
                Style::default()
                    .fg(if is_sel { Color::White } else if !is_aired { theme.text_dim } else { theme.text })
                    .add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }),
            ),
            Span::styled(
                format!("  {}", status),
                Style::default().fg(if is_watched { emerald } else { theme.text_dim }),
            ),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), list_area);
}

/// ══════════════════════════════════════════════════════════════════════════════
/// B. SAVAGE MODE DETAIL — Pro Studio Split-Deck + Live Telemetry & Related Rail
/// ══════════════════════════════════════════════════════════════════════════════
fn render_savage_detail(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    anime: &Anime,
    show_images: bool,
) {
    let header_h: u16 = if area.height >= 26 { 8 } else { 6 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h), // Compact Pro Series Overview + Right Telemetry Pillar
            Constraint::Min(8),           // Expansive 2-Column Split-Deck (or Pure Ink List)
        ])
        .split(area);

    render_savage_overview_header(frame, chunks[0], state, anime, show_images);

    match state.episode_view_mode {
        EpisodeViewMode::List => render_netflix_list(frame, chunks[1], state, anime, show_images),
        EpisodeViewMode::Split => render_netflix_split(frame, chunks[1], state, anime, show_images),
    }
}

/// Compact 8-row Savage Series Overview + Live Telemetry Pillar (mirrors Savage Home's visual language).
fn render_savage_overview_header(
    frame: &mut Frame,
    area: Rect,
    state: &mut AppState,
    anime: &Anime,
    show_images: bool,
) {
    let theme = state.theme();
    let emerald = Color::Rgb(80, 250, 123);
    let show_hud = area.width >= 108 && area.height >= 7;

    let mut outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary))
        .title(Span::styled(
            " ✦ SERIES OVERVIEW ",
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
        ));
    if show_hud {
        outer = outer.title(
            Line::from(Span::styled(
                " ◈ TELEMETRY ",
                Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD),
            ))
            .alignment(Alignment::Right),
        );
    }
    let inner = outer.inner(area);
    frame.render_widget(outer, area);
    if inner.width < 24 || inner.height < 3 {
        return;
    }

    let cols = if show_hud {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(12), // Compact clickable Kitty portrait cover
                Constraint::Length(1),
                Constraint::Min(0),     // Editorial specs + curated genres + clickable Pro Action Bar
                Constraint::Length(31), // Right Telemetry Pillar
            ])
            .split(inner)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(12),
                Constraint::Length(1),
                Constraint::Min(0),
            ])
            .split(inner)
    };

    render_cover_frame(frame, cols[0], state, anime, show_images, theme.border_idle);

    // ── Center Metadata Zone ─────────────────────────────────────────────────
    let center = cols[2];
    let center_w = center.width as usize;
    let max_aired = anime.aired_episodes();
    let selected_ep = state.selected_episode.unwrap_or(1);
    let title = anime.display_title();
    let native = anime.title_native.as_deref().unwrap_or("");
    let fmt = anime.format.as_deref().unwrap_or("TV");
    let season = anime.season.as_deref().unwrap_or("");
    let year = anime.season_year.map(|y| y.to_string()).unwrap_or_else(|| "?".to_string());
    let status = anime.status.as_deref().unwrap_or("UNKNOWN");
    let dub_tag = if anime.has_dub() { "SUB + DUB" } else { "SUB ONLY" };
    let eps_str = anime
        .episodes
        .map(|e| format!("{} EPS", e))
        .unwrap_or_else(|| format!("{} EPS", max_aired));

    let mut row0 = vec![Span::styled(
        crate::ui::bidi::truncate_to_width(title, center_w.saturating_sub(4)),
        Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
    )];
    if !native.is_empty()
        && crate::ui::bidi::display_width(title) + crate::ui::bidi::display_width(native) + 5 <= center_w
    {
        row0.push(Span::styled("  ·  ", Style::default().fg(theme.divider)));
        row0.push(Span::styled(
            native.to_string(),
            Style::default().fg(theme.text_dim).add_modifier(Modifier::ITALIC),
        ));
    }
    if let Some(origin) = state.detail_origin_title.as_deref() {
        let tag = format!("  (from {})", origin);
        if crate::ui::bidi::display_width(title) + crate::ui::bidi::display_width(&tag) + 4 <= center_w {
            row0.push(Span::styled(tag, Style::default().fg(theme.secondary)));
        }
    }

    let season_year = if season.is_empty() {
        year
    } else {
        format!("{} {}", season, year)
    };
    let row1 = Line::from(vec![
        Span::styled(format!("{} · {} · {} · {} · {}", fmt, season_year, eps_str, status, dub_tag), Style::default().fg(theme.text_dim)),
    ]);

    // Curated max-6 genres + overflow tag count
    let all_genres = anime.genre_list();
    let shown_genres: Vec<String> = all_genres.iter().take(6).cloned().collect();
    let hidden_count = all_genres.len().saturating_sub(6);
    let mut row2_spans = vec![Span::styled(
        crate::ui::bidi::truncate_to_width(&shown_genres.join(" · "), center_w.saturating_sub(14)),
        Style::default().fg(theme.primary),
    )];
    if hidden_count > 0 {
        row2_spans.push(Span::styled(
            format!("  [+{} tags]", hidden_count),
            Style::default().fg(theme.text_dim),
        ));
    }

    // Row 3: 1-line teaser + clickable `[i] Full Synopsis ▸`
    let syn_link = " [i] Synopsis ▸";
    let syn_link_w = crate::ui::bidi::display_width(syn_link);
    let raw_desc = anime.description.as_deref().unwrap_or("No synopsis available.");
    let cleaned = crate::services::tailored::clean_synopsis_single_line(raw_desc);
    let teaser_budget = center_w.saturating_sub(syn_link_w + 3);
    let teaser = if teaser_budget >= 16 {
        format!("\"{}\"", crate::ui::bidi::truncate_to_width(&cleaned, teaser_budget))
    } else {
        String::new()
    };
    let teaser_w = crate::ui::bidi::display_width(&teaser) as u16;
    if center.height >= 4 {
        state.detail_hitboxes.push((
            Rect::new(
                center.x.saturating_add(teaser_w),
                center.y.saturating_add(3),
                syn_link_w as u16,
                1,
            ),
            DetailHit::SynopsisBtn,
        ));
    }
    let row3 = Line::from(vec![
        Span::styled(teaser, Style::default().fg(theme.text_dim)),
        Span::styled(syn_link, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
    ]);

    let mut center_lines = vec![Line::from(row0), row1, Line::from(row2_spans), row3];
    if center.height >= 6 {
        if let Some(status_line) = state
            .now_playing
            .as_deref()
            .or(state.last_played.as_deref())
            .filter(|_| state.last_played_anime_id == Some(anime.id))
        {
            center_lines.push(Line::from(vec![
                Span::styled("󰐊 Live: ", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
                Span::styled(
                    crate::ui::bidi::truncate_to_width(status_line, center_w.saturating_sub(9)),
                    Style::default().fg(theme.text_dim),
                ),
            ]));
        } else {
            center_lines.push(Line::from(""));
        }
    }
    frame.render_widget(
        Paragraph::new(center_lines),
        Rect::new(center.x, center.y, center.width, center.height.saturating_sub(1)),
    );

    // Bottom row of center zone: Clickable Pure Ink Pro Action Bar
    let play_label = match selected_ep {
        ep if ep > max_aired => format!("[ 󰌾 Locked E{} ]", ep),
        1 => "[  Start E1 ]".to_string(),
        ep => format!("[  Play E{} ]", ep),
    };
    let wl_label = if state.in_watchlist {
        "[ 󰄬 Watchlist ]".to_string()
    } else {
        "[ + Watchlist ]".to_string()
    };
    render_ink_action_row(
        frame,
        Rect::new(center.x, center.bottom().saturating_sub(1), center.width, 1),
        state,
        vec![
            (play_label, Style::default().fg(Color::White).add_modifier(Modifier::BOLD), DetailHit::PlayBtn),
            (wl_label, Style::default().fg(if state.in_watchlist { emerald } else { theme.accent }).add_modifier(Modifier::BOLD), DetailHit::WatchlistBtn),
            ("[e] +Queue".to_string(), Style::default().fg(emerald), DetailHit::QueueBtn),
            ("[E] Batch".to_string(), Style::default().fg(theme.secondary), DetailHit::BatchBtn),
            ("[p] Options".to_string(), Style::default().fg(theme.primary), DetailHit::OptionsBtn),
            ("[D] DL".to_string(), Style::default().fg(theme.text), DetailHit::DownloadBtn),
            ("[c] Cast".to_string(), Style::default().fg(theme.text_dim), DetailHit::CastBtn),
        ],
    );

    // ── Right Telemetry Pillar ───────────────────────────────────────────────
    if show_hud {
        let hud_blk = Block::default()
            .borders(Borders::LEFT)
            .border_style(Style::default().fg(theme.divider));
        let hud_inner = hud_blk.inner(cols[3]);
        frame.render_widget(hud_blk, cols[3]);

        let score_val = anime.score.map(|s| s as f32 / 10.0);
        let score_s = score_val.map(|v| format!(" {:.1}", v)).unwrap_or_else(|| " N/A".to_string());
        let score_fill = score_val.map(|v| ((v / 10.0) * 10.0).round() as usize).unwrap_or(0).min(10);

        let total_eps = anime.episodes.unwrap_or(max_aired as i64).max(1) as usize;
        let watched_cnt = state.watched_episodes.len();
        let watch_fill = ((watched_cnt as f32 / total_eps as f32).clamp(0.0, 1.0) * 10.0).round() as usize;
        let shader_tag = match state.anime4k_mode {
            crate::config::Anime4KMode::Off => "A4K:Off",
            crate::config::Anime4KMode::Balanced => "A4K:2x",
            crate::config::Anime4KMode::Ultra => "A4K:4K",
        };
        let is_watched = state.watched_episodes.contains(&selected_ep);
        let watch_toggle_lbl = if is_watched { "[w] Unwatch" } else { "[w] Watched" };
        let view_toggle_lbl = match state.episode_view_mode {
            EpisodeViewMode::Split => "[v] List",
            EpisodeViewMode::List => "[v] Split",
        };

        let hud_lines = vec![
            Line::from(vec![
                Span::styled(" SCORE ", Style::default().fg(theme.text_dim)),
                Span::styled(format!("{:<6} ", score_s), Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled("█".repeat(score_fill), Style::default().fg(theme.accent)),
                Span::styled("░".repeat(10usize.saturating_sub(score_fill)), Style::default().fg(theme.divider)),
            ]),
            Line::from(vec![
                Span::styled(" WATCH ", Style::default().fg(theme.text_dim)),
                Span::styled(format!("{:>2}/{:<3} ", watched_cnt, total_eps), Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled("█".repeat(watch_fill.min(10)), Style::default().fg(theme.primary)),
                Span::styled("░".repeat(10usize.saturating_sub(watch_fill.min(10))), Style::default().fg(theme.divider)),
            ]),
            Line::from(vec![
                Span::styled(" STREAM ", Style::default().fg(theme.text_dim)),
                Span::styled("1080p", Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                Span::styled(" · ", Style::default().fg(theme.divider)),
                Span::styled(shader_tag, Style::default().fg(theme.secondary)),
            ]),
            Line::from(vec![
                Span::styled(" NET    ", Style::default().fg(theme.text_dim)),
                Span::styled(state.network_mode.short_tag(), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            ]),
        ];
        frame.render_widget(
            Paragraph::new(hud_lines),
            Rect::new(hud_inner.x, hud_inner.y, hud_inner.width, hud_inner.height.saturating_sub(1)),
        );

        let hud_btn_y = hud_inner.bottom().saturating_sub(1);
        render_ink_action_row(
            frame,
            Rect::new(hud_inner.x.saturating_add(1), hud_btn_y, hud_inner.width.saturating_sub(1), 1),
            state,
            vec![
                (watch_toggle_lbl.to_string(), Style::default().fg(emerald), DetailHit::MarkWatchedBtn),
                (view_toggle_lbl.to_string(), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD), DetailHit::ToggleEpisodeView),
            ],
        );
    }
}

/// ══════════════════════════════════════════════════════════════════════════════
/// C. TRANSPARENT SCROLLABLE SYNOPSIS & INFO POPUP (`[i]` Key or Click)
/// ══════════════════════════════════════════════════════════════════════════════
fn render_synopsis_modal(frame: &mut Frame, state: &mut AppState, anime: &Anime) {
    let modal = synopsis_modal_rect(frame.area());
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let accent = if state.is_sprout_mode() { emerald } else { theme.primary };

    frame.render_widget(Clear, modal);

    let title_hdr = format!(
        " ◈ SYNOPSIS & INFO · {} ",
        crate::ui::bidi::truncate_to_width(anime.display_title(), modal.width.saturating_sub(26) as usize)
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .title(Span::styled(
            title_hdr,
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    if inner.width < 20 || inner.height < 6 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Title + Specs + Divider
            Constraint::Min(3),    // Scrollable Synopsis + Full Genres/Tags
            Constraint::Length(1), // Footer scroll/close hints
        ])
        .split(inner);

    let native = anime.title_native.as_deref().unwrap_or("");
    let score = anime.score.map(|s| format!(" {:.1}", s as f32 / 10.0)).unwrap_or_else(|| " N/A".to_string());
    let fmt = anime.format.as_deref().unwrap_or("TV");
    let season = anime.season.as_deref().unwrap_or("");
    let year = anime.season_year.map(|y| y.to_string()).unwrap_or_else(|| "?".to_string());
    let eps = anime.episodes.map(|e| format!("{e} EPS")).unwrap_or_else(|| "? EPS".to_string());
    let status = anime.status.as_deref().unwrap_or("UNKNOWN");
    let dub = if anime.has_dub() { "Sub + Dub" } else { "Sub Only" };

    let mut hdr_row0 = vec![
        Span::raw(" "),
        Span::styled(
            crate::ui::bidi::truncate_to_width(anime.display_title(), inner.width.saturating_sub(4) as usize),
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ),
    ];
    if !native.is_empty()
        && crate::ui::bidi::display_width(anime.display_title()) + crate::ui::bidi::display_width(native) + 6 <= inner.width as usize
    {
        hdr_row0.push(Span::styled("  ·  ", Style::default().fg(theme.divider)));
        hdr_row0.push(Span::styled(
            native.to_string(),
            Style::default().fg(theme.text_dim).add_modifier(Modifier::ITALIC),
        ));
    }
    let hdr_lines = vec![
        Line::from(hdr_row0),
        Line::from(vec![
            Span::raw(" "),
            Span::styled(score, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("  ·  {}  ·  {} {}  ·  {}  ·  {}  ·  {}", fmt, season, year, eps, status, dub),
                Style::default().fg(theme.text_dim),
            ),
        ]),
        Line::from(Span::styled(
            format!(" {}", "─".repeat(inner.width.saturating_sub(2) as usize)),
            Style::default().fg(theme.divider),
        )),
    ];
    frame.render_widget(Paragraph::new(hdr_lines), chunks[0]);

    // Build cleanly wrapped scrollable lines so scroll bounds are exact
    let text_w = chunks[1].width.saturating_sub(4) as usize;
    let raw_desc = anime.description.as_deref().unwrap_or("No synopsis available.");
    let cleaned = crate::services::tailored::clean_synopsis_single_line(raw_desc);
    let full_syn = if cleaned.len() >= 180 {
        cleaned
    } else {
        compose_anime_synopsis(anime, 1400)
    };

    let mut body_lines: Vec<Line<'static>> = Vec::new();
    for line_str in crate::ui::bidi::wrap_words_width(&full_syn, text_w.max(20)) {
        body_lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(line_str, Style::default().fg(theme.text)),
        ]));
    }
    body_lines.push(Line::from(""));
    body_lines.push(Line::from(Span::styled(
        " ── Genres & Tags ──",
        Style::default().fg(accent).add_modifier(Modifier::BOLD),
    )));
    let all_genres = anime.genre_list().join("  ·  ");
    for g_line in crate::ui::bidi::wrap_words_width(&all_genres, text_w.max(20)) {
        body_lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(g_line, Style::default().fg(theme.accent)),
        ]));
    }

    let vis_h = chunks[1].height as usize;
    let max_scroll = body_lines.len().saturating_sub(vis_h) as u16;
    state.synopsis_max_scroll = max_scroll;
    state.synopsis_scroll = state.synopsis_scroll.min(max_scroll);

    let body_rect = Rect::new(chunks[1].x, chunks[1].y, chunks[1].width.saturating_sub(2), chunks[1].height);
    frame.render_widget(
        Paragraph::new(body_lines).scroll((state.synopsis_scroll, 0)),
        body_rect,
    );

    if max_scroll > 0 && vis_h >= 3 {
        let sb_x = chunks[1].right().saturating_sub(1);
        let total = vis_h + max_scroll as usize;
        let thumb_h = ((vis_h * vis_h) / total.max(1)).clamp(1, vis_h);
        let thumb_top = (state.synopsis_scroll as usize * vis_h.saturating_sub(thumb_h)) / max_scroll as usize;
        let mut sb = Vec::with_capacity(vis_h);
        for ry in 0..vis_h {
            if ry >= thumb_top && ry < thumb_top + thumb_h {
                sb.push(Line::from(Span::styled("█", Style::default().fg(accent))));
            } else {
                sb.push(Line::from(Span::styled("│", Style::default().fg(theme.border_idle))));
            }
        }
        frame.render_widget(Paragraph::new(sb), Rect::new(sb_x, chunks[1].y, 1, chunks[1].height));
    }

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[↑/↓ / Wheel]", Style::default().fg(accent).add_modifier(Modifier::BOLD)),
            Span::styled(" Scroll   ", Style::default().fg(theme.text_dim)),
            Span::styled("[i / Esc / Click outside]", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(" Close", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center),
        chunks[2],
    );
}

/// Render an episode's 16:9 thumbnail (or lazy fallback banner) inside `thumb_area`,
/// rebuilding cached image protocols when widget geometry changes or protocols were invalidated.
fn render_episode_thumbnail_slot(
    frame: &mut Frame,
    state: &mut AppState,
    ep: u32,
    thumb_area: Rect,
    show_images: bool,
) -> bool {
    if !show_images || !state.has_image_support() || thumb_area.width == 0 || thumb_area.height == 0 {
        return false;
    }

    let font_size = state.picker.map(|p| p.font_size).unwrap_or((12, 24));
    let geo_key = (thumb_area.width, thumb_area.height, font_size.0, font_size.1);
    if state.thumbnail_geometry_key != Some(geo_key) {
        state.thumbnail_geometry_key = Some(geo_key);
        if let Some(picker) = state.picker {
            let raw_eps: Vec<(u32, image::DynamicImage)> = state
                .episode_raw_thumbnails
                .iter()
                .map(|(&ep_k, img)| (ep_k, img.clone()))
                .collect();
            for (ep_k, raw) in raw_eps {
                let prepared = crate::ui::components::cover::scale_to_frame_cover(
                    raw,
                    thumb_area.width,
                    thumb_area.height,
                    picker.font_size,
                    0.20,
                );
                state.episode_thumbnails.insert(
                    ep_k,
                    crate::ui::components::cover::build_stateful_protocol(picker, prepared),
                );
            }
            state.episode_fallback_thumbnails.clear();
        }
    }

    if !state.episode_thumbnails.contains_key(&ep) {
        if let (Some(picker), Some(raw)) = (state.picker, state.episode_raw_thumbnails.get(&ep).cloned()) {
            let prepared = crate::ui::components::cover::scale_to_frame_cover(
                raw,
                thumb_area.width,
                thumb_area.height,
                picker.font_size,
                0.20,
            );
            state.episode_thumbnails.insert(
                ep,
                crate::ui::components::cover::build_stateful_protocol(picker, prepared),
            );
        }
    }

    if let Some(thumb) = state.episode_thumbnails.get_mut(&ep) {
        frame.render_stateful_widget(
            crate::ui::components::cover::hd_image_widget(),
            thumb_area,
            thumb,
        );
        return true;
    }

    if !state.episode_fallback_thumbnails.contains_key(&ep) {
        let fallback_src = state
            .current_card_img
            .clone()
            .or_else(|| {
                state
                    .selected_anime
                    .as_ref()
                    .and_then(|a| state.cover_raw_cache.get(&a.id))
                    .cloned()
            });
        if let (Some(picker), Some(raw_fb)) = (state.picker, fallback_src) {
            let prepared = crate::ui::components::cover::scale_to_frame_cover(
                raw_fb,
                thumb_area.width,
                thumb_area.height,
                picker.font_size,
                0.20,
            );
            let proto = crate::ui::components::cover::build_stateful_protocol(picker, prepared);
            state.episode_fallback_thumbnails.insert(ep, proto);
        }
    }
    if let Some(fallback_thumb) = state.episode_fallback_thumbnails.get_mut(&ep) {
        frame.render_stateful_widget(
            crate::ui::components::cover::hd_image_widget(),
            thumb_area,
            fallback_thumb,
        );
        return true;
    }

    false
}

/// Option 1: Pure Ink Vertical Episode List (Savage `[v]` alternate view).
fn render_netflix_list(frame: &mut Frame, area: Rect, state: &mut AppState, anime: &Anime, show_images: bool) {
    let theme = state.theme();
    let max_aired = anime.aired_episodes();
    let total_eps = anime.episodes.map(|e| e as u32).unwrap_or(max_aired);
    let selected_ep = state.selected_episode.unwrap_or(1);

    let title_span = Line::from(vec![
        Span::styled(
            " 󰗃 Episodes ",
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("[ {} Available · {} Total ]  ", max_aired, total_eps),
            Style::default().fg(theme.text_dim),
        ),
        Span::styled(
            "[v] Split-Deck View",
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
        ),
    ]);

    let outer_block = Block::default()
        .title(title_span)
        .borders(Borders::TOP)
        .border_style(Style::default().fg(theme.divider));

    let inner = outer_block.inner(area);
    frame.render_widget(outer_block, area);

    if state.episode_list.is_empty() {
        let msg = Paragraph::new("No episode data available.")
            .style(Style::default().fg(theme.text_dim));
        frame.render_widget(msg, inner);
        return;
    }

    let card_height: u16 = if inner.height >= 21 { 7 } else if inner.height >= 14 { 6 } else { 5 };
    let visible_cards = (inner.height / card_height).max(1) as usize;
    let total_items = state.episode_list.len();

    let ep_idx = (selected_ep.saturating_sub(1)) as usize;
    if ep_idx < state.episode_offset {
        state.episode_offset = ep_idx;
    } else if ep_idx >= state.episode_offset + visible_cards {
        state.episode_offset = ep_idx.saturating_sub(visible_cards - 1);
    }

    let end_idx = (state.episode_offset + visible_cards).min(total_items);
    let mut current_y = inner.y;
    let visible_eps: Vec<u32> = state.episode_list[state.episode_offset..end_idx].to_vec();
    for ep in visible_eps {
        if current_y + card_height > inner.y + inner.height {
            break;
        }
        let is_selected = ep == selected_ep;
        let is_aired = ep <= max_aired;
        let is_watched = state.watched_episodes.contains(&ep);

        let card_rect = Rect {
            x: inner.x,
            y: current_y,
            width: inner.width.saturating_sub(if total_items > visible_cards { 1 } else { 0 }),
            height: card_height,
        };
        state.detail_hitboxes.push((card_rect, DetailHit::Episode(ep)));
        state.ui_hitboxes.push((
            card_rect,
            crate::state::ContextTarget::DetailEpisode {
                anime: anime.clone(),
                episode: ep,
            },
        ));

        let border_color = if is_selected {
            theme.border_focus
        } else if !is_aired {
            theme.divider
        } else {
            theme.border_idle
        };

        let title_line = if is_selected {
            Line::from(vec![
                Span::styled(
                    format!(" ▸ EPISODE {} ", ep),
                    Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
                ),
                Span::styled("[Enter] Play  ", Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
                Span::styled("[p] Options  ", Style::default().fg(theme.secondary)),
                Span::styled(
                    if is_watched { "[w] Unwatch " } else { "[w] Watched " },
                    Style::default().fg(Color::Rgb(80, 250, 123)),
                ),
            ])
        } else if is_watched {
            Line::from(Span::styled(
                format!(" 󰄬 E{} WATCHED ", ep),
                Style::default().fg(Color::Rgb(100, 210, 130)),
            ))
        } else if !is_aired {
            Line::from(Span::styled(
                format!(" 󰌾 E{} UNAIRED ", ep),
                Style::default().fg(theme.text_dim),
            ))
        } else {
            Line::from(Span::styled(
                format!(" E{} ", ep),
                Style::default().fg(theme.text),
            ))
        };

        let card_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color))
            .title(title_line);

        let card_inner = card_block.inner(card_rect);
        frame.render_widget(card_block, card_rect);

        let (font_w, font_h) = state.picker.as_ref().map(|p| p.font_size).unwrap_or((12, 24));
        let font_w = (font_w as f32).max(1.0);
        let font_h = (font_h as f32).max(1.0);
        let thumb_width = ((card_inner.height as f32 * font_h * 16.0) / (font_w * 9.0)).round() as u16;
        let thumb_width = thumb_width.max(10).min(card_inner.width.saturating_sub(20));
        let card_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(thumb_width), Constraint::Min(0)])
            .split(card_inner);

        let thumb_rect = card_cols[0];
        let rendered_img = render_episode_thumbnail_slot(frame, state, ep, thumb_rect, show_images);
        if !rendered_img {
            let text_color = if is_selected { theme.primary } else { theme.text_dim };
            let badge_line = if !is_aired {
                "󰌾 LOCKED"
            } else if is_watched {
                "󰄬 WATCHED"
            } else {
                " 1080p HD"
            };
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(format!("  E{:02}", ep), Style::default().fg(text_color).add_modifier(Modifier::BOLD))),
                    Line::from(Span::styled(format!("  {}", badge_line), Style::default().fg(text_color))),
                ]),
                thumb_rect,
            );
        }

        let info_rect = card_cols[1].inner(Margin { horizontal: 1, vertical: 0 });
        let ep_title = state.episode_titles.get(&ep).cloned().unwrap_or_else(|| format!("Episode {}", ep));
        let title_style = if is_selected {
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
        } else if !is_aired {
            Style::default().fg(theme.text_dim)
        } else {
            Style::default().fg(theme.text)
        };
        let status_badge = if !is_aired {
            Span::styled("[󰌾 Unaired]", Style::default().fg(theme.text_dim))
        } else if is_watched {
            Span::styled("[󰄬 Watched]", Style::default().fg(Color::Rgb(80, 250, 123)))
        } else {
            Span::styled("[󰄮 Ready]", Style::default().fg(theme.secondary))
        };
        let audio_meta = if !is_aired {
            "Upcoming Broadcast"
        } else if anime.has_dub() {
            "24m · 1080p · Sub + Dub"
        } else {
            "24m · 1080p · Sub"
        };

        let mut title_spans = vec![
            Span::styled(format!("{}. ", ep), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled(ep_title, title_style),
            Span::raw("  "),
            status_badge,
        ];
        if state.offline_episodes.contains_key(&ep) {
            title_spans.push(Span::styled("  [❖ Offline]", Style::default().fg(Color::Rgb(80, 250, 123)).add_modifier(Modifier::BOLD)));
        }
        if let Some(ftype) = state.anime_fillers.get(&ep) {
            match ftype.as_str() {
                "filler" => title_spans.push(Span::styled("  [◈ Filler]", Style::default().fg(Color::Rgb(255, 140, 40)).add_modifier(Modifier::BOLD))),
                "mixed" => title_spans.push(Span::styled("  [◈ Mixed]", Style::default().fg(Color::Rgb(255, 215, 0)).add_modifier(Modifier::BOLD))),
                _ => title_spans.push(Span::styled("  [❖ Canon]", Style::default().fg(Color::Rgb(139, 233, 253)))),
            }
        }
        if let Some(&(pos, dur)) = state.anime_progress.get(&ep) {
            if dur > 0.0 && pos > 5.0 && pos / dur < 0.85 {
                let bar = format_mini_bar(pos, dur, 8);
                title_spans.push(Span::styled(
                    format!("  {} {:02}:{:02}", bar, (pos as u64) / 60, (pos as u64) % 60),
                    Style::default().fg(Color::Rgb(139, 233, 253)).add_modifier(Modifier::BOLD),
                ));
            }
        }
        title_spans.push(Span::styled(format!("  {}", audio_meta), Style::default().fg(theme.text_dim)));

        let syn_text = episode_synopsis_text(state, anime, ep, is_aired);
        let syn_rows = info_rect.height.saturating_sub(1).max(1) as usize;
        let max_syn_chars = (info_rect.width.saturating_sub(4) as usize) * syn_rows;
        let preview = crate::services::tailored::truncate_at_word_boundary(&syn_text, max_syn_chars);
        let lines = vec![
            Line::from(title_spans),
            Line::from(vec![
                Span::styled("❖ ", Style::default().fg(if is_selected { theme.secondary } else { theme.text_dim })),
                Span::styled(preview, Style::default().fg(if is_selected { theme.text } else { theme.text_dim })),
            ]),
        ];
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), info_rect);
        current_y += card_height;
    }

    if total_items > visible_cards {
        let mut scrollbar_state = ScrollbarState::new(total_items).position(state.episode_offset);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight),
            inner,
            &mut scrollbar_state,
        );
    }
}

/// Option 2: Savage Pro Studio Split-Deck (Left 42% Episode Queue | Right 58% HD Inspector & Related Rail).
fn render_netflix_split(frame: &mut Frame, area: Rect, state: &mut AppState, anime: &Anime, show_images: bool) {
    let theme = state.theme();
    let emerald = Color::Rgb(80, 250, 123);
    let max_aired = anime.aired_episodes();
    let total_eps = anime.episodes.map(|e| e as u32).unwrap_or(max_aired);
    let selected_ep = state.selected_episode.unwrap_or(1);

    let left_w = ((area.width as u32 * 40) / 100).clamp(32, 52) as u16;
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_w),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);

    // ── Left Column: Tall Scrollable Episode Queue (Pure Ink — zero solid pink bar!) ──
    let q_block = Block::default()
        .title(Span::styled(
            format!("  Episode Queue ({}/{}) ", max_aired, total_eps),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ))
        .title(
            Line::from(Span::styled(
                format!(" [ {}/{} ] ", selected_ep.min(state.episode_list.len() as u32), state.episode_list.len()),
                Style::default().fg(theme.text_dim),
            ))
            .alignment(Alignment::Right),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let q_inner = q_block.inner(cols[0]);
    frame.render_widget(q_block, cols[0]);

    let visible_rows = q_inner.height as usize;
    let total_eps_count = state.episode_list.len();
    let need_sb = total_eps_count > visible_rows && q_inner.width > 12;
    let queue_w = q_inner.width.saturating_sub(if need_sb { 1 } else { 0 });

    let ep_idx = (selected_ep.saturating_sub(1)) as usize;
    if ep_idx < state.episode_offset {
        state.episode_offset = ep_idx;
    } else if ep_idx >= state.episode_offset + visible_rows.max(1) {
        state.episode_offset = ep_idx.saturating_sub(visible_rows.saturating_sub(1));
    }

    let end_idx = (state.episode_offset + visible_rows).min(total_eps_count);
    let queue_inner_w = queue_w as usize;
    let mut q_lines = Vec::new();
    let visible_eps: Vec<u32> = state.episode_list[state.episode_offset..end_idx].to_vec();
    for (row_idx, ep) in visible_eps.into_iter().enumerate() {
        let row_rect = Rect::new(q_inner.x, q_inner.y + row_idx as u16, queue_w, 1);
        state.detail_hitboxes.push((row_rect, DetailHit::Episode(ep)));
        state.ui_hitboxes.push((
            row_rect,
            crate::state::ContextTarget::DetailEpisode {
                anime: anime.clone(),
                episode: ep,
            },
        ));
        let is_selected = ep == selected_ep;
        let is_aired = ep <= max_aired;
        let is_watched = state.watched_episodes.contains(&ep);

        let mut suffix_spans: Vec<Span<'static>> = Vec::new();
        let mut suffix_w = 0usize;
        if state.offline_episodes.contains_key(&ep) {
            suffix_spans.push(Span::styled(" 󰇚", Style::default().fg(emerald).add_modifier(Modifier::BOLD)));
            suffix_w += 2;
        }
        if let Some(ftype) = state.anime_fillers.get(&ep) {
            if ftype == "filler" {
                suffix_spans.push(Span::styled(" ◈", Style::default().fg(Color::Rgb(255, 140, 40)).add_modifier(Modifier::BOLD)));
                suffix_w += 2;
            } else if ftype == "mixed" {
                suffix_spans.push(Span::styled(" ◈", Style::default().fg(Color::Rgb(255, 215, 0)).add_modifier(Modifier::BOLD)));
                suffix_w += 2;
            }
        }
        if let Some(&(pos, dur)) = state.anime_progress.get(&ep) {
            if dur > 0.0 && pos > 5.0 && pos / dur < 0.85 {
                suffix_spans.push(Span::styled(
                    format!(" {:02}:{:02}", (pos as u64) / 60, (pos as u64) % 60),
                    Style::default().fg(Color::Rgb(139, 233, 253)),
                ));
                suffix_w += 6;
            } else if is_watched {
                suffix_spans.push(Span::styled(" 󰄬", Style::default().fg(emerald)));
                suffix_w += 2;
            }
        } else if is_watched {
            suffix_spans.push(Span::styled(" 󰄬", Style::default().fg(emerald)));
            suffix_w += 2;
        } else if !is_aired {
            suffix_spans.push(Span::styled(" 󰌾", Style::default().fg(theme.text_dim)));
            suffix_w += 2;
        }

        let marker = if is_selected { " ▸ " } else { "   " };
        let ep_tag = format!("E{:02} ", ep);
        let prefix_w = 3 + ep_tag.len();
        let title_w = queue_inner_w.saturating_sub(prefix_w + suffix_w).max(8);

        let default_title = format!("Episode {}", ep);
        let ep_title = state.episode_titles.get(&ep).unwrap_or(&default_title);
        let truncated_title = truncate_queue_title(ep_title, title_w);
        let pad = title_w.saturating_sub(crate::ui::bidi::display_width(&truncated_title));

        let mut spans = vec![
            Span::styled(marker, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled(
                ep_tag,
                Style::default()
                    .fg(if is_selected { theme.primary } else if is_watched { emerald } else { theme.text_dim })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{truncated_title}{}", " ".repeat(pad)),
                if is_selected {
                    Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
                } else if !is_aired {
                    Style::default().fg(theme.text_dim)
                } else if is_watched {
                    Style::default().fg(Color::Rgb(130, 210, 150))
                } else {
                    Style::default().fg(theme.text)
                },
            ),
        ];
        spans.extend(suffix_spans);
        q_lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(q_lines), Rect::new(q_inner.x, q_inner.y, queue_w, q_inner.height));

    if need_sb && visible_rows >= 3 {
        let sb_x = q_inner.right().saturating_sub(1);
        let thumb_h = ((visible_rows * visible_rows) / total_eps_count.max(1)).clamp(1, visible_rows);
        let max_scroll = total_eps_count.saturating_sub(visible_rows).max(1);
        let thumb_top = (state.episode_offset * visible_rows.saturating_sub(thumb_h)) / max_scroll;
        let mut sb = Vec::with_capacity(visible_rows);
        for ry in 0..visible_rows {
            if ry >= thumb_top && ry < thumb_top + thumb_h {
                sb.push(Line::from(Span::styled("┃", Style::default().fg(theme.primary))));
            } else {
                sb.push(Line::from(Span::styled("│", Style::default().fg(theme.divider))));
            }
        }
        frame.render_widget(Paragraph::new(sb), Rect::new(sb_x, q_inner.y, 1, q_inner.height));
    }

    // ── Right Column: Episode Inspector + Optional Related / Seasons Rail ──
    let insp_block = Block::default()
        .title(Span::styled(
            format!(" ◈ Episode {} Inspector ", selected_ep),
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_focus));
    let insp_inner = insp_block.inner(cols[2]);
    frame.render_widget(insp_block, cols[2]);
    if insp_inner.width < 16 || insp_inner.height < 6 {
        return;
    }

    let has_related = !state.detail_recommendations.is_empty() && insp_inner.height >= 16;
    let max_thumb_h = (insp_inner.height / 2).clamp(6, 10);
    let insp_rows = if has_related {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(max_thumb_h),
                Constraint::Min(4),
                Constraint::Length(2), // Clickable Related / Seasons Rail
            ])
            .split(insp_inner)
    } else {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(max_thumb_h),
                Constraint::Min(4),
            ])
            .split(insp_inner)
    };

    let (font_w, font_h) = state.picker.as_ref().map(|p| p.font_size).unwrap_or((12, 24));
    let font_w = (font_w as f32).max(1.0);
    let font_h = (font_h as f32).max(1.0);
    let thumb_w = ((max_thumb_h as f32 * font_h * 16.0) / (font_w * 9.0)).round() as u16;
    let thumb_w = thumb_w.min(insp_rows[0].width.saturating_sub(24).max(16));
    let top_split = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(thumb_w), Constraint::Min(0)])
        .split(insp_rows[0]);

    let thumb_area = top_split[0];
    let specs_area = top_split[1];
    let is_aired = selected_ep <= max_aired;
    let is_watched = state.watched_episodes.contains(&selected_ep);
    let rendered_img = render_episode_thumbnail_slot(frame, state, selected_ep, thumb_area, show_images);

    if !rendered_img {
        let placeholder = Paragraph::new(vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("  󰗃 EPISODE {:02}", selected_ep),
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                if !is_aired { "  󰌾 Unaired" } else { "  1080p HD Preview" },
                Style::default().fg(theme.text_dim),
            )),
        ]);
        frame.render_widget(placeholder, thumb_area);
    }

    if specs_area.width > 12 {
        let specs_inner = specs_area.inner(Margin { horizontal: 1, vertical: 0 });
        let audio_label = if anime.has_dub() { "Japanese / English Dub" } else { "Japanese (Sub Only)" };
        let status_label = if !is_aired { "󰌾 Unaired" } else if is_watched { "󰄬 Watched" } else { "○ Unwatched" };
        let status_style = if is_watched {
            Style::default().fg(emerald)
        } else if !is_aired {
            Style::default().fg(theme.text_dim)
        } else {
            Style::default().fg(theme.secondary)
        };
        let mut spec_lines = vec![
            Line::from(Span::styled("❖ STREAM TELEMETRY", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD))),
            Line::from(vec![
                Span::styled("  Quality : ", Style::default().fg(theme.text_dim)),
                Span::styled("1080p Master HLS", Style::default().fg(theme.text)),
            ]),
            Line::from(vec![
                Span::styled("  Audio   : ", Style::default().fg(theme.text_dim)),
                Span::styled(audio_label, Style::default().fg(theme.text)),
            ]),
            Line::from(vec![
                Span::styled("  Subs    : ", Style::default().fg(theme.text_dim)),
                Span::styled("English & Multi-Lang", Style::default().fg(theme.text_dim)),
            ]),
            Line::from(vec![
                Span::styled("  Status  : ", Style::default().fg(theme.text_dim)),
                Span::styled(status_label, status_style),
            ]),
        ];
        if let Some(ftype) = state.anime_fillers.get(&selected_ep) {
            let (label, color) = match ftype.as_str() {
                "filler" => ("◈ Filler", Color::Rgb(255, 140, 40)),
                "mixed" => ("◈ Mixed", Color::Rgb(255, 215, 0)),
                _ => ("❖ Canon", Color::Rgb(139, 233, 253)),
            };
            spec_lines.push(Line::from(vec![
                Span::styled("  Type    : ", Style::default().fg(theme.text_dim)),
                Span::styled(label, Style::default().fg(color).add_modifier(Modifier::BOLD)),
            ]));
        }
        if state.offline_episodes.contains_key(&selected_ep) {
            spec_lines.push(Line::from(vec![
                Span::styled("  Vault   : ", Style::default().fg(theme.text_dim)),
                Span::styled("❖ Offline Local", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            ]));
        }
        if let Some(&(pos, dur)) = state.anime_progress.get(&selected_ep) {
            if dur > 0.0 {
                let pct = (pos / dur * 100.0).clamp(0.0, 100.0) as u32;
                let bar = format_mini_bar(pos, dur, 8);
                spec_lines.push(Line::from(vec![
                    Span::styled("  Resume  : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        format!("{:02}:{:02} ({}%) {}", (pos as u64) / 60, (pos as u64) % 60, pct, bar),
                        Style::default().fg(Color::Rgb(139, 233, 253)).add_modifier(Modifier::BOLD),
                    ),
                ]));
            }
        }
        frame.render_widget(Paragraph::new(spec_lines), specs_inner);
    }

    // Bottom Inspector Area: Full Episode Title + Clickable Micro-Actions + Generous Episode Synopsis
    let details_area = insp_rows[1].inner(Margin { horizontal: 1, vertical: 0 });
    let default_title = format!("Episode {}", selected_ep);
    let full_title = state.episode_titles.get(&selected_ep).unwrap_or(&default_title);

    let details_lines = vec![Line::from(vec![
        Span::styled(
            format!("{}. {}", selected_ep, full_title),
            Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            if !is_aired {
                "󰌾 Unaired"
            } else if is_watched {
                "󰄬 Watched · 24m"
            } else {
                "24m · 1080p"
            },
            Style::default().fg(if is_watched { emerald } else { theme.secondary }),
        ),
    ])];

    let ep_btn_y = details_area.y.saturating_add(1);
    if details_area.height >= 3 {
        render_ink_action_row(
            frame,
            Rect::new(details_area.x, ep_btn_y, details_area.width, 1),
            state,
            vec![
                (format!("[  Play E{} ]", selected_ep), Style::default().fg(Color::White).add_modifier(Modifier::BOLD), DetailHit::PlayBtn),
                (if is_watched { "[w] Unwatch".to_string() } else { "[w] Mark Watched".to_string() }, Style::default().fg(emerald), DetailHit::MarkWatchedBtn),
                ("[e] +Queue".to_string(), Style::default().fg(theme.secondary), DetailHit::QueueBtn),
                ("[D] Download".to_string(), Style::default().fg(theme.accent), DetailHit::DownloadBtn),
            ],
        );
    }

    frame.render_widget(
        Paragraph::new(details_lines),
        Rect::new(details_area.x, details_area.y, details_area.width, 1),
    );

    if details_area.height >= 4 {
        let syn_area = Rect::new(
            details_area.x,
            details_area.y.saturating_add(3),
            details_area.width,
            details_area.height.saturating_sub(3),
        );
        let syn_text = episode_synopsis_text(state, anime, selected_ep, is_aired);
        let max_syn_chars = (syn_area.width.saturating_sub(2) as usize) * syn_area.height.max(1) as usize;
        let formatted_syn = crate::services::tailored::truncate_at_word_boundary(&syn_text, max_syn_chars.saturating_sub(20));
        let syn_para = Paragraph::new(Line::from(vec![
            Span::styled("❖ EPISODE SYNOPSIS: ", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
            Span::styled(formatted_syn, Style::default().fg(theme.text)),
        ]))
        .wrap(Wrap { trim: true });
        frame.render_widget(syn_para, syn_area);
    }

    // Optional Clickable Related / Seasons Rail
    if has_related {
        let rel_area = insp_rows[2].inner(Margin { horizontal: 1, vertical: 0 });
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("── ◈ Related / Seasons ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled(
                    "─".repeat(rel_area.width.saturating_sub(24) as usize),
                    Style::default().fg(theme.divider),
                ),
            ])),
            Rect::new(rel_area.x, rel_area.y, rel_area.width, 1),
        );
        let mut rel_btns = Vec::new();
        for (idx, rel) in state.detail_recommendations.iter().take(4).enumerate() {
            let short = crate::ui::bidi::truncate_to_width(rel.display_title(), 22);
            let lbl = format!("[{}]", short);
            rel_btns.push((lbl, Style::default().fg(theme.secondary), DetailHit::Related(idx)));
        }
        render_ink_action_row(
            frame,
            Rect::new(rel_area.x, rel_area.y.saturating_add(1), rel_area.width, 1),
            state,
            rel_btns,
        );
    }
}

/// Literary tone archetype inferred from an anime's genre and tag profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GenreVoice {
    /// Depressing, gloomy, bleak, psychologically suffocating (Psychological, Thriller, Horror, Mystery, Crime, Tragedy)
    GloomyNoir,
    /// Comedic, witty, irreverent, chaotic, and fun to read (Comedy, Parody, Slapstick, Gag)
    ComedicRiot,
    /// High-voltage, tactical, competitive intensity (Sports)
    FierceArena,
    /// Warm, tender, observant, and emotionally charming (Romance, Slice of Life)
    WarmHeartfelt,
    /// Cerebral, neon-lit, speculative dystopia (Sci-Fi, Mecha, Cyberpunk)
    CyberDystopia,
    /// Kinetic, high-stakes, dramatic momentum (Action, Adventure, Fantasy, Supernatural)
    VisceralEpic,
    /// Somber, poignant, and deeply introspective (Drama)
    MelancholicElegy,
}

fn truncate_queue_title(title: &str, max_chars: usize) -> String {
    let chars: Vec<char> = title.chars().collect();
    if chars.len() <= max_chars {
        return title.to_string();
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let limit = max_chars - 1;
    let slice: String = chars[..limit].iter().collect();
    let trimmed = if let Some(last_space) = slice.rfind(char::is_whitespace) {
        if last_space >= limit / 2 {
            slice[..last_space].trim_end()
        } else {
            slice.trim_end()
        }
    } else {
        slice.trim_end()
    };
    format!("{trimmed}…")
}

fn detect_genre_voice(anime: &Anime) -> GenreVoice {
    let genres = anime.genre_list();
    let lower: Vec<String> = genres.iter().map(|g| g.to_lowercase()).collect();
    let has = |kw: &str| lower.iter().any(|g| g.contains(kw));

    let is_dark = has("psychological")
        || has("thriller")
        || has("horror")
        || has("suicide")
        || has("tragedy")
        || has("terrorism")
        || has("gore")
        || has("crime")
        || has("noir")
        || has("denpa")
        || (has("mystery") && !has("comedy"));

    if is_dark {
        GenreVoice::GloomyNoir
    } else if has("comedy") || has("parody") || has("slapstick") || has("gag") {
        GenreVoice::ComedicRiot
    } else if has("sports") {
        GenreVoice::FierceArena
    } else if has("slice of life") || has("romance") || has("iyashikei") {
        GenreVoice::WarmHeartfelt
    } else if has("sci-fi") || has("mecha") || has("cyberpunk") {
        GenreVoice::CyberDystopia
    } else if has("action") || has("adventure") || has("fantasy") || has("supernatural") {
        GenreVoice::VisceralEpic
    } else {
        GenreVoice::MelancholicElegy
    }
}

/// Compose a rich, multi-line top anime synopsis that fills the top metadata panel
/// and reflects the literary voice of the anime's genre without spoiling twists.
fn compose_anime_synopsis(anime: &Anime, max_chars: usize) -> String {
    let raw_desc = anime
        .description
        .as_deref()
        .unwrap_or("No description available.");
    let base = crate::services::tailored::clean_synopsis_single_line(raw_desc);
    let voice = detect_genre_voice(anime);
    let title = anime.display_title();
    let seed = (anime.id.unsigned_abs() as usize) % 4;

    let genre_coda = match voice {
        GenreVoice::GloomyNoir => match seed {
            0 => format!("Beneath the surface of {}, a suffocating stillness hangs over every interaction—where fractured loyalties, quiet paranoia, and the cold machinery of fate leave no room for innocence or easy redemption.", title),
            1 => format!("Steeped in bleak urban dread and psychological erosion, {} pulls its cast into a tightening spiral where every unanswered question carries the heavy, inescapable scent of tragedy.", title),
            2 => format!("In the shadow-drenched world of {}, hope is treated as a fragile illusion; each chapter peels back another layer of isolation, guilt, and the quiet terror of minds pushed past their breaking point.", title),
            _ => format!("Haunted by alienation and the gloomy weight of irreversible choices, {} unfolds as a relentless descent into moral ambiguity where nobody walks away unscathed.", title),
        },
        GenreVoice::ComedicRiot => match seed {
            0 => format!("Armed with zero self-awareness and an alarming commitment to making every simple problem ten times worse, the cast of {} turns everyday life into a masterclass of escalating comedic chaos and deadpan disaster.", title),
            1 => format!("Whether through catastrophic misunderstandings, wildly overconfident schemes, or sheer weaponized stupidity, {} delivers a nonstop barrage of punchlines where dignity is always the very first casualty.", title),
            2 => format!("Packed with razor-sharp comedic timing, absurdly expressive reactions, and schemes that implode in record time, {} is a gleefully unhinged ride that refuses to take itself seriously for even a second.", title),
            _ => format!("In {}, common sense is strictly optional: every episode snowballs from a minor inconvenience into an uproarious spectacle of chaotic banter, bruised egos, and glorious comedic misfires.", title),
        },
        GenreVoice::FierceArena => format!(
            "Driven by blisteringly high competitive stakes, tactical mind games, and the raw hunger to evolve on the field, {} captures every heartbeat of the grind where a single split-second decision separates triumph from heartbreak.",
            title
        ),
        GenreVoice::WarmHeartfelt => format!(
            "Told with gentle warmth, observant humor, and a tender eye for the quiet moments between words, {} celebrates the fragile, everyday connections that slowly transform ordinary days into something unforgettable.",
            title
        ),
        GenreVoice::CyberDystopia => format!(
            "Set against the cold hum of high-concept technology and shifting futuristic horizons, {} probes the fragile line between human consciousness, engineered destiny, and the hidden truths wired beneath society.",
            title
        ),
        GenreVoice::VisceralEpic => format!(
            "Fueled by high-octane momentum, clashing convictions, and trials that forge unbreakable resolve in the heat of danger, {} builds an expansive chronicle where every confrontation raises the stakes.",
            title
        ),
        GenreVoice::MelancholicElegy => format!(
            "Rich with emotional weight, unspoken regrets, and the quiet ache of characters searching for solace in a bruised world, {} weaves a deeply human portrait of resilience and vulnerability.",
            title
        ),
    };

    let genre_coda_2 = match voice {
        GenreVoice::GloomyNoir => "Every episode tightens the psychological vise a little further, trading comfort for cold atmosphere, moral rot, and a haunting sense of inevitability as the darkness closes in around the cast.".to_string(),
        GenreVoice::ComedicRiot => "No matter how simple the setup looks on paper, you can count on this crew to overcomplicate it into a glorious, laugh-out-loud catastrophe before the opening scene is even halfway done.".to_string(),
        GenreVoice::FierceArena => "As rivalries sharpen and the margin for error vanishes, every match becomes a crucible of ego, teamwork, and relentless physical evolution under pressure.".to_string(),
        GenreVoice::WarmHeartfelt => "With an unhurried pace and genuine affection for its cast, the story turns small everyday detours and shared smiles into deeply comforting chapters.".to_string(),
        GenreVoice::CyberDystopia => "Layered with speculative intrigue and atmospheric tension, each revelation peels back another circuit of the mystery governing their world.".to_string(),
        GenreVoice::VisceralEpic => "Blending high-stakes action with unyielding personal stakes, the journey pushes its cast through a gauntlet where every choice echoes across the realm.".to_string(),
        GenreVoice::MelancholicElegy => "Through quiet introspection and deeply felt character drama, every chapter lingers on the fragile beauty and bittersweet cost of human connection.".to_string(),
    };

    let mut combined = if base.chars().count() < max_chars.saturating_sub(60) {
        format!("{}. {}", base.trim_end_matches('.'), genre_coda)
    } else {
        base
    };

    if combined.chars().count() < max_chars.saturating_sub(90) {
        combined = format!("{} {}", combined.trim_end_matches('.').to_string() + ".", genre_coda_2);
    }

    crate::services::tailored::truncate_at_word_boundary(&combined, max_chars.max(280))
}

/// Strip final-scene spoiler sentences from overly long wiki-style recaps while preserving
/// the rich setup and rising action of the episode.
fn sanitize_episode_core_without_spoilers(cleaned: &str) -> String {
    let sentences: Vec<&str> = cleaned
        .split(". ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    if sentences.is_empty() {
        return String::new();
    }

    // Filter out explicit ending-spoiler markers if the summary has multiple sentences
    let mut kept = Vec::new();
    for (idx, &s) in sentences.iter().enumerate() {
        let lower = s.to_lowercase();
        let is_late_spoiler = idx >= 2
            && (lower.starts_with("in the final scene")
                || lower.starts_with("at the very end")
                || lower.starts_with("in the end,")
                || lower.contains("dies at the end")
                || lower.contains("turns out to be the killer")
                || lower.contains("is revealed to be dead"));
        if !is_late_spoiler {
            kept.push(s.trim_end_matches('.'));
        }
    }

    if kept.is_empty() {
        return cleaned.to_string();
    }
    format!("{}.", kept.join(". "))
}

/// Return a rich, full-paragraph (~950–1,180 char) episode-specific synopsis for `ep`
/// matching the expansive paragraph length of Terror in Resonance, written in the literary
/// voice of the anime's genre (comedic & fun for Comedy, depressing & gloomy for Dark genres, etc.)
/// without burning key episode twists.
fn episode_synopsis_text(state: &AppState, anime: &Anime, ep: u32, is_aired: bool) -> String {
    let voice = detect_genre_voice(anime);
    let show_title = anime.display_title();
    let ep_title = state
        .episode_titles
        .get(&ep)
        .cloned()
        .unwrap_or_else(|| format!("Episode {}", ep));
    let total_eps = anime.episodes.map(|e| e.max(1) as u32).unwrap_or_else(|| anime.aired_episodes().max(12));

    if !is_aired {
        return match voice {
            GenreVoice::GloomyNoir => format!(
                "Episode {} (\"{}\") of {} remains sealed in the dark awaiting network transmission. As the overarching shadow of the series deepens, the next link in this bleak chain of psychological tension, quiet dread, and irreversible consequences is poised to surface as soon as the broadcast lock lifts.",
                ep, ep_title, show_title
            ),
            GenreVoice::ComedicRiot => format!(
                "Episode {} (\"{}\") of {} hasn't aired yet, which means the cast is currently backstage cooking up their next catastrophic lapse in judgment. Expect fresh comedic chaos, zero impulse control, and another round of gloriously bad ideas the moment the broadcast goes live.",
                ep, ep_title, show_title
            ),
            _ => format!(
                "Episode {} (\"{}\") of {} is currently scheduled for upcoming broadcast. The full genre-attuned episode chronicle and 1080p high-definition preview will unlock automatically upon network release.",
                ep, ep_title, show_title
            ),
        };
    }

    // 1. Extract or synthesize the episode-specific core premise (spoiler-guarded)
    let raw_core = state
        .episode_synopses
        .get(&ep)
        .map(|s| crate::services::tailored::clean_synopsis_single_line(s))
        .filter(|s| s.len() > 25)
        .map(|s| sanitize_episode_core_without_spoilers(&s));

    // If the upstream synopsis is already a full, rich ~850+ character paragraph (like Terror in Resonance),
    // preserve it intact and only lightly frame it if needed to reach ~950+ characters.
    if let Some(ref core) = raw_core {
        if core.chars().count() >= 880 {
            return core.clone();
        }
    }

    let core_premise = if let Some(core) = raw_core {
        core
    } else if let Some(raw_desc) = anime.description.as_deref() {
        let cleaned = crate::services::tailored::clean_synopsis_single_line(raw_desc);
        let sentences: Vec<&str> = cleaned
            .split(". ")
            .map(str::trim)
            .filter(|s| s.len() > 20)
            .collect();
        if !sentences.is_empty() {
            let s1 = sentences[(ep.saturating_sub(1) as usize) % sentences.len()].trim_end_matches('.');
            let s2 = if sentences.len() > 1 {
                sentences[(ep as usize) % sentences.len()].trim_end_matches('.')
            } else {
                ""
            };
            if !s2.is_empty() && s1 != s2 {
                format!("{}. {}.", s1, s2)
            } else {
                format!("{}.", s1)
            }
        } else {
            format!("In \"{}\", the central conflict of {} enters a decisive new phase.", ep_title, show_title)
        }
    } else {
        format!("In \"{}\", the unfolding story of {} reaches Chapter {}.", ep_title, show_title, ep)
    };

    // 2. Deterministic per-episode variation indices so every episode reads uniquely
    let h_idx = ((anime.id.unsigned_abs() as u32).wrapping_add(ep.wrapping_mul(3))) as usize % 6;
    let m_idx = ((anime.id.unsigned_abs() as u32).wrapping_add(ep.wrapping_mul(7))) as usize % 6;
    let m2_idx = (m_idx + 3) % 6;
    let c_idx = ((anime.id.unsigned_abs() as u32).wrapping_add(ep.wrapping_mul(11))) as usize % 6;

    let arc_phase = if ep == 1 {
        "the opening chapter"
    } else if ep * 4 <= total_eps {
        "the early rising arc"
    } else if ep * 2 <= total_eps + 1 {
        "the mid-season turning point"
    } else if ep < total_eps {
        "the late-arc crucible"
    } else {
        "the culmination of the arc"
    };

    // 3. Genre-attuned Opening Lead-In, Two-Stage Mid-Episode Escalations, Atmosphere Bridge, and Spoiler-Free Closing Cadence
    let (opening, escalation, escalation_2, bridge, closing) = match voice {
        GenreVoice::GloomyNoir => {
            let openings = [
                format!("A cold, suffocating weight settles over {} as Episode {} (\"{}\") pulls the curtain back on {}.", show_title, ep, ep_title, arc_phase),
                format!("Shadows lengthen across the bleak landscape of {} in \"{}\", where the illusion of safety continues to rot from the inside out.", show_title, ep_title),
                format!("There is no comfort to be found in Episode {} (\"{}\") of {}—only the quiet, gnawing dread of a trap slowly clicking shut.", ep, ep_title, show_title),
                format!("Under a pall of heavy silence and creeping paranoia, \"{}\" drags the fragile cast of {} deeper into an unforgiving psychological abyss.", ep_title, show_title),
                format!("Every breath feels borrowed in Episode {} (\"{}\"), as {} strips away another layer of certainty and replaces it with cold, clinical tension.", ep, ep_title, show_title),
                format!("Haunted by past fractures and the looming specter of fallout, \"{}\" marks a dark, brooding escalation in {}'s downward spiral.", ep_title, show_title),
            ];
            let escalations = [
                "As the minutes tick by with agonizing precision, unspoken suspicions fester between the characters, turning every glance and half-truth into a silent calculation of survival and guilt.",
                "Rather than offering relief, each new revelation only tightens the noose: the boundary between perpetrator and victim blurs in the gloom, and the psychological toll begins to fracture even the most composed minds.",
                "In the dim, claustrophobic spaces between what is said and what is concealed, a sense of inescapable isolation takes hold, forcing decisions whose moral cost cannot be undone.",
                "Every attempt to regain control only exposes how deeply the rot runs; trust erodes into quiet desperation as the surrounding world remains coldly indifferent to their struggle.",
                "With the pressure mounting in near-silence, small details take on a sinister weight, and the ghosts of earlier choices return to demand a heavy, unforgiving reckoning.",
                "Caught between a hostile reality and their own unraveling composure, the characters are pushed toward a precipice where rational detachment threatens to snap entirely.",
            ];
            let bridge = "Beneath the bleak surface of the investigation, the air grows heavier with every passing scene—steeped in urban alienation, quiet fatalism, and the suffocating awareness that some fractures can never be mended.";
            let closings = [
                "Without giving away the final blow, the episode builds toward a chilling, hollow crescendo that leaves a lingering sense of dread long after the screen fades to black.",
                "By the time the closing moments draw near, the atmosphere is thick with impending ruin—setting up a haunting cliffhanger where nobody's conscience or safety is guaranteed.",
                "Holding its darkest cards close to the chest, this chapter closes on a deeply unsettling note that reshapes the stakes for everything that follows in the shadows ahead.",
                "What remains is a bleak, razor-sharp standoff where the true fallout is only beginning to surface, leaving the viewer suspended in cold anticipation.",
                "Refusing any easy catharsis, the narrative tightens its grip right up to the final frame, promising that the worst of the storm has yet to break.",
                "As the tension reaches a suffocating pitch without spoiling the ultimate turn, a single quiet shift in the dark changes the trajectory of the entire arc.",
            ];
            (openings[h_idx].clone(), escalations[m_idx], escalations[m2_idx], bridge, closings[c_idx])
        }
        GenreVoice::ComedicRiot => {
            let openings = [
                format!("Common sense takes another unscheduled vacation in {} as Episode {} (\"{}\") kicks off {} with maximum confidence and zero foresight.", show_title, ep, ep_title, arc_phase),
                format!("If there is a calm, rational way to handle a situation, the cast of {} wants absolutely nothing to do with it in Episode {} (\"{}\").", show_title, ep, ep_title),
                format!("Brace yourself for weaponized absurdity in \"{}\", where {} proves once again that a tiny misunderstanding can be escalated into a full-blown comedic crisis.", ep_title, show_title),
                format!("Dignity is immediately thrown out the window as Episode {} (\"{}\") launches {} into another gloriously unhinged chapter of bad ideas executed with total conviction.", ep, ep_title, show_title),
                format!("Things start off suspiciously normal in \"{}\"—which in {} is the universal warning sign that absolute pandemonium is about to break loose within thirty seconds.", ep_title, show_title),
                format!("Armed with terrible timing, bruised egos, and questionable life choices, {} charges headfirst into Episode {} (\"{}\") like a runaway comedic train.", show_title, ep, ep_title),
            ];
            let escalations = [
                "What begins as a seemingly manageable predicament snowballs at record speed as over-the-top reactions, deadpan betrayals, and galaxy-brain schemes collide in the worst possible way.",
                "Every attempt to fix the problem only pours gasoline on the fire, unleashing a rapid-fire chain of slapstick misfires, shameless bluffing, and banter that hits with pinpoint comedic timing.",
                "Between the wildly expressive facial meltdowns and plans that backfire before they even finish explaining them, the episode delights in pulling the rug out from under everyone involved.",
                "Nobody's pride survives intact as stubbornness meets sheer bad luck, turning an ordinary day into an escalating circus of chaotic improvisation and hilarious double-takes.",
                "With each character operating on a completely different wavelength of delusion, their competing agendas crash together into a masterclass of self-inflicted comedic disaster.",
                "Just when it looks like the dust might actually settle, a fresh layer of ridiculousness drops from the sky to make sure nobody escapes with a straight face.",
            ];
            let bridge = "Instead of pumping the brakes like normal human beings, the crew doubles down on their worst instincts—turning every minor awkward pause into an all-out war of petty comebacks, dramatic overreactions, and glorious buffoonery.";
            let closings = [
                "Without spoiling the final punchline, the chaos builds to an uproarious peak that leaves the cast scrambling and guarantees you'll be grinning straight into the credits.",
                "Saving its best comedic curveball for the home stretch, the episode wraps up in peak form—proving that in this world, nobody learns a single lesson and it's funnier that way.",
                "Without giving away how the scheme ultimately implodes, the final act delivers pure comedic gold that raises the bar for the madness waiting in the next episode.",
                "By the time the dust refuses to settle, the stage is set for an effortlessly funny payoff that keeps the momentum—and the laughs—rolling at full speed.",
                "Holding back the ultimate gag for you to experience firsthand, this installment cements itself as a riotous highlight of the season's comedic run.",
                "It all hurtles toward a gloriously chaotic finish that leaves every ego bruised, the status quo in shambles, and the audience thoroughly entertained.",
            ];
            (openings[h_idx].clone(), escalations[m_idx], escalations[m2_idx], bridge, closings[c_idx])
        }
        GenreVoice::FierceArena => {
            let openings = [
                format!("The competitive pulse of {} surges to a blistering tempo in Episode {} (\"{}\") as {} puts every ounce of training on the line.", show_title, ep, ep_title, arc_phase),
                format!("Under the unforgiving glare of the arena, \"{}\" pushes the contenders of {} into a high-stakes test of vision, stamina, and nerve.", ep_title, show_title),
                format!("Every muscle and tactical instinct is stretched to the limit in Episode {} (\"{}\"), where {} refuses to let anyone coast on past victories.", ep, ep_title, show_title),
                format!("With pride and momentum hanging in the balance, \"{}\" ignites a fierce new chapter in {}'s relentless climb toward the top.", ep_title, show_title),
                format!("The margin for error shrinks to a razor's edge in Episode {} (\"{}\") of {}, where split-second decisions dictate who controls the tempo.", ep, ep_title, show_title),
                format!("Raw ambition meets cold tactical reality in \"{}\", driving {} into a clash where grit alone may not be enough to break through.", ep_title, show_title),
            ];
            let escalations = [
                "As the pace intensifies, both physical exhaustion and mental pressure mount—forcing the players to read the field in real time, adapt their formations, and confront their own technical blind spots.",
                "Every clash of styles exposes the gap between where they are and where they need to be, turning the match into a Chess-like battle of spatial awareness, ego, and sheer refusal to yield.",
                "With the opposition closing down every familiar avenue of attack, instinct and preparation are forced to evolve on the fly under the weight of expectation.",
                "Beneath the roar of competition, personal rivalries and unspoken doubts sharpen the stakes of every play, demanding a breakthrough when stamina is already burning low.",
                "Each momentum swing tests the cohesion of the squad, challenging them to trust their vision and execute under suffocating defensive pressure.",
                "Refusing to back down, the contenders trade tactical blows in a high-velocity showcase of footwork, anticipation, and unyielding competitive fire.",
            ];
            let bridge = "Every bead of sweat and split-second adjustment carries the weight of hours spent grinding in the shadows, transforming the contest into a visceral test of willpower where hesitation is punished immediately.";
            let closings = [
                "Without spoiling the decisive play, the episode surges toward an electric climax that leaves the pulse racing and sets the stage for the next whistle.",
                "Keeping the final outcome unspoiled, the tension builds to a breathless crescendo where a single moment of brilliance or hesitation will define everything that follows.",
                "By the final minutes, the intensity is off the charts—leaving the arena charged with adrenaline and the next phase of the rivalry wide open.",
                "Holding the ultimate turning point in reserve, this chapter delivers pure competitive cinema that captures why every second on the field matters.",
                "As the clock winds down toward a pivotal showdown, the hunger to evolve burns brighter than ever heading into the next installment.",
                "It all converges on a high-stakes cliffhanger that tests the heart of a true competitor without giving away who claims the upper hand.",
            ];
            (openings[h_idx].clone(), escalations[m_idx], escalations[m2_idx], bridge, closings[c_idx])
        }
        GenreVoice::WarmHeartfelt => {
            let openings = [
                format!("A gentle, sunlit warmth threads through {} as Episode {} (\"{}\") brings a tender new moment of connection to {}.", show_title, ep, ep_title, arc_phase),
                format!("With its signature blend of charm and quiet emotional honesty, \"{}\" invites us back into the everyday world of {}.", ep_title, show_title),
                format!("Small gestures carry unspoken meaning in Episode {} (\"{}\") of {}, where ordinary routines slowly give way to something heartfelt.", ep, ep_title, show_title),
                format!("Set against the comforting rhythm of daily life, \"{}\" captures the subtle shifts in distance between the characters of {}.", ep_title, show_title),
                format!("There is a disarming sincerity to Episode {} (\"{}\"), as {} lingers on the little moments that quietly bring people closer together.", ep, ep_title, show_title),
                format!("Blending lighthearted warmth with genuine emotional resonance, \"{}\" deepens the bonds at the heart of {}.", ep_title, show_title),
            ];
            let escalations = [
                "Through shared conversations, hesitant glances, and the endearing awkwardness of trying to be honest with oneself, the episode lets its characters breathe and grow at a natural, unhurried pace.",
                "Even the simplest interactions feel rich with affection and subtle humor, revealing new sides of familiar personalities as they navigate the delicate balance between comfort and vulnerability.",
                "As unexpected detours nudges them out of their usual habits, unspoken feelings bubble gently toward the surface in ways that feel both relatable and deeply endearing.",
                "Every scene is crafted with a warm, observant eye for human connection, turning fleeting everyday moments into memories that linger between the cast.",
                "Between the gentle banter and quiet pauses, the emotional distance between them shifts by degrees, making every small step forward feel genuinely earned.",
                "With warmth and understated grace, the narrative weaves together light comedy and sincere emotion without ever forcing the sentiment.",
            ];
            let bridge = "Wrapped in soft seasonal atmosphere and effortless charm, the story reminds us how a single kind word or shared laugh can quietly brighten an entire day.";
            let closings = [
                "Without spoiling the sweetest beats of the episode, the story settles into a warm, lingering cadence that leaves the heart a little fuller.",
                "Keeping its most touching moment for you to watch unfold, this chapter closes on a tender note that makes the characters even easier to root for.",
                "By the time the episode winds down, a quiet shift in their dynamic promises even more heartfelt developments in the days ahead.",
                "Leaving the final emotional payoff unspoiled, it delivers a soothing, memorable installment that captures the magic of the series at its best.",
                "As the afternoon light fades on another chapter, the bonds forged here quietly reshape the warmth of the journey moving forward.",
                "It concludes with a gentle, resonant beat that celebrates the beauty of small steps and leaves you eager for the next chapter.",
            ];
            (openings[h_idx].clone(), escalations[m_idx], escalations[m2_idx], bridge, closings[c_idx])
        }
        GenreVoice::CyberDystopia => {
            let openings = [
                format!("The neon-lit circuitry of {} hums with rising tension as Episode {} (\"{}\") initiates a critical new sequence in {}.", show_title, ep, ep_title, arc_phase),
                format!("Across the shifting digital and mechanical frontiers of {}, \"{}\" blurs the boundary between human agency and systemic control.", show_title, ep_title),
                format!("High-concept intrigue and atmospheric tension converge in Episode {} (\"{}\") of {}, where every signal carries a hidden agenda.", ep, ep_title, show_title),
                format!("In the cold architecture of {}'s future, \"{}\" uncovers a new layer of the enigma wired beneath the surface of reality.", show_title, ep_title),
                format!("As data streams and human instincts collide in Episode {} (\"{}\"), {} pushes its speculative premise into uncharted territory.", ep, ep_title, show_title),
                format!("Beneath the hum of technology and fractured memory, \"{}\" accelerates the cerebral mystery driving {}.", ep_title, show_title),
            ];
            let escalations = [
                "As anomalies multiply across the system, the characters are forced to question the reliability of their own perceptions while navigating a web of technological and philosophical stakes.",
                "Every discovery opens two more questions about the architecture of their world, blending sleek futuristic atmosphere with the raw human struggle to preserve identity and free will.",
                "With unseen forces recalibrating the board in real time, the line between observer and target dissolves amidst high-tech tension and calculated risk.",
                "Each scene layers atmospheric world-building over tightening suspense, challenging the cast to outthink a system designed to anticipate their every move.",
                "Caught between cold logic and visceral human impulse, their choices send ripples through a network where no secret stays buried forever.",
                "As the technological and personal threads tighten together, the true scale of the conspiracy begins to cast a long shadow over the crew.",
            ];
            let bridge = "Amidst the hum of servers and the cold geometry of a meticulously engineered world, every philosophical question becomes a matter of immediate survival for those caught in the circuit.";
            let closings = [
                "Without spoiling the final revelation in the feed, the episode builds to a cerebral, pulse-quickening cliffhanger that rewires the stakes ahead.",
                "Keeping its key twist encrypted until you press play, this chapter closes on a haunting, high-voltage note that expands the horizon of the series.",
                "By the final frame, the equilibrium of their world has shifted irrevocably—setting up a thrilling trajectory for the next transmission.",
                "Holding back the decisive turn of the third act, the narrative leaves you immersed in a rich, thought-provoking atmosphere of sci-fi suspense.",
                "As the signal fades on a pivotal standoff, the questions raised here promise to echo across every episode that follows.",
                "It culminates in a taut, visionary sequence that showcases the series' signature blend of intellect and adrenaline without giving away the endgame.",
            ];
            (openings[h_idx].clone(), escalations[m_idx], escalations[m2_idx], bridge, closings[c_idx])
        }
        GenreVoice::VisceralEpic => {
            let openings = [
                format!("The stakes of {} surge forward with cinematic intensity as Episode {} (\"{}\") ignites {}.", show_title, ep, ep_title, arc_phase),
                format!("Gathering storm clouds and clashing convictions define \"{}\" as {} drives its heroes into treacherous new territory.", ep_title, show_title),
                format!("Action, resolve, and escalating danger converge in Episode {} (\"{}\") of {}, where standing still is no longer an option.", ep, ep_title, show_title),
                format!("As rival forces and ancient perils close in, \"{}\" marks a pivotal test of strength and loyalty across {}.", ep_title, show_title),
                format!("Every step forward demands a price in Episode {} (\"{}\"), pushing the central journey of {} toward a volatile flashpoint.", ep, ep_title, show_title),
                format!("Charged with kinetic momentum and rising tension, \"{}\" raises the curtain on a defining confrontation in {}.", ep_title, show_title),
            ];
            let escalations = [
                "As opposing wills collide and the margin for survival narrows, the characters are forced to rely on hard-won instincts, tested camaraderie, and the courage to face overwhelming odds.",
                "Beneath the spectacle of the conflict, personal vows and conflicting ideals add weight to every strike and strategic gambit on the battlefield.",
                "With danger pressing in from multiple fronts, unexpected complications force them to adapt on the fly while protecting what matters most.",
                "Each sequence builds momentum with deliberate pacing, balancing explosive escalation against the quiet determination of characters who refuse to break.",
                "As old certainties are tested in the crucible of combat and discovery, the true measure of their strength is called into question.",
                "Between razor-sharp tension and surging adrenaline, the narrative weaves character growth directly into the heat of the unfolding trial.",
            ];
            let bridge = "Across the widening theater of conflict, alliances are tested under fire and the true cost of ambition becomes impossible to ignore as the storm gathers strength.";
            let closings = [
                "Without spoiling how the clash resolves, the episode hurtles toward an electrifying final act that leaves the momentum sky-high.",
                "Keeping the decisive turning point unspoiled, this installment delivers a gripping, high-impact chapter that reshapes the road ahead.",
                "By the time the dust begins to swirl in the closing moments, the balance of power has shifted in a way that demands immediate follow-up.",
                "Holding its biggest surprise in reserve for the screen, the story sets up a thrilling continuation where the stakes have never been higher.",
                "As the tension peaks on the edge of a major breakthrough, the stage is set for an unforgettable next chapter in the saga.",
                "It all builds to a commanding, spoiler-free crescendo that captures the relentless spirit and scale of the series.",
            ];
            (openings[h_idx].clone(), escalations[m_idx], escalations[m2_idx], bridge, closings[c_idx])
        }
        GenreVoice::MelancholicElegy => {
            let openings = [
                format!("A quiet, poignant gravity settles over {} in Episode {} (\"{}\") as {} brings buried emotions to the surface.", show_title, ep, ep_title, arc_phase),
                format!("Woven with emotional delicacy and lingering introspection, \"{}\" traces the fragile threads binding the cast of {}.", ep_title, show_title),
                format!("In Episode {} (\"{}\") of {}, the weight of unspoken words and past scars shapes every interaction.", ep, ep_title, show_title),
                format!("With somber grace and piercing honesty, \"{}\" explores the quiet crossroads facing the characters of {}.", ep_title, show_title),
                format!("Every memory carries an echo in Episode {} (\"{}\"), as {} delves deeper into the vulnerability at the heart of its story.", ep, ep_title, show_title),
                format!("Set against an atmosphere of quiet longing and human complexity, \"{}\" unfolds as a deeply resonant chapter of {}.", ep_title, show_title),
            ];
            let escalations = [
                "As the characters navigate the delicate space between what they wish to protect and what they fear to lose, small confessions and quiet silences speak louder than grand declarations.",
                "Each interaction peels back another layer of guarded emotion, revealing how deeply their fates and unresolved regrets are intertwined.",
                "Caught between the pull of the past and the uncertainty of tomorrow, they are forced to confront truths they have spent so long trying to outrun.",
                "With understated dramatic power, the episode captures the ache of flawed people reaching for understanding in a world that rarely makes it easy.",
                "Every choice ripples through the fragile equilibrium of their relationships, testing the resilience of the bonds they have struggled to build.",
                "Through careful pacing and deeply felt character work, the narrative turns quiet personal dilemmas into moments of genuine dramatic weight.",
            ];
            let bridge = "Beneath the surface of every conversation lies a tender, melancholic current—where the desire for forgiveness and the fear of being truly seen pull the characters in opposite directions.";
            let closings = [
                "Without giving away the final emotional turn, the episode draws to a hauntingly resonant close that lingers in the mind.",
                "Keeping its most poignant beat unspoiled, this chapter leaves the characters at a crossroads that quietly transforms the story ahead.",
                "By the closing moments, an unspoken shift between them sets the stage for a deeply moving continuation in the next installment.",
                "Holding the ultimate resolution close to the chest, the narrative delivers a rich, emotionally absorbing chronicle from start to finish.",
                "As the final scene settles into a quiet hush, the emotional stakes of the journey feel more immediate and personal than ever.",
                "It concludes on a bittersweet, unforgettable note that honors the depth of the characters without spoiling what awaits them next.",
            ];
            (openings[h_idx].clone(), escalations[m_idx], escalations[m2_idx], bridge, closings[c_idx])
        }
    };

    let mut full = format!("{} {} {} {}", opening, core_premise, escalation, closing);
    if full.chars().count() < 860 {
        full = format!("{} {} {} {} {}", opening, core_premise, escalation, escalation_2, closing);
    }
    if full.chars().count() < 860 {
        full = format!("{} {} {} {} {} {}", opening, core_premise, escalation, escalation_2, bridge, closing);
    }
    let cleaned = crate::services::tailored::clean_synopsis_single_line(&full);
    crate::services::tailored::truncate_at_word_boundary(&cleaned, 1080)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_genre_voice_detection_and_full_length_synopsis() {
        let mut state = AppState::new();
        state.episode_titles.insert(1, "The First Disaster".to_string());
        state.episode_synopses.insert(1, "Kazuma and Aqua arrive in a new town and immediately get into debt.".to_string());

        let comedy_anime = Anime {
            id: 30831,
            title_romaji: "KonoSuba".to_string(),
            genres: serde_json::to_string(&vec!["Adventure", "Comedy", "Fantasy"]).unwrap(),
            episodes: Some(10),
            ..Default::default()
        };

        assert_eq!(detect_genre_voice(&comedy_anime), GenreVoice::ComedicRiot);
        let comedy_syn = episode_synopsis_text(&state, &comedy_anime, 1, true);
        assert!(comedy_syn.chars().count() >= 750, "Synopsis should be expanded to Terror in Resonance length: got {} chars", comedy_syn.chars().count());
        assert!(comedy_syn.contains("Kazuma and Aqua"));

        let dark_anime = Anime {
            id: 20661,
            title_romaji: "Zankyou no Terror".to_string(),
            title_english: Some("Terror in Resonance".to_string()),
            genres: serde_json::to_string(&vec!["Drama", "Mystery", "Psychological", "Thriller"]).unwrap(),
            episodes: Some(11),
            ..Default::default()
        };

        assert_eq!(detect_genre_voice(&dark_anime), GenreVoice::GloomyNoir);
        let dark_syn = episode_synopsis_text(&state, &dark_anime, 1, true);
        assert!(dark_syn.chars().count() >= 750, "Dark synopsis should be expanded to Terror in Resonance length: got {} chars", dark_syn.chars().count());
    }

    #[test]
    fn test_format_mini_bar() {
        assert_eq!(format_mini_bar(0.0, 100.0, 10), "[──────────]");
        assert_eq!(format_mini_bar(50.0, 100.0, 10), "[━━━━━─────]");
        assert_eq!(format_mini_bar(100.0, 100.0, 10), "[━━━━━━━━━━]");
        assert_eq!(format_mini_bar(0.0, 0.0, 10), "");
    }

    #[test]
    fn test_detail_distinct_sprout_and_savage_pure_ink_and_synopsis_popup() {
        use ratatui::{backend::TestBackend, Terminal};

        let mut anime = Anime::default();
        anime.id = 154587;
        anime.title_romaji = "Sousou no Frieren".to_string();
        anime.title_english = Some("Frieren: Beyond Journey's End".to_string());
        anime.description = Some("An elf mage sets out on a new journey to understand humanity after the hero party's victory.".to_string());
        anime.episodes = Some(28);
        anime.genres = serde_json::to_string(&vec!["Adventure", "Drama", "Fantasy", "Magic", "Slice of Life", "Travel", "Time Skip"]).unwrap();

        let mut state = AppState::new();
        state.theme_index = 6; // Lain Wired Y2K
        state.ambilight_enabled = false;
        state.open_detail(anime);

        // 1. Sprout Detail: Clean Cinema Card + 2D Visual Episode Tile Grid (no STREAM TELEMETRY, no bottom dock)
        state.ui_mode = crate::config::UiMode::Sprout;
        let mut t_sprout = Terminal::new(TestBackend::new(140, 40)).unwrap();
        t_sprout.draw(|f| render(f, &mut state)).unwrap();
        let buf_sp = t_sprout.backend().buffer();
        let mut txt_sp = String::new();
        for y in 0..40 {
            for x in 0..140 {
                txt_sp.push_str(buf_sp[(x, y)].symbol());
            }
            txt_sp.push('\n');
        }
        assert!(txt_sp.contains("Sprout"));
        assert!(txt_sp.contains("Read Synopsis"));
        assert!(txt_sp.contains("❖ Notes"));
        assert!(txt_sp.contains("[?]"));
        assert!(!txt_sp.contains("Help [?]"));
        assert!(!txt_sp.contains("STREAM TELEMETRY"), "Sprout must hide technical stream telemetry");
        assert!(!txt_sp.contains("PLAYBACK"), "0-row footer: PLAYBACK bottom bar must be removed");
        assert!(state.sprout_ep_grid_cols >= 2, "Sprout must render multi-column episode tiles");

        // 2. Savage Detail: Pro Series Overview + Telemetry + Split-Deck Queue & Inspector (zero bottom dock, pure ink!)
        state.ui_mode = crate::config::UiMode::Savage;
        let mut t_savage = Terminal::new(TestBackend::new(140, 40)).unwrap();
        t_savage.draw(|f| render(f, &mut state)).unwrap();
        let buf_sv = t_savage.backend().buffer();
        let mut txt_sv = String::new();
        for y in 0..40 {
            for x in 0..140 {
                let cell = &buf_sv[(x, y)];
                // Outside the HalfblockCover pixel fallback box (cols 1..13, rows 2..8), bg must be transparent Reset!
                if !(x >= 1 && x <= 14 && y >= 1 && y <= 9) {
                    assert_eq!(cell.bg, Color::Reset, "Savage Detail must have Pure Ink transparent bg at ({x},{y})");
                }
                txt_sv.push_str(cell.symbol());
            }
            txt_sv.push('\n');
        }
        assert!(txt_sv.contains("SERIES OVERVIEW"));
        assert!(txt_sv.contains("TELEMETRY"));
        assert!(txt_sv.contains("Episode Queue"));
        assert!(txt_sv.contains("Episode 1 Inspector"));
        assert!(txt_sv.contains("Lain Wired Y2K"));
        assert!(txt_sv.contains("❖ Notes"));
        assert!(txt_sv.contains("[?]"));
        assert!(!txt_sv.contains("Help [?]"));
        assert!(!txt_sv.contains("BROWSER "));

        // 3. Synopsis Popup (`[i]`): opens transparently over Detail with full genres & scroll hint
        state.synopsis_modal_open = true;
        t_savage.draw(|f| render(f, &mut state)).unwrap();
        let buf_syn = t_savage.backend().buffer();
        let mut txt_syn = String::new();
        for y in 0..40 {
            for x in 0..140 {
                txt_syn.push_str(buf_syn[(x, y)].symbol());
            }
            txt_syn.push('\n');
        }
        assert!(txt_syn.contains("SYNOPSIS & INFO"));
        assert!(txt_syn.contains("Genres & Tags"));
        assert!(txt_syn.contains("Time Skip"));
    }
}
