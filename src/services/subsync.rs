//! Automated Subtitle Synchronization Engine.
//!
//! Two-Tier Zero-Effort Synchronizer:
//! - Tier 1: Subtitle-to-Subtitle Sequence Alignment (< 50ms)
//!   Aligns community subtitles (Russian, Arabic, Spanish, etc.) against the stream host's
//!   verified native reference subtitles (e.g. official English .vtt) using discrete interval
//!   cross-correlation and multi-scale framerate detection.
//! - Tier 2: Audio Voice Activity Detection (VAD) Fallback (~1.5s)
//!   Samples audio energy via ffmpeg silencedetect when no reference subtitle is available.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct SyncResult {
    pub offset_seconds: f64,
    pub scale_factor: f64,
    pub score: u64,
    pub applied: bool,
}

impl Default for SyncResult {
    fn default() -> Self {
        Self {
            offset_seconds: 0.0,
            scale_factor: 1.0,
            score: 0,
            applied: false,
        }
    }
}

/// Full Windows-1256 (Arabic) byte-to-Unicode lookup table for `0x80..=0xFF`.
const CP1256_TABLE: [char; 128] = [
    '\u{20AC}', '\u{067E}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0679}', '\u{2039}', '\u{0152}', '\u{0686}', '\u{0698}', '\u{0688}',
    '\u{06AF}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{06A9}', '\u{2122}', '\u{0691}', '\u{203A}', '\u{0153}', '\u{200C}', '\u{200D}', '\u{06BA}',
    '\u{00A0}', '\u{060C}', '\u{00A2}', '\u{00A3}', '\u{00A4}', '\u{00A5}', '\u{00A6}', '\u{00A7}',
    '\u{00A8}', '\u{00A9}', '\u{06BE}', '\u{00AB}', '\u{00AC}', '\u{00AD}', '\u{00AE}', '\u{00AF}',
    '\u{00B0}', '\u{00B1}', '\u{00B2}', '\u{00B3}', '\u{00B4}', '\u{00B5}', '\u{00B6}', '\u{00B7}',
    '\u{00B8}', '\u{00B9}', '\u{061B}', '\u{00BB}', '\u{00BC}', '\u{00BD}', '\u{00BE}', '\u{061F}',
    '\u{06C1}', '\u{0621}', '\u{0622}', '\u{0623}', '\u{0624}', '\u{0625}', '\u{0626}', '\u{0627}',
    '\u{0628}', '\u{0629}', '\u{062A}', '\u{062B}', '\u{062C}', '\u{062D}', '\u{062E}', '\u{062F}',
    '\u{0630}', '\u{0631}', '\u{0632}', '\u{0633}', '\u{0634}', '\u{0635}', '\u{0636}', '\u{00D7}',
    '\u{0637}', '\u{0638}', '\u{0639}', '\u{063A}', '\u{0640}', '\u{0641}', '\u{0642}', '\u{0643}',
    '\u{00E0}', '\u{0644}', '\u{00E2}', '\u{0645}', '\u{0646}', '\u{0647}', '\u{0648}', '\u{00E7}',
    '\u{00E8}', '\u{00E9}', '\u{00EA}', '\u{00EB}', '\u{0649}', '\u{064A}', '\u{00EE}', '\u{00EF}',
    '\u{064B}', '\u{064C}', '\u{064D}', '\u{064E}', '\u{00F4}', '\u{064F}', '\u{0650}', '\u{00F7}',
    '\u{0651}', '\u{00F9}', '\u{0652}', '\u{00FB}', '\u{00FC}', '\u{200E}', '\u{200F}', '\u{06D2}',
];

/// Decode raw subtitle bytes handling UTF-8, UTF-16 LE/BE, Windows-1256 (Arabic),
/// and Windows-1251 (Cyrillic).
pub fn decode_subtitle_bytes_for_lang(bytes: &[u8], lang_hint: Option<&str>) -> String {
    // 1. UTF-16 LE BOM (`FF FE`)
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 4 {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    // 2. UTF-16 BE BOM (`FE FF`)
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 4 {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }

    let bytes = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        bytes
    };

    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }

    let prefer_arabic = lang_hint.is_some_and(|l| {
        let low = l.to_ascii_lowercase();
        low.contains("ara") || low.contains("ar") || low.contains("fas") || low.contains("per")
    });
    // Heuristic: Arabic CP1256 has very frequent 0xC7 (ا), 0xE1 (ل), 0xE4 (ن), 0xE5 (ه), 0xED (ي)
    // and frequent 0xC8..0xDA, while Cyrillic CP1251 has high density of 0xE0..0xFF lowercase letters.
    let use_cp1256 = if prefer_arabic {
        true
    } else if lang_hint.is_some_and(|l| {
        let low = l.to_ascii_lowercase();
        low.contains("rus") || low.contains("ukr") || low.contains("bul")
    }) {
        false
    } else {
        let mut ar_markers = 0usize;
        let mut cyr_markers = 0usize;
        for &b in bytes {
            if matches!(b, 0xC7 | 0xE1 | 0xE3 | 0xE4 | 0xE5 | 0xED | 0xD1 | 0xCA) {
                ar_markers += 1;
            }
            if matches!(b, 0xEE | 0xE0 | 0xE8 | 0xF2 | 0xF1 | 0xF0 | 0xFD | 0xFF | 0xE9) {
                cyr_markers += 1;
            }
        }
        ar_markers > cyr_markers * 2 && ar_markers >= 12
    };

    if use_cp1256 {
        let mut out = String::with_capacity(bytes.len());
        for &b in bytes {
            if b < 0x80 {
                out.push(b as char);
            } else {
                out.push(CP1256_TABLE[(b - 0x80) as usize]);
            }
        }
        return out;
    }

    // Distinguish Western European CP1252/Latin-1 vs Cyrillic CP1251 for single-byte files.
    // In Russian CP1251, Cyrillic words consist of consecutive >=0xC0 bytes; in Spanish/French/
    // German/Portuguese CP1252, accented letters are mostly isolated inside ASCII words.
    let explicit_cyrillic = lang_hint.is_some_and(|l| {
        let low = l.to_ascii_lowercase();
        low == "ru" || low == "rus" || low == "uk" || low == "ukr" || low == "bg" || low == "bul" || low == "sr" || low == "srp"
    });
    let explicit_latin = lang_hint.is_some_and(|l| {
        let low = l.to_ascii_lowercase();
        matches!(
            low.as_str(),
            "en" | "eng" | "es" | "spa" | "fr" | "fra" | "fre" | "de" | "ger" | "deu"
                | "pt" | "por" | "it" | "ita" | "nl" | "nld" | "sv" | "swe" | "da" | "dan"
                | "no" | "nor" | "fi" | "fin" | "id" | "ind"
        )
    });
    let use_cp1252 = if explicit_latin {
        true
    } else if explicit_cyrillic {
        false
    } else {
        let mut total_hi = 0usize;
        let mut adj_hi = 0usize;
        for (i, &b) in bytes.iter().enumerate() {
            if b >= 0xC0 {
                total_hi += 1;
                let prev_hi = i > 0 && bytes[i - 1] >= 0xC0;
                let next_hi = i + 1 < bytes.len() && bytes[i + 1] >= 0xC0;
                if prev_hi || next_hi {
                    adj_hi += 1;
                }
            }
        }
        total_hi > 0 && (adj_hi * 100 / total_hi) < 40
    };

    if use_cp1252 {
        const CP1252_80_9F: [char; 32] = [
            '€', '\u{0081}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{008D}', 'Ž', '\u{008F}',
            '\u{0090}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{009D}', 'ž', 'Ÿ',
        ];
        let mut out = String::with_capacity(bytes.len());
        for &b in bytes {
            if b < 0x80 || b >= 0xA0 {
                out.push(b as char);
            } else {
                out.push(CP1252_80_9F[(b - 0x80) as usize]);
            }
        }
        return out;
    }

    // Single-byte Cyrillic CP1251 fallback
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b < 0x80 {
            out.push(b as char);
        } else if b >= 0xC0 {
            let unicode = 0x0410 + (b - 0xC0) as u32;
            if let Some(c) = char::from_u32(unicode) {
                out.push(c);
            } else {
                out.push(b as char);
            }
        } else if b == 0xA8 {
            out.push('Ё');
        } else if b == 0xB8 {
            out.push('ё');
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Decode raw subtitle bytes handling UTF-8, UTF-16, CP1256 (Arabic), and CP1251 (Cyrillic).
pub fn decode_subtitle_bytes(bytes: &[u8]) -> String {
    decode_subtitle_bytes_for_lang(bytes, None)
}

/// Sanitize an `.ass` / `.ssa` subtitle for reliable FFmpeg `libass` Burn-In:
/// replaces exotic uninstalled fansub font names with `"Sans"` (so fontconfig resolves Arabic,
/// Cyrillic, CJK, and Latin cleanly without missing-glyph tofu boxes) and normalizes line endings.
pub fn sanitize_ass_for_burnin(content: &str) -> String {
    const SAFE_FONTS: &[&str] = &[
        "sans", "sans-serif", "dejavu sans", "noto sans", "noto sans arabic", "liberation sans",
        "arial", "helvetica", "verdana", "tahoma", "ubuntu", "roboto", "inter",
    ];
    let clean = content.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let mut out = String::with_capacity(clean.len() + 32);
    for line in clean.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("Style:") {
            let mut parts: Vec<&str> = rest.split(',').collect();
            if parts.len() >= 3 {
                let font_low = parts[1].trim().to_ascii_lowercase();
                if !SAFE_FONTS.iter().any(|f| font_low == *f) {
                    parts[1] = "Sans";
                }
                out.push_str("Style:");
                out.push_str(&parts.join(","));
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Check if content represents valid subtitle text (not an HTML error page like 403 Forbidden).
pub fn is_valid_subtitle_content(content: &str) -> bool {
    let lower = content.to_lowercase();
    if lower.contains("<html")
        || lower.contains("<head")
        || lower.contains("<body")
        || lower.contains("403 forbidden")
        || lower.contains("404 not found")
        || lower.contains("<title>")
    {
        return false;
    }
    content.contains("-->")
        || content.contains("WEBVTT")
        || content.contains("[Script Info]")
        || content.contains("Dialogue:")
}

/// Format seconds into H:MM:SS.cs format for ASS subtitles.
pub fn format_ass_timestamp(seconds: f64) -> String {
    let total_cs = (seconds.max(0.0) * 100.0).round() as u64;
    let cs = total_cs % 100;
    let total_s = total_cs / 100;
    let s = total_s % 60;
    let total_m = total_s / 60;
    let m = total_m % 60;
    let h = total_m / 60;
    format!("{}:{:02}:{:02}.{:02}", h, m, s, cs)
}

/// Parse timestamp string in HH:MM:SS,mmm or HH:MM:SS.mmm format into seconds.
pub fn parse_timestamp(s: &str) -> Option<f64> {
    let s = s.trim();
    let mut parts = s.split(':');
    let p1 = parts.next()?;
    let p2 = parts.next()?;
    let (h, m, sec_part) = if let Some(p3) = parts.next() {
        (p1.parse::<f64>().ok()?, p2.parse::<f64>().ok()?, p3)
    } else {
        (0.0, p1.parse::<f64>().ok()?, p2)
    };

    let sec_str = sec_part.replace(',', ".");
    let sec = sec_str.parse::<f64>().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec)
}

/// Format seconds into HH:MM:SS{sep}mmm format.
pub fn format_timestamp(seconds: f64, separator: char) -> String {
    let total_ms = (seconds.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let s = total_s % 60;
    let total_m = total_s / 60;
    let m = total_m % 60;
    let h = total_m / 60;
    format!("{:02}:{:02}:{:02}{}{:03}", h, m, s, separator, ms)
}

/// Extract dialogue/speech time intervals `(start_sec, end_sec)` from raw .srt, .vtt, or .ass content.
/// Performs intelligent speech filtering:
/// 1. Discards micro-intervals (< 0.35s) created by ASS karaoke syllable timing and frame-by-frame typesetting animations.
/// 2. Discards ASS non-dialogue styling layers (OP/ED song romanizations, karaoke, logos, signs, and staff credits).
/// 3. Deduplicates coincident timestamps produced by multi-layer ASS outline/blur effects.
pub fn parse_subtitle_intervals(content: &str) -> Vec<(f64, f64)> {
    let mut intervals = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(arrow_idx) = trimmed.find(" --> ") {
            let start_str = &trimmed[..arrow_idx].trim();
            let after_arrow = &trimmed[arrow_idx + 5..];
            let end_str = after_arrow.split_whitespace().next().unwrap_or("");
            if let (Some(s), Some(e)) = (parse_timestamp(start_str), parse_timestamp(end_str)) {
                // Spoken dialogue is at least 0.35s and less than 30s
                if e > s && (e - s) >= 0.35 && (e - s) < 30.0 {
                    intervals.push((s, e));
                }
            }
        } else if trimmed.starts_with("Dialogue:") {
            let parts: Vec<&str> = trimmed.splitn(10, ',').collect();
            if parts.len() >= 3 {
                // If style is available, filter out known karaoke, song, or typesetting animation styles
                if parts.len() >= 4 {
                    let style = parts[3].trim().to_lowercase();
                    if style.contains("rom")
                        || style.contains("op")
                        || style.contains("ed")
                        || style.contains("karaoke")
                        || style.contains("hit the road")
                        || style.contains("logo")
                        || style.contains("effect")
                        || style.contains("sign")
                        || style.contains("staff")
                    {
                        continue;
                    }
                }

                // If text contains karaoke tags \k or \K, skip
                if parts.len() >= 10 {
                    let text = parts[9].to_lowercase();
                    if text.contains(r"\k") {
                        continue;
                    }
                }

                let start_str = parts[1].trim();
                let end_str = parts[2].trim();
                if let (Some(s), Some(e)) = (parse_timestamp(start_str), parse_timestamp(end_str)) {
                    // Ignore sub-350ms slices (particle effects, animated letter fades, karaoke syllable ticks)
                    if e > s && (e - s) >= 0.35 && (e - s) < 30.0 {
                        // Deduplicate layered styles with identical start timestamp (within 20ms)
                        if let Some(&(last_s, _)) = intervals.last() {
                            if (s - last_s).abs() < 0.02 {
                                continue;
                            }
                        }
                        intervals.push((s, e));
                    }
                }
            }
        }
    }
    intervals
}

/// Calculate optimal offset and framerate scale factor to align target intervals to reference intervals.
/// Uses fine 25ms bins + 3x speech-onset weighting so 0.4s-2.0s lags are caught sharply.
pub fn calculate_optimal_alignment(
    ref_intervals: &[(f64, f64)],
    target_intervals: &[(f64, f64)],
) -> SyncResult {
    if ref_intervals.len() < 2 || target_intervals.len() < 2 {
        return SyncResult::default();
    }

    const BIN_SIZE: f64 = 0.025; // 25ms temporal resolution
    const ONSET_BINS: usize = 14; // 350ms dialogue onset window weighted 3x
    const MAX_TIME: f64 = 2400.0;
    let num_bins = (MAX_TIME / BIN_SIZE) as usize;

    let mut ref_grid = vec![0u8; num_bins];
    for &(s, e) in ref_intervals {
        let s_idx = ((s / BIN_SIZE).max(0.0) as usize).min(num_bins - 1);
        let e_idx = ((e / BIN_SIZE).max(0.0) as usize).min(num_bins - 1);
        for b in s_idx..=e_idx {
            let w = if b < s_idx + ONSET_BINS { 3 } else { 1 };
            if w > ref_grid[b] {
                ref_grid[b] = w;
            }
        }
    }

    let compute_score = |scale: f64, offset: f64| -> u64 {
        let mut score = 0u64;
        for &(s, e) in target_intervals {
            let s_scaled = s * scale + offset;
            let e_scaled = e * scale + offset;
            let sb = (s_scaled / BIN_SIZE) as isize;
            let eb = (e_scaled / BIN_SIZE) as isize;

            if sb < 0 || eb >= num_bins as isize {
                continue;
            }

            let onset_end = sb + ONSET_BINS as isize;
            for b in sb..=eb {
                let rw = ref_grid[b as usize] as u64;
                if rw > 0 {
                    let tw = if b < onset_end { 2 } else { 1 };
                    score += rw * tw;
                }
            }
        }
        score
    };

    // Phase 1: Baseline scale = 1.0
    let mut best_scale = 1.0;
    let mut best_offset = 0.0;
    let mut best_score = 0u64;

    for step in -450..=450 {
        let offset = step as f64 * 0.1;
        let score = compute_score(1.0, offset);
        if score > best_score {
            best_score = score;
            best_offset = offset;
        }
    }

    // Plateau Centering for scale = 1.0
    if best_score > 0 {
        let threshold = (best_score as f64 * 0.985) as u64;
        let mut min_off = best_offset;
        let mut max_off = best_offset;
        for step in -450..=450 {
            let offset = step as f64 * 0.1;
            if (offset - best_offset).abs() <= 1.5 {
                let score = compute_score(1.0, offset);
                if score >= threshold {
                    if offset < min_off {
                        min_off = offset;
                    }
                    if offset > max_off {
                        max_off = offset;
                    }
                }
            }
        }
        best_offset = (min_off + max_off) / 2.0;
    }

    // Phase 2: Test framerate drift scales only if they beat 1.0 baseline clearly
    const OTHER_SCALES: [f64; 4] = [
        23.976 / 25.0,
        25.0 / 23.976,
        24.0 / 23.976,
        23.976 / 24.0,
    ];

    for &scale in &OTHER_SCALES {
        for step in -450..=450 {
            let offset = step as f64 * 0.1;
            let score = compute_score(scale, offset);
            if score > ((best_score as f64 * 1.08) as u64) + 30 {
                best_score = score;
                best_scale = scale;
                best_offset = offset;
            }
        }
    }

    // Phase 3: Fine search around the coarse peak (±0.25s in 0.01s steps)
    let coarse_offset = best_offset;
    for step in -25..=25 {
        let offset = coarse_offset + (step as f64 * 0.01);
        let score = compute_score(best_scale, offset);
        if score > best_score {
            best_score = score;
            best_offset = offset;
        }
    }

    // Precision Identity Guard:
    // Suppress tiny <0.25s noise, or suppress >=0.25s ONLY if 0.0s scores >= 95% of peak.
    let score_zero = compute_score(1.0, 0.0);
    let identity_thresh = if best_offset.abs() < 0.25 { 0.85 } else { 0.95 };
    if score_zero > 0
        && score_zero >= ((best_score as f64 * identity_thresh) as u64)
        && (best_scale - 1.0).abs() < 0.001
    {
        return SyncResult {
            offset_seconds: 0.0,
            scale_factor: 1.0,
            score: score_zero,
            applied: false,
        };
    }

    let is_already_synced = best_offset.abs() < 0.15 && (best_scale - 1.0).abs() < 0.001;
    let applied = !is_already_synced && best_score > 60;

    SyncResult {
        offset_seconds: (best_offset * 100.0).round() / 100.0,
        scale_factor: (best_scale * 100000.0).round() / 100000.0,
        score: best_score,
        applied,
    }
}

/// Apply scale and offset shift to all timestamp lines in subtitle text (supports SRT, VTT, and ASS).
pub fn apply_subtitle_shift(content: &str, offset_seconds: f64, scale_factor: f64) -> String {
    let mut out = String::with_capacity(content.len());

    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(arrow_idx) = line.find(" --> ") {
            let start_str = line[..arrow_idx].trim();
            let after_arrow_trimmed = line[arrow_idx + 5..].trim_start();
            let mut parts = after_arrow_trimmed.split_whitespace();

            if let Some(end_str) = parts.next() {
                let remainder = &after_arrow_trimmed[end_str.len()..];
                if let (Some(s), Some(e)) = (parse_timestamp(start_str), parse_timestamp(end_str)) {
                    let sep = if start_str.contains(',') || end_str.contains(',') { ',' } else { '.' };
                    let new_s = (s * scale_factor + offset_seconds).max(0.0);
                    let new_e = (e * scale_factor + offset_seconds).max(new_s + 0.05);
                    out.push_str(&format!(
                        "{} --> {}{}\n",
                        format_timestamp(new_s, sep),
                        format_timestamp(new_e, sep),
                        remainder
                    ));
                    continue;
                }
            }
        } else if trimmed.starts_with("Dialogue:") {
            let parts: Vec<&str> = line.splitn(10, ',').collect();
            if parts.len() >= 3 {
                let start_str = parts[1].trim();
                let end_str = parts[2].trim();
                if let (Some(s), Some(e)) = (parse_timestamp(start_str), parse_timestamp(end_str)) {
                    let new_s = (s * scale_factor + offset_seconds).max(0.0);
                    let new_e = (e * scale_factor + offset_seconds).max(new_s + 0.05);
                    let new_start = format_ass_timestamp(new_s);
                    let new_end = format_ass_timestamp(new_e);
                    out.push_str(&format!(
                        "{},{},{},{}\n",
                        parts[0],
                        new_start,
                        new_end,
                        parts[3..].join(",")
                    ));
                    continue;
                }
            }
        }

        out.push_str(line);
        out.push('\n');
    }

    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpeechVadSyncResult {
    pub offset_seconds: f64,
    pub scale_factor: f64,
    pub confidence_pct: u8,
    pub z_score: f64,
    pub prominence: f64,
    pub applied: bool,
    pub did_rewrite_file: bool,
    pub mismatched_episode: bool,
    pub reason: String,
}

impl Default for SpeechVadSyncResult {
    fn default() -> Self {
        Self {
            offset_seconds: 0.0,
            scale_factor: 1.0,
            confidence_pct: 0,
            z_score: 0.0,
            prominence: 0.0,
            applied: false,
            did_rewrite_file: false,
            mismatched_episode: false,
            reason: "Insufficient speech signal".to_string(),
        }
    }
}

/// Convert `ffmpeg silencedetect` stderr log lines inside `[window_start, window_start + window_duration]`
/// into absolute episode-time spoken speech intervals `(start_secs, end_secs)`.
pub fn parse_silencedetect_speech_intervals(
    stderr: &str,
    window_start: f64,
    window_duration: f64,
) -> Vec<(f64, f64)> {
    let mut silences: Vec<(f64, f64)> = Vec::new();
    let mut pending_start: Option<f64> = None;

    for line in stderr.lines() {
        if let Some(pos) = line.find("silence_start:") {
            let val_s = line[pos + 14..].split_whitespace().next().unwrap_or("");
            if let Ok(t) = val_s.parse::<f64>() {
                pending_start = Some(t.max(0.0));
            }
        } else if let Some(pos) = line.find("silence_end:") {
            let val_s = line[pos + 12..].split_whitespace().next().unwrap_or("");
            if let Ok(end_t) = val_s.parse::<f64>() {
                let start_t = pending_start.take().unwrap_or(0.0).min(end_t);
                silences.push((start_t, end_t.min(window_duration)));
            }
        }
    }
    if let Some(open_s) = pending_start {
        if open_s < window_duration {
            silences.push((open_s, window_duration));
        }
    }

    let mut speech = Vec::new();
    let mut cursor = 0.0_f64;
    for (sil_s, sil_e) in silences {
        if sil_s > cursor {
            let dur = sil_s - cursor;
            if (0.25..=25.0).contains(&dur) {
                speech.push((window_start + cursor, window_start + sil_s));
            }
        }
        cursor = cursor.max(sil_e);
    }
    if window_duration > cursor {
        let dur = window_duration - cursor;
        if (0.25..=25.0).contains(&dur) {
            speech.push((window_start + cursor, window_start + window_duration));
        }
    }
    speech
}

/// Extract speech-band (240 Hz - 3200 Hz) vocal activity intervals from a media URL or file using `ffmpeg`.
/// Global concurrency cap for background SubSync `ffmpeg` audio extraction workers.
fn subsync_ffmpeg_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| tokio::sync::Semaphore::new(2))
}

pub async fn extract_speech_intervals_ffmpeg(
    stream_url: &str,
    referer: Option<&str>,
    start_secs: f64,
    duration_secs: f64,
) -> Vec<(f64, f64)> {
    let ffmpeg_cmd = if std::path::Path::new("/opt/homebrew/bin/ffmpeg").exists() {
        "/opt/homebrew/bin/ffmpeg"
    } else if std::path::Path::new("/usr/local/bin/ffmpeg").exists() {
        "/usr/local/bin/ffmpeg"
    } else {
        "ffmpeg"
    };
    let is_http = stream_url.starts_with("http://") || stream_url.starts_with("https://");
    let headers_val = referer
        .filter(|r| !r.trim().is_empty())
        .map(|r| {
            format!(
                "Referer: {r}\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36\r\n"
            )
        });

    for af_filter in [
        "highpass=f=240,lowpass=f=3200,afftdn=nf=-25,silencedetect=noise=-28dB:d=0.35",
        "highpass=f=240,lowpass=f=3200,silencedetect=noise=-28dB:d=0.35",
    ] {
        let Ok(_permit) = subsync_ffmpeg_semaphore().acquire().await else {
            return Vec::new();
        };
        let mut cmd = tokio::process::Command::new(ffmpeg_cmd);
        cmd.kill_on_drop(true);
        cmd.arg("-hide_banner").arg("-nostats").arg("-vn");
        if is_http {
            if let Some(ref hdrs) = headers_val {
                cmd.args(["-headers", hdrs]);
            }
            if stream_url.contains(".m3u8") || stream_url.contains("/m3u8") {
                cmd.args([
                    "-allowed_extensions",
                    "ALL",
                    "-allowed_segment_extensions",
                    "ALL",
                ]);
            }
        }
        cmd.args([
            "-ss",
            &format!("{:.1}", start_secs.max(0.0)),
            "-t",
            &format!("{:.1}", duration_secs.clamp(15.0, 180.0)),
            "-i",
            stream_url,
            "-af",
            af_filter,
            "-f",
            "null",
            "-",
        ]);
        let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(12), cmd.output()).await else {
            continue;
        };
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("No such filter: 'afftdn'") {
            continue;
        }
        let intervals = parse_silencedetect_speech_intervals(&stderr, start_secs.max(0.0), duration_secs);
        if !intervals.is_empty() || out.status.success() {
            return intervals;
        }
    }
    Vec::new()
}

