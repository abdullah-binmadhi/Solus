//! Unified transparent right-click (and `.` key) context menu overlay.
//!
//! Renders a viewport-clamped floating menu anchored to the clicked cell,
//! displaying context-aware action labels alongside their keyboard shortcuts
//! so mouse and keyboard workflows stay in 1:1 parity.

use crate::state::{AppState, CategoryRow, ContextAction, ContextTarget};
use crate::ui::home::HomeData;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryTone {
    Primary,
    Normal,
    Secondary,
    Danger,
    Divider,
}

#[derive(Debug, Clone)]
pub struct ContextMenuEntry {
    pub action: Option<ContextAction>,
    pub label: String,
    pub shortcut: Option<&'static str>,
    pub tone: EntryTone,
}

impl ContextMenuEntry {
    fn item(
        action: ContextAction,
        label: impl Into<String>,
        shortcut: Option<&'static str>,
        tone: EntryTone,
    ) -> Self {
        Self {
            action: Some(action),
            label: label.into(),
            shortcut,
            tone,
        }
    }

    fn divider() -> Self {
        Self {
            action: None,
            label: String::new(),
            shortcut: None,
            tone: EntryTone::Divider,
        }
    }
}

fn menu_title(target: &ContextTarget, state: &AppState) -> String {
    let raw = match target {
        ContextTarget::HomeAnime { anime, .. }
        | ContextTarget::SearchAnime { anime, .. }
        | ContextTarget::CalendarItem { anime, .. } => anime.display_title().to_string(),
        ContextTarget::DetailEpisode { anime, episode } => {
            format!("{} · EP {episode}", anime.display_title())
        }
        ContextTarget::QueueItem { index } => state
            .queue
            .items
            .get(*index)
            .map(|q| format!("{} · EP {}", q.title, q.episode))
            .unwrap_or_else(|| "QUEUE ITEM".to_string()),
        ContextTarget::SavedPlaylist { index } => state
            .saved_playlists
            .get(*index)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "PLAYLIST".to_string()),
        ContextTarget::SavedPlaylistsEmpty => "PLAYLISTS".to_string(),
    };
    let clipped: String = raw.chars().take(28).collect();
    if raw.chars().count() > 28 {
        format!(" {clipped}… ")
    } else {
        format!(" {clipped} ")
    }
}

