//! Upgraded Anime Search Engine (`/`) — Responsive Grid & Split views with clickable
//! AniList Format, Status, Season, Sort, and Quick Genre filter ribbons.

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

use crate::state::{AppState, SearchHit, SearchViewMode};
use crate::ui::components::cover::{hd_image_widget, HalfblockCover};

pub const QUICK_GENRES: [&str; 8] = [
    "Action",
    "Romance",
    "Fantasy",
    "Sci-Fi",
    "Comedy",
    "Mystery",
    "Thriller",
    "Slice of Life",
];

pub fn modal_pct(area: Rect) -> (u16, u16) {
    if area.width < 100 || area.height < 28 {
        (96, 92)
    } else {
        (90, 88)
    }
}

/// Render the upgraded Search Engine modal on top of the active base screen.
pub fn render_overlay(frame: &mut Frame, state: &mut AppState) {
    state.search_hitboxes.clear();
    let (px, py) = modal_pct(frame.area());
    let area = centered_rect(px, py, frame.area());
    frame.render_widget(Clear, area);

    let theme = state.theme();
    let use_grid = state.search_view_mode == SearchViewMode::Grid && area.width >= 100;
    let view_badge = if use_grid { "GRID" } else { "SPLIT" };

    let outer = Block::default()
        .title(Line::from(vec![
            Span::styled(
                " ◈ SOLUS ANIME SEARCH ENGINE ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("[{view_badge} · {} results] ", state.search_results.len()),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 32 || inner.height < 12 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(1)
        .constraints([
            Constraint::Length(3), // 0: Query bar
            Constraint::Length(1), // 1: Filter & Sort ribbon
            Constraint::Length(1), // 2: Quick Genre chips
            Constraint::Min(6),    // 3: Grid or Split results
            Constraint::Length(1), // 4: Footer hints
        ])
        .split(inner);

    render_query_bar(frame, chunks[0], state);
    render_filter_ribbon(frame, chunks[1], state, use_grid);
    render_genre_chips(frame, chunks[2], state);

    if state.search_results.is_empty() {
        render_empty_state(frame, chunks[3], state);
    } else if use_grid {
        render_search_grid(frame, chunks[3], state);
    } else {
        render_search_split(frame, chunks[3], state);
    }

    render_footer(frame, chunks[4], state);
}

fn render_query_bar(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.theme();
    let query_display = if state.search_query.is_empty() {
        "Type anime title or click any Genre / Filter below…_".to_string()
    } else {
        format!("{}_", state.search_query)
    };
    let style = if state.search_query.is_empty() {
        Style::default().fg(theme.text_dim)
    } else {
        Style::default()
            .fg(Color::White)
            .add_modifier(Modifier::BOLD)
    };

    let input = Paragraph::new(Line::from(vec![
        Span::styled("  ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        Span::styled(query_display, style),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary)),
    );
    frame.render_widget(input, area);
}

fn render_filter_ribbon(frame: &mut Frame, area: Rect, state: &mut AppState, use_grid: bool) {
    let theme = state.theme();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cur_x = area.x;

    let mut push_pill = |label: String, active: bool, hit: SearchHit| {
        let w = crate::ui::bidi::display_width(&label) as u16;
        if cur_x + w > area.right() {
            return;
        }
        state
            .search_hitboxes
            .push((Rect::new(cur_x, area.y, w, 1), hit));
        let style = if active {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        spans.push(Span::styled(label, style));
        spans.push(Span::raw(" "));
        cur_x = cur_x.saturating_add(w + 1);
    };

    push_pill(
        format!(" Fmt: {} ▾ ", state.search_format_filter.label()),
        state.search_format_filter != crate::state::SearchFormatFilter::All,
        SearchHit::CycleFormat,
    );
    push_pill(
        format!(" Status: {} ▾ ", state.search_status_filter.label()),
        state.search_status_filter != crate::state::SearchStatusFilter::All,
        SearchHit::CycleStatus,
    );
    push_pill(
        format!(" Season: {} ▾ ", state.search_season_filter.label()),
        state.search_season_filter != crate::state::SearchSeasonFilter::All,
        SearchHit::CycleSeason,
    );
    push_pill(
        format!(" Sort: {} ▾ ", state.search_sort_order.label()),
        state.search_sort_order != crate::state::SearchSortOrder::Relevance,
        SearchHit::CycleSort,
    );
    push_pill(
        " Grid ".to_string(),
        use_grid,
        SearchHit::SetViewMode(SearchViewMode::Grid),
    );
    push_pill(
        " Split ".to_string(),
        !use_grid,
        SearchHit::SetViewMode(SearchViewMode::Split),
    );

    let has_any_filter = state.search_format_filter != crate::state::SearchFormatFilter::All
        || state.search_status_filter != crate::state::SearchStatusFilter::All
        || state.search_season_filter != crate::state::SearchSeasonFilter::All
        || state.search_sort_order != crate::state::SearchSortOrder::Relevance
        || state.search_genre_filter.is_some();
    if has_any_filter {
        push_pill(" ✕ Reset ".to_string(), false, SearchHit::ClearFilters);
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_genre_chips(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = state.theme();
    let mut spans: Vec<Span<'static>> = vec![Span::styled(
        "Genres: ",
        Style::default().fg(theme.text_dim),
    )];
    let mut cur_x = area.x.saturating_add(8);

    for &genre in &QUICK_GENRES {
        let active = state.search_genre_filter == Some(genre);
        let lbl = if active {
            format!(" ★ {genre} ")
        } else {
            format!(" {genre} ")
        };
        let w = crate::ui::bidi::display_width(&lbl) as u16;
        if cur_x + w > area.right() {
            break;
        }
        state.search_hitboxes.push((
            Rect::new(cur_x, area.y, w, 1),
            SearchHit::ToggleGenre(genre),
        ));
        let style = if active {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.secondary)
        };
        spans.push(Span::styled(lbl, style));
        spans.push(Span::raw(" "));
        cur_x = cur_x.saturating_add(w + 1);
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_empty_state(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.theme();
    let msg = if state.search_query.is_empty() && state.search_genre_filter.is_none() {
        vec![
            Line::from(""),
            Line::from(Span::styled(
                "Type an anime title above, or click any Genre / Filter pill to browse AniList live.",
                Style::default()
                    .fg(theme.text)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Tip: Press [Tab] to toggle Grid / Split view, or click Format / Status / Season / Sort pills.",
                Style::default().fg(theme.text_dim),
            )),
        ]
    } else {
        vec![
            Line::from(""),
            Line::from(Span::styled(
                "No anime matched your query & active filters.",
                Style::default()
                    .fg(Color::Rgb(251, 191, 36))
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Try clearing a filter pill or broadening your search term.",
                Style::default().fg(theme.text_dim),
            )),
        ]
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    frame.render_widget(
        Paragraph::new(msg).alignment(Alignment::Center).block(block),
        area,
    );
}

fn render_search_grid(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = state.theme();
    let cols = if area.width >= 132 {
        4usize
    } else if area.width >= 100 {
        3usize
    } else {
        2usize
    };
    let card_h: u16 = if area.height >= 24 { 11 } else { 8 };
    let visible_rows = (area.height / card_h).max(1) as usize;
    let total = state.search_results.len();
    let cursor = state.search_cursor.min(total.saturating_sub(1));
    state.search_cursor = cursor;

    let cursor_row = cursor / cols;
    if cursor_row < state.search_scroll {
        state.search_scroll = cursor_row;
    } else if cursor_row >= state.search_scroll + visible_rows {
        state.search_scroll = cursor_row + 1 - visible_rows;
    }

    let card_w = (area.width / cols as u16).max(16);
    let results_snapshot = state.search_results.clone();
    let has_img = state.has_image_support();

    for vis_r in 0..visible_rows {
        let row_idx = state.search_scroll + vis_r;
        for c in 0..cols {
            let idx = row_idx * cols + c;
            let Some(anime) = results_snapshot.get(idx) else {
                continue;
            };
            let rect = Rect::new(
                area.x + (c as u16) * card_w,
                area.y + (vis_r as u16) * card_h,
                card_w.min(area.right().saturating_sub(area.x + (c as u16) * card_w)),
                card_h.min(area.bottom().saturating_sub(area.y + (vis_r as u16) * card_h)),
            );
            if rect.width < 12 || rect.height < 6 {
                continue;
            }

            state
                .search_hitboxes
                .push((rect, SearchHit::SelectResult(idx)));
            state.ui_hitboxes.push((
                rect,
                crate::state::ContextTarget::SearchAnime {
                    anime: anime.clone(),
                    index: idx,
                },
            ));

            let selected = idx == cursor;
            state.queue_cover_if_needed(
                anime,
                if selected {
                    crate::state::CoverPriority::Focused
                } else {
                    crate::state::CoverPriority::Visible
                },
            );
            let blk = Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if selected {
                    theme.primary
                } else {
                    theme.border_idle
                }));
            let inner = blk.inner(rect);
            frame.render_widget(blk, rect);

            let card_cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(12.min(inner.width / 2)), Constraint::Min(8)])
                .split(inner);

            if has_img {
                if let Some(proto) = state.resolve_cover_protocol(
                    anime.id,
                    card_cols[0].width,
                    card_cols[0].height,
                    0.18,
                    true,
                ) {
                    frame.render_stateful_widget(hd_image_widget(), card_cols[0], proto);
                } else {
                    frame.render_widget(
                        HalfblockCover {
                            anime_id: anime.id,
                            title: anime.display_title(),
                        },
                        card_cols[0],
                    );
                }
            } else {
                frame.render_widget(
                    HalfblockCover {
                        anime_id: anime.id,
                        title: anime.display_title(),
                    },
                    card_cols[0],
                );
            }

            let meta_w = card_cols[1].width.saturating_sub(1) as usize;
            let title = crate::ui::bidi::truncate_to_width(anime.display_title(), meta_w);
            let score = anime
                .score
                .map(|s| format!("★ {:.1}", s as f32 / 10.0))
                .unwrap_or_else(|| "★ --".to_string());
            let eps = anime
                .episodes
                .map(|e| format!("{e} eps"))
                .unwrap_or_else(|| "? eps".to_string());
            let fmt = anime.format.as_deref().unwrap_or("ANIME");
            let year = anime
                .season_year
                .map(|y| y.to_string())
                .unwrap_or_default();
            let status_badge = match anime.status.as_deref() {
                Some("RELEASING") => ("AIRING", Color::Rgb(52, 211, 153)),
                Some("NOT_YET_RELEASED") => ("UPCOMING", Color::Rgb(251, 191, 36)),
                _ => (fmt, theme.secondary),
            };
            let genres_str = anime.genre_list().into_iter().take(2).collect::<Vec<_>>().join(" · ");

            let info_lines = vec![
                Line::from(Span::styled(
                    format!(" {title}"),
                    Style::default()
                        .fg(if selected { theme.primary } else { theme.text })
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(vec![
                    Span::styled(
                        format!(" {score} "),
                        Style::default()
                            .fg(Color::Rgb(251, 191, 36))
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("· {eps}"), Style::default().fg(theme.text_dim)),
                ]),
                Line::from(vec![
                    Span::styled(
                        format!(" [{}]", status_badge.0),
                        Style::default()
                            .fg(status_badge.1)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        if year.is_empty() {
                            String::new()
                        } else {
                            format!(" {year}")
                        },
                        Style::default().fg(theme.text_dim),
                    ),
                ]),
                Line::from(Span::styled(
                    format!(" {}", crate::ui::bidi::truncate_to_width(&genres_str, meta_w)),
                    Style::default().fg(theme.text_dim),
                )),
            ];
            frame.render_widget(Paragraph::new(info_lines).wrap(Wrap { trim: true }), card_cols[1]);
        }
    }
}

fn render_search_split(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(area);

    render_split_list(frame, cols[0], state);
    render_split_preview(frame, cols[1], state);
}

fn render_split_list(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = state.theme();
    let block = Block::default()
        .title(Span::styled(
            format!(" 󰘳 RESULTS ({}) ", state.search_results.len()),
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));

    let max_title = area.width.saturating_sub(22).max(10) as usize;
    let items: Vec<ListItem> = state
        .search_results
        .iter()
        .enumerate()
        .map(|(i, anime)| {
            let score = anime
                .score
                .map(|s| format!("{:.1}", s as f32 / 10.0))
                .unwrap_or_else(|| "--".to_string());
            let eps = anime
                .episodes
                .map(|e| format!("{e}e"))
                .unwrap_or_else(|| "?e".to_string());
            let selected = i == state.search_cursor;
            let style = if selected {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            let prefix = if selected { "▸ " } else { "  " };
            let title = crate::ui::bidi::truncate_to_width(anime.display_title(), max_title);
            ListItem::new(Line::from(vec![
                Span::styled(format!("{prefix}{title}"), style),
                Span::styled(
                    format!("  ★ {score} · {eps}"),
                    Style::default().fg(theme.text_dim),
                ),
            ]))
        })
        .collect();

    let mut list_state = ListState::default().with_selected(Some(state.search_cursor));
    frame.render_stateful_widget(List::new(items).block(block), area, &mut list_state);

    let inner = Rect::new(
        area.x + 1,
        area.y + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    let offset = list_state.offset();
    for (row_i, anime) in state
        .search_results
        .iter()
        .skip(offset)
        .take(inner.height as usize)
        .enumerate()
    {
        let row_rect = Rect::new(inner.x, inner.y + row_i as u16, inner.width, 1);
        state
            .search_hitboxes
            .push((row_rect, SearchHit::SelectResult(offset + row_i)));
        state.ui_hitboxes.push((
            row_rect,
            crate::state::ContextTarget::SearchAnime {
                anime: anime.clone(),
                index: offset + row_i,
            },
        ));
    }
}

fn render_split_preview(frame: &mut Frame, area: Rect, state: &mut AppState) {
    let theme = state.theme();
    let block = Block::default()
        .title(Span::styled(
            " ◈ PREVIEW ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_idle));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(anime) = state.search_results.get(state.search_cursor).cloned() else {
        return;
    };
    state.queue_cover_if_needed(&anime, crate::state::CoverPriority::Focused);

    let top_cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(14), Constraint::Min(10)])
        .split(Rect::new(inner.x, inner.y, inner.width, 10.min(inner.height)));

    if state.has_image_support() {
        if let Some(proto) = state.resolve_cover_protocol(
            anime.id,
            top_cols[0].width,
            top_cols[0].height,
            0.15,
            true,
        ) {
            frame.render_stateful_widget(hd_image_widget(), top_cols[0], proto);
        } else {
            frame.render_widget(
                HalfblockCover {
                    anime_id: anime.id,
                    title: anime.display_title(),
                },
                top_cols[0],
            );
        }
    } else {
        frame.render_widget(
            HalfblockCover {
                anime_id: anime.id,
                title: anime.display_title(),
            },
            top_cols[0],
        );
    }

    let score = anime
        .score
        .map(|s| format!("★ {:.1}", s as f32 / 10.0))
        .unwrap_or_else(|| "★ N/A".to_string());
    let eps = anime
        .episodes
        .map(|e| format!("{e} episodes"))
        .unwrap_or_else(|| "? episodes".to_string());
    let fmt = anime.format.as_deref().unwrap_or("ANIME");
    let year = anime
        .season_year
        .map(|y| y.to_string())
        .unwrap_or_else(|| "—".to_string());
    let genres = anime.genre_list().join(" · ");

    let meta = vec![
        Line::from(Span::styled(
            format!(" {}", anime.display_title()),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!(" {score} · {eps} · {fmt} · {year}"),
            Style::default().fg(theme.accent),
        )),
        Line::from(Span::styled(
            format!(" {genres}"),
            Style::default().fg(theme.secondary),
        )),
    ];
    frame.render_widget(Paragraph::new(meta).wrap(Wrap { trim: true }), top_cols[1]);

    if inner.height > 11 {
        let desc_rect = Rect::new(
            inner.x,
            inner.y + 11,
            inner.width,
            inner.height.saturating_sub(11),
        );
        let desc = anime
            .description
            .as_deref()
            .unwrap_or("No synopsis available.")
            .replace("<br>", " ")
            .replace("<i>", "")
            .replace("</i>", "");
        frame.render_widget(
            Paragraph::new(desc)
                .style(Style::default().fg(theme.text_dim))
                .wrap(Wrap { trim: true }),
            desc_rect,
        );
    }
}

fn render_footer(frame: &mut Frame, area: Rect, state: &AppState) {
    let theme = state.theme();
    let hints = Line::from(vec![
        Span::styled("[Enter / Click]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        Span::styled(" Open · ", Style::default().fg(theme.text_dim)),
        Span::styled("[Tab]", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
        Span::styled(" Grid/Split · ", Style::default().fg(theme.text_dim)),
        Span::styled("[Click Pills]", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
        Span::styled(" Filter/Genre · ", Style::default().fg(theme.text_dim)),
        Span::styled("[Esc]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        Span::styled(" Close", Style::default().fg(theme.text_dim)),
    ]);
    frame.render_widget(Paragraph::new(hints).alignment(Alignment::Center), area);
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
    fn test_search_engine_renders_filter_and_genre_hitboxes() {
        let backend = TestBackend::new(130, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut st = AppState::new();
        terminal.draw(|f| render_overlay(f, &mut st)).unwrap();
        assert!(st
            .search_hitboxes
            .iter()
            .any(|(_, h)| *h == SearchHit::CycleFormat));
        assert!(st
            .search_hitboxes
            .iter()
            .any(|(_, h)| *h == SearchHit::ToggleGenre("Action")));
    }
}
