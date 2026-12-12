//! Vice250 - mod-menu renderer for the Vulkan implicit layer.
//!
//! Americas/Leonida-style menu drawn with real TTF typography (Rajdhani,
//! bundled through include_bytes!) and a hand-built vector icon set.  The
//! panel is a single FULLY OPAQUE rectangle: every pixel inside the centred
//! panel rect gets alpha = 255 (corners included) and nothing outside the
//! rectangle is written, because the layer performs a direct image copy.
//!
//! Public API (unchanged):  UiState + render(buf, width, height, &state).

use std::cell::RefCell;
use std::collections::HashMap;
use fontdue::{Font, FontSettings};

/// One frame of menu state, owned by the layer (unchanged public API).
pub struct UiState {
    pub cat: usize,
    pub sel: usize,
    pub scroll: usize,
    pub cats: Vec<String>,
    pub items: Vec<String>,
    pub msg: String,
    pub ok: bool,
    pub status: String,
    pub visible: bool,
    pub t_ms: u64,
}

type Rgb = (u8, u8, u8);

// ---------------------------------------------------------------- palette --
const BG: Rgb = (0x14, 0x0A, 0x22);
const HEADER_TOP: Rgb = (0x1C, 0x11, 0x30);
const HEADER_BOT: Rgb = (0x15, 0x0C, 0x22);
const PILL: Rgb = (0x7C, 0x3A, 0xED);
const ACCENT: Rgb = (0x8B, 0x5C, 0xF6);
const HOT: Rgb = (0xD9, 0x46, 0xEF);
const TEXT: Rgb = (0xF5, 0xF3, 0xFF);
const DIM: Rgb = (0xA7, 0x8B, 0xFA);
const HINT: Rgb = (0x6D, 0x28, 0xD9);
const OK: Rgb = (0x34, 0xD3, 0x99);
const ERR: Rgb = (0xF8, 0x71, 0x71);
const DARK: Rgb = (0x14, 0x0A, 0x22);
const TRACK: Rgb = (0x2E, 0x14, 0x50);
const DIVIDER: Rgb = (0x4C, 0x1D, 0x95);
const ROW_TINT: Rgb = (0x18, 0x0D, 0x28);
const WHITE: Rgb = (0xFF, 0xFF, 0xFF);
const LILAC: Rgb = (0xC4, 0xB5, 0xFD);

// ----------------------------------------------------------------- layout --
const PANEL_W: usize = 900;
const PANEL_H: usize = 620;

const HEADER_RULE_Y: i32 = 71;
/// Category tab strip directly under the header band.
const TAB_BAND_Y: f32 = 78.0;
const TAB_BAND_H: f32 = 26.0;
const TAB_GAP: f32 = 8.0;
const TAB_ICON_SMALL: f32 = 14.0;
const TAB_ICON_COMPACT: f32 = 18.0;
const TAB_DIVIDER_Y: i32 = 110;
/// Full-width item list.
const LIST_TOP: i32 = 116;
const ROW_H: i32 = 30;
const VISIBLE_ROWS: i32 = 15;
const FOOTER_Y: i32 = 570;
const FOOTER_MSG_Y: i32 = 574;
const FOOTER_HINT_Y: i32 = 594;

/// Item list geometry (full width: x = 16 .. 884, scrollbar at 888).
const LIST_X: i32 = 16;
const LIST_W: i32 = 868;
const LIST_RIGHT: i32 = LIST_X + LIST_W;
const LIST_ICON_X: i32 = 28;
const LIST_LABEL_X: i32 = 48;
const BADGE_W: i32 = 58;
const BADGE_H: i32 = 20;
const BADGE_RIGHT_PAD: i32 = 10;
const SCROLLBAR_X: i32 = 888;
const SCROLLBAR_W: i32 = 3;

// ------------------------------------------------------------------ canvas --
#[inline]
fn blend_pixel(buf: &mut [u8], x: i32, y: i32, color: Rgb, alpha: u8) {
    if alpha == 0 || x < 0 || y < 0 || x >= PANEL_W as i32 || y >= PANEL_H as i32 {
        return;
    }
    let i = ((y as usize) * PANEL_W + x as usize) * 4;
    let a = alpha as u32;
    let inv = 255 - a;
    // Scratch canvas is BGRA (matches the layer's swapchain pixels).
    buf[i] = ((color.2 as u32 * a + buf[i] as u32 * inv + 127) / 255) as u8;
    buf[i + 1] = ((color.1 as u32 * a + buf[i + 1] as u32 * inv + 127) / 255) as u8;
    buf[i + 2] = ((color.0 as u32 * a + buf[i + 2] as u32 * inv + 127) / 255) as u8;
    buf[i + 3] = 255;
}

fn fill_rect(buf: &mut [u8], x: i32, y: i32, w: i32, h: i32, color: Rgb) {
    fill_rect_a(buf, x, y, w, h, color, 255);
}

fn fill_rect_a(buf: &mut [u8], x: i32, y: i32, w: i32, h: i32, color: Rgb, alpha: u8) {
    if w <= 0 || h <= 0 || alpha == 0 {
        return;
    }
    for py in y..y.saturating_add(h) {
        for px in x..x.saturating_add(w) {
            blend_pixel(buf, px, py, color, alpha);
        }
    }
}

