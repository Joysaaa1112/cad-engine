use cad_types::{OverlayLabel3D, TopoKind};
use glam::{Mat4, Vec3, Vec4};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const MAX_VISIBLE_LABELS: usize = 48;
const MAX_OVERLAP_SHIFTS: i32 = 6;
const GLYPH_W: i32 = 5;
const GLYPH_H: i32 = 7;
const GLYPH_SPACING: i32 = 1;
const BADGE_PAD_X: i32 = 4;
const BADGE_PAD_Y: i32 = 3;
const BADGE_H: i32 = GLYPH_H + BADGE_PAD_Y * 2;
const BADGE_BG_RGB: [u8; 3] = [0x14, 0x18, 0x20];
const BADGE_BG_ALPHA: u8 = 217;
const TEXT_RGB: [u8; 3] = [0xf8, 0xfa, 0xfc];

/// Placed 2D screen-space label metadata produced by [`crate::HeadlessRenderer::render_mesh`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlacedLabel {
    pub text: String,
    pub kind: TopoKind,
    pub screen_x: u32,
    pub screen_y: u32,
}

#[derive(Debug, Clone, Copy)]
struct BadgeBox {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl BadgeBox {
    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

/// Projects 3D topological labels onto an RGBA8 sRGB image buffer with greedy de-overlap.
pub(crate) fn draw_tnp_overlays(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    labels: &[OverlayLabel3D],
    view_proj: Mat4,
    section_plane: Option<(Vec3, f32)>,
) -> Vec<PlacedLabel> {
    let mut placed = Vec::new();
    let mut boxes: Vec<BadgeBox> = Vec::new();

    if width < 16
        || height < BADGE_H as u32
        || rgba.len() != (width as usize) * (height as usize) * 4
    {
        return placed;
    }

    for label in labels {
        if placed.len() >= MAX_VISIBLE_LABELS {
            break;
        }
        let Some((px, py)) = project_label(label.position, view_proj, width, height, section_plane)
        else {
            continue;
        };

        let display_chars = fit_label_chars(&label.text, width as i32);
        if display_chars.is_empty() {
            continue;
        }
        let char_count = display_chars.len() as i32;
        let text_w = char_count * GLYPH_W + (char_count - 1) * GLYPH_SPACING;
        let badge_w = text_w + BADGE_PAD_X * 2;
        if badge_w > width as i32 {
            continue;
        }

        let x0 = (px.round() as i32 - badge_w / 2).clamp(0, width as i32 - badge_w);
        let y0 = (py.round() as i32 - BADGE_H / 2).clamp(0, height as i32 - BADGE_H);

        let mut chosen_box = None;
        for attempt in 0..=MAX_OVERLAP_SHIFTS {
            let y = y0 + attempt * (BADGE_H + 2);
            if y + BADGE_H > height as i32 {
                break;
            }
            let candidate = BadgeBox {
                x: x0,
                y,
                w: badge_w,
                h: BADGE_H,
            };
            if !boxes.iter().any(|existing| candidate.overlaps(*existing)) {
                chosen_box = Some(candidate);
                break;
            }
        }

        let Some(badge) = chosen_box else {
            continue;
        };

        draw_badge(
            rgba,
            width,
            height,
            badge,
            border_color(label.kind),
            &display_chars,
        );
        boxes.push(badge);
        placed.push(PlacedLabel {
            text: label.text.clone(),
            kind: label.kind,
            screen_x: badge.x as u32,
            screen_y: badge.y as u32,
        });
    }

    placed
}

fn project_label(
    position: [f64; 3],
    view_proj: Mat4,
    width: u32,
    height: u32,
    section_plane: Option<(Vec3, f32)>,
) -> Option<(f32, f32)> {
    if !position.iter().all(|v| v.is_finite()) {
        return None;
    }
    let world = Vec3::new(position[0] as f32, position[1] as f32, position[2] as f32);
    if let Some((normal, plane_d)) = section_plane {
        if normal.dot(world) + plane_d < 0.0 {
            return None;
        }
    }

    let clip = view_proj * Vec4::new(world.x, world.y, world.z, 1.0);
    if !clip.is_finite() || clip.w <= 1e-6 {
        return None;
    }
    let ndc = clip.truncate() / clip.w;
    if ndc.x < -0.95 || ndc.x > 0.95 || ndc.y < -0.95 || ndc.y > 0.95 || ndc.z < 0.0 || ndc.z > 1.0
    {
        return None;
    }

    let px = (ndc.x * 0.5 + 0.5) * width as f32;
    let py = (0.5 - ndc.y * 0.5) * height as f32;
    Some((px, py))
}

fn fit_label_chars(text: &str, max_width: i32) -> Vec<char> {
    let usable_text_w = max_width - BADGE_PAD_X * 2;
    if usable_text_w < GLYPH_W {
        return Vec::new();
    }
    let max_chars = ((usable_text_w + GLYPH_SPACING) / (GLYPH_W + GLYPH_SPACING)) as usize;
    let raw: Vec<char> = if text.is_empty() {
        vec![' ']
    } else {
        text.chars().collect()
    };
    if raw.len() <= max_chars {
        return raw;
    }
    if max_chars <= 2 {
        return raw.into_iter().take(max_chars).collect();
    }
    let mut out: Vec<char> = raw.into_iter().take(max_chars - 2).collect();
    out.push('.');
    out.push('.');
    out
}

fn border_color(kind: TopoKind) -> [u8; 3] {
    match kind {
        TopoKind::Face => [0x4e, 0xa8, 0xde],
        TopoKind::Edge => [0xf4, 0xa2, 0x61],
        TopoKind::Vertex => [0x52, 0xb7, 0x88],
    }
}

fn draw_badge(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    badge: BadgeBox,
    border_rgb: [u8; 3],
    chars: &[char],
) {
    let w = badge.w;
    let h = badge.h;
    for dy in 0..h {
        for dx in 0..w {
            let is_corner = (dx == 0 || dx == w - 1) && (dy == 0 || dy == h - 1);
            if is_corner {
                continue;
            }
            let x = badge.x + dx;
            let y = badge.y + dy;
            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                continue;
            }
            let idx = ((y as u32 * width + x as u32) * 4) as usize;
            let is_border = dx == 0 || dx == w - 1 || dy == 0 || dy == h - 1;
            if is_border {
                rgba[idx] = border_rgb[0];
                rgba[idx + 1] = border_rgb[1];
                rgba[idx + 2] = border_rgb[2];
                rgba[idx + 3] = 255;
            } else {
                blend_pixel(&mut rgba[idx..idx + 4], BADGE_BG_RGB, BADGE_BG_ALPHA);
            }
        }
    }

