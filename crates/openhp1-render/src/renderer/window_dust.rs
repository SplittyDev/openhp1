//! Dust drifting through the air of levels with windows, for the Modern
//! renderer.
//!
//! The motes are computed on the GPU from their number and the time. They fill
//! a box that follows the camera but keep their place in the world, and show
//! only where the light of a window or a lamp reaches them.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use openhp1_scene::{LightAnimation, RenderLight, RenderScene};

use super::{global_illumination::to_linear, modern::HDR_FORMAT, window_light::WindowLight};
use crate::Camera;

pub(super) const SHADER: &str = concat!(
    include_str!("../shaders/windows.wgsl"),
    include_str!("../shaders/window_dust.wgsl"),
);
const MOTES: u32 = 8192;
/// How many lamps light the dust at once. Matches `window_dust.wgsl`.
const MAX_LAMPS: usize = 32;
/// Dust farther away than this has faded out. Half of `DUST_BOX` in
/// `window_dust.wgsl`.
const DISTANCE: f32 = 450.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct Lamp {
    /// `w` is how far the lamp reaches.
    position: [f32; 4],
    /// Linear light; `w` is the lamp's tile of traced distances, or below
    /// zero for lights that move.
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniform {
    view_projection: [[f32; 4]; 4],
    camera: [f32; 4],
    view: [f32; 4],
    lamps: [Lamp; MAX_LAMPS],
}

pub(super) struct WindowDust {
    /// Where the scene keeps each static light, as a light map and one of its
    /// lights, with the light's tile.
    sources: Vec<([usize; 2], f32)>,
    lamps: Vec<Lamp>,
    uniform: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    windows: wgpu::BindGroup,
    reach: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
}

impl WindowDust {
    /// `None` in a level without windows.
    pub(super) fn new(
        device: &wgpu::Device,
        depth: &wgpu::TextureView,
        light: &WindowLight,
        scene: &RenderScene,
    ) -> Option<Self> {
        if !light.shines() {
            return None;
        }
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("OpenHP1 dust layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("OpenHP1 dust shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("OpenHP1 dust pipeline layout"),
            bind_group_layouts: &[Some(&layout), None, Some(&light.air_layout)],
            immediate_size: 0,
        });
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("OpenHP1 dust pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_dust"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment_dust"),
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
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenHP1 dust settings"),
            size: size_of::<Uniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let reach = light.lamp_view.clone();
        let mut dust = Self {
            sources: static_lights(scene)
                .into_iter()
                .filter_map(|(place, light_source)| {
                    let tile = light.lamp_tile(light_source.actor_index)?;
                    Some((place, tile as f32))
                })
                .collect(),
            lamps: Vec::new(),
            bind_group: bind_group(device, &layout, &uniform, depth, &reach),
            uniform,
            layout,
            windows: light.air.clone(),
            reach,
            pipeline,
        };
        dust.update(scene);
        Some(dust)
    }

    pub(super) fn resize(&mut self, device: &wgpu::Device, depth: &wgpu::TextureView) {
        self.bind_group = bind_group(device, &self.layout, &self.uniform, depth, &self.reach);
    }

    /// Follows flickering, switched and moving lights.
    pub(super) fn update(&mut self, scene: &RenderScene) {
        let fixed = self.sources.iter().filter_map(|&([lightmap, slot], tile)| {
            let light = scene.realtime_lightmaps.get(lightmap)?.lights.get(slot)?;
            lamp(&scene.light_animation, light, tile)
        });
        let moving = scene
            .dynamic_lights
            .iter()
            .filter_map(|light| lamp(&scene.light_animation, light, -1.0));
        self.lamps = fixed.chain(moving).collect();
    }

    /// Draws the dust onto `scene` and returns the draws it took.
    pub(super) fn render(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        camera: &Camera,
        size: [u32; 2],
        time: f32,
    ) -> usize {
        let height = size[1].max(1) as f32;
        let aspect = size[0] as f32 / height;
        let half_height = (camera.vertical_fov * 0.5).tan();
        let near = nearest_lamps(&self.lamps, camera.position);
        let mut lamps = [Lamp::default(); MAX_LAMPS];
        lamps[..near.len()].copy_from_slice(&near);
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::bytes_of(&Uniform {
                view_projection: camera.view_projection(aspect).to_cols_array_2d(),
                camera: camera.position.extend(time).to_array(),
                view: [
                    1.0 / (half_height * aspect),
                    1.0 / half_height,
                    2.0 * half_height / height,
                    near.len() as f32,
                ],
                lamps,
            }),
        );
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("OpenHP1 dust pass"),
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
        pass.set_bind_group(2, &self.windows, &[]);
        pass.draw(0..3, 0..MOTES);
        1
    }
}

