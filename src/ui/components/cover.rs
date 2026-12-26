//! Anime cover art rendering.
//!
//! - Ghostty / kitty-protocol terminals → real image via ratatui-image
//! - COSMIC / other terminals           → colored halfblock with per-show unique color

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::Widget,
};
use ratatui_image::{picker::Picker, protocol::StatefulProtocol};

/// Dynamically scales and center/upper-biased crops an image so its physical pixel aspect ratio
/// exactly matches the character cell area (`target_cols x target_rows`) for the detected font size.
/// By ensuring pixel dimensions are an exact integer multiple of `(target_cols * font_w, target_rows * font_h)`,
/// `ratatui-image`'s ratio calculation matches identically, guaranteeing 100% frame fill with 0% deadspace.
pub fn scale_to_frame_cover(
    img: image::DynamicImage,
    target_cols: u16,
    target_rows: u16,
    font_size: (u16, u16),
    upper_bias: f32,
) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || target_cols == 0 || target_rows == 0 {
        return img;
    }

    let font_w = (font_size.0 as u32).max(1);
    let font_h = (font_size.1 as u32).max(1);

    let base_pw = target_cols as u32 * font_w;
    let base_ph = target_rows as u32 * font_h;

    // Keep exact integer multiple of (base_pw, base_ph) for zero deadspace while capping
    // at 2x HiDPI (~480px wide) instead of 1280px+, cutting per-card RAM by ~16x.
    let multiplier = (480 / base_pw.max(1)).clamp(1, 2);
    let target_w = base_pw * multiplier;
    let target_h = base_ph * multiplier;
    let target_aspect = target_w as f32 / target_h as f32;
    let current_aspect = w as f32 / h as f32;

    if current_aspect < target_aspect {
        let scale = target_w as f32 / w as f32;
        let scaled_h = ((h as f32 * scale).round() as u32).max(target_h);
        let scaled = img.resize(target_w, scaled_h, image::imageops::FilterType::Lanczos3);

        let excess_h = scaled.height().saturating_sub(target_h);
        let top = ((excess_h as f32) * upper_bias).round() as u32;
        scaled.crop_imm(0, top.min(excess_h), target_w, target_h)
    } else {
        let scale = target_h as f32 / h as f32;
        let scaled_w = ((w as f32 * scale).round() as u32).max(target_w);
        let scaled = img.resize(scaled_w, target_h, image::imageops::FilterType::Lanczos3);

        let excess_w = scaled.width().saturating_sub(target_w);
        let left = excess_w / 2;
        scaled.crop_imm(left, 0, target_w, target_h)
    }
}

/// Scales the full image to fit (`contain`) inside the exact character cell frame (`target_cols x target_rows`)
/// without cropping any edge, centered over a darkened, blurred ambient backdrop of the same image.
/// Guarantees exact `target_w x target_h` pixel dimensions so all cards render at identical sizes.
pub fn scale_to_frame_contain(
    img: image::DynamicImage,
    target_cols: u16,
    target_rows: u16,
    font_size: (u16, u16),
) -> image::DynamicImage {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || target_cols == 0 || target_rows == 0 {
        return img;
    }

    let font_w = (font_size.0 as u32).max(1);
    let font_h = (font_size.1 as u32).max(1);

    let base_pw = target_cols as u32 * font_w;
    let base_ph = target_rows as u32 * font_h;

    let multiplier = (480 / base_pw.max(1)).clamp(1, 2);
    let target_w = base_pw * multiplier;
    let target_h = base_ph * multiplier;

    // 1. Build a fast darkened, blurred ambient backdrop filling 100% of target_w x target_h
    let small_w = 120u32;
    let small_h = ((120u64 * target_h as u64) / target_w.max(1) as u64).max(1) as u32;
    let mut small_bg = img
        .resize_to_fill(small_w, small_h, image::imageops::FilterType::Triangle)
        .to_rgba8();
    small_bg = image::imageops::blur(&small_bg, 6.0);
    for px in small_bg.pixels_mut() {
        px[0] = ((px[0] as u16 * 26) / 100) as u8;
        px[1] = ((px[1] as u16 * 26) / 100) as u8;
        px[2] = ((px[2] as u16 * 26) / 100) as u8;
        px[3] = 255;
    }
    let mut canvas = image::imageops::resize(
        &small_bg,
        target_w,
        target_h,
        image::imageops::FilterType::Triangle,
    );

    // 2. Scale the entire original image to fit inside (target_w, target_h) with zero cropping
    let fg = img.resize(target_w, target_h, image::imageops::FilterType::Lanczos3);
    let fg_rgba = fg.to_rgba8();
    let x_off = target_w.saturating_sub(fg_rgba.width()) / 2;
    let y_off = target_h.saturating_sub(fg_rgba.height()) / 2;
    image::imageops::overlay(&mut canvas, &fg_rgba, x_off as i64, y_off as i64);

    image::DynamicImage::ImageRgba8(canvas)
}

