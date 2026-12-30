use std::{cmp::Ordering, mem::size_of, ops::Range};

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use openhp1_scene::{RenderScene, SurfaceMode};
use rayon::prelude::*;

use super::super::super::with_headroom;
use crate::unreal_to_render;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct ShadowVertex {
    position: [f32; 3],
    transmission: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShadowChangeBounds {
    minimum: Vec3,
    maximum: Vec3,
}

impl ShadowChangeBounds {
    pub(super) fn new(minimum: Vec3, maximum: Vec3) -> Self {
        Self { minimum, maximum }
    }

    pub(super) fn intersects_cube(self, center: Vec3, radius: f32) -> bool {
        self.minimum.cmple(center + Vec3::splat(radius)).all()
            && self.maximum.cmpge(center - Vec3::splat(radius)).all()
    }
}

/// The opaque triangles that cast shadows into fog.
pub(super) struct ShadowCasters {
    vertex_buffer: wgpu::Buffer,
    vertices: Vec<ShadowVertex>,
    /// The scene triangle each triangle of `vertices` came from when their
    /// number last changed.
    triangles: Vec<u32>,
    /// Vertices to upload before the next frame is drawn.
    pending: Vec<Range<usize>>,
}

impl ShadowCasters {
    pub(super) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<ShadowVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }

    pub(super) fn new(device: &wgpu::Device, scene: &RenderScene) -> Self {
        let (triangles, vertices) = shadow_vertices(scene);
        Self {
            vertex_buffer: vertex_buffer(device, &vertices),
            vertices,
            triangles,
            pending: Vec::new(),
        }
    }

    /// Returns where triangles changed. Without a device it returns `None`
    /// when their number changed.
    pub(super) fn update(
        &mut self,
        device: Option<&wgpu::Device>,
        queue: &wgpu::Queue,
        scene: &RenderScene,
    ) -> Option<Vec<ShadowChangeBounds>> {
        let Some(updates) = refresh_shadow_vertices(&mut self.vertices, scene) else {
            return Some(self.replace(device?, queue, scene));
        };
        let mut changes = Vec::new();
        for update in updates {
            if update.changes.is_empty() {
                continue;
            }
            changes.extend(update.changes);
            self.pending.push(update.vertices);
        }
        self.pending.sort_unstable_by_key(|run| run.start);
        self.pending.dedup_by(|next, run| {
            let joined = next.start <= run.end + MERGE_GAP;
            if joined {
                run.end = run.end.max(next.end);
            }
            joined
        });
        Some(changes)
    }

    /// Uploads the triangles that changed since the last drawn frame.
    pub(super) fn upload(&mut self, queue: &wgpu::Queue) {
        for run in self.pending.drain(..) {
            queue.write_buffer(
                &self.vertex_buffer,
                (run.start * size_of::<ShadowVertex>()) as wgpu::BufferAddress,
                bytemuck::cast_slice(&self.vertices[run]),
            );
        }
    }

    /// Takes another number of triangles and returns where they differ.
    fn replace(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderScene,
    ) -> Vec<ShadowChangeBounds> {
        let (triangles, vertices) = shadow_vertices(scene);
        let changes = replaced_bounds((&self.triangles, &self.vertices), (&triangles, &vertices));
        let bytes = bytemuck::cast_slice::<_, u8>(&vertices);
        if bytes.len() as u64 > self.vertex_buffer.size() {
            self.vertex_buffer = vertex_buffer(device, &vertices);
        } else {
            queue.write_buffer(&self.vertex_buffer, 0, bytes);
        }
        self.pending.clear();
        self.vertices = vertices;
        self.triangles = triangles;
        changes
    }

    pub(super) fn is_empty(&self) -> bool {
        self.vertices.is_empty()
    }

    pub(super) fn draw<'pass>(&'pass self, pass: &mut wgpu::RenderPass<'pass>) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.draw(0..self.vertices.len() as u32, 0..1);
    }
}

/// Scene triangles one parallel job converts.
const TRIANGLE_CHUNK: usize = 4 * 1024;
/// Changed runs this many vertices apart are uploaded as one, because every
/// buffer write allocates a staging buffer.
const MERGE_GAP: usize = 4096;