fn lerp_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t + 0.5) as u8;
    (f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

/// Horizontal span of a rounded rectangle for one row.
fn row_span(x0: f32, x1: f32, y0: f32, y1: f32, rr: f32, fy: f32) -> Option<(f32, f32)> {
    if fy <= y0 || fy >= y1 {
        return None;
    }
    let mut inset = 0.0f32;
    if fy < y0 + rr {
        let d = y0 + rr - fy;
        inset = rr - (rr * rr - d * d).max(0.0).sqrt();
    }
    if fy > y1 - rr {
        let d = fy - (y1 - rr);
        inset = inset.max(rr - (rr * rr - d * d).max(0.0).sqrt());
    }
    let l = x0 + inset;
    let r = x1 - inset;
    if r > l {
        Some((l, r))
    } else {
        None
    }
}

fn fill_round_rect(buf: &mut [u8], x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb) {
    fill_round_rect_a(buf, x, y, w, h, r, color, 255);
}

fn fill_round_rect_a(
    buf: &mut [u8],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: Rgb,
    alpha: u8,
) {
    if w <= 0.0 || h <= 0.0 || alpha == 0 {
        return;
    }
    let (x0, y0, x1, y1) = (x, y, x + w, y + h);
    let rr = r.max(0.0).min(w * 0.5).min(h * 0.5);
    let py0 = (y0 - 1.0).floor() as i32;
    let py1 = (y1 + 1.0).ceil() as i32;
    for py in py0..py1 {
        let fy = py as f32 + 0.5;
        if let Some((l, rgt)) = row_span(x0, x1, y0, y1, rr, fy) {
            let px0 = (l - 1.0).floor() as i32;
            let px1 = (rgt + 1.0).ceil() as i32;
            for px in px0..px1 {
                let fx = px as f32 + 0.5;
                let cov = ((fx + 0.5) - l)
                    .clamp(0.0, 1.0)
                    .min((rgt - (fx - 0.5)).clamp(0.0, 1.0));
                if cov > 0.0 {
                    blend_pixel(buf, px, py, color, (cov * alpha as f32 + 0.5) as u8);
                }
            }
        }
    }
}

/// Rounded rectangle filled with a vertical gradient (header band, logo badge).
fn fill_round_rect_grad(
    buf: &mut [u8],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    top: Rgb,
    bottom: Rgb,
) {
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let (x0, y0, x1, y1) = (x, y, x + w, y + h);
    let rr = r.max(0.0).min(w * 0.5).min(h * 0.5);
    let span = (y1 - y0).max(1.0);
    let py0 = (y0 - 1.0).floor() as i32;
    let py1 = (y1 + 1.0).ceil() as i32;
    for py in py0..py1 {
        let fy = py as f32 + 0.5;
        if let Some((l, rgt)) = row_span(x0, x1, y0, y1, rr, fy) {
            let color = lerp_rgb(top, bottom, ((fy - y0) / span).clamp(0.0, 1.0));
            let px0 = (l - 1.0).floor() as i32;
            let px1 = (rgt + 1.0).ceil() as i32;
            for px in px0..px1 {
                let fx = px as f32 + 0.5;
                let cov = ((fx + 0.5) - l)
                    .clamp(0.0, 1.0)
                    .min((rgt - (fx - 0.5)).clamp(0.0, 1.0));
                if cov > 0.0 {
                    blend_pixel(buf, px, py, color, (cov * 255.0 + 0.5) as u8);
                }
            }
        }
    }
}

/// Rounded border outline, anti-aliased with 2x2 supersampling.
#[allow(clippy::too_many_arguments)]
fn stroke_round_rect(
    buf: &mut [u8],
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    thickness: f32,
    color: Rgb,
    alpha: u8,
) {
    if w <= 0.0 || h <= 0.0 || thickness <= 0.0 || alpha == 0 {
        return;
    }
    let (x0, y0, x1, y1) = (x, y, x + w, y + h);
    let rr = r.max(0.0).min(w * 0.5).min(h * 0.5);
    let half = thickness * 0.5;
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;
    let hx = (x1 - x0) * 0.5 - rr;
    let hy = (y1 - y0) * 0.5 - rr;
    let px0 = (x0 - half - 1.0).floor() as i32;
    let px1 = (x1 + half + 1.0).ceil() as i32;
    let py0 = (y0 - half - 1.0).floor() as i32;
    let py1 = (y1 + half + 1.0).ceil() as i32;
    for py in py0..py1 {
        for px in px0..px1 {
            let mut cov = 0.0f32;
            for sy in 0..2 {
                for sx in 0..2 {
                    let fx = px as f32 + 0.25 + sx as f32 * 0.5;
                    let fy = py as f32 + 0.25 + sy as f32 * 0.5;
                    let qx = (fx - cx).abs() - hx;
                    let qy = (fy - cy).abs() - hy;
                    let ox = qx.max(0.0);
                    let oy = qy.max(0.0);
                    let d = (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - rr;
                    cov += (half + 0.5 - d.abs()).clamp(0.0, 1.0);
                }
            }
            let cov = cov * 0.25;
            if cov > 0.002 {
                blend_pixel(buf, px, py, color, (cov * alpha as f32 + 0.5) as u8);
            }
        }
    }
}

fn fill_circle_a(buf: &mut [u8], cx: f32, cy: f32, r: f32, color: Rgb, alpha: u8) {
    if r <= 0.0 || alpha == 0 {
        return;
    }
    let px0 = (cx - r - 1.0).floor() as i32;
    let px1 = (cx + r + 1.0).ceil() as i32;
    let py0 = (cy - r - 1.0).floor() as i32;
    let py1 = (cy + r + 1.0).ceil() as i32;
    for py in py0..py1 {
        for px in px0..px1 {
            let mut cov = 0.0f32;
            for sy in 0..2 {
                for sx in 0..2 {
                    let fx = px as f32 + 0.25 + sx as f32 * 0.5;
                    let fy = py as f32 + 0.25 + sy as f32 * 0.5;
                    let dx = fx - cx;
                    let dy = fy - cy;
                    let d = (dx * dx + dy * dy).sqrt() - r;
                    cov += (0.5 - d).clamp(0.0, 1.0);
                }
            }
            let cov = cov * 0.25;
            if cov > 0.002 {
                blend_pixel(buf, px, py, color, (cov * alpha as f32 + 0.5) as u8);
            }
        }
    }
}

// ------------------------------------------------------------------- fonts --
// Rajdhani (SIL Open Font License 1.1, assets/OFL.txt) embedded so the layer
// has no runtime file dependency.
static FONT_REGULAR: &[u8] = include_bytes!("../assets/Rajdhani-Regular.ttf");
static FONT_MEDIUM: &[u8] = include_bytes!("../assets/Rajdhani-Medium.ttf");
static FONT_SEMIBOLD: &[u8] = include_bytes!("../assets/Rajdhani-SemiBold.ttf");
static FONT_BOLD: &[u8] = include_bytes!("../assets/Rajdhani-Bold.ttf");

const STYLE_REGULAR: u8 = 0;
const STYLE_MEDIUM: u8 = 1;
const STYLE_SEMIBOLD: u8 = 2;
const STYLE_BOLD: u8 = 3;

struct FontSet {
    fonts: [Font; 4],
}

impl FontSet {
    fn load() -> Option<FontSet> {
        let regular = Font::from_bytes(FONT_REGULAR, FontSettings::default()).ok()?;
        let medium = Font::from_bytes(FONT_MEDIUM, FontSettings::default()).ok()?;
        let semibold = Font::from_bytes(FONT_SEMIBOLD, FontSettings::default()).ok()?;
        let bold = Font::from_bytes(FONT_BOLD, FontSettings::default()).ok()?;
        Some(FontSet {
            fonts: [regular, medium, semibold, bold],
        })
    }

    #[inline]
    fn get(&self, style: u8) -> &Font {
        &self.fonts[(style as usize).min(3)]
    }
}

type GlyphKey = (char, u16, u8);
type Glyph = (fontdue::Metrics, Vec<u8>);

/// Text engine: measures and rasterises through a glyph cache keyed by
/// (char, size-in-quarter-pixels, style).  Per-frame cost is bitmap blitting.
struct TextCtx<'a> {
    fonts: &'a FontSet,
    cache: &'a mut HashMap<GlyphKey, Glyph>,
}

impl<'a> TextCtx<'a> {
    #[inline]
    fn size_key(size: f32) -> u16 {
        (size * 64.0 + 0.5) as u16
    }

    #[inline]
    fn ascent(&self, size: f32, style: u8) -> f32 {
        match self.fonts.get(style).horizontal_line_metrics(size) {
            Some(lm) => lm.ascent,
            None => size * 0.93,
        }
    }

    /// Baseline for vertically centring one line inside a band.
    fn centered_baseline(&self, top: f32, height: f32, size: f32, style: u8) -> f32 {
        match self.fonts.get(style).horizontal_line_metrics(size) {
            Some(lm) => top + (height + (lm.ascent + lm.descent)) * 0.5,
            None => top + height * 0.5 + size * 0.35,
        }
    }

    /// Width of one line of text (fractional pen positions, optional tracking).
    fn text_width(&mut self, text: &str, size: f32, style: u8, tracking: f32) -> f32 {
        let fonts = self.fonts;
        let cache = &mut *self.cache;
        let font = fonts.get(style);
        let mut width = 0.0f32;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = prev {
                if let Some(k) = font.horizontal_kern(p, ch, size) {
                    width += k;
                }
            }
            let key = (ch, Self::size_key(size), style);
            let entry = cache
                .entry(key)
                .or_insert_with(|| font.rasterize(ch, size));
            width += entry.0.advance_width + tracking;
            prev = Some(ch);
        }
        (width - tracking).max(0.0)
    }

    /// Draw one line with its top edge at top_y. Returns the end pen position.
    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        buf: &mut [u8],
        x: f32,
        top_y: f32,
        text: &str,
        size: f32,
        style: u8,
        color: Rgb,
        alpha: u8,
        tracking: f32,
    ) -> f32 {
        if text.is_empty() || alpha == 0 {
            return x;
        }
        let fonts = self.fonts;
        let cache = &mut *self.cache;
        let font = fonts.get(style);
        let baseline = top_y
            + match font.horizontal_line_metrics(size) {
                Some(lm) => lm.ascent,
                None => size * 0.93,
            };
        let mut pen = x;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = prev {
                if let Some(k) = font.horizontal_kern(p, ch, size) {
                    pen += k;
                }
            }
            let key = (ch, Self::size_key(size), style);
            let entry = cache
                .entry(key)
                .or_insert_with(|| font.rasterize(ch, size));
            let (metrics, bitmap) = (&entry.0, &entry.1);
            if metrics.width > 0 && metrics.height > 0 {
                let gx = (pen + metrics.xmin as f32).round() as i32;
                let gy = (baseline - (metrics.ymin + metrics.height as i32) as f32).round() as i32;
                for row in 0..metrics.height {
                    let by = gy + row as i32;
                    if by < 0 || by >= PANEL_H as i32 {
                        continue;
                    }
                    let src = row * metrics.width;
                    for col in 0..metrics.width {
                        let cov = bitmap[src + col];
                        if cov == 0 {
                            continue;
                        }
                        let a = (cov as u32 * alpha as u32 + 127) / 255;
                        if a > 0 {
                            blend_pixel(buf, gx + col as i32, by, color, a as u8);
                        }
                    }
                }
            }
            pen += metrics.advance_width + tracking;
            prev = Some(ch);
        }
        pen - x
    }

    fn draw_text_right(
        &mut self,
        buf: &mut [u8],
        right_x: f32,
        top_y: f32,
        text: &str,
        size: f32,
        style: u8,
        color: Rgb,
        alpha: u8,
        tracking: f32,
    ) {
        let w = self.text_width(text, size, style, tracking);
        self.draw_text(buf, right_x - w, top_y, text, size, style, color, alpha, tracking);
    }

    /// Shorten a label to fit max_w, appending "..." when truncated.
    fn fit_text_px(
        &mut self,
        text: &str,
        max_w: f32,
        size: f32,
        style: u8,
        tracking: f32,
    ) -> String {
        if max_w <= 0.0 {
            return String::new();
        }
        if self.text_width(text, size, style, tracking) <= max_w {
            return text.to_string();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() {
            chars.pop();
            let mut candidate: String = chars.iter().collect();
            while candidate.ends_with(' ') {
                candidate.pop();
            }
            candidate.push_str("...");
            if self.text_width(&candidate, size, style, tracking) <= max_w {
                return candidate;
            }
        }
        "...".to_string()
    }
}