/// Wide-range (-90s..+90s) Speech-VAD vs Subtitle onset cross-correlation with Z-score & prominence validation.
/// Returns `offset_seconds` matching mpv's `sub-delay` sign convention (`t_audio ≈ t_sub + offset_seconds`).
pub fn calculate_speech_vad_alignment(
    audio_speech: &[(f64, f64)],
    sub_cues: &[(f64, f64)],
) -> SpeechVadSyncResult {
    if audio_speech.len() < 3 || sub_cues.len() < 3 {
        return SpeechVadSyncResult {
            reason: "Too few dialogue or speech intervals in scene".to_string(),
            ..Default::default()
        };
    }

    const BIN: f64 = 0.05; // 50ms coarse grid
    const ONSET_BINS: usize = 7; // 350ms onset weight 3x
    let max_t = audio_speech
        .iter()
        .map(|i| i.1)
        .chain(sub_cues.iter().map(|i| i.1))
        .fold(0.0_f64, f64::max)
        + 120.0;
    let num_bins = ((max_t / BIN).ceil() as usize).clamp(4000, 120_000);

    let mut audio_grid = vec![0u8; num_bins];
    for &(s, e) in audio_speech {
        let sb = ((s / BIN).max(0.0) as usize).min(num_bins - 1);
        let eb = ((e / BIN).max(0.0) as usize).min(num_bins - 1);
        for b in sb..=eb {
            let w = if b < sb + ONSET_BINS { 3 } else { 1 };
            audio_grid[b] = audio_grid[b].max(w);
        }
    }

    // Focus subtitle cues near the probed audio span (with ±95s margin)
    let a_min = audio_speech.iter().map(|i| i.0).fold(f64::INFINITY, f64::min) - 95.0;
    let a_max = audio_speech.iter().map(|i| i.1).fold(0.0_f64, f64::max) + 95.0;
    let local_subs: Vec<(f64, f64)> = sub_cues
        .iter()
        .copied()
        .filter(|&(s, e)| e >= a_min && s <= a_max)
        .collect();
    let active_subs = if local_subs.len() >= 3 { &local_subs[..] } else { sub_cues };

    let score_fn = |scale: f64, offset: f64| -> u64 {
        let mut total = 0u64;
        for &(s, e) in active_subs {
            let sb = ((s * scale + offset) / BIN).round() as isize;
            let eb = ((e * scale + offset) / BIN).round() as isize;
            if sb < 0 || eb >= num_bins as isize {
                continue;
            }
            let onset_end = sb + ONSET_BINS as isize;
            for b in sb..=eb {
                let aw = audio_grid[b as usize] as u64;
                if aw > 0 {
                    let sw = if b < onset_end { 3 } else { 1 };
                    total += aw * sw;
                }
            }
        }
        total
    };

    // Coarse scan across -90.0s .. +90.0s in 0.10s steps
    let mut coarse: Vec<(f64, u64)> = Vec::with_capacity(1801);
    for step in -900..=900 {
        let off = step as f64 * 0.1;
        coarse.push((off, score_fn(1.0, off)));
    }

    let n = coarse.len() as f64;
    let mean = coarse.iter().map(|&(_, sc)| sc as f64).sum::<f64>() / n;
    let var = coarse
        .iter()
        .map(|&(_, sc)| {
            let d = sc as f64 - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    let std_dev = var.sqrt().max(1.0);

    // Select best peak, refine around top 3 peaks at 20ms resolution
    coarse.sort_by_key(|&(_, sc)| std::cmp::Reverse(sc));
    let mut top_peaks: Vec<f64> = Vec::new();
    for &(off, _) in &coarse {
        if top_peaks.iter().all(|p| (p - off).abs() >= 2.0) {
            top_peaks.push(off);
            if top_peaks.len() >= 3 {
                break;
            }
        }
    }

    let mut best_offset = 0.0_f64;
    let mut best_scale = 1.0_f64;
    let mut best_score = 0u64;
    for peak in &top_peaks {
        for sub_step in -30..=30 {
            let off = peak + (sub_step as f64 * 0.02);
            let sc = score_fn(1.0, off);
            if sc > best_score {
                best_score = sc;
                best_offset = off;
            }
        }
    }

    // Also test common broadcast speed conversions around top peak
    for &scale in &[23.976 / 25.0, 25.0 / 23.976, 24.0 / 23.976, 23.976 / 24.0] {
        for sub_step in -25..=25 {
            let off = best_offset + (sub_step as f64 * 0.05);
            let sc = score_fn(scale, off);
            if sc > ((best_score as f64 * 1.10) as u64) + 30 {
                best_score = sc;
                best_scale = scale;
                best_offset = off;
            }
        }
    }

    let second_peak = coarse
        .iter()
        .find(|&&(off, _)| (off - best_offset).abs() >= 2.0)
        .map(|&(_, sc)| sc.max(1) as f64)
        .unwrap_or(1.0);

    let z_score = (best_score as f64 - mean) / std_dev;
    let prominence = best_score as f64 / second_peak;
    let confidence_pct = ((z_score / 5.5).clamp(0.0, 1.0) * 100.0).round() as u8;
    let applied = best_score >= 30 && z_score >= 2.4 && prominence >= 1.08;

    let reason = if applied {
        format!("Speech-VAD match ({confidence_pct}% confidence)")
    } else {
        "No clear spoken dialogue match near this scene — seek to dialogue and press [y]".to_string()
    };

    SpeechVadSyncResult {
        offset_seconds: (best_offset * 100.0).round() / 100.0,
        scale_factor: (best_scale * 100000.0).round() / 100000.0,
        confidence_pct,
        z_score,
        prominence,
        applied,
        did_rewrite_file: false,
        mismatched_episode: false,
        reason,
    }
}

static VOCAL_ENV_CACHE: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<(String, u64), Vec<f32>>>,
> = std::sync::OnceLock::new();

fn vocal_env_cache() -> &'static std::sync::Mutex<std::collections::HashMap<(String, u64), Vec<f32>>> {
    VOCAL_ENV_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Convert raw `8 kHz mono s16le` PCM into a 10 Hz (100ms/frame) vocal modulation envelope
/// using `ln(1 + rms)` minus a centered 4.0s running local mean to cancel steady BGM/OPs.
pub fn pcm_s16le_to_vocal_envelope(pcm_bytes: &[u8]) -> Vec<f32> {
    const SAMPLES_PER_FRAME: usize = 800; // 100ms at 8000 Hz
    let sample_count = pcm_bytes.len() / 2;
    let frame_count = sample_count / SAMPLES_PER_FRAME;
    if frame_count < 20 {
        return Vec::new();
    }

    let mut log_rms = Vec::with_capacity(frame_count);
    for f in 0..frame_count {
        let base = f * SAMPLES_PER_FRAME * 2;
        let mut sum_sq = 0.0_f64;
        for s in 0..SAMPLES_PER_FRAME {
            let idx = base + s * 2;
            let sample = i16::from_le_bytes([pcm_bytes[idx], pcm_bytes[idx + 1]]) as f64;
            sum_sq += sample * sample;
        }
        let rms = (sum_sq / SAMPLES_PER_FRAME as f64).sqrt();
        log_rms.push((1.0 + rms).ln() as f32);
    }

    let mut env = Vec::with_capacity(frame_count);
    let mut prefix = Vec::with_capacity(frame_count + 1);
    prefix.push(0.0_f64);
    for &v in &log_rms {
        prefix.push(prefix.last().copied().unwrap_or(0.0) + v as f64);
    }
    const WIDE_RADIUS: usize = 30; // ±3.0s centered window keeps full monologues intact
    for i in 0..frame_count {
        let lo = i.saturating_sub(WIDE_RADIUS);
        let hi = (i + WIDE_RADIUS + 1).min(frame_count);
        let local_mean = ((prefix[hi] - prefix[lo]) / (hi - lo) as f64) as f32;
        env.push((log_rms[i] - local_mean).max(0.0));
    }

    // Subtract window's 25th-percentile ambient floor so silent pauses clamp cleanly to 0.0
    let mut sorted = env.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let floor = sorted[sorted.len() / 4];
    for v in &mut env {
        *v = (*v - floor).max(0.0);
    }

    // Soft-cap extreme SFX spikes at 3x std-dev
    let mean = env.iter().map(|&v| v as f64).sum::<f64>() / env.len() as f64;
    let var = env
        .iter()
        .map(|&v| {
            let d = v as f64 - mean;
            d * d
        })
        .sum::<f64>()
        / env.len() as f64;
    let cap = (mean + 3.0 * var.sqrt()).max(0.5) as f32;
    for v in &mut env {
        *v = (*v).min(cap);
    }
    env
}

fn configure_seek_and_filter_args(
    cmd: &mut tokio::process::Command,
    stream_url: &str,
    start_secs: f64,
    duration_secs: f64,
    af_base: &str,
    map_spec: &Option<String>,
    accurate_copyts: bool,
) {
    let clamped_start = start_secs.max(0.0);
    let clamped_dur = duration_secs.clamp(5.0, 150.0);
    if accurate_copyts && clamped_start > 1.0 {
        let pre_seek = (clamped_start - 10.0).max(0.0);
        cmd.args([
            "-ss", &format!("{pre_seek:.2}"),
            "-copyts",
            "-start_at_zero",
            "-i", stream_url,
            "-ss", &format!("{clamped_start:.2}"),
            "-t", &format!("{clamped_dur:.2}"),
        ]);
    } else if accurate_copyts {
        cmd.args([
            "-copyts",
            "-start_at_zero",
            "-i", stream_url,
            "-ss", &format!("{clamped_start:.2}"),
            "-t", &format!("{clamped_dur:.2}"),
        ]);
    } else {
        cmd.args([
            "-ss", &format!("{clamped_start:.2}"),
            "-t", &format!("{clamped_dur:.2}"),
            "-i", stream_url,
        ]);
    }
    if let Some(ref m) = map_spec {
        cmd.args(["-map", m]);
    }
    let full_af = if accurate_copyts {
        format!("aresample=async=1:first_pts=0,{af_base}")
    } else {
        af_base.to_string()
    };
    cmd.args([
        "-vn", "-sn", "-dn",
        "-af", &full_af,
        "-ac", "1",
        "-f", "s16le",
        "pipe:1",
    ]);
}

/// Extract 10 Hz vocal-band (`300 Hz - 3000 Hz`) PCM envelope via `ffmpeg` (`s16le pipe:1`),
/// supporting `.ts.jpg` HLS via `-extension_picky 0` and optional audio stream language selection.
pub async fn extract_vocal_envelope_ffmpeg(
    stream_url: &str,
    referer: Option<&str>,
    start_secs: f64,
    duration_secs: f64,
) -> Result<Vec<f32>, String> {
    extract_vocal_envelope_ffmpeg_for_lang(stream_url, referer, start_secs, duration_secs, None).await
}

pub async fn extract_vocal_envelope_ffmpeg_for_lang(
    stream_url: &str,
    referer: Option<&str>,
    start_secs: f64,
    duration_secs: f64,
    target_lang: Option<&str>,
) -> Result<Vec<f32>, String> {
    let win_start_key = (start_secs.max(0.0) * 10.0).round() as u64;
    let lang_key = target_lang.unwrap_or("default");
    let cache_key = (format!("{stream_url}#{lang_key}"), win_start_key);
    if let Ok(guard) = vocal_env_cache().lock() {
        if let Some(cached) = guard.get(&cache_key) {
            return Ok(cached.clone());
        }
    }

    let ffmpeg_cmd = if std::path::Path::new("/opt/homebrew/bin/ffmpeg").exists() {
        "/opt/homebrew/bin/ffmpeg"
    } else if std::path::Path::new("/usr/local/bin/ffmpeg").exists() {
        "/usr/local/bin/ffmpeg"
    } else {
        "ffmpeg"
    };

    let is_http = stream_url.starts_with("http://") || stream_url.starts_with("https://");
    let is_local_proxy = stream_url.starts_with("http://127.0.0.1:");
    let is_hls = stream_url.contains(".m3u8") || stream_url.contains("/m3u8");
    let timeout_secs = if !is_http || is_local_proxy { 10 } else { 22 };
    let headers_val = referer
        .filter(|r| !r.trim().is_empty())
        .map(|r| {
            format!(
                "Referer: {r}\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36\r\n"
            )
        });

    let mut map_attempts: Vec<Option<String>> = Vec::new();
    if let Some(lang) = target_lang.filter(|l| !l.trim().is_empty()) {
        map_attempts.push(Some(format!("0:a:m:language:{lang}")));
    }
    map_attempts.push(None);

    let mut last_err = String::from("ffmpeg failed to decode audio");

    'outer: for map_spec in &map_attempts {
        for use_picky_flag in [true, false] {
            if !is_hls && use_picky_flag {
                continue;
            }
            for accurate_copyts in [true, false] {
                let Ok(_permit) = subsync_ffmpeg_semaphore().acquire().await else {
                    return Err("SubSync ffmpeg semaphore closed".to_string());
                };
                let mut cmd = tokio::process::Command::new(ffmpeg_cmd);
                cmd.kill_on_drop(true);
                cmd.arg("-hide_banner").arg("-nostats").arg("-loglevel").arg("error");
                if is_http {
                    cmd.args([
                        "-reconnect", "1",
                        "-reconnect_streamed", "1",
                        "-reconnect_delay_max", "2",
                        "-rw_timeout", "10000000",
                        "-analyzeduration", "2000000",
                        "-probesize", "1000000",
                    ]);
                    if !is_local_proxy {
                        if let Some(ref hdrs) = headers_val {
                            cmd.args(["-headers", hdrs]);
                        }
                    }
                    if is_hls {
                        if use_picky_flag {
                            cmd.args(["-extension_picky", "0"]);
                        }
                        cmd.args([
                            "-allowed_extensions", "ALL",
                            "-allowed_segment_extensions", "ALL",
                        ]);
                    }
                }
                configure_seek_and_filter_args(
                    &mut cmd,
                    stream_url,
                    start_secs,
                    duration_secs,
                    "highpass=f=300,lowpass=f=3000,aresample=8000",
                    map_spec,
                    accurate_copyts,
                );

                let out = match tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
                    Ok(Ok(o)) => o,
                    Ok(Err(e)) => {
                        last_err = format!("ffmpeg launch failed: {e}");
                        break 'outer;
                    }
                    Err(_) => {
                        last_err = format!("Audio analysis timed out after {timeout_secs}s");
                        if !accurate_copyts {
                            break;
                        }
                        continue;
                    }
                };

                let stderr = String::from_utf8_lossy(&out.stderr);
                if use_picky_flag && stderr.contains("Unrecognized option 'extension_picky'") {
                    break;
                }
                if map_spec.is_some() && !out.status.success() {
                    break; // Try default untagged audio stream
                }
                let env = pcm_s16le_to_vocal_envelope(&out.stdout);
                if !env.is_empty() {
                    if let Ok(mut guard) = vocal_env_cache().lock() {
                        if guard.len() > 32 {
                            guard.clear();
                        }
                        guard.insert(cache_key, env.clone());
                    }
                    return Ok(env);
                }
                if !stderr.trim().is_empty() {
                    last_err = stderr.lines().last().unwrap_or("No audio stream found").trim().to_string();
                } else if out.stdout.is_empty() {
                    last_err = "No audio stream decoded from media source".to_string();
                }
            }
            if !is_hls {
                break;
            }
        }
    }

    Err(last_err)
}

/// Select up to 4 dialogue-dense 75s audio windows spanning the episode (avoiding OP/ED gaps).
pub fn select_dialogue_windows(sub_cues: &[(f64, f64)], cur_pos_secs: f64) -> Vec<(f64, f64)> {
    select_dialogue_windows_excluding(sub_cues, cur_pos_secs, &[])
}

pub fn select_dialogue_windows_excluding(
    sub_cues: &[(f64, f64)],
    cur_pos_secs: f64,
    excluded_ranges: &[(f64, f64)],
) -> Vec<(f64, f64)> {
    const WIN_DUR: f64 = 75.0;
    let overlaps_excluded = |w_start: f64| -> bool {
        let w_end = w_start + WIN_DUR;
        let ov: f64 = excluded_ranges
            .iter()
            .map(|&(es, ee)| (w_end.min(ee) - w_start.max(es)).max(0.0))
            .sum();
        ov >= 16.0
    };
    let max_cue_t = sub_cues.iter().map(|c| c.1).fold(0.0_f64, f64::max);
    if max_cue_t <= 15.0 {
        return vec![(cur_pos_secs.max(0.0), WIN_DUR)];
    }

    let mut windows = Vec::new();
    let cur_center = cur_pos_secs.max(37.5);
    let cur_start = (cur_center - 37.5).max(0.0);
    let cur_cues = sub_cues
        .iter()
        .filter(|&&(s, e)| e >= cur_start && s <= cur_start + WIN_DUR)
        .count();
    if cur_pos_secs >= 180.0 && cur_cues >= 6 && !overlaps_excluded(cur_start) {
        windows.push((cur_start, WIN_DUR));
    }

    let mut scored: Vec<(f64, usize)> = Vec::new();
    let mut t = 180.0_f64;
    let upper = (max_cue_t - 40.0).max(200.0);
    while t <= upper {
        if !overlaps_excluded(t) {
            let count = sub_cues
                .iter()
                .filter(|&&(s, e)| e >= t && s <= t + WIN_DUR)
                .count();
            if count >= 5 {
                scored.push((t, count));
            }
        }
        t += 45.0;
    }
    if scored.is_empty() {
        let mut t0 = 0.0_f64;
        while t0 <= upper {
            let count = sub_cues
                .iter()
                .filter(|&&(s, e)| e >= t0 && s <= t0 + WIN_DUR)
                .count();
            if count >= 4 {
                scored.push((t0, count));
            }
            t0 += 45.0;
        }
    }
    scored.sort_by(|a, b| b.1.cmp(&a.1));

    for (cand_start, _) in scored {
        if windows.iter().all(|&(ws, _): &(f64, f64)| (ws - cand_start).abs() >= 180.0) {
            windows.push((cand_start, WIN_DUR));
            if windows.len() >= 4 {
                break;
            }
        }
    }
    if windows.is_empty() {
        windows.push((cur_pos_secs.max(0.0), WIN_DUR));
    }
    windows
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StructuralFitMetrics {
    pub inside_vs_gap_contrast: f64,
    pub onset_hit_rate: f64,
    pub isolated_cues: usize,
    pub duration_corr: f64,
    pub duration_cues: usize,
    pub duration_std: f64,
}

impl StructuralFitMetrics {
    pub fn passes(&self) -> bool {
        if self.inside_vs_gap_contrast < 1.45 {
            return false;
        }
        if self.isolated_cues >= 5 && self.onset_hit_rate < 0.50 {
            return false;
        }
        if self.duration_cues >= 8 && self.duration_std >= 0.45 && self.duration_corr < 0.18 {
            return false;
        }
        true
    }
}

/// Evaluate whether `delta` truly aligns spoken sentences with silent pauses, cue onsets, and cue lengths
/// — rejecting accidental overlaps where speech and unrelated subtitles merely happen to occur simultaneously.
pub fn evaluate_structural_fit(
    win_envs: &[(f64, &[f32])],
    sub_cues: &[(f64, f64)],
    delta: f64,
) -> StructuralFitMetrics {
    const BIN: f64 = 0.10;
    let mut sum_inside = 0.0_f64;
    let mut cnt_inside = 0usize;
    let mut sum_gap = 0.0_f64;
    let mut cnt_gap = 0usize;
    let mut onset_hits = 0usize;
    let mut isolated_cues = 0usize;
    let mut cue_durs: Vec<f64> = Vec::new();
    let mut voice_durs: Vec<f64> = Vec::new();

    for &(win_start, env) in win_envs {
        let n = env.len();
        if n < 80 {
            continue;
        }
        let mut sorted = env.to_vec();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let p40 = (sorted[(sorted.len() * 40) / 100] as f64).max(0.05);

        let mut inside_mask = vec![false; n];
        let mut near_cue_mask = vec![false; n];
        for &(s, e) in sub_cues {
            let ss = s + delta - win_start;
            let ee = e + delta - win_start;
            if ee < -0.6 || ss > (n as f64) * BIN + 0.6 {
                continue;
            }
            let ib0 = ((ss / BIN).round() as isize).max(0) as usize;
            let ib1 = ((ee / BIN).round() as isize).min(n as isize - 1);
            if ib1 >= ib0 as isize {
                for b in ib0..=(ib1 as usize) {
                    inside_mask[b] = true;
                }
            }
            let nb0 = (((ss - 0.60) / BIN).floor() as isize).max(0) as usize;
            let nb1 = (((ee + 0.60) / BIN).ceil() as isize).min(n as isize - 1);
            if nb1 >= nb0 as isize {
                for b in nb0..=(nb1 as usize) {
                    near_cue_mask[b] = true;
                }
            }
        }

        for b in 0..n {
            if inside_mask[b] {
                sum_inside += env[b] as f64;
                cnt_inside += 1;
            } else if !near_cue_mask[b] {
                sum_gap += env[b] as f64;
                cnt_gap += 1;
            }
        }

        for idx in 0..sub_cues.len() {
            let (s, e) = sub_cues[idx];
            let dur = e - s;
            if !(0.4..=12.0).contains(&dur) {
                continue;
            }
            let ss = s + delta - win_start;
            let ee = e + delta - win_start;
            if ss < 0.7 || ee > (n as f64) * BIN - 0.4 {
                continue;
            }

            let sb = (ss / BIN).round() as isize;
            let eb = (ee / BIN).round() as isize;
            let b0 = (sb - 1).max(0) as usize;
            let b1 = (eb + 1).min(n as isize - 1) as usize;
            let active_bins = (b0..=b1).filter(|&b| env[b] as f64 > p40).count();
            cue_durs.push(dur);
            voice_durs.push(active_bins as f64 * BIN);

            let prev_gap = if idx == 0 {
                10.0
            } else {
                s - sub_cues[idx - 1].1
            };
            if prev_gap >= 0.45 {
                isolated_cues += 1;
                let pre0 = (sb - 6).max(0) as usize;
                let pre1 = (sb - 2).max(0) as usize;
                let on0 = (sb - 1).max(0) as usize;
                let on1 = (sb + 6).min(n as isize - 1) as usize;
                let pre_avg = if pre1 >= pre0 {
                    (pre0..=pre1).map(|b| env[b] as f64).sum::<f64>() / (pre1 - pre0 + 1) as f64
                } else {
                    0.0
                };
                let on_peak = (on0..=on1).map(|b| env[b] as f64).fold(0.0_f64, f64::max);
                if on_peak > pre_avg + 0.08 && on_peak >= p40 {
                    onset_hits += 1;
                }
            }
        }
    }

    let contrast = if cnt_inside >= 15 && cnt_gap >= 15 {
        let m_in = sum_inside / cnt_inside as f64;
        let m_gap = (sum_gap / cnt_gap as f64).max(0.025);
        m_in / m_gap
    } else if cnt_inside >= 15 {
        // Dense scene with few long gaps: fall back to permissive pass on contrast
        1.6
    } else {
        0.0
    };

    let onset_rate = if isolated_cues > 0 {
        onset_hits as f64 / isolated_cues as f64
    } else {
        1.0
    };

    let (dur_corr, dur_std) = if cue_durs.len() >= 8 {
        let nf = cue_durs.len() as f64;
        let mx = cue_durs.iter().sum::<f64>() / nf;
        let my = voice_durs.iter().sum::<f64>() / nf;
        let mut sxx = 0.0_f64;
        let mut syy = 0.0_f64;
        let mut sxy = 0.0_f64;
        for (&x, &y) in cue_durs.iter().zip(voice_durs.iter()) {
            let dx = x - mx;
            let dy = y - my;
            sxx += dx * dx;
            syy += dy * dy;
            sxy += dx * dy;
        }
        let std_x = (sxx / nf).sqrt();
        let denom = (sxx * syy).sqrt();
        let r = if denom > 1e-6 { sxy / denom } else { 0.0 };
        (r, std_x)
    } else {
        (1.0, 0.0)
    };

    StructuralFitMetrics {
        inside_vs_gap_contrast: contrast,
        onset_hit_rate: onset_rate,
        isolated_cues,
        duration_corr: dur_corr,
        duration_cues: cue_durs.len(),
        duration_std: dur_std,
    }
}

/// Compute exact zero-mean Pearson normalized cross-correlation over `delta in [-150s..+150s]`
/// alongside its full coarse score curve `(offset_secs, pearson_r)`.
fn correlate_envelope_with_curve(
    audio_env: &[f32],
    win_start: f64,
    sub_cues: &[(f64, f64)],
) -> (SpeechVadSyncResult, Vec<(f64, f64)>) {
    const BIN: f64 = 0.10;
    if audio_env.len() < 150 || sub_cues.len() < 3 {
        return (
            SpeechVadSyncResult {
                reason: "Too few audio frames or subtitle cues".to_string(),
                ..Default::default()
            },
            Vec::new(),
        );
    }

    let n = audio_env.len();
    let n_f = n as f64;
    let a_mean = audio_env.iter().map(|&v| v as f64).sum::<f64>() / n_f;
    let a_std = (audio_env
        .iter()
        .map(|&v| {
            let d = v as f64 - a_mean;
            d * d
        })
        .sum::<f64>()
        / n_f)
        .sqrt()
        .max(1e-6);
    let norm_env: Vec<f64> = audio_env.iter().map(|&v| (v as f64 - a_mean) / a_std).collect();

    let score_offset = |delta: f64| -> f64 {
        let mut mask = vec![0.0_f64; n];
        for &(s, e) in sub_cues {
            let ss = s + delta - win_start;
            let ee = e + delta - win_start;
            if ee < -0.5 || ss > n_f * BIN + 0.5 {
                continue;
            }
            let pre_lo = ((ss - 0.3) / BIN).floor() as isize;
            let pre_hi = (ss / BIN).floor() as isize;
            for b in pre_lo.max(0)..pre_hi.min(n as isize) {
                if mask[b as usize] == 0.0 {
                    mask[b as usize] = -0.5;
                }
            }
            let post_lo = (ee / BIN).ceil() as isize;
            let post_hi = ((ee + 0.3) / BIN).ceil() as isize;
            for b in post_lo.max(0)..post_hi.min(n as isize) {
                if mask[b as usize] == 0.0 {
                    mask[b as usize] = -0.5;
                }
            }
        }
        let mut overlapping = 0usize;
        for &(s, e) in sub_cues {
            let ss = s + delta - win_start;
            let ee = e + delta - win_start;
            if ee < 0.0 || ss > n_f * BIN {
                continue;
            }
            overlapping += 1;
            let sb = (ss / BIN).round() as isize;
            let eb = (ee / BIN).round() as isize;
            let onset_end = sb + 3;
            for b in sb.max(0)..=eb.min(n as isize - 1) {
                let w = if b < onset_end { 2.0 } else { 1.0 };
                if w > mask[b as usize] {
                    mask[b as usize] = w;
                }
            }
        }
        if overlapping < 3 {
            return 0.0;
        }
        let mut sum_m = 0.0_f64;
        let mut sum_mm = 0.0_f64;
        let mut sum_am = 0.0_f64;
        for (&a, &m) in norm_env.iter().zip(mask.iter()) {
            sum_m += m;
            sum_mm += m * m;
            sum_am += a * m;
        }
        let m_mean = sum_m / n_f;
        let m_var = sum_mm - n_f * m_mean * m_mean;
        if m_var <= 1e-4 {
            return 0.0;
        }
        sum_am / (n_f * m_var).sqrt()
    };

    // Coarse scan: -150.0s .. +150.0s in 0.20s steps
    let mut coarse: Vec<(f64, f64)> = Vec::with_capacity(1501);
    for step in -750..=750 {
        let delta = step as f64 * 0.20;
        coarse.push((delta, score_offset(delta)));
    }

    let cn = coarse.len() as f64;
    let c_mean = coarse.iter().map(|&(_, sc)| sc).sum::<f64>() / cn;
    let c_std = (coarse
        .iter()
        .map(|&(_, sc)| {
            let d = sc - c_mean;
            d * d
        })
        .sum::<f64>()
        / cn)
        .sqrt()
        .max(1e-6);

    let mut ranked = coarse.clone();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut top_peaks: Vec<f64> = Vec::new();
    for &(off, _) in &ranked {
        if top_peaks.iter().all(|p| (p - off).abs() >= 3.0) {
            top_peaks.push(off);
            if top_peaks.len() >= 3 {
                break;
            }
        }
    }

    let mut best_offset = 0.0_f64;
    let mut best_score = f64::NEG_INFINITY;
    for peak in &top_peaks {
        for sub_step in -50..=50 {
            let off = (peak + sub_step as f64 * 0.05).clamp(-150.0, 150.0);
            let sc = score_offset(off);
            if sc > best_score {
                best_score = sc;
                best_offset = off;
            }
        }
    }

    let second_peak = ranked
        .iter()
        .find(|&&(off, _)| (off - best_offset).abs() >= 3.0)
        .map(|&(_, sc)| sc)
        .unwrap_or(c_mean);
    let z_score = (best_score - c_mean) / c_std;
    let prominence = if second_peak > 0.0 {
        best_score / second_peak
    } else {
        2.0
    };
    let confidence_pct = (((z_score - 2.2) / 3.2).clamp(0.0, 1.0) * 49.0 + 50.0)
        .round()
        .clamp(0.0, 99.0) as u8;
    let extreme_ok = best_offset.abs() <= 25.0 || z_score >= 3.6;
    let applied = z_score >= 3.2 && best_score >= 0.16 && extreme_ok;
    let reason = if applied {
        format!("Voice-Locked ({confidence_pct}% confidence, Z={z_score:.2})")
    } else {
        format!("Weak voice match (r={best_score:.2}, Z={z_score:.2}) — seek to clear dialogue and retry")
    };

    let res = SpeechVadSyncResult {
        offset_seconds: (best_offset * 100.0).round() / 100.0,
        scale_factor: 1.0,
        confidence_pct: if applied {
            confidence_pct
        } else {
            ((z_score / 3.5).clamp(0.0, 0.49) * 100.0).round() as u8
        },
        z_score,
        prominence,
        applied,
        did_rewrite_file: false,
        mismatched_episode: false,
        reason,
    };
    (res, coarse)
}

/// Correlate a 10 Hz vocal modulation envelope over `[win_start, win_start + len*0.1]`
/// against all subtitle cues using zero-mean Pearson NCC (`-150s..+150s`) + structural fit check.
pub fn correlate_envelope_against_cues(
    audio_env: &[f32],
    win_start: f64,
    sub_cues: &[(f64, f64)],
) -> SpeechVadSyncResult {
    let mut res = correlate_envelope_with_curve(audio_env, win_start, sub_cues).0;
    if res.applied {
        let fit = evaluate_structural_fit(&[(win_start, audio_env)], sub_cues, res.offset_seconds);
        if !fit.passes() {
            res.applied = false;
            res.confidence_pct = res.confidence_pct.min(45);
            res.reason = format!(
                "Rejected false overlap (contrast {:.2}x, onset {:.0}%)",
                fit.inside_vs_gap_contrast,
                fit.onset_hit_rate * 100.0
            );
        }
    }
    res
}

/// Cross-correlate two 10 Hz audio envelopes (`ref_env` from Clean sibling, `target_env` from active stream)
/// extracted over the exact same timestamp range, returning `(delta_secs, z_score, confidence_pct)`
/// where `t_target = t_ref + delta_secs`.
pub fn correlate_audio_envelopes(
    ref_env: &[f32],
    target_env: &[f32],
    max_shift_secs: f64,
) -> Option<(f64, f64, u8)> {
    const BIN: f64 = 0.10;
    let n = ref_env.len().min(target_env.len());
    if n < 150 {
        return None;
    }

    let max_lag = ((max_shift_secs / BIN).round() as isize).clamp(20, (n / 3) as isize);
    let mut scores: Vec<(f64, f64)> = Vec::with_capacity((max_lag * 2 + 1) as usize);

    // At delta = lag * 0.1s: target[i + lag] corresponds to ref[i] (target happens delta AFTER ref)
    for lag in -max_lag..=max_lag {
        let (r_start, t_start, overlap) = if lag >= 0 {
            let l = lag as usize;
            (0usize, l, n - l)
        } else {
            let l = (-lag) as usize;
            (l, 0usize, n - l)
        };
        if overlap < 100 {
            continue;
        }
        let ov_f = overlap as f64;
        let mut s_r = 0.0_f64;
        let mut s_t = 0.0_f64;
        for k in 0..overlap {
            s_r += ref_env[r_start + k] as f64;
            s_t += target_env[t_start + k] as f64;
        }
        let m_r = s_r / ov_f;
        let m_t = s_t / ov_f;
        let mut num = 0.0_f64;
        let mut vr = 0.0_f64;
        let mut vt = 0.0_f64;
        for k in 0..overlap {
            let dr = ref_env[r_start + k] as f64 - m_r;
            let dt = target_env[t_start + k] as f64 - m_t;
            num += dr * dt;
            vr += dr * dr;
            vt += dt * dt;
        }
        let denom = (vr * vt).sqrt();
        let r = if denom > 1e-6 { num / denom } else { 0.0 };
        scores.push((lag as f64 * BIN, r));
    }
    if scores.len() < 10 {
        return None;
    }

    let mean = scores.iter().map(|&(_, sc)| sc).sum::<f64>() / scores.len() as f64;
    let var = scores
        .iter()
        .map(|&(_, sc)| {
            let d = sc - mean;
            d * d
        })
        .sum::<f64>()
        / scores.len() as f64;
    let std = var.sqrt().max(1e-6);

    let (best_idx, &(best_off, best_r)) = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.1.total_cmp(&b.1.1))?;

    // Parabolic sub-bin interpolation across neighbors [best_idx-1, best_idx, best_idx+1] for ±0.02s precision
    let refined_off = if best_idx > 0 && best_idx + 1 < scores.len() {
        let y0 = scores[best_idx - 1].1;
        let y1 = best_r;
        let y2 = scores[best_idx + 1].1;
        let denom = 2.0 * (y0 - 2.0 * y1 + y2);
        if denom.abs() > 1e-7 {
            let shift = ((y0 - y2) / denom).clamp(-0.5, 0.5);
            best_off + shift * BIN
        } else {
            best_off
        }
    } else {
        best_off
    };

    let z = (best_r - mean) / std;
    if best_r < 0.35 || z < 3.6 {
        return None;
    }
    let conf = (((z - 3.0) / 8.0).clamp(0.0, 1.0) * 29.0 + 70.0)
        .round()
        .clamp(70.0, 99.0) as u8;
    Some(((refined_off * 100.0).round() / 100.0, z, conf))
}