static ACTIVE_THUMBNAIL_STYLE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static ACTIVE_KONSOLE_CELL_ITERM2: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub fn set_active_konsole_cell_iterm2(enabled: bool) {
    ACTIVE_KONSOLE_CELL_ITERM2.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

pub fn active_konsole_cell_iterm2() -> bool {
    ACTIVE_KONSOLE_CELL_ITERM2.load(std::sync::atomic::Ordering::Relaxed)
}

/// Detect KDE Konsole / Yakuake from standard environment variables.
pub fn is_konsole_terminal() -> bool {
    std::env::var_os("KONSOLE_VERSION").is_some()
        || std::env::var_os("KONSOLE_DBUS_WINDOW").is_some()
        || std::env::var_os("KONSOLE_DBUS_SESSION").is_some()
        || std::env::var("TERM_PROGRAM")
            .ok()
            .is_some_and(|p| p.eq_ignore_ascii_case("konsole"))
}

/// Configure `picker.protocol_type` and Konsole cell-locked OSC 1337 mode according to
/// `TerminalGraphicsMode` and detected host terminal capabilities.
pub fn apply_terminal_graphics_mode(
    picker: &mut Picker,
    mode: crate::config::TerminalGraphicsMode,
) {
    use crate::config::TerminalGraphicsMode;
    use ratatui_image::picker::ProtocolType;

    let in_zellij = std::env::var_os("ZELLIJ").is_some()
        || std::env::var_os("ZELLIJ_SESSION_NAME").is_some();
    let in_tmux = std::env::var_os("TMUX").is_some();
    let in_screen = std::env::var_os("STY").is_some();
    let in_multiplexer = in_zellij || in_tmux || in_screen;

    match mode {
        TerminalGraphicsMode::Kitty => {
            picker.protocol_type = ProtocolType::Kitty;
            set_active_konsole_cell_iterm2(false);
        }
        TerminalGraphicsMode::KonsoleIterm2 => {
            picker.protocol_type = ProtocolType::Iterm2;
            set_active_konsole_cell_iterm2(true);
        }
        TerminalGraphicsMode::Sixel => {
            picker.protocol_type = ProtocolType::Sixel;
            set_active_konsole_cell_iterm2(false);
        }
        TerminalGraphicsMode::HalfBlock => {
            picker.protocol_type = ProtocolType::Halfblocks;
            set_active_konsole_cell_iterm2(false);
        }
        TerminalGraphicsMode::Auto => {
            set_active_konsole_cell_iterm2(false);
            if in_multiplexer {
                picker.protocol_type = ProtocolType::Halfblocks;
                return;
            }
            let term_prog = std::env::var("TERM_PROGRAM").ok();
            let term_env = std::env::var("TERM").ok();
            if std::env::var_os("KITTY_WINDOW_ID").is_some()
                || term_env.as_deref().is_some_and(|t| t.contains("kitty"))
                || crate::should_force_ghostty_kitty(
                    term_prog.as_deref(),
                    term_env.as_deref(),
                    in_tmux,
                    in_screen,
                    in_zellij,
                )
            {
                picker.protocol_type = ProtocolType::Kitty;
            } else if is_konsole_terminal() {
                picker.protocol_type = ProtocolType::Iterm2;
                set_active_konsole_cell_iterm2(true);
            } else if std::env::var_os("WEZTERM_EXECUTABLE").is_some()
                || term_prog
                    .as_deref()
                    .is_some_and(|t| t.to_ascii_lowercase().contains("wezterm"))
            {
                picker.protocol_type = ProtocolType::Iterm2;
            }
        }
    }
}

/// Cell-locked OSC 1337 inline image protocol tailored for KDE Konsole / Yakuake
/// (eliminates HiDPI scaling drift, garbled placeholder cells, and scroll ghost images).
#[derive(Clone)]
pub struct StatefulKonsoleIterm2 {
    image: image::DynamicImage,
    encoded: String,
    encoded_size: (u16, u16),
}

impl StatefulKonsoleIterm2 {
    pub fn new(image: image::DynamicImage) -> Self {
        Self {
            image,
            encoded: String::new(),
            encoded_size: (0, 0),
        }
    }

    pub fn encode_osc1337_jpeg(img: &image::DynamicImage, cols: u16, rows: u16) -> Option<String> {
        use base64::Engine;
        let mut jpg = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut jpg);
        img.to_rgb8()
            .write_to(&mut cursor, image::ImageFormat::Jpeg)
            .ok()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&jpg);
        Some(format!(
            "\x1b]1337;File=inline=1;size={};width={cols};height={rows};preserveAspectRatio=0;doNotMoveCursor=1:{b64}\x07",
            jpg.len()
        ))
    }
}