// ------------------------------------------------------------------- icons --
// All icons are vector geometry rasterised with 3x3 supersampling, no font
// glyphs involved.  Category icons are designed on an 18x18 grid, badge icons
// on a 12x12 grid, the header logo on a 46x46 grid.

fn icon_circle(lx: f32, ly: f32, cx: f32, cy: f32, r: f32) -> bool {
    let dx = lx - cx;
    let dy = ly - cy;
    dx * dx + dy * dy <= r * r
}

fn icon_ring(lx: f32, ly: f32, cx: f32, cy: f32, r: f32, thickness: f32) -> bool {
    let dx = lx - cx;
    let dy = ly - cy;
    let d = (dx * dx + dy * dy).sqrt();
    (d - r).abs() <= thickness * 0.5
}

fn icon_rrect(lx: f32, ly: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> bool {
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;
    let hx = (w * 0.5 - r).max(0.0);
    let hy = (h * 0.5 - r).max(0.0);
    let qx = (lx - cx).abs() - hx;
    let qy = (ly - cy).abs() - hy;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) <= r
}

fn icon_poly(pts: &[(f32, f32)], lx: f32, ly: f32) -> bool {
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (xi, yi) = pts[i];
        let (xj, yj) = pts[j];
        if ((yi > ly) != (yj > ly)) && (lx < (xj - xi) * (ly - yi) / (yj - yi) + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn seg_dist(lx: f32, ly: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = lx - ax;
    let wy = ly - ay;
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 1e-6 {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = wx - vx * t;
    let dy = wy - vy * t;
    (dx * dx + dy * dy).sqrt()
}

fn icon_stroke(pts: &[(f32, f32)], lx: f32, ly: f32, half: f32) -> bool {
    let mut best = f32::MAX;
    for w in pts.windows(2) {
        let d = seg_dist(lx, ly, w[0].0, w[0].1, w[1].0, w[1].1);
        if d < best {
            best = d;
        }
    }
    best <= half
}

fn fill_icon<F: Fn(f32, f32) -> bool>(
    buf: &mut [u8],
    x: f32,
    y: f32,
    size: f32,
    color: Rgb,
    alpha: u8,
    inside: F,
) {
    if alpha == 0 || size <= 0.0 {
        return;
    }
    let px0 = x.floor() as i32;
    let py0 = y.floor() as i32;
    let px1 = (x + size).ceil() as i32;
    let py1 = (y + size).ceil() as i32;
    for py in py0..py1 {
        for px in px0..px1 {
            let mut hits = 0u32;
            for sy in 0..3 {
                for sx in 0..3 {
                    let lx = px as f32 + (sx as f32 + 0.5) / 3.0 - x;
                    let ly = py as f32 + (sy as f32 + 0.5) / 3.0 - y;
                    if inside(lx, ly) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let cov = hits as f32 / 9.0;
                blend_pixel(buf, px, py, color, (cov * alpha as f32 + 0.5) as u8);
            }
        }
    }
}

/// One icon per category, matched by name (falls back to the gear).
fn category_icon(name: &str) -> usize {
    let u = name.to_ascii_uppercase();
    if u.contains("SELF") || u.contains("PLAYER") {
        0
    } else if u.contains("TELEPORT") || u.contains("LOCATION") || u.contains("MAP") {
        1
    } else if u.contains("WEAPON") || u.contains("GUN") {
        2
    } else if u.contains("WORLD") {
        3
    } else if u.contains("VEHICLE") || u.contains("CAR") {
        4
    } else if u.contains("WEATHER") || u.contains("CLOUD") {
        5
    } else if u.contains("ANIM") {
        6
    } else if u.contains("EXTRA") || u.contains("FUN") {
        7
    } else if u.contains("CAMERA") || u.contains("PHOTO") {
        8
    } else if u.contains("CHAOS") || u.contains("FIRE") {
        9
    } else if u.contains("MODEL") || u.contains("SKIN") || u.contains("OUTFIT") {
        10
    } else if u.contains("PATCH") {
        11
    } else if u.contains("ENTITY") || u.contains("OBJECT") {
        12
    } else {
        11
    }
}

fn icon_category(buf: &mut [u8], x: f32, y: f32, kind: usize, fg: Rgb, bg: Rgb, alpha: u8) {
    let a = alpha;
    match kind {
        0 => {
            // SELF: person (head + shoulders)
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_circle(lx, ly, 9.0, 5.2, 3.0) || icon_rrect(lx, ly, 4.6, 9.2, 8.8, 7.6, 3.6)
            });
        }
        1 => {
            // TELEPORT: map pin with hole
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_circle(lx, ly, 9.0, 6.6, 3.9)
                    || icon_poly(&[(5.6, 8.4), (12.4, 8.4), (9.0, 16.4)], lx, ly)
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_circle(lx, ly, 9.0, 6.6, 1.5)
            });
        }
        2 => {
            // WEAPONS: pistol (long slide, angled grip, trigger guard)
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_rrect(lx, ly, 1.8, 5.2, 14.2, 4.0, 1.0)
                    || icon_rrect(lx, ly, 1.8, 8.4, 3.4, 2.6, 0.6)
                    || icon_poly(
                        &[(9.8, 9.2), (13.8, 9.2), (12.0, 16.4), (8.8, 16.4)],
                        lx,
                        ly,
                    )
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_circle(lx, ly, 8.4, 10.6, 1.75)
            });
        }
        3 => {
            // WORLD: globe (circle, equator, meridian)
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_ring(lx, ly, 9.0, 9.0, 6.9, 1.5)
                    || ((ly - 9.0).abs() <= 0.7 && (2.2..=15.8).contains(&lx))
                    || {
                        let nx = (lx - 9.0) / 3.4;
                        let ny = (ly - 9.0) / 6.9;
                        let d = (nx * nx + ny * ny).sqrt();
                        (d - 1.0).abs() * 3.4 <= 0.62
                    }
            });
        }
        4 => {
            // VEHICLES: car (body, cabin, wheels, windows)
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_rrect(lx, ly, 2.4, 8.8, 13.2, 4.8, 2.0)
                    || icon_rrect(lx, ly, 4.8, 4.8, 8.6, 4.8, 1.8)
                    || icon_circle(lx, ly, 5.6, 13.6, 2.0)
                    || icon_circle(lx, ly, 12.4, 13.6, 2.0)
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_rrect(lx, ly, 5.8, 5.8, 3.0, 2.6, 0.8)
                    || icon_rrect(lx, ly, 9.4, 5.8, 3.0, 2.6, 0.8)
                    || icon_circle(lx, ly, 5.6, 13.6, 0.95)
                    || icon_circle(lx, ly, 12.4, 13.6, 0.95)
            });
        }
        5 => {
            // WEATHER: sun + cloud
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                let mut rays = false;
                let mut i = 0;
                while i < 8 {
                    let ang = i as f32 * std::f32::consts::PI / 4.0;
                    let p0 = (13.0 + 4.2 * ang.cos(), 4.8 + 4.2 * ang.sin());
                    let p1 = (13.0 + 6.2 * ang.cos(), 4.8 + 6.2 * ang.sin());
                    if icon_stroke(&[p0, p1], lx, ly, 0.55) {
                        rays = true;
                        break;
                    }
                    i += 1;
                }
                let cloud = icon_circle(lx, ly, 6.0, 10.8, 3.0)
                    || icon_circle(lx, ly, 9.5, 9.4, 3.5)
                    || icon_circle(lx, ly, 12.4, 11.0, 2.7)
                    || icon_rrect(lx, ly, 3.2, 10.4, 12.0, 4.6, 2.2);
                icon_circle(lx, ly, 13.0, 4.8, 2.5) || rays || cloud
            });
        }
        6 => {
            // ANIMS: running figure
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_circle(lx, ly, 10.4, 4.2, 2.3)
                    || icon_stroke(&[(9.8, 6.4), (7.2, 11.0)], lx, ly, 1.15)
                    || icon_stroke(&[(9.6, 7.6), (4.8, 9.8)], lx, ly, 1.0)
                    || icon_stroke(&[(9.4, 7.2), (14.6, 5.4)], lx, ly, 1.0)
                    || icon_stroke(&[(7.2, 11.0), (3.4, 15.6)], lx, ly, 1.05)
                    || icon_stroke(&[(7.2, 11.0), (11.8, 15.2)], lx, ly, 1.05)
            });
        }
        7 => {
            // EXTRA: five point star
            let mut star = [(0.0f32, 0.0f32); 10];
            let mut i = 0;
            while i < 10 {
                let r = if i % 2 == 0 { 8.3 } else { 3.6 };
                let ang =
                    -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                star[i] = (9.0 + r * ang.cos(), 9.6 + r * ang.sin());
                i += 1;
            }
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| icon_poly(&star, lx, ly));
        }
        8 => {
            // CAMERA: body, bump, lens
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_rrect(lx, ly, 2.2, 5.8, 13.6, 9.4, 2.4)
                    || icon_rrect(lx, ly, 6.0, 3.6, 5.2, 2.6, 1.0)
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_circle(lx, ly, 9.0, 10.6, 3.3)
                    || icon_rrect(lx, ly, 12.6, 7.2, 1.8, 1.8, 0.4)
            });
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_circle(lx, ly, 9.0, 10.6, 2.4)
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_circle(lx, ly, 7.9, 9.5, 0.9)
            });
        }
        9 => {
            // CHAOS: flame with inner cut
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_poly(
                    &[
                        (10.2, 1.0),
                        (13.4, 5.4),
                        (14.4, 9.2),
                        (12.8, 13.8),
                        (9.8, 16.8),
                        (6.0, 16.6),
                        (3.2, 13.2),
                        (2.8, 8.6),
                        (5.2, 4.4),
                        (5.4, 9.0),
                        (7.4, 6.2),
                        (6.8, 2.0),
                    ],
                    lx,
                    ly,
                )
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_poly(
                    &[
                        (9.8, 8.0),
                        (11.6, 10.8),
                        (10.6, 14.0),
                        (8.6, 15.2),
                        (6.6, 13.4),
                        (6.2, 10.6),
                        (8.2, 9.0),
                    ],
                    lx,
                    ly,
                )
            });
        }
        10 => {
            // MODELS: t-shirt
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                icon_poly(
                    &[
                        (6.0, 2.0),
                        (12.0, 2.0),
                        (15.8, 5.2),
                        (13.6, 7.4),
                        (13.0, 16.0),
                        (5.0, 16.0),
                        (4.4, 7.4),
                        (2.2, 5.2),
                    ],
                    lx,
                    ly,
                )
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_poly(&[(7.4, 2.0), (10.6, 2.0), (9.0, 5.2)], lx, ly)
            });
        }
        12 => {
            // ENTITY: crate (frame + cross) - distinct from the gear used by PATCHES
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                (icon_rrect(lx, ly, 2.5, 3.5, 13.0, 11.0, 2.0)
                    && !icon_rrect(lx, ly, 4.6, 5.6, 8.8, 6.8, 1.2))
                    || (icon_rrect(lx, ly, 3.4, 8.4, 11.2, 1.6, 0.8))
            });
        }
        _ => {
            // SETTINGS / fallback: gear
            fill_icon(buf, x, y, 18.0, fg, a, |lx, ly| {
                let mut i = 0;
                while i < 8 {
                    let ang = i as f32 * std::f32::consts::PI / 4.0;
                    let p0 = (9.0 + 4.1 * ang.cos(), 9.0 + 4.1 * ang.sin());
                    let p1 = (9.0 + 7.9 * ang.cos(), 9.0 + 7.9 * ang.sin());
                    if icon_stroke(&[p0, p1], lx, ly, 1.3) {
                        return true;
                    }
                    i += 1;
                }
                icon_circle(lx, ly, 9.0, 9.0, 4.7)
            });
            fill_icon(buf, x, y, 18.0, bg, a, |lx, ly| {
                icon_circle(lx, ly, 9.0, 9.0, 2.5)
            });
        }
    }
}

