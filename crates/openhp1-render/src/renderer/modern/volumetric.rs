use std::{
    collections::{HashMap, HashSet},
    mem::size_of,
};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use openhp1_scene::{Corona, RenderLight, RenderScene, TextureImage};
use wgpu::util::DeviceExt;

use crate::{Camera, VolumetricDebugView, VolumetricTuning};

use super::{super::global_illumination::to_linear, HDR_FORMAT};

mod casters;
mod point_shadow;

use casters::ShadowCasters;
use point_shadow::{MAX_POINT_SHADOWS, PointShadowRenderer, fixture_energy_scales, point_fixtures};

const SHADER: &str = concat!(
    include_str!("../../shaders/modern/volumetric_noise.wgsl"),
    include_str!("../../shaders/modern/volumetric.wgsl"),
);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct VolumetricUniform {
    view_projection: [[f32; 4]; 4],
    inverse_view_projection: [[f32; 4]; 4],
    camera_position: [f32; 4],
    camera_forward: [f32; 4],
    projection: [f32; 4],
    haze: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct VolumetricInstance {
    position_radius: [f32; 4],
    color_fog: [f32; 4],
    profile: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct VolumetricLightKey {
    actor_index: usize,
    source_texture: Option<usize>,
    location: Vec3,
    effect: u8,
    brightness: u8,
    hue: u8,
    saturation: u8,
    volume_brightness: u8,
    volume_fog: u8,
    volume_radius: u8,
}

const LOCAL_LIGHT_SATURATION: f32 = 0.5;

impl From<&RenderLight> for VolumetricLightKey {
    fn from(light: &RenderLight) -> Self {
        Self {
            actor_index: light.actor_index,
            source_texture: light.source_texture,
            location: light.location,
            effect: light.effect,
            brightness: light.brightness,
            hue: light.hue,
            saturation: light.saturation,
            volume_brightness: light.volume_brightness,
            volume_fog: light.volume_fog,
            volume_radius: light.volume_radius,
        }
    }
}

/// Draws the fog that levels place around their lights.
pub(super) struct VolumetricRenderer {
    casters: ShadowCasters,
    point_shadows: PointShadowRenderer,
    uniform: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    instance_buffer: wgpu::Buffer,
    instance_actor_indices: Vec<usize>,
    instances: Vec<VolumetricInstance>,
    instance_count: usize,
    point_volume_buffer: wgpu::Buffer,
    point_volume_count: usize,
    texture_colors: HashMap<usize, Vec3>,
    light_keys: Vec<VolumetricLightKey>,
    coronas: Vec<Corona>,
    light_inputs_dirty: bool,
    tuning: VolumetricTuning,
}

impl VolumetricRenderer {
    pub(super) fn new(
        device: &wgpu::Device,
        depth_view: &wgpu::TextureView,
        scene: &RenderScene,
    ) -> Self {
        let texture_colors = source_texture_colors(scene);
        let fixtures = point_fixtures(scene, &texture_colors);
        let casters = ShadowCasters::new(device, scene);
        let point_shadows =
            PointShadowRenderer::new(device, fixtures.clone(), scene.corona_visibility.clone());
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenHP1 volumetric lighting camera"),
            size: size_of::<VolumetricUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("OpenHP1 volumetric lighting layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::CubeArray,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let bind_group = bind_group(
            device,
            &layout,
            depth_view,
            &uniform,
            &point_shadows.view,
            &point_shadows.sampler,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("OpenHP1 volumetric lighting shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("OpenHP1 volumetric lighting pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = pipeline(device, &pipeline_layout, &shader);
        let (instance_actor_indices, instances) = instances(scene, &fixtures);
        let instance_count = instances.len();
        let instance_buffer = instance_buffer(device, &instances);
        let point_volume_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenHP1 shadowed point volume instances"),
            size: (MAX_POINT_SHADOWS * size_of::<VolumetricInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tuning = VolumetricTuning::default();
        Self {
            casters,
            point_shadows,
            uniform,
            layout,
            bind_group,
            pipeline,
            instance_buffer,
            instance_actor_indices,
            instances,
            instance_count,
            point_volume_buffer,
            point_volume_count: 0,
            texture_colors,
            light_keys: volumetric_light_keys(scene),
            coronas: scene.coronas.clone(),
            light_inputs_dirty: false,
            tuning,
        }
    }

    pub(super) fn set_tuning(&mut self, tuning: VolumetricTuning) {
        self.tuning = tuning;
    }

    pub(super) fn resize(&mut self, device: &wgpu::Device, depth_view: &wgpu::TextureView) {
        self.bind_group = bind_group(
            device,
            &self.layout,
            depth_view,
            &self.uniform,
            &self.point_shadows.view,
            &self.point_shadows.sampler,
        );
    }

    /// Follows the scene. Without a device it returns `false` when a buffer
    /// needs another size.
    pub(super) fn update(
        &mut self,
        device: Option<&wgpu::Device>,
        queue: &wgpu::Queue,
        scene: &RenderScene,
    ) -> bool {
        let light_inputs_changed = self.light_inputs_dirty
            || self.coronas != scene.coronas
            || !volumetric_light_keys_match(scene, &self.light_keys);
        let fixtures = if light_inputs_changed {
            refresh_source_texture_colors(&mut self.texture_colors, scene);
            let fixtures = point_fixtures(scene, &self.texture_colors);
            let (instance_actor_indices, instances) = instances(scene, &fixtures);
            if instances.len() != self.instances.len() {
                let Some(device) = device else {
                    return false;
                };
                self.instance_buffer = instance_buffer(device, &instances);
            }
            self.instance_actor_indices = instance_actor_indices;
            self.instances = instances;
            self.light_keys = volumetric_light_keys(scene);
            self.coronas.clone_from(&scene.coronas);
            self.light_inputs_dirty = false;
            Some(fixtures)
        } else {
            None
        };
        let Some(shadow_changes) = self.casters.update(device, queue, scene) else {
            // The next update has to pass the fixtures on.
            self.light_inputs_dirty |= fixtures.is_some();
            return false;
        };
        self.point_shadows.update(fixtures, shadow_changes);
        true
    }

    pub(super) fn update_textures(&mut self, textures: &[TextureImage], changed: &[usize]) -> bool {
        if changed
            .iter()
            .any(|index| self.texture_colors.contains_key(index))
        {
            self.light_inputs_dirty = true;
        }
        update_source_texture_colors(&mut self.texture_colors, textures, changed)
    }

    pub(super) fn prepare_frame(
        &mut self,
        queue: &wgpu::Queue,
        camera: &Camera,
        viewport_size: [u32; 2],
        elapsed_time: f32,
    ) {
        self.casters.upload(queue);
        let aspect = viewport_size[0] as f32 / viewport_size[1].max(1) as f32;
        let view_projection = camera.view_projection(aspect);
        let tan_half_fov = (camera.vertical_fov * 0.5).tan();
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::bytes_of(&VolumetricUniform {
                view_projection: view_projection.to_cols_array_2d(),
                inverse_view_projection: view_projection.inverse().to_cols_array_2d(),
                camera_position: camera
                    .position
                    .extend(self.tuning.debug_view.shader_id() as f32)
                    .to_array(),
                camera_forward: camera.forward().extend(0.0).to_array(),
                projection: [
                    tan_half_fov * aspect,
                    tan_half_fov,
                    camera.near,
                    elapsed_time,
                ],
                haze: [
                    self.tuning.haze_size,
                    self.tuning.haze_density,
                    self.tuning.haze_opacity,
                    self.tuning.haze_speed,
                ],
            }),
        );
        let (shadowed_actor_indices, point_volumes) =
            self.point_shadows.prepare(queue, camera, aspect);
        let instances = unshadowed_instances(
            &self.instance_actor_indices,
            &self.instances,
            &shadowed_actor_indices,
        );
        self.instance_count = instances.len();
        if !instances.is_empty() {
            queue.write_buffer(&self.instance_buffer, 0, bytemuck::cast_slice(&instances));
        }
        self.point_volume_count = point_volumes.len();
        if !point_volumes.is_empty() {
            queue.write_buffer(
                &self.point_volume_buffer,
                0,
                bytemuck::cast_slice(&point_volumes),
            );
        }
    }

    pub(super) fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> usize {
        let shadow_passes = self.point_shadows.render(encoder, &self.casters);
        if self.instance_count == 0 && self.point_volume_count == 0 {
            return shadow_passes;
        }
        let debug_view = self.tuning.debug_view;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("OpenHP1 additive volumetric lighting pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        if self.instance_count != 0 && debug_view != VolumetricDebugView::LocalVisibility {
            pass.set_vertex_buffer(0, self.instance_buffer.slice(..));
            pass.draw(0..6, 0..self.instance_count as u32);
        }
        if self.point_volume_count != 0 {
            pass.set_vertex_buffer(0, self.point_volume_buffer.slice(..));
            let count = if debug_view == VolumetricDebugView::LocalVisibility {
                1
            } else {
                self.point_volume_count
            };
            pass.draw(0..6, 0..count as u32);
        }
        shadow_passes + 1
    }
}

fn instances(
    scene: &RenderScene,
    fixtures: &[point_shadow::PointFixture],
) -> (Vec<usize>, Vec<VolumetricInstance>) {
    let mut seen = HashSet::new();
    let fixture_energy_scales = fixture_energy_scales(fixtures);
    let corona_lights = scene
        .coronas
        .iter()
        .filter(|corona| corona.texture.is_some())
        .map(|corona| corona.actor_index)
        .collect::<HashSet<_>>();
    volumetric_lights(scene)
        .filter(|light| {
            light.actor_index != usize::MAX
                && (light.brightness != 0
                    || light.source_texture.is_some()
                    || corona_lights.contains(&light.actor_index))
                && light.effect != 4
                && light.volume_radius != 0
                && light.volume_brightness != 0
                && seen.insert(light.actor_index)
        })
        .map(|light| {
            let energy_scale = fixture_energy_scales
                .get(&light.actor_index)
                .copied()
                .unwrap_or(1.0);
            (light.actor_index, instance(light, energy_scale))
        })
        .unzip()
}

fn unshadowed_instances(
    actor_indices: &[usize],
    instances: &[VolumetricInstance],
    shadowed_actor_indices: &[usize],
) -> Vec<VolumetricInstance> {
    actor_indices
        .iter()
        .zip(instances)
        .filter_map(|(actor_index, instance)| {
            (!shadowed_actor_indices.contains(actor_index)).then_some(*instance)
        })
        .collect()
}

fn instance(light: &RenderLight, energy_scale: f32) -> VolumetricInstance {
    // UE1 mixes fog at half brightness in display space, four times as dense as
    // the light's brightness and twice as opaque as `VolumeFog`.
    let color = to_linear(light.source_color() * 0.5);
    let brightness = f32::from(light.brightness) / 255.0;
    let thickness = brightness * f32::from(light.volume_brightness) / 64.0 * 4.0;
    VolumetricInstance {
        position_radius: light.location.extend(volume_radius(light)).to_array(),
        color_fog: color
            .extend((f32::from(light.volume_fog) / 255.0 * 2.0).min(1.0))
            .to_array(),
        profile: [thickness * energy_scale, 0.0, 0.0, 0.0],
    }
}

fn local_scattering_color(color: Vec3) -> Vec3 {
    let luminance = color.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    Vec3::splat(luminance).lerp(color, LOCAL_LIGHT_SATURATION)
}

fn volume_radius(light: &RenderLight) -> f32 {
    (f32::from(light.volume_radius) + 1.0) * 25.0
}

fn source_texture_colors(scene: &RenderScene) -> HashMap<usize, Vec3> {
    let mut colors = HashMap::new();
    refresh_source_texture_colors(&mut colors, scene);
    colors
}

fn volumetric_lights(scene: &RenderScene) -> impl Iterator<Item = &RenderLight> {
    scene
        .realtime_lightmaps
        .iter()
        .flat_map(|lightmap| &lightmap.lights)
        .filter(|light| light.light_type != 0)
}

fn volumetric_light_keys(scene: &RenderScene) -> Vec<VolumetricLightKey> {
    volumetric_lights(scene)
        .map(VolumetricLightKey::from)
        .collect()
}

fn volumetric_light_keys_match(scene: &RenderScene, keys: &[VolumetricLightKey]) -> bool {
    let mut lights = volumetric_lights(scene);
    keys.iter()
        .all(|key| lights.next().is_some_and(|light| *key == light.into()))
        && lights.next().is_none()
}

fn refresh_source_texture_colors(colors: &mut HashMap<usize, Vec3>, scene: &RenderScene) {
    let indices = scene
        .realtime_lightmaps
        .iter()
        .flat_map(|lightmap| &lightmap.lights)
        .filter_map(|light| light.source_texture)
        .collect::<HashSet<_>>();
    colors.retain(|index, _| indices.contains(index));
    for index in indices {
        if let Some(texture) = scene.textures.get(index) {
            colors
                .entry(index)
                .or_insert_with(|| texture_light_color(texture));
        }
    }
}

fn update_source_texture_colors(
    colors: &mut HashMap<usize, Vec3>,
    textures: &[TextureImage],
    changed: &[usize],
) -> bool {
    for &index in changed {
        if let Some(color) = colors.get_mut(&index) {
            let Some(texture) = textures.get(index) else {
                return false;
            };
            *color = texture_light_color(texture);
        }
    }
    true
}

fn texture_light_color(texture: &TextureImage) -> Vec3 {
    let chroma = texture.rgba.chunks_exact(4).fold(Vec3::ZERO, |sum, pixel| {
        let rgb = Vec3::new(pixel[0] as f32, pixel[1] as f32, pixel[2] as f32) / 255.0;
        let alpha = pixel[3] as f32 / 255.0;
        sum + (rgb - Vec3::splat(rgb.min_element())) * alpha * rgb.max_element()
    });
    let peak = chroma.max_element();
    if peak > 0.001 {
        chroma / peak
    } else {
        Vec3::ONE
    }
}

fn instance_buffer(device: &wgpu::Device, instances: &[VolumetricInstance]) -> wgpu::Buffer {
    let fallback = VolumetricInstance::zeroed();
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("OpenHP1 volumetric light instances"),
        contents: if instances.is_empty() {
            bytemuck::bytes_of(&fallback)
        } else {
            bytemuck::cast_slice(instances)
        },
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
    })
}

fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    depth_view: &wgpu::TextureView,
    uniform: &wgpu::Buffer,
    point_shadows: &wgpu::TextureView,
    point_shadow_sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("OpenHP1 volumetric lighting bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(point_shadows),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(point_shadow_sampler),
            },
        ],
    })
}

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("OpenHP1 volumetric lighting pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex_volume"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<VolumetricInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x4,
                    1 => Float32x4,
                    2 => Float32x4,
                ],
            })],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fragment_volume"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: HDR_FORMAT,
                blend: Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use openhp1_scene::{Corona, LightVisibility, RenderLightmap, SurfaceMaterial, TriangleMesh};

    use super::*;

    fn light(actor_index: usize, volume_radius: u8) -> RenderLight {
        RenderLight {
            special_lit: false,
            actor_index,
            source_texture: None,
            location: Vec3::new(1.0, 2.0, 3.0),
            direction: -Vec3::Z,
            light_type: 1,
            effect: 0,
            brightness: 64,
            hue: 10,
            saturation: 20,
            radius: 7,
            world_radius: 200.0,
            inner_falloff_scale: 1.0,
            cone: 128,
            period: 0,
            phase: 0,
            dark: false,
            volume_brightness: 64,
            volume_fog: 128,
            volume_radius,
            visibility: LightVisibility {
                width: 1,
                height: 1,
                values: vec![255],
            },
        }
    }

    #[test]
    fn volumetric_light_key_tracks_only_volumetric_inputs() {
        let light = light(3, 7);
        let key = VolumetricLightKey::from(&light);
        let mut changed = light.clone();
        changed.direction = Vec3::X;
        changed.radius = 200;
        changed.cone = 32;
        changed.visibility.values[0] = 0;
        assert_eq!(VolumetricLightKey::from(&changed), key);

        changed.volume_fog += 1;
        assert_ne!(VolumetricLightKey::from(&changed), key);
    }

    #[test]
    fn only_lights_with_authored_fog_show_it_and_once() {
        let mut zero_brightness_corona = light(4, 0);
        zero_brightness_corona.brightness = 0;
        let mut visible_sprite = light(7, 0);
        visible_sprite.brightness = 0;
        visible_sprite.source_texture = Some(0);
        let mut large_fallback = light(5, 0);
        large_fallback.radius = 255;
        let scene = RenderScene {
            dynamic_lights: Vec::new(),
            light_animation: Default::default(),
            mesh: TriangleMesh::default(),
            textures: vec![TextureImage {
                width: 2,
                height: 1,
                logical_width: 2,
                logical_height: 1,
                rgba: vec![255, 255, 255, 255, 255, 128, 0, 255],
                mips: Vec::new(),
            }],
            lightmaps: Vec::new(),
            realtime_lightmaps: vec![
                RenderLightmap {
                    special_lit: false,
                    ambient: Vec3::ZERO,
                    lights: vec![
                        light(3, 7),
                        zero_brightness_corona,
                        light(6, 0),
                        large_fallback,
                        visible_sprite,
                    ],
                },
                RenderLightmap {
                    special_lit: false,
                    ambient: Vec3::ZERO,
                    lights: vec![light(3, 7)],
                },
            ],
            coronas: vec![
                Corona {
                    actor_index: 4,
                    location: Vec3::ZERO,
                    texture: Some(0),
                    draw_scale: 1.0,
                    color: Vec3::ONE,
                    static_leaf_orders: Vec::new(),
                    dynamic_light_radius: None,
                    dynamic_admission_radius: None,
                    dynamic_leaves: Vec::new(),
                    light_brightness: 0,
                },
                Corona {
                    actor_index: 5,
                    location: Vec3::ZERO,
                    texture: Some(0),
                    draw_scale: 1.0,
                    color: Vec3::ONE,
                    static_leaf_orders: Vec::new(),
                    dynamic_light_radius: None,
                    dynamic_admission_radius: None,
                    dynamic_leaves: Vec::new(),
                    light_brightness: 0,
                },
            ],
            corona_visibility: Default::default(),
            actor_submissions: Vec::new(),
            surface_materials: Vec::<SurfaceMaterial>::new(),
            transmission_masks: Default::default(),
            warp_portals: Vec::new(),
            sky_zone: None,
            light_rays: Vec::new(),
            vertex_opacities: Vec::new(),
            actor_lighting: Vec::new(),
        };
        let fixtures = point_fixtures(&scene, &source_texture_colors(&scene));
        let (actor_indices, instances) = instances(&scene, &fixtures);
        assert_eq!(actor_indices, [3]);
        assert_eq!(instances[0].position_radius, [1.0, 2.0, 3.0, 200.0]);
        // Overlapping fog never gets brighter than half the display's range.
        assert!(
            instances[0].color_fog[..3]
                .iter()
                .all(|&value| value < 0.22)
        );
        assert_eq!(instances[0].color_fog[3], 1.0);
        assert!((instances[0].profile[0] - 64.0 / 255.0 * 4.0).abs() < 0.0001);
        // Without a lamp, no shadowed volume takes the authored fog's place.
        assert!(fixtures.is_empty());
    }

    #[test]
    fn local_scattering_keeps_warmth_without_pure_yellow() {
        let color = local_scattering_color(Vec3::new(1.0, 1.0, 0.0));
        assert!(color.x > color.z);
        assert!(color.z > 0.4);
        assert!((color.dot(Vec3::new(0.2126, 0.7152, 0.0722)) - 0.9278).abs() < 0.0001);
    }

    #[test]
    fn shadowed_lights_do_not_keep_an_unshadowed_volume() {
        let instances = [
            VolumetricInstance {
                position_radius: [1.0; 4],
                color_fog: [1.0; 4],
                profile: [1.0; 4],
            },
            VolumetricInstance {
                position_radius: [2.0; 4],
                color_fog: [2.0; 4],
                profile: [2.0; 4],
            },
        ];
        let unshadowed = unshadowed_instances(&[3, 7], &instances, &[7]);
        assert_eq!(unshadowed.len(), 1);
        assert_eq!(unshadowed[0].position_radius, [1.0; 4]);
    }

    #[test]
    fn refreshes_only_reported_source_texture_colors() {
        let textures = [TextureImage {
            width: 1,
            height: 1,
            logical_width: 1,
            logical_height: 1,
            rgba: vec![255, 0, 0, 255],
            mips: Vec::new(),
        }];
        let mut colors = HashMap::from([(0, Vec3::ZERO)]);
        assert!(update_source_texture_colors(&mut colors, &textures, &[]));
        assert_eq!(colors[&0], Vec3::ZERO);
        assert!(update_source_texture_colors(&mut colors, &textures, &[0]));
        assert_eq!(colors[&0], Vec3::X);
    }

    #[test]
    fn shader_and_gpu_layout_are_valid() {
        let module = wgpu::naga::front::wgsl::parse_str(SHADER).unwrap();
        wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
        assert_eq!(size_of::<VolumetricUniform>(), 192);
        assert_eq!(size_of::<VolumetricInstance>(), 48);
    }
}