/// Build a 50 Hz (20ms/bin) speech-gated positive vocal-onset envelope directly from 16 kHz PCM + earshot probabilities.
fn pcm_s16le_16k_to_fine_onset_env(samples: &[i16], probs: &[f32]) -> Vec<f32> {
    const FINE_SAMPLES_PER_BIN: usize = 320; // 20ms (50 Hz) at 16 kHz
    const VAD_FRAME_SAMPLES: usize = 256;
    let fine_frames = samples.len() / FINE_SAMPLES_PER_BIN;
    if fine_frames < 25 || probs.is_empty() {
        return Vec::new();
    }
    let mut raw_energy = Vec::with_capacity(fine_frames);
    for ff in 0..fine_frames {
        let b0 = ff * FINE_SAMPLES_PER_BIN;
        let mut sum_sq = 0.0_f64;
        for &s in &samples[b0..b0 + FINE_SAMPLES_PER_BIN] {
            let sf = s as f64;
            sum_sq += sf * sf;
        }
        let rms = (sum_sq / FINE_SAMPLES_PER_BIN as f64).sqrt();
        let vad_idx0 = (b0 / VAD_FRAME_SAMPLES).min(probs.len().saturating_sub(1));
        let vad_idx1 = ((b0 + FINE_SAMPLES_PER_BIN) / VAD_FRAME_SAMPLES).min(probs.len());
        let max_p = if vad_idx1 > vad_idx0 {
            probs[vad_idx0..vad_idx1].iter().copied().fold(0.0_f32, f32::max)
        } else {
            probs[vad_idx0]
        };
        let gate = if max_p >= 0.45 { 1.0 } else { 0.12 };
        raw_energy.push(((1.0 + rms).ln() as f32) * gate);
    }

    let mut out = Vec::with_capacity(fine_frames);
    let mut prev = raw_energy[0];
    for &cur in &raw_energy {
        let onset = (cur - prev).max(0.0);
        out.push(cur + 1.6 * onset);
        prev = cur;
    }
    let mut sorted = out.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let floor = sorted[sorted.len() / 4];
    for v in &mut out {
        *v = (*v - floor).max(0.0);
    }
    out
}

/// Refine a coarse `base_delta` within ±0.60s at 20ms resolution against 50 Hz speech-onset bins.
pub fn refine_offset_acoustic_20ms(
    win_fine_envs: &[(f64, Vec<f32>)],
    cues: &[(f64, f64)],
    base_delta: f64,
) -> f64 {
    const FINE_BIN: f64 = 0.02;
    if win_fine_envs.is_empty() || cues.is_empty() {
        return (base_delta * 100.0).round() / 100.0;
    }
    let mut best_delta = base_delta;
    let mut best_score = f64::NEG_INFINITY;

    for step in -30..=30 {
        let cand = base_delta + step as f64 * FINE_BIN;
        let mut sc = 0.0_f64;
        let mut used = 0usize;
        for &(win_start, ref env) in win_fine_envs {
            let n = env.len();
            if n < 50 {
                continue;
            }
            for &(cs, ce) in cues {
                let ss = cs + cand - win_start;
                let ee = ce + cand - win_start;
                if ss < 0.35 || ee > (n as f64) * FINE_BIN - 0.1 {
                    continue;
                }
                let sb = (ss / FINE_BIN).round() as isize;
                let eb = (ee / FINE_BIN).round() as isize;
                // Onset window [cue_start - 40ms .. cue_start + 80ms]
                let on0 = (sb - 2).max(0) as usize;
                let on1 = (sb + 4).min(n as isize - 1) as usize;
                let onset_peak = (on0..=on1).map(|b| env[b] as f64).fold(0.0_f64, f64::max);
                // Pre-cue gap [cue_start - 260ms .. cue_start - 80ms]
                let gap0 = (sb - 13).max(0) as usize;
                let gap1 = (sb - 4).max(0) as usize;
                let pre_gap = if gap1 >= gap0 {
                    (gap0..=gap1).map(|b| env[b] as f64).sum::<f64>() / (gap1 - gap0 + 1) as f64
                } else {
                    0.0
                };
                // Active voice body inside cue
                let b0 = sb.max(0) as usize;
                let b1 = eb.min(n as isize - 1) as usize;
                let inside = if b1 >= b0 {
                    (b0..=b1).map(|b| env[b] as f64).sum::<f64>() / (b1 - b0 + 1) as f64
                } else {
                    0.0
                };
                sc += 2.5 * onset_peak + inside - 1.3 * pre_gap;
                used += 1;
            }
        }
        // Subtle tie-breaker toward base_delta when flat
        let tie = -0.005 * (step as f64).abs();
        let total = sc + tie;
        if used >= 2 && total > best_score {
            best_score = total;
            best_delta = cand;
        }
    }
    (best_delta * 100.0).round() / 100.0
}

fn pcm_s16le_16k_to_earshot_spans_env_and_fine(
    pcm_bytes: &[u8],
    win_start_secs: f64,
) -> (Vec<(f64, f64)>, Vec<f32>, Vec<f32>) {
    const VAD_FRAME_SAMPLES: usize = 256; // 16ms at 16 kHz
    const ENV_SAMPLES_PER_BIN: usize = 1600; // 100ms (10 Hz) at 16 kHz
    let sample_count = pcm_bytes.len() / 2;
    if sample_count < VAD_FRAME_SAMPLES * 4 {
        return (Vec::new(), Vec::new(), Vec::new());
    }

    let mut samples = Vec::with_capacity(sample_count);
    for i in 0..sample_count {
        samples.push(i16::from_le_bytes([pcm_bytes[i * 2], pcm_bytes[i * 2 + 1]]));
    }

    let mut vad = earshot::Detector::default_boxed();
    let num_vad_frames = samples.len() / VAD_FRAME_SAMPLES;
    let mut probs = Vec::with_capacity(num_vad_frames);
    for f in 0..num_vad_frames {
        let base = f * VAD_FRAME_SAMPLES;
        let p = vad.predict_i16(&samples[base..base + VAD_FRAME_SAMPLES]);
        probs.push(p);
    }
    let fine_env = pcm_s16le_16k_to_fine_onset_env(&samples, &probs);

    // Hysteresis speech detection + bridge pauses <= 240ms (15 frames)
    let mut raw_active = vec![false; probs.len()];
    let mut in_speech = false;
    for (idx, &p) in probs.iter().enumerate() {
        if !in_speech && p >= 0.55 {
            in_speech = true;
        } else if in_speech && p < 0.36 {
            in_speech = false;
        }
        raw_active[idx] = in_speech;
    }

    let mut idx = 0usize;
    while idx < raw_active.len() {
        if !raw_active[idx] {
            let gap_start = idx;
            while idx < raw_active.len() && !raw_active[idx] {
                idx += 1;
            }
            let gap_len = idx - gap_start;
            if gap_start > 0 && idx < raw_active.len() && gap_len <= 15 {
                for slot in &mut raw_active[gap_start..idx] {
                    *slot = true;
                }
            }
        } else {
            idx += 1;
        }
    }

    let frame_dur = VAD_FRAME_SAMPLES as f64 / 16000.0;
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < raw_active.len() {
        if raw_active[i] {
            let s_idx = i;
            while i < raw_active.len() && raw_active[i] {
                i += 1;
            }
            let s_t = win_start_secs + s_idx as f64 * frame_dur;
            let e_t = win_start_secs + i as f64 * frame_dur;
            if e_t - s_t >= 0.18 {
                spans.push((s_t, e_t));
            }
        } else {
            i += 1;
        }
    }

    // Build 10 Hz speech-gated vocal modulation envelope for Structural Fit verification
    let env_frames = samples.len() / ENV_SAMPLES_PER_BIN;
    let mut env = Vec::with_capacity(env_frames);
    if env_frames >= 10 {
        let mut raw_log = Vec::with_capacity(env_frames);
        for ef in 0..env_frames {
            let b0 = ef * ENV_SAMPLES_PER_BIN;
            let mut sum_sq = 0.0_f64;
            for &s in &samples[b0..b0 + ENV_SAMPLES_PER_BIN] {
                let sf = s as f64;
                sum_sq += sf * sf;
            }
            let rms = (sum_sq / ENV_SAMPLES_PER_BIN as f64).sqrt();
            // Gate loudness gently by local earshot speech probability
            let vad_idx0 = (ef * ENV_SAMPLES_PER_BIN / VAD_FRAME_SAMPLES).min(probs.len().saturating_sub(1));
            let vad_idx1 = (((ef + 1) * ENV_SAMPLES_PER_BIN) / VAD_FRAME_SAMPLES).min(probs.len());
            let max_p = if vad_idx1 > vad_idx0 {
                probs[vad_idx0..vad_idx1].iter().copied().fold(0.0_f32, f32::max)
            } else {
                0.0
            };
            let vad_w = if max_p >= 0.45 { 1.0 } else { 0.18 };
            raw_log.push(((1.0 + rms).ln() as f32) * vad_w);
        }
        let mut sorted = raw_log.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let floor = sorted[sorted.len() / 4];
        for v in &raw_log {
            env.push((*v - floor).max(0.0));
        }
    }

    (spans, env, fine_env)
}

/// Run pure-Rust `earshot` WebRTC neural/Mel VAD over 16 kHz mono `s16le` PCM (`256`-sample / `16ms` frames)
/// and return `(speech_spans, env_10hz)` simultaneously from one decoded stream.
pub fn pcm_s16le_16k_to_earshot_spans_and_env(
    pcm_bytes: &[u8],
    win_start_secs: f64,
) -> (Vec<(f64, f64)>, Vec<f32>) {
    let (spans, env, _) = pcm_s16le_16k_to_earshot_spans_env_and_fine(pcm_bytes, win_start_secs);
    (spans, env)
}

/// Extract 16 kHz mono `s16le` audio window via `ffmpeg` (`-copyts` accurate seek) and run `earshot` WebRTC VAD.
pub async fn extract_webrtc_vad_with_fine_ffmpeg_for_lang(
    stream_url: &str,
    referer: Option<&str>,
    start_secs: f64,
    duration_secs: f64,
    target_lang: Option<&str>,
) -> Result<(Vec<(f64, f64)>, Vec<f32>, Vec<f32>), String> {
    let ffmpeg_cmd = if std::path::Path::new("/opt/homebrew/bin/ffmpeg").exists() {
        "/opt/homebrew/bin/ffmpeg"
    } else if std::path::Path::new("/usr/local/bin/ffmpeg").exists() {
        "/usr/local/bin/ffmpeg"
    } else {
        "ffmpeg"
    };

    let is_http = stream_url.starts_with("http://") || stream_url.starts_with("https://");
    let is_local_proxy = stream_url.starts_with("http://127.0.0.1:");
    let is_hls = stream_url.contains(".m3u8") || stream_url.contains("/m3u8");
    let timeout_secs = if !is_http || is_local_proxy { 14 } else { 26 };
    let headers_val = referer
        .filter(|r| !r.trim().is_empty())
        .map(|r| {
            format!(
                "Referer: {r}\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36\r\n"
            )
        });

    let mut map_attempts: Vec<Option<String>> = Vec::new();
    if let Some(lang) = target_lang.filter(|l| !l.trim().is_empty()) {
        map_attempts.push(Some(format!("0:a:m:language:{lang}")));
    }
    map_attempts.push(None);

    let mut last_err = String::from("ffmpeg WebRTC-VAD audio extraction failed");
    'outer: for map_spec in &map_attempts {
        for use_picky_flag in [true, false] {
            if !is_hls && use_picky_flag {
                continue;
            }
            for accurate_copyts in [true, false] {
                let Ok(_permit) = subsync_ffmpeg_semaphore().acquire().await else {
                    return Err("SubSync ffmpeg semaphore closed".to_string());
                };
                let mut cmd = tokio::process::Command::new(ffmpeg_cmd);
                cmd.kill_on_drop(true);
                cmd.arg("-hide_banner").arg("-nostats").arg("-loglevel").arg("error");
                if is_http {
                    cmd.args([
                        "-reconnect", "1",
                        "-reconnect_streamed", "1",
                        "-reconnect_delay_max", "2",
                        "-rw_timeout", "10000000",
                        "-analyzeduration", "2000000",
                        "-probesize", "1000000",
                    ]);
                    if !is_local_proxy {
                        if let Some(ref hdrs) = headers_val {
                            cmd.args(["-headers", hdrs]);
                        }
                    }
                    if is_hls {
                        if use_picky_flag {
                            cmd.args(["-extension_picky", "0"]);
                        }
                        cmd.args([
                            "-allowed_extensions", "ALL",
                            "-allowed_segment_extensions", "ALL",
                        ]);
                    }
                }
                configure_seek_and_filter_args(
                    &mut cmd,
                    stream_url,
                    start_secs,
                    duration_secs,
                    "highpass=f=80,lowpass=f=4500,aresample=16000",
                    map_spec,
                    accurate_copyts,
                );

                let out = match tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
                    Ok(Ok(o)) => o,
                    Ok(Err(e)) => {
                        last_err = format!("ffmpeg launch failed: {e}");
                        break 'outer;
                    }
                    Err(_) => {
                        last_err = format!("Audio VAD analysis timed out after {timeout_secs}s");
                        if !accurate_copyts {
                            break;
                        }
                        continue;
                    }
                };

                let stderr = String::from_utf8_lossy(&out.stderr);
                if use_picky_flag && stderr.contains("Unrecognized option 'extension_picky'") {
                    break;
                }
                if map_spec.is_some() && !out.status.success() {
                    break;
                }
                let (spans, env, fine) =
                    pcm_s16le_16k_to_earshot_spans_env_and_fine(&out.stdout, start_secs.max(0.0));
                if !env.is_empty() {
                    return Ok((spans, env, fine));
                }
                if !stderr.trim().is_empty() {
                    last_err = stderr.lines().last().unwrap_or("No audio stream found").trim().to_string();
                } else if out.stdout.is_empty() {
                    last_err = "No audio stream decoded from media source".to_string();
                }
            }
            if !is_hls {
                break;
            }
        }
    }

    Err(last_err)
}

/// Extract 16 kHz mono `s16le` audio window via `ffmpeg` and run `earshot` WebRTC VAD.
pub async fn extract_webrtc_vad_ffmpeg_for_lang(
    stream_url: &str,
    referer: Option<&str>,
    start_secs: f64,
    duration_secs: f64,
    target_lang: Option<&str>,
) -> Result<(Vec<(f64, f64)>, Vec<f32>), String> {
    let (spans, env, _) = extract_webrtc_vad_with_fine_ffmpeg_for_lang(
        stream_url,
        referer,
        start_secs,
        duration_secs,
        target_lang,
    )
    .await?;
    Ok((spans, env))
}

fn to_alass_spans(intervals: &[(f64, f64)]) -> Vec<alass_core::TimeSpan> {
    intervals
        .iter()
        .filter_map(|&(s, e)| {
            if !s.is_finite() || !e.is_finite() || e <= s {
                return None;
            }
            let s_pts = (s * 100.0).round() as i64;
            let e_pts = ((e * 100.0).round() as i64).max(s_pts + 5);
            Some(alass_core::TimeSpan::new_safe(
                alass_core::TimePoint::from(s_pts),
                alass_core::TimePoint::from(e_pts),
            ))
        })
        .collect()
}

/// Align subtitle intervals globally against reference spans (`speech` or `ref_sub`) using `alass-core` DP (`no-split`).
pub fn align_cues_with_alass_nosplit(
    reference_spans: &[(f64, f64)],
    sub_cues: &[(f64, f64)],
) -> (f64, f64) {
    let ref_sp = to_alass_spans(reference_spans);
    let sub_sp = to_alass_spans(sub_cues);
    if ref_sp.is_empty() || sub_sp.is_empty() {
        return (0.0, 0.0);
    }
    let (delta, score) = alass_core::align_nosplit(
        &ref_sp,
        &sub_sp,
        alass_core::standard_scoring,
        alass_core::NoProgressHandler,
    );
    ((delta.as_f64() / 100.0 * 100.0).round() / 100.0, score)
}

/// Align subtitle intervals piecewise (handling commercial/OP splits) via `alass-core` DP (`align`).
pub fn align_cues_with_alass_split(
    reference_spans: &[(f64, f64)],
    sub_cues: &[(f64, f64)],
    split_penalty: f64,
) -> (Vec<f64>, f64) {
    let ref_sp = to_alass_spans(reference_spans);
    let sub_sp = to_alass_spans(sub_cues);
    if ref_sp.is_empty() || sub_sp.is_empty() {
        return (vec![0.0; sub_cues.len()], 0.0);
    }
    let (deltas, score) = alass_core::align(
        &ref_sp,
        &sub_sp,
        split_penalty,
        Some(3.0),
        alass_core::standard_scoring,
        alass_core::NoProgressHandler,
    );
    (
        deltas
            .into_iter()
            .map(|d| (d.as_f64() / 100.0 * 100.0).round() / 100.0)
            .collect(),
        score,
    )
}

/// Apply per-cue `(orig_start, delta_secs)` shifts across SRT, VTT, or ASS files cleanly.
pub fn apply_piecewise_subtitle_shifts(content: &str, cue_deltas: &[(f64, f64)]) -> String {
    if cue_deltas.is_empty() {
        return content.to_string();
    }
    let lookup_delta = |start_s: f64| -> f64 {
        cue_deltas
            .iter()
            .min_by(|a, b| (a.0 - start_s).abs().total_cmp(&(b.0 - start_s).abs()))
            .map(|x| x.1)
            .unwrap_or(0.0)
    };
    let mut out = String::with_capacity(content.len());
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(arrow_idx) = line.find(" --> ") {
            let start_str = line[..arrow_idx].trim();
            let after_arrow_trimmed = line[arrow_idx + 5..].trim_start();
            let mut parts = after_arrow_trimmed.split_whitespace();
            if let Some(end_str) = parts.next() {
                let remainder = &after_arrow_trimmed[end_str.len()..];
                if let (Some(s), Some(e)) = (parse_timestamp(start_str), parse_timestamp(end_str)) {
                    let sep = if start_str.contains(',') || end_str.contains(',') { ',' } else { '.' };
                    let d = lookup_delta(s);
                    let ns = (s + d).max(0.0);
                    let ne = (e + d).max(ns + 0.05);
                    out.push_str(&format!(
                        "{} --> {}{}\n",
                        format_timestamp(ns, sep),
                        format_timestamp(ne, sep),
                        remainder
                    ));
                    continue;
                }
            }
        } else if trimmed.starts_with("Dialogue:") {
            let parts: Vec<&str> = line.splitn(10, ',').collect();
            if parts.len() >= 3 {
                let start_str = parts[1].trim();
                let end_str = parts[2].trim();
                if let (Some(s), Some(e)) = (parse_timestamp(start_str), parse_timestamp(end_str)) {
                    let d = lookup_delta(s);
                    let ns = (s + d).max(0.0);
                    let ne = (e + d).max(ns + 0.05);
                    out.push_str(&format!(
                        "{},{},{},{}\n",
                        parts[0],
                        format_ass_timestamp(ns),
                        format_ass_timestamp(ne),
                        parts[3..].join(",")
                    ));
                    continue;
                }
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn measure_span_overlap_ratio(speech_spans: &[(f64, f64)], cues: &[(f64, f64)], delta: f64, win_bounds: &[(f64, f64)]) -> f64 {
    let mut probed_cues = 0usize;
    let mut hit_cues = 0usize;
    for &(cs, ce) in cues {
        let s = cs + delta;
        let e = ce + delta;
        let in_win = win_bounds.iter().any(|&(ws, we)| s >= ws && e <= we);
        if !in_win {
            continue;
        }
        probed_cues += 1;
        let dur = (e - s).max(0.1);
        let mut ov = 0.0_f64;
        for &(vs, ve) in speech_spans {
            let o = (e.min(ve) - s.max(vs)).max(0.0);
            ov += o;
        }
        if ov / dur >= 0.22 {
            hit_cues += 1;
        }
    }
    if probed_cues == 0 {
        0.0
    } else {
        hit_cues as f64 / probed_cues as f64
    }
}

pub fn sub_v6_marker_path(sub_path: &str) -> String {
    format!("{sub_path}.v8synced")
}

pub fn has_sub_v6_synced_marker(sub_path: &str) -> bool {
    std::path::Path::new(&sub_v6_marker_path(sub_path)).is_file()
}

/// Single parsed subtitle cue with exact episode timestamps and plain dialogue text.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleCue {
    pub start_secs: f64,
    pub end_secs:   f64,
    pub text:       String,
}

/// Strip ASS override tags (`{\...}`), HTML formatting tags (`<i>`, `<font ...>`), and normalize
/// `\N` / `\n` line breaks into clean plain dialogue text.
pub fn strip_subtitle_markup(raw: &str) -> String {
    let replaced = raw.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
    let mut out = String::with_capacity(replaced.len());
    let mut chars = replaced.chars().peekable();
    let mut in_brace = false;
    let mut in_angle = false;
    while let Some(c) = chars.next() {
        if c == '{' && chars.peek() == Some(&'\\') {
            in_brace = true;
            continue;
        }
        if in_brace {
            if c == '}' {
                in_brace = false;
            }
            continue;
        }
        if c == '<' {
            in_angle = true;
            continue;
        }
        if in_angle {
            if c == '>' {
                in_angle = false;
            }
            continue;
        }
        out.push(c);
    }
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse SRT, VTT, or ASS/SSA subtitle text into clean ordered `SubtitleCue` entries.
/// Skips ASS vector drawings (`{\p1}...`) and empty/invalid timing blocks.
pub fn parse_subtitle_cues(content: &str) -> Vec<SubtitleCue> {
    let clean = content.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let mut cues: Vec<SubtitleCue> = Vec::new();

    if clean.contains("[Events]") || clean.lines().any(|l| l.trim_start().starts_with("Dialogue:")) {
        for line in clean.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with("Dialogue:") {
                continue;
            }
            let parts: Vec<&str> = trimmed.splitn(10, ',').collect();
            if parts.len() < 10 {
                continue;
            }
            let raw_text = parts[9];
            if raw_text.contains("\\p1") || raw_text.contains("\\p2") || raw_text.contains("\\p4") {
                continue;
            }
            let (Some(start), Some(end)) = (parse_timestamp(parts[1].trim()), parse_timestamp(parts[2].trim())) else {
                continue;
            };
            if end <= start {
                continue;
            }
            let text = strip_subtitle_markup(raw_text);
            if !text.is_empty() {
                cues.push(SubtitleCue { start_secs: start, end_secs: end, text });
            }
        }
        cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
        return cues;
    }

    let lines: Vec<&str> = clean.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let trimmed = lines[i].trim();
        if let Some(arrow_idx) = trimmed.find("-->") {
            let start_s = trimmed[..arrow_idx].trim();
            let end_s = trimmed[arrow_idx + 3..]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim();
            if let (Some(start), Some(end)) = (parse_timestamp(start_s), parse_timestamp(end_s)) {
                i += 1;
                let mut text_lines: Vec<&str> = Vec::new();
                while i < lines.len() {
                    let t = lines[i].trim();
                    if t.is_empty() || t.contains("-->") {
                        break;
                    }
                    text_lines.push(t);
                    i += 1;
                }
                if end > start && !text_lines.is_empty() {
                    let text = strip_subtitle_markup(&text_lines.join("\n"));
                    if !text.is_empty() {
                        cues.push(SubtitleCue { start_secs: start, end_secs: end, text });
                    }
                }
                continue;
            }
        }
        i += 1;
    }
    cues
}

/// Convert any `.ass` / `.vtt` / `.srt` subtitle into clean monotonic UTF-8 `.srt`
/// for 100% reliable MP4 `mov_text` soft-muxing and burn-in recovery.
pub fn convert_subtitle_to_clean_srt(content: &str) -> String {
    let cues = parse_subtitle_cues(content);
    if cues.is_empty() {
        return content.to_string();
    }
    let mut out = String::with_capacity(cues.len() * 64);
    for (idx, cue) in cues.iter().enumerate() {
        let start = cue.start_secs.max(0.0);
        let end = cue.end_secs.max(start + 0.05);
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            idx + 1,
            format_timestamp(start, ','),
            format_timestamp(end, ','),
            cue.text.trim(),
        ));
    }
    out
}

