//! Home screen — Cinematic Bento & Dynamic Shelf layout.
//! Renders: Top Glass Navigation Bar + 3-Zone Hero Stage + Smart Bento Shelf Grid + Footer.

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
    Frame,
};
use std::collections::HashMap;

use crate::{
    config::{HomeRows, PosterSize, WatchStatus, WatchlistTarget},
    db::{cache::Anime, user::WatchlistSource},
    services::tailored::clean_synopsis_single_line,
    state::{AppState, CategoryRow, HomeHeroHit, Screen, WatchlistPickerChoice},
    ui::components::cover::HalfblockCover,
};

/// Default width of each anime card in the row (chars)
pub const CARD_WIDTH: u16 = 18;
/// Default height of the rounded thumbnail frame (rows, enclosing 16x11 portrait art)
pub const CARD_FRAME_HEIGHT: u16 = 13;
/// Default total height of each anime card (13-row portrait frame + 2 caption rows below)
pub const CARD_HEIGHT: u16 = 15;
/// Gap between cards
pub const CARD_GAP: u16 = 2;
/// Height of the top glass navigation bar
pub const TOP_BAR_HEIGHT: u16 = 1;
/// Height of the compact 5-row Savage Command Deck spotlight (3 inner lines + top/bottom border)
pub const HERO_HEIGHT: u16 = 5;
/// Minimum readable card height (1 top border + 6 art rows + 1 bottom border + 2 caption rows)
const MIN_CARD_HEIGHT: u16 = 10;
/// Maximum card height so posters stay sharp and balanced on ultrawide displays
const MAX_CARD_HEIGHT: u16 = 21;

/// Dynamic hero deck height for the current terminal height (collapses gracefully on tiny screens).
pub fn hero_height_for(term_h: u16) -> u16 {
    if term_h < 22 {
        3
    } else {
        HERO_HEIGHT
    }
}

/// Aspect-preserving card dimensions solved for a terminal canvas, `PosterSize`, and `HomeRows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardGeometry {
    pub min_card_w: u16,
    pub max_card_w: u16,
    pub card_h: u16,
    pub frame_h: u16,
    pub visible_rows: usize,
    pub row_gap: u16,
}

impl CardGeometry {
    /// Standard default geometry matching classic Solus 18×15 proportions.
    pub const fn standard() -> Self {
        Self {
            min_card_w: CARD_WIDTH,
            max_card_w: 21,
            card_h: CARD_HEIGHT,
            frame_h: CARD_FRAME_HEIGHT,
            visible_rows: 2,
            row_gap: 1,
        }
    }
}

/// Derive crisp `~2:3` anime poster width bounds from a card's inner art height (in ~1:2 terminal cells).
fn width_bounds_for_art_h(art_h: u16) -> (u16, u16) {
    let min_w = (((art_h as u32) * 142 / 100) as u16 + 2).clamp(13, 24);
    let max_w = (min_w + 3).min(28);
    (min_w, max_w)
}

/// Solve aspect-preserving card geometry for either Sprout 2D Gallery or Savage Multi-Shelf Deck.
/// Guarantees captions never clip, proportions stay true ~2:3 portrait, and bottom voids disappear.
pub fn solve_card_geometry(
    avail_h: u16,
    poster_size: PosterSize,
    home_rows: HomeRows,
    is_sprout: bool,
) -> CardGeometry {
    if avail_h < MIN_CARD_HEIGHT {
        let card_h = avail_h.max(6);
        let frame_h = card_h.saturating_sub(2).max(4);
        let art_h = frame_h.saturating_sub(2).max(2);
        let (min_card_w, max_card_w) = width_bounds_for_art_h(art_h);
        return CardGeometry {
            min_card_w,
            max_card_w,
            card_h,
            frame_h,
            visible_rows: 1,
            row_gap: 0,
        };
    }

    let preset_target_h: Option<u16> = match poster_size {
        PosterSize::Auto => None,
        PosterSize::Compact => Some(12),
        PosterSize::Standard => Some(15),
        PosterSize::Large => Some(18),
    };

    // Per-row chrome overhead: Savage tiers need 1-2 rows (header or Bento border), Sprout uses 0-1 gap
    let min_row_pitch = if is_sprout { MIN_CARD_HEIGHT } else { MIN_CARD_HEIGHT + 1 };
    let max_readable_rows = ((avail_h + if is_sprout { 1 } else { 0 }) / min_row_pitch)
        .clamp(1, 3) as usize;

    let visible_rows = match home_rows.count() {
        Some(requested) => requested.min(max_readable_rows).max(1),
        None => match preset_target_h {
            Some(target_h) => {
                let desired_pitch = target_h + if is_sprout { 1 } else { 2 };
                ((avail_h + if is_sprout { 1 } else { 0 }) / desired_pitch)
                    .clamp(1, 3) as usize
            }
            None => {
                // Auto size + Auto rows: pack 2 lush rows on standard terminals (28-46 rows) and 3 on tall displays
                if avail_h >= 49 {
                    3
                } else if avail_h >= 27 {
                    2
                } else {
                    1
                }
            }
        },
    };

    let row_gap: u16 = if is_sprout {
        let min_needed_with_gap =
            (visible_rows as u16) * MIN_CARD_HEIGHT + (visible_rows.saturating_sub(1) as u16);
        if visible_rows > 1 && avail_h >= min_needed_with_gap + 2 {
            1
        } else {
            0
        }
    } else {
        0
    };

    let max_fit_card_h = if is_sprout {
        let total_gaps = (visible_rows.saturating_sub(1) as u16) * row_gap;
        (avail_h.saturating_sub(total_gaps) / visible_rows as u16).clamp(MIN_CARD_HEIGHT, MAX_CARD_HEIGHT)
    } else {
        let tier_slot = avail_h / visible_rows as u16;
        // Reserve 2 rows per tier so BentoSplit borders (2 rows) and Single header+breath always fit cleanly
        let oh = if tier_slot >= MIN_CARD_HEIGHT + 2 { 2 } else { 1 };
        tier_slot.saturating_sub(oh).clamp(MIN_CARD_HEIGHT, MAX_CARD_HEIGHT)
    };

    let card_h = match preset_target_h {
        Some(target_h) => target_h.min(max_fit_card_h).clamp(MIN_CARD_HEIGHT, MAX_CARD_HEIGHT),
        None => max_fit_card_h.clamp(12, 20),
    };
    let frame_h = card_h.saturating_sub(2);
    let art_h = frame_h.saturating_sub(2).max(6);
    let (min_card_w, max_card_w) = width_bounds_for_art_h(art_h);

    CardGeometry {
        min_card_w,
        max_card_w,
        card_h,
        frame_h,
        visible_rows,
        row_gap,
    }
}

/// Live terminal layout preview string shown inside Settings Contextual Inspector.
pub fn preview_layout_summary(
    term_w: u16,
    term_h: u16,
    is_sprout: bool,
    poster_size: PosterSize,
    home_rows: HomeRows,
) -> String {
    let avail_h = if is_sprout {
        term_h.saturating_sub(TOP_BAR_HEIGHT + 2)
    } else {
        term_h.saturating_sub(TOP_BAR_HEIGHT + hero_height_for(term_h))
    };
    let geom = solve_card_geometry(avail_h, poster_size, home_rows, is_sprout);
    let usable_w = if is_sprout {
        term_w.saturating_sub(6)
    } else {
        term_w.saturating_sub(2)
    };
    let (cols, card_w) = compute_row_card_metrics_for_geom(usable_w, geom);
    let row_noun = if is_sprout {
        if geom.visible_rows == 1 { "row" } else { "rows" }
    } else if geom.visible_rows == 1 {
        "shelf"
    } else {
        "shelves"
    };
    format!(
        "{}×{} terminal -> {} {} · ~{} cards/row ({}×{} cells)",
        term_w, term_h, geom.visible_rows, row_noun, cols, card_w, geom.card_h
    )
}

/// A single vertical tier on the Home screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShelfTier {
    /// Side-by-side Bento dock combining Continue Watching (1-2 items) & My Watchlist.
    BentoSplit,
    /// Standard full-width horizontal shelf.
    Single(CategoryRow),
}

/// Returns true when Continue Watching (1-2 items) and Watchlist can dock side-by-side.
pub fn is_bento_split(data: &HomeData, width: u16) -> bool {
    !data.continue_watching.is_empty()
        && data.continue_watching.len() <= 2
        && !data.watchlist.is_empty()
        && width >= 96
}

/// Width of the left Bento container for 1-2 Continue Watching cards using dynamic card width.
pub fn bento_left_width_for(cw_count: usize, card_w: u16) -> u16 {
    let count = cw_count.clamp(1, 2) as u16;
    count * card_w + count.saturating_sub(1) * CARD_GAP + 4
}

/// Width of the left Bento container for 1-2 Continue Watching cards (standard width).
pub fn bento_left_width(cw_count: usize) -> u16 {
    bento_left_width_for(cw_count, CARD_WIDTH)
}

/// Compute centered modal bounds matching overlays so underlying Home artwork doesn't bleed through.
fn active_modal_rect(frame_area: Rect, state: &AppState) -> Option<Rect> {
    if state.exit_confirm_open {
        return Some(exit_confirm_modal_rect(frame_area));
    }
    if state.mode_picker_open {
        return Some(crate::ui::help::mode_picker_rect(frame_area));
    }
    if state.is_download_modal_open {
        return Some(crate::state::download_modal_rect_for(
            frame_area,
            state.modal_proportion,
        ));
    }
    if state.screen == Screen::ProxyModal {
        return Some(crate::ui::proxy::modal_rect(frame_area));
    }
    if state.watchlist_target_prompt.is_some() {
        let (pct_x, pct_y) = watchlist_modal_pct(frame_area);
        let vert = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage((100 - pct_y) / 2),
                Constraint::Percentage(pct_y),
                Constraint::Percentage((100 - pct_y) / 2),
            ])
            .split(frame_area);
        return Some(
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage((100 - pct_x) / 2),
                    Constraint::Percentage(pct_x),
                    Constraint::Percentage((100 - pct_x) / 2),
                ])
                .split(vert[1])[1],
        );
    }
    match state.screen {
        Screen::UpdateModal
        | Screen::RemoteModal
        | Screen::CastModal
        | Screen::ProfileModal
        | Screen::QueueModal
        | Screen::Help
        | Screen::Settings
        | Screen::ProxyModal
        | Screen::Setup
        | Screen::AniListLogin
        | Screen::Calendar
        | Screen::Search
        | Screen::TailoredWizard => Some(crate::state::modal_rect_for(
            frame_area,
            &state.screen,
            state.modal_proportion,
            state.is_sprout_mode(),
        )),
        _ => None,
    }
}

/// Build the ordered list of visible vertical tiers for the current terminal width.
pub fn build_shelf_tiers(data: &HomeData, width: u16) -> Vec<ShelfTier> {
    let mut tiers = Vec::new();
    let split = is_bento_split(data, width);

    if split {
        tiers.push(ShelfTier::BentoSplit);
    } else {
        if !data.continue_watching.is_empty() {
            tiers.push(ShelfTier::Single(CategoryRow::ContinueWatching));
        }
        if !data.watchlist.is_empty() {
            tiers.push(ShelfTier::Single(CategoryRow::Watchlist));
        }
    }

    if !data.trending.is_empty() {
        tiers.push(ShelfTier::Single(CategoryRow::Trending));
    }
    if !data.popular.is_empty() {
        tiers.push(ShelfTier::Single(CategoryRow::Popular));
    }
    if !data.top_rated.is_empty() {
        tiers.push(ShelfTier::Single(CategoryRow::TopRated));
    }
    if !data.seasonal.is_empty() {
        tiers.push(ShelfTier::Single(CategoryRow::Seasonal));
    }

    tiers
}

/// Compute `(visible_cards, card_width)` for a horizontal strip of `usable_w` columns using `geom`.
pub fn compute_row_card_metrics_for_geom(usable_w: u16, geom: CardGeometry) -> (usize, u16) {
    let min_card_w: u16 = geom.min_card_w;
    let max_card_w: u16 = geom.max_card_w;
    let gap = CARD_GAP;
    let vis_n = ((usable_w + gap) / (min_card_w + gap)).max(1) as usize;
    let gaps_total = (vis_n.saturating_sub(1)) as u16 * gap;
    let card_w = (usable_w.saturating_sub(gaps_total) / vis_n as u16).clamp(min_card_w, max_card_w);
    (vis_n, card_w)
}

/// Compute `(visible_cards, card_width)` for a horizontal strip of `usable_w` columns (standard geometry).
pub fn compute_row_card_metrics(usable_w: u16) -> (usize, u16) {
    compute_row_card_metrics_for_geom(usable_w, CardGeometry::standard())
}

/// Compute `(visible_cards, card_width)` for a specific shelf row using `geom`.
pub fn row_card_metrics_for_geom(row: &CategoryRow, usable_w: u16, geom: CardGeometry) -> (usize, u16) {
    if *row == CategoryRow::ContinueWatching {
        let vis_n = ((usable_w + CARD_GAP) / (geom.min_card_w + CARD_GAP)).max(1) as usize;
        (vis_n, geom.min_card_w.min(usable_w))
    } else {
        compute_row_card_metrics_for_geom(usable_w, geom)
    }
}

/// Compute `(visible_cards, card_width)` for a specific shelf row (standard geometry).
#[cfg(test)]
pub fn row_card_metrics_for(row: &CategoryRow, usable_w: u16) -> (usize, u16) {
    row_card_metrics_for_geom(row, usable_w, CardGeometry::standard())
}