/// Room for `vertices` and some growth.
fn vertex_buffer(device: &wgpu::Device, vertices: &[ShadowVertex]) -> wgpu::Buffer {
    let bytes = bytemuck::cast_slice::<_, u8>(vertices);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("OpenHP1 volumetric shadow vertices"),
        size: (with_headroom(vertices.len()) * size_of::<ShadowVertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: true,
    });
    if !bytes.is_empty() {
        buffer
            .slice(..bytes.len() as u64)
            .get_mapped_range_mut()
            .expect("a new buffer is mapped")
            .copy_from_slice(bytes);
    }
    buffer.unmap();
    buffer
}

/// The casting triangles' places in the scene's index list and their vertices.
fn shadow_vertices(scene: &RenderScene) -> (Vec<u32>, Vec<ShadowVertex>) {
    let chunks = scene
        .mesh
        .indices
        .par_chunks(TRIANGLE_CHUNK * 3)
        .zip(scene.mesh.triangle_surfaces.par_chunks(TRIANGLE_CHUNK))
        .enumerate()
        .map(|(chunk, (indices, surfaces))| {
            caster_triangles(scene, indices, surfaces)
                .map(|(place, triangle, surface)| {
                    (
                        (chunk * TRIANGLE_CHUNK + place) as u32,
                        shadow_triangle(scene, triangle, surface),
                    )
                })
                .collect::<(Vec<_>, Vec<_>)>()
        })
        .collect::<Vec<_>>();
    let mut triangles = Vec::new();
    let mut vertices = Vec::new();
    for (places, shadows) in chunks {
        triangles.extend(places);
        vertices.extend(shadows.into_iter().flatten());
    }
    (triangles, vertices)
}

fn shadow_triangle(scene: &RenderScene, triangle: [u32; 3], surface: usize) -> [ShadowVertex; 3] {
    let transmission = triangle_transmission(scene, &triangle, surface);
    triangle.map(|index| ShadowVertex {
        position: unreal_to_render(scene.mesh.positions[index as usize]).to_array(),
        transmission,
    })
}

/// Where two lists of shadow triangles differ, pairing triangles by their
/// place in the scene. Unpaired ones differ as a whole.
fn replaced_bounds(
    (old_places, old): (&[u32], &[ShadowVertex]),
    (new_places, new): (&[u32], &[ShadowVertex]),
) -> Vec<ShadowChangeBounds> {
    let (old, new) = (old.as_chunks::<3>().0, new.as_chunks::<3>().0);
    let (mut from, mut to) = (0, 0);
    let mut changes = Vec::new();
    loop {
        let (old_place, new_place) = (old_places.get(from), new_places.get(to));
        let order = match (old_place, new_place) {
            (Some(old), Some(new)) => old.cmp(new),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => return changes,
        };
        match order {
            Ordering::Less => changes.push(change_bounds(&old[from], &old[from])),
            Ordering::Greater => changes.push(change_bounds(&new[to], &new[to])),
            Ordering::Equal if old[from] != new[to] => {
                changes.push(change_bounds(&old[from], &new[to]));
            }
            Ordering::Equal => {}
        }
        from += usize::from(order.is_le());
        to += usize::from(order.is_ge());
    }
}

/// The casting triangles of a run of scene triangles: each one's place in the
/// run, its vertices and its surface.
fn caster_triangles<'a>(
    scene: &'a RenderScene,
    indices: &'a [u32],
    surfaces: &'a [usize],
) -> impl Iterator<Item = (usize, [u32; 3], usize)> + 'a {
    let positions = scene.mesh.positions.len();
    indices
        .chunks_exact(3)
        .zip(surfaces)
        .enumerate()
        .filter(move |(_, (triangle, surface))| {
            is_shadow_caster(scene, **surface)
                && triangle.iter().all(|index| (*index as usize) < positions)
        })
        .map(|(place, (triangle, surface))| {
            (place, [triangle[0], triangle[1], triangle[2]], *surface)
        })
}

/// What one run of shadow vertices changed.
struct ShadowUpdate {
    /// The run, from its first to its last changed vertex.
    vertices: Range<usize>,
    changes: Vec<ShadowChangeBounds>,
}