impl StatefulProtocol for StatefulKonsoleIterm2 {
    fn needs_resize(&mut self, _resize: &ratatui_image::Resize, area: Rect) -> Option<Rect> {
        if area.width == 0 || area.height == 0 {
            return None;
        }
        if self.encoded.is_empty() || self.encoded_size != (area.width, area.height) {
            Some(area)
        } else {
            None
        }
    }

    fn resize_encode(
        &mut self,
        _resize: &ratatui_image::Resize,
        _background_color: Option<image::Rgb<u8>>,
        area: Rect,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let target_w = (area.width as u32 * 10).clamp(64, 640);
        let target_h = (area.height as u32 * 20).clamp(64, 960);
        let scaled = self
            .image
            .resize(target_w, target_h, image::imageops::FilterType::Lanczos3);
        if let Some(seq) = Self::encode_osc1337_jpeg(&scaled, area.width, area.height) {
            self.encoded = seq;
            self.encoded_size = (area.width, area.height);
        }
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 || self.encoded.is_empty() {
            return;
        }
        if let Some(top_left) = buf.cell_mut((area.x, area.y)) {
            top_left.set_symbol(&self.encoded);
        }
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                if x == area.x && y == area.y {
                    continue;
                }
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_skip(true);
                }
            }
        }
    }
}

pub fn set_active_thumbnail_style(style: crate::config::ThumbnailStyle) {
    ACTIVE_THUMBNAIL_STYLE.store(style.index() as u8, std::sync::atomic::Ordering::Relaxed);
}

pub fn active_thumbnail_style() -> crate::config::ThumbnailStyle {
    crate::config::ThumbnailStyle::from_idx(
        ACTIVE_THUMBNAIL_STYLE.load(std::sync::atomic::Ordering::Relaxed) as usize,
    )
}

/// Apply user-selected `ThumbnailStyle` filter to an anime cover/thumbnail before protocol upload.
pub fn apply_thumbnail_style(
    img: image::DynamicImage,
    style: crate::config::ThumbnailStyle,
) -> image::DynamicImage {
    use crate::config::ThumbnailStyle;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return img;
    }
    match style {
        ThumbnailStyle::FullHd | ThumbnailStyle::ClassicHalfblock => img,
        ThumbnailStyle::RetroCrisp => {
            let sw = (w / 3).clamp(32, 160);
            let sh = ((h as u64 * sw as u64) / w.max(1) as u64).max(1) as u32;
            let tiny = img.resize_exact(sw, sh, image::imageops::FilterType::Triangle);
            tiny.resize_exact(w, h, image::imageops::FilterType::Nearest)
        }
        ThumbnailStyle::RetroLoFi => {
            let sw = (w / 6).clamp(24, 96);
            let sh = ((h as u64 * sw as u64) / w.max(1) as u64).max(1) as u32;
            let tiny = img.resize_exact(sw, sh, image::imageops::FilterType::Triangle);
            tiny.resize_exact(w, h, image::imageops::FilterType::Nearest)
        }
    }
}