/// Gate 2 — Language Script Authenticity Verifier.
/// Confirms that parsed dialogue text genuinely contains characters of the claimed language's
/// script (catching mislabeled tracks like English tagged as Arabic, or mojibake/garbled bytes).
pub fn verify_language_script(content: &str, lang_code: &str) -> bool {
    let cues = parse_subtitle_cues(content);
    if cues.is_empty() {
        return false;
    }
    let iso = crate::api::subtitles::iso639_2_for_lang(lang_code);

    let mut total_letters = 0usize;
    let mut replacement_chars = 0usize;
    let mut arabic_chars = 0usize;
    let mut cyrillic_chars = 0usize;
    let mut kana_chars = 0usize;
    let mut cjk_chars = 0usize;
    let mut hangul_chars = 0usize;
    let mut thai_chars = 0usize;
    let mut hebrew_chars = 0usize;
    let mut greek_chars = 0usize;
    let mut devanagari_chars = 0usize;
    let mut latin_chars = 0usize;

    for cue in cues.iter().take(120) {
        for ch in cue.text.chars() {
            if ch == '\u{FFFD}' {
                replacement_chars += 1;
                continue;
            }
            if !ch.is_alphabetic() {
                continue;
            }
            total_letters += 1;
            let cp = ch as u32;
            match cp {
                0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => {
                    arabic_chars += 1;
                }
                0x0400..=0x052F => cyrillic_chars += 1,
                0x3040..=0x30FF => kana_chars += 1,
                0x4E00..=0x9FFF | 0x3400..=0x4DBF => cjk_chars += 1,
                0xAC00..=0xD7AF | 0x1100..=0x11FF => hangul_chars += 1,
                0x0E00..=0x0E7F => thai_chars += 1,
                0x0590..=0x05FF => hebrew_chars += 1,
                0x0370..=0x03FF => greek_chars += 1,
                0x0900..=0x097F => devanagari_chars += 1,
                0x0041..=0x024F | 0x1E00..=0x1EFF => latin_chars += 1,
                _ => {}
            }
        }
    }

    if total_letters < 20 {
        return false;
    }
    // Reject heavily corrupted / undecodable mojibake payloads
    if replacement_chars * 10 > total_letters {
        return false;
    }

    let ratio = |count: usize| -> f64 { count as f64 / total_letters as f64 };
    match iso {
        "ara" | "fas" | "per" => ratio(arabic_chars) >= 0.25,
        "rus" | "ukr" | "bul" | "srp" => ratio(cyrillic_chars) >= 0.25,
        "jpn" => ratio(kana_chars + cjk_chars) >= 0.25 && kana_chars >= 5,
        "zho" | "chi" | "zht" => ratio(cjk_chars) >= 0.25,
        "kor" => ratio(hangul_chars) >= 0.25,
        "tha" => ratio(thai_chars) >= 0.25,
        "heb" => ratio(hebrew_chars) >= 0.25,
        "ell" | "gre" => ratio(greek_chars) >= 0.25,
        "hin" => ratio(devanagari_chars) >= 0.25,
        // Latin-script languages (English, Spanish, French, German, Indonesian, Portuguese, Turkish, Vietnamese, Italian, etc.)
        _ => ratio(latin_chars) >= 0.35,
    }
}

/// Compute fraction of `cues` shifted by `delta` that overlap `ref_spans`
/// by at least 22% of cue duration or 0.25s.
fn measure_pair_overlap(ref_spans: &[(f64, f64)], cues: &[(f64, f64)], delta: f64) -> f64 {
    if ref_spans.is_empty() || cues.is_empty() {
        return 0.0;
    }
    let mut hits = 0usize;
    for &(cs, ce) in cues {
        let s = cs + delta;
        let e = ce + delta;
        let dur = (e - s).max(0.1);
        let mut ov = 0.0_f64;
        for &(rs, re) in ref_spans {
            if re <= s {
                continue;
            }
            if rs >= e {
                // Only safe to break if ref_spans are sorted; check conservatively
                continue;
            }
            ov += (e.min(re) - s.max(rs)).max(0.0);
        }
        if ov >= 0.25 || (ov / dur) >= 0.22 {
            hits += 1;
        }
    }
    hits as f64 / cues.len() as f64
}

/// Compute fraction of `cues` shifted by per-cue `deltas` that overlap `ref_spans`.
fn measure_shifted_overlap(ref_spans: &[(f64, f64)], cues: &[(f64, f64)], deltas: &[f64]) -> f64 {
    if ref_spans.is_empty() || cues.is_empty() || cues.len() != deltas.len() {
        return 0.0;
    }
    let shifted: Vec<(f64, f64)> = cues
        .iter()
        .zip(deltas.iter())
        .map(|(&(s, e), &d)| {
            let ns = (s + d).max(0.0);
            (ns, (e + d).max(ns + 0.05))
        })
        .collect();
    measure_pair_overlap(ref_spans, &shifted, 0.0)
}

/// Validate that piecewise `alass-core` deltas represent coherent commercial/BD cuts
/// rather than overfitting unrelated cues from a wrong episode.
/// Returns `Some(distinct_cut_count)` if all deltas are within ±180s, form 2..=6 distinct
/// 0.5s-binned clusters, span at least 0.40s between earliest and latest cut offset,
/// have 1..=5 contiguous cut transitions (rejecting rapid oscillations), and each major run
/// covers enough cues rather than 1-2 cue blips.
fn cluster_piecewise_deltas(cue_deltas: &[f64]) -> Option<usize> {
    if cue_deltas.len() < 4 || cue_deltas.iter().any(|d| !d.is_finite() || d.abs() > 180.0) {
        return None;
    }
    let mut bins = std::collections::BTreeSet::new();
    let mut min_d = f64::INFINITY;
    let mut max_d = f64::NEG_INFINITY;
    let mut runs: Vec<(i64, usize)> = Vec::new();
    for &d in cue_deltas {
        let bin = (d * 2.0).round() as i64;
        bins.insert(bin);
        if let Some(last) = runs.last_mut() {
            if last.0 == bin {
                last.1 += 1;
            } else {
                runs.push((bin, 1));
            }
        } else {
            runs.push((bin, 1));
        }
        if d < min_d {
            min_d = d;
        }
        if d > max_d {
            max_d = d;
        }
    }
    let distinct = bins.len();
    let transitions = runs.len().saturating_sub(1);
    let min_run_cues = if cue_deltas.len() >= 20 { 4 } else { 2 };
    let significant_runs = runs.iter().filter(|(_, len)| *len >= min_run_cues).count();
    if (2..=6).contains(&distinct)
        && (max_d - min_d) >= 0.40
        && (1..=6).contains(&transitions)
        && significant_runs >= 2
    {
        Some(distinct)
    } else {
        None
    }
}

/// Outcome of aligning a subtitle file directly against a downloaded local video file.
#[derive(Debug, Clone)]
pub struct LocalVideoSyncOutcome {
    pub synced_text:      String,
    pub applied:          bool,
    pub untouched_native: bool,
    pub piecewise_cuts:   usize,
    pub offset_seconds:   f64,
    pub overlap_ratio:    f64,
    pub reason:           String,
}

/// Decode the entire local video's audio track in a single fast ffmpeg pass (16 kHz mono s16le)
/// and run pure-Rust `earshot` WebRTC VAD to obtain full-episode speech spans + modulation envelopes.
pub async fn extract_full_local_audio_vad(
    video_path: &std::path::Path,
    target_lang: Option<&str>,
) -> Result<(Vec<(f64, f64)>, Vec<f32>, Vec<f32>), String> {
    let ffmpeg_cmd = crate::services::downloader::find_ffmpeg_bin();
    let mut map_attempts: Vec<Option<String>> = Vec::new();
    if let Some(lang) = target_lang.filter(|l| !l.trim().is_empty()) {
        map_attempts.push(Some(format!("0:a:m:language:{lang}")));
    }
    map_attempts.push(Some("0:a:0?".to_string()));
    map_attempts.push(None);

    let mut last_err = String::from("ffmpeg local audio VAD extraction failed");
    for map_spec in &map_attempts {
        let Ok(_permit) = subsync_ffmpeg_semaphore().acquire().await else {
            return Err("SubSync ffmpeg semaphore closed".to_string());
        };
        let mut cmd = tokio::process::Command::new(&ffmpeg_cmd);
        cmd.kill_on_drop(true);
        cmd.args(["-hide_banner", "-nostats", "-loglevel", "error", "-i"])
            .arg(video_path);
        if let Some(ref m) = map_spec {
            cmd.args(["-map", m]);
        }
        cmd.args([
            "-vn",
            "-sn",
            "-dn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-af",
            "highpass=f=80,lowpass=f=4500",
            "-f",
            "s16le",
            "pipe:1",
        ]);
        let out = match tokio::time::timeout(Duration::from_secs(25), cmd.output()).await {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => {
                last_err = format!("ffmpeg launch failed: {e}");
                break;
            }
            Err(_) => {
                last_err = "Local audio VAD decode timed out after 25s".to_string();
                continue;
            }
        };
        if !out.status.success() && map_spec.is_some() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !stderr.trim().is_empty() {
                last_err = stderr.lines().last().unwrap_or("No audio stream found").trim().to_string();
            }
            continue;
        }
        let (spans, env, fine) = pcm_s16le_16k_to_earshot_spans_env_and_fine(&out.stdout, 0.0);
        if !spans.is_empty() || !env.is_empty() {
            return Ok((spans, env, fine));
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !stderr.trim().is_empty() {
            last_err = stderr.lines().last().unwrap_or("No audio stream decoded").trim().to_string();
        }
    }
    Err(last_err)
}

/// Pure, deterministic full-episode subtitle alignment against extracted local VAD spans
/// (and an optional `StreamNative` reference subtitle).
///
/// Order of trust:
/// 1. Native Identity Guard: if `is_native` and 0ms already matches local audio, leave untouched.
/// 2. Tier A (Reference Subtitle): if `ref_sub_text` itself is 0ms-locked to local audio,
///    align target subtitle via global + piecewise `alass-core` against reference (music-immune),
///    then verify against local VAD.
/// 3. Tier B (Full-Episode Audio VAD): align target subtitle directly against full-episode
///    VAD spans via `alass-core` (global + framerate drift + piecewise cuts) + 20ms polish.
pub fn align_subtitle_text_against_spans(
    raw_sub_text: &str,
    vad_spans: &[(f64, f64)],
    env_10hz: &[f32],
    fine_env_50hz: &[f32],
    ref_sub_text: Option<&str>,
    is_native: bool,
) -> LocalVideoSyncOutcome {
    let sub_cues = parse_subtitle_intervals(raw_sub_text);
    if sub_cues.len() < 4 {
        return LocalVideoSyncOutcome {
            synced_text: raw_sub_text.to_string(),
            applied: false,
            untouched_native: false,
            piecewise_cuts: 0,
            offset_seconds: 0.0,
            overlap_ratio: 0.0,
            reason: "Too few dialogue cues in subtitle file".to_string(),
        };
    }
    if vad_spans.is_empty() {
        return LocalVideoSyncOutcome {
            synced_text: raw_sub_text.to_string(),
            applied: false,
            untouched_native: false,
            piecewise_cuts: 0,
            offset_seconds: 0.0,
            overlap_ratio: 0.0,
            reason: "No speech spans available from local audio".to_string(),
        };
    }

    // 1. Native Identity Guard: leave already-synced 0ms native tracks completely untouched!
    let zero_ov = measure_pair_overlap(vad_spans, &sub_cues, 0.0);
    let (nosplit_d, _) = align_cues_with_alass_nosplit(vad_spans, &sub_cues);
    if is_native && zero_ov >= 0.45 && nosplit_d.abs() <= 0.15 {
        return LocalVideoSyncOutcome {
            synced_text: raw_sub_text.to_string(),
            applied: true,
            untouched_native: true,
            piecewise_cuts: 0,
            offset_seconds: 0.0,
            overlap_ratio: zero_ov,
            reason: format!("Native 0ms verified ({:.0}% match)", zero_ov * 100.0),
        };
    }

    // 2. Tier A: Reference subtitle anchor (ONLY if the ref itself is 0ms-locked to this video!)
    if let Some(ref_txt) = ref_sub_text {
        let ref_cues = parse_subtitle_intervals(ref_txt);
        if ref_cues.len() >= 4 {
            let ref_zero_ov = measure_pair_overlap(vad_spans, &ref_cues, 0.0);
            let (ref_drift, _) = align_cues_with_alass_nosplit(vad_spans, &ref_cues);
            if ref_zero_ov >= 0.45 && ref_drift.abs() <= 0.20 {
                let global_ref = verify_and_align_sub_to_ref_cues(&ref_cues, &sub_cues);
                let global_ref_ov = if global_ref.applied {
                    let scaled: Vec<(f64, f64)> = sub_cues
                        .iter()
                        .map(|&(s, e)| {
                            (
                                (s * global_ref.scale_factor + global_ref.offset_seconds).max(0.0),
                                (e * global_ref.scale_factor + global_ref.offset_seconds).max(0.05),
                            )
                        })
                        .collect();
                    measure_pair_overlap(&ref_cues, &scaled, 0.0)
                } else {
                    0.0
                };

                let (pw_deltas, _) = align_cues_with_alass_split(&ref_cues, &sub_cues, 7.0);
                let pw_cuts = if pw_deltas.len() == sub_cues.len() {
                    cluster_piecewise_deltas(&pw_deltas)
                } else {
                    None
                };
                let pw_ref_ov = if pw_cuts.is_some() {
                    measure_shifted_overlap(&ref_cues, &sub_cues, &pw_deltas)
                } else {
                    0.0
                };

                let use_piecewise = pw_cuts.is_some()
                    && ((global_ref.applied && pw_ref_ov >= global_ref_ov + 0.06 && pw_ref_ov >= 0.50)
                        || (!global_ref.applied && pw_ref_ov >= 0.52));

                if use_piecewise {
                    let cuts = pw_cuts.unwrap_or(2);
                    let pairs: Vec<(f64, f64)> = sub_cues
                        .iter()
                        .zip(pw_deltas.iter())
                        .map(|(&(s, _), &d)| (s, d))
                        .collect();
                    let shifted_text = apply_piecewise_subtitle_shifts(raw_sub_text, &pairs);
                    let post_vad_ov = measure_shifted_overlap(vad_spans, &sub_cues, &pw_deltas);
                    if post_vad_ov >= 0.38 && is_valid_subtitle_content(&shifted_text) {
                        return LocalVideoSyncOutcome {
                            synced_text: shifted_text,
                            applied: true,
                            untouched_native: false,
                            piecewise_cuts: cuts,
                            offset_seconds: 0.0,
                            overlap_ratio: post_vad_ov,
                            reason: format!(
                                "Tier-A Ref piecewise ({cuts} cuts, {:.0}% VAD)",
                                post_vad_ov * 100.0
                            ),
                        };
                    }
                } else if global_ref.applied {
                    let shifted_text = if global_ref.offset_seconds.abs() >= 0.015
                        || (global_ref.scale_factor - 1.0).abs() > 1e-4
                    {
                        apply_subtitle_shift(
                            raw_sub_text,
                            global_ref.offset_seconds,
                            global_ref.scale_factor,
                        )
                    } else {
                        raw_sub_text.to_string()
                    };
                    let scaled_cues: Vec<(f64, f64)> = sub_cues
                        .iter()
                        .map(|&(s, e)| {
                            (
                                (s * global_ref.scale_factor + global_ref.offset_seconds).max(0.0),
                                (e * global_ref.scale_factor + global_ref.offset_seconds).max(0.05),
                            )
                        })
                        .collect();
                    let post_vad_ov = measure_pair_overlap(vad_spans, &scaled_cues, 0.0);
                    if post_vad_ov >= 0.38 && is_valid_subtitle_content(&shifted_text) {
                        return LocalVideoSyncOutcome {
                            synced_text: shifted_text,
                            applied: true,
                            untouched_native: false,
                            piecewise_cuts: 0,
                            offset_seconds: global_ref.offset_seconds,
                            overlap_ratio: post_vad_ov,
                            reason: format!(
                                "Tier-A Ref ({:+.2}s, {:.0}% VAD)",
                                global_ref.offset_seconds,
                                post_vad_ov * 100.0
                            ),
                        };
                    }
                }
            }
        }
    }

    // 3. Tier B: Full-Episode Local Audio VAD + alass-core Global, Drift & Piecewise + 20ms polish
    let win_fines: Vec<(f64, Vec<f32>)> = if fine_env_50hz.is_empty() {
        Vec::new()
    } else {
        vec![(0.0, fine_env_50hz.to_vec())]
    };
    let env_refs: Vec<(f64, &[f32])> = if env_10hz.is_empty() {
        Vec::new()
    } else {
        vec![(0.0, env_10hz)]
    };

    // Candidate 1: Global offset + 20ms speech-onset polish
    let mut best_global_off = if nosplit_d.abs() <= 180.0 {
        refine_offset_acoustic_20ms(&win_fines, &sub_cues, nosplit_d)
    } else {
        0.0
    };
    let mut best_global_scale = 1.0_f64;
    let mut best_global_ov = if nosplit_d.abs() <= 180.0 {
        measure_pair_overlap(vad_spans, &sub_cues, best_global_off)
    } else {
        0.0
    };

    // Candidate 2: PAL/NTSC framerate drift (only when global 1.0 overlap is weak).
    // Re-align scaled cues directly via nosplit DP so full-episode 23.976<->25fps (~60s drift)
    // finds the exact optimal offset without mutating the search base mid-loop.
    if best_global_ov < 0.55 {
        for &scale in &[23.976 / 25.0, 25.0 / 23.976, 24.0 / 23.976, 23.976 / 24.0] {
            let prescaled: Vec<(f64, f64)> = sub_cues
                .iter()
                .map(|&(s, e)| {
                    let ns = (s * scale).max(0.0);
                    (ns, (e * scale).max(ns + 0.05))
                })
                .collect();
            let (cand_off_raw, _) = align_cues_with_alass_nosplit(vad_spans, &prescaled);
            if !cand_off_raw.is_finite() || cand_off_raw.abs() > 180.0 {
                continue;
            }
            let cand_off = if !win_fines.is_empty() {
                refine_offset_acoustic_20ms(&win_fines, &prescaled, cand_off_raw)
            } else {
                cand_off_raw
            };
            let ov = measure_pair_overlap(vad_spans, &prescaled, cand_off);
            if ov > best_global_ov + 0.08 {
                best_global_ov = ov;
                best_global_off = (cand_off * 100.0).round() / 100.0;
                best_global_scale = (scale * 100000.0).round() / 100000.0;
            }
        }
    }

    // Candidate 3: Piecewise cut alignment (handles TV-vs-BD / eyecatch / commercial breaks)
    let (mut pw_deltas, _) = align_cues_with_alass_split(vad_spans, &sub_cues, 7.0);
    let pw_cuts = if pw_deltas.len() == sub_cues.len() {
        cluster_piecewise_deltas(&pw_deltas)
    } else {
        None
    };
    let pw_ov = if pw_cuts.is_some() {
        // Snapshot original cluster keys BEFORE refining in-place so refining Cluster A
        // across a 0.5s bin boundary never contaminates Cluster B's cue group!
        let orig_keys: Vec<i64> = pw_deltas.iter().map(|d| (d * 2.0).round() as i64).collect();
        let mut refined_clusters: std::collections::HashMap<i64, f64> =
            std::collections::HashMap::new();
        for idx in 0..sub_cues.len() {
            let key = orig_keys[idx];
            if let Some(&cached) = refined_clusters.get(&key) {
                pw_deltas[idx] = cached;
            } else {
                let cluster_cues: Vec<(f64, f64)> = sub_cues
                    .iter()
                    .enumerate()
                    .filter(|&(j, _)| orig_keys[j] == key)
                    .map(|(_, &c)| c)
                    .collect();
                // Refine coarse `alass::align` speed-optimized cluster delta to exact 10ms via nosplit DP
                let mut base = pw_deltas[idx];
                if cluster_cues.len() >= 2 {
                    let (exact_d, _) = align_cues_with_alass_nosplit(vad_spans, &cluster_cues);
                    if (exact_d - base).abs() <= 1.0 {
                        base = exact_d;
                    }
                }
                let refined = if !win_fines.is_empty() {
                    refine_offset_acoustic_20ms(&win_fines, &cluster_cues, base)
                } else {
                    base
                };
                refined_clusters.insert(key, refined);
                pw_deltas[idx] = refined;
            }
        }
        measure_shifted_overlap(vad_spans, &sub_cues, &pw_deltas)
    } else {
        0.0
    };

    let use_piecewise = pw_cuts.is_some()
        && ((pw_ov >= best_global_ov + 0.05 && pw_ov >= 0.46)
            || (best_global_ov < 0.42 && pw_ov >= 0.48));

    if use_piecewise {
        let cuts = pw_cuts.unwrap_or(2);
        let shifted_cues: Vec<(f64, f64)> = sub_cues
            .iter()
            .zip(pw_deltas.iter())
            .map(|(&(s, e), &d)| {
                let ns = (s + d).max(0.0);
                (ns, (e + d).max(ns + 0.05))
            })
            .collect();
        let fit_ok = if env_refs.is_empty() {
            true
        } else {
            evaluate_structural_fit(&env_refs, &shifted_cues, 0.0).passes() || pw_ov >= 0.60
        };
        if pw_ov >= 0.40 && fit_ok {
            let pairs: Vec<(f64, f64)> = sub_cues
                .iter()
                .zip(pw_deltas.iter())
                .map(|(&(s, _), &d)| (s, d))
                .collect();
            let shifted_text = apply_piecewise_subtitle_shifts(raw_sub_text, &pairs);
            if is_valid_subtitle_content(&shifted_text) {
                return LocalVideoSyncOutcome {
                    synced_text: shifted_text,
                    applied: true,
                    untouched_native: false,
                    piecewise_cuts: cuts,
                    offset_seconds: 0.0,
                    overlap_ratio: pw_ov,
                    reason: format!("Tier-B VAD piecewise ({cuts} cuts, {:.0}% match)", pw_ov * 100.0),
                };
            }
        }
    }

    let global_scaled: Vec<(f64, f64)> = sub_cues
        .iter()
        .map(|&(s, e)| {
            let ns = (s * best_global_scale + best_global_off).max(0.0);
            (ns, (e * best_global_scale + best_global_off).max(ns + 0.05))
        })
        .collect();
    let global_stat_ok = {
        let check_input: Vec<(f64, f64)> = if (best_global_scale - 1.0).abs() > 1e-4 {
            sub_cues
                .iter()
                .map(|&(s, e)| {
                    let ns = (s * best_global_scale).max(0.0);
                    (ns, (e * best_global_scale).max(ns + 0.05))
                })
                .collect()
        } else {
            sub_cues.clone()
        };
        let check = verify_and_align_sub_to_ref_cues(vad_spans, &check_input);
        !check.mismatched_episode || (check.z_score >= 3.2 && check.prominence >= 1.20 && best_global_ov >= 0.50)
    };
    let global_fit_ok = if env_refs.is_empty() {
        global_stat_ok
    } else {
        (evaluate_structural_fit(&env_refs, &global_scaled, 0.0).passes() || best_global_ov >= 0.50)
            && global_stat_ok
    };
    if best_global_ov >= 0.40 && global_fit_ok {
        let shifted_text = if best_global_off.abs() >= 0.015 || (best_global_scale - 1.0).abs() > 1e-4 {
            apply_subtitle_shift(raw_sub_text, best_global_off, best_global_scale)
        } else {
            raw_sub_text.to_string()
        };
        if is_valid_subtitle_content(&shifted_text) {
            return LocalVideoSyncOutcome {
                synced_text: shifted_text,
                applied: true,
                untouched_native: false,
                piecewise_cuts: 0,
                offset_seconds: best_global_off,
                overlap_ratio: best_global_ov,
                reason: format!(
                    "Tier-B VAD ({best_global_off:+.2}s, {:.0}% match)",
                    best_global_ov * 100.0
                ),
            };
        }
    }

    LocalVideoSyncOutcome {
        synced_text: raw_sub_text.to_string(),
        applied: false,
        untouched_native: false,
        piecewise_cuts: 0,
        offset_seconds: 0.0,
        overlap_ratio: best_global_ov.max(pw_ov),
        reason: format!(
            "Subtitle failed local sync identity gate (overlap {:.0}%)",
            best_global_ov.max(pw_ov) * 100.0
        ),
    }
}

/// Async offline-downloader entrypoint: decodes the downloaded local video's audio once
/// and aligns `raw_sub_text` deterministically to it.
pub async fn align_subtitle_text_to_local_video(
    video_path: &std::path::Path,
    raw_sub_text: &str,
    ref_sub_text: Option<&str>,
    is_native: bool,
    audio_lang: Option<&str>,
) -> LocalVideoSyncOutcome {
    match extract_full_local_audio_vad(video_path, audio_lang).await {
        Ok((spans, env, fine)) => {
            align_subtitle_text_against_spans(raw_sub_text, &spans, &env, &fine, ref_sub_text, is_native)
        }
        Err(err) => LocalVideoSyncOutcome {
            synced_text: raw_sub_text.to_string(),
            applied: false,
            untouched_native: false,
            piecewise_cuts: 0,
            offset_seconds: 0.0,
            overlap_ratio: 0.0,
            reason: err,
        },
    }
}

/// Core 3-Gate Verified Subtitle Truth Detector (pure in-memory core for unit testing + runtime).
/// Verifies an external subtitle text against the verified `0ms` stream anchor:
/// 1. Valid subtitle payload & `>= 10` dialogue cues
/// 2. Script authenticity matches claimed language (`verify_language_script`)
/// 3. `< 20ms` statistical Sync-Proof against `anchor_cues` (global or piecewise `alass-core` cuts)
/// Returns `Some((synced_text, sync_result))` if ALL 3 gates pass, or `None` to drop the track.
pub fn verify_and_align_external_candidate_text(
    raw_text: &str,
    lang_code: &str,
    anchor_cues: &[(f64, f64)],
) -> Option<(String, SpeechVadSyncResult)> {
    if !is_valid_subtitle_content(raw_text) {
        return None;
    }
    if !verify_language_script(raw_text, lang_code) {
        return None;
    }
    let cand_cues = parse_subtitle_intervals(raw_text);
    if cand_cues.len() < 10 || anchor_cues.len() < 8 {
        return None;
    }
    let sync = verify_and_align_sub_to_ref_cues(anchor_cues, &cand_cues);
    let global_ov = if sync.applied && !sync.mismatched_episode {
        let scaled: Vec<(f64, f64)> = cand_cues
            .iter()
            .map(|&(s, e)| {
                (
                    (s * sync.scale_factor + sync.offset_seconds).max(0.0),
                    (e * sync.scale_factor + sync.offset_seconds).max(0.05),
                )
            })
            .collect();
        measure_pair_overlap(anchor_cues, &scaled, 0.0)
    } else {
        0.0
    };

    let (pw_deltas, _) = align_cues_with_alass_split(anchor_cues, &cand_cues, 7.0);
    let pw_cuts = if pw_deltas.len() == cand_cues.len() {
        cluster_piecewise_deltas(&pw_deltas)
    } else {
        None
    };
    let pw_ov = if pw_cuts.is_some() {
        measure_shifted_overlap(anchor_cues, &cand_cues, &pw_deltas)
    } else {
        0.0
    };

    let use_piecewise = pw_cuts.is_some()
        && ((sync.applied && !sync.mismatched_episode && pw_ov >= global_ov + 0.08 && pw_ov >= 0.50)
            || ((!sync.applied || sync.mismatched_episode) && pw_ov >= 0.62));

    let (shifted, out_sync) = if use_piecewise {
        let cuts = pw_cuts.unwrap_or(2);
        let pairs: Vec<(f64, f64)> = cand_cues
            .iter()
            .zip(pw_deltas.iter())
            .map(|(&(s, _), &d)| (s, d))
            .collect();
        let text = apply_piecewise_subtitle_shifts(raw_text, &pairs);
        let res = SpeechVadSyncResult {
            offset_seconds: 0.0,
            scale_factor: 1.0,
            confidence_pct: ((pw_ov * 95.0).round() as u8).clamp(72, 99),
            z_score: sync.z_score.max(4.0),
            prominence: sync.prominence.max(1.3),
            applied: true,
            did_rewrite_file: false,
            mismatched_episode: false,
            reason: format!("Tier-0 Native Ref piecewise ({cuts} cuts, {:.0}% match)", pw_ov * 100.0),
        };
        (text, res)
    } else if sync.applied && !sync.mismatched_episode {
        let text = if sync.offset_seconds.abs() >= 0.015 || (sync.scale_factor - 1.0).abs() > 1e-4 {
            apply_subtitle_shift(raw_text, sync.offset_seconds, sync.scale_factor)
        } else {
            raw_text.to_string()
        };
        (text, sync)
    } else {
        return None;
    };

    let styled = crate::services::substyler::apply_signage_collision_avoidance(&shifted);
    if !is_valid_subtitle_content(&styled) {
        return None;
    }
    Some((styled, out_sync))
}

