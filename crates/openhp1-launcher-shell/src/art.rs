//! Painting for the main-menu launcher: images that cover or fit a rectangle,
//! the reference layout that scales with the window, and bevelled buttons.

use anyhow::{Context, Result};
use eframe::egui::{
    self, Align2, Color32, FontId, Mesh, Pos2, Rect, Response, Sense, Stroke, StrokeKind,
    TextureHandle, Vec2, pos2, vec2,
};

/// Decodes a PNG or JPEG into a linearly filtered texture.
pub(crate) fn load_texture(
    context: &egui::Context,
    name: &str,
    bytes: &[u8],
) -> Result<TextureHandle> {
    let mut image =
        image::load_from_memory(bytes).with_context(|| format!("failed to decode {name} image"))?;
    // The GPU may hold smaller textures than the artwork; scale it down to fit
    // at its own aspect ratio.
    let max_side = context.input(|input| input.max_texture_side) as u32;
    if image.width() > max_side || image.height() > max_side {
        image = image.resize(max_side, max_side, image::imageops::FilterType::Triangle);
    }
    let image = image.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Ok(context.load_texture(
        name,
        egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
        egui::TextureOptions::LINEAR,
    ))
}

/// The centred part of an image of `image` size that covers `target` at the
/// image's own aspect ratio, in texture coordinates.
pub(crate) fn cover_uv(image: Vec2, target: Vec2) -> Rect {
    let image_aspect = image.x / image.y;
    let target_aspect = target.x / target.y;
    let size = if target_aspect > image_aspect {
        vec2(1.0, image_aspect / target_aspect)
    } else {
        vec2(target_aspect / image_aspect, 1.0)
    };
    Rect::from_center_size(pos2(0.5, 0.5), size)
}

/// The largest rectangle of `aspect` (width over height) centred in `area`.
pub(crate) fn contain_rect(aspect: f32, area: Rect) -> Rect {
    let size = if area.aspect_ratio() > aspect {
        vec2(area.height() * aspect, area.height())
    } else {
        vec2(area.width(), area.width() / aspect)
    };
    Rect::from_center_size(area.center(), size)
}

/// Covers `rect` with `texture`, cropping rather than stretching it.
pub(crate) fn paint_cover(painter: &egui::Painter, texture: &TextureHandle, rect: Rect) {
    painter.image(
        texture.id(),
        rect,
        cover_uv(texture.size_vec2(), rect.size()),
        Color32::WHITE,
    );
}

/// A night sky fading to black, painted when no background image is given.
pub(crate) fn paint_night_sky(painter: &egui::Painter, rect: Rect) {
    let stops = [
        (0.0, Color32::from_rgb(6, 22, 70)),
        (0.45, Color32::from_rgb(8, 30, 90)),
        (0.55, Color32::from_rgb(2, 4, 12)),
        (1.0, Color32::from_rgb(10, 10, 10)),
    ];
    let mut mesh = Mesh::default();
    for (fraction, color) in stops {
        let y = rect.top() + rect.height() * fraction;
        mesh.colored_vertex(pos2(rect.left(), y), color);
        mesh.colored_vertex(pos2(rect.right(), y), color);
    }
    for band in 0..stops.len() as u32 - 1 {
        let top = band * 2;
        mesh.add_triangle(top, top + 1, top + 2);
        mesh.add_triangle(top + 1, top + 3, top + 2);
    }
    painter.add(mesh);
}

/// The window's layout, drawn in the units of a fixed reference screen and
/// scaled uniformly to fit the window, centred.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Canvas {
    origin: Pos2,
    scale: f32,
}

impl Canvas {
    /// The reference screen: the retail launcher at twice its size.
    pub(crate) const SIZE: Vec2 = vec2(954.0, 1102.0);

    pub(crate) fn fit(window: Rect) -> Self {
        let area = contain_rect(Self::SIZE.x / Self::SIZE.y, window);
        Self {
            origin: area.min,
            scale: area.width() / Self::SIZE.x,
        }
    }

    pub(crate) fn rect(self, x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(
            self.origin + vec2(x, y) * self.scale,
            vec2(width, height) * self.scale,
        )
    }

    pub(crate) fn size(self, size: f32) -> f32 {
        size * self.scale
    }

    pub(crate) fn font(self, size: f32) -> FontId {
        FontId::proportional(self.size(size))
    }
}

pub(crate) const TEXT: Color32 = Color32::from_rgb(222, 218, 255);
pub(crate) const DISABLED_TEXT: Color32 = Color32::from_rgb(120, 118, 140);
pub(crate) const HELP_TEXT: Color32 = Color32::from_rgb(236, 236, 236);
pub(crate) const ERROR_TEXT: Color32 = Color32::from_rgb(255, 150, 130);
pub(crate) const GOLD: Color32 = Color32::from_rgb(226, 184, 72);

