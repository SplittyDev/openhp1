//! Soft halos in the air around flames and lamps, for the Modern renderer.
//!
//! Only lights that the level shows as a sprite or corona glow. Each halo is
//! a ball of light whose brightness along a view ray has an exact formula, so
//! it needs no samples, ends softly at surfaces and never shows noise.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use openhp1_scene::{LightAnimation, RenderLight, RenderScene, TextureImage};

use super::{
    global_illumination::to_linear,
    lamp_reach::{LampReach, static_lights},
    modern::HDR_FORMAT,
};
use crate::Camera;

pub(super) const SHADER: &str = concat!(
    include_str!("../shaders/lamp_reach.wgsl"),
    include_str!("../shaders/lamp_glow.wgsl"),
);
/// How far the glow of a single flame reaches.
const RADIUS: f32 = 90.0;
/// Flames closer together than this share one glow.
const CLUSTER_DISTANCE: f32 = 90.0;
const STRENGTH: f32 = 0.032;
/// Moves the glow slightly towards red. A flame's plain yellow turns green in
/// front of moonlit walls.
const WARMTH: Vec3 = Vec3::new(1.0, 0.78, 0.6);

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Glow {
    /// `w` is the radius.
    center: [f32; 4],
    /// The flame whose traced distances stand for all; `w` is their map.
    flame: [f32; 4],
    /// Linear light.
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlowCamera {
    view_projection: [[f32; 4]; 4],
    inverse_view_projection: [[f32; 4]; 4],
    position: [f32; 4],
}

/// One light that may show a flame.
struct Source {
    /// Its light map and place among that map's lights.
    place: [usize; 2],
    tile: f32,
    /// Its corona, if any.
    corona: Option<usize>,
}

/// A visible flame.
#[derive(Clone, Copy, Debug)]
struct Flame {
    position: Vec3,
    color: Vec3,
    tile: f32,
}

pub(super) struct LampGlow {
    sources: Vec<Source>,
    /// The colour of each sprite texture seen so far.
    texture_colors: std::collections::HashMap<usize, Vec3>,
    glows: Vec<Glow>,
    /// Room for one glow per source.
    glow_buffer: wgpu::Buffer,
    camera: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    reach: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
}

impl LampGlow {
    pub(super) fn new(
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
        reach: &LampReach,
        scene: &RenderScene,
    ) -> Self {
        let sources = static_lights(scene)
            .into_iter()
            .filter_map(|(place, light)| {
                Some(Source {
                    place,
                    tile: reach.tile(light.actor_index)? as f32,
                    corona: scene
                        .coronas
                        .iter()
                        .position(|corona| corona.actor_index == light.actor_index),
                })
            })
            .collect::<Vec<_>>();
        let texture_entry = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("OpenHP1 lamp glow layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1, wgpu::TextureSampleType::Depth),
                texture_entry(2, wgpu::TextureSampleType::Float { filterable: false }),
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("OpenHP1 lamp glow shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("OpenHP1 lamp glow pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("OpenHP1 lamp glow pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_glow"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Glow>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment_glow"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: add,
                        alpha: add,
                    }),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenHP1 lamp glow camera"),
            size: size_of::<GlowCamera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let glow_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenHP1 lamp glows"),
            size: (sources.len().max(1) * size_of::<Glow>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let reach = reach.view.clone();
        let mut glow = Self {
            sources,
            texture_colors: Default::default(),
            glows: Vec::new(),
            glow_buffer,
            bind_group: bind_group(device, &layout, &camera, depth, &reach),
            camera,
            layout,
            reach,
            pipeline,
        };
        glow.update(scene);
        glow
    }

    pub(super) fn resize(&mut self, device: &wgpu::Device, depth: &wgpu::TextureView) {
        self.bind_group = bind_group(device, &self.layout, &self.camera, depth, &self.reach);
    }

    /// Follows lamps that are lit, put out or flicker.
    /// Finds each light's corona again after coronas were added or removed.
    pub(super) fn relink_coronas(&mut self, scene: &RenderScene) {
        for source in &mut self.sources {
            let [lightmap, slot] = source.place;
            let light = scene
                .realtime_lightmaps
                .get(lightmap)
                .and_then(|lights| lights.lights.get(slot));
            source.corona = light.and_then(|light| {
                scene
                    .coronas
                    .iter()
                    .position(|corona| corona.actor_index == light.actor_index)
            });
        }
    }

    pub(super) fn update(&mut self, scene: &RenderScene) {
        let mut flames = Vec::new();
        for source in &self.sources {
            let [lightmap, slot] = source.place;
            let Some(light) = scene
                .realtime_lightmaps
                .get(lightmap)
                .and_then(|lights| lights.lights.get(slot))
                .filter(|light| light.light_type != 0)
            else {
                continue;
            };
            let corona = source
                .corona
                .and_then(|index| scene.coronas.get(index))
                .filter(|corona| corona.texture.is_some());
            let color = match (corona, light.source_texture) {
                (Some(corona), _) => {
                    glow_color(to_linear(corona.color.clamp(Vec3::ZERO, Vec3::ONE)))
                }
                (None, Some(texture)) => {
                    let Some(image) = scene.textures.get(texture) else {
                        continue;
                    };
                    *self
                        .texture_colors
                        .entry(texture)
                        .or_insert_with(|| flame_color(image))
                }
                (None, None) => continue,
            };
            flames.push(Flame {
                position: light.location,
                color: color * pulse(&scene.light_animation, light),
                tile: source.tile,
            });
        }
        self.glows = glows(&flames);
    }

    /// Adds the glows in view to `scene` and returns the draws it took.
    pub(super) fn render(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        camera: &Camera,
        size: [u32; 2],
    ) -> usize {
        let view_projection = camera.view_projection(size[0] as f32 / size[1].max(1) as f32);
        let visible = self
            .glows
            .iter()
            .copied()
            .filter(|glow| in_view(glow, &view_projection))
            .collect::<Vec<_>>();
        if visible.is_empty() {
            return 0;
        }
        queue.write_buffer(&self.glow_buffer, 0, bytemuck::cast_slice(&visible));
        queue.write_buffer(
            &self.camera,
            0,
            bytemuck::bytes_of(&GlowCamera {
                view_projection: view_projection.to_cols_array_2d(),
                inverse_view_projection: view_projection.inverse().to_cols_array_2d(),
                position: camera.position.extend(1.0).to_array(),
            }),
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("OpenHP1 lamp glow pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: scene,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.glow_buffer.slice(..));
        pass.draw(0..4, 0..visible.len() as u32);
        1
    }
}

/// A colour at full brightness.
fn glow_color(color: Vec3) -> Vec3 {
    if color.max_element() > 0.0 {
        color / color.max_element()
    } else {
        Vec3::ONE
    }
}

/// The colour of a flame's picture, mostly that of its bright parts.
fn flame_color(image: &TextureImage) -> Vec3 {
    glow_color(
        image
            .rgba
            .chunks_exact(4)
            .map(|pixel| {
                let [r, g, b, a] = [0, 1, 2, 3].map(|channel| f32::from(pixel[channel]) / 255.0);
                to_linear(Vec3::new(r, g, b)) * a
            })
            .sum(),
    )
}

/// How bright a flickering or pulsing light is now. Softened, because the
/// flame itself stays visible. Many flames are only sprites whose light has
/// no brightness; they glow steadily.
fn pulse(animation: &LightAnimation, light: &RenderLight) -> f32 {
    if light.brightness == 0 {
        return 1.0;
    }
    let steady = f32::from(light.brightness) / 255.0;
    0.5 + 0.5 * animation.brightness(&light.light_actor(), light.actor_index) / steady
}

/// Joins flames that stand close together, such as those of a candelabra, so
/// that they do not add up to a bright cloud.
fn glows(flames: &[Flame]) -> Vec<Glow> {
    let mut clusters = Vec::<Vec<Flame>>::new();
    for flame in flames {
        match clusters
            .iter_mut()
            .find(|cluster| cluster[0].position.distance(flame.position) < CLUSTER_DISTANCE)
        {
            Some(cluster) => cluster.push(*flame),
            None => clusters.push(vec![*flame]),
        }
    }
    clusters
        .iter()
        .map(|cluster| {
            let count = cluster.len() as f32;
            let center = cluster.iter().map(|flame| flame.position).sum::<Vec3>() / count;
            let color = cluster.iter().map(|flame| flame.color).sum::<Vec3>() / count;
            // The traced distances belong to one flame; take the middle one.
            let middle = cluster
                .iter()
                .min_by(|a, b| {
                    a.position
                        .distance_squared(center)
                        .total_cmp(&b.position.distance_squared(center))
                })
                .unwrap_or(&cluster[0]);
            let spread = cluster
                .iter()
                .map(|flame| flame.position.distance(center))
                .fold(0.0, f32::max);
            Glow {
                center: center.extend(RADIUS + spread * 0.5).to_array(),
                flame: middle.position.extend(middle.tile).to_array(),
                color: (color * WARMTH * STRENGTH * count.powf(0.15))
                    .extend(0.0)
                    .to_array(),
            }
        })
        .collect()
}

fn in_view(glow: &Glow, view_projection: &Mat4) -> bool {
    let [x, y, z, radius] = glow.center;
    let center = Vec3::new(x, y, z).extend(1.0);
    let rows = view_projection.transpose();
    let (x, y, w) = (rows.x_axis, rows.y_axis, rows.w_axis);
    [w + x, w - x, w + y, w - y, w]
        .into_iter()
        .all(|plane| plane.dot(center) + plane.truncate().length() * radius >= 0.0)
}

fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    camera: &wgpu::Buffer,
    depth: &wgpu::TextureView,
    reach: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("OpenHP1 lamp glow bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(depth),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(reach),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::lamp_reach::tests::light;

    #[test]
    fn flames_of_one_candelabra_share_a_glow() {
        let flame = |x: f32, color: Vec3| Flame {
            position: Vec3::new(x, 0.0, 0.0),
            color,
            tile: x,
        };
        let glows = glows(&[
            flame(0.0, Vec3::X),
            flame(10.0, Vec3::X),
            flame(20.0, Vec3::X),
            flame(500.0, Vec3::Z),
        ]);
        assert_eq!(glows.len(), 2);
        assert_eq!(glows[0].center[0], 10.0);
        assert_eq!(glows[0].center[3], RADIUS + 5.0);
        assert_eq!(glows[0].flame, [10.0, 0.0, 0.0, 10.0]);
        // Three flames glow more than one, but not three times as much.
        assert!(glows[0].color[0] > STRENGTH && glows[0].color[0] < STRENGTH * 2.0);
        assert_eq!(glows[1].color, [0.0, 0.0, STRENGTH * WARMTH.z, 0.0]);
    }

    #[test]
    fn glows_keep_their_hue_and_sprites_without_light_stay_lit() {
        assert_eq!(
            glow_color(Vec3::new(0.5, 0.25, 0.0)),
            Vec3::new(1.0, 0.5, 0.0)
        );
        assert_eq!(glow_color(Vec3::ZERO), Vec3::ONE);
        let animation = LightAnimation::default();
        let mut candle = light(0, Vec3::ZERO);
        assert_eq!(pulse(&animation, &candle), 1.0);
        candle.brightness = 0;
        assert_eq!(pulse(&animation, &candle), 1.0);
    }
}