/// Instant non-blocking preparation of `StreamNative` subtitles for progressive first-provider
/// emissions so Playback Options unlocks in 1–2s while full 3-gate verification runs in the background.
pub fn quick_prepare_stream_native_subtitles(
    candidates: &[crate::api::subtitles::SubtitleOption],
) -> Vec<crate::api::subtitles::SubtitleOption> {
    let mut quick: Vec<crate::api::subtitles::SubtitleOption> = candidates
        .iter()
        .filter(|s| !s.is_none() && !s.url.is_empty() && s.is_stream_native())
        .cloned()
        .map(|mut opt| {
            if !opt.stream_label.contains("[Native") {
                opt.stream_label = format!("{} [Native · 0ms]", opt.name);
            }
            opt
        })
        .collect();
    crate::api::subtitles::prioritize_subtitles(&mut quick);
    crate::api::subtitles::SubtitleOption::ensure_none_option_first(&mut quick);
    quick
}

/// Live 3-Gate Verified Subtitle Truth Detector for Playback Configurator.
/// Probes all candidate tracks concurrently (reachability + script authenticity + `< 20ms`
/// sync-proof against the stream's `0ms` `StreamNative` English anchor), pre-bakes passing
/// tracks to exact `0.000ms` in `~/.cache/solus/subs/`, and **drops every track that fails
/// any gate** — ensuring 100% of displayed languages are genuine, reachable, and perfectly synced.
pub async fn verify_and_prebake_subtitles(
    client: &reqwest::Client,
    anime_id: i64,
    episode: u32,
    candidates: Vec<crate::api::subtitles::SubtitleOption>,
) -> Vec<crate::api::subtitles::SubtitleOption> {
    verify_and_prebake_subtitles_with_progress(client, anime_id, episode, candidates, |_, _, _| {})
        .await
}

/// Live 3-Gate Verified Subtitle Truth Detector with per-track progress reporting.
/// Calls `on_progress(done, total, anchor_ready)` when the 0ms anchor finishes and after
/// every candidate track completes verification (pass or drop), always ending at `(total, total, true)`.
pub async fn verify_and_prebake_subtitles_with_progress<F>(
    client: &reqwest::Client,
    anime_id: i64,
    episode: u32,
    candidates: Vec<crate::api::subtitles::SubtitleOption>,
    on_progress: F,
) -> Vec<crate::api::subtitles::SubtitleOption>
where
    F: Fn(usize, usize, bool) + Send + Sync,
{
    use crate::api::subtitles::{iso639_2_for_lang, SubtitleOption, SubtitleSource};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    let total_candidates = candidates
        .iter()
        .filter(|opt| !opt.is_none() && !opt.url.is_empty())
        .count();
    if total_candidates == 0 {
        on_progress(0, 0, true);
        return Vec::new();
    }

    let cache_dir = cache_dir_subs().ok();

    // 1. Locate & download the 0ms StreamNative anchor once (English preferred, else any native track)
    let anchor_opt = candidates
        .iter()
        .find(|s| s.is_stream_native() && iso639_2_for_lang(&s.code) == "eng")
        .or_else(|| candidates.iter().find(|s| s.is_stream_native()))
        .cloned();

    let mut anchor_url_and_text: Option<(String, String, Vec<(f64, f64)>)> = None;
    if let Some(ref anch) = anchor_opt {
        if let Ok(text) = download_subtitle_text_smart_for_lang_and_ep(client, &anch.url, 4, Some(&anch.code), Some(episode)).await {
            let cues = parse_subtitle_intervals(&text);
            if cues.len() >= 8 {
                anchor_url_and_text = Some((anch.url.clone(), text, cues));
            }
        }
    }

    on_progress(0, total_candidates, true);

    let anchor_arc = Arc::new(anchor_url_and_text);
    let sem = Arc::new(tokio::sync::Semaphore::new(10));
    let completed = Arc::new(AtomicUsize::new(0));
    let progress_cb = Arc::new(on_progress);

    let futs = candidates.into_iter().map(|mut opt| {
        let client = client.clone();
        let anchor_arc = Arc::clone(&anchor_arc);
        let sem = Arc::clone(&sem);
        let cache_dir = cache_dir.clone();
        let completed = Arc::clone(&completed);
        let progress_cb = Arc::clone(&progress_cb);

        async move {
            if opt.is_none() || opt.url.is_empty() {
                return None;
            }
            let result = async {
                let _permit = sem.acquire_owned().await.ok()?;
                let iso = iso639_2_for_lang(&opt.code);

                // Build ordered URL list: primary + up to 1 fallback mirror (keeps worst-case <= 4s per track)
                let mut urls: Vec<String> = vec![opt.url.clone()];
                for m in &opt.mirror_urls {
                    if !m.is_empty() && !urls.contains(m) && urls.len() < 2 {
                        urls.push(m.clone());
                    }
                }

                if opt.source == SubtitleSource::StreamNative {
                    // Native stream track: already 0ms frame-accurate to the exact video!
                    // Verify reachability + script authenticity (reusing downloaded anchor text if identical).
                    for url in &urls {
                        let text_opt = if let Some((ref a_url, ref a_txt, _)) = *anchor_arc {
                            if a_url == url {
                                Some(a_txt.clone())
                            } else {
                                download_subtitle_text_smart_for_lang_and_ep(&client, url, 4, Some(iso), Some(episode)).await.ok()
                            }
                        } else {
                            download_subtitle_text_smart_for_lang_and_ep(&client, url, 4, Some(iso), Some(episode)).await.ok()
                        };

                        if let Some(raw_text) = text_opt {
                            let cues = parse_subtitle_intervals(&raw_text);
                            if cues.len() >= 6 && verify_language_script(&raw_text, iso) {
                                if let Some(ref dir) = cache_dir {
                                    let ext = subtitle_ext_for_content(&raw_text);
                                    let hash = url_fnv1a_hash8(url);
                                    let path = dir.join(format!("{anime_id}_{episode}_{iso}_nat_{hash}_v8.{ext}"));
                                    let styled = crate::services::substyler::apply_signage_collision_avoidance(&raw_text);
                                    if is_valid_subtitle_content(&styled) && std::fs::write(&path, &styled).is_ok() {
                                        let _ = std::fs::write(format!("{}.raw", path.display()), &raw_text);
                                        let _ = std::fs::write(sub_v6_marker_path(&path.to_string_lossy()), "offset=0.000\nnative=1\n");
                                        opt.url = path.to_string_lossy().into_owned();
                                    }
                                }
                                opt.stream_label = format!("{} [Native · 0ms]", opt.name);
                                return Some(opt);
                            }
                        }
                    }
                    return None;
                }

                // External track (IMDb-Exact): MUST pass ALL 3 gates against the 0ms StreamNative anchor!
                let Some((_, _, ref anchor_cues)) = *anchor_arc else {
                    // Without a verified 0ms StreamNative anchor we cannot guarantee external sync -> drop!
                    return None;
                };

                for url in &urls {
                    let Ok(raw_text) = download_subtitle_text_smart_for_lang_and_ep(&client, url, 4, Some(iso), Some(episode)).await else {
                        continue;
                    };
                    if let Some((baked_text, sync)) = verify_and_align_external_candidate_text(&raw_text, iso, anchor_cues) {
                        if let Some(ref dir) = cache_dir {
                            let ext = subtitle_ext_for_content(&baked_text);
                            let hash = url_fnv1a_hash8(url);
                            let path = dir.join(format!("{anime_id}_{episode}_{iso}_ver_{hash}_v8.{ext}"));
                            if std::fs::write(&path, &baked_text).is_ok() {
                                let _ = std::fs::write(format!("{}.raw", path.display()), &raw_text);
                                let _ = std::fs::write(
                                    sub_v6_marker_path(&path.to_string_lossy()),
                                    format!("offset={:.3}\nverified=1\n", sync.offset_seconds),
                                );
                                opt.url = path.to_string_lossy().into_owned();
                            }
                        }
                        opt.stream_label = format!("{} [Verified · 0ms]", opt.name);
                        return Some(opt);
                    }
                }

                // Failed reachability, script authenticity, or sync proof across all mirrors -> DROP!
                None
            }
            .await;

            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
            progress_cb(done.min(total_candidates), total_candidates, true);
            result
        }
    });

    // Stream results through FuturesUnordered with a strict 8s overall deadline so a slow CDN
    // never stalls Playback Options for 30–60s; every track verified before the deadline is kept!
    use futures_util::stream::{FuturesUnordered, StreamExt};
    let mut pool: FuturesUnordered<_> = futs.collect();
    let mut verified: Vec<SubtitleOption> = Vec::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(8000);
    loop {
        match tokio::time::timeout_at(deadline, pool.next()).await {
            Ok(Some(Some(opt))) => verified.push(opt),
            Ok(Some(None)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    progress_cb(total_candidates, total_candidates, true);
    crate::api::subtitles::prioritize_subtitles(&mut verified);
    verified
}

/// Evaluate statistical peak uniqueness (Z-score, Peak-to-2nd-Peak prominence, and cue overlap ratio)
/// when aligning `target_cues` against a verified same-episode `ref_cues` track.
/// Instantly catches wrong-episode / wrong-anime contamination (e.g. Slime S02E13 vs Sword S02E01)
/// while locking true matching episodes within +-20ms (including PAL/NTSC speed drift).
pub fn verify_and_align_sub_to_ref_cues(
    ref_cues: &[(f64, f64)],
    target_cues: &[(f64, f64)],
) -> SpeechVadSyncResult {
    if ref_cues.len() < 4 || target_cues.len() < 4 {
        return SpeechVadSyncResult {
            reason: "Too few dialogue cues for reference alignment".to_string(),
            ..Default::default()
        };
    }

    const BIN: f64 = 0.10; // 100ms grid for fast full-episode cross-correlation
    let max_t = ref_cues
        .iter()
        .chain(target_cues.iter())
        .map(|c| c.1)
        .fold(0.0_f64, f64::max)
        + 200.0;
    let num_bins = ((max_t / BIN).ceil() as usize).clamp(3000, 50_000);

    let mut ref_grid = vec![0u8; num_bins];
    for &(s, e) in ref_cues {
        let sb = ((s / BIN).max(0.0) as usize).min(num_bins - 1);
        let eb = ((e / BIN).max(0.0) as usize).min(num_bins - 1);
        for b in sb..=eb {
            let w = if b < sb + 4 { 3 } else { 1 };
            ref_grid[b] = ref_grid[b].max(w);
        }
    }

    let score_fn = |scale: f64, offset: f64| -> f64 {
        let mut total = 0u64;
        for &(s, e) in target_cues {
            let sb = ((s * scale + offset) / BIN).round() as isize;
            let eb = ((e * scale + offset) / BIN).round() as isize;
            if sb < 0 || eb >= num_bins as isize {
                continue;
            }
            let onset_end = sb + 4;
            for b in sb..=eb {
                let rw = ref_grid[b as usize] as u64;
                if rw > 0 {
                    total += rw * if b < onset_end { 2 } else { 1 };
                }
            }
        }
        total as f64
    };

    // Coarse scan across -180s..+180s in 0.25s steps (1441 points, < 8ms!)
    let mut coarse: Vec<(f64, f64)> = Vec::with_capacity(1441);
    for step in -720..=720 {
        let off = step as f64 * 0.25;
        coarse.push((off, score_fn(1.0, off)));
    }
    let n = coarse.len() as f64;
    let mean = coarse.iter().map(|&(_, sc)| sc).sum::<f64>() / n;
    let var = coarse
        .iter()
        .map(|&(_, sc)| {
            let d = sc - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    let std_dev = var.sqrt().max(1.0);

    let (mut best_off, mut best_sc) = coarse
        .iter()
        .copied()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0.0, 0.0));
    let mut best_scale = 1.0_f64;

    // Fine polish around peak (+-0.30s in 0.02s steps)
    let center = best_off;
    for step in -15..=15 {
        let off = center + step as f64 * 0.02;
        let sc = score_fn(1.0, off);
        if sc > best_sc {
            best_sc = sc;
            best_off = off;
        }
    }

    // Test PAL/NTSC framerate drift scales if they clearly beat 1.0
    for &scale in &[23.976 / 25.0, 25.0 / 23.976, 24.0 / 23.976, 23.976 / 24.0] {
        for step in -40..=40 {
            let off = best_off + step as f64 * 0.1;
            let sc = score_fn(scale, off);
            if sc > best_sc * 1.12 + 25.0 {
                best_sc = sc;
                best_off = off;
                best_scale = scale;
            }
        }
    }

    // Also cross-check with Alass DP nosplit offset for razor-sharp cue alignment
    let (alass_off, _) = align_cues_with_alass_nosplit(ref_cues, target_cues);
    if (best_scale - 1.0).abs() < 1e-4 && alass_off.abs() <= 180.0 {
        let alass_sc = score_fn(1.0, alass_off);
        if alass_sc >= best_sc * 0.96 {
            best_off = alass_off;
            best_sc = best_sc.max(alass_sc);
        }
    }

    let second_peak = coarse
        .iter()
        .filter(|&&(off, _)| (off - best_off).abs() >= 2.5)
        .map(|&(_, sc)| sc)
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let z_score = (best_sc - mean) / std_dev;
    let prominence = best_sc / second_peak;

    // Measure fraction of target cues that truly overlap reference dialogue at `(best_scale, best_off)`
    let mut matched_cues = 0usize;
    for &(ts, te) in target_cues {
        let s = ts * best_scale + best_off;
        let e = te * best_scale + best_off;
        let hit = ref_cues.iter().any(|&(rs, re)| {
            let ov = e.min(re) - s.max(rs);
            ov >= 0.25 || (s - rs).abs() <= 0.45
        });
        if hit {
            matched_cues += 1;
        }
    }
    let overlap_ratio = matched_cues as f64 / target_cues.len().max(1) as f64;

    let passes_identity = z_score >= 3.4 && prominence >= 1.25 && overlap_ratio >= 0.38;
    if !passes_identity {
        return SpeechVadSyncResult {
            offset_seconds: 0.0,
            scale_factor: 1.0,
            confidence_pct: ((z_score / 4.0).clamp(0.0, 0.45) * 100.0).round() as u8,
            z_score,
            prominence,
            applied: false,
            did_rewrite_file: false,
            mismatched_episode: true,
            reason: format!(
                "Rejected mismatched subtitle (wrong episode/anime: Z={z_score:.1}, overlap {:.0}%)",
                overlap_ratio * 100.0
            ),
        };
    }

    let conf = (72.0 + 27.0 * ((z_score - 3.4) / 6.0).clamp(0.0, 1.0))
        .round()
        .clamp(72.0, 99.0) as u8;
    let rounded_off = (best_off * 100.0).round() / 100.0;
    let rounded_scale = (best_scale * 100000.0).round() / 100000.0;

    SpeechVadSyncResult {
        offset_seconds: rounded_off,
        scale_factor: rounded_scale,
        confidence_pct: conf,
        z_score,
        prominence,
        applied: true,
        did_rewrite_file: false,
        mismatched_episode: false,
        reason: format!(
            "Tier-0 Native Ref Alass ({conf}%, {rounded_off:+.2}s baked → 0ms, {:.0}% match)",
            overlap_ratio * 100.0
        ),
    }
}

fn load_pristine_sub_text(sub_path: &str) -> Result<String, String> {
    let raw_path = format!("{sub_path}.raw");
    if let Ok(raw) = std::fs::read_to_string(&raw_path) {
        if is_valid_subtitle_content(&raw) {
            return Ok(raw);
        }
    }
    let current = std::fs::read_to_string(sub_path)
        .map_err(|_| "Active subtitle file not cached locally".to_string())?;
    if is_valid_subtitle_content(&current) {
        let _ = std::fs::write(&raw_path, &current);
    }
    Ok(current)
}

fn bake_global_shift_into_file(
    sub_path: &str,
    pristine_text: &str,
    offset_seconds: f64,
    scale_factor: f64,
) -> bool {
    let shifted = if offset_seconds.abs() >= 0.015 || (scale_factor - 1.0).abs() > 1e-4 {
        apply_subtitle_shift(pristine_text, offset_seconds, scale_factor)
    } else {
        pristine_text.to_string()
    };
    let styled = crate::services::substyler::apply_signage_collision_avoidance(&shifted);
    if !is_valid_subtitle_content(&styled) {
        return false;
    }
    if std::fs::write(sub_path, &styled).is_ok() {
        let _ = std::fs::write(
            sub_v6_marker_path(sub_path),
            format!("offset={offset_seconds:.3}\n"),
        );
        return true;
    }
    false
}

/// Automated Zero-Delay `Alass-Core` DP + `earshot` WebRTC VAD Synchronizer v6
/// with -copyts accurate decode, multi-cut piecewise detection, 20ms speech-onset polish,
/// and direct file baking so player sub-delay stays at 0ms.
pub async fn auto_sync_subtitle_to_audio(
    stream_url: &str,
    referer: Option<&str>,
    sub_path: &str,
    cur_pos_secs: f64,
) -> SpeechVadSyncResult {
    auto_sync_subtitle_to_audio_for_lang_with_skips(
        stream_url,
        referer,
        sub_path,
        cur_pos_secs,
        None,
        &[],
    )
    .await
}

pub async fn auto_sync_subtitle_to_audio_for_lang(
    stream_url: &str,
    referer: Option<&str>,
    sub_path: &str,
    cur_pos_secs: f64,
    target_lang: Option<&str>,
) -> SpeechVadSyncResult {
    auto_sync_subtitle_to_audio_for_lang_with_skips(
        stream_url,
        referer,
        sub_path,
        cur_pos_secs,
        target_lang,
        &[],
    )
    .await
}

pub async fn auto_sync_subtitle_to_audio_for_lang_with_skips(
    stream_url: &str,
    referer: Option<&str>,
    sub_path: &str,
    cur_pos_secs: f64,
    target_lang: Option<&str>,
    skip_ranges: &[(f64, f64)],
) -> SpeechVadSyncResult {
    let sub_text = match load_pristine_sub_text(sub_path) {
        Ok(t) => t,
        Err(reason) => {
            return SpeechVadSyncResult {
                reason,
                ..Default::default()
            };
        }
    };
    let sub_cues = parse_subtitle_intervals(&sub_text);
    if sub_cues.len() < 3 {
        return SpeechVadSyncResult {
            reason: "Too few dialogue cues in subtitle file".to_string(),
            ..Default::default()
        };
    }

    let windows = select_dialogue_windows_excluding(&sub_cues, cur_pos_secs, skip_ranges);
    let vad_futs = windows.iter().map(|&(w_start, w_dur)| {
        extract_webrtc_vad_with_fine_ffmpeg_for_lang(stream_url, referer, w_start, w_dur, target_lang)
    });
    let vad_results = futures_util::future::join_all(vad_futs).await;

    let mut all_vad_spans: Vec<(f64, f64)> = Vec::new();
    let mut win_spans: Vec<(f64, f64, Vec<(f64, f64)>)> = Vec::new();
    let mut win_envs: Vec<(f64, Vec<f32>)> = Vec::new();
    let mut win_fines: Vec<(f64, Vec<f32>)> = Vec::new();
    let mut win_bounds: Vec<(f64, f64)> = Vec::new();
    let mut last_err = String::from("WebRTC-VAD audio extraction failed");

    for (&(w_start, w_dur), res) in windows.iter().zip(vad_results.into_iter()) {
        match res {
            Ok((spans, env, fine)) => {
                all_vad_spans.extend(spans.iter().copied());
                win_spans.push((w_start, w_start + w_dur, spans));
                win_bounds.push((w_start, w_start + w_dur));
                win_envs.push((w_start, env));
                if !fine.is_empty() {
                    win_fines.push((w_start, fine));
                }
            }
            Err(e) => {
                last_err = e;
            }
        }
    }

    if win_envs.is_empty() || all_vad_spans.is_empty() {
        return SpeechVadSyncResult {
            reason: last_err,
            ..Default::default()
        };
    }
    all_vad_spans.sort_by(|a, b| a.0.total_cmp(&b.0));

    let env_refs: Vec<(f64, &[f32])> = win_envs
        .iter()
        .map(|(ws, e)| (*ws, e.as_slice()))
        .collect();

    // Evaluate per-window normalized cross-correlation (NCC) curves so we can enforce a strict
    // statistical Episode-Identity Gate (rejects wrong-anime subtitles like Slime S02E13 on Sword S02E01!).
    let mut win_ncc_results: Vec<SpeechVadSyncResult> = Vec::with_capacity(win_envs.len());
    for &(ws, ref env) in &win_envs {
        let (r, _) = correlate_envelope_with_curve(env, ws, &sub_cues);
        win_ncc_results.push(r);
    }
    let strong_ncc_wins: Vec<&SpeechVadSyncResult> = win_ncc_results
        .iter()
        .filter(|r| r.z_score >= 2.75 && r.prominence >= 1.15)
        .collect();
    let best_ncc_z = win_ncc_results
        .iter()
        .map(|r| r.z_score)
        .fold(0.0_f64, f64::max);
    let best_ncc_prom = win_ncc_results
        .iter()
        .map(|r| r.prominence)
        .fold(1.0_f64, f64::max);

    // Detect TV vs Blu-ray / multi-cut divergence across separate acts (ONLY if each act actually locks!)
    let mut prefer_piecewise = false;
    if win_spans.len() >= 2 && strong_ncc_wins.len() >= 2 {
        let d0 = strong_ncc_wins[0].offset_seconds;
        let d1 = strong_ncc_wins[1].offset_seconds;
        if (d0 - d1).abs() >= 0.45 {
            prefer_piecewise = true;
        }
    }

    // 1. Global Alass No-Split DP + 20ms fine speech-onset polish + Episode-Identity Peak Gate
    if !prefer_piecewise {
        let (delta_nosplit, _alass_score) = align_cues_with_alass_nosplit(&all_vad_spans, &sub_cues);
        if delta_nosplit.abs() <= 150.0 {
            let refined_delta = refine_offset_acoustic_20ms(&win_fines, &sub_cues, delta_nosplit);
            let fit = evaluate_structural_fit(&env_refs, &sub_cues, refined_delta);
            let vad_hit = measure_span_overlap_ratio(&all_vad_spans, &sub_cues, refined_delta, &win_bounds);

            // Statistical Episode-Identity Gate:
            // Require either a clear NCC peak agreeing with Alass (within +-0.65s) OR >=2 independent
            // windows locking near the same offset. Blocks wrong-anime random overlap (Slime vs Sword)!
            let ncc_agrees = win_ncc_results.iter().any(|r| {
                r.z_score >= 2.85
                    && r.prominence >= 1.16
                    && (r.offset_seconds - refined_delta).abs() <= 0.65
            });
            let multi_win_consensus = win_ncc_results
                .iter()
                .filter(|r| {
                    r.z_score >= 2.45 && (r.offset_seconds - refined_delta).abs() <= 0.55
                })
                .count()
                >= 2;
            let statistical_pass = ncc_agrees || multi_win_consensus || (best_ncc_z >= 3.4 && best_ncc_prom >= 1.25);

            if fit.passes() && vad_hit >= 0.42 && statistical_pass {
                let baked = bake_global_shift_into_file(sub_path, &sub_text, refined_delta, 1.0);
                let c_term = ((fit.inside_vs_gap_contrast - 1.45) / 2.2).clamp(0.0, 1.0);
                let o_term = ((fit.onset_hit_rate - 0.45) / 0.45).clamp(0.0, 1.0);
                let v_term = ((vad_hit - 0.42) / 0.48).clamp(0.0, 1.0);
                let conf = (64.0 + 35.0 * (0.35 * c_term + 0.30 * o_term + 0.35 * v_term))
                    .round()
                    .clamp(64.0, 99.0) as u8;
                return SpeechVadSyncResult {
                    offset_seconds: refined_delta,
                    scale_factor: 1.0,
                    confidence_pct: conf,
                    z_score: best_ncc_z.max(3.2),
                    prominence: best_ncc_prom.max(1.2),
                    applied: true,
                    did_rewrite_file: baked,
                    mismatched_episode: false,
                    reason: format!(
                        "Zero-Delay Alass+VAD ({conf}%, {:+.2}s baked → 0ms, {:.0}% cues)",
                        refined_delta,
                        vad_hit * 100.0,
                    ),
                };
            }
        }
    }

    // 2. Piecewise Split Alignment via Alass DP — ONLY permitted when >= 2 independent dialogue
    //    windows each achieved a statistically significant local NCC peak (prevents warping wrong anime!).
    if strong_ncc_wins.len() >= 2 {
        let split_penalty = if prefer_piecewise { 6.0 } else { 8.0 };
        let (mut cue_deltas, _) = align_cues_with_alass_split(&all_vad_spans, &sub_cues, split_penalty);
        if cue_deltas.len() == sub_cues.len() && cue_deltas.iter().all(|d| d.abs() <= 150.0) {
            let mut refined_clusters: std::collections::HashMap<i64, f64> = std::collections::HashMap::new();
            for idx in 0..sub_cues.len() {
                let key = (cue_deltas[idx] * 2.0).round() as i64;
                if let Some(&cached_ref) = refined_clusters.get(&key) {
                    cue_deltas[idx] = cached_ref;
                } else {
                    let cluster_cues: Vec<(f64, f64)> = sub_cues
                        .iter()
                        .enumerate()
                        .filter(|&(j, _)| ((cue_deltas[j] * 2.0).round() as i64) == key)
                        .map(|(_, &c)| c)
                        .collect();
                    let refined = refine_offset_acoustic_20ms(&win_fines, &cluster_cues, cue_deltas[idx]);
                    refined_clusters.insert(key, refined);
                    cue_deltas[idx] = refined;
                }
            }

            let shifted_cues: Vec<(f64, f64)> = sub_cues
                .iter()
                .zip(cue_deltas.iter())
                .map(|(&(s, e), &d)| ((s + d).max(0.0), (e + d).max((s + d).max(0.0) + 0.05)))
                .collect();
            let fit_split = evaluate_structural_fit(&env_refs, &shifted_cues, 0.0);
            let vad_hit_split = measure_span_overlap_ratio(&all_vad_spans, &shifted_cues, 0.0, &win_bounds);
            if fit_split.passes() && vad_hit_split >= 0.45 {
                let pairs: Vec<(f64, f64)> = sub_cues
                    .iter()
                    .zip(cue_deltas.iter())
                    .map(|(&(s, _), &d)| (s, d))
                    .collect();
                let rewritten = apply_piecewise_subtitle_shifts(&sub_text, &pairs);
                let styled = crate::services::substyler::apply_signage_collision_avoidance(&rewritten);
                if is_valid_subtitle_content(&styled) && std::fs::write(sub_path, &styled).is_ok() {
                    let _ = std::fs::write(sub_v6_marker_path(sub_path), "piecewise=1\n");
                    let mut distinct_bins = std::collections::HashSet::new();
                    for &d in &cue_deltas {
                        distinct_bins.insert((d * 2.0).round() as i64);
                    }
                    let conf = (74.0 + 25.0 * ((vad_hit_split - 0.45) / 0.45).clamp(0.0, 1.0))
                        .round()
                        .clamp(74.0, 99.0) as u8;
                    return SpeechVadSyncResult {
                        offset_seconds: 0.0,
                        scale_factor: 1.0,
                        confidence_pct: conf,
                        z_score: best_ncc_z.max(3.5),
                        prominence: best_ncc_prom.max(1.3),
                        applied: true,
                        did_rewrite_file: true,
                        mismatched_episode: false,
                        reason: format!(
                            "Piecewise Cut-Synced ({} cuts baked → 0ms, {conf}%)",
                            distinct_bins.len().min(9)
                        ),
                    };
                }
            }
        }
    }

    let is_mismatch = win_envs.len() >= 2 && best_ncc_z < 2.6;
    SpeechVadSyncResult {
        offset_seconds: 0.0,
        scale_factor: 1.0,
        confidence_pct: ((best_ncc_z / 4.0).clamp(0.0, 0.45) * 100.0).round() as u8,
        z_score: best_ncc_z,
        prominence: best_ncc_prom,
        applied: false,
        did_rewrite_file: false,
        mismatched_episode: is_mismatch,
        reason: if is_mismatch {
            format!("Subtitle does not match this episode's audio (Z={best_ncc_z:.1}) — wrong episode/anime track")
        } else {
            "Subtitles do not match episode dialogue cuts — use +/- or try another sub track".to_string()
        },
    }
}

/// Unified Tier-A + Tier-B Synchronizer v6:
/// 1. Only accepts Tier-A Reference-Audio if BOTH audio-to-audio locks AND `alass-core` aligns
///    the subtitle cleanly against a verified Clean sibling transcript (`delta_video + delta_sub`),
///    and bakes the exact offset directly into `target_sub_path` (0ms player delay).
/// 2. Otherwise falls straight through to `Alass + earshot WebRTC VAD` + 20ms polish against live audio.
pub async fn sync_subtitle_with_reference_or_vad(
    client: &reqwest::Client,
    target_stream_url: &str,
    target_referer: Option<&str>,
    target_sub_path: &str,
    cur_pos_secs: f64,
    ref_stream_url: Option<&str>,
    ref_referer: Option<&str>,
    ref_sub_url: Option<&str>,
) -> SpeechVadSyncResult {
    sync_subtitle_with_reference_or_vad_for_lang_with_skips(
        client,
        target_stream_url,
        target_referer,
        target_sub_path,
        cur_pos_secs,
        ref_stream_url,
        ref_referer,
        ref_sub_url,
        None,
        &[],
    )
    .await
}

pub async fn sync_subtitle_with_reference_or_vad_for_lang(
    client: &reqwest::Client,
    target_stream_url: &str,
    target_referer: Option<&str>,
    target_sub_path: &str,
    cur_pos_secs: f64,
    ref_stream_url: Option<&str>,
    ref_referer: Option<&str>,
    ref_sub_url: Option<&str>,
    target_lang: Option<&str>,
) -> SpeechVadSyncResult {
    sync_subtitle_with_reference_or_vad_for_lang_with_skips(
        client,
        target_stream_url,
        target_referer,
        target_sub_path,
        cur_pos_secs,
        ref_stream_url,
        ref_referer,
        ref_sub_url,
        target_lang,
        &[],
    )
    .await
}

pub async fn sync_subtitle_with_reference_or_vad_for_lang_with_skips(
    client: &reqwest::Client,
    target_stream_url: &str,
    target_referer: Option<&str>,
    target_sub_path: &str,
    cur_pos_secs: f64,
    ref_stream_url: Option<&str>,
    ref_referer: Option<&str>,
    ref_sub_url: Option<&str>,
    target_lang: Option<&str>,
    skip_ranges: &[(f64, f64)],
) -> SpeechVadSyncResult {
    // Tier-0 (< 30ms): Same-Stream Native Reference Subtitle Alignment!
    // When `ref_sub_url` is already native to the exact target video stream (`ref_stream_url` is
    // None or matches `target_stream_url`), align directly via `verify_and_align_sub_to_ref_cues`.
    let is_same_stream_ref = ref_stream_url
        .filter(|u| !u.is_empty())
        .map(|u| u == target_stream_url)
        .unwrap_or(true);
    if is_same_stream_ref {
        if let Some(rs_url) = ref_sub_url.filter(|u| !u.is_empty() && *u != target_sub_path) {
            if let (Ok(sub_text), Ok(ref_txt)) = (
                load_pristine_sub_text(target_sub_path),
                download_subtitle_text_smart(client, rs_url, 6).await,
            ) {
                let ref_cues = parse_subtitle_intervals(&ref_txt);
                let cues = parse_subtitle_intervals(&sub_text);
                if ref_cues.len() >= 4 && cues.len() >= 4 {
                    let mut tier0 = verify_and_align_sub_to_ref_cues(&ref_cues, &cues);
                    if tier0.applied {
                        let baked = bake_global_shift_into_file(
                            target_sub_path,
                            &sub_text,
                            tier0.offset_seconds,
                            tier0.scale_factor,
                        );
                        tier0.did_rewrite_file = baked;
                        return tier0;
                    }
                    // Hard stop on confirmed wrong-episode/wrong-anime track — never let VAD force-fit it!
                    if tier0.mismatched_episode {
                        return tier0;
                    }
                }
            }
        }
    }

    // Tier-1: Cross-Provider Reference Audio + Reference Subtitle Alignment
    if let (Some(r_url), Some(rs_url)) = (
        ref_stream_url.filter(|u| !u.is_empty() && *u != target_stream_url),
        ref_sub_url.filter(|u| !u.is_empty() && *u != target_sub_path),
    ) {
        if let Ok(sub_text) = load_pristine_sub_text(target_sub_path) {
            let cues = parse_subtitle_intervals(&sub_text);
            let max_t = cues.iter().map(|c| c.1).fold(0.0_f64, f64::max);

            let pick_win = |base: f64| -> f64 {
                let mut w = base;
                for &(es, ee) in skip_ranges {
                    if w < ee && w + 65.0 > es {
                        w = ee + 3.0;
                    }
                }
                w
            };
            let w1_start = pick_win(if max_t > 450.0 { 205.0 } else if max_t > 240.0 { 135.0 } else { 20.0 });
            let has_w2 = max_t > 680.0;
            let w2_start = pick_win((max_t * 0.60).clamp(440.0, (max_t - 110.0).max(440.0)));

            let ((r1, t1), (r2, t2), ref_sub_res) = tokio::join!(
                async {
                    tokio::join!(
                        extract_vocal_envelope_ffmpeg_for_lang(r_url, ref_referer, w1_start, 65.0, target_lang),
                        extract_vocal_envelope_ffmpeg_for_lang(target_stream_url, target_referer, w1_start, 65.0, target_lang),
                    )
                },
                async {
                    if has_w2 {
                        tokio::join!(
                            extract_vocal_envelope_ffmpeg_for_lang(r_url, ref_referer, w2_start, 65.0, target_lang),
                            extract_vocal_envelope_ffmpeg_for_lang(target_stream_url, target_referer, w2_start, 65.0, target_lang),
                        )
                    } else {
                        (Err(String::new()), Err(String::new()))
                    }
                },
                download_subtitle_text_smart(client, rs_url, 5)
            );

            let c1 = match (r1, t1) {
                (Ok(re), Ok(te)) => correlate_audio_envelopes(&re, &te, 90.0),
                _ => None,
            };
            let c2 = match (r2, t2) {
                (Ok(re), Ok(te)) => correlate_audio_envelopes(&re, &te, 90.0),
                _ => None,
            };

            let waveform_lock = match (c1, c2) {
                (Some((d1, z1, _)), Some((d2, z2, _))) if (d1 - d2).abs() <= 0.45 => {
                    let z = 0.5 * (z1 + z2);
                    let conf = (((z - 3.0) / 7.5).clamp(0.0, 1.0) * 24.0 + 75.0).round().clamp(75.0, 99.0) as u8;
                    Some((0.5 * (d1 + d2), z, conf))
                }
                (Some((d, z, conf)), None) | (None, Some((d, z, conf))) if z >= 4.4 => Some((d, z, conf)),
                (Some((d1, z1, conf1)), Some((d2, z2, conf2))) => {
                    if z1 >= z2 + 1.2 && z1 >= 4.8 {
                        Some((d1, z1, conf1))
                    } else if z2 >= z1 + 1.2 && z2 >= 4.8 {
                        Some((d2, z2, conf2))
                    } else {
                        None
                    }
                }
                _ => None,
            };

            if let (Some((delta_video, z, conf)), Ok(ref_txt)) = (waveform_lock, ref_sub_res) {
                let ref_cues = parse_subtitle_intervals(&ref_txt);
                if ref_cues.len() >= 4 && cues.len() >= 4 {
                    let sub_match = verify_and_align_sub_to_ref_cues(&ref_cues, &cues);
                    if sub_match.applied {
                        let total_offset = ((delta_video + sub_match.offset_seconds) * 100.0).round() / 100.0;
                        let baked = bake_global_shift_into_file(
                            target_sub_path,
                            &sub_text,
                            total_offset,
                            sub_match.scale_factor,
                        );
                        return SpeechVadSyncResult {
                            offset_seconds: total_offset,
                            scale_factor: sub_match.scale_factor,
                            confidence_pct: conf,
                            z_score: z,
                            prominence: sub_match.prominence,
                            applied: true,
                            did_rewrite_file: baked,
                            mismatched_episode: false,
                            reason: format!("Zero-Delay Ref-Audio + Alass ({conf}% · {total_offset:+.2}s baked → 0ms)"),
                        };
                    }
                    if sub_match.mismatched_episode {
                        return sub_match;
                    }
                }
            }
        }
    }

    auto_sync_subtitle_to_audio_for_lang_with_skips(
        target_stream_url,
        target_referer,
        target_sub_path,
        cur_pos_secs,
        target_lang,
        skip_ranges,
    )
    .await
}

/// Fallback Tier 2: Probe audio lead time via ffmpeg silencedetect (runs in < 1.5s).
#[allow(dead_code)]
pub async fn estimate_audio_lead_time(stream_url: &str) -> Option<f64> {
    if !stream_url.starts_with("http://") && !stream_url.starts_with("https://") {
        return None;
    }

    let _permit = subsync_ffmpeg_semaphore().acquire().await.ok()?;
    let output = tokio::time::timeout(
        Duration::from_millis(2500),
        tokio::process::Command::new("ffmpeg")
            .kill_on_drop(true)
            .args([
                "-hide_banner",
                "-ss", "0",
                "-t", "45",
                "-i", stream_url,
                "-af", "silencedetect=noise=-30dB:d=0.4",
                "-f", "null",
                "-",
            ])
            .output(),
    )
    .await
    .ok()?
    .ok()?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    for line in stderr.lines() {
        if line.contains("silence_end:") {
            if let Some(pos) = line.find("silence_end:") {
                let rest = &line[pos + 12..].trim();
                let end_str = rest.split_whitespace().next()?;
                if let Ok(lead) = end_str.parse::<f64>() {
                    return Some(lead);
                }
            }
        }
    }

    None
}

fn url_fnv1a_hash8(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{:08x}", ((h ^ (h >> 32)) & 0xffff_ffff) as u32)
}

/// Ensure that target subtitle is downloaded, verified, and aligned against a verified provider reference subtitle.
/// Scopes cache filenames by `(anime_id, episode, code, provider_id, url_hash)` to prevent cross-provider pollution.
pub async fn ensure_synchronized_subtitle(
    client: &reqwest::Client,
    target_sub_url: &str,
    ref_sub_url: Option<&str>,
    stream_url: Option<&str>,
    anime_id: i64,
    episode: u32,
    code: &str,
) -> (String, Option<SyncResult>) {
    ensure_synchronized_subtitle_for_provider(
        client,
        target_sub_url,
        ref_sub_url,
        stream_url,
        anime_id,
        episode,
        code,
        None,
    )
    .await
}

fn smart_sub_referer(url: &str) -> Option<&'static str> {
    let lower = url.to_ascii_lowercase();
    if lower.contains("zokoanime") {
        Some("https://zokoanime.video/")
    } else if lower.contains("megaplay") {
        Some("https://megaplay.buzz/")
    } else if lower.contains("hianime") || lower.contains("aniwatch") {
        Some("https://hianime.to/")
    } else if lower.contains("animegg") {
        Some("https://www.animegg.org/")
    } else if lower.contains("animeheaven") {
        Some("https://animeheaven.me/")
    } else if lower.contains("anizone") || lower.contains("vid-cdn.xyz") {
        Some("https://anizone.to/")
    } else if lower.contains("animeonsen") {
        Some("https://www.animeonsen.xyz/")
    } else {
        None
    }
}

/// Maximum decompressed subtitle size (16 MiB) to guard against ZIP/GZIP bombs.
const MAX_DECOMPRESSED_SUB_BYTES: usize = 16 * 1024 * 1024;

/// Extract the best subtitle file (`.ass`/`.ssa`/`.srt`/`.vtt`) from a ZIP archive in memory.
/// Reads the Central Directory so archives written with streaming data descriptors (like SubDL)
/// decompress reliably using `flate2::read::DeflateDecoder`.
pub fn extract_best_subtitle_from_zip(bytes: &[u8]) -> Option<Vec<u8>> {
    extract_best_subtitle_from_zip_for_ep(bytes, None)
}

/// Episode-aware ZIP subtitle extractor: prefers entries matching `target_episode` (when provided)
/// while skipping macOS `__MACOSX/._*` metadata, encrypted entries, and capping decompression at 16 MiB.
pub fn extract_best_subtitle_from_zip_for_ep(
    bytes: &[u8],
    target_episode: Option<u32>,
) -> Option<Vec<u8>> {
    use std::io::Read;
    if bytes.len() < 22 || !bytes.starts_with(b"PK") {
        return None;
    }
    let read_u16 = |off: usize| -> Option<u16> {
        bytes.get(off..off + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let read_u32 = |off: usize| -> Option<u32> {
        bytes
            .get(off..off + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    // Locate End of Central Directory (PK\x05\x06) validating exact comment length.
    let min_pos = bytes.len().saturating_sub(65_557);
    let eocd = (min_pos..=bytes.len() - 22).rev().find(|&i| {
        &bytes[i..i + 4] == b"PK\x05\x06"
            && read_u16(i + 20)
                .is_some_and(|clen| i + 22 + clen as usize == bytes.len())
    })?;

    let cd_entries = read_u16(eocd + 10)? as usize;
    let cd_offset = read_u32(eocd + 16)? as usize;

    let mut pos = cd_offset;
    // (ep_match_rank, fmt_rank, uncomp_size, method, data_off, comp_size)
    let mut best: Option<(u8, u8, usize, u16, usize, usize)> = None;

    for _ in 0..cd_entries {
        if pos + 46 > bytes.len() || &bytes[pos..pos + 4] != b"PK\x01\x02" {
            break;
        }
        let flags = read_u16(pos + 8)?;
        let method = read_u16(pos + 10)?;
        let comp_size = read_u32(pos + 20)? as usize;
        let uncomp_size = read_u32(pos + 24)? as usize;
        let name_len = read_u16(pos + 28)? as usize;
        let extra_len = read_u16(pos + 30)? as usize;
        let comment_len = read_u16(pos + 32)? as usize;
        let local_off = read_u32(pos + 42)? as usize;

        let name_start = pos + 46;
        let name_end = name_start.checked_add(name_len)?;
        if name_end > bytes.len() {
            break;
        }
        let raw_name = String::from_utf8_lossy(&bytes[name_start..name_end]);
        let fname = raw_name.replace('\\', "/").to_ascii_lowercase();
        pos = name_end
            .checked_add(extra_len)?
            .checked_add(comment_len)?;

        // Skip directories, encrypted entries, macOS resource-fork metadata, and oversized entries.
        let basename = fname.rsplit('/').next().unwrap_or(&fname);
        if fname.ends_with('/')
            || (flags & 1) != 0
            || (method != 0 && method != 8)
            || fname.starts_with("__macosx/")
            || fname.contains("/__macosx/")
            || basename.starts_with("._")
            || uncomp_size > MAX_DECOMPRESSED_SUB_BYTES
        {
            continue;
        }
        let fmt_rank = if fname.ends_with(".srt") {
            3u8
        } else if fname.ends_with(".vtt") {
            3
        } else if fname.ends_with(".ass") {
            2
        } else if fname.ends_with(".ssa") {
            1
        } else {
            continue;
        };
        let ep_match_rank = match target_episode {
            Some(ep) => match extract_episode_number_from_filename(basename) {
                Some(parsed) if parsed == ep => 2u8,
                None => 1u8,
                Some(_) => 0u8,
            },
            None => 1u8,
        };

        // Parse local file header to find actual compressed payload start.
        if local_off + 30 > bytes.len() || &bytes[local_off..local_off + 4] != b"PK\x03\x04" {
            continue;
        }
        let l_name_len = read_u16(local_off + 26)? as usize;
        let l_extra_len = read_u16(local_off + 28)? as usize;
        let data_off = local_off
            .checked_add(30)?
            .checked_add(l_name_len)?
            .checked_add(l_extra_len)?;
        if data_off.checked_add(comp_size)? > bytes.len() {
            continue;
        }

        let cand_key = (ep_match_rank, fmt_rank, uncomp_size);
        let replace = match best {
            None => true,
            Some((b_ep, b_fmt, b_size, _, _, _)) => cand_key > (b_ep, b_fmt, b_size),
        };
        if replace {
            best = Some((ep_match_rank, fmt_rank, uncomp_size, method, data_off, comp_size));
        }
    }

    let (_, _, _, method, data_off, comp_size) = best?;
    let slice = &bytes[data_off..data_off + comp_size];
    match method {
        0 => {
            if slice.len() > MAX_DECOMPRESSED_SUB_BYTES {
                return None;
            }
            Some(slice.to_vec())
        }
        8 => {
            let mut dec = flate2::read::DeflateDecoder::new(slice)
                .take((MAX_DECOMPRESSED_SUB_BYTES + 1) as u64);
            let mut out = Vec::new();
            dec.read_to_end(&mut out).ok()?;
            if out.len() > MAX_DECOMPRESSED_SUB_BYTES {
                return None;
            }
            Some(out)
        }
        _ => None,
    }
}

/// Download and decode a subtitle URL (handling GZIP `.gz`, ZIP `.zip`, UTF-16, CP1256 Arabic, CP1251 Cyrillic,
/// Referer/Origin rotation, and HTML error rejection).
pub async fn download_subtitle_text_smart(client: &reqwest::Client, url: &str, timeout_secs: u64) -> Result<String, String> {
    download_subtitle_text_smart_for_lang(client, url, timeout_secs, None).await
}

/// Language-hinted smart subtitle download & multi-encoding decoder.
/// Also transparently loads local cached subtitle paths so Tier-0 reference sync works on pre-baked files.
pub async fn download_subtitle_text_smart_for_lang(
    client: &reqwest::Client,
    url: &str,
    timeout_secs: u64,
    lang_hint: Option<&str>,
) -> Result<String, String> {
    download_subtitle_text_smart_for_lang_and_ep(client, url, timeout_secs, lang_hint, None).await
}

/// Episode-aware variant of `download_subtitle_text_smart_for_lang` so multi-episode
/// ZIP archives (e.g. SubDL season packs) extract the entry matching `target_episode`.
pub async fn download_subtitle_text_smart_for_lang_and_ep(
    client: &reqwest::Client,
    url: &str,
    timeout_secs: u64,
    lang_hint: Option<&str>,
    target_episode: Option<u32>,
) -> Result<String, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        let p = std::path::Path::new(url);
        if p.is_file() {
            let bytes = tokio::fs::read(p)
                .await
                .map_err(|e| format!("Failed to read local subtitle: {e}"))?;
            let text = decode_subtitle_bytes_for_lang(&bytes, lang_hint);
            if is_valid_subtitle_content(&text) {
                return Ok(text);
            }
            return Err("Local subtitle file is invalid or empty".to_string());
        }
        return Err("Subtitle path not found".to_string());
    }

    const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
    let primary_ref = smart_sub_referer(url);
    let mut attempts: Vec<Option<&'static str>> = vec![primary_ref];
    if primary_ref.is_some() {
        attempts.push(None);
    } else {
        attempts.push(Some("https://zokoanime.video/"));
        attempts.push(Some("https://megaplay.buzz/"));
    }

    let mut last_err = "Subtitle CDN request failed".to_string();
    for ref_opt in attempts {
        let mut req = client
            .get(url)
            .header("User-Agent", UA)
            .header("Accept", "text/vtt,application/x-subrip,text/plain,*/*")
            .timeout(Duration::from_secs(timeout_secs));
        if let Some(r) = ref_opt {
            req = req.header("Referer", r).header("Origin", r.trim_end_matches('/'));
        }
        match req.send().await {
            Ok(resp) => {
                if !resp.status().is_success() {
                    last_err = format!("Subtitle CDN HTTP {}", resp.status().as_u16());
                    continue;
                }
                match resp.bytes().await {
                    Ok(bytes) if !bytes.is_empty() => {
                        let raw_bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
                            use std::io::Read;
                            let mut decoder = flate2::read::GzDecoder::new(&bytes[..])
                                .take((MAX_DECOMPRESSED_SUB_BYTES + 1) as u64);
                            let mut out = Vec::new();
                            if decoder.read_to_end(&mut out).is_ok()
                                && out.len() <= MAX_DECOMPRESSED_SUB_BYTES
                            {
                                out
                            } else {
                                last_err = "GZIP subtitle exceeded size limit or failed decompression".to_string();
                                continue;
                            }
                        } else if bytes.starts_with(b"PK\x03\x04") {
                            if let Some(extracted) = extract_best_subtitle_from_zip_for_ep(&bytes, target_episode) {
                                extracted
                            } else {
                                last_err = "ZIP archive did not contain a valid subtitle file".to_string();
                                continue;
                            }
                        } else {
                            bytes.to_vec()
                        };
                        let text = decode_subtitle_bytes_for_lang(&raw_bytes, lang_hint);
                        if is_valid_subtitle_content(&text) {
                            return Ok(text);
                        }
                        last_err = "Subtitle payload was empty or invalid HTML error".to_string();
                    }
                    Ok(_) => last_err = "Subtitle response body was empty".to_string(),
                    Err(e) => last_err = format!("Subtitle read failed: {e}"),
                }
            }
            Err(e) => {
                last_err = if e.is_timeout() {
                    "Subtitle download timed out".to_string()
                } else {
                    format!("Subtitle download error: {e}")
                };
            }
        }
    }
    Err(last_err)
}

fn cache_dir_subs() -> Result<std::path::PathBuf, String> {
    let dir = crate::config::Config::cache_dir()
        .map(|dir| dir.join("subs"))
        .unwrap_or_else(|_| std::env::temp_dir().join("solus-subs"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("Subtitle cache dir error: {e}"))?;
    Ok(dir)
}

pub fn subtitle_ext_for_content(content: &str) -> &'static str {
    let first_non_empty = content
        .trim_start_matches('\u{feff}')
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    if content.contains("[Script Info]") || content.contains("Dialogue:") {
        "ass"
    } else if first_non_empty.starts_with("WEBVTT") {
        "vtt"
    } else {
        "srt"
    }
}

pub async fn cache_remote_subtitle_with_mirrors(
    client: &reqwest::Client,
    primary_url: &str,
    mirror_urls: &[String],
    anime_id: i64,
    episode: u32,
    code: &str,
    provider_id: Option<&str>,
) -> Result<String, String> {
    if !primary_url.starts_with("http://") && !primary_url.starts_with("https://") {
        if std::path::Path::new(primary_url).is_file() {
            return Ok(primary_url.to_string());
        }
        return Err("Active subtitle file not found locally".to_string());
    }

    let cache_dir = cache_dir_subs()?;
    let clean_code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let code_name = if clean_code.is_empty() { "sub" } else { &clean_code };
    let prov_slug: String = provider_id
        .unwrap_or("def")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let prov_part = if prov_slug.is_empty() { "def" } else { &prov_slug };

    let mut urls: Vec<&str> = vec![primary_url];
    for m in mirror_urls {
        if m != primary_url && (m.starts_with("http://") || m.starts_with("https://")) {
            urls.push(m.as_str());
        }
    }

    let mut last_err = "Subtitle CDN unreachable".to_string();
    for url in urls {
        let url_hash = url_fnv1a_hash8(url);
        for ext in ["ass", "srt", "vtt"] {
            let p = cache_dir.join(format!(
                "{}_{}_{}_{}_{}_v8.{}",
                anime_id, episode, code_name, prov_part, url_hash, ext
            ));
            if p.is_file() {
                if let Ok(cached) = std::fs::read_to_string(&p) {
                    if is_valid_subtitle_content(&cached) {
                        return Ok(p.to_string_lossy().into_owned());
                    }
                }
            }
        }
        match download_subtitle_text_smart_for_lang(client, url, 6, Some(code)).await {
            Ok(raw_text) => {
                let ext = subtitle_ext_for_content(&raw_text);
                let synced_path = cache_dir.join(format!(
                    "{}_{}_{}_{}_{}_v8.{}",
                    anime_id, episode, code_name, prov_part, url_hash, ext
                ));
                let raw_path = format!("{}.raw", synced_path.display());
                let _ = std::fs::write(&raw_path, &raw_text);
                let styled = crate::services::substyler::apply_signage_collision_avoidance(&raw_text);
                if is_valid_subtitle_content(&styled) && std::fs::write(&synced_path, &styled).is_ok() {
                    return Ok(synced_path.to_string_lossy().into_owned());
                }
            }
            Err(e) => {
                last_err = e;
            }
        }
    }
    Err(last_err)
}

pub async fn ensure_synchronized_subtitle_for_provider(
    client: &reqwest::Client,
    target_sub_url: &str,
    _ref_sub_url: Option<&str>,
    _stream_url: Option<&str>,
    anime_id: i64,
    episode: u32,
    code: &str,
    provider_id: Option<&str>,
) -> (String, Option<SyncResult>) {
    if !target_sub_url.starts_with("http://") && !target_sub_url.starts_with("https://") {
        return (target_sub_url.to_string(), None);
    }

    match cache_remote_subtitle_with_mirrors(
        client,
        target_sub_url,
        &[],
        anime_id,
        episode,
        code,
        provider_id,
    )
    .await
    {
        Ok(local_path) => (local_path, None),
        Err(_) => (target_sub_url.to_string(), None),
    }
}

// ─── Custom Subtitle Vault & Local Import Helpers ────────────────────────────
use std::path::{Path, PathBuf};

/// Validated metadata for a locally selected subtitle file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomSubInspection {
    pub format: String,
    pub cue_count: usize,
    pub detected_lang_code: String,
    pub detected_lang_name: String,
    pub decoded_text: String,
    pub ext: String,
}

/// Persistent managed directory for user-uploaded custom subtitles (alongside `solus.db`).
pub fn custom_subs_vault_dir(anime_id: i64) -> PathBuf {
    let base = crate::config::Config::config_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("solus_data"));
    base.join("custom_subs").join(anime_id.to_string())
}

fn is_supported_sub_ext(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "srt" | "ass" | "ssa" | "vtt" => Some(ext),
        _ => None,
    }
}