/// Compute `(start_idx, row_heights)` using dynamic `CardGeometry` so visible tiers fill `avail_h`
/// cleanly with zero wasted bottom void and zero clipped cards.
pub fn compute_shelf_layout_with_geom(
    tiers: &[ShelfTier],
    avail_h: u16,
    active_tier_idx: usize,
    geom: CardGeometry,
) -> (usize, Vec<u16>) {
    if tiers.is_empty() || avail_h == 0 {
        return (0, Vec::new());
    }

    let min_tier_h: u16 = geom.card_h + 1;
    let max_fit = ((avail_h / min_tier_h).max(1) as usize).min(geom.visible_rows.max(1));
    let visible_rows = tiers.len().min(max_fit);
    let start_idx = active_tier_idx.saturating_sub(visible_rows.saturating_sub(1));

    let visible_slice: Vec<&ShelfTier> = tiers.iter().skip(start_idx).take(visible_rows).collect();
    let max_tier_h = geom.card_h + 2;
    if visible_slice.len() == 1 {
        return (start_idx, vec![avail_h.min(max_tier_h)]);
    }

    let mut heights = vec![min_tier_h; visible_slice.len()];
    let mut rem = avail_h.saturating_sub(min_tier_h * visible_slice.len() as u16);

    // 1. Ensure BentoSplit gets +1 row (2 borders + card_h) first
    for (idx, tier) in visible_slice.iter().enumerate() {
        if matches!(tier, ShelfTier::BentoSplit) {
            let add = rem.min(max_tier_h.saturating_sub(heights[idx]));
            heights[idx] += add;
            rem -= add;
        }
    }

    // 2. Distribute any remaining breathing rows (up to card_h + 2 per tier) evenly
    for h in &mut heights {
        if rem == 0 {
            break;
        }
        if *h < max_tier_h {
            *h += 1;
            rem -= 1;
        }
    }

    (start_idx, heights)
}

/// Compute `(start_idx, row_heights)` using default standard geometry.
pub fn compute_shelf_layout(
    tiers: &[ShelfTier],
    avail_h: u16,
    active_tier_idx: usize,
) -> (usize, Vec<u16>) {
    let mut geom = CardGeometry::standard();
    geom.visible_rows = 3;
    compute_shelf_layout_with_geom(tiers, avail_h, active_tier_idx, geom)
}

/// Compute the starting index for a row viewport so scrolling to the end never leaves blank slots.
pub fn row_view_start(offset: usize, total: usize, visible_n: usize) -> usize {
    if visible_n == 0 {
        return 0;
    }
    offset.min(total.saturating_sub(visible_n))
}

/// Canonical metadata for a shelf row.
fn row_meta(row: &CategoryRow) -> (&'static str, &'static str, &'static str, &'static str) {
    match row {
        CategoryRow::ContinueWatching => ("continue_watching", " Resume", " Continue Watching", "RESUME"),
        CategoryRow::Watchlist => ("watchlist", "󰋜 Watchlist", "󰋜 My Watchlist", "WATCHLIST"),
        CategoryRow::Trending => ("trending", " Trending", " Trending Now", "TRENDING"),
        CategoryRow::Popular => ("popular", " Popular", " Popular Picks", "POPULAR"),
        CategoryRow::TopRated => ("top_rated", " Top Rated", " Top Rated", "TOP RATED"),
        CategoryRow::Seasonal => ("seasonal", "󰃭 Seasonal", "󰃭 Seasonal", "SEASONAL"),
    }
}

fn row_items<'a>(row: &CategoryRow, data: &'a HomeData) -> &'a [Anime] {
    match row {
        CategoryRow::ContinueWatching => &data.continue_watching,
        CategoryRow::Watchlist => &data.watchlist,
        CategoryRow::Trending => &data.trending,
        CategoryRow::Popular => &data.popular,
        CategoryRow::TopRated => &data.top_rated,
        CategoryRow::Seasonal => &data.seasonal,
    }
}

/// Non-empty category rows in canonical display order with their 1-based shortcut number.
pub fn top_bar_shelves(data: &HomeData) -> Vec<(usize, CategoryRow, &'static str)> {
    let all = [
        (1, CategoryRow::ContinueWatching, " Resume", !data.continue_watching.is_empty()),
        (2, CategoryRow::Watchlist, "󰋜 Watchlist", !data.watchlist.is_empty()),
        (3, CategoryRow::Trending, " Trending", !data.trending.is_empty()),
        (4, CategoryRow::Popular, " Popular", !data.popular.is_empty()),
        (5, CategoryRow::TopRated, " Top Rated", !data.top_rated.is_empty()),
        (6, CategoryRow::Seasonal, "󰃭 Seasonal", !data.seasonal.is_empty()),
    ];
    all.into_iter()
        .filter(|(_, _, _, non_empty)| *non_empty)
        .map(|(num, row, label, _)| (num, row, label))
        .collect()
}

/// Hit-test a click on the top navigation bar (row 0) to jump directly to a shelf.
pub fn top_bar_shelf_at(data: &HomeData, width: u16, mx: u16) -> Option<CategoryRow> {
    let mut x: u16 = 11; // "  SOLUS " (9) + "  " (2)
    for (num, row, label) in top_bar_shelves(data) {
        let pill_text = format!(" {}:{} ", num, label);
        let pill_w = pill_text.chars().count() as u16;
        if x + pill_w + 18 >= width {
            break;
        }
        if mx >= x && mx < x + pill_w {
            return Some(row);
        }
        x += pill_w + 1;
    }
    None
}

/// Render the full home screen (distinct Sprout Poster Gallery vs Savage Command Deck & Bento Wall).
pub fn render(frame: &mut Frame, state: &mut AppState, categories: &HomeData) {
    let full = frame.area();
    state.last_terminal_size = (full.width, full.height);
    let area = state.screen_area.unwrap_or(full);
    state.home_hero_hitboxes.clear();
    let banner_anime = active_banner_anime(state, categories).or(categories.featured.as_ref());

    if state.is_sprout_mode() {
        // Sprout Mode: 0 Hero, 0 Bottom Bar — 95% pure spacious multi-row anime poster gallery!
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(TOP_BAR_HEIGHT), // Clean Sprout Navigation + Help [?]
                Constraint::Min(0),                 // Full-canvas 2D Poster Gallery
            ])
            .split(area);
        render_top_bar(frame, chunks[0], state, categories);
        render_sprout_gallery(frame, chunks[1], state, categories);
        return;
    }

    // Savage Mode: Top Bar + Compact 5-Row Command Deck + Zero-Void Multi-Shelf Bento Grid
    let hero_h = hero_height_for(area.height);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(TOP_BAR_HEIGHT), // Glass navigation, status & Help [?]
            Constraint::Length(hero_h),         // Compact 5-row Savage Command Deck + Telemetry
            Constraint::Min(0),                 // Dynamic Multi-Shelf Bento Grid
        ])
        .split(area);

    render_top_bar(frame, chunks[0], state, categories);
    if let Some(hero) = banner_anime {
        state.queue_cover_if_needed(hero, crate::state::CoverPriority::Focused);
    }
    render_featured(frame, chunks[1], state, banner_anime, categories);
    render_rows(frame, chunks[2], state, categories);
}

