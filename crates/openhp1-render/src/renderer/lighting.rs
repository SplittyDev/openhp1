use std::{mem::size_of, ops::Range};

use bytemuck::{Pod, Zeroable};
use openhp1_scene::{LightmapImage, RenderScene};
use wgpu::util::DeviceExt;

use super::{
    atlas::{AtlasRectangle, build_lightmap_atlas},
    pipeline::texture,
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
            bind_group,
            visibility_rectangles: atlas.rectangles,
            atlas_size,
            memory_bytes: atlas.image.rgba.len()
                + lightmaps.len() * size_of::<GpuLightmap>()
                + (lights.len() + dynamic_light_slots) * size_of::<GpuLight>()
                + LIGHT_RANDOMS * size_of::<f32>(),
            lightmaps,
            lights,
            _visibility_texture: visibility_texture,
        }
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.memory_bytes
    }

    pub(super) fn update(&mut self, queue: &wgpu::Queue, scene: &RenderScene) -> bool {
        if scene.dynamic_lights.len() > self.dynamic_light_slots
            || scene.realtime_lightmaps.len() != self.lightmaps.len()
            || scene
                .realtime_lightmaps
                .iter()
                .map(|lightmap| lightmap.lights.len())
                .sum::<usize>()
                != self.lights.len()
            || scene
                .realtime_lightmaps
                .iter()
                .flat_map(|lightmap| &lightmap.lights)
                .zip(&self.visibility_rectangles)
                .any(|(light, rectangle)| {
                    light.visibility.width != rectangle.width
                        || light.visibility.height != rectangle.height
                })
        {
            return false;
        }
        let (lightmaps, lights) = gpu_data(scene, &self.visibility_rectangles, self.atlas_size);
        upload_changes(queue, &self.lightmap_buffer, &mut self.lightmaps, lightmaps);
        upload_changes(queue, &self.light_buffer, &mut self.lights, lights);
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
        animation: [wave_offset, 0, 0, 0],
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use openhp1_scene::{
        LightVisibility, RenderLight, RenderLightmap, SurfaceMaterial, TriangleMesh,
    };

    use super::*;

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
            vertex_opacities: Vec::new(),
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