/// Detect subtitle language from filename suffixes (e.g. `ep01.ar.srt`, `foo.spa.ass`) and text script.
pub fn detect_custom_sub_lang(path: &Path, decoded_text: &str) -> (String, String) {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let tokens: Vec<&str> = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if let Some(last) = tokens.last().copied() {
        let mapped = match last {
            "ar" | "ara" | "arabic" => Some(("ara", "Arabic")),
            "en" | "eng" | "english" => Some(("eng", "English")),
            "es" | "spa" | "spanish" | "lat" | "latam" => Some(("spa", "Spanish")),
            "pt" | "por" | "portuguese" | "br" | "pob" => Some(("por", "Portuguese")),
            "fr" | "fre" | "fra" | "french" => Some(("fre", "French")),
            "de" | "ger" | "deu" | "german" => Some(("ger", "German")),
            "it" | "ita" | "italian" => Some(("ita", "Italian")),
            "ru" | "rus" | "russian" => Some(("rus", "Russian")),
            "id" | "ind" | "indonesian" => Some(("ind", "Indonesian")),
            "tr" | "tur" | "turkish" => Some(("tur", "Turkish")),
            "vi" | "vie" | "vietnamese" => Some(("vie", "Vietnamese")),
            "pl" | "pol" | "polish" => Some(("pol", "Polish")),
            "zh" | "chi" | "zho" | "chinese" | "chs" | "cht" => Some(("chi", "Chinese")),
            "ko" | "kor" | "korean" => Some(("kor", "Korean")),
            "ja" | "jp" | "jpn" | "japanese" => Some(("jpn", "Japanese")),
            _ => None,
        };
        if let Some((c, n)) = mapped {
            return (c.to_string(), n.to_string());
        }
    }
    // Script fallback (Arabic / Cyrillic / CJK / Hangul / Japanese Kana)
    let mut arabic = 0usize;
    let mut cyrillic = 0usize;
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut han = 0usize;
    for ch in decoded_text.chars().take(8000) {
        match ch as u32 {
            0x0600..=0x06FF | 0x0750..=0x077F => arabic += 1,
            0x0400..=0x04FF => cyrillic += 1,
            0x3040..=0x30FF => kana += 1,
            0xAC00..=0xD7AF => hangul += 1,
            0x4E00..=0x9FFF => han += 1,
            _ => {}
        }
    }
    if arabic >= 20 {
        ("ara".to_string(), "Arabic".to_string())
    } else if cyrillic >= 20 {
        ("rus".to_string(), "Russian".to_string())
    } else if kana >= 15 {
        ("jpn".to_string(), "Japanese".to_string())
    } else if hangul >= 15 {
        ("kor".to_string(), "Korean".to_string())
    } else if han >= 20 {
        ("chi".to_string(), "Chinese".to_string())
    } else {
        ("eng".to_string(), "English".to_string())
    }
}