/// Top 1-line Glass Navigation Bar with brand badge, clickable shelf pills, and always-visible `Help [?]`.
fn render_top_bar(frame: &mut Frame, area: Rect, state: &mut AppState, data: &HomeData) {
    state.home_top_hitboxes.clear();
    if area.width == 0 || area.height == 0 {
        return;
    }

    let theme = state.theme();
    let is_sprout = state.is_sprout_mode();
    let emerald = Color::Rgb(52, 211, 153);

    let brand_label = if is_sprout {
        "  SOLUS · Sprout "
    } else {
        "  SOLUS "
    };
    let brand_fg = if is_sprout { emerald } else { theme.primary };
    let brand_w = crate::ui::bidi::display_width(brand_label) as u16;
    state.home_top_hitboxes.push((
        Rect::new(area.x, area.y, brand_w, 1),
        crate::state::HomeTopHit::ToggleMode,
    ));

    let mut spans = vec![
        Span::styled(
            brand_label,
            Style::default()
                .fg(brand_fg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    let mut used_width: u16 = brand_w + 2;

    // Build right-side clickable pills (always ending with a crisp, unmistakable `Help [?]`)
    let mut right_pills: Vec<(String, Style, crate::state::HomeTopHit)> = Vec::new();
    if let Some(ref badge) = state.proxy_active_badge {
        right_pills.push((
            format!(" [{badge}] "),
            Style::default()
                .fg(Color::Rgb(52, 211, 153))
                .add_modifier(Modifier::BOLD),
            crate::state::HomeTopHit::Proxy,
        ));
    }
    if is_sprout {
        if !state.queue.is_empty() {
            right_pills.push((
                format!(" ◆ {} ", state.queue.len()),
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
                crate::state::HomeTopHit::Help,
            ));
        }
        right_pills.push((
            " [/] Search ".to_string(),
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
            crate::state::HomeTopHit::Search,
        ));
        right_pills.push((
            " [s] Settings ".to_string(),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            crate::state::HomeTopHit::Settings,
        ));
    } else {
        let user_badge = match (state.auth.has_anilist(), state.auth.has_mal()) {
            (true, true) => " ✓ AL+MAL ".to_string(),
            (true, false) => format!(
                " ✓ AL:{} ",
                state.auth.anilist.username.as_deref().unwrap_or("AniList")
            ),
            (false, true) => format!(
                " ✓ MAL:{} ",
                state.auth.mal.username.as_deref().unwrap_or("MAL")
            ),
            (false, false) => " [L] Login ".to_string(),
        };
        let auth_color = if state.auth.is_authenticated() {
            Color::Rgb(80, 250, 123)
        } else {
            theme.text_dim
        };
        if area.width >= 124 {
            right_pills.push((
                format!(" {} {} ", state.active_profile_icon, state.active_profile_name),
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                crate::state::HomeTopHit::Profile,
            ));
            right_pills.push((
                user_badge,
                Style::default().fg(auth_color).add_modifier(Modifier::BOLD),
                crate::state::HomeTopHit::Login,
            ));
        }
        right_pills.push((
            " [/] Search ".to_string(),
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
            crate::state::HomeTopHit::Search,
        ));
        right_pills.push((
            " [s] Settings ".to_string(),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            crate::state::HomeTopHit::Settings,
        ));
    }

    // Always-visible clickable `Notes` & `[?]` pills anchored on the far right (Pure Ink & Frame)
    right_pills.push((
        " ❖ Notes ".to_string(),
        Style::default()
            .fg(emerald)
            .add_modifier(Modifier::BOLD),
        crate::state::HomeTopHit::Notes,
    ));
    right_pills.push((
        " [?] ".to_string(),
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
        crate::state::HomeTopHit::Help,
    ));

    let right_width: u16 = right_pills
        .iter()
        .map(|(lbl, _, _)| crate::ui::bidi::display_width(lbl) as u16 + 1)
        .sum::<u16>();

    for (num, row, label) in top_bar_shelves(data) {
        let is_active = state.active_row == row;
        let pill_text = if is_active {
            format!("[{}:{}]", num, label)
        } else {
            format!(" {}:{} ", num, label)
        };
        let pill_w = crate::ui::bidi::display_width(&pill_text) as u16;
        if used_width + pill_w + 1 + right_width > area.width {
            break;
        }
        state.home_top_hitboxes.push((
            Rect::new(area.x + used_width, area.y, pill_w, 1),
            crate::state::HomeTopHit::Shelf(row.clone()),
        ));
        let style = if is_active {
            Style::default()
                .fg(if is_sprout { emerald } else { theme.primary })
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        spans.push(Span::styled(pill_text, style));
        spans.push(Span::raw(" "));
        used_width += pill_w + 1;
    }

    let remaining = area.width.saturating_sub(used_width.saturating_add(right_width)) as usize;
    if remaining > 0 {
        spans.push(Span::raw(" ".repeat(remaining)));
    }

    let mut rx = area.x.saturating_add(used_width).saturating_add(remaining as u16);
    for (lbl, style, hit) in right_pills {
        let w = crate::ui::bidi::display_width(&lbl) as u16;
        if rx.saturating_add(w) <= area.x.saturating_add(area.width) {
            state
                .home_top_hitboxes
                .push((Rect::new(rx, area.y, w, 1), hit));
            spans.push(Span::styled(lbl, style));
            spans.push(Span::raw(" "));
            rx = rx.saturating_add(w + 1);
        }
    }

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Airy, full-canvas 2D Anime Poster Gallery exclusive to **Sprout Mode**.
/// Displays 2–3 full rows of crisp posters for the active category with zero Hero/Telemetry noise.
fn render_sprout_gallery(frame: &mut Frame, area: Rect, state: &mut AppState, data: &HomeData) {
    if area.width < 24 || area.height < 10 {
        return;
    }
    let theme = state.theme();
    let emerald = Color::Rgb(52, 211, 153);

    // Pick a guaranteed non-empty active shelf
    let active_row = if !row_items(&state.active_row, data).is_empty() {
        state.active_row.clone()
    } else if let Some((_, first_row, _)) = top_bar_shelves(data).into_iter().next() {
        state.active_row = first_row.clone();
        first_row
    } else {
        let empty = Paragraph::new("Loading your anime library…")
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme.text_dim));
        frame.render_widget(empty, area);
        return;
    };

    let (row_key, _short, title, _badge) = row_meta(&active_row);
    let items = row_items(&active_row, data);
    if items.is_empty() {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Hairline divider
            Constraint::Length(1), // Clean category header + page counter
            Constraint::Min(8),    // 2D multi-row poster grid
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "─".repeat(chunks[0].width as usize),
            Style::default().fg(theme.border_idle),
        )),
        chunks[0],
    );

    let grid_area = Rect::new(
        chunks[2].x.saturating_add(2),
        chunks[2].y,
        chunks[2].width.saturating_sub(4),
        chunks[2].height,
    );
    let has_sb = chunks[2].width >= 44;
    let usable_w = grid_area.width.saturating_sub(if has_sb { 2 } else { 0 });

    let geom = solve_card_geometry(grid_area.height, state.poster_size, state.home_rows, true);
    let (cols, card_w) = compute_row_card_metrics_for_geom(usable_w, geom);
    let cols = cols.max(1);
    state.sprout_grid_cols = cols;

    let row_gap = geom.row_gap;
    let row_pitch = geom.card_h + row_gap;
    let visible_rows = geom.visible_rows.max(1);
    let total_rows = items.len().div_ceil(cols);

    let cursor = state.row_offset(row_key).min(items.len().saturating_sub(1));
    state.row_offsets.insert(row_key.to_string(), cursor);
    let cursor_row = cursor / cols;

    let mut scroll_row = *state.sprout_grid_scroll.get(row_key).unwrap_or(&0);
    if cursor_row < scroll_row {
        scroll_row = cursor_row;
    } else if cursor_row >= scroll_row + visible_rows {
        scroll_row = cursor_row + 1 - visible_rows;
    }
    scroll_row = scroll_row.min(total_rows.saturating_sub(visible_rows));
    state.sprout_grid_scroll.insert(row_key.to_string(), scroll_row);

    let start_idx = scroll_row * cols;
    let end_idx = (start_idx + visible_rows * cols).min(items.len());

    // Header row: clean category title + subtle navigation hint + counter
    let left_hdr = format!("  {} ({})", title, items.len());
    let right_hdr = format!(
        "Tab / 1–6 Switch Shelf  ·  [{}-{} / {}]  ",
        start_idx + 1,
        end_idx,
        items.len()
    );
    let pad = (chunks[1].width as usize)
        .saturating_sub(left_hdr.chars().count() + right_hdr.chars().count());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(left_hdr, Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
            Span::raw(" ".repeat(pad)),
            Span::styled(right_hdr, Style::default().fg(theme.text_dim)),
        ])),
        chunks[1],
    );

    // Queue next-row lookahead thumbnails proactively
    let prefetch_end = (end_idx + cols).min(items.len());
    for anime in &items[end_idx..prefetch_end] {
        state.queue_cover_if_needed(anime, crate::state::CoverPriority::Prefetch);
    }

    let ranked = matches!(active_row, CategoryRow::Trending | CategoryRow::Popular | CategoryRow::TopRated);
    for (slot, idx) in (start_idx..end_idx).enumerate() {
        let r = slot / cols;
        let c = slot % cols;
        let anime = &items[idx];
        let x = grid_area.x + (c as u16) * (card_w + CARD_GAP);
        let y = grid_area.y + (r as u16) * row_pitch;
        let card_h = geom.card_h.min(grid_area.bottom().saturating_sub(y));
        if card_h < 6 || x + card_w > grid_area.right() {
            continue;
        }
        let rect = Rect::new(x, y, card_w, card_h);
        let selected = idx == cursor;
        let progress = data.progress_labels.get(&anime.id).map(String::as_str);
        let rank = if ranked { Some(idx + 1) } else { None };
        let src_tag = if active_row == CategoryRow::Watchlist {
            data.watchlist_sources.get(&anime.id).copied()
        } else {
            None
        };
        let w_status = if active_row == CategoryRow::Watchlist {
            data.watchlist_statuses.get(&anime.id).copied()
        } else {
            None
        };
        state.ui_hitboxes.push((
            rect,
            crate::state::ContextTarget::HomeAnime {
                anime: anime.clone(),
                row: active_row.clone(),
                index: idx,
            },
        ));
        render_card_with_source(frame, rect, anime, selected, rank, progress, src_tag, w_status, state);
    }

    // Subtle right-edge scrollbar when category spans multiple vertical rows
    if has_sb && total_rows > visible_rows && grid_area.height >= 4 {
        let sb_x = chunks[2].right().saturating_sub(2);
        let sb_h = grid_area.height as usize;
        let thumb_h = ((sb_h * visible_rows) / total_rows.max(1)).clamp(2, sb_h);
        let max_scroll = total_rows.saturating_sub(visible_rows).max(1);
        let thumb_top = (scroll_row * sb_h.saturating_sub(thumb_h)) / max_scroll;
        let mut sb_lines = Vec::with_capacity(sb_h);
        for row_y in 0..sb_h {
            if row_y >= thumb_top && row_y < thumb_top + thumb_h {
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

/// Compact 5-row Savage Command Deck: Editorial Identity + Clickable Actions + Live Telemetry HUD.
/// Eliminates redundant mini-cover and blank filler rows so 2–3 full shelves fit cleanly below.
fn render_featured(frame: &mut Frame, area: Rect, state: &mut AppState, anime: Option<&Anime>, data: &HomeData) {
    let theme = state.theme();

    let Some(anime) = anime else {
        let banner = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border_idle))
            .title(Span::styled(
                " ✦ SAVAGE DECK ",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            ));
        let inner = banner.inner(area);
        frame.render_widget(banner, area);
        let msg = vec![Line::from(vec![
            Span::styled(" 󰑮 Syncing Anime Library… ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled(" ·  ", Style::default().fg(theme.divider)),
            Span::styled(" [/] Live Search", Style::default().fg(theme.secondary)),
            Span::styled("  ·  ", Style::default().fg(theme.divider)),
            Span::styled(format!("◈ [T] Theme: {}", theme.name), Style::default().fg(theme.text_dim)),
        ])];
        frame.render_widget(Paragraph::new(msg), inner);
        return;
    };

    // ── Shared Metadata Preparation ──────────────────────────────────────────
    let (row_key, _, _, badge_word) = row_meta(&state.active_row);
    let active_idx = state.row_offset(row_key) + 1;
    let focus_chip = match state.active_row {
        CategoryRow::Trending | CategoryRow::TopRated | CategoryRow::Popular => {
            format!("{} #{}", badge_word, active_idx)
        }
        _ => badge_word.to_string(),
    };

    let show_hud = area.width >= 106 && area.height >= 5;
    let mut banner = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary))
        .title(Line::from(vec![
            Span::styled(
                " ✦ SAVAGE DECK ",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            ),
            Span::styled("· ", Style::default().fg(theme.divider)),
            Span::styled(
                format!("{} ", focus_chip),
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ),
        ]));
    if show_hud {
        banner = banner.title(
            Line::from(Span::styled(
                " ◈ TELEMETRY ",
                Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD),
            ))
            .alignment(Alignment::Right),
        );
    }
    let inner = banner.inner(area);
    frame.render_widget(banner, area);

    if inner.width < 20 || inner.height == 0 {
        return;
    }

    let fmt = anime.format.as_deref().unwrap_or("TV");
    let year = anime.season_year.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
    let eps = anime.episodes.map(|e| format!("{} EPS", e)).unwrap_or_else(|| "? EPS".to_string());
    let status = anime.status.as_deref().unwrap_or("UNKNOWN");
    let title = anime.display_title();
    let native = anime.title_native.as_deref().unwrap_or("");
    let watched = state
        .banner_progress
        .filter(|(anime_id, _)| *anime_id == anime.id)
        .map(|(_, watched)| watched)
        .unwrap_or(0);
    let in_watchlist = data.watchlist.iter().any(|item| item.id == anime.id);

    // Ultra-compact 1-line inner mode for short terminals (height < 22 -> hero_h = 3)
    if inner.height < 3 {
        let score_s = anime
            .score
            .map(|s| format!(" {:.1}", s as f32 / 10.0))
            .unwrap_or_else(|| " --".to_string());
        let line = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                truncate_chars(title, (inner.width as usize).saturating_sub(36)),
                Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ·  ", Style::default().fg(theme.divider)),
            Span::styled(format!("{} {} · {}", fmt, year, eps), Style::default().fg(theme.text_dim)),
            Span::styled("  ·  ", Style::default().fg(theme.divider)),
            Span::styled(score_s, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
        ]);
        frame.render_widget(Paragraph::new(line), inner);
        return;
    }

    let cols = if show_hud {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Min(0),     // Left: Editorial Identity + Synopsis + Clickable Actions
                Constraint::Length(42), // Right: Live Compact 3-Row Telemetry HUD (zero clipping)
            ])
            .split(inner)
    } else {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(0)])
            .split(inner)
    };

    // ── Left Zone (3 tight rows, zero dead whitespace) ────────────────────────
    let left_area = Rect::new(
        cols[0].x.saturating_add(1),
        cols[0].y,
        cols[0].width.saturating_sub(2),
        cols[0].height,
    );
    let center_w = left_area.width as usize;

    // Row 0: Title + Native + Specs + Inline Genre Chips (strictly display-width budgeted)
    let specs_str = format!("{} {} · {} · {}", fmt, year, eps, status);
    let specs_w = crate::ui::bidi::display_width(&specs_str);
    let mut row0_spans: Vec<Span<'static>> = Vec::new();
    let mut row0_used = 0usize;

    let max_title_w = center_w.saturating_sub(specs_w + 4).max(16);
    let title_disp = truncate_chars(title, max_title_w);
    row0_used += crate::ui::bidi::display_width(&title_disp);
    row0_spans.push(Span::styled(
        title_disp,
        Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
    ));

    if !native.is_empty() {
        let native_w = crate::ui::bidi::display_width(native);
        if row0_used + native_w + 5 + specs_w + 4 <= center_w {
            row0_spans.push(Span::styled("  ·  ", Style::default().fg(theme.divider)));
            row0_spans.push(Span::styled(
                native.to_string(),
                Style::default().fg(theme.text_dim).add_modifier(Modifier::ITALIC),
            ));
            row0_used += native_w + 5;
        }
    }

    if row0_used + specs_w + 3 <= center_w {
        row0_spans.push(Span::styled("   ", Style::default()));
        row0_spans.push(Span::styled(
            specs_str,
            Style::default().fg(theme.text_dim),
        ));
        row0_used += specs_w + 3;
    }

    if !show_hud {
        if let Some(s) = anime.score {
            let sc = format!("   {:.1}", s as f32 / 10.0);
            let sc_w = crate::ui::bidi::display_width(&sc);
            if row0_used + sc_w <= center_w {
                row0_spans.push(Span::styled(
                    sc,
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                ));
                row0_used += sc_w;
            }
        }
    }

    // Append up to 3 compact genre tags on Row 0 (Pure Ink — colored text, zero bg slabs)
    let mut genres_added = 0usize;
    for genre in anime.genre_list().into_iter().take(3) {
        let sep = if genres_added == 0 { "   " } else { " · " };
        let chip_w = crate::ui::bidi::display_width(sep) + crate::ui::bidi::display_width(&genre);
        if row0_used + chip_w > center_w {
            break;
        }
        row0_spans.push(Span::styled(sep, Style::default().fg(theme.divider)));
        row0_spans.push(Span::styled(
            genre,
            Style::default().fg(theme.accent),
        ));
        row0_used += chip_w;
        genres_added += 1;
    }

    // Row 1: Active Player Badge (if playing) OR Crisp Single-Line Synopsis
    let launch_status = state
        .last_played
        .as_deref()
        .filter(|_| state.last_played_anime_id == Some(anime.id));
    let row1 = if let Some(status_msg) = launch_status {
        Line::from(vec![
            Span::styled(
                "[󰐊 Playing]",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                truncate_chars(status_msg, center_w.saturating_sub(14)),
                Style::default().fg(theme.text_dim),
            ),
        ])
    } else {
        let raw_desc = anime
            .description
            .as_deref()
            .unwrap_or("No synopsis available.");
        let cleaned_desc = clean_synopsis_single_line(raw_desc);
        Line::from(Span::styled(
            truncate_chars(&cleaned_desc, center_w),
            Style::default().fg(theme.text_dim),
        ))
    };

    // Row 2: Clickable Tactile Action Strip with real mouse hitboxes (`HomeHeroHit`, Pure Ink)
    let play_label = if let Some(next_ep) = data.resume_next.get(&anime.id) {
        format!("[  Continue E{} ]", next_ep)
    } else {
        "[  Start E1 ]".to_string()
    };
    let watchlist_label = if in_watchlist {
        "[ 󰄬 Watchlist ]".to_string()
    } else {
        "[ + Watchlist ]".to_string()
    };

    let action_defs: Vec<(String, Style, HomeHeroHit)> = vec![
        (
            play_label,
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
            HomeHeroHit::Play,
        ),
        (
            watchlist_label,
            Style::default()
                .fg(if in_watchlist { theme.secondary } else { theme.accent })
                .add_modifier(Modifier::BOLD),
            HomeHeroHit::Watchlist,
        ),
        (
            "[d] Details".to_string(),
            Style::default().fg(theme.text),
            HomeHeroHit::Details,
        ),
        (
            "[r] Resume".to_string(),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
            HomeHeroHit::Resume,
        ),
        (
            "[w] Wizard".to_string(),
            Style::default().fg(theme.accent),
            HomeHeroHit::Wizard,
        ),
    ];

    let action_y = left_area.y.saturating_add(2);
    let mut ax = left_area.x;
    let mut row2_spans: Vec<Span<'static>> = Vec::new();
    for (idx, (lbl, style, hit)) in action_defs.into_iter().enumerate() {
        let w = crate::ui::bidi::display_width(&lbl) as u16;
        let gap: u16 = if idx == 0 { 0 } else { 2 };
        if ax + gap + w > left_area.right() {
            break;
        }
        if gap > 0 {
            row2_spans.push(Span::raw("  "));
            ax = ax.saturating_add(gap);
        }
        state
            .home_hero_hitboxes
            .push((Rect::new(ax, action_y, w, 1), hit));
        row2_spans.push(Span::styled(lbl, style));
        ax = ax.saturating_add(w);
    }

    frame.render_widget(
        Paragraph::new(vec![Line::from(row0_spans), row1, Line::from(row2_spans)]),
        left_area,
    );

    // ── Right Zone: Compact 3-Row Live Telemetry HUD ──────────────────────────
    if show_hud {
        let hud_block = Block::default()
            .borders(Borders::LEFT)
            .border_style(Style::default().fg(theme.divider));
        let hud_inner = hud_block.inner(cols[1]);
        frame.render_widget(hud_block, cols[1]);

        let score_val = anime.score.map(|s| s as f32 / 10.0);
        let score_text = score_val
            .map(|v| format!(" {:.1}", v))
            .unwrap_or_else(|| " N/A".to_string());
        let score_fill = score_val
            .map(|v| ((v / 10.0) * 10.0).round() as usize)
            .unwrap_or(0)
            .min(10);
        let score_tier = match anime.score.unwrap_or(0) {
            85..=100 => "Acclaimed",
            75..=84 => "Top Pick",
            60..=74 => "Solid",
            1..=59 => "Mixed",
            _ => "Unrated",
        };

        let total_eps = anime.episodes.unwrap_or(0).max(0) as usize;
        let prog_text = if total_eps > 0 {
            format!("{:>2}/{}", watched, total_eps)
        } else {
            format!("{} EP", watched)
        };
        let (prog_fill, prog_pct_label) = if total_eps > 0 {
            let pct = ((watched as f32 / total_eps as f32).clamp(0.0, 1.0) * 100.0).round() as usize;
            let fill = ((watched as f32 / total_eps as f32).clamp(0.0, 1.0) * 10.0).round() as usize;
            (fill.min(10), format!("{}%", pct))
        } else if watched > 0 {
            (10, "Active".to_string())
        } else {
            (0, "0%".to_string())
        };

        let audio_tag = if anime.has_dub() { "SUB/DUB" } else { "SUB ONLY" };
        let shader_tag = match state.anime4k_mode {
            crate::config::Anime4KMode::Off => "A4K:Off",
            crate::config::Anime4KMode::Balanced => "A4K:2x",
            crate::config::Anime4KMode::Ultra => "A4K:4K",
        };
        let net_tag = state.network_mode.short_tag();

        let hud_lines = vec![
            Line::from(vec![
                Span::styled(" SCORE ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{:<6} ", score_text),
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled("█".repeat(score_fill), Style::default().fg(theme.accent)),
                Span::styled("░".repeat(10usize.saturating_sub(score_fill)), Style::default().fg(theme.divider)),
                Span::styled(format!(" {}", score_tier), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(vec![
                Span::styled(" WATCH ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{:<6} ", prog_text),
                    Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
                ),
                Span::styled("█".repeat(prog_fill), Style::default().fg(theme.primary)),
                Span::styled("░".repeat(10usize.saturating_sub(prog_fill)), Style::default().fg(theme.divider)),
                Span::styled(format!(" {}", prog_pct_label), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(vec![
                Span::styled(" AUDIO ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    audio_tag,
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(" · ", Style::default().fg(theme.divider)),
                Span::styled(
                    shader_tag,
                    Style::default().fg(if matches!(state.anime4k_mode, crate::config::Anime4KMode::Off) {
                        theme.text_dim
                    } else {
                        theme.secondary
                    }),
                ),
                Span::styled(" · ", Style::default().fg(theme.divider)),
                Span::styled(net_tag, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            ]),
        ];
        frame.render_widget(Paragraph::new(hud_lines), hud_inner);
    }
}

fn active_banner_anime<'a>(state: &AppState, data: &'a HomeData) -> Option<&'a Anime> {
    let (row_key, _, _, _) = row_meta(&state.active_row);
    let items = row_items(&state.active_row, data);
    items.get(state.row_offset(row_key))
}

/// Summarize a cleaned synopsis into at most two complete sentences fitting within `max_chars`.
/// Avoids mid-word/mid-sentence cutoffs in the Featured Spotlight while leaving full synopses for Detail.
pub fn summarize_two_sentences(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() || max_chars == 0 {
        return String::new();
    }

    const ABBREVIATIONS: &[&str] = &[
        "mr.", "mrs.", "ms.", "dr.", "prof.", "vs.", "no.", "st.", "vol.", "ep.", "etc.", "e.g.", "i.e.",
    ];

    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let mut sentence_ends: Vec<usize> = Vec::new();

    for (idx, &(byte_pos, ch)) in chars.iter().enumerate() {
        if !matches!(ch, '.' | '!' | '?') {
            continue;
        }
        let next_ch = chars.get(idx + 1).map(|&(_, c)| c);
        // Must be followed by end-of-string or whitespace (skips decimals like "8.1")
        if let Some(nc) = next_ch {
            if !nc.is_whitespace() {
                continue;
            }
        }
        let end_byte = byte_pos + ch.len_utf8();
        if ch == '.' {
            let prefix_lower = trimmed[..end_byte].to_lowercase();
            let last_token = prefix_lower.split_whitespace().last().unwrap_or("");
            if ABBREVIATIONS.contains(&last_token) {
                continue;
            }
        }
        sentence_ends.push(end_byte);
        if sentence_ends.len() >= 2 {
            break;
        }
    }

    // Prefer 2 complete sentences if they fit, otherwise 1 complete sentence if it fits
    for &end_byte in sentence_ends.iter().rev() {
        let candidate = trimmed[..end_byte].trim();
        if candidate.chars().count() <= max_chars {
            return candidate.to_string();
        }
    }

    // Fallback when even the first sentence exceeds max_chars
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let limit = max_chars.saturating_sub(1);
    let mut cut_byte = trimmed.len();
    for (count, (b_idx, _)) in trimmed.char_indices().enumerate() {
        if count >= limit {
            cut_byte = b_idx;
            break;
        }
    }
    let slice = &trimmed[..cut_byte];
    let word_cut = slice.rfind(' ').filter(|&pos| pos > slice.len() / 2).unwrap_or(slice.len());
    format!("{}…", slice[..word_cut].trim_end())
}

/// Render all visible category tiers (with Smart Bento Split for Continue Watching + Watchlist).
fn render_rows(frame: &mut Frame, area: Rect, state: &mut AppState, data: &HomeData) {
    let tiers = build_shelf_tiers(data, area.width);
    if tiers.is_empty() {
        return;
    }

    let active_tier_idx = tiers
        .iter()
        .position(|tier| match tier {
            ShelfTier::BentoSplit => {
                matches!(state.active_row, CategoryRow::ContinueWatching | CategoryRow::Watchlist)
            }
            ShelfTier::Single(row) => *row == state.active_row,
        })
        .unwrap_or(0);

    let geom = solve_card_geometry(area.height, state.poster_size, state.home_rows, false);
    let (start_idx, heights) = compute_shelf_layout_with_geom(&tiers, area.height, active_tier_idx, geom);
    let constraints: Vec<Constraint> = heights.iter().map(|&h| Constraint::Length(h)).collect();

    let tier_areas = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    for (i, tier) in tiers.iter().skip(start_idx).take(heights.len()).enumerate() {
        if i >= tier_areas.len() {
            break;
        }
        match tier {
            ShelfTier::BentoSplit => render_bento_split(frame, tier_areas[i], state, data, geom),
            ShelfTier::Single(row) => render_single_row(frame, tier_areas[i], state, row, data, geom),
        }
    }
}

/// Render Continue Watching (1-2 cards) docked side-by-side with My Watchlist in one Bento tier.
fn render_bento_split(frame: &mut Frame, area: Rect, state: &mut AppState, data: &HomeData, geom: CardGeometry) {
    let theme = state.theme();
    let left_w = bento_left_width_for(data.continue_watching.len(), geom.min_card_w);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_w),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .split(area);

    // ── Left Bento Module: Continue Watching ─────────────────────────────────
    let cw_active = state.active_row == CategoryRow::ContinueWatching;
    let cw_border = if cw_active { theme.primary } else { theme.border_idle };
    let cw_title_style = if cw_active {
        Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD)
    };
    let cw_title = if left_w < 28 {
        format!("  Continue ({}) ", data.continue_watching.len())
    } else {
        format!("  Continue Watching ({}) ", data.continue_watching.len())
    };
    let cw_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(cw_border))
        .title(Span::styled(cw_title, cw_title_style));
    let cw_inner = cw_block.inner(cols[0]);
    frame.render_widget(cw_block, cols[0]);

    let cw_offset = state.row_offset("continue_watching");
    let cw_vis_n = data.continue_watching.len().min(2);
    let cw_start = row_view_start(cw_offset, data.continue_watching.len(), cw_vis_n);
    for (i, anime) in data.continue_watching.iter().skip(cw_start).take(cw_vis_n).enumerate() {
        let x = cw_inner.x + 1 + i as u16 * (geom.min_card_w + CARD_GAP);
        let rect = Rect {
            x,
            y: cw_inner.y,
            width: geom.min_card_w,
            height: geom.card_h.min(cw_inner.height),
        };
        if rect.x + rect.width <= cw_inner.x + cw_inner.width {
            let progress = data.progress_labels.get(&anime.id).map(String::as_str);
            let selected = cw_active && (cw_start + i == cw_offset);
            state.ui_hitboxes.push((
                rect,
                crate::state::ContextTarget::HomeAnime {
                    anime: anime.clone(),
                    row: CategoryRow::ContinueWatching,
                    index: cw_start + i,
                },
            ));
            render_card(frame, rect, anime, selected, None, progress, state);
        }
    }

    // ── Right Bento Module: My Watchlist ─────────────────────────────────────
    let wl_active = state.active_row == CategoryRow::Watchlist;
    let wl_border = if wl_active { theme.primary } else { theme.border_idle };
    let wl_title_style = if wl_active {
        Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD)
    };
    let wl_offset = state.row_offset("watchlist");
    let wl_dots = format_pagination_dots(wl_offset, data.watchlist.len());
    let mut wl_title_spans = vec![Span::styled(
        format!(" 󰋜 My Watchlist ({}) ", data.watchlist.len()),
        wl_title_style,
    )];
    wl_title_spans.extend(watchlist_source_summary_spans(data, &theme));
    let wl_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(wl_border))
        .title(Line::from(wl_title_spans))
        .title(
            Line::from(vec![
                Span::styled(wl_dots, Style::default().fg(if wl_active { theme.primary } else { theme.text_dim })),
                Span::styled(
                    format!(" [ {}/{} ] ", (wl_offset + 1).min(data.watchlist.len()), data.watchlist.len()),
                    Style::default().fg(theme.text_dim),
                ),
            ])
            .alignment(Alignment::Right),
        );
    let wl_inner = wl_block.inner(cols[2]);
    frame.render_widget(wl_block, cols[2]);

    let wl_usable_w = wl_inner.width.saturating_sub(2);
    let slots = compute_watchlist_slots_for(
        wl_inner.x + 1,
        wl_inner.y,
        wl_usable_w,
        wl_inner.height,
        wl_offset,
        data,
        geom,
    );
    render_watchlist_slots_widgets(frame, &slots, wl_inner.height, wl_active, wl_offset, state, data, geom);
}

