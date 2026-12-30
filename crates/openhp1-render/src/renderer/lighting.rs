use std::{mem::size_of, ops::Range};

use bytemuck::{Pod, Zeroable};
use openhp1_scene::{ActorLighting, LightmapImage, RenderScene, unreal_to_render};
use wgpu::util::DeviceExt;

use super::{
    actor_shadow::ActorShadows,
    atlas::{AtlasRectangle, build_lightmap_atlas},
    global_illumination::GlobalIllumination,
    pipeline::texture,
    window_light::WindowLight,
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuLightmap {
    ambient: [f32; 4],
    light_range: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuLight {
    position_radius: [f32; 4],
    direction_outer: [f32; 4],
    color: [f32; 4],
    visibility: [f32; 4],
    effect: [u32; 4],
    animation: [i32; 4],
}

/// An actor's gathered lighting: the terms `FLightManager::LightAndFog`
/// shades every vertex with, in render space.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct GpuActor {
    /// `w` is `2 * ScaleGlow`.
    ambient: [f32; 4],
    /// `w` is the specular scale.
    eye: [f32; 4],
    /// The specular threshold, whether incidence wraps, and the light count.
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct GpuActorLight {
    position_radius: [f32; 4],
    /// `w` is the falloff's inverse range.
    color: [f32; 4],
    /// `w` is `LightSource`.
    direction: [f32; 4],
    /// Whether the light darkens, and its shadow identity.
    flags: [u32; 4],
}

/// Lights kept per actor. The light manager shades with at most three plus
/// those still fading out. Matches `ACTOR_LIGHTS` in `scene.wgsl`.
const ACTOR_LIGHTS: usize = 8;

/// The light manager's two random tables.
const LIGHT_RANDOMS: usize = 512;

/// `LE_SlowWave`, `LE_FastWave` and `LE_Interference`: the effects whose
/// shader code reads `GpuLight::animation`.
const WAVE_EFFECTS: [u8; 3] = [5, 6, 16];

/// The fresh random table followed by the drifting one.
fn light_randoms(scene: &RenderScene) -> Vec<f32> {
    let randoms = &scene.light_animation.randoms;
    randoms
        .fresh()
        .iter()
        .chain(randoms.watery())
        .copied()
        .collect()
}

/// The fewest dynamic-light slots allocated, so a light turning on does not
/// rebuild the lighting resources.
const MIN_DYNAMIC_LIGHT_SLOTS: usize = 16;

pub(super) struct ModernLighting {
    lightmap_buffer: wgpu::Buffer,
    light_buffer: wgpu::Buffer,
    dynamic_light_buffer: wgpu::Buffer,
    dynamic_light_slots: usize,
    random_buffer: wgpu::Buffer,
    actor_buffer: wgpu::Buffer,
    actor_light_buffer: wgpu::Buffer,
    /// What `actor_buffer` and `actor_light_buffer` hold.
    actors: Vec<GpuActor>,
    actor_lights: Vec<GpuActorLight>,
    pub(super) bind_group: wgpu::BindGroup,
    /// What `lightmap_buffer` and `light_buffer` hold.
    lightmaps: Vec<GpuLightmap>,
    lights: Vec<GpuLight>,
    visibility_rectangles: Vec<AtlasRectangle>,
    atlas_size: [u32; 2],
    memory_bytes: usize,
    _visibility_texture: wgpu::Texture,
}

impl ModernLighting {
    pub(super) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("OpenHP1 modern lighting layout"),
            entries: &[
                storage_layout_entry(0),
                storage_layout_entry(1),
                storage_layout_entry(4),
                storage_layout_entry(5),
                storage_layout_entry(6),
                storage_layout_entry(7),
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage_layout_entry(12),
                wgpu::BindGroupLayoutEntry {
                    binding: 13,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 15,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_layout_entry(
                    16,
                    wgpu::TextureSampleType::Uint,
                    wgpu::TextureViewDimension::D3,
                ),
                texture_layout_entry(
                    17,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2Array,
                ),
                texture_layout_entry(
                    18,
                    wgpu::TextureSampleType::Float { filterable: false },
                    wgpu::TextureViewDimension::D2Array,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 19,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture_layout_entry(
                    20,
                    wgpu::TextureSampleType::Depth,
                    wgpu::TextureViewDimension::D2Array,
                ),
                wgpu::BindGroupLayoutEntry {
                    binding: 21,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 14,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::CubeArray,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        })
    }

    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        scene: &RenderScene,
        shadows: &ActorShadows,
        indirect: &GlobalIllumination,
        windows: &WindowLight,
    ) -> Self {
        let visibility_images = visibility_images(scene);
        let atlas =
            build_lightmap_atlas(&visibility_images, device.limits().max_texture_dimension_2d);
        let atlas_size = [atlas.image.width, atlas.image.height];
        let (lightmaps, lights) = gpu_data(scene, &atlas.rectangles, atlas_size);
        let lightmap_buffer = storage_buffer(device, "OpenHP1 modern lightmaps", &lightmaps);
        let light_buffer = storage_buffer(device, "OpenHP1 modern lights", &lights);
        let dynamic_light_slots = scene
            .dynamic_lights
            .len()
            .next_power_of_two()
            .max(MIN_DYNAMIC_LIGHT_SLOTS);
        let dynamic_light_buffer = storage_buffer(
            device,
            "OpenHP1 modern dynamic lights",
            &dynamic_gpu_lights(scene, dynamic_light_slots),
        );
        let random_buffer = storage_buffer(
            device,
            "OpenHP1 modern light randoms",
            &light_randoms(scene),
        );
        let slots = scene
            .actor_lighting
            .len()
            .max(scene.actor_submissions.len())
            .next_power_of_two();
        let (actors, actor_lights) = gpu_actors(&scene.actor_lighting, slots);
        let actor_buffer = storage_buffer(device, "OpenHP1 modern actors", &actors);
        let actor_light_buffer =
            storage_buffer(device, "OpenHP1 modern actor lights", &actor_lights);
        let visibility_texture = texture(
            device,
            queue,
            "OpenHP1 authored visibility atlas",
            &atlas.image,
        );
        let visibility_view = visibility_texture.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("OpenHP1 authored visibility sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("OpenHP1 modern lighting bind group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: lightmap_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: light_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: dynamic_light_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: random_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: actor_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: actor_light_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: shadows.slot_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&shadows.view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::Sampler(&shadows.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: indirect.grid_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: indirect.probe_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 13,
                    resource: wgpu::BindingResource::TextureView(&indirect.cell_view),
                },
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: windows.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::TextureView(&windows.cell_view),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: wgpu::BindingResource::TextureView(&windows.picture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(&windows.depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 19,
                    resource: wgpu::BindingResource::Sampler(&windows.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 20,
                    resource: wgpu::BindingResource::TextureView(&windows.shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 21,
                    resource: wgpu::BindingResource::Sampler(&windows.shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 14,
                    resource: wgpu::BindingResource::TextureView(&indirect.distance_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&visibility_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        Self {
            lightmap_buffer,
            light_buffer,
            dynamic_light_buffer,
            dynamic_light_slots,
            random_buffer,
            actor_buffer,
            actor_light_buffer,
            bind_group,
            visibility_rectangles: atlas.rectangles,
            atlas_size,
            memory_bytes: atlas.image.rgba.len()
                + lightmaps.len() * size_of::<GpuLightmap>()
                + (lights.len() + dynamic_light_slots) * size_of::<GpuLight>()
                + LIGHT_RANDOMS * size_of::<f32>()
                + size_of_val(actors.as_slice())
                + size_of_val(actor_lights.as_slice())
                + indirect.memory_bytes()
                + windows.memory_bytes(),
            actors,
            actor_lights,
            lightmaps,
            lights,
            _visibility_texture: visibility_texture,
        }
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.memory_bytes
    }

    /// Whether every surface still has the lights and visibility masks it was
    /// built with.
    pub(super) fn lights_same_surfaces(&self, scene: &RenderScene) -> bool {
        scene.realtime_lightmaps.len() == self.lightmaps.len()
            && scene
                .realtime_lightmaps
                .iter()
                .map(|lightmap| lightmap.lights.len())
                .sum::<usize>()
                == self.lights.len()
            && scene
                .realtime_lightmaps
                .iter()
                .flat_map(|lightmap| &lightmap.lights)
                .zip(&self.visibility_rectangles)
                .all(|(light, rectangle)| {
                    light.visibility.width == rectangle.width
                        && light.visibility.height == rectangle.height
                })
    }

    pub(super) fn update(&mut self, queue: &wgpu::Queue, scene: &RenderScene) -> bool {
        if scene.dynamic_lights.len() > self.dynamic_light_slots
            || scene.actor_lighting.len() > self.actors.len()
            || !self.lights_same_surfaces(scene)
        {
            return false;
        }
        let (lightmaps, lights) = gpu_data(scene, &self.visibility_rectangles, self.atlas_size);
        upload_changes(queue, &self.lightmap_buffer, &mut self.lightmaps, lightmaps);
        upload_changes(queue, &self.light_buffer, &mut self.lights, lights);
        let (actors, actor_lights) = gpu_actors(&scene.actor_lighting, self.actors.len());
        upload_changes(queue, &self.actor_buffer, &mut self.actors, actors);
        upload_changes(
            queue,
            &self.actor_light_buffer,
            &mut self.actor_lights,
            actor_lights,
        );
        queue.write_buffer(
            &self.dynamic_light_buffer,
            0,
            bytemuck::cast_slice(&dynamic_gpu_lights(scene, self.dynamic_light_slots)),
        );
        queue.write_buffer(
            &self.random_buffer,
            0,
            bytemuck::cast_slice(&light_randoms(scene)),
        );
        true
    }
}

/// Replaces `current`, the contents of `buffer`, with `next` of the same
/// length and uploads the blocks that differ.
fn upload_changes<T: Pod>(
    queue: &wgpu::Queue,
    buffer: &wgpu::Buffer,
    current: &mut Vec<T>,
    next: Vec<T>,
) {
    const BLOCK: usize = 64;
    debug_assert_eq!(current.len(), next.len());
    for blocks in changed_blocks(current, &next, BLOCK) {
        queue.write_buffer(
            buffer,
            (blocks.start * size_of::<T>()) as wgpu::BufferAddress,
            bytemuck::cast_slice(&next[blocks]),
        );
    }
    *current = next;
}

/// The runs of `block`-sized blocks in which `current` and `next` differ.
fn changed_blocks<T: Pod>(current: &[T], next: &[T], block: usize) -> Vec<Range<usize>> {
    let mut changed: Vec<Range<usize>> = Vec::new();
    for (index, (old, new)) in current.chunks(block).zip(next.chunks(block)).enumerate() {
        if bytemuck::cast_slice::<T, u8>(old) == bytemuck::cast_slice::<T, u8>(new) {
            continue;
        }
        let start = index * block;
        match changed.last_mut() {
            Some(last) if last.end == start => last.end = start + new.len(),
            _ => changed.push(start..start + new.len()),
        }
    }
    changed
}

fn texture_layout_entry(
    binding: u32,
    sample_type: wgpu::TextureSampleType,
    view_dimension: wgpu::TextureViewDimension,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    }
}

fn storage_layout_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn storage_buffer<T: Pod>(device: &wgpu::Device, label: &str, values: &[T]) -> wgpu::Buffer {
    let bytes = bytemuck::cast_slice(values);
    let zero = T::zeroed();
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: if bytes.is_empty() {
            bytemuck::bytes_of(&zero)
        } else {
            bytes
        },
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    })
}

fn visibility_images(scene: &RenderScene) -> Vec<LightmapImage> {
    scene
        .realtime_lightmaps
        .iter()
        .flat_map(|lightmap| &lightmap.lights)
        .map(|light| LightmapImage {
            width: light.visibility.width,
            height: light.visibility.height,
            rgba: light
                .visibility
                .values
                .iter()
                .flat_map(|&value| [value, value, value, 255])
                .collect(),
        })
        .collect()
}

fn gpu_data(
    scene: &RenderScene,
    visibility_rectangles: &[AtlasRectangle],
    atlas_size: [u32; 2],
) -> (Vec<GpuLightmap>, Vec<GpuLight>) {
    use rayon::prelude::*;
    // Each light depends only on its own scene data, so they pack in
    // parallel in their authored order.
    let sources = scene
        .realtime_lightmaps
        .iter()
        .flat_map(|lightmap| &lightmap.lights)
        .zip(visibility_rectangles)
        .collect::<Vec<_>>();
    let lights = sources
        .par_iter()
        .with_min_len(256)
        .map(|(light, region)| {
            gpu_light(
                light,
                [
                    region.width as f32 / atlas_size[0] as f32,
                    region.height as f32 / atlas_size[1] as f32,
                    region.x as f32 / atlas_size[0] as f32,
                    region.y as f32 / atlas_size[1] as f32,
                ],
                0,
                &scene.light_animation,
            )
        })
        .collect();
    let mut first = 0;
    let lightmaps = scene
        .realtime_lightmaps
        .iter()
        .enumerate()
        .map(|(lightmap_index, lightmap)| {
            let start = first;
            first += lightmap.lights.len();
            GpuLightmap {
                ambient: lightmap.ambient.extend(0.0).to_array(),
                light_range: [
                    start as u32,
                    lightmap.lights.len() as u32,
                    u32::from(lightmap.special_lit),
                    scene.lightmaps.get(lightmap_index).map_or(0, |image| {
                        image.width.min(0xffff) | (image.height.min(0xffff) << 16)
                    }),
                ],
            }
        })
        .collect();
    (lightmaps, lights)
}

/// Packs each actor's gathered lighting into one of `slots` entries, with
/// `ACTOR_LIGHTS` lights apiece.
fn gpu_actors(
    records: &[Option<ActorLighting>],
    slots: usize,
) -> (Vec<GpuActor>, Vec<GpuActorLight>) {
    let mut actors = vec![GpuActor::default(); slots];
    let mut lights = vec![GpuActorLight::default(); slots * ACTOR_LIGHTS];
    for ((actor, lights), record) in actors
        .iter_mut()
        .zip(lights.chunks_mut(ACTOR_LIGHTS))
        .zip(records)
    {
        let Some(record) = record else {
            continue;
        };
        let lighting = &record.lighting;
        *actor = GpuActor {
            ambient: lighting.ambient.extend(lighting.incidence_scale).to_array(),
            eye: unreal_to_render(lighting.eye)
                .extend(lighting.specular)
                .to_array(),
            params: [
                lighting.specular_threshold,
                f32::from(lighting.wrapped),
                lighting.slots.len().min(ACTOR_LIGHTS) as f32,
                0.0,
            ],
        };
        for ((packed, slot), &light_actor) in lights
            .iter_mut()
            .zip(&lighting.slots)
            .zip(&record.light_actors)
        {
            *packed = GpuActorLight {
                position_radius: unreal_to_render(slot.location)
                    .extend(slot.radius)
                    .to_array(),
                color: slot.color.extend(slot.inverse_range).to_array(),
                direction: unreal_to_render(slot.direction)
                    .extend(f32::from(slot.source))
                    .to_array(),
                flags: [
                    u32::from(slot.dark),
                    light_identity(light_actor.unwrap_or(usize::MAX)),
                    0,
                    0,
                ],
            };
        }
    }
    (actors, lights)
}

/// How a shadow slot names the light a scene actor emits; zero names none.
fn light_identity(actor_index: usize) -> u32 {
    u32::try_from(actor_index)
        .ok()
        .and_then(|index| index.checked_add(1))
        .unwrap_or(0)
}

/// Packs this frame's dynamic lights into `slots` entries; unused slots stay
/// zeroed, which the shader skips. A negative visibility scale marks a light
/// without a shadow mask.
fn dynamic_gpu_lights(scene: &RenderScene, slots: usize) -> Vec<GpuLight> {
    let mut lights = scene
        .dynamic_lights
        .iter()
        .map(|light| gpu_light(light, [-1.0, 0.0, 0.0, 0.0], 1, &scene.light_animation))
        .collect::<Vec<_>>();
    lights.resize(slots.max(lights.len()), GpuLight::zeroed());
    lights
}

fn gpu_light(
    light: &openhp1_scene::RenderLight,
    visibility: [f32; 4],
    active: u32,
    animation: &openhp1_scene::LightAnimation,
) -> GpuLight {
    // Only the wave effects read their time term. Leaving it out of other
    // lights keeps them unchanged between frames.
    let wave_offset = if WAVE_EFFECTS.contains(&light.effect) {
        animation.wave_offset(&light.light_actor())
    } else {
        0
    };
    GpuLight {
        position_radius: [
            light.location.x,
            light.location.y,
            light.location.z,
            light.world_radius,
        ],
        direction_outer: [
            light.direction.x,
            light.direction.y,
            light.direction.z,
            1.0 - f32::from(light.cone) / 255.0,
        ],
        // `w` carries the inner-radius falloff scale. A light whose
        // `LightType` is off adds nothing.
        color: light
            .animated_color(animation)
            .extend(light.inner_falloff_scale)
            .to_array(),
        visibility,
        effect: [
            u32::from(light.effect),
            u32::from(light.dark),
            active,
            u32::from(light.special_lit),
        ],
        animation: [wave_offset, light_identity(light.actor_index) as i32, 0, 0],
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use openhp1_scene::{
        ActorLightKey, ActorLightSlot, ActorVertexLighting, LightVisibility, RenderLight,
        RenderLightmap, SurfaceMaterial, TriangleMesh,
    };

    use super::*;

    #[test]
    fn packs_gathered_actor_lights_in_render_space() {
        let slot = ActorLightSlot {
            key: ActorLightKey::Static(0),
            location: Vec3::new(1.0, 2.0, 3.0),
            radius: 100.0,
            inverse_range: 0.01,
            color: Vec3::new(0.1, 0.2, 0.3),
            dark: true,
            source: 1,
            direction: Vec3::X,
        };
        let mut light_actors = vec![Some(4); ACTOR_LIGHTS + 2];
        light_actors[1] = None;
        let record = ActorLighting {
            vertices: 0..3,
            unlit: false,
            lighting: ActorVertexLighting {
                ambient: Vec3::splat(0.25),
                incidence_scale: 2.0,
                wrapped: true,
                specular: 6.0,
                specular_threshold: 0.5,
                eye: Vec3::new(7.0, 8.0, 9.0),
                slots: vec![slot; ACTOR_LIGHTS + 2],
                ..Default::default()
            },
            light_actors,
        };
        let (actors, lights) = gpu_actors(&[None, Some(record)], 4);
        assert_eq!((actors.len(), lights.len()), (4, 4 * ACTOR_LIGHTS));
        assert_eq!(actors[0], GpuActor::default());
        assert_eq!(actors[1].ambient, [0.25, 0.25, 0.25, 2.0]);
        assert_eq!(
            actors[1].eye,
            unreal_to_render(Vec3::new(7.0, 8.0, 9.0))
                .extend(6.0)
                .to_array()
        );
        // More lights than fit are dropped, not spilled into the next actor.
        assert_eq!(actors[1].params, [0.5, 1.0, ACTOR_LIGHTS as f32, 0.0]);
        assert_eq!(lights[2 * ACTOR_LIGHTS], GpuActorLight::default());
        let first = lights[ACTOR_LIGHTS];
        assert_eq!(
            first.position_radius,
            unreal_to_render(slot.location).extend(100.0).to_array()
        );
        assert_eq!(
            first.direction,
            unreal_to_render(Vec3::X).extend(1.0).to_array()
        );
        assert_eq!(first.flags, [1, 5, 0, 0]);
        assert_eq!(lights[ACTOR_LIGHTS + 1].flags[1], 0);
        assert!(
            crate::renderer::SCENE_SHADER
                .contains(&format!("const ACTOR_LIGHTS = {ACTOR_LIGHTS}u;"))
        );
    }

    #[test]
    fn packs_authored_light_range_visibility_and_unclamped_ambient() {
        let scene = RenderScene {
            dynamic_lights: Vec::new(),
            light_animation: Default::default(),
            mesh: TriangleMesh::default(),
            textures: Vec::new(),
            lightmaps: Vec::new(),
            realtime_lightmaps: vec![RenderLightmap {
                special_lit: false,
                ambient: Vec3::splat(1.5),
                lights: vec![RenderLight {
                    special_lit: false,
                    actor_index: 3,
                    source_texture: None,
                    location: Vec3::new(1.0, 2.0, 3.0),
                    direction: -Vec3::Z,
                    light_type: 1,
                    effect: 8,
                    brightness: 64,
                    hue: 10,
                    saturation: 20,
                    radius: 7,
                    world_radius: 200.0,
                    inner_falloff_scale: 1.0,
                    cone: 128,
                    period: 0,
                    phase: 0,
                    dark: true,
                    volume_brightness: 64,
                    volume_fog: 0,
                    volume_radius: 0,
                    visibility: LightVisibility {
                        width: 4,
                        height: 2,
                        values: vec![255; 8],
                    },
                }],
            }],
            coronas: Vec::new(),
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
        let (lightmaps, lights) = gpu_data(
            &scene,
            &[AtlasRectangle {
                x: 8,
                y: 4,
                width: 4,
                height: 2,
            }],
            [32, 16],
        );

        assert_eq!(lightmaps[0].ambient[0], 1.5);
        assert_eq!(lightmaps[0].light_range, [0, 1, 0, 0]);
        assert_eq!(lights[0].position_radius, [1.0, 2.0, 3.0, 200.0]);
        assert_eq!(lights[0].visibility, [0.125, 0.125, 0.25, 0.25]);
        assert_eq!(lights[0].effect[0], 8);
        assert_eq!(lights[0].effect[1], 1);

        // Dynamic lights fill fixed slots, unshadowed and marked active.
        let mut dynamic = scene.realtime_lightmaps[0].lights[0].clone();
        dynamic.special_lit = true;
        let scene = RenderScene {
            dynamic_lights: vec![dynamic],
            ..scene
        };
        let slots = dynamic_gpu_lights(&scene, 4);
        assert_eq!(slots.len(), 4);
        assert_eq!(slots[0].visibility[0], -1.0);
        assert_eq!(slots[0].effect, [8, 1, 1, 1]);
        assert_eq!(slots[0].position_radius, [1.0, 2.0, 3.0, 200.0]);
        assert!(slots[1..].iter().all(|slot| slot.effect[2] == 0));
    }

    #[test]
    fn only_wave_effects_carry_the_wave_time() {
        let mut light = RenderLight {
            special_lit: false,
            actor_index: 0,
            source_texture: None,
            location: Vec3::ZERO,
            direction: Vec3::Z,
            light_type: 1,
            effect: 0,
            brightness: 64,
            hue: 0,
            saturation: 0,
            radius: 7,
            world_radius: 200.0,
            inner_falloff_scale: 1.0,
            cone: 128,
            period: 32,
            phase: 1,
            dark: false,
            volume_brightness: 0,
            volume_fog: 0,
            volume_radius: 0,
            visibility: LightVisibility {
                width: 1,
                height: 1,
                values: vec![255],
            },
        };
        let mut animation = openhp1_scene::LightAnimation::default();
        animation.tick(12.0);
        for effect in 0..=19 {
            light.effect = effect;
            let packed = gpu_light(&light, [0.0; 4], 0, &animation).animation[0];
            let expected = match effect {
                5 | 6 | 16 => animation.wave_offset(&light.light_actor()),
                _ => 0,
            };
            assert_eq!(packed, expected, "effect {effect}");
        }
    }

    #[test]
    fn changed_blocks_cover_every_difference_and_merge_neighbours() {
        let current = [0u32; 10];
        assert!(changed_blocks(&current, &current, 4).is_empty());
        let mut next = current;
        next[9] = 1;
        assert_eq!(changed_blocks(&current, &next, 4), [8..10]);
        next[1] = 1;
        assert_eq!(changed_blocks(&current, &next, 4), [0..4, 8..10]);
        next[4] = 1;
        assert_eq!(changed_blocks(&current, &next, 4), [0..10]);
    }
}