/// Compute a centered sub-`Rect` inside `area` matching `img_w:img_h` under cell pixel size `font_size`.
pub fn fit_centered_rect(area: Rect, img_w: u32, img_h: u32, font_size: (u16, u16)) -> Rect {
    if area.width == 0 || area.height == 0 || img_w == 0 || img_h == 0 {
        return area;
    }
    let fw = font_size.0.max(1) as f64;
    let fh = font_size.1.max(1) as f64;
    let box_w = area.width as f64 * fw;
    let box_h = area.height as f64 * fh;
    let img_aspect = img_w as f64 / img_h as f64;
    let box_aspect = box_w / box_h.max(1.0);
    let (fit_w, fit_h) = if box_aspect > img_aspect {
        let h = area.height;
        let w = ((box_h * img_aspect) / fw).round().clamp(1.0, area.width as f64) as u16;
        (w, h)
    } else {
        let w = area.width;
        let h = ((box_w / img_aspect) / fh).round().clamp(1.0, area.height as f64) as u16;
        (w, h)
    };
    let x = area.x + area.width.saturating_sub(fit_w) / 2;
    let y = area.y + area.height.saturating_sub(fit_h) / 2;
    Rect::new(x, y, fit_w, fit_h)
}

/// Render an embedded PNG/JPG screenshot cleanly inside `area` (preserving aspect ratio)
/// using the active terminal graphics protocol (Kitty / iTerm2 / Halfblocks).
pub fn render_embedded_image_preview(
    frame: &mut ratatui::Frame,
    area: Rect,
    cache_id: &str,
    bytes: &'static [u8],
    state: &mut crate::state::AppState,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if !state.update_preview_raw.contains_key(cache_id) {
        if let Ok(decoded) = image::load_from_memory(bytes) {
            state.update_preview_raw.insert(cache_id.to_string(), decoded);
        } else {
            return;
        }
    }

    let (fit_rect, font_size) = match (state.picker, state.update_preview_raw.get(cache_id)) {
        (Some(picker), Some(raw_img)) => (
            fit_centered_rect(area, raw_img.width(), raw_img.height(), picker.font_size),
            picker.font_size,
        ),
        (_, Some(raw_img)) => (
            fit_centered_rect(area, raw_img.width(), raw_img.height(), (10, 20)),
            (10, 20),
        ),
        _ => (area, (10, 20)),
    };

    let key = (cache_id.to_string(), fit_rect.width, fit_rect.height);
    if !state.update_preview_protos.contains_key(&key) {
        if let (Some(picker), Some(raw_img)) = (state.picker, state.update_preview_raw.get(cache_id))
        {
            let (fw, fh) = font_size;
            let px_w = (fit_rect.width as u32 * fw.max(6) as u32).clamp(64, 1440);
            let px_h = (fit_rect.height as u32 * fh.max(12) as u32).clamp(48, 960);
            let scaled = raw_img.resize(px_w, px_h, image::imageops::FilterType::Lanczos3);
            let proto = build_stateful_protocol(picker, scaled);
            state.update_preview_protos.insert(key.clone(), proto);
        }
    }

    if let Some(proto) = state.update_preview_protos.get_mut(&key) {
        frame.render_stateful_widget(hd_image_widget(), fit_rect, proto);
    }
}

/// Shared `Resize` mode using Lanczos3 instead of ratatui-image's default `FilterType::Nearest`.
pub fn hd_resize_mode() -> ratatui_image::Resize {
    ratatui_image::Resize::Fit(Some(ratatui_image::FilterType::Lanczos3))
}