/// A layout slot inside a Watchlist panel (either a source divider pillar or an anime card).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchlistRenderSlot {
    Divider {
        source: WatchlistSource,
        x: u16,
        width: u16,
    },
    Card {
        anime_idx: usize,
        source: WatchlistSource,
        rect: Rect,
    },
}

const WATCHLIST_DIVIDER_W: u16 = 5;
const WATCHLIST_DIVIDER_STEP: u16 = 6; // 5-col pillar + 1-col gap

fn watchlist_source_for(anime: &Anime, data: &HomeData) -> WatchlistSource {
    data.watchlist_sources
        .get(&anime.id)
        .copied()
        .unwrap_or(WatchlistSource::Local)
}

fn watchlist_source_counts(data: &HomeData) -> (usize, usize, usize, usize) {
    let mut al = 0usize;
    let mut mal = 0usize;
    let mut both = 0usize;
    let mut local = 0usize;
    for anime in &data.watchlist {
        match watchlist_source_for(anime, data) {
            WatchlistSource::AniList => al += 1,
            WatchlistSource::Mal => mal += 1,
            WatchlistSource::Both => both += 1,
            WatchlistSource::Local => local += 1,
        }
    }
    (al, mal, both, local)
}

fn source_accent_color(source: WatchlistSource, theme: &crate::ui::theme::ThemePalette) -> Color {
    match source {
        WatchlistSource::AniList => theme.primary,
        WatchlistSource::Mal => theme.secondary,
        WatchlistSource::Both => theme.accent,
        WatchlistSource::Local => theme.text_dim,
    }
}

fn watchlist_source_summary_spans(
    data: &HomeData,
    theme: &crate::ui::theme::ThemePalette,
) -> Vec<Span<'static>> {
    if data.watchlist_sources.is_empty() {
        return Vec::new();
    }
    let (al, mal, both, local) = watchlist_source_counts(data);
    let mut entries: Vec<(String, Color)> = Vec::new();
    if al > 0 {
        entries.push((format!("✦AL:{al}"), source_accent_color(WatchlistSource::AniList, theme)));
    }
    if mal > 0 {
        entries.push((format!("◆MAL:{mal}"), source_accent_color(WatchlistSource::Mal, theme)));
    }
    if both > 0 {
        entries.push((format!("◈Both:{both}"), source_accent_color(WatchlistSource::Both, theme)));
    }
    if local > 0 {
        entries.push((format!("•Loc:{local}"), source_accent_color(WatchlistSource::Local, theme)));
    }
    if entries.is_empty() {
        return Vec::new();
    }
    let dim_style = Style::default().fg(theme.text_dim);
    let mut spans = vec![Span::styled(" [", dim_style)];
    for (idx, (text, color)) in entries.into_iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" · ", dim_style));
        }
        spans.push(Span::styled(
            text,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::styled("] ", dim_style));
    spans
}