/// Every static light once, with its place in the scene's light maps.
pub(super) fn static_lights(scene: &RenderScene) -> Vec<([usize; 2], &RenderLight)> {
    let mut found = HashMap::new();
    for (lightmap, lights) in scene.realtime_lightmaps.iter().enumerate() {
        for (slot, light) in lights.lights.iter().enumerate() {
            found
                .entry(light.actor_index)
                .or_insert(([lightmap, slot], light));
        }
    }
    let mut found = found.into_values().collect::<Vec<_>>();
    found.sort_unstable_by_key(|(_, light)| light.actor_index);
    found
}

/// The light as the dust sees it, or `None` when it gives none.
fn lamp(animation: &LightAnimation, light: &RenderLight, tile: f32) -> Option<Lamp> {
    if light.dark || light.special_lit {
        return None;
    }
    let color = to_linear(light.animated_color(animation).clamp(Vec3::ZERO, Vec3::ONE));
    (color.max_element() > 0.0 && light.world_radius > 0.0).then(|| Lamp {
        position: light.location.extend(light.world_radius).to_array(),
        color: color.extend(tile).to_array(),
    })
}

/// The lamps that may light dust around `camera`, those that reach it best
/// first.
fn nearest_lamps(lamps: &[Lamp], camera: Vec3) -> Vec<Lamp> {
    let mut near = lamps
        .iter()
        .map(|lamp| {
            let position = Vec3::new(lamp.position[0], lamp.position[1], lamp.position[2]);
            (position.distance(camera) - lamp.position[3], lamp)
        })
        .filter(|(distance, _)| *distance < DISTANCE)
        .collect::<Vec<_>>();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter()
        .take(MAX_LAMPS)
        .map(|(_, lamp)| *lamp)
        .collect()
}

fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    depth: &wgpu::TextureView,
    reach: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("OpenHP1 dust bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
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
    use openhp1_scene::LightVisibility;

    use super::*;

    #[test]
    fn dust_takes_the_lamps_that_reach_it() {
        let lamp = |x: f32, radius: f32| Lamp {
            position: [x, 0.0, 0.0, radius],
            color: [1.0, 1.0, 1.0, 0.0],
        };
        let far = lamp(5000.0, 300.0);
        let wide = lamp(5000.0, 4800.0);
        let close = lamp(100.0, 200.0);
        assert_eq!(
            nearest_lamps(&[far, wide, close], Vec3::ZERO),
            [close, wide]
        );
        let many = vec![close; MAX_LAMPS + 5];
        assert_eq!(nearest_lamps(&many, Vec3::ZERO).len(), MAX_LAMPS);
    }
    #[test]
    fn lamps_stay_where_the_scene_puts_them() {
        let light = RenderLight {
            actor_index: 0,
            source_texture: None,
            location: Vec3::new(1.0, 2.0, 3.0),
            direction: Vec3::X,
            light_type: 1,
            effect: 0,
            brightness: 255,
            hue: 0,
            saturation: 255,
            radius: 1,
            world_radius: 50.0,
            inner_falloff_scale: 1.0,
            cone: 0,
            period: 0,
            phase: 0,
            dark: false,
            special_lit: false,
            volume_brightness: 0,
            volume_fog: 0,
            volume_radius: 0,
            visibility: LightVisibility {
                width: 1,
                height: 1,
                values: vec![255],
            },
        };
        let lamp = lamp(&LightAnimation::default(), &light, 0.0).unwrap();
        assert_eq!(lamp.position, [1.0, 2.0, 3.0, 50.0]);
    }
}