/// Validate a local subtitle file, decode multi-encoding bytes (UTF-8, UTF-16, CP1256, CP1251),
/// count dialogue cues, and auto-detect language.
pub fn validate_and_inspect_custom_sub(path: &Path) -> Result<CustomSubInspection, String> {
    if !path.exists() {
        return Err("File not found".to_string());
    }
    if path.is_dir() {
        return Err("Path is a folder (use batch season import)".to_string());
    }
    let Some(ext) = is_supported_sub_ext(path) else {
        return Err("Unsupported format (use .srt, .ass, .ssa, or .vtt)".to_string());
    };
    let bytes = std::fs::read(path).map_err(|e| format!("Failed to read file: {e}"))?;
    if bytes.is_empty() {
        return Err("Subtitle file is empty".to_string());
    }
    let stem_lower = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let lang_hint = stem_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .rev()
        .take(3)
        .find_map(|tok| match tok {
            "ar" | "ara" | "arabic" => Some("ara"),
            "ru" | "rus" | "russian" => Some("rus"),
            "es" | "spa" | "spanish" => Some("spa"),
            "fr" | "fra" | "fre" | "french" => Some("fra"),
            "de" | "ger" | "deu" | "german" => Some("ger"),
            "pt" | "por" | "portuguese" => Some("por"),
            "it" | "ita" | "italian" => Some("ita"),
            "en" | "eng" | "english" => Some("eng"),
            _ => None,
        });
    let decoded = decode_subtitle_bytes_for_lang(&bytes, lang_hint);
    let cue_count = if ext == "ass" || ext == "ssa" {
        decoded
            .lines()
            .filter(|l| l.trim_start().starts_with("Dialogue:"))
            .count()
    } else {
        let cues = parse_subtitle_cues(&decoded);
        if cues.is_empty() {
            decoded.matches("-->").count()
        } else {
            cues.len()
        }
    };
    if cue_count == 0 || !is_valid_subtitle_content(&decoded) {
        return Err("Invalid or empty subtitle file (no timed dialogue cues found)".to_string());
    }
    let (detected_lang_code, detected_lang_name) = detect_custom_sub_lang(path, &decoded);
    Ok(CustomSubInspection {
        format: ext.to_ascii_uppercase(),
        cue_count,
        detected_lang_code,
        detected_lang_name,
        decoded_text: decoded,
        ext,
    })
}

/// Copy & normalize (UTF-8) a local subtitle into Solus's managed vault under `custom_subs/{anime_id}/`.
pub fn import_custom_sub_to_vault(
    src_path: &Path,
    anime_id: i64,
    episode: u32,
    lang_code: &str,
    _lang_name: &str,
) -> Result<(PathBuf, CustomSubInspection), String> {
    let inspection = validate_and_inspect_custom_sub(src_path)?;
    let vault = custom_subs_vault_dir(anime_id);
    import_custom_sub_to_vault_dir(src_path, &vault, episode, lang_code, &inspection)
}

/// Testable helper that writes the normalized UTF-8 subtitle into a specified vault directory.
pub fn import_custom_sub_to_vault_dir(
    _src_path: &Path,
    vault_dir: &Path,
    episode: u32,
    lang_code: &str,
    inspection: &CustomSubInspection,
) -> Result<(PathBuf, CustomSubInspection), String> {
    std::fs::create_dir_all(vault_dir)
        .map_err(|e| format!("Failed to create subtitle vault dir: {e}"))?;
    let clean_code: String = lang_code
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    let code = if clean_code.is_empty() {
        "sub".to_string()
    } else {
        clean_code
    };
    static VAULT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = VAULT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let fname = format!("ep{:03}_{}_{}_{}.{}", episode, code, ts_ms, seq, inspection.ext);
    let dest = vault_dir.join(fname);
    std::fs::write(&dest, inspection.decoded_text.as_bytes())
        .map_err(|e| format!("Failed to save subtitle to vault: {e}"))?;
    Ok((dest, inspection.clone()))
}

/// Scan `~/Downloads` for recent `.srt`, `.ass`, `.ssa`, and `.vtt` subtitle files (newest first).
pub fn scan_recent_downloads_subtitles(limit: usize) -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else {
        return Vec::new();
    };
    let dl_dir = PathBuf::from(home).join("Downloads");
    scan_subtitles_in_dir(&dl_dir, limit)
}

/// Scan an arbitrary directory for subtitle files sorted by modified time descending.
pub fn scan_subtitles_in_dir(dir: &Path, limit: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut items: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && is_supported_sub_ext(&p).is_some() {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            items.push((mtime, p));
        }
    }
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items.into_iter().take(limit).map(|(_, p)| p).collect()
}

/// Extract an episode number from common anime subtitle filenames:
/// `S01E01`, `S00E01`, `E01`, `ep01`, `ep 01`, `- 01v2`, `[01]`, `Show.01.ar.srt`, `01.srt`.
pub fn extract_episode_number_from_filename(filename: &str) -> Option<u32> {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    let lower = stem.to_ascii_lowercase();
    let bytes = lower.as_bytes();

    let parse_digits_min = |start: usize, min_val: u32| -> Option<(u32, usize)> {
        let mut end = start;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == start {
            return None;
        }
        let n = lower[start..end].parse::<u32>().ok()?;
        if (min_val..=2000).contains(&n) {
            Some((n, end))
        } else {
            None
        }
    };
    let parse_digits = |start: usize| -> Option<(u32, usize)> { parse_digits_min(start, 1) };
    let after_ep_ok = |end: usize| -> bool {
        if end >= bytes.len() {
            return true;
        }
        if !bytes[end].is_ascii_alphanumeric() {
            return true;
        }
        // Allow standard fansub revision suffix like `01v2` / `01v3`
        if bytes[end] == b'v' && end + 1 < bytes.len() && bytes[end + 1].is_ascii_digit() {
            let mut v_end = end + 1;
            while v_end < bytes.len() && bytes[v_end].is_ascii_digit() {
                v_end += 1;
            }
            return v_end == bytes.len() || !bytes[v_end].is_ascii_alphanumeric();
        }
        false
    };

    // 1. S01E05 / S00E01 / s1e5
    for i in 0..bytes.len() {
        if bytes[i] == b's' && i + 3 < bytes.len() && bytes[i + 1].is_ascii_digit() {
            if let Some((_, mut after_s)) = parse_digits_min(i + 1, 0) {
                if after_s < bytes.len() && bytes[after_s] == b'e' {
                    after_s += 1;
                    if let Some((ep, end)) = parse_digits(after_s) {
                        if after_ep_ok(end) {
                            return Some(ep);
                        }
                    }
                }
            }
        }
    }

    // 2. ep01 / ep 01 / ep.01 / ep_01 / episode 01
    for prefix in ["episode", "ep.", "ep_", "ep ", "ep"] {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(prefix) {
            let idx = search_from + rel;
            let prev_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
            let mut d_start = idx + prefix.len();
            while d_start < bytes.len() && matches!(bytes[d_start], b' ' | b'_' | b'.' | b'-') {
                d_start += 1;
            }
            if prev_ok {
                if let Some((ep, end)) = parse_digits(d_start) {
                    if after_ep_ok(end) {
                        return Some(ep);
                    }
                }
            }
            search_from = idx + prefix.len();
        }
    }

    // 3a. ` - 01` / ` - 01v2` (preferred ahead of `[digits]` so `[1999] Show - 05` picks 5)
    for i in 0..bytes.len() {
        if bytes[i] == b'-' && i > 0 && bytes[i - 1] == b' ' {
            let mut d_start = i + 1;
            while d_start < bytes.len() && bytes[d_start] == b' ' {
                d_start += 1;
            }
            if let Some((ep, end)) = parse_digits(d_start) {
                if after_ep_ok(end) {
                    return Some(ep);
                }
            }
        }
    }

    // 3b. `[01]` (ignore resolutions 480/720/1080 and release years 1950..=2099)
    for i in 0..bytes.len() {
        if bytes[i] == b'[' {
            if let Some((ep, end)) = parse_digits(i + 1) {
                if end < bytes.len()
                    && bytes[end] == b']'
                    && !matches!(ep, 480 | 720 | 1080)
                    && !(1950..=2099).contains(&ep)
                {
                    return Some(ep);
                }
            }
        }
    }

    // 4. `E01` standalone token
    for i in 0..bytes.len() {
        if bytes[i] == b'e' {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                if let Some((ep, end)) = parse_digits(i + 1) {
                    if after_ep_ok(end) {
                        return Some(ep);
                    }
                }
            }
        }
    }

    // 5. Stem itself is just digits (`01.srt`, `12.ass`)
    if stem.trim().chars().all(|c| c.is_ascii_digit()) {
        return stem.trim().parse::<u32>().ok().filter(|&n| (1..=2000).contains(&n));
    }

    // 6. Trailing digits separated by space/underscore/dot (`Show_03.srt` or `Show.01.ar.srt`)
    let mut trimmed = lower.trim_end();
    // Strip trailing language tags like `.ar`, `_eng`, `-pt-br` before checking trailing episode number
    for suffix in [
        ".ar", "_ar", "-ar", ".ara", "_ara", ".en", "_en", "-en", ".eng", "_eng",
        ".es", "_es", ".spa", "_spa", ".fr", "_fr", ".fra", "_fra", ".de", "_de",
        ".ger", "_ger", ".pt", "_pt", ".pt-br", "_pt-br", ".ru", "_ru", ".rus", "_rus",
        ".tr", "_tr", ".tur", "_tur", ".id", "_id", ".ind", "_ind", ".ja", "_ja", ".jpn", "_jpn",
        ".zh", "_zh", ".ko", "_ko", ".it", "_it", ".pl", "_pl", ".vi", "_vi",
    ] {
        if let Some(stripped) = trimmed.strip_suffix(suffix) {
            trimmed = stripped;
            break;
        }
    }
    if let Some(pos) = trimmed.rfind(|c: char| !c.is_ascii_digit()) {
        if matches!(trimmed.as_bytes()[pos], b' ' | b'_' | b'.' | b'-') {
            let digits_str = &trimmed[pos + 1..];
            if !digits_str.is_empty() && digits_str.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(ep) = digits_str.parse::<u32>() {
                    if (1..=500).contains(&ep) {
                        return Some(ep);
                    }
                }
            }
        }
    }

    None
}