/// Converts the scene's casting triangles into `vertices` in place, or returns
/// `None` without touching them if their number changed.
fn refresh_shadow_vertices(
    vertices: &mut [ShadowVertex],
    scene: &RenderScene,
) -> Option<Vec<ShadowUpdate>> {
    let chunks = || {
        scene
            .mesh
            .indices
            .par_chunks(TRIANGLE_CHUNK * 3)
            .zip(scene.mesh.triangle_surfaces.par_chunks(TRIANGLE_CHUNK))
    };
    let counts = chunks()
        .map(|(indices, surfaces)| caster_triangles(scene, indices, surfaces).count() * 3)
        .collect::<Vec<_>>();
    if counts.iter().sum::<usize>() != vertices.len() {
        return None;
    }
    let mut rest = vertices;
    let mut start = 0;
    let mut runs = Vec::with_capacity(counts.len());
    for count in counts {
        let (run, tail) = rest.split_at_mut(count);
        runs.push((start, run));
        rest = tail;
        start += count;
    }
    Some(
        chunks()
            .zip(runs)
            .map(|((indices, surfaces), (start, run))| {
                let mut update = ShadowUpdate {
                    vertices: start..start,
                    changes: Vec::new(),
                };
                for (offset, (previous, (_, triangle, surface))) in run
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(caster_triangles(scene, indices, surfaces))
                    .enumerate()
                {
                    let current = shadow_triangle(scene, triangle, surface);
                    if *previous == current {
                        continue;
                    }
                    let first = start + offset * 3;
                    if update.changes.is_empty() {
                        update.vertices.start = first;
                    }
                    update.vertices.end = first + 3;
                    update.changes.push(change_bounds(previous, &current));
                    *previous = current;
                }
                update
            })
            .collect(),
    )
}