/// Build the ordered context menu rows for a given target.
pub fn build_entries(
    target: &ContextTarget,
    state: &AppState,
    home_data: &HomeData,
) -> Vec<ContextMenuEntry> {
    match target {
        ContextTarget::HomeAnime { anime, row, .. } => {
            let in_watchlist = home_data.watchlist.iter().any(|a| a.id == anime.id);
            let is_cw = *row == CategoryRow::ContinueWatching;
            let can_remove = matches!(row, CategoryRow::ContinueWatching | CategoryRow::Watchlist);
            let play_label = if is_cw {
                "Resume Episode"
            } else {
                "Play / Resume"
            };
            let wl_label = if in_watchlist {
                "Remove from Watchlist"
            } else {
                "Add to Watchlist"
            };

            let mut entries = vec![
                ContextMenuEntry::item(
                    ContextAction::PlayOrResume,
                    play_label,
                    Some("r"),
                    EntryTone::Primary,
                ),
                ContextMenuEntry::item(
                    ContextAction::OpenDetail,
                    "Open Details",
                    Some("Enter"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::item(
                    ContextAction::PlayWithOptions,
                    "Play with Options...",
                    Some("p"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::divider(),
                ContextMenuEntry::item(
                    ContextAction::ToggleWatchlist,
                    wl_label,
                    Some("+"),
                    EntryTone::Secondary,
                ),
                ContextMenuEntry::item(
                    ContextAction::EnqueueEpisode,
                    "Enqueue Next Episode",
                    Some("e"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::item(
                    ContextAction::OpenQueueHub,
                    "Queue & Saved Playlists",
                    Some("Q"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::item(
                    ContextAction::DownloadEpisode,
                    "Download Episodes",
                    Some("D"),
                    EntryTone::Normal,
                ),
            ];
            if can_remove {
                let remove_label = if is_cw {
                    "Remove from Continue Watching"
                } else {
                    "Remove from Watchlist"
                };
                entries.push(ContextMenuEntry::divider());
                entries.push(ContextMenuEntry::item(
                    ContextAction::RemoveFromRow,
                    remove_label,
                    Some("x"),
                    EntryTone::Danger,
                ));
            }
            entries
        }
        ContextTarget::DetailEpisode { episode, .. } => {
            let is_watched = state.watched_episodes.contains(episode);
            let watched_label = if is_watched {
                "Mark Unwatched"
            } else {
                "Mark Watched"
            };
            vec![
                ContextMenuEntry::item(
                    ContextAction::PlayOrResume,
                    format!("Play Episode {episode}"),
                    Some("Enter"),
                    EntryTone::Primary,
                ),
                ContextMenuEntry::item(
                    ContextAction::PlayWithOptions,
                    "Play with Options...",
                    Some("p"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::divider(),
                ContextMenuEntry::item(
                    ContextAction::EnqueueEpisode,
                    "Enqueue Episode",
                    Some("e"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::item(
                    ContextAction::BatchEnqueue,
                    "Batch Enqueue Range...",
                    Some("E"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::item(
                    ContextAction::OpenQueueHub,
                    "Queue & Saved Playlists",
                    Some("Q"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::divider(),
                ContextMenuEntry::item(
                    ContextAction::DownloadEpisode,
                    "Download Episode",
                    Some("D"),
                    EntryTone::Secondary,
                ),
                ContextMenuEntry::item(
                    ContextAction::ToggleWatched,
                    watched_label,
                    Some("w"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::item(
                    ContextAction::CastEpisode,
                    "Cast to TV",
                    Some("c"),
                    EntryTone::Normal,
                ),
            ]
        }
        ContextTarget::SearchAnime { anime, .. } | ContextTarget::CalendarItem { anime, .. } => {
            let in_watchlist = home_data.watchlist.iter().any(|a| a.id == anime.id);
            let wl_label = if in_watchlist {
                "Remove from Watchlist"
            } else {
                "Add to Watchlist"
            };
            vec![
                ContextMenuEntry::item(
                    ContextAction::OpenDetail,
                    "Open Details",
                    Some("Enter"),
                    EntryTone::Primary,
                ),
                ContextMenuEntry::item(
                    ContextAction::PlayOrResume,
                    "Play / Resume",
                    Some("r"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::divider(),
                ContextMenuEntry::item(
                    ContextAction::ToggleWatchlist,
                    wl_label,
                    Some("+"),
                    EntryTone::Secondary,
                ),
                ContextMenuEntry::item(
                    ContextAction::EnqueueEpisode,
                    "Enqueue Next Episode",
                    Some("e"),
                    EntryTone::Normal,
                ),
            ]
        }
        ContextTarget::QueueItem { .. } => {
            let all_subs_off = !state.queue.items.is_empty()
                && state.queue.items.iter().all(|q| {
                    matches!(
                        q.sub_lang.trim().to_ascii_lowercase().as_str(),
                        "none" | "off" | "no" | "no subtitles"
                    )
                });
            let bulk_sub_label = if all_subs_off {
                "Set All Queue Subs -> English"
            } else {
                "Set All Queue Subs -> No Subtitles"
            };
            vec![
                ContextMenuEntry::item(
                    ContextAction::QueuePlayNow,
                    "Play Now",
                    Some("Enter"),
                    EntryTone::Primary,
                ),
                ContextMenuEntry::item(
                    ContextAction::QueueMoveUp,
                    "Move Up",
                    Some("K"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::item(
                    ContextAction::QueueMoveDown,
                    "Move Down",
                    Some("J"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::divider(),
                ContextMenuEntry::item(
                    ContextAction::QueueToggleAllSubs,
                    bulk_sub_label,
                    Some("N"),
                    EntryTone::Secondary,
                ),
                ContextMenuEntry::item(
                    ContextAction::QueueSaveAsPlaylist,
                    "Save Queue as Playlist...",
                    Some("s"),
                    EntryTone::Secondary,
                ),
                ContextMenuEntry::item(
                    ContextAction::QueueRemoveItem,
                    "Remove from Queue",
                    Some("d"),
                    EntryTone::Danger,
                ),
                ContextMenuEntry::item(
                    ContextAction::QueueClearAll,
                    "Clear Entire Queue",
                    Some("C"),
                    EntryTone::Danger,
                ),
            ]
        }
        ContextTarget::SavedPlaylist { .. } => {
            vec![
                ContextMenuEntry::item(
                    ContextAction::PlaylistLoadReplace,
                    "Load into Queue",
                    Some("Enter"),
                    EntryTone::Primary,
                ),
                ContextMenuEntry::item(
                    ContextAction::PlaylistAppendQueue,
                    "Append to Current Queue",
                    Some("a"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::divider(),
                ContextMenuEntry::item(
                    ContextAction::PlaylistExport,
                    "Export Playlist...",
                    Some("w"),
                    EntryTone::Secondary,
                ),
                ContextMenuEntry::item(
                    ContextAction::PlaylistImport,
                    "Import Playlist...",
                    Some("i"),
                    EntryTone::Normal,
                ),
                ContextMenuEntry::divider(),
                ContextMenuEntry::item(
                    ContextAction::PlaylistDelete,
                    "Delete Playlist",
                    Some("x"),
                    EntryTone::Danger,
                ),
            ]
        }
        ContextTarget::SavedPlaylistsEmpty => {
            vec![
                ContextMenuEntry::item(
                    ContextAction::QueueSaveAsPlaylist,
                    "Save Queue as Playlist...",
                    Some("s"),
                    EntryTone::Primary,
                ),
                ContextMenuEntry::item(
                    ContextAction::PlaylistImport,
                    "Import Playlist...",
                    Some("I"),
                    EntryTone::Secondary,
                ),
            ]
        }
    }
}

/// Compute the clamped popup rectangle so the menu always fits inside `frame_area`.
pub fn compute_menu_rect(
    frame_area: Rect,
    anchor_x: u16,
    anchor_y: u16,
    entries: &[ContextMenuEntry],
) -> Rect {
    let max_row_w = entries
        .iter()
        .map(|e| {
            let shortcut_w = e.shortcut.map(|s| s.len() + 4).unwrap_or(0);
            e.label.chars().count() + shortcut_w + 6
        })
        .max()
        .unwrap_or(28);
    let desired_w = (max_row_w as u16).clamp(30, 42);
    let menu_w = desired_w.min(frame_area.width.saturating_sub(2).max(20));
    let menu_h = (entries.len() as u16 + 2).min(frame_area.height.saturating_sub(2).max(4));

    let x = if anchor_x.saturating_add(menu_w) <= frame_area.right() {
        anchor_x
    } else {
        frame_area.right().saturating_sub(menu_w)
    };
    let y = if anchor_y.saturating_add(menu_h) <= frame_area.bottom() {
        anchor_y
    } else {
        frame_area.bottom().saturating_sub(menu_h)
    };
    Rect::new(x, y, menu_w, menu_h)
}

/// Render the unified transparent right-click context menu on top of the current screen.
pub fn render_overlay(frame: &mut Frame, state: &mut AppState, home_data: &HomeData) {
    let Some(menu) = state.context_menu.clone() else {
        return;
    };

    let theme = state.theme();
    let entries = build_entries(&menu.target, state, home_data);
    let actionable_count = entries.iter().filter(|e| e.action.is_some()).count();
    let cursor = if actionable_count == 0 {
        0
    } else {
        menu.cursor.min(actionable_count - 1)
    };

    let rect = compute_menu_rect(frame.area(), menu.anchor_x, menu.anchor_y, &entries);
    frame.render_widget(Clear, rect);

    let title = menu_title(&menu.target, state);
    let block = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.border_focus));

    let inner = block.inner(rect);
    frame.render_widget(block, rect);

    let inner_w = inner.width as usize;
    let mut hitboxes: Vec<(Rect, ContextAction)> = Vec::new();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut action_idx = 0usize;

    for (row_offset, entry) in entries.into_iter().enumerate() {
        if row_offset as u16 >= inner.height {
            break;
        }
        let row_y = inner.y + row_offset as u16;
        if let Some(act) = entry.action {
            let selected = action_idx == cursor;
            action_idx += 1;
            hitboxes.push((Rect::new(inner.x, row_y, inner.width, 1), act));

            let prefix = if selected { " ▸ " } else { "   " };
            let shortcut_str = entry
                .shortcut
                .map(|s| format!("[{s}] "))
                .unwrap_or_default();
            let shortcut_w = shortcut_str.chars().count();
            let label_budget = inner_w.saturating_sub(3 + shortcut_w + 1);
            let label_fit: String = entry.label.chars().take(label_budget).collect();
            let label_w = label_fit.chars().count();
            let pad = inner_w.saturating_sub(3 + label_w + shortcut_w).max(1);

            let base_fg = match entry.tone {
                EntryTone::Primary => theme.primary,
                EntryTone::Normal => theme.text,
                EntryTone::Secondary => theme.secondary,
                EntryTone::Danger => Color::Rgb(248, 113, 113),
                EntryTone::Divider => theme.divider,
            };
            let row_bg = if selected {
                Color::Rgb(28, 32, 48)
            } else {
                Color::Reset
            };
            let fg = if selected { Color::White } else { base_fg };
            let shortcut_fg = if selected {
                theme.primary
            } else {
                theme.text_dim
            };

            lines.push(Line::from(vec![
                Span::styled(
                    prefix,
                    Style::default()
                        .fg(theme.primary)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    label_fit,
                    Style::default()
                        .fg(fg)
                        .bg(row_bg)
                        .add_modifier(if selected {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Span::styled(" ".repeat(pad), Style::default().bg(row_bg)),
                Span::styled(shortcut_str, Style::default().fg(shortcut_fg).bg(row_bg)),
            ]));
        } else {
            let sep = "─".repeat(inner_w);
            lines.push(Line::from(Span::styled(
                sep,
                Style::default().fg(theme.divider),
            )));
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);

    if let Some(ref mut active) = state.context_menu {
        active.cursor = cursor;
        active.rect = rect;
        active.hitboxes = hitboxes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::cache::Anime;
    use ratatui::{backend::TestBackend, Terminal};

    fn sample_anime(id: i64, title: &str) -> Anime {
        Anime {
            id,
            title_romaji: title.to_string(),
            title_english: Some(title.to_string()),
            episodes: Some(12),
            status: Some("FINISHED".to_string()),
            score: Some(85),
            ..Anime::default()
        }
    }

    #[test]
    fn test_home_context_menu_includes_shortcuts_and_contextual_remove() {
        let state = AppState::new();
        let anime = sample_anime(1, "Frieren");
        let mut home = HomeData::empty();
        home.watchlist.push(anime.clone());

        let cw_entries = build_entries(
            &ContextTarget::HomeAnime {
                anime: anime.clone(),
                row: CategoryRow::ContinueWatching,
                index: 0,
            },
            &state,
            &home,
        );
        assert!(cw_entries
            .iter()
            .any(|e| e.action == Some(ContextAction::RemoveFromRow)));
        assert!(cw_entries
            .iter()
            .any(|e| e.action == Some(ContextAction::ToggleWatchlist)
                && e.label.contains("Remove from Watchlist")
                && e.shortcut == Some("+")));

        let trending_entries = build_entries(
            &ContextTarget::HomeAnime {
                anime,
                row: CategoryRow::Trending,
                index: 0,
            },
            &state,
            &home,
        );
        assert!(!trending_entries
            .iter()
            .any(|e| e.action == Some(ContextAction::RemoveFromRow)));
    }

    #[test]
    fn test_context_menu_clamps_to_viewport_and_records_hitboxes() {
        let mut state = AppState::new();
        let home = HomeData::empty();
        let anime = sample_anime(42, "Solo Leveling");
        state.open_context_menu(
            ContextTarget::DetailEpisode { anime, episode: 5 },
            95,
            28,
        );

        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render_overlay(f, &mut state, &home))
            .unwrap();

        let menu = state.context_menu.as_ref().unwrap();
        assert!(menu.rect.right() <= 100);
        assert!(menu.rect.bottom() <= 30);
        assert!(!menu.hitboxes.is_empty());
        assert_eq!(menu.hitboxes[0].1, ContextAction::PlayOrResume);
    }

    #[test]
    fn test_hit_test_prefers_topmost_child_hitbox() {
        let mut state = AppState::new();
        let pane = Rect::new(50, 5, 40, 20);
        let row = Rect::new(51, 7, 38, 1);
        state
            .ui_hitboxes
            .push((pane, ContextTarget::SavedPlaylistsEmpty));
        state
            .ui_hitboxes
            .push((row, ContextTarget::SavedPlaylist { index: 2 }));

        assert!(matches!(
            state.hit_test_context_target(55, 7),
            Some(ContextTarget::SavedPlaylist { index: 2 })
        ));
        assert!(matches!(
            state.hit_test_context_target(55, 15),
            Some(ContextTarget::SavedPlaylistsEmpty)
        ));
        assert!(state.hit_test_context_target(5, 5).is_none());
    }
}
