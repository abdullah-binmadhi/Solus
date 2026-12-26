//! Interactive Solus Shortcut Guide (`?`) for both Sprout & Savage modes,
//! Sprout/Savage Mode Picker modal, and Toast Banner.

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph, Wrap},
    Frame,
};

use crate::state::{AppState, HelpCategory, HelpHit};
use crate::ui::theme::ThemePalette;

struct ShortcutEntry {
    key: &'static str,
    desc: &'static str,
}

struct GuideSection {
    category: HelpCategory,
    title: &'static str,
    subtitle: &'static str,
    entries: &'static [ShortcutEntry],
}

const SPROUT_BROWSING_ENTRIES: &[ShortcutEntry] = &[
    ShortcutEntry {
        key: "Arrows / h j k l",
        desc: "Move across anime posters (mouse wheel works too)",
    },
    ShortcutEntry {
        key: "1 – 6  or  Tab",
        desc: "Switch shelves: Resume, Watchlist, Trending, Popular, Top Rated & Seasonal",
    },
    ShortcutEntry {
        key: "Enter / Click",
        desc: "Open an anime's page to browse episodes and similar shows",
    },
    ShortcutEntry {
        key: "/",
        desc: "Search anime by name, genre, year, season, or format",
    },
    ShortcutEntry {
        key: "Right-Click",
        desc: "Open a quick menu on any poster, episode, search result, or queue item",
    },
    ShortcutEntry {
        key: "+",
        desc: "Add to your watchlist or update your watch status",
    },
    ShortcutEntry {
        key: "r / R",
        desc: "Jump into your next episode (r) or refresh your lists (R)",
    },
    ShortcutEntry {
        key: "s / t",
        desc: "Open Settings (s) or switch color theme (t)",
    },
];

const SAVAGE_BROWSING_ENTRIES: &[ShortcutEntry] = &[
    ShortcutEntry {
        key: "Arrows / h j k l",
        desc: "Move across shelves and spotlight cards (mouse wheel works too)",
    },
    ShortcutEntry {
        key: "1 – 6  or  Click",
        desc: "Jump directly to Resume, Watchlist, Trending, Popular, Top Rated, or Seasonal",
    },
    ShortcutEntry {
        key: "Enter / Click",
        desc: "Open an anime's page, episodes, and similar shows",
    },
    ShortcutEntry {
        key: "/",
        desc: "Search anime by name, genre, year, season, or format",
    },
    ShortcutEntry {
        key: "Right-Click",
        desc: "Open a quick menu on any card, episode, calendar item, or queue item",
    },
    ShortcutEntry {
        key: "+ / x",
        desc: "Add or update your watchlist (+) or remove from Continue Watching (x)",
    },
    ShortcutEntry {
        key: "r / R",
        desc: "Resume your next episode (r) or refresh your lists (R)",
    },
    ShortcutEntry {
        key: "s / t",
        desc: "Open Settings (s) or switch color theme (t)",
    },
];