/// Shared `StatefulImage` widget configured with high-quality CatmullRom downsampling.
pub fn hd_image_widget() -> ratatui_image::StatefulImage {
    ratatui_image::StatefulImage::new(None).resize(hd_resize_mode())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuadrantCell {
    ch: char,
    fg: Color,
    bg: Color,
}

/// Encode a 2×2 block of sRGB pixels `[TL, TR, BL, BR]` into the perceptually closest
/// Unicode Block Element (`U+2580..U+259F`) with 24-bit foreground and background colors.
fn encode_quadrant_cell(pixels: [[u8; 3]; 4]) -> QuadrantCell {
    const PARTITIONS: &[(char, [bool; 4])] = &[
        ('█', [true, true, true, true]),
        ('▀', [true, true, false, false]),
        ('▌', [true, false, true, false]),
        ('▚', [true, false, false, true]),
        ('▘', [true, false, false, false]),
        ('▝', [false, true, false, false]),
        ('▖', [false, false, true, false]),
        ('▗', [false, false, false, true]),
    ];

    let mut best_err = u64::MAX;
    let mut best = QuadrantCell {
        ch: '█',
        fg: Color::Rgb(pixels[0][0], pixels[0][1], pixels[0][2]),
        bg: Color::Rgb(pixels[0][0], pixels[0][1], pixels[0][2]),
    };

    for &(ch, mask) in PARTITIONS {
        let (mut fg_r, mut fg_g, mut fg_b, mut fg_n) = (0u32, 0u32, 0u32, 0u32);
        let (mut bg_r, mut bg_g, mut bg_b, mut bg_n) = (0u32, 0u32, 0u32, 0u32);
        for i in 0..4 {
            let p = pixels[i];
            if mask[i] {
                fg_r += p[0] as u32;
                fg_g += p[1] as u32;
                fg_b += p[2] as u32;
                fg_n += 1;
            } else {
                bg_r += p[0] as u32;
                bg_g += p[1] as u32;
                bg_b += p[2] as u32;
                bg_n += 1;
            }
        }

        let fg = [
            ((fg_r + fg_n / 2) / fg_n) as u8,
            ((fg_g + fg_n / 2) / fg_n) as u8,
            ((fg_b + fg_n / 2) / fg_n) as u8,
        ];
        let bg = if bg_n == 0 {
            fg
        } else {
            [
                ((bg_r + bg_n / 2) / bg_n) as u8,
                ((bg_g + bg_n / 2) / bg_n) as u8,
                ((bg_b + bg_n / 2) / bg_n) as u8,
            ]
        };

        let mut err = 0u64;
        for i in 0..4 {
            let p = pixels[i];
            let target = if mask[i] { fg } else { bg };
            let dr = (p[0] as i64) - (target[0] as i64);
            let dg = (p[1] as i64) - (target[1] as i64);
            let db = (p[2] as i64) - (target[2] as i64);
            // Perceptual RGB weights (human eye is most sensitive to luminance/green).
            err += (2 * dr * dr + 4 * dg * dg + 3 * db * db) as u64;
        }

        if err < best_err {
            best_err = err;
            best = QuadrantCell {
                ch: if fg == bg { '█' } else { ch },
                fg: Color::Rgb(fg[0], fg[1], fg[2]),
                bg: Color::Rgb(bg[0], bg[1], bg[2]),
            };
            if err == 0 {
                break;
            }
        }
    }

    best
}

/// High-resolution 2×2 Unicode quadrant block protocol for terminals without Kitty/Sixel/iTerm2
/// (e.g. Alacritty, Zellij, SSH). Renders 4 subpixels per cell (`2*W × 2*H`) using Lanczos3
/// resampling — doubling horizontal sharpness compared to standard 1×2 `Halfblocks`.
#[derive(Clone)]
pub struct StatefulQuadrants {
    source: ratatui_image::protocol::ImageSource,
    current_rect: Rect,
    cells: Vec<QuadrantCell>,
    hash: u64,
}

impl StatefulQuadrants {
    pub fn new(source: ratatui_image::protocol::ImageSource) -> Self {
        Self {
            source,
            current_rect: Rect::default(),
            cells: Vec::new(),
            hash: 0,
        }
    }
}

impl StatefulProtocol for StatefulQuadrants {
    fn needs_resize(&mut self, resize: &ratatui_image::Resize, area: Rect) -> Option<Rect> {
        resize.needs_resize(&self.source, self.current_rect, area, false)
    }

    fn resize_encode(
        &mut self,
        resize: &ratatui_image::Resize,
        _background_color: Option<image::Rgb<u8>>,
        area: Rect,
    ) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let force = self.source.hash != self.hash;
        let Some(rect) = resize.needs_resize(&self.source, self.current_rect, area, force) else {
            return;
        };
        if rect.width == 0 || rect.height == 0 {
            self.current_rect = rect;
            self.cells.clear();
            self.hash = self.source.hash;
            return;
        }

        let target_w = (rect.width as u32) * 2;
        let target_h = (rect.height as u32) * 2;
        let rgb = self
            .source
            .image
            .resize_exact(target_w, target_h, image::imageops::FilterType::CatmullRom)
            .to_rgb8();

        let mut cells = Vec::with_capacity((rect.width as usize) * (rect.height as usize));
        for cy in 0..rect.height as u32 {
            for cx in 0..rect.width as u32 {
                let p0 = rgb.get_pixel(cx * 2, cy * 2).0;
                let p1 = rgb.get_pixel(cx * 2 + 1, cy * 2).0;
                let p2 = rgb.get_pixel(cx * 2, cy * 2 + 1).0;
                let p3 = rgb.get_pixel(cx * 2 + 1, cy * 2 + 1).0;
                cells.push(encode_quadrant_cell([p0, p1, p2, p3]));
            }
        }

        self.cells = cells;
        self.current_rect = rect;
        self.hash = self.source.hash;
    }

    fn render(&mut self, area: Rect, buf: &mut Buffer) {
        let w = self.current_rect.width;
        let h = self.current_rect.height;
        if w == 0 || h == 0 || self.cells.is_empty() {
            return;
        }
        let draw_w = w.min(area.width);
        let draw_h = h.min(area.height);
        for y in 0..draw_h {
            let row_offset = (y as usize) * (w as usize);
            for x in 0..draw_w {
                let c = self.cells[row_offset + (x as usize)];
                if let Some(cell) = buf.cell_mut((area.x + x, area.y + y)) {
                    cell.set_char(c.ch).set_fg(c.fg).set_bg(c.bg);
                }
            }
        }
    }
}

