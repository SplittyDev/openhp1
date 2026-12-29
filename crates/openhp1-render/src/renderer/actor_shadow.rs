//! Shadows that actors cast from the lights around them.
//!
//! The authored light maps already hold the shadows of the static world, so
//! only lit mesh actors are drawn into these cube maps. The lights come from
//! what the light manager gathered for each actor: at most three, nearest and
//! brightest first, already line-checked against the world. A fixed number of
//! them cast shadows at once, and each fades in and out as it gains or loses
//! its place. This is a Modern enhancement; the original draws no such
//! shadows.

use std::{mem::size_of, ops::Range};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use crate::{Camera, RenderScene, unreal_to_render};

use super::{
    DEPTH_FORMAT, DynamicVertex, StaticVertex,
    submission::{ShadowBatch, SubmissionGeometry, ViewFrustum},
};

/// How many lights cast actor shadows at once. Matches `scene.wgsl`.
const SHADOW_SLOTS: usize = 8;
const FACES: usize = 6;
const SHADOW_SIZE: u32 = 512;
/// Matches `ACTOR_SHADOW_NEAR` in `scene.wgsl`.
const NEAR: f32 = 1.0;
const FADE_SECONDS: f32 = 0.25;
/// How far outside an actor's bounds a light still counts as part of it, as
/// a torch's light is of the torch.
const FIXTURE_MARGIN: f32 = 16.0;
/// The camera distance at which a shadow's importance halves.
const IMPORTANCE_DISTANCE: f32 = 500.0;
/// How much a light already casting shadows is favoured, so near ties do not
/// swap back and forth.
const KEEP_BONUS: f32 = 1.25;

const SHADER: &str = include_str!("../shaders/actor_shadow.wgsl");

/// A light an actor was lit by, and so one its shadow would show in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CandidateLight {
    /// The scene actor that emits the light.
    light: usize,
    /// The scene actor it lights.
    caster: usize,
    position: Vec3,
    radius: f32,
    brightness: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Slot {
    light: usize,
    position: Vec3,
    radius: f32,
    /// How far the light's shadows have faded in.
    strength: f32,
    /// Whether the light still holds its place.
    wanted: bool,
}

/// One slot as `scene.wgsl` reads it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct GpuSlot {
    /// The far plane, the strength, and one plus the light's scene actor.
    radius: f32,
    strength: f32,
    light: u32,
    padding: u32,
}

/// One depth map that casters are drawn into.
pub(super) struct Face {
    pub(super) uniform: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) view: wgpu::TextureView,
    /// Whether the face holds any depth, so an empty one is cleared once.
    filled: bool,
}

pub(super) struct ActorShadows {
    /// The cube array and slot table the lighting bind group samples.
    pub(super) view: wgpu::TextureView,
    pub(super) sampler: wgpu::Sampler,
    pub(super) slot_buffer: wgpu::Buffer,
    enabled: bool,
    faces: Vec<Face>,
    pipelines: Option<[wgpu::RenderPipeline; 2]>,
    indices: wgpu::Buffer,
    index_capacity: usize,
    candidates: Vec<CandidateLight>,
    /// Whether each scene actor blocks light, by actor index.
    casters: Vec<bool>,
    slots: [Option<Slot>; SHADOW_SLOTS],
    last_time: Option<f32>,
}