const SHARED_SECTIONS: &[GuideSection] = &[
    GuideSection {
        category: HelpCategory::Detail,
        title: "ANIME PAGE & EPISODES",
        subtitle: "Pick episodes, audio language, video quality, and subtitles",
        entries: &[
            ShortcutEntry {
                key: "Enter / Click Art",
                desc: "Play the selected episode right away (clicking the cover art also starts playback)",
            },
            ShortcutEntry {
                key: "o / p",
                desc: "Open Watch Options to pick quality, subtitles, Sub/Dub, or video source",
            },
            ShortcutEntry {
                key: "d",
                desc: "Switch between Japanese audio (Sub) and English audio (Dub) for this show",
            },
            ShortcutEntry {
                key: "v",
                desc: "Switch between a compact episode list and large thumbnail cards",
            },
            ShortcutEntry {
                key: "Tab / w",
                desc: "Jump to Similar Shows (Tab) or mark an episode watched (w)",
            },
        ],
    },
    GuideSection {
        category: HelpCategory::Playback,
        title: "WHILE WATCHING (VIDEO PLAYER)",
        subtitle: "Controls inside the video window — works with keyboard or mouse",
        entries: &[
            ShortcutEntry {
                key: "Space  /  ← →",
                desc: "Play or pause, or skip backward and forward 5 seconds",
            },
            ShortcutEntry {
                key: "Bottom-Right Pill",
                desc: "Hover the corner and click [1080p ▴] to switch video quality or Anime4K sharpness live",
            },
            ShortcutEntry {
                key: "a",
                desc: "Cycle Anime4K picture sharpness (Off → Balanced → Ultra) while watching",
            },
            ShortcutEntry {
                key: "Tab / n",
                desc: "Skip the opening or ending (Tab) or jump to the next episode (n)",
            },
            ShortcutEntry {
                key: "y / S",
                desc: "Auto-sync subtitles to voices (y) or nudge subtitle timing (S)",
            },
            ShortcutEntry {
                key: "p / P",
                desc: "Pop out a floating mini-player (p) or change its corner and size (P)",
            },
            ShortcutEntry {
                key: "i / f",
                desc: "Show or hide playback info (i) or toggle fullscreen (f)",
            },
        ],
    },
    GuideSection {
        category: HelpCategory::QueueDownloads,
        title: "WATCH QUEUE & OFFLINE DOWNLOADS",
        subtitle: "Line up episodes for later or save them to watch offline",
        entries: &[
            ShortcutEntry {
                key: "Q",
                desc: "Open your Watch Queue and saved playlists (reorder, save, or share)",
            },
            ShortcutEntry {
                key: "e / E",
                desc: "Add one episode (e) or a range of episodes (E) to your Watch Queue",
            },
            ShortcutEntry {
                key: "Shift + D",
                desc: "Download episodes to watch offline with synced subtitles",
            },
        ],
    },
    GuideSection {
        category: HelpCategory::TrackersTools,
        title: "TOOLS, SYNC & SETTINGS",
        subtitle: "Accounts, proxy tunnel, calendar, phone remote, and bug reports",
        entries: &[
            ShortcutEntry {
                key: "L",
                desc: "Connect AniList or MyAnimeList to keep your progress synced automatically",
            },
            ShortcutEntry {
                key: "c / a",
                desc: "Open the 7-Day Release Calendar (c) or your personal Watch Stats (a)",
            },
            ShortcutEntry {
                key: "w",
                desc: "Open the Discovery Wizard to find anime tailored to your taste",
            },
            ShortcutEntry {
                key: "m / P",
                desc: "Control playback from your phone (m) or switch local user profiles (P)",
            },
            ShortcutEntry {
                key: "s  (Proxy & Help)",
                desc: "Open Settings to configure Proxy / VPN Tunnel, graphics mode, or export a Bug Report",
            },
            ShortcutEntry {
                key: "u / Esc / q",
                desc: "What's New & Updates (u)  ·  Go back (Esc)  ·  Quit Solus (q)",
            },
        ],
    },
];

enum GuideRow {
    Spacer,
    Heading(&'static str, &'static str),
    Entry(&'static str, &'static str),
}

fn build_guide_rows(category: HelpCategory, is_sprout: bool) -> Vec<GuideRow> {
    let mut rows = Vec::new();
    let mut push_sec =
        |title: &'static str, subtitle: &'static str, entries: &'static [ShortcutEntry]| {
            if !rows.is_empty() {
                rows.push(GuideRow::Spacer);
            }
            rows.push(GuideRow::Heading(title, subtitle));
            for e in entries {
                rows.push(GuideRow::Entry(e.key, e.desc));
            }
        };

    if category == HelpCategory::All || category == HelpCategory::Browsing {
        if is_sprout {
            push_sec(
                "HOME SCREEN (SPROUT MODE)",
                "Move around posters, search anime, and manage your watchlist",
                SPROUT_BROWSING_ENTRIES,
            );
        } else {
            push_sec(
                "HOME SCREEN (SAVAGE MODE)",
                "Move across shelves and spotlight cards, search, and manage your watchlist",
                SAVAGE_BROWSING_ENTRIES,
            );
        }
    }
    for sec in SHARED_SECTIONS {
        if category == HelpCategory::All || sec.category == category {
            push_sec(sec.title, sec.subtitle, sec.entries);
        }
    }
    rows
}