/// Count how many group divider pillars appear in `start..start + count`.
fn count_watchlist_dividers(start: usize, count: usize, show_dividers: bool, data: &HomeData) -> usize {
    if !show_dividers || count == 0 {
        return 0;
    }
    let end = (start + count).min(data.watchlist.len());
    let mut divs = 0usize;
    let mut prev: Option<WatchlistSource> = None;
    for anime in &data.watchlist[start..end] {
        let src = watchlist_source_for(anime, data);
        if prev != Some(src) {
            divs += 1;
            prev = Some(src);
        }
    }
    divs
}

/// Solve `(card_count, card_width)` starting at `start` using dynamic `geom`.
fn fit_watchlist_slice_for(
    start: usize,
    usable_w: u16,
    show_dividers: bool,
    data: &HomeData,
    geom: CardGeometry,
) -> (usize, u16) {
    let min_card_w: u16 = geom.min_card_w;
    let max_card_w: u16 = geom.max_card_w;
    let avail = data.watchlist.len().saturating_sub(start);
    if avail == 0 || usable_w < min_card_w {
        return (1.min(avail), usable_w.min(max_card_w));
    }

    let mut best_n = 1usize;
    for n in 1..=avail {
        let divs = count_watchlist_dividers(start, n, show_dividers, data) as u16;
        let div_w = divs * WATCHLIST_DIVIDER_STEP;
        let gaps = n.saturating_sub(1) as u16 * CARD_GAP;
        if div_w + (n as u16) * min_card_w + gaps <= usable_w {
            best_n = n;
        } else {
            break;
        }
    }

    let divs = count_watchlist_dividers(start, best_n, show_dividers, data) as u16;
    let div_w = divs * WATCHLIST_DIVIDER_STEP;
    let gaps = best_n.saturating_sub(1) as u16 * CARD_GAP;
    let budget = usable_w.saturating_sub(div_w + gaps);
    let card_w = (budget / best_n as u16).clamp(min_card_w, max_card_w);
    (best_n, card_w)
}

/// Deterministically lay out Watchlist source dividers + cards using dynamic `geom`.
pub fn compute_watchlist_slots_for(
    x_start: u16,
    y: u16,
    usable_w: u16,
    height: u16,
    offset: usize,
    data: &HomeData,
    geom: CardGeometry,
) -> Vec<WatchlistRenderSlot> {
    if data.watchlist.is_empty() || usable_w < 10 {
        return Vec::new();
    }

    let clamped_offset = offset.min(data.watchlist.len().saturating_sub(1));
    let show_dividers = !data.watchlist_sources.is_empty() && usable_w >= 30;

    let (first_fit, _) = fit_watchlist_slice_for(0, usable_w, show_dividers, data, geom);
    let mut start = if clamped_offset < first_fit {
        0
    } else {
        row_view_start(clamped_offset, data.watchlist.len(), first_fit.max(1)).min(clamped_offset)
    };

    while start < clamped_offset {
        let (fit_n, _) = fit_watchlist_slice_for(start, usable_w, show_dividers, data, geom);
        if clamped_offset < start + fit_n.max(1) {
            break;
        }
        start += 1;
    }

    let (fit_n, card_w) = fit_watchlist_slice_for(start, usable_w, show_dividers, data, geom);

    let mut slots = Vec::new();
    let mut x = x_start;
    let mut prev_src: Option<WatchlistSource> = None;

    for idx in start..(start + fit_n).min(data.watchlist.len()) {
        let src = watchlist_source_for(&data.watchlist[idx], data);
        let need_div = show_dividers && prev_src != Some(src);
        let div_step = if need_div { WATCHLIST_DIVIDER_STEP } else { 0 };

        if x + div_step + card_w > x_start + usable_w {
            break;
        }
        if need_div {
            slots.push(WatchlistRenderSlot::Divider {
                source: src,
                x,
                width: WATCHLIST_DIVIDER_W,
            });
            x += WATCHLIST_DIVIDER_STEP;
        }
        slots.push(WatchlistRenderSlot::Card {
            anime_idx: idx,
            source: src,
            rect: Rect {
                x,
                y,
                width: card_w,
                height: geom.card_h.min(height),
            },
        });
        x += card_w + CARD_GAP;
        prev_src = Some(src);
    }

    slots
}

/// Deterministically lay out Watchlist source dividers + cards (standard geometry).
pub fn compute_watchlist_slots(
    x_start: u16,
    y: u16,
    usable_w: u16,
    height: u16,
    offset: usize,
    data: &HomeData,
) -> Vec<WatchlistRenderSlot> {
    compute_watchlist_slots_for(x_start, y, usable_w, height, offset, data, CardGeometry::standard())
}

/// Hit-test mouse clicks inside a rendered Watchlist shelf container across divider pillars.
pub fn watchlist_card_index_at(
    area: Rect,
    is_bento: bool,
    state: &AppState,
    data: &HomeData,
    mx: u16,
    my: u16,
) -> Option<usize> {
    let geom = solve_card_geometry(
        state.last_terminal_size.1.saturating_sub(TOP_BAR_HEIGHT + hero_height_for(state.last_terminal_size.1)),
        state.poster_size,
        state.home_rows,
        false,
    );
    let (x_start, y_start, usable_w, h) = if is_bento {
        let left_w = bento_left_width_for(data.continue_watching.len(), geom.min_card_w);
        let wl_x = area.x + left_w + 1;
        let wl_w = area.width.saturating_sub(left_w + 1);
        let inner = Rect {
            x: wl_x + 1,
            y: area.y + 1,
            width: wl_w.saturating_sub(2),
            height: area.height.saturating_sub(2),
        };
        (inner.x + 1, inner.y, inner.width.saturating_sub(2), inner.height)
    } else {
        (area.x, area.y + 1, area.width, area.height.saturating_sub(1))
    };

    let offset = state.row_offset("watchlist");
    for slot in compute_watchlist_slots_for(x_start, y_start, usable_w, h, offset, data, geom) {
        if let WatchlistRenderSlot::Card { anime_idx, rect, .. } = slot {
            if mx >= rect.x && mx < rect.x + rect.width && my >= rect.y && my < rect.y + rect.height
            {
                return Some(anime_idx);
            }
        }
    }
    None
}

fn render_watchlist_divider(
    frame: &mut Frame,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    source: WatchlistSource,
    theme: &crate::ui::theme::ThemePalette,
) {
    if height < 2 || width < 4 {
        return;
    }
    let accent = source_accent_color(source, theme);
    let badge = match source {
        WatchlistSource::AniList => "✦ AL ",
        WatchlistSource::Mal => "◆ MAL",
        WatchlistSource::Both => "◈BOTH",
        WatchlistSource::Local => "• LOC",
    };

    let badge_rect = Rect {
        x,
        y,
        width,
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(Span::styled(
            badge,
            Style::default()
                .fg(accent)
                .add_modifier(Modifier::BOLD),
        )),
        badge_rect,
    );

    let line_h = height.saturating_sub(1);
    let mut rail_lines = Vec::with_capacity(line_h as usize);
    for r in 0..line_h {
        let ch = if r + 1 == line_h { "  ╵  " } else { "  │  " };
        rail_lines.push(Line::from(Span::styled(ch, Style::default().fg(theme.divider))));
    }
    frame.render_widget(
        Paragraph::new(rail_lines),
        Rect {
            x,
            y: y + 1,
            width,
            height: line_h,
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn render_watchlist_slots_widgets(
    frame: &mut Frame,
    slots: &[WatchlistRenderSlot],
    height: u16,
    wl_active: bool,
    wl_offset: usize,
    state: &mut AppState,
    data: &HomeData,
    geom: CardGeometry,
) {
    let theme = state.theme();
    for slot in slots {
        match slot {
            WatchlistRenderSlot::Divider { source, x, width } => {
                let y = slots
                    .iter()
                    .find_map(|s| match s {
                        WatchlistRenderSlot::Card { rect, .. } => Some(rect.y),
                        _ => None,
                    })
                    .unwrap_or(0);
                render_watchlist_divider(frame, *x, y, *width, geom.card_h.min(height), *source, &theme);
            }
            WatchlistRenderSlot::Card {
                anime_idx,
                source,
                rect,
            } => {
                if let Some(anime) = data.watchlist.get(*anime_idx) {
                    let selected = wl_active && (*anime_idx == wl_offset);
                    let tag = if data.watchlist_sources.is_empty() {
                        None
                    } else {
                        Some(*source)
                    };
                    let watch_status = data
                        .watchlist_statuses
                        .get(&anime.id)
                        .copied()
                        .or(Some(WatchStatus::Planning));
                    state.ui_hitboxes.push((
                        *rect,
                        crate::state::ContextTarget::HomeAnime {
                            anime: anime.clone(),
                            row: CategoryRow::Watchlist,
                            index: *anime_idx,
                        },
                    ));
                    render_card_with_source(
                        frame,
                        *rect,
                        anime,
                        selected,
                        None,
                        None,
                        tag,
                        watch_status,
                        state,
                    );
                }
            }
        }
    }
}

/// Render a full-width horizontal category shelf with active section rail, pagination dots, and cards.
fn render_single_row(frame: &mut Frame, area: Rect, state: &mut AppState, row: &CategoryRow, data: &HomeData, geom: CardGeometry) {
    let theme = state.theme();
    let (key, _, label, _) = row_meta(row);
    let items = row_items(row, data);
    let is_active = state.active_row == *row;
    let ranked = matches!(row, CategoryRow::Trending | CategoryRow::TopRated);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(0)])
        .split(area);

    let offset = state.row_offset(key);
    let dots = format_pagination_dots(offset, items.len());

    let rail_color = if is_active { theme.primary } else { theme.divider };
    let label_style = if is_active {
        Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD)
    };

    let base_prefix = format!("── {} ({})", label, items.len());
    let summary_spans = if *row == CategoryRow::Watchlist {
        watchlist_source_summary_spans(data, &theme)
    } else {
        Vec::new()
    };
    let summary_chars: usize = summary_spans.iter().map(|s| s.content.chars().count()).sum();
    let prefix_chars = base_prefix.chars().count() + summary_chars + 1;
    let title_suffix = format!(" {} [ {}/{} ] ──", dots, (offset + 1).min(items.len()), items.len());
    let sep_len = (area.width as usize)
        .saturating_sub(prefix_chars + title_suffix.chars().count() + 1);

    let mut header_spans = vec![Span::styled(base_prefix, label_style)];
    header_spans.extend(summary_spans);
    header_spans.push(Span::raw(" "));
    header_spans.push(Span::styled("─".repeat(sep_len), Style::default().fg(rail_color)));
    header_spans.push(Span::styled(
        format!(" {} ", dots),
        Style::default().fg(if is_active { theme.primary } else { theme.divider }),
    ));
    header_spans.push(Span::styled(
        format!("[ {}/{} ] ──", (offset + 1).min(items.len()), items.len()),
        Style::default().fg(theme.text_dim),
    ));
    frame.render_widget(Paragraph::new(Line::from(header_spans)), chunks[0]);

    let card_area = chunks[1];
    if *row == CategoryRow::Watchlist {
        let slots = compute_watchlist_slots_for(
            card_area.x,
            card_area.y,
            card_area.width,
            card_area.height,
            offset,
            data,
            geom,
        );
        render_watchlist_slots_widgets(frame, &slots, card_area.height, is_active, offset, state, data, geom);
        return;
    }

    let (visible_n, card_w) = row_card_metrics_for_geom(row, card_area.width, geom);
    let view_start = row_view_start(offset, items.len(), visible_n);

    // Proactively prefetch next 4 cards off-screen horizontally for smooth scrolling
    let prefetch_start = (view_start + visible_n).min(items.len());
    let prefetch_end = (prefetch_start + 4).min(items.len());
    for anime in &items[prefetch_start..prefetch_end] {
        state.queue_cover_if_needed(anime, crate::state::CoverPriority::Prefetch);
    }

    for (i, anime) in items.iter().skip(view_start).take(visible_n).enumerate() {
        let x = card_area.x + i as u16 * (card_w + CARD_GAP);
        let rect = Rect {
            x,
            y: card_area.y,
            width: card_w,
            height: geom.card_h.min(card_area.height),
        };
        if rect.x + rect.width <= card_area.x + card_area.width {
            let progress = data.progress_labels.get(&anime.id).map(String::as_str);
            let rank = if ranked { Some(view_start + i + 1) } else { None };
            let selected = is_active && (view_start + i == offset);
            state.ui_hitboxes.push((
                rect,
                crate::state::ContextTarget::HomeAnime {
                    anime: anime.clone(),
                    row: row.clone(),
                    index: view_start + i,
                },
            ));
            render_card(frame, rect, anime, selected, rank, progress, state);
        }
    }
}

/// Render a single anime card (cover + title + rich metadata/progress bar).
fn render_card(
    frame: &mut Frame,
    area: Rect,
    anime: &Anime,
    selected: bool,
    rank: Option<usize>,
    progress: Option<&str>,
    state: &mut AppState,
) {
    render_card_with_source(frame, area, anime, selected, rank, progress, None, None, state);
}

