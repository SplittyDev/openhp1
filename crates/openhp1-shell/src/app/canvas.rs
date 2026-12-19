//! Paints the tiles script drew on the viewport `Canvas` with egui, and the
//! layers of actors `Canvas.DrawActor` drew between them.

use std::collections::HashMap;

use openhp1_runtime::{CanvasActorDraw, CanvasTile, RuntimeObject};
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
    reported_wireframe: bool,
    /// egui's handles for the renderer's `Canvas.DrawActor` layers.
    layer_textures: Vec<egui::TextureId>,
}

/// A run of `Canvas.DrawActor` calls with no tile drawn between them, which
/// the renderer draws into one layer.
pub(super) struct CanvasLayer {
    pub(super) after_tiles: usize,
    pub(super) draws: Vec<CanvasActorDraw>,
}

impl CanvasPainter {
    /// Groups the pass's actor draws into layers. Wireframe draws are left
    /// out and reported once: the renderer has no `REN_Wire` mode.
    pub(super) fn layers(&mut self, draws: &[CanvasActorDraw]) -> Vec<CanvasLayer> {
        let mut layers: Vec<CanvasLayer> = Vec::new();
        for draw in draws {
            if draw.wireframe {
                if !self.reported_wireframe {
                    self.reported_wireframe = true;
                    self.errors
                        .push("wireframe Canvas.DrawActor calls are not drawn yet".to_owned());
                }
                continue;
            }
            match layers.last_mut() {
                Some(layer) if layer.after_tiles == draw.after_tiles => {
                    layer.draws.push(draw.clone());
                }
                _ => layers.push(CanvasLayer {
                    after_tiles: draw.after_tiles,
                    draws: vec![draw.clone()],
                }),
            }
        }
        layers
    }

    /// egui handles for the renderer's first `count` overlay layers, which
    /// [`openhp1_render::Renderer::prepare_overlay_layers`] has created.
    pub(super) fn layer_textures(
        &mut self,
        egui_renderer: &mut egui_wgpu::Renderer,
        device: &wgpu::Device,
        renderer: &openhp1_render::Renderer,
        count: usize,
    ) -> Vec<egui::TextureId> {
        for index in 0..count {
            let Some(view) = renderer.overlay_view(index) else {
                break;
            };
            if let Some(&id) = self.layer_textures.get(index) {
                egui_renderer.update_egui_texture_from_wgpu_texture(
                    device,
                    view,
                    wgpu::FilterMode::Nearest,
                    id,
                );
            } else {
                self.layer_textures
                    .push(egui_renderer.register_native_texture(
                        device,
                        view,
                        wgpu::FilterMode::Nearest,
                    ));
            }
        }
        self.layer_textures.iter().take(count).copied().collect()
    }

    /// Paints `tiles`, given in canvas pixels, under the frontend's own UI.
    /// `scale` is the render pixels per canvas pixel (see `HudScale`).
    /// `layers` are the actor layers, each with the number of tiles drawn
    /// before it; each covers the whole render target.
    pub(super) fn paint(
        &mut self,
        context: &egui::Context,
        scene: &mut LoadedScene,
        tiles: &[CanvasTile],
        layers: &[(usize, egui::TextureId)],
        scale: egui::Vec2,
        render_size: egui::Vec2,
    ) {
        if tiles.is_empty() && layers.is_empty() {
            return;
        }
        let points_per_pixel = scale / context.pixels_per_point();
        let painter = context.layer_painter(egui::LayerId::background());
        let frame =
            egui::Rect::from_min_size(egui::Pos2::ZERO, render_size / context.pixels_per_point());
        let paint_layer = |texture| {
            let mut mesh = egui::Mesh::with_texture(texture);
            mesh.add_rect_with_uv(
                frame,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            painter.add(egui::Shape::mesh(mesh));
        };
        let mut layers = layers.iter().peekable();
        for (index, tile) in tiles.iter().enumerate() {
            while let Some((_, texture)) = layers.next_if(|(after, _)| *after <= index) {
                paint_layer(*texture);
            }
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
        for (_, texture) in layers {
            paint_layer(*texture);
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