impl ActorShadows {
    /// Creates the shadow maps. When not `enabled`, only the placeholders the
    /// lighting layout needs exist and no light ever holds a slot.
    pub(super) fn new(
        device: &wgpu::Device,
        texture_layout: &wgpu::BindGroupLayout,
        scene: &RenderScene,
        enabled: bool,
    ) -> Self {
        let slots = if enabled { SHADOW_SLOTS } else { 1 };
        let size = if enabled { SHADOW_SIZE } else { 1 };
        let layers = (slots * FACES) as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("OpenHP1 actor shadow maps"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("OpenHP1 actor shadow cube array"),
            dimension: Some(wgpu::TextureViewDimension::CubeArray),
            array_layer_count: Some(layers),
            ..Default::default()
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("OpenHP1 actor shadow sampler"),
            compare: Some(wgpu::CompareFunction::LessEqual),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let slot_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenHP1 actor shadow slots"),
            size: (SHADOW_SLOTS * size_of::<GpuSlot>()) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let index_capacity = if enabled {
            scene.mesh.indices.len().max(1)
        } else {
            1
        };
        let mut shadows = Self {
            view,
            sampler,
            slot_buffer,
            enabled,
            faces: Vec::new(),
            pipelines: None,
            indices: index_buffer(device, index_capacity),
            index_capacity,
            candidates: Vec::new(),
            casters: Vec::new(),
            slots: [None; SHADOW_SLOTS],
            last_time: None,
        };
        if enabled {
            let layout = face_layout(device);
            shadows.faces = (0..layers)
                .map(|layer| face(device, &layout, &texture, layer))
                .collect();
            shadows.pipelines = Some(pipelines(device, &layout, texture_layout));
            shadows.update_scene(scene);
        }
        shadows
    }

    /// Follows a geometry rebuild, keeping the lights that cast shadows so
    /// that a spawned actor does not restart their fades.
    pub(super) fn rebuilt(mut self, device: &wgpu::Device, scene: &RenderScene) -> Self {
        self.grow(device, scene);
        self
    }

    /// Follows a scene with more triangles.
    pub(super) fn grow(&mut self, device: &wgpu::Device, scene: &RenderScene) {
        if self.enabled && scene.mesh.indices.len() > self.index_capacity {
            self.index_capacity = scene.mesh.indices.len();
            self.indices = index_buffer(device, self.index_capacity);
        }
        self.update_scene(scene);
    }

    /// Collects the lights that reach each actor.
    pub(super) fn update_scene(&mut self, scene: &RenderScene) {
        if !self.enabled {
            return;
        }
        self.casters.clear();
        self.casters
            .extend((0..scene.actor_lighting.len()).map(|actor| caster(scene, actor).is_some()));
        self.candidates = candidate_lights(scene);
    }

    /// Chooses this frame's shadow-casting lights and draws the actors around
    /// them. `time` is the renderer's running clock in seconds.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera: &Camera,
        frustum: &ViewFrustum,
        time: f32,
        geometry: &SubmissionGeometry,
        vertex_buffers: [&wgpu::Buffer; 2],
        material_bind_groups: &[wgpu::BindGroup],
    ) -> usize {
        let Some(pipelines) = &self.pipelines else {
            return 0;
        };
        let step = self
            .last_time
            .map_or(1.0, |last| (time - last).max(0.0) / FADE_SECONDS);
        self.last_time = Some(time);
        let centers = geometry.actor_centers();
        let ranked = rank_lights(
            &self.candidates,
            &self.slots,
            camera.position,
            |light| {
                let extent = Vec3::splat(light.radius);
                frustum.excludes(light.position - extent, light.position + extent)
            },
            |caster| centers.get(caster).copied().flatten(),
        );
        assign_slots(&mut self.slots, &ranked, step);

        let mut gpu_slots = [GpuSlot::default(); SHADOW_SLOTS];
        for (gpu, slot) in gpu_slots.iter_mut().zip(&self.slots) {
            if let Some(slot) = slot {
                *gpu = GpuSlot {
                    radius: slot.radius,
                    strength: slot.strength,
                    light: slot.light as u32 + 1,
                    padding: 0,
                };
            }
        }
        queue.write_buffer(&self.slot_buffer, 0, bytemuck::cast_slice(&gpu_slots));

        // Every face draws from one index list holding each caster once.
        let mut indices = Vec::new();
        let casters = geometry.shadow_casters(&self.casters, &mut indices);
        if indices.len() > self.index_capacity {
            return 0;
        }
        if !indices.is_empty() {
            queue.write_buffer(&self.indices, 0, bytemuck::cast_slice(&indices));
        }

        let mut draw_calls = 0;
        for (slot, faces) in self.slots.iter().zip(self.faces.chunks_mut(FACES)) {
            let Some(slot) = slot else {
                continue;
            };
            let reached = casters
                .iter()
                .filter(|caster| {
                    caster.actor_index != slot.light
                        && blocks_light(slot.position, slot.radius, caster.bounds)
                })
                .collect::<Vec<_>>();
            for (index, face) in faces.iter_mut().enumerate() {
                let view_projection = face_view_projection(slot.position, slot.radius, index);
                let face_frustum = ViewFrustum::from_view_projection(view_projection);
                let batches = reached
                    .iter()
                    .filter(|caster| !face_frustum.excludes(caster.bounds.0, caster.bounds.1))
                    .flat_map(|caster| &caster.batches)
                    .collect::<Vec<_>>();
                if batches.is_empty() && !face.filled {
                    continue;
                }
                face.filled = !batches.is_empty();
                queue.write_buffer(
                    &face.uniform,
                    0,
                    bytemuck::bytes_of(&view_projection.to_cols_array_2d()),
                );
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("OpenHP1 actor shadow pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &face.view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if batches.is_empty() {
                    continue;
                }
                pass.set_bind_group(0, &face.bind_group, &[]);
                pass.set_vertex_buffer(0, vertex_buffers[0].slice(..));
                pass.set_vertex_buffer(1, vertex_buffers[1].slice(..));
                pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
                for ShadowBatch {
                    indices,
                    binding,
                    masked,
                } in batches
                {
                    pass.set_pipeline(&pipelines[usize::from(*masked)]);
                    pass.set_bind_group(1, &material_bind_groups[*binding], &[]);
                    pass.draw_indexed(Range::clone(indices), 0, 0..1);
                    draw_calls += 1;
                }
            }
        }
        draw_calls
    }
}