    for (char_idx, &ch) in chars.iter().enumerate() {
        let gx = badge.x + BADGE_PAD_X + (char_idx as i32) * (GLYPH_W + GLYPH_SPACING);
        let gy = badge.y + BADGE_PAD_Y;
        let glyph = glyph_bitmap(ch);
        for (row_idx, &row_bits) in glyph.iter().enumerate() {
            let py = gy + row_idx as i32;
            if py < 0 || py >= height as i32 {
                continue;
            }
            for col in 0..GLYPH_W {
                if (row_bits & (1 << (4 - col))) != 0 {
                    let px = gx + col;
                    if px >= 0 && px < width as i32 {
                        let idx = ((py as u32 * width + px as u32) * 4) as usize;
                        rgba[idx] = TEXT_RGB[0];
                        rgba[idx + 1] = TEXT_RGB[1];
                        rgba[idx + 2] = TEXT_RGB[2];
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
    }
}

fn blend_pixel(dst: &mut [u8], src_rgb: [u8; 3], alpha: u8) {
    let a = u16::from(alpha);
    let inv = 255 - a;
    for c in 0..3 {
        let blended = (u16::from(src_rgb[c]) * a + u16::from(dst[c]) * inv + 127) / 255;
        dst[c] = blended as u8;
    }
    dst[3] = 255;
}

/// 5x7 bitmap glyphs; bits `4..0` encode columns left-to-right across 7 rows top-to-bottom.
fn glyph_bitmap(ch: char) -> [u8; 7] {
    match ch {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x11, 0x10, 0x11, 0x0E],
        'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x08, 0x1E, 0x08, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E],
        'h' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x11, 0x11],
        'n' => [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1E, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04], // '?' fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_respects_max_visible_limit_and_colors() {
        let width = 320;
        let height = 240;
        let mut rgba = vec![200u8; (width * height * 4) as usize];
        let proj = Mat4::perspective_rh(40f32.to_radians(), 320.0 / 240.0, 0.1, 200.0);
        let view = Mat4::look_at_rh(Vec3::new(0.0, -40.0, 0.0), Vec3::ZERO, Vec3::Z);
        let view_proj = proj * view;

        let labels: Vec<OverlayLabel3D> = (0..60)
            .map(|i| OverlayLabel3D {
                text: format!("V:{i}"),
                kind: TopoKind::Vertex,
                position: [
                    -8.0 + (i % 8) as f64 * 2.2,
                    0.0,
                    -8.0 + (i / 8) as f64 * 2.2,
                ],
            })
            .collect();

        let placed = draw_tnp_overlays(&mut rgba, width, height, &labels, view_proj, None);
        assert!(placed.len() <= MAX_VISIBLE_LABELS);
        assert!(!placed.is_empty());

        let first = &placed[0];
        let border_px = ((first.screen_y * width + first.screen_x + 1) * 4) as usize;
        assert_eq!(&rgba[border_px..border_px + 3], &[0x52, 0xb7, 0x88]);
    }

    #[test]
    fn placed_label_supports_serde_and_json_schema() {
        fn assert_serde_and_schema<
            T: serde::Serialize + serde::de::DeserializeOwned + schemars::JsonSchema,
        >() {
        }
        assert_serde_and_schema::<PlacedLabel>();

        let schema = schemars::schema_for!(PlacedLabel);
        let debug_repr = format!("{schema:?}");
        assert!(debug_repr.contains("screen_x"));
        assert!(debug_repr.contains("screen_y"));
    }
}