#[allow(clippy::too_many_arguments)]
fn render_card_with_source(
    frame: &mut Frame,
    area: Rect,
    anime: &Anime,
    selected: bool,
    rank: Option<usize>,
    progress: Option<&str>,
    source_tag: Option<WatchlistSource>,
    watch_status: Option<WatchStatus>,
    state: &mut AppState,
) {
    if area.height < 4 {
        return;
    }

    // Viewport-driven priority cover load (fixes un-selected placeholder thumbnails permanently)
    state.queue_cover_if_needed(
        anime,
        if selected {
            crate::state::CoverPriority::Focused
        } else {
            crate::state::CoverPriority::Visible
        },
    );

    let theme = state.theme();

    let border_color = if selected {
        theme.border_focus
    } else {
        theme.border_idle
    };

    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color));

    if selected {
        let badge = match rank {
            Some(r) => format!("  #{} · FOCUS ", r),
            None => "  FOCUS ".to_string(),
        };
        block = block.title(Span::styled(
            badge,
            Style::default()
                .fg(theme.border_focus)
                .add_modifier(Modifier::BOLD),
        ));
    } else if let Some(r) = rank {
        block = block.title(Span::styled(
            format!(" #{} ", r),
            Style::default()
                .fg(if r <= 3 { theme.accent } else { theme.text_dim })
                .add_modifier(Modifier::BOLD),
        ));
    }

    if let Some(src) = source_tag {
        let src_color = source_accent_color(src, &theme);
        block = block.title(
            Line::from(vec![Span::styled(
                format!(" [{}] ", src.pill_tag()),
                Style::default()
                    .fg(src_color)
                    .add_modifier(Modifier::BOLD),
            )])
            .alignment(Alignment::Right),
        );
    }

    let frame_h = area.height.saturating_sub(2);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(frame_h), // rounded poster frame (portrait art only)
            Constraint::Length(1),       // external title line
            Constraint::Length(1),       // external score / progress line
        ])
        .split(area);

    let cover_inner = block.inner(chunks[0]);
    frame.render_widget(block, chunks[0]);

    let cover_occluded = active_modal_rect(frame.area(), state)
        .is_some_and(|m| m.intersects(cover_inner));
    if state.has_image_support() && !cover_occluded {
        let default_inner_w = CARD_WIDTH.saturating_sub(2);
        let default_inner_h = CARD_FRAME_HEIGHT.saturating_sub(2);
        let fitted = if cover_inner.width == default_inner_w && cover_inner.height == default_inner_h {
            state.cover_cache.get_mut(&anime.id)
        } else {
            state.resolve_cover_protocol(anime.id, cover_inner.width, cover_inner.height, 0.20, true)
        };
        if let Some(cover) = fitted {
            frame.render_stateful_widget(
                crate::ui::components::cover::hd_image_widget(),
                cover_inner,
                cover,
            );
        } else {
            frame.render_widget(
                HalfblockCover {
                    anime_id: anime.id,
                    title: anime.display_title(),
                },
                cover_inner,
            );
        }
    } else {
        frame.render_widget(
            HalfblockCover {
                anime_id: anime.id,
                title: anime.display_title(),
            },
            cover_inner,
        );
    }

    // External Title & Metadata below the frame (clamped to width - 1 to guarantee zero concatenation)
    let max_title_chars = chunks[1].width.saturating_sub(1) as usize;
    let title_str = anime.short_title();
    let short_title = truncate_chars(&title_str, max_title_chars);
    let title = Paragraph::new(Span::styled(
        short_title,
        Style::default()
            .fg(if selected { Color::White } else { theme.text })
            .add_modifier(Modifier::BOLD),
    ));
    frame.render_widget(title, chunks[1]);

    // Metadata / Colorized Progress Line
    let meta_line = build_card_meta_line(anime, progress, watch_status, area.width, selected, &theme);
    frame.render_widget(Paragraph::new(meta_line), chunks[2]);
}

fn status_accent_color(status: WatchStatus) -> Color {
    match status {
        WatchStatus::Watching => Color::Rgb(80, 250, 123),
        WatchStatus::Planning => Color::Rgb(189, 147, 249),
        WatchStatus::Completed => Color::Rgb(103, 232, 249),
        WatchStatus::Paused => Color::Rgb(251, 191, 36),
        WatchStatus::Dropped => Color::Rgb(255, 105, 135),
    }
}

fn compact_format_chip(raw: &str, max_width: u16) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() {
        "TV" => "TV",
        "TV_SHORT" => "SHRT",
        "MOVIE" => if max_width >= 21 { "MOVIE" } else { "MOV" },
        "SPECIAL" => "SPC",
        "OVA" => "OVA",
        "ONA" => "ONA",
        "MUSIC" => "MUS",
        _ => "TV",
    }
}

/// Build the bottom line of a card with colorized progress bars, Watchlist status tags, or score/format chips.
fn build_card_meta_line(
    anime: &Anime,
    progress: Option<&str>,
    watch_status: Option<WatchStatus>,
    card_width: u16,
    selected: bool,
    theme: &crate::ui::theme::ThemePalette,
) -> Line<'static> {
    if let Some(prog) = progress {
        // Parse mini bar format like "E2 19:07 [━━────]" into dual-tone unicode bar
        if let Some(bracket_idx) = prog.find('[') {
            let prefix = prog[..bracket_idx].trim().to_string();
            let bar_raw = prog[bracket_idx..].trim_matches(|c| c == '[' || c == ']');
            let filled: String = bar_raw.chars().filter(|&c| c == '━').collect();
            let unfilled: String = bar_raw.chars().filter(|&c| c == '─').collect();
            let prefix_color = if selected { theme.accent } else { theme.secondary };
            let fill_color = if selected { theme.accent } else { theme.primary };
            return Line::from(vec![
                Span::styled(format!("{} ", prefix), Style::default().fg(prefix_color).add_modifier(Modifier::BOLD)),
                Span::styled(filled, Style::default().fg(fill_color)),
                Span::styled(unfilled, Style::default().fg(theme.divider)),
            ]);
        }

        return Line::from(Span::styled(
            truncate_chars(prog, card_width.max(18) as usize),
            Style::default()
                .fg(if selected { theme.accent } else { theme.secondary })
                .add_modifier(Modifier::BOLD),
        ));
    }

    let score_str = anime
        .score
        .map(|s| format!(" {:.1}", s as f32 / 10.0))
        .unwrap_or_else(|| " N/A".to_string());
    let raw_fmt = anime.format.as_deref().unwrap_or("TV");
    let fmt_str = if watch_status.is_some() {
        compact_format_chip(raw_fmt, card_width).to_string()
    } else {
        raw_fmt.to_string()
    };

    let mut spans = vec![
        Span::styled(
            score_str.clone(),
            Style::default()
                .fg(if selected { theme.accent } else { theme.text })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" · ", Style::default().fg(theme.divider)),
        Span::styled(fmt_str.clone(), Style::default().fg(theme.text_dim)),
    ];

    if let Some(st) = watch_status {
        let status_color = status_accent_color(st);
        let prefix_len = score_str.chars().count() + 3 + fmt_str.chars().count() + 3;
        let full_tag = st.short_card_tag();
        let tag_str = if prefix_len + full_tag.chars().count() <= card_width as usize {
            full_tag.to_string()
        } else if prefix_len + st.short_word().chars().count() <= card_width as usize {
            st.short_word().to_string()
        } else {
            st.glyph().to_string()
        };
        spans.push(Span::styled(" · ", Style::default().fg(theme.divider)));
        spans.push(Span::styled(
            tag_str,
            Style::default()
                .fg(status_color)
                .add_modifier(Modifier::BOLD),
        ));
    } else if anime.status.as_deref() == Some("RELEASING") {
        spans.push(Span::styled(" · ", Style::default().fg(theme.divider)));
        spans.push(Span::styled("●", Style::default().fg(Color::Rgb(80, 250, 123))));
    }
    Line::from(spans)
}

fn format_pagination_dots(offset: usize, total: usize) -> String {
    if total <= 1 {
        return "●".to_string();
    }
    let slots = 5usize.min(total);
    let active_slot = if total <= slots {
        offset.min(slots - 1)
    } else {
        (offset * (slots - 1)) / (total - 1)
    };
    (0..slots)
        .map(|i| if i == active_slot { '●' } else { '○' })
        .collect()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    crate::ui::bidi::truncate_to_width(text, max_chars)
}

/// Word-wrap `text` into at most 2 lines of `width` chars, clamping any overflow with `…`.
fn wrap_two_lines(text: &str, width: usize) -> (String, String) {
    if width < 4 || text.is_empty() {
        return (String::new(), String::new());
    }
    let mut lines: [String; 2] = [String::new(), String::new()];
    let mut line_idx = 0usize;
    let mut overflowed = false;

    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        let cur_len = lines[line_idx].chars().count();
        let needed = if cur_len == 0 { word_len } else { cur_len + 1 + word_len };

        if needed <= width {
            if cur_len > 0 {
                lines[line_idx].push(' ');
            }
            lines[line_idx].push_str(word);
        } else if line_idx == 0 {
            line_idx = 1;
            if word_len <= width {
                lines[1].push_str(word);
            } else {
                lines[1] = truncate_chars(word, width);
                overflowed = true;
                break;
            }
        } else {
            overflowed = true;
            break;
        }
    }

    if overflowed {
        let cur_len = lines[1].chars().count();
        if cur_len >= width {
            let trimmed: String = lines[1].chars().take(width.saturating_sub(1)).collect();
            lines[1] = format!("{}…", trimmed);
        } else if !lines[1].ends_with('…') {
            lines[1].push('…');
        }
    }

    (lines[0].clone(), lines[1].clone())
}

/// All data needed to render the home screen.
pub struct HomeData {
    pub featured: Option<Anime>,
    pub continue_watching: Vec<Anime>,
    pub watchlist: Vec<Anime>,
    pub watchlist_sources: HashMap<i64, WatchlistSource>,
    pub watchlist_statuses: HashMap<i64, WatchStatus>,
    pub progress_labels: HashMap<i64, String>,
    pub resume_next: HashMap<i64, u32>,
    pub trending: Vec<Anime>,
    pub popular: Vec<Anime>,
    pub top_rated: Vec<Anime>,
    pub seasonal: Vec<Anime>,
}