/// Build a `StatefulProtocol` safely across UI and background worker threads without Kitty ID collisions.
pub fn build_stateful_protocol(
    mut picker: Picker,
    img: image::DynamicImage,
) -> Box<dyn StatefulProtocol> {
    let style = active_thumbnail_style();
    let img = apply_thumbnail_style(img, style);
    if style == crate::config::ThumbnailStyle::ClassicHalfblock {
        picker.protocol_type = ratatui_image::picker::ProtocolType::Halfblocks;
    } else if active_konsole_cell_iterm2()
        && picker.protocol_type == ratatui_image::picker::ProtocolType::Iterm2
    {
        return Box::new(StatefulKonsoleIterm2::new(img));
    }
    static NEXT_KITTY_IMAGE_ID: std::sync::atomic::AtomicU32 =
        std::sync::atomic::AtomicU32::new(100_000);
    if picker.protocol_type == ratatui_image::picker::ProtocolType::Kitty {
        let id = NEXT_KITTY_IMAGE_ID
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .max(1);
        let source = ratatui_image::protocol::ImageSource::new(img, picker.font_size);
        Box::new(ratatui_image::protocol::kitty::StatefulKitty::new(
            source,
            id,
            picker.is_tmux,
        ))
    } else if picker.protocol_type == ratatui_image::picker::ProtocolType::Halfblocks {
        let source = ratatui_image::protocol::ImageSource::new(img, picker.font_size);
        Box::new(StatefulQuadrants::new(source))
    } else {
        picker.new_resize_protocol(img)
    }
}

// ─── Color generation ─────────────────────────────────────────────────────────

/// Convert HSL to RGB.  h ∈ [0,360), s ∈ [0,1], l ∈ [0,1].
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };

    (
        ((r1 + m) * 255.0) as u8,
        ((g1 + m) * 255.0) as u8,
        ((b1 + m) * 255.0) as u8,
    )
}

