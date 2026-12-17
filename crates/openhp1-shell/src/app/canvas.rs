//! Paints the tiles script drew on the viewport `Canvas` with egui.

use std::collections::HashMap;

use openhp1_runtime::{CanvasTile, RuntimeObject};
use openhp1_scene::LoadedScene;

#[derive(Clone, Eq, Hash, PartialEq)]
struct TextureKey {
    texture: RuntimeObject,
    masked: bool,
    no_smooth: bool,
}

struct CanvasTexture {
    handle: egui::TextureHandle,
    size: egui::Vec2,
}

/// Uploads Canvas textures on first use and keeps them for the level.
#[derive(Default)]
pub(super) struct CanvasPainter {
    textures: HashMap<TextureKey, Option<CanvasTexture>>,
    /// Problems to report: textures that failed to decode, and the first
    /// modulated tile, each once.
    pub(super) errors: Vec<String>,
    reported_modulated: bool,
}

impl CanvasPainter {
    /// Paints `tiles`, given in canvas pixels, under the frontend's own UI.
    /// `scale` is the render pixels per canvas pixel (see `HudScale`).
    pub(super) fn paint(
        &mut self,
        context: &egui::Context,
        scene: &mut LoadedScene,
        tiles: &[CanvasTile],
        scale: egui::Vec2,
    ) {
        if tiles.is_empty() {
            return;
        }
        let points_per_pixel = scale / context.pixels_per_point();
        let painter = context.layer_painter(egui::LayerId::background());
        for tile in tiles {
            if tile.poly_flags & CanvasTile::INVISIBLE != 0 {
                continue;
            }
            if tile.poly_flags & CanvasTile::MODULATED != 0 {
                // Modulated tiles multiply into the framebuffer, which egui
                // cannot blend.
                if !self.reported_modulated {
                    self.reported_modulated = true;
                    self.errors
                        .push("modulated Canvas tiles are not drawn yet".to_owned());
                }
                continue;
            }
            let key = TextureKey {
                texture: tile.texture.clone(),
                masked: tile.poly_flags & CanvasTile::MASKED != 0,
                no_smooth: tile.poly_flags & CanvasTile::NO_SMOOTH != 0,
            };
            let texture = self.textures.entry(key.clone()).or_insert_with(|| {
                match load_texture(context, scene, &key) {
                    Ok(texture) => Some(texture),
                    Err(error) => {
                        self.errors.push(format!(
                            "Canvas texture {}:{} could not be decoded: {error:#}",
                            key.texture.package, key.texture.export_index
                        ));
                        None
                    }
                }
            });
            let Some(texture) = texture else {
                continue;
            };
            let rect = egui::Rect::from_min_size(
                (egui::vec2(tile.x, tile.y) * points_per_pixel).to_pos2(),
                egui::vec2(tile.xl, tile.yl) * points_per_pixel,
            );
            let uv = egui::Rect::from_min_size(
                egui::pos2(tile.u / texture.size.x, tile.v / texture.size.y),
                egui::vec2(tile.ul / texture.size.x, tile.vl / texture.size.y),
            );
            let [red, green, blue] = tile.color;
            let color = if tile.poly_flags & CanvasTile::TRANSLUCENT != 0 {
                // Premultiplied color with zero alpha adds to the framebuffer.
                egui::Color32::from_rgba_premultiplied(red, green, blue, 0)
            } else {
                egui::Color32::from_rgb(red, green, blue)
            };
            let mut mesh = egui::Mesh::with_texture(texture.handle.id());
            mesh.add_rect_with_uv(rect, uv, color);
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

fn load_texture(
    context: &egui::Context,
    scene: &mut LoadedScene,
    key: &TextureKey,
) -> anyhow::Result<CanvasTexture> {
    let image = scene.canvas_texture_image(&key.texture, key.masked)?;
    let size = [image.width as usize, image.height as usize];
    let filter = if key.no_smooth {
        egui::TextureFilter::Nearest
    } else {
        egui::TextureFilter::Linear
    };
    let handle = context.load_texture(
        format!(
            "canvas:{}:{}",
            key.texture.package, key.texture.export_index
        ),
        egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba),
        egui::TextureOptions {
            magnification: filter,
            minification: filter,
            wrap_mode: egui::TextureWrapMode::Repeat,
            mipmap_mode: None,
        },
    );
    Ok(CanvasTexture {
        handle,
        size: egui::vec2(image.logical_width as f32, image.logical_height as f32),
    })
}