// ------------------------------------------------------- small badge icons --
fn icon_check_circle(buf: &mut [u8], x: f32, y: f32, color: Rgb, alpha: u8) {
    fill_icon(buf, x, y, 12.0, color, alpha, |lx, ly| {
        icon_ring(lx, ly, 6.0, 6.0, 4.6, 1.4)
            || icon_stroke(&[(3.6, 6.2), (5.2, 7.8), (8.6, 3.8)], lx, ly, 0.85)
    });
}

fn icon_x_circle(buf: &mut [u8], x: f32, y: f32, color: Rgb, alpha: u8) {
    fill_icon(buf, x, y, 12.0, color, alpha, |lx, ly| {
        icon_ring(lx, ly, 6.0, 6.0, 4.6, 1.4)
            || icon_stroke(&[(3.8, 3.8), (8.2, 8.2)], lx, ly, 0.85)
            || icon_stroke(&[(8.2, 3.8), (3.8, 8.2)], lx, ly, 0.85)
    });
}

fn icon_chevron(buf: &mut [u8], x: f32, y: f32, color: Rgb, alpha: u8) {
    fill_icon(buf, x, y, 12.0, color, alpha, |lx, ly| {
        icon_stroke(&[(4.2, 2.2), (8.6, 6.0), (4.2, 9.8)], lx, ly, 1.1)
    });
}