fn wrap_description(text: &str, max_w: usize) -> Vec<String> {
    let w = max_w.max(12);
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let wlen = crate::ui::bidi::display_width(word);
        let clen = crate::ui::bidi::display_width(&cur);
        if cur.is_empty() {
            cur.push_str(word);
        } else if clen + 1 + wlen <= w {
            cur.push(' ');
            cur.push_str(word);
        } else {
            out.push(cur);
            cur = word.to_string();
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub fn modal_pct(area: Rect) -> (u16, u16) {
    if area.width < 94 || area.height < 26 {
        (96, 92)
    } else {
        (84, 84)
    }
}

pub fn mode_picker_rect(area: Rect) -> Rect {
    let w = (area.width * 78 / 100).clamp(54.min(area.width), 96.min(area.width));
    let h = (area.height * 64 / 100).clamp(18.min(area.height), 26.min(area.height));
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

/// Render the clean, plain-English Solus Shortcut Guide & Quick-Launch Hub (`?`).
pub fn render_overlay(frame: &mut Frame, state: &mut AppState) {
    state.help_hitboxes.clear();
    let area = crate::state::modal_rect_for(
        frame.area(),
        &crate::state::Screen::Help,
        state.modal_proportion,
        state.is_sprout_mode(),
    );
    frame.render_widget(Clear, area);

    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);
    let is_sprout = state.is_sprout_mode();
    let inner_w_est = area.width.saturating_sub(4) as usize;
    let key_col_w: usize = if inner_w_est >= 82 { 20 } else { 17 };
    let desc_col_w = inner_w_est.saturating_sub(key_col_w + 6).max(18);

    let raw_rows = build_guide_rows(state.help_category, is_sprout);
    let mut rendered_lines: Vec<Line<'static>> = Vec::new();
    let show_subtitles = inner_w_est >= 68;
    for row in raw_rows {
        match row {
            GuideRow::Spacer => rendered_lines.push(Line::raw("")),
            GuideRow::Heading(h, sub) => {
                if show_subtitles {
                    rendered_lines.push(Line::from(vec![
                        Span::styled(
                            format!(" ▸ {h}"),
                            Style::default()
                                .fg(theme.secondary)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled("  —  ", Style::default().fg(theme.divider)),
                        Span::styled(sub, Style::default().fg(theme.text_dim)),
                    ]));
                } else {
                    rendered_lines.push(Line::from(Span::styled(
                        format!(" ▸ {h}"),
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD),
                    )));
                }
            }
            GuideRow::Entry(k, desc) => {
                let wrapped = wrap_description(desc, desc_col_w);
                for (wi, seg) in wrapped.into_iter().enumerate() {
                    let key_txt = if wi == 0 {
                        let k_w = crate::ui::bidi::display_width(k);
                        let pad = key_col_w.saturating_sub(k_w);
                        format!("  {k}{} ", " ".repeat(pad))
                    } else {
                        format!("  {} ", " ".repeat(key_col_w))
                    };
                    rendered_lines.push(Line::from(vec![
                        Span::styled(
                            key_txt,
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled("│ ", Style::default().fg(theme.divider)),
                        Span::styled(seg, Style::default().fg(theme.text)),
                    ]));
                }
            }
        }
    }

    let list_h = area.height.saturating_sub(9).max(3) as usize;
    let total_lines = rendered_lines.len();
    let max_scroll = total_lines.saturating_sub(list_h) as u16;
    state.help_max_scroll = max_scroll;
    state.help_scroll = state.help_scroll.min(max_scroll);

    let scroll_badge = if total_lines > list_h {
        let start = state.help_scroll as usize + 1;
        let end = (state.help_scroll as usize + list_h).min(total_lines);
        format!(" {start}–{end} of {total_lines} · ↑/↓ Scroll ")
    } else {
        " All visible ".to_string()
    };
    let title_prefix = " ◈ SHORTCUT GUIDE ";
    let sep_mid = "· ";
    let mode_lbl = if is_sprout {
        "[Mode: Sprout ⇄]"
    } else {
        "[Mode: Savage ⇄]"
    };

    let outer = Block::default()
        .title(Line::from(vec![
            Span::styled(
                title_prefix,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(sep_mid, Style::default().fg(theme.divider)),
            Span::styled(
                format!("{mode_lbl} "),
                Style::default()
                    .fg(if is_sprout { emerald } else { theme.accent })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("·", Style::default().fg(theme.divider)),
            Span::styled(scroll_badge, Style::default().fg(theme.text_dim)),
        ]))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));

    // Register clickable Mode Toggle pill with exact display-width alignment on the top border
    let mode_pill_x = area.x
        .saturating_add(1) // left corner border cell
        .saturating_add(crate::ui::bidi::display_width(title_prefix) as u16)
        .saturating_add(crate::ui::bidi::display_width(sep_mid) as u16);
    let mode_pill_w = crate::ui::bidi::display_width(mode_lbl) as u16;
    if mode_pill_x.saturating_add(mode_pill_w) < area.right() {
        state.help_hitboxes.push((
            Rect::new(mode_pill_x, area.y, mode_pill_w, 1),
            HelpHit::ToggleUiMode,
        ));
    }

    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 32 || inner.height < 10 {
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
        .horizontal_margin(1)
        .constraints([
            Constraint::Length(1), // 0: Numbered Category Tabs + Esc Close
            Constraint::Length(1), // 1: Hairline divider
            Constraint::Min(4),    // 2: Scrollable Shortcut List + Scrollbar
            Constraint::Length(1), // 3: Hairline divider
            Constraint::Length(3), // 4: 2-Row Clickable Quick Launch Dock
        ])
        .split(inner);

    // 0. Numbered Category Filter Tabs ([1] All  [2] Home  [3] Episodes  [4] Player  [5] Queue  [6] Tools)
    let mut tab_spans: Vec<Span<'static>> = Vec::new();
    let mut tx = chunks[0].x;
    let close_lbl = "[Esc Close]";
    let close_w = crate::ui::bidi::display_width(close_lbl) as u16;
    let max_tx = chunks[0].right().saturating_sub(close_w + 1);
    for (idx, cat) in HelpCategory::ALL.iter().copied().enumerate() {
        let active = state.help_category == cat;
        let num = idx + 1;
        let lbl = if active {
            format!("[{num} {}]", cat.label())
        } else {
            format!(" {num} {} ", cat.label())
        };
        let w = crate::ui::bidi::display_width(&lbl) as u16;
        if tx.saturating_add(w) > max_tx {
            break;
        }
        state
            .help_hitboxes
            .push((Rect::new(tx, chunks[0].y, w, 1), HelpHit::SelectCategory(cat)));
        tab_spans.push(Span::styled(
            lbl,
            if active {
                Style::default()
                    .fg(if is_sprout { emerald } else { theme.primary })
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            },
        ));
        tab_spans.push(Span::raw(" "));
        tx = tx.saturating_add(w + 1);
    }
    let gap = chunks[0].right().saturating_sub(tx.saturating_add(close_w)) as usize;
    if gap > 0 {
        tab_spans.push(Span::raw(" ".repeat(gap)));
    }
    let close_x = chunks[0].right().saturating_sub(close_w);
    state
        .help_hitboxes
        .push((Rect::new(close_x, chunks[0].y, close_w, 1), HelpHit::Close));
    tab_spans.push(Span::styled(close_lbl, Style::default().fg(theme.text_dim)));
    frame.render_widget(Paragraph::new(Line::from(tab_spans)), chunks[0]);

    // 1. Hairline divider
    let div_str = "─".repeat(chunks[1].width as usize);
    frame.render_widget(
        Paragraph::new(Span::styled(div_str.clone(), Style::default().fg(theme.divider))),
        chunks[1],
    );

    // 2. Scrollable Shortcut List + Right-edge proportional scrollbar
    let list_area = chunks[2];
    let has_sb = total_lines > list_area.height as usize && list_area.width >= 20;
    let text_area = Rect::new(
        list_area.x,
        list_area.y,
        list_area.width.saturating_sub(if has_sb { 2 } else { 0 }),
        list_area.height,
    );
    let visible: Vec<Line<'static>> = rendered_lines
        .into_iter()
        .skip(state.help_scroll as usize)
        .take(list_area.height as usize)
        .collect();
    frame.render_widget(Paragraph::new(visible), text_area);

    if has_sb && list_area.height >= 2 {
        let sb_x = list_area.right().saturating_sub(1);
        let sb_h = list_area.height as usize;
        let thumb_h = ((sb_h * sb_h) / total_lines.max(1)).clamp(1, sb_h);
        let max_top = sb_h.saturating_sub(thumb_h);
        let thumb_top = if max_scroll > 0 {
            ((state.help_scroll as usize) * max_top) / (max_scroll as usize)
        } else {
            0
        };
        let mut sb_lines = Vec::with_capacity(sb_h);
        for row in 0..sb_h {
            if row >= thumb_top && row < thumb_top + thumb_h {
                sb_lines.push(Line::from(Span::styled("█", Style::default().fg(theme.primary))));
            } else {
                sb_lines.push(Line::from(Span::styled("│", Style::default().fg(theme.divider))));
            }
        }
        frame.render_widget(
            Paragraph::new(sb_lines),
            Rect::new(sb_x, list_area.y, 1, list_area.height),
        );
    }

    // 3. Hairline divider
    frame.render_widget(
        Paragraph::new(Span::styled(div_str, Style::default().fg(theme.divider))),
        chunks[3],
    );

    // 4. Interactive 2-Row Quick-Launch Dock
    let dock_rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(chunks[4]);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                " QUICK JUMP ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "(Click or press key · [1-6 / ←→] Tabs · [↑↓ / Wheel] Scroll)",
                Style::default().fg(theme.text_dim),
            ),
        ])),
        dock_rows[0],
    );

    let row1_actions: &[(&str, HelpHit, Color)] = &[
        ("[/] Search", HelpHit::OpenSearch, theme.primary),
        ("[Q] Queue", HelpHit::OpenQueue, Color::Rgb(251, 191, 36)),
        ("[c] Calendar", HelpHit::OpenCalendar, emerald),
        ("[w] Discover", HelpHit::OpenWizard, theme.accent),
        ("[a] Stats", HelpHit::OpenAnalytics, theme.secondary),
        ("[L] Accounts", HelpHit::OpenLogin, emerald),
    ];
    let row2_actions: &[(&str, HelpHit, Color)] = &[
        ("[s] Settings", HelpHit::OpenSettings, theme.primary),
        ("[p] Proxy", HelpHit::OpenProxy, emerald),
        ("[m] Remote", HelpHit::OpenRemote, theme.secondary),
        ("[P] Profile", HelpHit::OpenProfile, Color::Rgb(251, 191, 36)),
        ("[T] Theme", HelpHit::CycleTheme, theme.accent),
        ("[u] Updates", HelpHit::OpenUpdates, emerald),
        ("[q] Quit", HelpHit::Quit, Color::Rgb(239, 68, 68)),
    ];

    for (row_area, actions) in [(dock_rows[1], row1_actions), (dock_rows[2], row2_actions)] {
        let mut spans: Vec<Span<'static>> = vec![Span::raw("  ")];
        let mut fx = row_area.x.saturating_add(2);
        let max_fx = row_area.right();
        let gap_w: u16 = if row_area.width >= 92 { 3 } else { 2 };
        let gap_str = " ".repeat(gap_w as usize);
        for &(lbl, hit, col) in actions {
            let w = crate::ui::bidi::display_width(lbl) as u16;
            if fx.saturating_add(w) > max_fx {
                break;
            }
            state
                .help_hitboxes
                .push((Rect::new(fx, row_area.y, w, 1), hit));
            spans.push(Span::styled(
                lbl,
                Style::default().fg(col).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::raw(gap_str.clone()));
            fx = fx.saturating_add(w + gap_w);
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), row_area);
    }
}