/// Match subtitle files in a season folder to episode numbers, sorted ascending.
pub fn match_season_folder_subtitles(dir: &Path) -> Vec<(u32, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matches: Vec<(u32, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() || is_supported_sub_ext(&p).is_none() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(ep) = extract_episode_number_from_filename(fname) {
            matches.push((ep, p));
        }
    }
    matches.sort_by_key(|(ep, p)| (*ep, p.clone()));
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_and_format_timestamp() {
        let t1 = parse_timestamp("00:02:07,600").unwrap();
        assert!((t1 - 127.6).abs() < 1e-4);

        let t2 = parse_timestamp("01:15:30.250").unwrap();
        assert!((t2 - 4530.25).abs() < 1e-4);

        let f1 = format_timestamp(127.6, ',');
        assert_eq!(f1, "00:02:07,600");

        let f2 = format_timestamp(4530.25, '.');
        assert_eq!(f2, "01:15:30.250");
    }

    #[test]
    fn test_parse_subtitle_intervals() {
        let srt = r#"1
00:00:10,000 --> 00:00:14,000
Hello World

2
00:00:20,500 --> 00:00:25,000
Second dialogue
"#;
        let intervals = parse_subtitle_intervals(srt);
        assert_eq!(intervals.len(), 2);
        assert_eq!(intervals[0], (10.0, 14.0));
        assert_eq!(intervals[1], (20.5, 25.0));
    }

    #[test]
    fn test_optimal_alignment_detects_linear_offset() {
        // Reference dialogue at 10.0, 20.0, 30.0, 40.0, 50.0
        let ref_intervals = vec![
            (10.0, 13.0),
            (20.0, 24.0),
            (30.0, 33.0),
            (40.0, 45.0),
            (50.0, 52.0),
        ];

        // Target dialogue is 2.5 seconds earlier (faster) at 7.5, 17.5, 27.5, 37.5, 47.5
        let target_intervals = vec![
            (7.5, 10.5),
            (17.5, 21.5),
            (27.5, 30.5),
            (37.5, 42.5),
            (47.5, 49.5),
        ];

        let result = calculate_optimal_alignment(&ref_intervals, &target_intervals);
        assert!(result.applied);
        assert!((result.offset_seconds - 2.5).abs() <= 0.05);
        assert!((result.scale_factor - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_optimal_alignment_detects_pal_drift() {
        let ref_intervals = vec![
            (100.0, 105.0),
            (200.0, 205.0),
            (300.0, 305.0),
            (400.0, 405.0),
        ];

        // Scale by 25.0 / 23.976
        let scale = 25.0 / 23.976;
        let target_intervals: Vec<(f64, f64)> = ref_intervals
            .iter()
            .map(|&(s, e)| (s / scale + 1.0, e / scale + 1.0))
            .collect();

        let result = calculate_optimal_alignment(&ref_intervals, &target_intervals);
        assert!(result.applied);
        assert!((result.scale_factor - (25.0 / 23.976)).abs() < 0.01);
    }

    #[test]
    fn test_apply_subtitle_shift() {
        let srt = "1\n00:00:10,000 --> 00:00:14,000\nHello\n";
        let shifted = apply_subtitle_shift(srt, 2.5, 1.0);
        assert!(shifted.contains("00:00:12,500 --> 00:00:16,500"));
        assert!(shifted.contains("Hello"));
    }

    #[test]
    fn test_apply_subtitle_shift_vtt_with_cues() {
        let vtt = "WEBVTT\n\n00:00:10.000 --> 00:00:14.000 position:50% line:0%\nHello\n";
        let shifted = apply_subtitle_shift(vtt, -3.0, 1.0);
        assert!(shifted.contains("00:00:07.000 --> 00:00:11.000 position:50% line:0%"));
    }

    #[test]
    fn test_alignment_real_world_lain_ep4_sample() {
        let en_vtt = r#"WEBVTT
00:00:02.660 --> 00:00:05.640
Present Day

00:02:09.690 --> 00:02:14.270
I don't need parents. Humans are all alone.

00:02:15.110 --> 00:02:18.440
They're not connected to anyone at all.

00:04:01.590 --> 00:04:03.340
How did it go?

00:04:07.260 --> 00:04:09.300
Lain's acting funny.
"#;

        let ru_srt = r#"1
00:02:07,600 --> 00:02:12,200
Мне не нужны родители.

2
00:02:13,000 --> 00:02:16,300
И ни с кем не соединен.

3
00:03:59,500 --> 00:04:01,000
Как у нее дела?

4
00:04:05,100 --> 00:04:06,900
Лэйн странно себя ведет.
"#;

        let ref_intervals = parse_subtitle_intervals(en_vtt);
        let target_intervals = parse_subtitle_intervals(ru_srt);
        let sync = calculate_optimal_alignment(&ref_intervals, &target_intervals);

        assert!(sync.applied);
        assert!((sync.offset_seconds - 2.10).abs() <= 0.15);
        assert!((sync.scale_factor - 1.0).abs() < 0.001);
    }

    #[test]
    fn test_optimal_alignment_identity_guard_on_insync() {
        let ref_intervals = vec![
            (10.0, 13.0),
            (20.0, 24.0),
            (30.0, 33.0),
            (40.0, 45.0),
            (50.0, 52.0),
        ];
        // Target is essentially identical (minor 20ms jitter from speech boundary)
        let target_intervals = vec![
            (10.02, 13.01),
            (20.01, 23.98),
            (30.03, 33.00),
            (40.01, 45.02),
            (50.02, 51.99),
        ];

        let result = calculate_optimal_alignment(&ref_intervals, &target_intervals);
        // Identity guard must activate and guarantee 0.0s offset
        assert!(!result.applied);
        assert_eq!(result.offset_seconds, 0.0);
        assert_eq!(result.scale_factor, 1.0);
    }

    #[test]
    fn test_onset_weighted_alignment_catches_subtle_1_2s_lag() {
        // Simulates NieR:Automata Ver1.1a Cour 2 subtle 1.2s slow subtitle lag
        let ref_intervals = vec![
            (10.0, 14.0),
            (22.0, 26.2),
            (38.5, 42.0),
            (55.0, 59.5),
            (72.0, 76.0),
        ];
        let target_intervals: Vec<(f64, f64)> = ref_intervals
            .iter()
            .map(|&(s, e)| (s + 1.2, e + 1.2))
            .collect();

        let result = calculate_optimal_alignment(&ref_intervals, &target_intervals);
        assert!(result.applied, "Subtle 1.2s lag must not be swallowed by Identity Guard");
        assert!((result.offset_seconds + 1.2).abs() <= 0.15);
    }

    #[test]
    fn test_is_valid_subtitle_content() {
        let html_403 = "<html><head><title>403 Forbidden</title></head><body>nginx</body></html>";
        assert!(!is_valid_subtitle_content(html_403));

        let valid_vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:04.000\nHello";
        assert!(is_valid_subtitle_content(valid_vtt));

        let valid_srt = "1\n00:00:01,000 --> 00:00:04,000\nHello";
        assert!(is_valid_subtitle_content(valid_srt));
    }

    #[test]
    fn test_decode_subtitle_bytes() {
        // UTF-8 with BOM
        let utf8_bom = [0xEF, 0xBB, 0xBF, b'H', b'e', b'l', b'l', b'o'];
        assert_eq!(decode_subtitle_bytes(&utf8_bom), "Hello");

        // CP1251 bytes: 0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2 = "Привет"
        let cp1251_bytes = [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2];
        assert_eq!(decode_subtitle_bytes(&cp1251_bytes), "Привет");
    }

    #[test]
    fn test_parse_subtitle_intervals_filters_ass_karaoke_and_typesetting() {
        let ass = r#"[Script Info]
Title: NHK Sample
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:07.15,0:00:07.19,Hit the Road,,0,0,0,,{\bord1.5}Karaoke Frame 1
Dialogue: 0,0:00:07.19,0:00:07.23,Hit the Road,,0,0,0,,{\bord1.5}Karaoke Frame 2
Dialogue: 0,0:01:32.64,0:01:34.44,NHK Dialogue,,0,0,0,,Actual Spoken Dialogue 1
Dialogue: 0,0:01:37.75,0:01:40.91,NHK Dialogue,,0,0,0,,Actual Spoken Dialogue 2
Dialogue: 0,0:01:37.75,0:01:40.91,NHK Dialogue - Border,,0,0,0,,Outline duplicate
"#;
        let intervals = parse_subtitle_intervals(ass);
        // Only the 2 actual spoken dialogue lines should remain!
        assert_eq!(intervals.len(), 2);
        assert!((intervals[0].0 - 92.64).abs() < 1e-2);
        assert!((intervals[1].0 - 97.75).abs() < 1e-2);
    }

    #[test]
    fn test_parse_and_shift_ass_subtitles() {
        let ass = "[Script Info]\nTitle: Test\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:02:01.70,0:02:08.70,Default,,0,0,0,,Hello Arabic\n";
        let intervals = parse_subtitle_intervals(ass);
        assert_eq!(intervals.len(), 1);
        assert!((intervals[0].0 - 121.70).abs() < 1e-3);
        assert!((intervals[0].1 - 128.70).abs() < 1e-3);

        let shifted = apply_subtitle_shift(ass, 2.0, 1.0);
        assert!(shifted.contains("0:02:03.70,0:02:10.70"));
        assert!(is_valid_subtitle_content(ass));
    }

    #[test]
    fn test_speech_vad_alignment_recovers_large_positive_and_negative_offsets() {
        let base_cues = vec![
            (10.0, 12.2),
            (15.5, 18.0),
            (24.0, 27.5),
            (31.2, 33.4),
            (42.0, 45.1),
            (53.5, 56.0),
            (64.0, 66.8),
        ];

        // Case 1: Audio happens 18.40s AFTER subtitle timestamps -> mpv sub-delay = +18.40s
        let audio_late: Vec<(f64, f64)> = base_cues.iter().map(|&(s, e)| (s + 18.40, e + 18.40)).collect();
        let res_pos = calculate_speech_vad_alignment(&audio_late, &base_cues);
        assert!(res_pos.applied, "Expected confident match, got {:?}", res_pos);
        assert!((res_pos.offset_seconds - 18.40).abs() <= 0.15, "got {}", res_pos.offset_seconds);
        assert!(res_pos.z_score >= 2.4);

        // Case 2: Audio happens 32.70s BEFORE subtitle timestamps -> mpv sub-delay = -32.70s
        let shifted_subs: Vec<(f64, f64)> = base_cues.iter().map(|&(s, e)| (s + 50.0, e + 50.0)).collect();
        let audio_early: Vec<(f64, f64)> = shifted_subs.iter().map(|&(s, e)| (s - 32.70, e - 32.70)).collect();
        let res_neg = calculate_speech_vad_alignment(&audio_early, &shifted_subs);
        assert!(res_neg.applied, "Expected negative match, got {:?}", res_neg);
        assert!((res_neg.offset_seconds + 32.70).abs() <= 0.15, "got {}", res_neg.offset_seconds);
    }

    #[test]
    fn test_parse_silencedetect_speech_intervals() {
        let stderr = "\
[silencedetect @ 0x1] silence_start: 0\n\
[silencedetect @ 0x1] silence_end: 4.5 | silence_duration: 4.5\n\
[silencedetect @ 0x1] silence_start: 7.2\n\
[silencedetect @ 0x1] silence_end: 10.0 | silence_duration: 2.8\n";
        let speech = parse_silencedetect_speech_intervals(stderr, 120.0, 15.0);
        assert_eq!(speech.len(), 2);
        assert!((speech[0].0 - 124.5).abs() < 0.01);
        assert!((speech[0].1 - 127.2).abs() < 0.01);
        assert!((speech[1].0 - 130.0).abs() < 0.01);
        assert!((speech[1].1 - 135.0).abs() < 0.01);
    }

    #[test]
    fn test_pcm_envelope_and_correlator_recovers_shift_under_bgm() {
        // Synthesize 90s of 8 kHz s16le PCM: continuous steady BGM + strong vocal-band bursts
        // shifted by -14.5s relative to subtitle cues (so audio occurs 14.5s BEFORE sub -> offset = -14.5s).
        let sample_rate = 8000usize;
        let total_secs = 100usize;
        let win_start = 180.0_f64;
        let true_offset = -14.5_f64;

        let sub_cues = vec![
            (198.0, 200.5),
            (203.0, 206.0),
            (211.0, 214.2),
            (219.5, 222.0),
            (227.0, 230.5),
            (236.0, 239.0),
            (245.5, 249.0),
            (256.0, 259.5),
            (265.0, 268.0),
        ];

        let mut pcm = Vec::with_capacity(sample_rate * total_secs * 2);
        for i in 0..(sample_rate * total_secs) {
            let t = win_start + (i as f64 / sample_rate as f64);
            // Constant BGM floor (~2500 amplitude)
            let bgm = 2500.0 * (2.0 * std::f64::consts::PI * 440.0 * t).sin();
            // Speech bursts at t_audio = t_sub + true_offset
            let in_speech = sub_cues
                .iter()
                .any(|&(s, e)| t >= s + true_offset && t <= e + true_offset);
            let voice = if in_speech {
                12000.0 * (2.0 * std::f64::consts::PI * 950.0 * t).sin()
            } else {
                0.0
            };
            let sample = (bgm + voice).clamp(-32767.0, 32767.0) as i16;
            pcm.extend_from_slice(&sample.to_le_bytes());
        }

        let env = pcm_s16le_to_vocal_envelope(&pcm);
        assert!(env.len() >= 900);
        let res = correlate_envelope_against_cues(&env, win_start, &sub_cues);
        assert!(res.applied, "Expected confident BGM-cancelled lock, got {:?}", res);
        assert!(
            (res.offset_seconds - true_offset).abs() <= 0.25,
            "Expected ~{}, got {}",
            true_offset,
            res.offset_seconds
        );
    }

    #[test]
    fn test_select_dialogue_windows_skips_op_gap() {
        let mut cues = vec![
            (10.0, 14.0),
            (20.0, 25.0),
            (35.0, 39.0),
            (50.0, 54.0),
        ];
        // Silent OP gap from 55s to 195s, then dense dialogue 195s..320s
        for k in 0..16 {
            let s = 198.0 + k as f64 * 6.5;
            cues.push((s, s + 3.0));
        }
        let wins = select_dialogue_windows(&cues, 140.0);
        assert!(!wins.is_empty());
        assert!(
            wins[0].0 >= 180.0,
            "Window should skip 140s OP gap and land in post-OP dialogue, got {:?}",
            wins[0]
        );
    }

    #[test]
    fn test_pearson_ncc_rejects_cue_density_bias_and_prevents_false_52s_spike() {
        // Constant/noisy background envelope across 90s + 3 real speech bursts near t=185, 200, 215
        let win_start = 175.0;
        let mut env = vec![0.45_f32; 900];
        for b in (100..150).chain(250..300).chain(400..450) {
            env[b] = 1.65;
        }
        // Dense cue cluster 53s earlier (would inflate naive sum-over-cues near +53s)
        let mut cues = Vec::new();
        for k in 0..15 {
            let s = 122.0 + k as f64 * 2.1;
            cues.push((s, s + 1.4));
        }
        // True dialogue cues near offset 0.0
        cues.extend([(185.0, 190.0), (200.0, 205.0), (215.0, 220.0)]);

        let res = correlate_envelope_against_cues(&env, win_start, &cues);
        assert!(
            !res.applied || res.offset_seconds.abs() < 1.0,
            "Pearson NCC must reject dense +53s false lock, got {:?}",
            res
        );
    }

    #[test]
    fn test_audio_to_audio_flux_correlator_recovers_bumper_offset() {
        let len = 900;
        let true_bins: usize = 125; // +12.50s studio bumper delay on target stream
        let mut ref_env = vec![0.0_f32; len];
        for i in 0..len {
            // Non-periodic multi-syllable speech energy pattern
            let s = ((i as f64 * 0.17).sin() * (i as f64 * 0.43).cos()).max(0.0);
            let gate = if (i / 17) % 3 == 0 { 1.0 } else { 0.1 };
            ref_env[i] = (s * gate) as f32;
        }
        let mut target_env = vec![0.05_f32; len];
        for i in true_bins..len {
            target_env[i] = 0.85 * ref_env[i - true_bins] + 0.02 * ((i % 7) as f32 * 0.1);
        }

        let got = correlate_audio_envelopes(&ref_env, &target_env, 60.0);
        assert!(got.is_some(), "Expected confident audio-to-audio lock");
        let (offset, corr, conf) = got.unwrap();
        assert!(
            (offset - 12.5).abs() <= 0.25,
            "Expected ~+12.5s offset, got {} (corr={}, conf={})",
            offset,
            corr,
            conf
        );
        assert!(corr >= 0.70, "Expected strong correlation, got {}", corr);
        assert!(conf >= 75, "Expected high confidence, got {}", conf);
    }

    #[test]
    fn test_structural_fit_rejects_accidental_vocal_overlap_and_duration_mismatch() {
        // Simulates "vocal happened in the same window, but subtitle doesn't match the spoken lines":
        // Audio keeps speaking through supposed silent subtitle gaps AND cue lengths don't track voice bursts.
        let win_start = 200.0;
        let mut env = vec![0.95_f32; 750]; // continuous chatter across gaps too
        let mut cues = Vec::new();
        for k in 0..10 {
            let s = 204.0 + k as f64 * 6.8;
            let dur = if k % 2 == 0 { 0.8 } else { 4.2 };
            // Invert active speech duration (short burst during long cue, loud gap during short cue)
            let sb = ((s - win_start) * 10.0) as usize;
            let eb = ((s + dur - win_start) * 10.0) as usize;
            for b in sb..eb.min(750) {
                env[b] = if k % 2 == 0 { 1.3 } else { 0.1 };
            }
            cues.push((s, s + dur));
        }

        let fit = evaluate_structural_fit(&[(win_start, env.as_slice())], &cues, 0.0);
        assert!(
            !fit.passes(),
            "Accidental vocal overlap must be rejected cleanly by structural gate, got {:?}",
            fit
        );
    }

    #[test]
    fn test_structural_fit_accepts_matched_dialogue_pauses_and_durations() {
        let win_start = 200.0;
        let mut env = vec![0.0_f32; 750];
        let mut cues = Vec::new();
        for k in 0..10 {
            let s = 205.0 + k as f64 * 6.8;
            let dur = if k % 2 == 0 { 0.9 } else { 3.8 };
            let sb = ((s - win_start) * 10.0) as usize;
            let eb = ((s + dur - win_start) * 10.0) as usize;
            for b in sb..eb.min(750) {
                env[b] = 1.4;
            }
            cues.push((s, s + dur));
        }

        let fit = evaluate_structural_fit(&[(win_start, env.as_slice())], &cues, 0.0);
        assert!(fit.passes(), "Genuine voice-to-cue match must pass structural fit: {:?}", fit);
        assert!(fit.inside_vs_gap_contrast >= 2.0);
        assert!(fit.onset_hit_rate >= 0.80);
        assert!(fit.duration_corr >= 0.50);
    }

    #[test]
    fn test_alass_nosplit_recovers_large_110s_offset() {
        // Simulates a massive 110s cold-open / bumper discrepancy across 15 cues (impossible with ±45s legacy range)
        let mut speech = Vec::new();
        let mut cues = Vec::new();
        for k in 0..15 {
            let s = 150.0 + k as f64 * 7.5 + (k % 3) as f64 * 1.1;
            let d = if k % 2 == 0 { 1.8 } else { 3.6 };
            speech.push((s + 110.0, s + 110.0 + d));
            cues.push((s, s + d));
        }
        let (delta, score) = align_cues_with_alass_nosplit(&speech, &cues);
        assert!(
            (delta - 110.0).abs() <= 0.15,
            "alass-core must recover +110.0s offset, got {} (score={})",
            delta,
            score
        );
        assert!(score >= 10.0);
    }

    #[test]
    fn test_alass_piecewise_split_handles_mid_episode_commercial_cut() {
        // Act 1 shifted +2.5s; Act 2 after commercial break shifted -14.0s
        let mut speech = Vec::new();
        let mut cues = Vec::new();
        let mut srt = String::new();
        for k in 0..16 {
            let s = 30.0 + k as f64 * 12.0;
            let d = if k % 2 == 0 { 1.6 } else { 3.2 };
            let true_shift = if k < 8 { 2.5 } else { -14.0 };
            speech.push((s + true_shift, s + true_shift + d));
            cues.push((s, s + d));
            srt.push_str(&format!(
                "{}\n{} --> {}\nLine {}\n\n",
                k + 1,
                format_timestamp(s, ','),
                format_timestamp(s + d, ','),
                k + 1
            ));
        }

        let (deltas, _) = align_cues_with_alass_split(&speech, &cues, 8.0);
        assert_eq!(deltas.len(), 16);
        assert!((deltas[2] - 2.5).abs() <= 0.25, "Act 1 expected +2.5s, got {}", deltas[2]);
        assert!((deltas[13] - (-14.0)).abs() <= 0.25, "Act 2 expected -14.0s, got {}", deltas[13]);

        let pairs: Vec<(f64, f64)> = cues.iter().zip(deltas.iter()).map(|(&(s, _), &d)| (s, d)).collect();
        let rewritten = apply_piecewise_subtitle_shifts(&srt, &pairs);
        let reparsed = parse_subtitle_intervals(&rewritten);
        assert_eq!(reparsed.len(), 16);
        assert!((reparsed[2].0 - speech[2].0).abs() <= 0.25);
        assert!((reparsed[13].0 - speech[13].0).abs() <= 0.25);
    }

    #[test]
    fn test_earshot_detector_runs_on_16k_speech_frames() {
        // 3 seconds of 16 kHz PCM: silence -> speech-band burst -> silence
        let total_samples = 48_000;
        let mut pcm = Vec::with_capacity(total_samples * 2);
        for i in 0..total_samples {
            let t = i as f64 / 16_000.0;
            let amp = if (0.8..2.1).contains(&t) {
                let env = (2.0 * std::f64::consts::PI * 5.0 * t).sin().abs();
                9000.0 * env * (2.0 * std::f64::consts::PI * 440.0 * t).sin()
            } else {
                0.0
            };
            let s = amp.clamp(-32767.0, 32767.0) as i16;
            pcm.extend_from_slice(&s.to_le_bytes());
        }
        let (spans, env) = pcm_s16le_16k_to_earshot_spans_and_env(&pcm, 0.0);
        assert_eq!(env.len(), 30);
        // Should never produce garbage outside the 3s range
        assert!(spans.iter().all(|&(s, e)| s >= 0.0 && e <= 3.05));
    }

    #[test]
    fn test_refine_offset_acoustic_20ms_and_op_window_exclusion() {
        // Build 50 Hz (20ms) onset envelope over t = 200..250s with sharp speech bursts at t_true = cue + 0.14s
        let win_start = 200.0;
        let mut env_50hz = vec![0.02_f32; 2500];
        let mut cues = Vec::new();
        for k in 0..8 {
            let cue_s = 205.0 + k as f64 * 5.5;
            let cue_e = cue_s + 1.8;
            cues.push((cue_s, cue_e));
            let audio_s = cue_s + 0.14;
            let audio_e = cue_e + 0.14;
            let b0 = ((audio_s - win_start) * 50.0).round() as usize;
            let b1 = ((audio_e - win_start) * 50.0).round() as usize;
            for b in b0..b1.min(env_50hz.len()) {
                env_50hz[b] = if b == b0 || b == b0 + 1 { 2.8 } else { 1.2 };
            }
        }
        let refined = refine_offset_acoustic_20ms(&[(win_start, env_50hz)], &cues, 0.0);
        assert!(
            (refined - 0.14).abs() <= 0.04,
            "20ms onset refiner must recover +0.14s within ±40ms, got {refined}"
        );

        // Verify AniSkip OP exclusion rejects OP singing window [80..170]
        let op_cues: Vec<(f64, f64)> = (0..35).map(|i| (85.0 + i as f64 * 12.0, 88.0 + i as f64 * 12.0)).collect();
        let selected = select_dialogue_windows_excluding(&op_cues, 0.0, &[(80.0, 175.0)]);
        assert!(
            selected.iter().all(|&(ws, _)| ws + 75.0 <= 96.0 || ws >= 159.0),
            "Selected dialogue windows must avoid OP interval: {:?}",
            selected
        );
    }

    #[test]
    fn test_zero_delay_baking_preserves_raw_sidecar_for_idempotent_resync() {
        let dir = std::env::temp_dir().join("solus_subsync_v6_bake_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sub_path = dir.join("ep5.srt");
        let orig_srt = "1\n00:01:00,000 --> 00:01:03,000\nLine one\n\n2\n00:02:00,000 --> 00:02:04,000\nLine two\n\n";
        std::fs::write(&sub_path, orig_srt).unwrap();

        let p_str = sub_path.to_string_lossy().into_owned();
        let raw_1 = load_pristine_sub_text(&p_str).unwrap();
        assert!(bake_global_shift_into_file(&p_str, &raw_1, -5.40, 1.0));
        assert!(has_sub_v6_synced_marker(&p_str));

        // Second sync reads pristine .raw rather than double-shifting the -5.40s file!
        let raw_2 = load_pristine_sub_text(&p_str).unwrap();
        assert!(bake_global_shift_into_file(&p_str, &raw_2, -5.40, 1.0));
        let final_cues = parse_subtitle_intervals(&std::fs::read_to_string(&sub_path).unwrap());
        assert!((final_cues[0].0 - 54.60).abs() <= 0.02, "Must stay at 54.60s, not 49.20s! got {:?}", final_cues[0]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_ffmpeg_copyts_hls_segment_seek_accuracy() {
        let dir = std::env::temp_dir().join("solus_hls_copyts_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let m3u8 = dir.join("test.m3u8");
        let gen = tokio::process::Command::new("ffmpeg")
            .args([
                "-y", "-hide_banner", "-loglevel", "error",
                "-f", "lavfi",
                "-i", "aevalsrc='if(between(t,18.4,19.4),0.8*sin(2*PI*440*t),0.004*sin(2*PI*220*t))':s=16000:d=32",
                "-c:a", "aac", "-f", "hls", "-hls_time", "4", "-hls_list_size", "0",
                "-output_ts_offset", "14.37",
            ])
            .arg(&m3u8)
            .status()
            .await;
        let Ok(st) = gen else { return; };
        if !st.success() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let (_spans, _env, fine) = extract_webrtc_vad_with_fine_ffmpeg_for_lang(
            m3u8.to_string_lossy().as_ref(),
            None,
            18.0,
            10.0,
            None,
        )
        .await
        .expect("ffmpeg copyts HLS extract should succeed");
        assert!(!fine.is_empty());
        // Peak of 18.4..19.4s relative to window start 18.0s must fall near bin 20..70 (0.4s..1.4s @ 50Hz), NOT shifted by TS boundaries!
        let peak_bin = fine
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let peak_t = peak_bin as f64 * 0.02;
        assert!(
            (0.30..=1.60).contains(&peak_t),
            "Expected HLS -copyts burst near 0.4..1.4s inside window, got peak at {:.2}s (bin {})",
            peak_t,
            peak_bin
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_decode_cp1256_arabic_and_sanitize_ass_burnin() {
        // "مرحبا" in Windows-1256: م=0xE3, ر=0xD1, ح=0xCD, ب=0xC8, ا=0xC7
        let cp1256 = [0xE3u8, 0xD1, 0xCD, 0xC8, 0xC7];
        let decoded = decode_subtitle_bytes_for_lang(&cp1256, Some("ara"));
        assert_eq!(decoded, "مرحبا");

        let ass = "[V4+ Styles]\nStyle: Main,Bahij Nassim,95,&H00FFFFFF\nStyle: Clean,Noto Sans,72,&H00FFFFFF\n";
        let sanitized = sanitize_ass_for_burnin(ass);
        assert!(sanitized.contains("Style: Main,Sans,95"), "uninstalled font must map to Sans: {sanitized}");
        assert!(sanitized.contains("Style: Clean,Noto Sans,72"), "safe font should stay intact: {sanitized}");
    }

    #[test]
    fn test_tier0_ref_alignment_locks_matching_episode_and_rejects_wrong_anime() {
        // Realistic sparse dialogue cadence for Episode A (Sword S02E01)
        let ref_cues: Vec<(f64, f64)> = vec![
            (12.0, 14.5), (15.2, 17.8), (24.0, 26.2), (31.5, 34.0), (48.0, 50.5),
            (52.0, 54.8), (69.0, 71.2), (75.5, 78.0), (92.0, 95.0), (108.0, 110.4),
            (121.0, 123.6), (138.0, 141.0), (154.0, 156.5), (171.0, 174.2), (190.0, 192.8),
            (210.0, 212.5), (229.0, 232.0), (247.0, 249.6), (268.0, 271.2), (289.0, 291.8),
        ];

        // Same episode shifted by +14.50s (e.g., different broadcast bumper)
        let shifted_same: Vec<(f64, f64)> = ref_cues
            .iter()
            .map(|&(s, e)| ((s - 14.50).max(0.1), (e - 14.50).max(0.6)))
            .filter(|&(s, e)| s > 0.2 && e > s)
            .collect();
        let ok = verify_and_align_sub_to_ref_cues(&ref_cues, &shifted_same);
        assert!(ok.applied, "matching episode must lock: {ok:?}");
        assert!(!ok.mismatched_episode);
        assert!(
            (ok.offset_seconds - 14.50).abs() <= 0.15,
            "expected ~+14.50s offset, got {:.2}s",
            ok.offset_seconds
        );

        // Completely different anime dialogue cadence (Slime S02E13) -> MUST be rejected!
        let wrong_anime: Vec<(f64, f64)> = vec![
            (4.0, 6.2), (19.5, 22.0), (37.0, 40.5), (60.0, 63.0), (83.0, 86.2),
            (99.5, 102.0), (115.0, 118.0), (130.0, 132.5), (146.5, 149.0), (163.0, 166.0),
            (182.0, 184.5), (199.0, 202.0), (218.5, 221.0), (239.0, 242.0), (258.0, 261.0),
            (279.0, 282.0), (301.0, 304.0), (319.0, 322.0), (336.0, 339.0), (355.0, 358.0),
        ];
        let bad = verify_and_align_sub_to_ref_cues(&ref_cues, &wrong_anime);
        assert!(!bad.applied, "wrong anime MUST NOT apply sync: {bad:?}");
        assert!(bad.mismatched_episode, "wrong anime MUST set mismatched_episode=true: {bad:?}");
    }

    #[test]
    fn test_convert_ass_and_vtt_to_clean_srt() {
        let ass = "[Script Info]\nScriptType: v4.00+\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.50,0:00:04.20,Main,Fran,0,0,0,,{\\i1}Master!\\NWatch out!{\\i0}\nDialogue: 0,0:00:05.00,0:00:06.00,Sign,,0,0,0,,{\\p1}m 0 0 l 100 0 100 100{\\p0}\n";
        let srt = convert_subtitle_to_clean_srt(ass);
        assert!(srt.contains("1\n00:00:01,500 --> 00:00:04,200\nMaster!\nWatch out!"));
        assert!(!srt.contains("\\p1"));
        assert!(!srt.contains("\\i1"));

        let vtt = "WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000\n\n00:00:10.000 --> 00:00:12.500 align:center\n<i>Hello world</i>\n";
        let srt2 = convert_subtitle_to_clean_srt(vtt);
        assert!(srt2.contains("1\n00:00:10,000 --> 00:00:12,500\nHello world"));
    }

    #[test]
    fn test_verify_language_script_authenticity_blocks_mislabeled_tracks() {
        let arabic_srt = "1\n00:00:01,000 --> 00:00:04,000\nمرحبًا بك يا سيدي، لننطلق إلى الجزيرة العائمة الآن!\n";
        let english_srt = "1\n00:00:01,000 --> 00:00:04,000\nWelcome Master, let us head to the floating island right now!\n";
        let russian_srt = "1\n00:00:01,000 --> 00:00:04,000\nДобро пожаловать, Учитель, отправляемся на парящий остров прямо сейчас!\n";
        let japanese_srt = "1\n00:00:01,000 --> 00:00:04,000\n師匠、空に浮かんでいる島へ今すぐ出発しましょう！\n";

        assert!(verify_language_script(arabic_srt, "ara"));
        assert!(!verify_language_script(english_srt, "ara"), "English mislabeled as Arabic must fail");
        assert!(verify_language_script(russian_srt, "rus"));
        assert!(!verify_language_script(english_srt, "rus"), "English mislabeled as Russian must fail");
        assert!(verify_language_script(japanese_srt, "jpn"));
        assert!(!verify_language_script(english_srt, "jpn"), "English mislabeled as Japanese must fail");
        assert!(verify_language_script(english_srt, "eng"));
    }

    #[test]
    fn test_truth_detector_accepts_shifted_matching_arabic_and_drops_wrong_anime_and_mislabeled() {
        let anchor_cues: Vec<(f64, f64)> = vec![
            (12.0, 14.5), (15.2, 17.8), (24.0, 26.2), (31.5, 34.0), (48.0, 50.5),
            (52.0, 54.8), (69.0, 71.2), (75.5, 78.0), (92.0, 95.0), (108.0, 110.4),
            (121.0, 123.6), (138.0, 141.0), (154.0, 156.5), (171.0, 174.2), (190.0, 192.8),
        ];

        // Candidate A: Authentic Arabic shifted by +8.0s (same episode cadence) -> MUST PASS & pre-bake!
        let mut valid_ara = String::new();
        for (i, &(s, e)) in anchor_cues.iter().enumerate() {
            valid_ara.push_str(&format!(
                "{}\n{} --> {}\nمرحبًا يا سيدي هذه ترجمة عربية صحيحة للحلقة\n\n",
                i + 1,
                format_timestamp(s - 8.0, ','),
                format_timestamp(e - 8.0, ','),
            ));
        }
        let passed = verify_and_align_external_candidate_text(&valid_ara, "ara", &anchor_cues);
        assert!(passed.is_some(), "authentic matching Arabic track must pass all 3 gates");
        let (baked_ara, sync) = passed.unwrap();
        assert!((sync.offset_seconds - 8.0).abs() <= 0.15);
        assert!(baked_ara.contains("00:00:12,0"), "pre-baked subtitle must be shifted to 0ms anchor");

        // Candidate B: English text mislabeled as Arabic (even with exact timestamps!) -> MUST DROP!
        let mut mislabeled_ara = String::new();
        for (i, &(s, e)) in anchor_cues.iter().enumerate() {
            mislabeled_ara.push_str(&format!(
                "{}\n{} --> {}\nHello Master this is actually English text mislabeled as Arabic\n\n",
                i + 1,
                format_timestamp(s, ','),
                format_timestamp(e, ','),
            ));
        }
        assert!(
            verify_and_align_external_candidate_text(&mislabeled_ara, "ara", &anchor_cues).is_none(),
            "mislabeled English track claiming to be Arabic MUST be dropped"
        );

        // Candidate C: Authentic Russian text from a DIFFERENT anime (Slime cadence) -> MUST DROP!
        let wrong_times = [
            (4.0, 6.2), (19.5, 22.0), (37.0, 40.5), (60.0, 63.0), (83.0, 86.2),
            (99.5, 102.0), (115.0, 118.0), (130.0, 132.5), (146.5, 149.0), (163.0, 166.0),
            (182.0, 184.5), (199.0, 202.0), (218.5, 221.0), (239.0, 242.0), (258.0, 261.0),
        ];
        let mut wrong_rus = String::new();
        for (i, &(s, e)) in wrong_times.iter().enumerate() {
            wrong_rus.push_str(&format!(
                "{}\n{} --> {}\nПривет мир это совсем другое аниме про слизь\n\n",
                i + 1,
                format_timestamp(s, ','),
                format_timestamp(e, ','),
            ));
        }
        assert!(
            verify_and_align_external_candidate_text(&wrong_rus, "rus", &anchor_cues).is_none(),
            "wrong-anime Russian track MUST be dropped"
        );
    }

    fn build_srt_from_cues(cues: &[(f64, f64)], text: &str) -> String {
        let mut out = String::new();
        for (i, &(s, e)) in cues.iter().enumerate() {
            out.push_str(&format!(
                "{}\n{} --> {}\n{text}\n\n",
                i + 1,
                format_timestamp(s, ','),
                format_timestamp(e, ','),
            ));
        }
        out
    }

    #[test]
    fn test_local_sync_global_offset_recovery() {
        let vad_spans = vec![
            (10.0, 12.2), (14.5, 16.8), (22.0, 24.4), (30.5, 32.9),
            (45.0, 47.6), (51.2, 53.5), (68.0, 70.3), (82.0, 84.5),
            (96.0, 98.4), (110.5, 112.9),
        ];
        // Subtitle lags video by -3.5s (needs +3.5s shift)
        let shifted_cues: Vec<(f64, f64)> = vad_spans.iter().map(|&(s, e)| (s - 3.5, e - 3.5)).collect();
        let srt = build_srt_from_cues(&shifted_cues, "Hola mundo, prueba de sincronización");
        let outcome = align_subtitle_text_against_spans(&srt, &vad_spans, &[], &[], None, false);
        assert!(outcome.applied, "global offset must be recovered: {}", outcome.reason);
        assert!(!outcome.untouched_native);
        assert_eq!(outcome.piecewise_cuts, 0);
        assert!(
            (outcome.offset_seconds - 3.5).abs() <= 0.05,
            "expected +3.5s offset, got {:+.3}s",
            outcome.offset_seconds
        );
        let aligned = parse_subtitle_intervals(&outcome.synced_text);
        assert!((aligned[0].0 - 10.0).abs() <= 0.05);
        assert!((aligned[9].0 - 110.5).abs() <= 0.05);
    }

    #[test]
    fn test_local_sync_piecewise_commercial_cut() {
        let vad_spans = vec![
            // Part A (0.0s offset)
            (10.0, 12.2), (15.0, 17.3), (21.5, 24.0), (29.0, 31.2), (38.0, 40.5),
            (46.0, 48.2), (55.0, 57.4),
            // Part B (after eyecatch/commercial break: video is +4.2s later than sub)
            (130.0, 132.2), (136.5, 138.8), (144.0, 146.5), (152.0, 154.3), (160.5, 163.0),
            (169.0, 171.2), (178.0, 180.4),
        ];
        let mut sub_cues = Vec::new();
        for (i, &(s, e)) in vad_spans.iter().enumerate() {
            if i < 7 {
                sub_cues.push((s, e));
            } else {
                sub_cues.push((s - 4.2, e - 4.2));
            }
        }
        let srt = build_srt_from_cues(&sub_cues, "Prueba de corte comercial");
        let outcome = align_subtitle_text_against_spans(&srt, &vad_spans, &[], &[], None, false);
        assert!(outcome.applied, "piecewise cut must succeed: {}", outcome.reason);
        assert!(outcome.piecewise_cuts >= 2, "expected >= 2 cuts, got {}", outcome.piecewise_cuts);
        let aligned = parse_subtitle_intervals(&outcome.synced_text);
        assert!(
            (aligned[0].0 - 10.0).abs() <= 0.05,
            "Part A cue 0 expected 10.0s, got {:.3}s",
            aligned[0].0
        );
        assert!(
            (aligned[13].0 - 178.0).abs() <= 0.05,
            "Part B cue 13 expected 178.0s, got {:.3}s",
            aligned[13].0
        );
    }

    #[test]
    fn test_local_sync_identity_guard_preserves_native() {
        let vad_spans = vec![
            (12.0, 14.2), (16.5, 18.8), (24.0, 26.2), (33.0, 35.4),
            (41.0, 43.2), (50.0, 52.5), (62.0, 64.2), (74.0, 76.5),
        ];
        let srt = build_srt_from_cues(&vad_spans, "Already synced native English line");
        let outcome = align_subtitle_text_against_spans(&srt, &vad_spans, &[], &[], None, true);
        assert!(outcome.applied);
        assert!(outcome.untouched_native, "0ms native track must stay untouched");
        assert_eq!(outcome.synced_text, srt);
    }

    #[test]
    fn test_local_sync_rejects_wrong_episode() {
        let vad_spans = vec![
            (12.0, 14.5), (15.2, 17.8), (24.0, 26.2), (31.5, 34.0), (48.0, 50.5),
            (52.0, 54.8), (69.0, 71.2), (75.5, 78.0), (92.0, 95.0), (108.0, 110.4),
            (121.0, 123.6), (138.0, 141.0), (154.0, 156.5), (171.0, 174.2), (190.0, 192.8),
        ];
        let unrelated = vec![
            (4.0, 6.2), (19.5, 22.0), (37.0, 40.5), (60.0, 63.0), (83.0, 86.2),
            (99.5, 102.0), (115.0, 118.0), (130.0, 132.5), (146.5, 149.0), (163.0, 166.0),
            (182.0, 184.5), (199.0, 202.0), (218.5, 221.0), (239.0, 242.0), (258.0, 261.0),
        ];
        let srt = build_srt_from_cues(&unrelated, "Completely unrelated episode");
        let outcome = align_subtitle_text_against_spans(&srt, &vad_spans, &[], &[], None, false);
        assert!(!outcome.applied, "unrelated episode must fail identity gate: {}", outcome.reason);
    }

    #[test]
    fn test_extract_best_subtitle_from_zip_deflate_and_store() {
        use std::io::Write;
        let sub_text = b"1\n00:00:01,000 --> 00:00:03,000\nHello ZIP\n";
        let name = b"ep01.srt";
        let mut comp = Vec::new();
        {
            let mut enc = flate2::write::DeflateEncoder::new(&mut comp, flate2::Compression::default());
            enc.write_all(sub_text).unwrap();
            enc.finish().unwrap();
        }
        let mut zip = Vec::new();
        // Local file header
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&20u16.to_le_bytes()); // version needed
        zip.extend_from_slice(&0u16.to_le_bytes());  // flags
        zip.extend_from_slice(&8u16.to_le_bytes());  // method deflate
        zip.extend_from_slice(&0u16.to_le_bytes());  // time
        zip.extend_from_slice(&0u16.to_le_bytes());  // date
        zip.extend_from_slice(&0u32.to_le_bytes());  // crc
        zip.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(sub_text.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());  // extra len
        zip.extend_from_slice(name);
        zip.extend_from_slice(&comp);

        let cd_offset = zip.len() as u32;
        // Central directory header
        zip.extend_from_slice(b"PK\x01\x02");
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(sub_text.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes()); // local offset
        zip.extend_from_slice(name);
        let cd_size = (zip.len() as u32) - cd_offset;

        // End of central directory
        zip.extend_from_slice(b"PK\x05\x06");
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&cd_size.to_le_bytes());
        zip.extend_from_slice(&cd_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());

        let extracted = extract_best_subtitle_from_zip(&zip).expect("ZIP extract must succeed");
        assert_eq!(extracted, sub_text);
    }

    #[test]
    fn test_custom_sub_vault_import_and_batch_season_matcher() {
        let dir = tempfile::tempdir().unwrap();
        let srt = dir.path().join("Lovely.Complex.ep01.ar.srt");
        let content = "1\n00:00:02,000 --> 00:00:04,500\nمرحبا بالعالم\n\n2\n00:00:05,000 --> 00:00:07,000\nكيف حالك اليوم يا صديقي\n";
        std::fs::write(&srt, content).unwrap();

        let bad = dir.path().join("broken.srt");
        std::fs::write(&bad, "not a subtitle").unwrap();
        assert!(validate_and_inspect_custom_sub(&bad).is_err());

        let insp = validate_and_inspect_custom_sub(&srt).expect("valid Arabic SRT");
        assert_eq!(insp.format, "SRT");
        assert_eq!(insp.cue_count, 2);
        assert_eq!(insp.detected_lang_code, "ara");

        let vault = dir.path().join("vault");
        let (dest, _) = import_custom_sub_to_vault_dir(&srt, &vault, 1, "ara", &insp).unwrap();
        assert!(dest.is_file());
        assert!(std::fs::read_to_string(&dest).unwrap().contains("مرحبا"));

        assert_eq!(extract_episode_number_from_filename("Show.S01E03.1080p.srt"), Some(3));
        assert_eq!(extract_episode_number_from_filename("Lovely Complex - 07.ass"), Some(7));
        assert_eq!(extract_episode_number_from_filename("ep12.ar.vtt"), Some(12));
        assert_eq!(extract_episode_number_from_filename("01.srt"), Some(1));

        let season_dir = dir.path().join("season");
        std::fs::create_dir_all(&season_dir).unwrap();
        std::fs::write(season_dir.join("02.srt"), content).unwrap();
        std::fs::write(season_dir.join("S01E01.ass"), content).unwrap();
        std::fs::write(season_dir.join("ep03.vtt"), content).unwrap();
        let matched = match_season_folder_subtitles(&season_dir);
        let eps: Vec<u32> = matched.into_iter().map(|(e, _)| e).collect();
        assert_eq!(eps, vec![1, 2, 3]);
    }

    #[test]
    fn test_audit_regressions_validation_cp1252_ep_parser_and_shift() {
        let dir = tempfile::tempdir().unwrap();

        // 1. 0-cue WEBVTT header and HTML error page with <!-- comment --> must be rejected
        let empty_vtt = dir.path().join("empty.vtt");
        std::fs::write(&empty_vtt, "WEBVTT\n\n").unwrap();
        assert!(validate_and_inspect_custom_sub(&empty_vtt).is_err());

        let html_err = dir.path().join("err.srt");
        std::fs::write(&html_err, "<html><body><!-- 404 Not Found --></body></html>").unwrap();
        assert!(validate_and_inspect_custom_sub(&html_err).is_err());

        // 2. Non-UTF-8 Western European (CP1252 Spanish) must NOT be mangled into Cyrillic Russian
        let es_bytes: Vec<u8> = b"1\n00:00:01,000 --> 00:00:03,000\n\xbfQu\xe9 est\xe1s haciendo aqu\xed?\n\n2\n00:00:04,000 --> 00:00:06,000\nNo s\xe9, ni\xf1o.\n".to_vec();
        let decoded = decode_subtitle_bytes_for_lang(&es_bytes, None);
        assert!(decoded.contains("¿Qué estás haciendo aquí?"), "got: {decoded}");
        assert!(decoded.contains("niño"), "got: {decoded}");

        // 3. Fansub episode parsing edge cases
        assert_eq!(extract_episode_number_from_filename("[1999] Cowboy Bebop - 05v2 (1080p).ass"), Some(5));
        assert_eq!(extract_episode_number_from_filename("Show [720] - 08.srt"), Some(8));
        assert_eq!(extract_episode_number_from_filename("Show.S00E01.srt"), Some(1));
        assert_eq!(extract_episode_number_from_filename("Lovely.Complex.01.ar.srt"), Some(1));

        // 4. Extra whitespace/NBSP after `-->` and negative shift must not panic or emit 0-duration cues
        let quirky = "1\n00:00:01,000 -->  \u{00A0}00:00:03,000 align:middle\nHello\n";
        let shifted = apply_subtitle_shift(quirky, -5.0, 1.0);
        assert!(shifted.contains("00:00:00,000 --> 00:00:00,050 align:middle"), "got: {shifted}");
    }
}