/// The lighting of a scene actor that blocks light: a lit mesh, but not a
/// moving brush, which is part of the light-mapped world.
pub(super) fn caster(scene: &RenderScene, actor: usize) -> Option<&openhp1_scene::ActorLighting> {
    let actor = scene.actor_lighting.get(actor)?.as_ref()?;
    let light_mapped = scene
        .mesh
        .vertex_lightmaps
        .get(actor.vertices.clone())
        .is_some_and(|lightmaps| lightmaps.iter().any(Option::is_some));
    (!actor.unlit && !light_mapped).then_some(actor)
}

/// Every light the light manager gathered for an actor, except those that
/// darken and those that light it the same from everywhere.
fn candidate_lights(scene: &RenderScene) -> Vec<CandidateLight> {
    (0..scene.actor_lighting.len())
        .filter_map(|index| Some((index, caster(scene, index)?)))
        .flat_map(|(caster, actor)| {
            actor
                .lighting
                .slots
                .iter()
                .zip(&actor.light_actors)
                .filter(|(slot, _)| !slot.dark && slot.source == 0 && slot.radius > NEAR)
                .filter_map(move |(slot, light)| {
                    Some(CandidateLight {
                        light: (*light)?,
                        caster,
                        position: unreal_to_render(slot.location),
                        radius: slot.radius,
                        brightness: slot.color.max_element(),
                    })
                })
        })
        .collect()
}

/// Orders the lights by how much their shadows matter: how strongly each
/// lights an actor and how near the camera that actor is.
fn rank_lights(
    candidates: &[CandidateLight],
    slots: &[Option<Slot>],
    camera: Vec3,
    hidden: impl Fn(&CandidateLight) -> bool,
    center: impl Fn(usize) -> Option<Vec3>,
) -> Vec<CandidateLight> {
    let mut best: Vec<(f32, CandidateLight)> = Vec::new();
    for candidate in candidates {
        let Some(center) = center(candidate.caster) else {
            continue;
        };
        let falloff = 1.0 - center.distance(candidate.position) / candidate.radius;
        let nearness = center.distance(camera) / IMPORTANCE_DISTANCE;
        let mut score = candidate.brightness * falloff / (1.0 + nearness * nearness);
        if score <= 0.0 || hidden(candidate) {
            continue;
        }
        if slots
            .iter()
            .flatten()
            .any(|slot| slot.wanted && slot.light == candidate.light)
        {
            score *= KEEP_BONUS;
        }
        match best
            .iter_mut()
            .find(|(_, other)| other.light == candidate.light)
        {
            Some(entry) if entry.0 < score => *entry = (score, *candidate),
            Some(_) => {}
            None => best.push((score, *candidate)),
        }
    }
    best.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| left.light.cmp(&right.light))
    });
    best.into_iter()
        .take(SHADOW_SLOTS)
        .map(|(_, candidate)| candidate)
        .collect()
}