/// Deterministic color pair from anime ID.
/// Same ID → same colors every time (no flicker, no storage needed).
pub fn color_from_id(anime_id: i64) -> (Color, Color) {
    // Knuth multiplicative hash → hue in [0, 360)
    let hash    = (anime_id.unsigned_abs().wrapping_mul(2_654_435_761)) as u32;
    let hue     = (hash % 360) as f32;
    let hue2    = (hue + 40.0) % 360.0;

    let (r, g, b)    = hsl_to_rgb(hue,  0.65, 0.55); // primary — vibrant
    let (r2, g2, b2) = hsl_to_rgb(hue2, 0.50, 0.30); // secondary — darker complement

    (Color::Rgb(r, g, b), Color::Rgb(r2, g2, b2))
}

// ─── Halfblock cover widget ───────────────────────────────────────────────────

/// A colored halfblock cover widget for terminals without image protocol support.
/// Renders a two-tone block with the show's abbreviated title centered.
pub struct HalfblockCover<'a> {
    pub anime_id: i64,
    pub title:    &'a str,
}

impl<'a> Widget for HalfblockCover<'a> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.width == 0 || area.height == 0 {
            return;
        }

        let (primary, secondary) = color_from_id(self.anime_id);
        let split                = area.height / 2;
        let title_row            = split.saturating_sub(1);

        for row in 0..area.height {
            let bg = if row < split { primary } else { secondary };

            for col in 0..area.width {
                let x = area.x + col;
                let y = area.y + row;

                if x < buf.area.width && y < buf.area.height {
                    let cell = buf.cell_mut((x, y)).unwrap();
                    cell.set_char('▓');
                    cell.set_style(Style::default().fg(bg).bg(bg));
                }
            }
        }

        // Centered title abbreviation (up to 8 chars)
        let abbrev   = abbreviated_title(self.title, area.width as usize);
        let text_len = abbrev.chars().count() as u16;
        let text_x   = area.x + area.width.saturating_sub(text_len) / 2;
        let text_y   = area.y + title_row;

        if text_y < buf.area.height {
            let (r, g, b) = hsl_to_rgb(0.0, 0.0, 1.0); // white text
            for (i, ch) in abbrev.chars().enumerate() {
                let cx = text_x + i as u16;
                if cx < buf.area.width {
                    let cell = buf.cell_mut((cx, text_y)).unwrap();
                    cell.set_char(ch);
                    cell.set_style(
                        Style::default()
                            .fg(Color::Rgb(r, g, b))
                            .bg(primary),
                    );
                }
            }
        }
    }
}