impl HomeData {
    pub fn empty() -> Self {
        Self {
            featured: None,
            continue_watching: Vec::new(),
            watchlist: Vec::new(),
            watchlist_sources: HashMap::new(),
            watchlist_statuses: HashMap::new(),
            progress_labels: HashMap::new(),
            resume_next: HashMap::new(),
            trending: Vec::new(),
            popular: Vec::new(),
            top_rated: Vec::new(),
            seasonal: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.continue_watching.is_empty()
            && self.watchlist.is_empty()
            && self.trending.is_empty()
            && self.popular.is_empty()
            && self.top_rated.is_empty()
            && self.seasonal.is_empty()
    }
}

/// Modal size percentages for the Bento Status & Tracker List Picker popup.
pub fn watchlist_modal_pct(area: Rect) -> (u16, u16) {
    if area.width >= 104 && area.height >= 28 {
        (68, 44)
    } else {
        (92, 68)
    }
}

/// Render the centered opaque Bento Status & Tracker List Picker modal.
pub fn render_watchlist_target_modal(frame: &mut Frame, state: &AppState) {
    let Some(ref prompt) = state.watchlist_target_prompt else {
        return;
    };

    let area = frame.area();
    let theme = state.theme();
    let (pct_x, pct_y) = watchlist_modal_pct(area);

    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - pct_y) / 2),
            Constraint::Percentage(pct_y),
            Constraint::Percentage((100 - pct_y) / 2),
        ])
        .split(area);
    let modal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - pct_x) / 2),
            Constraint::Percentage(pct_x),
            Constraint::Percentage((100 - pct_x) / 2),
        ])
        .split(vert[1])[1];

    let emerald = Color::Rgb(80, 250, 123);
    let cyan = Color::Rgb(103, 232, 249);
    let mal_blue = Color::Rgb(108, 160, 255);
    let amber = Color::Rgb(251, 191, 36);
    let rose = Color::Rgb(255, 105, 135);
    let muted = Color::Rgb(150, 156, 185);

    frame.render_widget(Clear, modal);

    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary))
        .title(Span::styled(
            " ✦ UPDATE ANIME STATUS & TRACKER LIST ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .title(
            Line::from(vec![Span::styled(
                format!(" {} ", prompt.target.label()),
                Style::default()
                    .fg(amber)
                    .add_modifier(Modifier::BOLD),
            )])
            .alignment(Alignment::Right),
        );
    let inner = outer.inner(modal);
    frame.render_widget(outer, modal);

    if inner.width < 24 || inner.height < 12 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // Anime title + current label & sync status
            Constraint::Length(4), // Target database pills
            Constraint::Min(7),    // 6 selectable labels
            Constraint::Length(2), // Footer hints
        ])
        .split(inner);

    let al_cap = if state.auth.anilist.has_write_token() {
        ("AniList ✓ Live", emerald)
    } else if state.auth.has_anilist() {
        ("AniList Read-Only", amber)
    } else {
        ("AniList Offline", muted)
    };
    let mal_cap = if state.auth.mal.has_write_token() {
        ("MAL ✓ Live", emerald)
    } else if state.auth.has_mal() {
        ("MAL Read-Only", amber)
    } else {
        ("MAL Offline", muted)
    };

    let fmt = prompt.anime.format.as_deref().unwrap_or("TV");
    let eps_str = prompt
        .anime
        .episodes
        .map(|e| format!("{e} EPS"))
        .unwrap_or_else(|| "? EPS".to_string());
    let score_str = prompt
        .anime
        .score
        .map(|s| format!(" {:.1}", s as f32 / 10.0))
        .unwrap_or_else(|| " N/A".to_string());

    let mut line2_spans = vec![Span::styled(" Current: ", Style::default().fg(muted))];
    if let Some(curr) = prompt.current_status {
        let sc = status_accent_color(curr);
        line2_spans.push(Span::styled(
            format!("[ {} {} ]", curr.glyph(), curr.full_label().to_uppercase()),
            Style::default().fg(sc).add_modifier(Modifier::BOLD),
        ));
    } else {
        line2_spans.push(Span::styled("[ NOT IN LIST ]", Style::default().fg(muted)));
    }
    if let Some(src) = prompt.current_source {
        line2_spans.push(Span::styled(" · ", Style::default().fg(theme.divider)));
        line2_spans.push(Span::styled(
            src.divider_label(),
            Style::default()
                .fg(source_accent_color(src, &theme))
                .add_modifier(Modifier::BOLD),
        ));
    }
    line2_spans.extend([
        Span::styled("  ·  Sync: ", Style::default().fg(muted)),
        Span::styled(al_cap.0, Style::default().fg(al_cap.1).add_modifier(Modifier::BOLD)),
        Span::styled(" · ", Style::default().fg(theme.divider)),
        Span::styled(mal_cap.0, Style::default().fg(mal_cap.1).add_modifier(Modifier::BOLD)),
    ]);

    let header_lines = vec![
        Line::from(vec![
            Span::styled(" Show:    ", Style::default().fg(muted)),
            Span::styled(
                truncate_chars(&prompt.anime.display_title(), inner.width.saturating_sub(28) as usize),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  ({fmt} · {eps_str} · {score_str})"), Style::default().fg(muted)),
        ]),
        Line::from(line2_spans),
    ];
    frame.render_widget(
        Paragraph::new(header_lines).wrap(Wrap { trim: false }),
        chunks[0],
    );

    // Target Database Pills Row (Pure Ink — bracketed colored text, zero bg fills)
    let mut target_spans = vec![Span::raw(" ")];
    for tgt in WatchlistTarget::ALL {
        let active = tgt == prompt.target;
        let (icon, label, accent) = match tgt {
            WatchlistTarget::Both => ("◈", "Both (AL + MAL)", amber),
            WatchlistTarget::AniList => ("✦", "AniList", cyan),
            WatchlistTarget::Mal => ("◆", "MyAnimeList", mal_blue),
            WatchlistTarget::Local => ("•", "Local Only", muted),
        };
        let pill_text = if active {
            format!("[ {icon} {label} ✓ ]")
        } else {
            format!(" {icon} {label} ")
        };
        let style = if active {
            Style::default()
                .fg(accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(muted)
        };
        target_spans.push(Span::styled(pill_text, style));
        target_spans.push(Span::raw(" "));
    }
    let target_block = Block::default()
        .borders(Borders::BOTTOM)
        .border_style(Style::default().fg(theme.divider))
        .title(Span::styled(
            " Where to Save ([Tab / ←→] Switch Target DB) ",
            Style::default().fg(muted),
        ));
    let t_inner = target_block.inner(chunks[1]);
    frame.render_widget(target_block, chunks[1]);
    frame.render_widget(Paragraph::new(Line::from(target_spans)), t_inner);

    // 6 Selectable Label Rows
    let mut rows = Vec::new();
    for (idx, choice) in crate::state::WatchlistTargetPrompt::CHOICES.iter().enumerate() {
        let sel = idx == prompt.cursor;
        let num = idx + 1;
        let (glyph, title, desc, accent, is_curr) = match choice {
            WatchlistPickerChoice::SetStatus(st) => (
                st.glyph(),
                st.full_label(),
                st.description(),
                status_accent_color(*st),
                prompt.current_status == Some(*st),
            ),
            WatchlistPickerChoice::Remove => (
                "󰆴",
                "Remove Entry",
                "Delete completely from the selected database(s)",
                rose,
                false,
            ),
        };
        let mut line_spans = vec![
            Span::styled(
                if sel { " ▸ " } else { "   " },
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("[{num}]  {glyph}  "),
                Style::default()
                    .fg(accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:<15}", title),
                Style::default()
                    .fg(if sel { Color::White } else { accent })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(desc, Style::default().fg(if sel { theme.text } else { muted })),
        ];
        if is_curr {
            line_spans.push(Span::styled(
                "  [CURRENT]",
                Style::default().fg(emerald).add_modifier(Modifier::BOLD),
            ));
        }
        rows.push(Line::from(line_spans));
    }

    frame.render_widget(Paragraph::new(rows).wrap(Wrap { trim: false }), chunks[2]);

    let footer = Line::from(vec![
        Span::styled(" [1-6]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        Span::styled(" Quick Apply   ", Style::default().fg(muted)),
        Span::styled("[↑↓/jk]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        Span::styled(" Select Label   ", Style::default().fg(muted)),
        Span::styled("[Tab/←→]", Style::default().fg(amber).add_modifier(Modifier::BOLD)),
        Span::styled(" Target DB   ", Style::default().fg(muted)),
        Span::styled("[Enter]", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
        Span::styled(" Save   ", Style::default().fg(muted)),
        Span::styled("[Esc]", Style::default().fg(rose).add_modifier(Modifier::BOLD)),
        Span::styled(" Close", Style::default().fg(muted)),
    ]);
    frame.render_widget(
        Paragraph::new(footer).wrap(Wrap { trim: false }),
        chunks[3],
    );
}

/// Compute the centered modal rectangle for the Exit Confirmation popup.
pub fn exit_confirm_modal_rect(area: Rect) -> Rect {
    let w = area.width.min(60).max(34.min(area.width));
    let h = area.height.min(11).max(7.min(area.height));
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    Rect::new(x, y, w, h)
}

/// Deterministic hit-test rectangles `(cancel_btn, exit_btn)` for the Exit Confirmation modal.
pub fn exit_confirm_button_rects(frame_area: Rect) -> (Rect, Rect) {
    let modal = exit_confirm_modal_rect(frame_area);
    let inner = Rect::new(
        modal.x.saturating_add(1),
        modal.y.saturating_add(1),
        modal.width.saturating_sub(2),
        modal.height.saturating_sub(2),
    );
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(2),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .split(inner);
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(6),
            Constraint::Percentage(41),
            Constraint::Percentage(6),
            Constraint::Percentage(41),
            Constraint::Percentage(6),
        ])
        .split(chunks[1]);
    (cols[1], cols[3])
}

/// Render the centered Exit Confirmation popup when `state.exit_confirm_open` is true.
/// Compact-terminal safe: never clips the prompt or button labels even on short terminals.
pub fn render_exit_confirm_modal(frame: &mut Frame, state: &AppState) {
    if !state.exit_confirm_open {
        return;
    }

    let modal = exit_confirm_modal_rect(frame.area());
    let theme = state.theme();
    let emerald = Color::Rgb(80, 250, 123);
    let crimson = Color::Rgb(239, 68, 68);
    let amber = Color::Rgb(251, 191, 36);
    let muted = theme.text_dim;

    frame.render_widget(Clear, modal);

    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.primary))
        .title(Span::styled(
            " ◈ EXIT SOLUS? ",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        ))
        .title_alignment(Alignment::Center);
    let inner = outer.inner(modal);
    frame.render_widget(outer, modal);

    if inner.width < 16 || inner.height < 5 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(2),    // Prompt message & active-session warning
            Constraint::Length(3), // Bordered clickable action buttons
            Constraint::Length(1), // Key hints
        ])
        .split(inner);

    let mut prompt_lines = Vec::new();
    if chunks[0].height >= 4 {
        prompt_lines.push(Line::from(""));
    }
    prompt_lines.push(Line::from(Span::styled(
        "Are you sure you want to close Solus?",
        Style::default()
            .fg(theme.text)
            .add_modifier(Modifier::BOLD),
    )));
    if state.now_playing.is_some() {
        prompt_lines.push(Line::from(Span::styled(
            "✦ Playback is active — exiting will stop the player.",
            Style::default().fg(amber),
        )));
    } else if state.active_download.is_some() {
        prompt_lines.push(Line::from(Span::styled(
            "✦ Offline download is in progress — exiting will cancel it.",
            Style::default().fg(amber),
        )));
    }

    frame.render_widget(
        Paragraph::new(prompt_lines)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        chunks[0],
    );

    let cancel_selected = state.exit_confirm_cursor == 0;
    let exit_selected = state.exit_confirm_cursor == 1;
    let (cancel_rect, exit_rect) = exit_confirm_button_rects(frame.area());

    let cancel_btn = Paragraph::new("Cancel · Stay")
        .alignment(Alignment::Center)
        .style(if cancel_selected {
            Style::default().fg(emerald).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if cancel_selected {
                    emerald
                } else {
                    theme.border_idle
                })),
        );
    frame.render_widget(cancel_btn, cancel_rect);

    let exit_btn = Paragraph::new("Exit Solus (y)")
        .alignment(Alignment::Center)
        .style(Style::default().fg(crimson).add_modifier(Modifier::BOLD))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if exit_selected {
                    crimson
                } else {
                    theme.border_idle
                })),
        );
    frame.render_widget(exit_btn, exit_rect);

    let hints = Line::from(vec![
        Span::styled("[←/→]", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        Span::styled(" Select · ", Style::default().fg(muted)),
        Span::styled("[Y]", Style::default().fg(crimson).add_modifier(Modifier::BOLD)),
        Span::styled(" Exit · ", Style::default().fg(muted)),
        Span::styled("[N/Esc]", Style::default().fg(emerald).add_modifier(Modifier::BOLD)),
        Span::styled(" Cancel", Style::default().fg(muted)),
    ]);
    frame.render_widget(
        Paragraph::new(hints).alignment(Alignment::Center),
        chunks[2],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wrap_two_lines_clamps_long_text() {
        let text = "Several hundred years ago, humans were nearly exterminated by giants called Titans who devour people without reason.";
        let (l1, l2) = wrap_two_lines(text, 40);
        assert!(l1.chars().count() <= 40);
        assert!(l2.chars().count() <= 40);
        assert!(l2.ends_with('…'));
    }

    #[test]
    fn test_bento_split_activates_for_small_continue_watching() {
        let mut data = HomeData::empty();
        data.continue_watching.push(Anime::default());
        data.watchlist.push(Anime::default());
        assert!(is_bento_split(&data, 120));
        assert!(!is_bento_split(&data, 80));

        data.continue_watching.push(Anime::default());
        assert!(is_bento_split(&data, 120));

        data.continue_watching.push(Anime::default());
        assert!(!is_bento_split(&data, 120));
    }

    #[test]
    fn test_row_view_start_prevents_trailing_blanks() {
        assert_eq!(row_view_start(0, 8, 4), 0);
        assert_eq!(row_view_start(5, 8, 4), 4);
        assert_eq!(row_view_start(7, 8, 4), 4);
        assert_eq!(row_view_start(1, 2, 2), 0);
    }

    #[test]
    fn test_home_top_bar_shows_clickable_help_and_removes_bottom_bar() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut data = HomeData::empty();
        for id in 1..=8 {
            let mut a = Anime::default();
            a.id = id;
            a.title_romaji = format!("Anime Show {id}");
            a.cover_url = Some(format!("https://example.com/{id}.jpg"));
            data.popular.push(a);
        }
        data.featured = data.popular.first().cloned();

        for mode in [crate::config::UiMode::Sprout, crate::config::UiMode::Savage] {
            for width in [148u16, 126u16, 96u16] {
                let mut state = AppState::new();
                state.ui_mode = mode;
                state.active_row = CategoryRow::Popular;
                let backend = TestBackend::new(width, 38);
                let mut terminal = Terminal::new(backend).unwrap();
                terminal
                    .draw(|f| render(f, &mut state, &data))
                    .expect("home screen should render cleanly");

                let buf = terminal.backend().buffer();
                let mut rendered = String::new();
                for y in 0..38 {
                    for x in 0..width {
                        rendered.push_str(buf[(x, y)].symbol());
                    }
                    rendered.push('\n');
                }
                assert!(!rendered.contains("EXPLORE"), "bottom bar EXPLORE leaked in {:?}", mode);
                assert!(!rendered.contains("ACTIONS"), "bottom bar ACTIONS leaked in {:?}", mode);
                assert!(rendered.contains("[?]"), "missing [?] pill at w={width}");
                assert!(rendered.contains("Notes"), "missing Notes pill at w={width}");
                assert!(!rendered.contains("Help [?]"), "Help text should be removed at w={width}");
                assert!(
                    state
                        .home_top_hitboxes
                        .iter()
                        .any(|(_, h)| *h == crate::state::HomeTopHit::Help),
                    "missing clickable Help hitbox at w={width}"
                );
                assert!(
                    state
                        .home_top_hitboxes
                        .iter()
                        .any(|(_, h)| *h == crate::state::HomeTopHit::Notes),
                    "missing clickable Notes hitbox at w={width}"
                );
                if let Some((s_rect, _)) = state
                    .home_top_hitboxes
                    .iter()
                    .find(|(_, h)| *h == crate::state::HomeTopHit::Settings)
                {
                    let mut pill_slice = String::new();
                    for x in s_rect.x..s_rect.right().min(width) {
                        pill_slice.push_str(buf[(x, s_rect.y)].symbol());
                    }
                    assert!(
                        pill_slice.contains("Settings"),
                        "Settings hitbox misaligned at w={width} ({:?}): got `{pill_slice}`",
                        mode
                    );
                } else {
                    panic!("missing clickable Settings hitbox at w={width} ({:?})", mode);
                }
                if mode.is_lite() {
                    assert!(
                        !rendered.contains("SAVAGE DECK"),
                        "Sprout mode must not render Savage Command Deck"
                    );
                } else {
                    assert!(
                        rendered.contains("SAVAGE DECK"),
                        "Savage mode must render Savage Command Deck"
                    );
                }
                // All visible un-selected cards must be queued for viewport loading!
                assert!(
                    state.pending_cover_requests.len() >= 4,
                    "expected visible cards queued automatically, got {}",
                    state.pending_cover_requests.len()
                );
            }
        }
    }

    #[test]
    fn test_two_enlarged_portrait_shelves_fit_on_48_row_terminal() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut data = HomeData::empty();
        data.continue_watching.push(Anime::default());
        data.watchlist.push(Anime::default());
        data.trending.push(Anime::default());
        data.popular.push(Anime::default());
        data.top_rated.push(Anime::default());
        data.featured = Some(Anime::default());

        let mut state = AppState::new();
        state.ui_mode = crate::config::UiMode::Savage;
        let backend = TestBackend::new(148, 48);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render(f, &mut state, &data))
            .expect("home screen should render enlarged portrait tiers at 148x48");

        let buf = terminal.backend().buffer();
        let mut rendered = String::new();
        for y in 0..48 {
            for x in 0..148 {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(
            rendered.contains("Continue (1)") || rendered.contains("Continue Watching"),
            "missing row 1"
        );
        assert!(rendered.contains("Trending Now"), "missing row 2");
        assert!(rendered.contains("[?]"), "missing top-right [?] pill");
        assert!(rendered.contains("Notes"), "missing top-right Notes pill");
        assert!(!rendered.contains("ACTIONS"), "bottom command dock should be removed");
        // Verify Pure Ink & Frame: zero colored bg slabs in Top Bar (row 0) and Savage Deck (rows 1..=5)
        for y in 0..=5 {
            for x in 0..148 {
                assert_eq!(
                    buf[(x, y)].bg,
                    Color::Reset,
                    "Pure Ink Home chrome must use transparent bg at ({x},{y})"
                );
            }
        }
    }

    #[test]
    fn test_bento_watchlist_fills_width_without_dead_right_void() {
        // Matches Screenshot (168 cols wide -> left_w 26, spacer 1, wl outer 141, inner 139, usable 137)
        let (vis_n, card_w) = compute_row_card_metrics(137);
        assert_eq!(vis_n, 6);
        assert_eq!(card_w, 21);
        let used = vis_n as u16 * card_w + (vis_n as u16 - 1) * CARD_GAP;
        assert!(137 - used <= 2, "leftover margin {} too wide", 137 - used);

        // Also check 160-col terminal (wl usable = 129)
        let (vis_n2, card_w2) = compute_row_card_metrics(129);
        let used2 = vis_n2 as u16 * card_w2 + (vis_n2 as u16 - 1) * CARD_GAP;
        assert!(129 - used2 <= 5, "leftover margin {} too wide at 129 usable", 129 - used2);
    }

    #[test]
    fn test_watchlist_renders_dividers_and_target_modal_cleanly() {
        use ratatui::{backend::TestBackend, Terminal};

        let mut data = HomeData::empty();
        data.continue_watching.push(Anime {
            id: 10,
            title_romaji: "Solo Leveling".into(),
            ..Anime::default()
        });
        let al_show = Anime {
            id: 1,
            title_romaji: "Attack on Titan".into(),
            ..Anime::default()
        };
        let mal_show = Anime {
            id: 2,
            title_romaji: "Vinland Saga".into(),
            ..Anime::default()
        };
        let both_show = Anime {
            id: 3,
            title_romaji: "Frieren".into(),
            ..Anime::default()
        };
        data.watchlist = vec![al_show, mal_show, both_show.clone()];
        data.watchlist_sources.insert(1, WatchlistSource::AniList);
        data.watchlist_sources.insert(2, WatchlistSource::Mal);
        data.watchlist_sources.insert(3, WatchlistSource::Both);
        data.watchlist_statuses.insert(1, WatchStatus::Watching);
        data.watchlist_statuses.insert(2, WatchStatus::Completed);
        data.watchlist_statuses.insert(3, WatchStatus::Planning);
        data.featured = Some(both_show.clone());

        let mut state = AppState::new();
        state.ui_mode = crate::config::UiMode::Savage;
        state.auth.anilist.username = Some("al_me".into());
        state.auth.mal.username = Some("mal_me".into());

        let backend = TestBackend::new(150, 46);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| render(f, &mut state, &data))
            .expect("home watchlist dividers should render");

        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..46 {
            for x in 0..150 {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        assert!(out.contains("✦ AL"), "missing AniList divider badge");
        assert!(out.contains("◆ MAL"), "missing MAL divider badge");
        assert!(out.contains("◈BOTH"), "missing Both divider badge");
        assert!(out.contains("[AL]"), "missing [AL] card badge");
        assert!(out.contains("[MAL]"), "missing [MAL] card badge");
        assert!(out.contains("·  Watch"), "missing spaced Watching label on card");
        assert!(out.contains("· 󰄬 Done"), "missing spaced Completed label on card");

        // Now open interactive Bento Status & Tracker List Picker modal and verify render
        state.open_watchlist_status_picker(
            both_show,
            crate::state::WatchlistPromptMode::Add,
            Some(WatchStatus::Watching),
            Some(WatchlistSource::Both),
            false,
        );
        terminal
            .draw(|f| {
                render(f, &mut state, &data);
                render_watchlist_target_modal(f, &state);
            })
            .expect("target modal should render cleanly");
        let buf2 = terminal.backend().buffer();
        let mut modal_out = String::new();
        for y in 0..46 {
            for x in 0..150 {
                modal_out.push_str(buf2[(x, y)].symbol());
            }
            modal_out.push('\n');
        }
        assert!(modal_out.contains("UPDATE ANIME STATUS & TRACKER LIST"));
        assert!(modal_out.contains("Both (AL + MAL)"));
        assert!(modal_out.contains("Plan to Watch"));
        assert!(modal_out.contains("Dropped"));
    }

    #[test]
    fn test_watchlist_slots_eliminate_right_void_with_dividers() {
        let mut data = HomeData::empty();
        for id in 1..=6 {
            data.watchlist.push(Anime {
                id,
                title_romaji: format!("AL Show {id}"),
                ..Anime::default()
            });
            data.watchlist_sources.insert(id, WatchlistSource::AniList);
        }
        data.watchlist.push(Anime {
            id: 7,
            title_romaji: "Local Show".into(),
            ..Anime::default()
        });
        data.watchlist_sources.insert(7, WatchlistSource::Local);

        let usable_w = 137u16;
        let slots = compute_watchlist_slots(10, 5, usable_w, 10, 0, &data);
        let cards: Vec<_> = slots
            .iter()
            .filter_map(|s| match s {
                WatchlistRenderSlot::Card { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        assert_eq!(cards.len(), 6, "all 6 AL cards should pack cleanly alongside the divider");
        let right_edge = cards.last().unwrap().x + cards.last().unwrap().width;
        let trailing_slack = (10 + usable_w).saturating_sub(right_edge);
        assert!(
            trailing_slack <= 4,
            "expected minimal right slack with divider present, got {trailing_slack} cols"
        );
    }

    #[test]
    fn test_top_bar_renders_profile_badge_without_concatenation() {
        use ratatui::{backend::TestBackend, Terminal};

        let mut data = HomeData::empty();
        data.trending.push(Anime::default());
        data.popular.push(Anime::default());

        let mut state = AppState::new();
        state.ui_mode = crate::config::UiMode::Savage;
        state.active_profile_name = "Brother".to_string();
        state.active_profile_icon = "✦".to_string();

        let backend = TestBackend::new(140, 2);
        let mut terminal = Terminal::new(backend).unwrap();
        let area = Rect::new(0, 0, 140, 1);
        terminal
            .draw(|f| render_top_bar(f, area, &mut state, &data))
            .unwrap();

        let buf = terminal.backend().buffer();
        let mut row0 = String::new();
        for x in 0..140 {
            row0.push_str(buf[(x, 0)].symbol());
        }
        assert!(row0.contains("✦ Brother"));
        assert!(row0.contains("Notes"));
        assert!(row0.contains("[?]"));
        assert!(!row0.contains("Help [?]"));
        assert!(!row0.contains("SOLUSTrending"));

        // Non-empty queue renders cleanly in Sprout mode too
        state.ui_mode = crate::config::UiMode::Sprout;
        state.queue.enqueue_back(crate::services::queue::QueueItem::new(
            1,
            None,
            Some(2023),
            "Frieren".to_string(),
            "Frieren".to_string(),
            5,
            "1080p".to_string(),
            false,
            "English".to_string(),
            "mpv".to_string(),
        ));
        terminal
            .draw(|f| render_top_bar(f, area, &mut state, &data))
            .unwrap();
        let buf2 = terminal.backend().buffer();
        let mut row0_q = String::new();
        for x in 0..140 {
            row0_q.push_str(buf2[(x, 0)].symbol());
        }
        assert!(row0_q.contains("SOLUS · Sprout"));
        assert!(row0_q.contains("◆ 1"));
        assert!(row0_q.contains("Notes"));
        assert!(row0_q.contains("[?]"));
    }

    #[test]
    fn test_exit_confirm_modal_renders_cleanly_with_and_without_playback() {
        use ratatui::{backend::TestBackend, Terminal};

        let mut state = AppState::new();
        state.open_exit_confirm();
        state.now_playing = Some("Frieren — Episode 1".to_string());

        for (w, h) in [(100u16, 30u16), (60u16, 20u16)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|f| render_exit_confirm_modal(f, &state))
                .unwrap();

            let buf = terminal.backend().buffer();
            let mut text = String::new();
            for y in 0..h {
                for x in 0..w {
                    text.push_str(buf[(x, y)].symbol());
                }
            }
            assert!(text.contains("EXIT SOLUS?"));
            assert!(text.contains("Cancel · Stay"));
            assert!(text.contains("Exit Solus"));
            assert!(text.contains("Playback is active"));
            assert!(text.contains("[N/Esc] Cancel"), "footer hint truncated in {}x{}: {text}", w, h);
        }

        let (_, cw_width) = row_card_metrics_for(&CategoryRow::ContinueWatching, 140);
        assert_eq!(cw_width, CARD_WIDTH);
    }

    #[test]
    fn test_summarize_two_sentences_picks_complete_sentences() {
        let desc = "Aoi Ashito's game has earned him a spot on the A team. Surrounded by elite players like Dr. Akutsu, practices are merciless. Even more trials await him in the third sentence.";
        let two = summarize_two_sentences(desc, 180);
        assert_eq!(
            two,
            "Aoi Ashito's game has earned him a spot on the A team. Surrounded by elite players like Dr. Akutsu, practices are merciless."
        );
        // Tighter budget falls back cleanly to 1 complete sentence rather than mid-word ellipsis
        let one = summarize_two_sentences(desc, 70);
        assert_eq!(one, "Aoi Ashito's game has earned him a spot on the A team.");
    }

    #[test]
    fn test_savage_command_deck_compact_5_rows_and_clickable_actions() {
        use ratatui::{backend::TestBackend, Terminal};

        let mut data = HomeData::empty();
        data.trending.push(Anime {
            id: 7,
            title_romaji: "Aoashi Season 2".to_string(),
            description: Some(
                "Aoi Ashito earns a spot on the A team and faces intense competition from elite youth teammates."
                    .to_string(),
            ),
            score: Some(81),
            episodes: Some(24),
            ..Anime::default()
        });

        let mut state = AppState::new();
        state.ui_mode = crate::config::UiMode::Savage;
        state.active_row = CategoryRow::Trending;
        state.anime4k_mode = crate::config::Anime4KMode::Balanced;

        let backend = TestBackend::new(148, 6);
        let mut terminal = Terminal::new(backend).unwrap();
        let featured = data.trending[0].clone();
        terminal
            .draw(|f| render_featured(f, Rect::new(0, 0, 148, HERO_HEIGHT), &mut state, Some(&featured), &data))
            .unwrap();

        let buf = terminal.backend().buffer();
        let mut rendered = String::new();
        for y in 0..HERO_HEIGHT {
            for x in 0..148 {
                let sym = buf[(x, y)].symbol();
                for ch in sym.chars() {
                    let cp = ch as u32;
                    assert!(!(0x1F300..=0x1FAFF).contains(&cp), "Color emoji leaked in Savage Deck: {ch}");
                }
                rendered.push_str(sym);
            }
            rendered.push('\n');
        }
        assert!(rendered.contains("SAVAGE DECK"), "missing Savage Deck title: {rendered}");
        assert!(rendered.contains("A4K:2x"), "Anime4K badge clipped: {rendered}");
        assert!(rendered.contains("Aoashi Season 2"));
        assert!(rendered.contains("Start E1"));
        assert_eq!(state.home_hero_hitboxes.len(), 5, "all 5 Savage Deck buttons must be clickable");
    }

    #[test]
    fn test_card_geometry_packs_two_shelves_on_155x39_and_clamps_safely() {
        // Reproduces user's 155x39 terminal: TopBar(1) + SavageDeck(5) = 33 rows for shelves
        let avail_h = 39 - TOP_BAR_HEIGHT - hero_height_for(39);
        let geom = solve_card_geometry(avail_h, PosterSize::Auto, HomeRows::Auto, false);
        assert_eq!(geom.visible_rows, 2, "155x39 Savage must fit 2 full shelves with zero bottom void");
        assert!(geom.card_h >= 13 && geom.card_h <= 16, "got card_h={}", geom.card_h);

        // Verify all (PosterSize, HomeRows) combinations stay sane across standard and short terminals
        for (term_h, is_sprout) in [(26u16, false), (39, false), (48, false), (39, true), (48, true)] {
            let ah = if is_sprout {
                term_h.saturating_sub(TOP_BAR_HEIGHT + 2)
            } else {
                term_h.saturating_sub(TOP_BAR_HEIGHT + hero_height_for(term_h))
            };
            for &ps in &PosterSize::ALL {
                for &hr in &HomeRows::ALL {
                    let g = solve_card_geometry(ah, ps, hr, is_sprout);
                    assert!(g.card_h >= MIN_CARD_HEIGHT, "card too short for {ps:?}/{hr:?}: {g:?}");
                    assert!(g.min_card_w >= 13 && g.max_card_w >= g.min_card_w);
                    assert!(g.visible_rows >= 1 && g.visible_rows <= 3);
                }
            }
        }
    }
}