/// Moves each slot's fade by `step` and gives free slots to newly ranked
/// lights. A light that lost its place keeps its slot until it has faded out.
fn assign_slots(slots: &mut [Option<Slot>; SHADOW_SLOTS], ranked: &[CandidateLight], step: f32) {
    for entry in slots.iter_mut() {
        let Some(slot) = entry else {
            continue;
        };
        if let Some(light) = ranked.iter().find(|light| light.light == slot.light) {
            slot.position = light.position;
            slot.radius = light.radius;
            slot.wanted = true;
            slot.strength = (slot.strength + step).min(1.0);
        } else {
            slot.wanted = false;
            slot.strength -= step;
            if slot.strength <= 0.0 {
                *entry = None;
            }
        }
    }
    for light in ranked {
        if slots.iter().flatten().any(|slot| slot.light == light.light) {
            continue;
        }
        let Some(free) = slots.iter_mut().find(|slot| slot.is_none()) else {
            break;
        };
        *free = Some(Slot {
            light: light.light,
            position: light.position,
            radius: light.radius,
            strength: step.min(1.0),
            wanted: true,
        });
    }
}

/// Whether an actor with `bounds` can block a light: it is within reach, and
/// the light is not part of the actor.
fn blocks_light(position: Vec3, radius: f32, (minimum, maximum): (Vec3, Vec3)) -> bool {
    let distance = position.distance(position.clamp(minimum, maximum));
    distance > FIXTURE_MARGIN && distance < radius
}

/// The view of one cube face in the order and orientation a cube texture is
/// sampled in. The listed up vectors suit a texture whose first row is the
/// bottom of the view; wgpu's is the top, so the view is flipped.
fn face_view_projection(position: Vec3, radius: f32, face: usize) -> Mat4 {
    let (direction, up) = [
        (Vec3::X, Vec3::NEG_Y),
        (Vec3::NEG_X, Vec3::NEG_Y),
        (Vec3::Y, Vec3::Z),
        (Vec3::NEG_Y, Vec3::NEG_Z),
        (Vec3::Z, Vec3::NEG_Y),
        (Vec3::NEG_Z, Vec3::NEG_Y),
    ][face];
    Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0))
        * glam::camera::rh::proj::directx::perspective(90_f32.to_radians(), 1.0, NEAR, radius)
        * glam::camera::rh::view::look_to_mat4(position, direction, up)
}

pub(super) fn index_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("OpenHP1 actor shadow indices"),
        size: (count * size_of::<u32>()) as u64,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(super) fn face_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("OpenHP1 actor shadow face layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

pub(super) fn face(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    texture: &wgpu::Texture,
    layer: u32,
) -> Face {
    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("OpenHP1 actor shadow face"),
        size: size_of::<[[f32; 4]; 4]>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("OpenHP1 actor shadow face bind group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }],
    });
    Face {
        uniform,
        bind_group,
        view: texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("OpenHP1 actor shadow face"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        }),
        // A new texture reads as zero depth, which would shadow everything.
        filled: true,
    }
}