/// Produce a short title label for the cover (max `width` chars, uppercase initials).
fn abbreviated_title(title: &str, max_width: usize) -> String {
    // Try full title if it fits
    if title.len() <= max_width.saturating_sub(2) {
        return title.to_string();
    }

    // Initials of each word (max 4 letters)
    let initials: String = title
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(4)
        .collect::<String>()
        .to_uppercase();

    initials
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_color_from_id_is_deterministic() {
        let (a1, b1) = color_from_id(1535);
        let (a2, b2) = color_from_id(1535);
        assert_eq!(a1, a2);
        assert_eq!(b1, b2);
    }

    #[test]
    fn test_color_from_id_differs_per_show() {
        let (a1, _) = color_from_id(1);
        let (a2, _) = color_from_id(2);
        // Different IDs should (almost certainly) produce different colors
        assert_ne!(a1, a2);
    }

    #[test]
    fn test_color_from_id_handles_zero() {
        // Should not panic
        let _ = color_from_id(0);
    }

    #[test]
    fn test_color_from_id_handles_negative() {
        // Should not panic
        let _ = color_from_id(-999);
    }

    #[test]
    fn test_hsl_to_rgb_red() {
        let (r, g, b) = hsl_to_rgb(0.0, 1.0, 0.5);
        assert_eq!(r, 255);
        assert_eq!(g, 0);
        assert_eq!(b, 0);
    }

    #[test]
    fn test_hsl_to_rgb_white() {
        let (r, g, b) = hsl_to_rgb(0.0, 0.0, 1.0);
        assert_eq!(r, 255);
        assert_eq!(g, 255);
        assert_eq!(b, 255);
    }

    #[test]
    fn test_hsl_to_rgb_black() {
        let (r, g, b) = hsl_to_rgb(0.0, 0.0, 0.0);
        assert_eq!(r, 0);
        assert_eq!(g, 0);
        assert_eq!(b, 0);
    }

    #[test]
    fn test_abbreviated_title_short_title_unchanged() {
        assert_eq!(abbreviated_title("Naruto", 20), "Naruto");
    }

    #[test]
    fn test_abbreviated_title_long_title_uses_initials() {
        // "Attack on Titan" → "AOT"
        let abbrev = abbreviated_title("Attack on Titan", 6);
        assert_eq!(abbrev, "AOT");
    }

    #[test]
    fn test_abbreviated_title_max_four_initials() {
        let abbrev = abbreviated_title("A Very Long Anime Title With Many Words", 4);
        assert!(abbrev.len() <= 4);
    }

    #[test]
    fn test_abbreviated_title_uppercase() {
        let abbrev = abbreviated_title("fullmetal alchemist brotherhood", 5);
        assert_eq!(abbrev, abbrev.to_uppercase());
    }

    #[test]
    fn test_quadrant_protocol_preserves_vertical_edges_and_2x2_corners() {
        use ratatui::widgets::StatefulWidget;

        // Vertical left/right split -> must pick '▌' (which 1x2 Halfblocks cannot represent).
        let cell_v = encode_quadrant_cell([
            [255, 0, 0],
            [0, 0, 255],
            [255, 0, 0],
            [0, 0, 255],
        ]);
        assert_eq!(cell_v.ch, '▌');
        assert_eq!(cell_v.fg, Color::Rgb(255, 0, 0));
        assert_eq!(cell_v.bg, Color::Rgb(0, 0, 255));

        // Single bright top-left subpixel -> must pick '▘'.
        let cell_tl = encode_quadrant_cell([
            [255, 255, 255],
            [10, 10, 10],
            [10, 10, 10],
            [10, 10, 10],
        ]);
        assert_eq!(cell_tl.ch, '▘');
        assert_eq!(cell_tl.fg, Color::Rgb(255, 255, 255));
        assert_eq!(cell_tl.bg, Color::Rgb(10, 10, 10));

        // Full StatefulQuadrants widget render via build_stateful_protocol(Halfblocks).
        let mut picker = Picker::new((10, 20));
        picker.protocol_type = ratatui_image::picker::ProtocolType::Halfblocks;

        // Create an 80x40 image (desired 8x2 cells; fits into 4x1) with a sharp center vertical edge.
        let mut rgb = image::RgbImage::new(80, 40);
        for (x, _y, px) in rgb.enumerate_pixels_mut() {
            *px = if x < 40 {
                image::Rgb([220, 30, 30])
            } else {
                image::Rgb([30, 80, 230])
            };
        }
        let dyn_img = image::DynamicImage::ImageRgb8(rgb);
        let mut proto = build_stateful_protocol(picker, dyn_img);
        let area = Rect::new(0, 0, 4, 2);
        let mut buf = Buffer::empty(area);
        hd_image_widget().render(area, &mut buf, &mut proto);

        // Far-left and far-right cells retain pure red and pure blue colors.
        assert_eq!(buf.cell((0, 0)).unwrap().symbol(), "█");
        assert_eq!(buf.cell((0, 0)).unwrap().fg, Color::Rgb(220, 30, 30));
        assert_eq!(buf.cell((3, 0)).unwrap().symbol(), "█");
        assert_eq!(buf.cell((3, 0)).unwrap().fg, Color::Rgb(30, 80, 230));

        // Sub-cell vertical edge inside a single 1x1 cell resolves to '▌'.
        let mut picker2 = Picker::new((10, 20));
        picker2.protocol_type = ratatui_image::picker::ProtocolType::Halfblocks;
        let mut edge_img = image::RgbImage::new(20, 20);
        for (x, _y, px) in edge_img.enumerate_pixels_mut() {
            *px = if x < 10 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            };
        }
        let mut edge_proto = build_stateful_protocol(picker2, image::DynamicImage::ImageRgb8(edge_img));
        let edge_area = Rect::new(0, 0, 1, 1);
        let mut edge_buf = Buffer::empty(edge_area);
        hd_image_widget().render(edge_area, &mut edge_buf, &mut edge_proto);
        assert_eq!(edge_buf.cell((0, 0)).unwrap().symbol(), "▌");
    }
}