fn icon_warning(buf: &mut [u8], x: f32, y: f32, fg: Rgb, bg: Rgb, alpha: u8) {
    fill_icon(buf, x, y, 12.0, fg, alpha, |lx, ly| {
        icon_poly(&[(6.0, 0.9), (11.4, 10.7), (0.6, 10.7)], lx, ly)
    });
    fill_icon(buf, x, y, 12.0, bg, alpha, |lx, ly| {
        icon_rrect(lx, ly, 5.4, 3.8, 1.2, 3.8, 0.6) || icon_circle(lx, ly, 6.0, 9.2, 0.72)
    });
}

fn icon_c_gap(u: f32, v: f32, cx: f32, cy: f32, r: f32, gap: f32) -> bool {
    let dx = u - cx;
    let dy = v - cy;
    let d = (dx * dx + dy * dy).sqrt();
    (d - r).abs() <= 1.6 && !(dx > 2.2 && dy.abs() < gap)
}

/// Header logo mark: a bold "V" monogram (Vice).
fn icon_logo(buf: &mut [u8], x: f32, y: f32, size: f32, color: Rgb, alpha: u8) {
    fn seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, w: f32) -> bool {
        let (dx, dy) = (bx - ax, by - ay);
        let (qx, qy) = (px - ax, py - ay);
        let t = ((qx * dx + qy * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        let (cx, cy) = (qx - t * dx, qy - t * dy);
        (cx * cx + cy * cy).sqrt() <= w
    }
    let s = size / 46.0;
    fill_icon(buf, x, y, size, color, alpha, |lx, ly| {
        let u = lx / s;
        let v = ly / s;
        seg(u, v, 12.5, 11.0, 23.0, 36.0, 3.4) || seg(u, v, 33.5, 11.0, 23.0, 36.0, 3.4)
    });
}

// ------------------------------------------------------------------ layout --
impl<'a> TextCtx<'a> {
    /// Draw a line vertically centred in a band of the given height.
    #[allow(clippy::too_many_arguments)]
    fn draw_text_center_y(
        &mut self,
        buf: &mut [u8],
        x: f32,
        band_top: f32,
        band_h: f32,
        text: &str,
        size: f32,
        style: u8,
        color: Rgb,
        alpha: u8,
        tracking: f32,
    ) {
        let baseline = self.centered_baseline(band_top, band_h, size, style);
        let top = baseline - self.ascent(size, style);
        self.draw_text(buf, x, top, text, size, style, color, alpha, tracking);
    }
}

fn draw_header(buf: &mut [u8], s: &UiState, t: &mut TextCtx) {
    // Header band with a soft vertical gradient and rounded top corners.
    fill_round_rect_grad(buf, 0.0, 0.0, PANEL_W as f32, 83.0, 12.0, HEADER_TOP, HEADER_BOT);
    fill_rect(buf, 0, HEADER_RULE_Y + 1, PANEL_W as i32, PANEL_H as i32 - HEADER_RULE_Y - 1, BG);

    // Logo badge (rounded square, accent -> hot gradient) with the CC monogram.
    fill_round_rect_grad(buf, 20.0, 13.0, 46.0, 46.0, 12.0, ACCENT, HOT);
    stroke_round_rect(buf, 20.5, 13.5, 45.0, 45.0, 11.5, 1.0, LILAC, 70);
    icon_logo(buf, 20.0, 13.0, 46.0, WHITE, 240);

    // Title + subtitle.
    t.draw_text(buf, 80.0, 6.0, "Vice250", 30.0, STYLE_BOLD, TEXT, 255, 1.0);
    t.draw_text(
        buf,
        82.0,
        41.0,
        "GTA VI \u{00B7} native trainer",
        13.0,
        STYLE_MEDIUM,
        DIM,
        220,
        0.3,
    );

    // Right side: status text + pulsing live dot.
    let status = s.status.trim();
    if !status.is_empty() {
        let shown = t.fit_text_px(status, 500.0, 13.0, STYLE_MEDIUM, 0.3);
        t.draw_text_right(buf, 848.0, 27.0, &shown, 13.0, STYLE_MEDIUM, DIM, 230, 0.3);
    }
    let dot = if s.ok { OK } else { ERR };
    let phase = (s.t_ms % 1400) as f32 / 1400.0;
    let pulse = 0.5 + 0.5 * (phase * std::f32::consts::TAU).sin();
    let dot_x = (PANEL_W as f32) - 34.0;
    let dot_y = 35.5f32;
    fill_circle_a(buf, dot_x, dot_y, 9.5, dot, (14.0 + 18.0 * pulse) as u8);
    fill_circle_a(buf, dot_x, dot_y, 4.6, dot, (120.0 + 135.0 * pulse).min(255.0) as u8);

    // 1 px bottom accent line.
    fill_rect(buf, 0, HEADER_RULE_Y, PANEL_W as i32, 1, ACCENT);
}


/// Category tabs: one horizontal row directly under the header.  Full mode
/// draws icon + label per tab; when twelve of those would not fit, compact mode
/// draws 18 px icons, expands only the active tab to icon + label and shows an
/// "N / total" counter on the right.
fn draw_tabs(buf: &mut [u8], s: &UiState, t: &mut TextCtx) {
    let n = s.cats.len();
    if n == 0 {
        return;
    }
    let active = s.cat.min(n - 1);
    let max_tabs = 12usize;
    let start = if n > max_tabs {
        let mut st = active.saturating_sub(max_tabs / 2);
        if st + max_tabs > n {
            st = n - max_tabs;
        }
        st
    } else {
        0
    };
    let shown = n.min(max_tabs);
    let band_y = TAB_BAND_Y;
    let left = 16.0f32;
    let right = PANEL_W as f32 - 16.0;

    // Collect labels once, then decide whether the full layout fits.
    let mut labels: Vec<String> = Vec::with_capacity(shown);
    let mut full_w = 0.0f32;
    let mut i = 0;
    while i < shown {
        let name = match s.cats.get(start + i) {
            Some(v) => v.to_ascii_uppercase(),
            None => String::new(),
        };
        let tw = t.text_width(&name, 13.0, STYLE_SEMIBOLD, 0.2);
        full_w += 12.0 + TAB_ICON_SMALL + 5.0 + tw + 12.0;
        if i + 1 < shown {
            full_w += TAB_GAP;
        }
        labels.push(name);
        i += 1;
    }

    if full_w <= right - left {
        // Full mode: icon (14 px) + label per tab.
        let mut x = left;
        let mut i = 0;
        while i < shown {
            let idx = start + i;
            let is_active = idx == active;
            let label = &labels[i];
            let tw = t.text_width(label, 13.0, STYLE_SEMIBOLD, 0.2);
            let tab_w = 12.0 + TAB_ICON_SMALL + 5.0 + tw + 12.0;
            if is_active {
                fill_round_rect(buf, x, band_y + 1.0, tab_w, 24.0, 8.0, PILL);
                fill_round_rect(buf, x + 6.0, band_y + 23.0, tab_w - 12.0, 2.0, 1.0, HOT);
            }
            let icon_color = if is_active { WHITE } else { DIM };
            let icon_bg = if is_active { PILL } else { BG };
            icon_category(
                buf,
                x + 12.0,
                band_y + ((TAB_BAND_H - TAB_ICON_SMALL) * 0.5),
                category_icon(label),
                icon_color,
                icon_bg,
                if is_active { 245 } else { 220 },
            );
            t.draw_text_center_y(
                buf,
                x + 12.0 + TAB_ICON_SMALL + 5.0,
                band_y + 1.0,
                24.0,
                label,
                13.0,
                STYLE_SEMIBOLD,
                if is_active { TEXT } else { DIM },
                if is_active { 255 } else { 220 },
                0.2,
            );
            x += tab_w + TAB_GAP;
            i += 1;
        }
        return;
    }

    // Compact mode: 18 px icon-only tabs, active tab expanded, N/total counter.
    let counter = format!("{}/{}", active + 1, n);
    let counter_w = t.text_width(&counter, 11.0, STYLE_SEMIBOLD, 0.2);
    let mut x = left;
    let mut i = 0;
    while i < shown {
        let idx = start + i;
        let is_active = idx == active;
        let label = &labels[i];
        if is_active {
            let tw = t.text_width(label, 13.0, STYLE_SEMIBOLD, 0.2);
            let tab_w = 10.0 + TAB_ICON_COMPACT + 4.0 + tw + 10.0;
            fill_round_rect(buf, x, band_y + 1.0, tab_w, 24.0, 8.0, PILL);
            fill_round_rect(buf, x + 5.0, band_y + 23.0, tab_w - 10.0, 2.0, 1.0, HOT);
            icon_category(
                buf,
                x + 10.0,
                band_y + ((TAB_BAND_H - TAB_ICON_COMPACT) * 0.5),
                category_icon(label),
                WHITE,
                PILL,
                245,
            );
            t.draw_text_center_y(
                buf,
                x + 10.0 + TAB_ICON_COMPACT + 4.0,
                band_y + 1.0,
                24.0,
                label,
                13.0,
                STYLE_SEMIBOLD,
                TEXT,
                255,
                0.2,
            );
            x += tab_w + TAB_GAP;
        } else {
            icon_category(
                buf,
                x,
                band_y + ((TAB_BAND_H - TAB_ICON_COMPACT) * 0.5),
                category_icon(label),
                DIM,
                BG,
                220,
            );
            x += TAB_ICON_COMPACT + TAB_GAP;
        }
        i += 1;
    }
    t.draw_text_center_y(
        buf,
        right - counter_w,
        band_y + 1.0,
        24.0,
        &counter,
        11.0,
        STYLE_SEMIBOLD,
        DIM,
        200,
        0.2,
    );
}

fn draw_items(buf: &mut [u8], s: &UiState, t: &mut TextCtx) {
    let n = s.items.len();
    let visible = VISIBLE_ROWS.max(1) as usize;
    let list_h = VISIBLE_ROWS * ROW_H;
    let badge_x = LIST_RIGHT - BADGE_RIGHT_PAD - BADGE_W;

    if n == 0 {
        t.draw_text_center_y(
            buf,
            LIST_LABEL_X as f32,
            LIST_TOP as f32,
            30.0,
            "No items in this category",
            15.0,
            STYLE_REGULAR,
            DIM,
            220,
            0.2,
        );
        return;
    }

    let sel = s.sel.min(n - 1);
    let mut start = s.scroll.min(n.saturating_sub(1));
    if sel < start {
        start = sel;
    }
    if sel >= start + visible {
        start = sel + 1 - visible;
    }
    if start + visible > n {
        start = n.saturating_sub(visible);
    }
    if n <= visible {
        start = 0;
    }

    let mut i = 0;
    while i < visible && start + i < n {
        let idx = start + i;
        let row_y = LIST_TOP + i as i32 * ROW_H;
        let selected = idx == sel;
        let raw = match s.items.get(idx) {
            Some(v) => v.as_str(),
            None => "",
        };
        let (label, toggle) = split_toggle(raw);

        if selected {
            // The only filled pill in the list.
            fill_round_rect(
                buf,
                LIST_X as f32,
                row_y as f32 + 1.0,
                LIST_W as f32,
                28.0,
                8.0,
                PILL,
            );
            // 2 px hot bar on the left edge.
            fill_round_rect(
                buf,
                LIST_X as f32,
                row_y as f32 + 5.0,
                2.0,
                20.0,
                1.0,
                HOT,
            );
            icon_chevron(buf, LIST_ICON_X as f32, row_y as f32 + 9.0, WHITE, 245);
        } else if idx % 2 == 1 {
            fill_rect(buf, LIST_X, row_y, LIST_W, ROW_H, ROW_TINT);
        }

        let clip = if toggle.is_some() {
            badge_x - 10
        } else {
            LIST_RIGHT - 10
        };
        let label_text =
            t.fit_text_px(label, (clip - LIST_LABEL_X) as f32, 15.0, STYLE_REGULAR, 0.2);
        t.draw_text_center_y(
            buf,
            LIST_LABEL_X as f32,
            row_y as f32,
            30.0,
            &label_text,
            15.0,
            STYLE_REGULAR,
            if selected { TEXT } else { (0xE8, 0xE1, 0xF8) },
            if selected { 255 } else { 235 },
            0.2,
        );

        if let Some((tag, color)) = toggle {
            let by = row_y + (ROW_H - BADGE_H) / 2;
            fill_round_rect(
                buf,
                badge_x as f32,
                by as f32,
                BADGE_W as f32,
                BADGE_H as f32,
                6.0,
                color,
            );
            // Centre icon + label as one group inside the pill.
            let tag_w = t.text_width(tag, 11.0, STYLE_BOLD, 0.4);
            let group_w = 12.0 + 4.0 + tag_w;
            let gx = badge_x as f32 + (BADGE_W as f32 - group_w) * 0.5;
            let icon_y = by as f32 + 4.0;
            if tag == "ON" {
                icon_check_circle(buf, gx, icon_y, DARK, 245);
            } else {
                icon_x_circle(buf, gx, icon_y, DARK, 245);
            }
            t.draw_text_center_y(
                buf,
                gx + 16.0,
                by as f32,
                BADGE_H as f32,
                tag,
                11.0,
                STYLE_BOLD,
                DARK,
                245,
                0.4,
            );
        }
        i += 1;
    }

    if n > visible {
        let max_start = (n - visible) as f32;
        let frac = (start as f32 / max_start).clamp(0.0, 1.0);
        fill_rect(buf, SCROLLBAR_X, LIST_TOP, SCROLLBAR_W, list_h, TRACK);
        let thumb_h = ((list_h as f32) * (visible as f32) / (n as f32))
            .max(28.0)
            .min(list_h as f32) as i32;
        let thumb_y = LIST_TOP + (((list_h - thumb_h) as f32) * frac) as i32;
        fill_round_rect(
            buf,
            SCROLLBAR_X as f32,
            thumb_y as f32,
            SCROLLBAR_W as f32,
            thumb_h as f32,
            1.5,
            ACCENT,
        );
    }
}

fn draw_footer(buf: &mut [u8], s: &UiState, t: &mut TextCtx) {
    fill_rect(buf, 16, FOOTER_Y, PANEL_W as i32 - 32, 1, DIVIDER);

    let msg = s.msg.trim();
    let (text, color, warn) = if !msg.is_empty() {
        (msg.to_string(), if s.ok { OK } else { ERR }, !s.ok)
    } else {
        let ci = s.cat.min(s.cats.len().saturating_sub(1));
        let cat = s
            .cats
            .get(ci)
            .map(|v| v.to_ascii_uppercase())
            .unwrap_or_else(|| "MENU".to_string());
        (
            format!("{}  \u{00B7}  {} items", cat, s.items.len()),
            DIM,
            false,
        )
    };
    let mut x = 20.0f32;
    if warn {
        icon_warning(buf, 20.0, FOOTER_MSG_Y as f32 + 2.5, ERR, BG, 245);
        x = 40.0;
    }
    let right = PANEL_W as f32 - 20.0;
    let shown = t.fit_text_px(&text, right - x, 13.0, STYLE_MEDIUM, 0.2);
    t.draw_text_center_y(
        buf,
        x,
        FOOTER_MSG_Y as f32,
        17.0,
        &shown,
        13.0,
        STYLE_MEDIUM,
        color,
        245,
        0.2,
    );

    t.draw_text_center_y(
        buf,
        20.0,
        FOOTER_HINT_Y as f32,
        16.0,
        "up/down item   left/right tab   L1/R1 tab   X act   O close   L+R3 toggle",
        12.0,
        STYLE_REGULAR,
        HINT,
        240,
        0.2,
    );
}

/// Compose the whole panel into the internal opaque canvas.
fn draw_panel(buf: &mut [u8], s: &UiState, t: &mut TextCtx) {
    // Opaque base: every panel pixel starts as the panel background.
    fill_rect(buf, 0, 0, PANEL_W as i32, PANEL_H as i32, BG);

    draw_header(buf, s, t);
    draw_tabs(buf, s, t);

    // Faint rule under the tab strip.
    fill_rect_a(buf, 16, TAB_DIVIDER_Y, PANEL_W as i32 - 32, 1, DIVIDER, 180);

    draw_items(buf, s, t);
    draw_footer(buf, s, t);

    // 2 px accent border last, so content can never overlap it.
    stroke_round_rect(
        buf,
        1.0,
        1.0,
        PANEL_W as f32 - 2.0,
        PANEL_H as f32 - 2.0,
        12.0,
        2.0,
        ACCENT,
        255,
    );
}

fn split_toggle(raw: &str) -> (&str, Option<(&'static str, Rgb)>) {
    let t = raw.trim_end();
    let up = t.to_ascii_uppercase();
    if up.ends_with(" ON") {
        return (&t[..t.len() - 3], Some(("ON", OK)));
    }
    if up.ends_with(" OFF") {
        return (&t[..t.len() - 4], Some(("OFF", ERR)));
    }
    (t, None)
}

// --------------------------------------------------------------- compositing --
thread_local! {
    static CANVAS: RefCell<Vec<u8>> = RefCell::new(Vec::new());
    static FONTS: RefCell<Option<FontSet>> = RefCell::new(None);
    static GLYPHS: RefCell<HashMap<GlyphKey, Glyph>> = RefCell::new(HashMap::new());
}

/// Copy (or downscale) the opaque canvas into the destination buffer.  The
/// panel is centred, capped at the 900x620 design and scaled down only when the
/// buffer is smaller.  Every destination pixel inside the panel rect is written
/// with alpha = 255; pixels outside it are left untouched.
fn present(canvas: &[u8], dst: &mut [u8], width: usize, height: usize) {
    let scale = (width as f32 / PANEL_W as f32)
        .min(height as f32 / PANEL_H as f32)
        .min(1.0);
    if !(scale > 0.0) || !scale.is_finite() {
        return;
    }
    let panel_w = ((PANEL_W as f32 * scale).floor() as usize)
        .max(1)
        .min(width);
    let panel_h = ((PANEL_H as f32 * scale).floor() as usize)
        .max(1)
        .min(height);
    let px0 = (width - panel_w) / 2;
    let py0 = (height - panel_h) / 2;

    if panel_w == PANEL_W && panel_h == PANEL_H {
        for y in 0..panel_h {
            let src = &canvas[y * PANEL_W * 4..(y + 1) * PANEL_W * 4];
            let off = ((py0 + y) * width + px0) * 4;
            dst[off..off + PANEL_W * 4].copy_from_slice(src);
        }
        return;
    }

    let sx_ratio = PANEL_W as f32 / panel_w as f32;
    let sy_ratio = PANEL_H as f32 / panel_h as f32;
    let max_x = PANEL_W as i32 - 1;
    let max_y = PANEL_H as i32 - 1;
    for y in 0..panel_h {
        let fy = (y as f32 + 0.5) * sy_ratio - 0.5;
        let y0 = fy.floor() as i32;
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        let ya = y0.clamp(0, max_y) as usize;
        let yb = (y0 + 1).clamp(0, max_y) as usize;
        let dst_row = ((py0 + y) * width + px0) * 4;
        for x in 0..panel_w {
            let fx = (x as f32 + 0.5) * sx_ratio - 0.5;
            let x0 = fx.floor() as i32;
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);
            let xa = x0.clamp(0, max_x) as usize;
            let xb = (x0 + 1).clamp(0, max_x) as usize;
            let ia = (ya * PANEL_W + xa) * 4;
            let ib = (ya * PANEL_W + xb) * 4;
            let ic = (yb * PANEL_W + xa) * 4;
            let id = (yb * PANEL_W + xb) * 4;
            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;
            let di = dst_row + x * 4;
            for k in 0..3 {
                let v = canvas[ia + k] as f32 * w00
                    + canvas[ib + k] as f32 * w10
                    + canvas[ic + k] as f32 * w01
                    + canvas[id + k] as f32 * w11;
                dst[di + k] = (v + 0.5).clamp(0.0, 255.0) as u8;
            }
            dst[di + 3] = 255;
        }
    }
}

// -------------------------------------------------------------------- entry --
/// Draw the Vice250 mod menu over the supplied BGRA8 buffer.
///
/// The buffer holds width * height * 4 bytes (stride = width * 4, channel order
/// B, G, R, A).  The menu panel is centred, capped at 900x620 design pixels and
/// scaled down when needed; inside that rectangle every pixel is opaque
/// (alpha = 255), outside it nothing is written.
pub fn render(buf: &mut [u8], width: usize, height: usize, state: &UiState) {
    if !state.visible || width == 0 || height == 0 {
        return;
    }
    let frame_len = match width.checked_mul(height).and_then(|v| v.checked_mul(4)) {
        Some(v) => v,
        None => return,
    };
    if buf.len() < frame_len {
        return;
    }
    FONTS.with(|fcell| {
        let mut fguard = fcell.borrow_mut();
        if fguard.is_none() {
            *fguard = FontSet::load();
        }
        let Some(fonts) = fguard.as_ref() else {
            return;
        };
        GLYPHS.with(|gcell| {
            let mut cache = gcell.borrow_mut();
            CANVAS.with(|ccell| {
                let mut canvas = ccell.borrow_mut();
                let need = PANEL_W * PANEL_H * 4;
                if canvas.len() != need {
                    canvas.clear();
                    canvas.resize(need, 0);
                }
                {
                    let mut text = TextCtx {
                        fonts,
                        cache: &mut cache,
                    };
                    draw_panel(&mut canvas[..], state, &mut text);
                }
                present(&canvas[..], buf, width, height);
            });
        });
    });
}