/// The box around a triangle's old and new positions.
fn change_bounds(previous: &[ShadowVertex; 3], current: &[ShadowVertex; 3]) -> ShadowChangeBounds {
    previous.iter().chain(current).fold(
        ShadowChangeBounds::new(Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
        |bounds, vertex| {
            let position = Vec3::from_array(vertex.position);
            ShadowChangeBounds::new(bounds.minimum.min(position), bounds.maximum.max(position))
        },
    )
}

fn triangle_transmission(scene: &RenderScene, triangle: &[u32], surface: usize) -> f32 {
    let Some(image) = scene
        .surface_materials
        .get(surface)
        .and_then(|material| material.texture)
        .and_then(|texture| scene.textures.get(texture))
    else {
        return 0.0;
    };
    if image.width == 0
        || image.height == 0
        || image.logical_width == 0
        || image.logical_height == 0
    {
        return 0.0;
    }
    let mut uv = Vec2::ZERO;
    for index in triangle {
        let Some(texture_coordinates) = scene.mesh.texture_coordinates.get(*index as usize) else {
            return 0.0;
        };
        uv += *texture_coordinates;
    }
    uv /= triangle.len() as f32;
    let x = (uv.x.rem_euclid(image.logical_width as f32) * image.width as f32
        / image.logical_width as f32) as u32;
    let y = (uv.y.rem_euclid(image.logical_height as f32) * image.height as f32
        / image.logical_height as f32) as u32;
    let offset = ((y * image.width + x) * 4) as usize;
    let Some(pixel) = image.rgba.get(offset..offset + 3) else {
        return 0.0;
    };
    (f32::from(pixel[0]) * 0.2126 + f32::from(pixel[1]) * 0.7152 + f32::from(pixel[2]) * 0.0722)
        / 255.0
}

fn is_shadow_caster(scene: &RenderScene, surface: usize) -> bool {
    scene
        .surface_materials
        .get(surface)
        .is_some_and(|material| {
            material.mode == SurfaceMode::Opaque && !material.mirror && !material.volumetric_source
        })
}

#[cfg(test)]
mod tests {
    use openhp1_scene::{SurfaceMaterial, TextureImage, TriangleMesh};

    use super::*;

    fn scene(mode: SurfaceMode) -> RenderScene {
        RenderScene {
            dynamic_lights: Vec::new(),
            light_animation: Default::default(),
            mesh: TriangleMesh {
                bsp_nodes: Vec::new(),
                positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
                node_plane_normals: Vec::new(),
                texture_coordinates: vec![Vec2::ZERO; 3],
                lightmap_coordinates: vec![Vec2::ZERO; 3],
                indices: vec![0, 1, 2],
                normals: vec![Vec3::Z; 3],
                vertex_colors: vec![Vec3::ONE; 3],
                vertex_lightmaps: vec![None; 3],
                vertex_surfaces: vec![0; 3],
                texture_pan_speeds: Vec::new(),
                triangle_surfaces: vec![0],
                triangle_nodes: Vec::new(),
            },
            textures: Vec::new(),
            lightmaps: Vec::new(),
            realtime_lightmaps: Vec::new(),
            coronas: Vec::new(),
            corona_visibility: Default::default(),
            actor_submissions: Vec::new(),
            surface_materials: vec![SurfaceMaterial {
                mode,
                volumetric_source: mode == SurfaceMode::Backdrop,
                ..Default::default()
            }],
            transmission_masks: Default::default(),
            warp_portals: Vec::new(),
            sky_zone: None,
            light_rays: Vec::new(),
            vertex_opacities: Vec::new(),
            actor_lighting: Vec::new(),
        }
    }

    #[test]
    fn only_opaque_geometry_casts_shadows() {
        assert_eq!(shadow_vertices(&scene(SurfaceMode::Opaque)).1.len(), 3);
        assert!(shadow_vertices(&scene(SurfaceMode::Backdrop)).1.is_empty());
        assert!(
            shadow_vertices(&scene(SurfaceMode::Translucent))
                .1
                .is_empty()
        );
    }

    #[test]
    fn textured_shadow_vertices_preserve_bright_fixture_apertures() {
        let mut scene = scene(SurfaceMode::Opaque);
        scene.surface_materials[0].texture = Some(0);
        scene.textures.push(TextureImage {
            width: 1,
            height: 1,
            logical_width: 1,
            logical_height: 1,
            rgba: vec![255, 255, 255, 255],
            mips: Vec::new(),
        });

        let (_, vertices) = shadow_vertices(&scene);
        assert!(vertices.iter().all(|vertex| vertex.transmission == 1.0));

        scene.textures[0].rgba[..3].fill(0);
        let (_, vertices) = shadow_vertices(&scene);
        assert!(vertices.iter().all(|vertex| vertex.transmission == 0.0));
    }

    #[test]
    fn fixture_transmission_does_not_leak_across_shared_vertices() {
        let mut scene = scene(SurfaceMode::Opaque);
        scene.mesh.positions.push(Vec3::ONE);
        scene.mesh.texture_coordinates.push(Vec2::ZERO);
        scene.mesh.lightmap_coordinates.push(Vec2::ZERO);
        scene.mesh.indices.extend([0, 2, 3]);
        scene.mesh.normals.push(Vec3::Z);
        scene.mesh.vertex_colors.push(Vec3::ONE);
        scene.mesh.vertex_lightmaps.push(None);
        scene.mesh.vertex_surfaces.push(1);
        scene.mesh.triangle_surfaces.push(1);
        scene.surface_materials[0].texture = Some(0);
        scene.surface_materials.push(SurfaceMaterial {
            mode: SurfaceMode::Opaque,
            texture: Some(1),
            ..Default::default()
        });
        scene.textures.extend([
            TextureImage {
                width: 1,
                height: 1,
                logical_width: 1,
                logical_height: 1,
                rgba: vec![255, 255, 255, 255],
                mips: Vec::new(),
            },
            TextureImage {
                width: 1,
                height: 1,
                logical_width: 1,
                logical_height: 1,
                rgba: vec![0, 0, 0, 255],
                mips: Vec::new(),
            },
        ]);

        let (_, vertices) = shadow_vertices(&scene);
        assert!(
            vertices[..3]
                .iter()
                .all(|vertex| vertex.transmission == 1.0)
        );
        assert!(
            vertices[3..]
                .iter()
                .all(|vertex| vertex.transmission == 0.0)
        );
    }

    #[test]
    #[ignore = "requires local original game files"]
    fn tut1_lantern_fixtures_contain_transmissive_panes_and_opaque_frames() {
        let level =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../res/Maps/Lev_Tut1.unr");
        let loaded =
            openhp1_scene::LoadedScene::load(level, &openhp1_scene::GameProfile::HP1.settings())
                .unwrap();
        let scene = &loaded.render;
        let corona_actors = scene
            .coronas
            .iter()
            .map(|corona| corona.actor_index)
            .collect::<std::collections::HashSet<_>>();
        let mut seen = std::collections::HashSet::new();
        let sources = scene
            .realtime_lightmaps
            .iter()
            .flat_map(|lightmap| &lightmap.lights)
            .filter(|light| {
                corona_actors.contains(&light.actor_index) && seen.insert(light.actor_index)
            });
        let mut split_fixtures = 0;
        for source in sources {
            let transmissions = scene
                .mesh
                .indices
                .chunks_exact(3)
                .zip(&scene.mesh.triangle_surfaces)
                .filter(|(triangle, surface)| {
                    is_shadow_caster(scene, **surface)
                        && (triangle.iter().fold(Vec3::ZERO, |center, &vertex| {
                            center + unreal_to_render(scene.mesh.positions[vertex as usize])
                        }) / 3.0)
                            .distance(source.location)
                            <= 32.0
                })
                .map(|(triangle, surface)| triangle_transmission(scene, triangle, *surface))
                .collect::<Vec<_>>();
            if transmissions.iter().any(|value| *value >= 0.65)
                && transmissions.iter().any(|value| *value < 0.65)
            {
                split_fixtures += 1;
            }
        }
        assert!(split_fixtures >= 4, "found {split_fixtures} split fixtures");
    }

    #[test]
    fn changed_shadow_triangles_bound_their_old_and_new_positions() {
        let mut scene = scene(SurfaceMode::Opaque);
        // Enough triangles for several jobs, with the changed one in the last.
        let triangles = TRIANGLE_CHUNK * 2 + 5;
        scene.mesh.positions.extend([Vec3::ZERO, Vec3::X, Vec3::Y]);
        scene.mesh.texture_coordinates.extend([Vec2::ZERO; 3]);
        scene.mesh.indices = [0, 1, 2].repeat(triangles - 1);
        scene.mesh.indices.extend([3, 4, 5]);
        scene.mesh.triangle_surfaces = vec![0; triangles];
        let (_, mut vertices) = shadow_vertices(&scene);
        assert_eq!(vertices.len(), triangles * 3);
        let unchanged = refresh_shadow_vertices(&mut vertices, &scene).unwrap();
        assert!(unchanged.iter().all(|update| update.changes.is_empty()));

        let before = unreal_to_render(scene.mesh.positions[3]);
        scene.mesh.positions[3] = Vec3::new(-1.0, 2.0, 3.0);
        let after = unreal_to_render(scene.mesh.positions[3]);
        let updates = refresh_shadow_vertices(&mut vertices, &scene).unwrap();
        let changed = updates
            .iter()
            .filter(|update| !update.changes.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].vertices, triangles * 3 - 3..triangles * 3);
        let others = [4, 5].map(|index| unreal_to_render(scene.mesh.positions[index]));
        assert_eq!(
            changed[0].changes,
            [ShadowChangeBounds::new(
                before.min(after).min(others[0]).min(others[1]),
                before.max(after).max(others[0]).max(others[1]),
            )]
        );
        assert_eq!(vertices, shadow_vertices(&scene).1);

        scene.surface_materials[0].mode = SurfaceMode::Translucent;
        assert!(refresh_shadow_vertices(&mut vertices, &scene).is_none());
    }

    #[test]
    fn added_and_removed_shadow_triangles_differ_as_a_whole() {
        let triangle = |x: f32| {
            [0.0, 1.0, 2.0].map(|y| ShadowVertex {
                position: [x, y, 0.0],
                transmission: 0.0,
            })
        };
        let bounds = |from: f32, to: f32| {
            ShadowChangeBounds::new(Vec3::new(from, 0.0, 0.0), Vec3::new(to, 2.0, 0.0))
        };
        let old = [triangle(1.0), triangle(2.0), triangle(3.0)].concat();
        let new = [triangle(1.0), triangle(4.0), triangle(5.0), triangle(6.0)].concat();
        // Place 5 moves, 7 goes, 8 and 9 come.
        assert_eq!(
            replaced_bounds((&[0, 5, 7], &old), (&[0, 5, 8, 9], &new)),
            [
                bounds(2.0, 4.0),
                bounds(3.0, 3.0),
                bounds(5.0, 5.0),
                bounds(6.0, 6.0)
            ]
        );
    }
}
