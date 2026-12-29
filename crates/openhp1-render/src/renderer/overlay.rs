//! Actors `Canvas.DrawActor` draws over the frame.
//!
//! HP2 `Engine.dll`'s `UCanvas::execDrawActor` (`0x10391c00`) has the
//! viewport's scene renderer draw one actor into the frame the Canvas also
//! draws on, after clearing the depth buffer when asked. The Canvas tiles are
//! painted later by the shell, so each run of actor draws between two tiles
//! renders into its own layer, which the shell composites in tile order. A
//! layer is drawn over transparent black against the frame's own depth buffer
//! and resolved with the frame's display settings, so it keeps the coverage
//! the shell blends it by.

use std::ops::Range;

use glam::Vec3;

use super::{DynamicVertex, HDR_FORMAT, Renderer, ScenePass, SubmissionPlan, pack_vertex_color};
use crate::unreal_to_render;

/// One actor a `Canvas.DrawActor` call draws.
pub struct OverlayActor {
    pub actor_index: usize,
    /// The actor's vertex range in the scene mesh.
    pub vertices: Range<usize>,
    /// The actor's Unreal-space positions for `vertices`. A hidden actor's
    /// drawn copy is collapsed, so the scene supplies the positions it keeps.
    pub positions: Vec<Vec3>,
    /// The actor's vertex colours, lit when the canvas drew it.
    pub colors: Vec<Vec3>,
    /// Clear the depth buffer first, so the actor covers everything drawn so
    /// far; otherwise it is depth tested against the frame.
    pub clear_z: bool,
}

#[derive(Default)]
pub(super) struct OverlayTargets {
    buffers: Option<OverlayBuffers>,
    layers: Vec<OverlayLayer>,
}

struct OverlayBuffers {
    /// Matches the scene's dynamic vertex buffer; only the drawn actors'
    /// ranges are written.
    dynamic_vertices: wgpu::Buffer,
    vertex_count: usize,
    indices: wgpu::Buffer,
    index_capacity: usize,
}

struct OverlayLayer {
    size: [u32; 2],
    /// The scene-format target, when the frame resolves through a display
    /// pass.
    scene: Option<(wgpu::Texture, wgpu::TextureView)>,
    _output: wgpu::Texture,
    output_view: wgpu::TextureView,
}