/// A bevelled purple button with a glowing face. `detail` is an optional
/// smaller second line under `label`.
pub(crate) fn button(
    ui: &mut egui::Ui,
    canvas: Canvas,
    rect: Rect,
    label: &str,
    detail: Option<&str>,
    enabled: bool,
) -> Response {
    let id = ui.scope_id().with((
        "launcher button",
        label,
        rect.min.x as i32,
        rect.min.y as i32,
    ));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    let painter = ui.painter_at(rect.expand(2.0));
    let pressed = enabled && response.is_pointer_button_down_on();
    let hovered = enabled && response.hovered();

    let bevel = canvas.size(5.0).max(2.0);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(34, 32, 44));
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(canvas.size(2.0).max(1.0), Color32::from_rgb(8, 8, 14)),
        StrokeKind::Inside,
    );
    let face = rect.shrink(bevel);
    let (centre, edge) = match (enabled, hovered) {
        (false, _) => (Color32::from_rgb(48, 44, 78), Color32::from_rgb(16, 14, 30)),
        (true, false) => (
            Color32::from_rgb(76, 54, 226),
            Color32::from_rgb(16, 12, 46),
        ),
        (true, true) => (
            Color32::from_rgb(104, 82, 255),
            Color32::from_rgb(24, 18, 70),
        ),
    };
    paint_glow(&painter, face, centre, edge);
    let top = Rect::from_min_max(face.min, pos2(face.right(), face.top() + bevel));
    let bottom = Rect::from_min_max(pos2(face.left(), face.bottom() - bevel * 0.6), face.max);
    let (light, shade) = if pressed {
        (
            Color32::from_rgb(40, 34, 74),
            Color32::from_rgb(120, 104, 200),
        )
    } else if !enabled {
        (
            Color32::from_rgb(74, 68, 104),
            Color32::from_rgb(30, 28, 46),
        )
    } else {
        (
            Color32::from_rgb(128, 110, 206),
            Color32::from_rgb(40, 34, 74),
        )
    };
    painter.rect_filled(top, 0.0, light);
    painter.rect_filled(bottom, 0.0, shade);

    let color = if enabled { TEXT } else { DISABLED_TEXT };
    let offset = if pressed { vec2(1.0, 1.0) } else { Vec2::ZERO };
    let centre = face.center() + offset;
    match detail {
        Some(detail) => {
            painter.text(
                centre - vec2(0.0, canvas.size(12.0)),
                Align2::CENTER_CENTER,
                label,
                canvas.font(24.0),
                color,
            );
            painter.text(
                centre + vec2(0.0, canvas.size(18.0)),
                Align2::CENTER_CENTER,
                detail,
                canvas.font(17.0),
                color.gamma_multiply(0.8),
            );
        }
        None => {
            painter.text(
                centre,
                Align2::CENTER_CENTER,
                label,
                canvas.font(22.0),
                color,
            );
        }
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

/// Fills `rect` with an elliptical glow from `centre` out to `edge`.
fn paint_glow(painter: &egui::Painter, rect: Rect, centre: Color32, edge: Color32) {
    const COLUMNS: u32 = 16;
    const ROWS: u32 = 8;
    let mut mesh = Mesh::default();
    for row in 0..=ROWS {
        for column in 0..=COLUMNS {
            let u = column as f32 / COLUMNS as f32;
            let v = row as f32 / ROWS as f32;
            let distance = (((u - 0.5) * 2.0).powi(2) + ((v - 0.5) * 2.0).powi(2)).sqrt();
            let t = distance.min(1.0).powf(1.3);
            mesh.colored_vertex(
                pos2(
                    rect.left() + rect.width() * u,
                    rect.top() + rect.height() * v,
                ),
                lerp_color(centre, edge, t),
            );
        }
    }
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let top_left = row * (COLUMNS + 1) + column;
            let bottom_left = top_left + COLUMNS + 1;
            mesh.add_triangle(top_left, top_left + 1, bottom_left);
            mesh.add_triangle(top_left + 1, bottom_left + 1, bottom_left);
        }
    }
    painter.add(mesh);
}

fn lerp_color(from: Color32, to: Color32, t: f32) -> Color32 {
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(
        channel(from.r(), to.r()),
        channel(from.g(), to.g()),
        channel(from.b(), to.b()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crops_the_longer_image_axis() {
        // A wide window shows the full width and the middle of the height.
        let uv = cover_uv(vec2(100.0, 100.0), vec2(200.0, 100.0));
        assert_eq!(uv, Rect::from_min_max(pos2(0.0, 0.25), pos2(1.0, 0.75)));
        // A tall window shows the full height and the middle of the width.
        let uv = cover_uv(vec2(100.0, 100.0), vec2(100.0, 200.0));
        assert_eq!(uv, Rect::from_min_max(pos2(0.25, 0.0), pos2(0.75, 1.0)));
        // A matching aspect shows the whole image.
        let uv = cover_uv(vec2(300.0, 200.0), vec2(150.0, 100.0));
        assert_eq!(uv, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
    }

    #[test]
    fn contain_keeps_the_aspect_ratio_and_centres() {
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(300.0, 300.0));
        let fitted = contain_rect(3.0, area);
        assert_eq!(fitted.size(), vec2(300.0, 100.0));
        assert_eq!(fitted.center(), area.center());
        let fitted = contain_rect(0.5, area);
        assert_eq!(fitted.size(), vec2(150.0, 300.0));
    }

    #[test]
    fn canvas_scales_reference_units_into_the_window() {
        let window = Rect::from_min_size(Pos2::ZERO, Canvas::SIZE * 0.5 + vec2(100.0, 0.0));
        let canvas = Canvas::fit(window);
        let full = canvas.rect(0.0, 0.0, Canvas::SIZE.x, Canvas::SIZE.y);
        assert_eq!(full.size(), Canvas::SIZE * 0.5);
        assert_eq!(full.center(), window.center());
        assert_eq!(canvas.size(10.0), 5.0);
    }
}