/// The pipelines for opaque and masked casters.
pub(super) fn pipelines(
    device: &wgpu::Device,
    face_layout: &wgpu::BindGroupLayout,
    texture_layout: &wgpu::BindGroupLayout,
) -> [wgpu::RenderPipeline; 2] {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("OpenHP1 actor shadow shader"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("OpenHP1 actor shadow pipeline layout"),
        bind_group_layouts: &[Some(face_layout), Some(texture_layout)],
        immediate_size: 0,
    });
    [false, true].map(|masked| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("OpenHP1 actor shadow pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex_shadow"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<StaticVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![1 => Float32x2],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<DynamicVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                    }),
                ],
            },
            // Actor meshes are thin and often open, so both sides block.
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: Default::default(),
            fragment: masked.then_some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment_shadow_masked"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(light: usize, caster: usize, brightness: f32) -> CandidateLight {
        CandidateLight {
            light,
            caster,
            position: Vec3::new(0.0, 100.0, 0.0),
            radius: 400.0,
            brightness,
        }
    }

    #[test]
    fn scene_shader_constants_match() {
        let scene = crate::renderer::SCENE_SHADER;
        assert!(scene.contains(&format!("const ACTOR_SHADOW_SLOTS = {SHADOW_SLOTS}u;")));
        assert!(scene.contains(&format!("const ACTOR_SHADOW_NEAR = {NEAR:?};")));
    }

    #[test]
    fn shader_is_valid_wgsl() {
        let module = wgpu::naga::front::wgsl::parse_str(SHADER).unwrap();
        wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap();
    }

    #[test]
    fn brighter_lights_and_nearer_casters_rank_first_and_repeats_merge() {
        let candidates = [
            light(1, 10, 0.2),
            light(2, 10, 0.8),
            light(1, 11, 0.9),
            light(3, 12, 1.0),
        ];
        // Caster 12 is far from the camera and out of light 3's reach.
        let centers = |caster| {
            Some(if caster == 12 {
                Vec3::X * 5000.0
            } else {
                Vec3::ZERO
            })
        };
        let ranked = rank_lights(&candidates, &[], Vec3::ZERO, |_| false, centers);
        assert_eq!(
            ranked.iter().map(|light| light.light).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(ranked[0].caster, 11);
        let ranked = rank_lights(
            &candidates,
            &[],
            Vec3::ZERO,
            |light| light.light == 1,
            centers,
        );
        assert_eq!(ranked.len(), 1);
    }

    #[test]
    fn slots_fade_and_are_reused_only_once_empty() {
        let mut slots = [None; SHADOW_SLOTS];
        let first = (0..SHADOW_SLOTS)
            .map(|index| light(index, 0, 1.0))
            .collect::<Vec<_>>();
        assign_slots(&mut slots, &first, 1.0);
        assert!(slots.iter().flatten().all(|slot| slot.strength == 1.0));

        // Light 0 loses its place to light 99, which waits for the slot.
        let mut second = first.clone();
        second[0] = light(99, 0, 1.0);
        assign_slots(&mut slots, &second, 0.75);
        assert_eq!(slots[0].unwrap().light, 0);
        assert_eq!(slots[0].unwrap().strength, 0.25);
        assign_slots(&mut slots, &second, 0.75);
        assert_eq!(slots[0].unwrap().light, 99);
        assert_eq!(slots[0].unwrap().strength, 0.75);
        assert_eq!(slots[1].unwrap().light, 1);
    }

    #[test]
    fn a_fixture_does_not_block_its_own_light() {
        let bounds = (Vec3::splat(-10.0), Vec3::splat(10.0));
        assert!(!blocks_light(Vec3::ZERO, 300.0, bounds));
        assert!(!blocks_light(Vec3::X * 20.0, 300.0, bounds));
        assert!(blocks_light(Vec3::X * 100.0, 300.0, bounds));
        assert!(!blocks_light(Vec3::X * 400.0, 300.0, bounds));
    }

    /// The face and texture coordinates a cube texture is sampled at.
    fn cube_texel(direction: Vec3) -> (usize, [f32; 2]) {
        let Vec3 { x, y, z } = direction;
        let axis = direction.abs();
        let (face, s, t, major) = if axis.x >= axis.y && axis.x >= axis.z {
            if x > 0.0 {
                (0, -z, -y, axis.x)
            } else {
                (1, z, -y, axis.x)
            }
        } else if axis.y >= axis.z {
            if y > 0.0 {
                (2, x, z, axis.y)
            } else {
                (3, x, -z, axis.y)
            }
        } else if z > 0.0 {
            (4, x, -y, axis.z)
        } else {
            (5, -x, -y, axis.z)
        };
        (face, [(s / major + 1.0) * 0.5, (t / major + 1.0) * 0.5])
    }

    #[test]
    fn casters_land_on_the_texel_and_depth_the_shader_samples() {
        let position = Vec3::new(5.0, 6.0, 7.0);
        let radius = 400.0;
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            for sign in [1.0, -1.0] {
                // Off-centre in both directions, so a flip or a swap shows.
                let direction =
                    axis * 100.0 * sign + (Vec3::ONE - axis) * Vec3::new(30.0, -20.0, 10.0);
                let (face, [u, v]) = cube_texel(direction);
                let clip = face_view_projection(position, radius, face)
                    * (position + direction).extend(1.0);
                let ndc = clip.truncate() / clip.w;
                assert!((ndc.x * 0.5 + 0.5 - u).abs() < 1.0e-5, "face {face}");
                assert!((0.5 - ndc.y * 0.5 - v).abs() < 1.0e-5, "face {face}");
                let depth = radius / (radius - NEAR) * (1.0 - NEAR / 100.0);
                assert!((ndc.z - depth).abs() < 1.0e-5, "face {face}");
            }
        }
    }
}