/// Render the startup Sprout & Savage Mode Picker modal (shown on every launch, switchable anytime in Settings or Help).
pub fn render_mode_picker_modal(frame: &mut Frame, state: &mut AppState) {
    let theme = state.theme();
    let area = mode_picker_rect(frame.area());
    frame.render_widget(Clear, area);

    let outer = Block::default()
        .title(Span::styled(
            " ◈ WELCOME TO SOLUS — PICK YOUR VIBE ◈ ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary));
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width < 32 || inner.height < 12 {
        return;
    }

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .horizontal_margin(2)
        .vertical_margin(1)
        .constraints([
            Constraint::Length(2),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "Pick your vibe — you can switch anytime in ",
                Style::default().fg(theme.text_dim),
            ),
            Span::styled(
                "Settings ",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "[s]",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" or ", Style::default().fg(theme.text_dim)),
            Span::styled(
                "Help [?]",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(".", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true }),
        rows[0],
    );

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Fill(1),
            Constraint::Length(2),
            Constraint::Fill(1),
        ])
        .split(rows[1]);
    let sprout_rect = cols[0];
    let savage_rect = cols[2];
    state.mode_picker_hitboxes = [Some(sprout_rect), Some(savage_rect)];

    let emerald = Color::Rgb(52, 211, 153);
    let sky = Color::Rgb(125, 211, 252);
    let gold = Color::Rgb(251, 191, 36);
    let dim = Style::default().fg(theme.text_dim);
    let rule_w = sprout_rect.width.saturating_sub(6) as usize;
    let divider_str = "─".repeat(rule_w.max(10));

    // Left Card: SPROUT MODE
    let sprout_selected = state.mode_picker_lite;
    let sprout_blk = Block::default()
        .title(Span::styled(
            if sprout_selected {
                " ★ SPROUT MODE (Recommended) "
            } else {
                " SPROUT MODE (Recommended) "
            },
            Style::default()
                .fg(if sprout_selected { emerald } else { theme.text })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if sprout_selected {
            emerald
        } else {
            theme.border_idle
        }))
        .padding(Padding::new(2, 2, 1, 1));

    let sprout_kw = Style::default().fg(emerald).add_modifier(Modifier::BOLD);
    let sprout_lines = vec![
        Line::from(Span::styled(
            "Clean, full-canvas anime poster gallery.",
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            divider_str.clone(),
            Style::default().fg(if sprout_selected { emerald } else { theme.border_idle }),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("◆ ", sprout_kw),
            Span::styled("2-Row Poster Gallery", sprout_kw),
            Span::styled(", zero clutter", dim),
        ]),
        Line::from(vec![
            Span::styled("◆ ", sprout_kw),
            Span::styled("Simple ", Style::default().fg(gold).add_modifier(Modifier::BOLD)),
            Span::styled("Settings, Quality & Anime4K", Style::default().fg(theme.text)),
        ]),
        Line::from(vec![
            Span::styled("◆ ", sprout_kw),
            Span::styled("Auto-Skip Intros, Synced Subs & Downloads", Style::default().fg(sky).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(vec![
            Span::styled("◆ ", sprout_kw),
            Span::styled("Click-everything mouse support", sprout_kw),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Best for: ", sprout_kw),
            Span::styled("chill everyday watching", dim),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(sprout_lines)
            .block(sprout_blk)
            .wrap(Wrap { trim: true }),
        sprout_rect,
    );

    // Right Card: SAVAGE MODE
    let savage_selected = !state.mode_picker_lite;
    let savage_blk = Block::default()
        .title(Span::styled(
            if savage_selected {
                " ★ SAVAGE MODE "
            } else {
                " SAVAGE MODE "
            },
            Style::default()
                .fg(if savage_selected { theme.primary } else { theme.text })
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if savage_selected {
            theme.primary
        } else {
            theme.border_idle
        }))
        .padding(Padding::new(2, 2, 1, 1));

    let savage_kw = Style::default()
        .fg(theme.primary)
        .add_modifier(Modifier::BOLD);
    let savage_lines = vec![
        Line::from(Span::styled(
            "Spotlight banner & all advanced controls.",
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            divider_str,
            Style::default().fg(if savage_selected { theme.primary } else { theme.border_idle }),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled("◆ ", savage_kw),
            Span::styled("Spotlight Banner", savage_kw),
            Span::styled(" + Live Player Stats", dim),
        ]),
        Line::from(vec![
            Span::styled("◆ ", savage_kw),
            Span::styled("All Settings Tabs", Style::default().fg(gold).add_modifier(Modifier::BOLD)),
            Span::styled(" & Detailed Options", dim),
        ]),
        Line::from(vec![
            Span::styled("◆ ", savage_kw),
            Span::styled("Auto Quality, Smooth Motion & Mini-Player", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
        ]),
        Line::from(vec![
            Span::styled("◆ ", savage_kw),
            Span::styled("AniList/MAL Sync, Discovery & Phone Remote", savage_kw),
        ]),
        Line::from(""),
        Line::from(vec![
            Span::styled("Best for: ", savage_kw),
            Span::styled("power anime fans & custom tuning", dim),
        ]),
    ];
    frame.render_widget(
        Paragraph::new(savage_lines)
            .block(savage_blk)
            .wrap(Wrap { trim: true }),
        savage_rect,
    );

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("[←/→]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled(" Choose · ", dim),
            Span::styled("[Enter / Click Card]", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::styled(" Start · ", dim),
            Span::styled("[1] Sprout  [2] Savage", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
        ]))
        .alignment(Alignment::Center),
        rows[2],
    );
}

/// Render a sleek non-intrusive toast banner near the bottom-right corner.
pub fn render_toast(frame: &mut Frame, message: &str, theme: &ThemePalette) {
    let area = frame.area();
    if area.width < 24 || area.height < 6 {
        return;
    }
    let max_w = (area.width.saturating_sub(6)).min(68);
    let text = crate::ui::bidi::truncate_to_width(message, max_w.saturating_sub(4) as usize);
    let w = (crate::ui::bidi::display_width(&text) as u16 + 4).min(max_w).max(16);
    let toast_rect = Rect::new(
        area.x + area.width.saturating_sub(w + 2),
        area.y + area.height.saturating_sub(4),
        w,
        3,
    );
    frame.render_widget(Clear, toast_rect);
    let widget = Paragraph::new(Line::from(Span::styled(
        format!(" {text} "),
        Style::default()
            .fg(theme.text)
            .add_modifier(Modifier::BOLD),
    )))
    .alignment(Alignment::Center)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary)),
    );
    frame.render_widget(widget, toast_rect);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_help_modal_renders_categories_quick_launch_and_mode_toggle() {
        let backend = TestBackend::new(124, 38);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut st = AppState::new();
        terminal.draw(|f| render_overlay(f, &mut st)).unwrap();
        assert!(st
            .help_hitboxes
            .iter()
            .any(|(_, h)| *h == HelpHit::SelectCategory(HelpCategory::Playback)));
        assert!(st
            .help_hitboxes
            .iter()
            .any(|(_, h)| *h == HelpHit::OpenSearch));
        assert!(st
            .help_hitboxes
            .iter()
            .any(|(_, h)| *h == HelpHit::OpenSettings));
        assert!(st
            .help_hitboxes
            .iter()
            .any(|(_, h)| *h == HelpHit::OpenProxy));
        assert!(st
            .help_hitboxes
            .iter()
            .any(|(_, h)| *h == HelpHit::ToggleUiMode));
    }

    #[test]
    fn test_help_modal_small_terminal_does_not_panic() {
        let backend = TestBackend::new(30, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut st = AppState::new();
        terminal.draw(|f| render_overlay(f, &mut st)).unwrap();
    }

    #[test]
    fn test_help_guide_has_no_technical_jargon() {
        let banned = [
            "WebRTC", "VAD", "Telemetry", "OAuth", "Bento", "JSON", "LAN ",
            "keybind parity", "Control Hub v2", "IPC", "GLSL", "ABR", "MPV",
        ];
        for sprout in [true, false] {
            for row in build_guide_rows(HelpCategory::All, sprout) {
                match row {
                    GuideRow::Heading(h, sub) => {
                        for b in banned {
                            assert!(!h.contains(b), "jargon '{b}' found in heading: {h}");
                            assert!(!sub.contains(b), "jargon '{b}' found in subtitle: {sub}");
                        }
                    }
                    GuideRow::Entry(k, d) => {
                        for b in banned {
                            assert!(!k.contains(b), "jargon '{b}' found in key: {k}");
                            assert!(!d.contains(b), "jargon '{b}' found in desc: {d}");
                        }
                    }
                    GuideRow::Spacer => {}
                }
            }
        }
    }

    #[test]
    fn test_mode_picker_renders_two_hitboxes() {
        let backend = TestBackend::new(110, 34);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut st = AppState::new();
        st.mode_picker_open = true;
        terminal.draw(|f| render_mode_picker_modal(f, &mut st)).unwrap();
        assert!(st.mode_picker_hitboxes[0].is_some());
        assert!(st.mode_picker_hitboxes[1].is_some());
    }
}