impl Renderer {
    /// Draws `layers` of `Canvas.DrawActor` actors with the camera and depth
    /// buffer of the frame [`Renderer::render`] just recorded into
    /// `encoder`. Read each layer back with [`Renderer::overlay_view`].
    pub fn render_overlays(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        viewport_size: [u32; 2],
        layers: &[Vec<OverlayActor>],
    ) -> usize {
        if layers.iter().all(Vec::is_empty) {
            return 0;
        }
        let mut plan = SubmissionPlan {
            indices: Vec::new(),
            commands: Vec::new(),
        };
        let mut commands = Vec::with_capacity(layers.len());
        let mut upload = Vec::new();
        for layer in layers {
            let mut layer_commands = Vec::with_capacity(layer.len());
            for actor in layer {
                layer_commands.push(self.submission.plan_single_actor(
                    actor.actor_index,
                    &mut plan,
                    &self.material_bindings,
                ));
            }
            commands.push(layer_commands);
        }

        let vertex_count = self.vertices.len();
        let index_count = plan.indices.len().max(1);
        let overlay = &mut self.overlay;
        let buffers = match &mut overlay.buffers {
            Some(buffers)
                if buffers.vertex_count == vertex_count
                    && buffers.index_capacity >= index_count =>
            {
                buffers
            }
            buffers => buffers.insert(OverlayBuffers::new(device, vertex_count, index_count)),
        };
        for actor in layers.iter().flatten() {
            let Some(vertices) = self.vertices.get(actor.vertices.clone()) else {
                continue;
            };
            if vertices.len() != actor.positions.len() || vertices.len() != actor.colors.len() {
                continue;
            }
            upload.clear();
            upload.extend(
                vertices
                    .iter()
                    .zip(&actor.positions)
                    .zip(&actor.colors)
                    .map(|((vertex, position), color)| {
                        let [red, green, blue, _] = pack_vertex_color(*color, 1.0);
                        DynamicVertex {
                            position: unreal_to_render(*position).to_array(),
                            // Keep the opacity the scene upload packed.
                            vertex_color: [red, green, blue, vertex.vertex_color[3]],
                            // The frame's lighting records are already in use, so
                            // the canvas actor keeps its own lit colours.
                            actor_lighting: u32::MAX,
                            flags: vertex.flags & !super::VERTEX_INDIRECT_LIGHT,
                            ..vertex.dynamic_part()
                        }
                    }),
            );
            queue.write_buffer(
                &buffers.dynamic_vertices,
                (actor.vertices.start * size_of::<DynamicVertex>()) as wgpu::BufferAddress,
                bytemuck::cast_slice(&upload),
            );
        }
        if !plan.indices.is_empty() {
            queue.write_buffer(&buffers.indices, 0, bytemuck::cast_slice(&plan.indices));
        }
        self.prepare_overlay_layers(device, viewport_size, layers.len());

        let overlay = &self.overlay;
        let buffers = overlay
            .buffers
            .as_ref()
            .expect("overlay buffers were created above");
        let mut draw_calls = 0;
        for ((actors, ranges), layer) in layers.iter().zip(&commands).zip(&overlay.layers) {
            let scene_view = layer
                .scene
                .as_ref()
                .map_or(&layer.output_view, |(_, view)| view);
            for (index, (actor, range)) in actors.iter().zip(ranges).enumerate() {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("OpenHP1 Canvas.DrawActor pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: scene_view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: if index == 0 {
                                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth.view,
                        depth_ops: Some(wgpu::Operations {
                            load: if actor.clear_z {
                                wgpu::LoadOp::Clear(1.0)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                draw_calls += self.draw_commands(
                    &mut pass,
                    &self.camera_bind_group,
                    &buffers.indices,
                    &buffers.dynamic_vertices,
                    &plan.commands[range.clone()],
                    None,
                    None,
                    None,
                    ScenePass::Overlay,
                );
            }
            if let Some(modern) = &self.modern {
                modern.resolve_overlay(device, encoder, scene_view, &layer.output_view);
                draw_calls += 1;
            } else if let Some(classic) = &self.classic_display {
                classic.resolve_overlay(device, encoder, scene_view, &layer.output_view);
                draw_calls += 1;
            }
        }
        draw_calls
    }

    /// Makes sure the first `count` overlay layers exist at `viewport_size`,
    /// so [`Renderer::overlay_view`] can be handed out before
    /// [`Renderer::render_overlays`] fills them. A layer that already fits
    /// keeps its texture.
    pub fn prepare_overlay_layers(
        &mut self,
        device: &wgpu::Device,
        viewport_size: [u32; 2],
        count: usize,
    ) {
        let size = [viewport_size[0].max(1), viewport_size[1].max(1)];
        let resolves = self.modern.is_some() || self.classic_display.is_some();
        let scene_format = if self.modern.is_some() {
            HDR_FORMAT
        } else {
            self.target_format
        };
        let layers = &mut self.overlay.layers;
        for index in 0..count {
            let fits = layers
                .get(index)
                .is_some_and(|layer| layer.size == size && layer.scene.is_some() == resolves);
            if fits {
                continue;
            }
            let layer = OverlayLayer::new(
                device,
                size,
                resolves.then_some(scene_format),
                self.target_format,
            );
            if index < layers.len() {
                layers[index] = layer;
            } else {
                layers.push(layer);
            }
        }
    }

    /// The display-ready layer [`Renderer::render_overlays`] drew last, in the
    /// target format, with premultiplied coverage in alpha.
    pub fn overlay_view(&self, layer: usize) -> Option<&wgpu::TextureView> {
        self.overlay
            .layers
            .get(layer)
            .map(|layer| &layer.output_view)
    }
}

impl OverlayBuffers {
    fn new(device: &wgpu::Device, vertex_count: usize, index_count: usize) -> Self {
        let index_capacity = index_count.next_power_of_two();
        Self {
            dynamic_vertices: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("OpenHP1 Canvas.DrawActor vertices"),
                size: (vertex_count.max(1) * size_of::<DynamicVertex>()) as wgpu::BufferAddress,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            vertex_count,
            indices: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("OpenHP1 Canvas.DrawActor indices"),
                size: (index_capacity * size_of::<u32>()) as wgpu::BufferAddress,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            index_capacity,
        }
    }
}

impl OverlayLayer {
    fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        scene_format: Option<wgpu::TextureFormat>,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let texture = |label, format| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            (texture, view)
        };
        let scene = scene_format.map(|format| texture("OpenHP1 Canvas.DrawActor scene", format));
        let (output, output_view) = texture("OpenHP1 Canvas.DrawActor layer", target_format);
        Self {
            size,
            scene,
            _output: output,
            output_view,
        }
    }
}
