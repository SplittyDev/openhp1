use std::mem::size_of;

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use openhp1_scene::{RenderScene, SurfaceMode};
use wgpu::util::DeviceExt;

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
        let vertices = shadow_vertices(scene);
        let fallback_vertex = ShadowVertex::zeroed();
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("OpenHP1 volumetric shadow vertices"),
            contents: if vertices.is_empty() {
                bytemuck::bytes_of(&fallback_vertex)
            } else {
                bytemuck::cast_slice(&vertices)
            },
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        Self {
            vertex_buffer,
            vertices,
        }
    }

    /// Returns where triangles changed, or `None` if the scene needs a rebuild.
    pub(super) fn update(
        &mut self,
        queue: &wgpu::Queue,
        scene: &RenderScene,
    ) -> Option<Vec<ShadowChangeBounds>> {
        let vertices = shadow_vertices(scene);
        if vertices.len() != self.vertices.len() {
            return None;
        }
        let changes = changed_shadow_bounds(&self.vertices, &vertices);
        if !changes.is_empty() {
            queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        }
        self.vertices = vertices;
        Some(changes)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.vertices.is_empty()
    }

    pub(super) fn draw<'pass>(&'pass self, pass: &mut wgpu::RenderPass<'pass>) {
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.draw(0..self.vertices.len() as u32, 0..1);
    }
}

fn shadow_vertices(scene: &RenderScene) -> Vec<ShadowVertex> {
    let mut vertices = Vec::new();
    for (triangle, surface) in scene
        .mesh
        .indices
        .chunks_exact(3)
        .zip(&scene.mesh.triangle_surfaces)
    {
        if !is_shadow_caster(scene, *surface) {
            continue;
        }
        let &[a, b, c] = triangle else {
            continue;
        };
        let [Some(a), Some(b), Some(c)] =
            [a, b, c].map(|index| scene.mesh.positions.get(index as usize).copied())
        else {
            continue;
        };
        let transmission = triangle_transmission(scene, triangle, *surface);
        vertices.extend([a, b, c].into_iter().map(|position| ShadowVertex {
            position: unreal_to_render(position).to_array(),
            transmission,
        }));
    }
    vertices
}

fn changed_shadow_bounds(
    previous: &[ShadowVertex],
    current: &[ShadowVertex],
) -> Vec<ShadowChangeBounds> {
    previous
        .chunks_exact(3)
        .zip(current.chunks_exact(3))
        .filter(|(previous, current)| previous != current)
        .map(|(previous, current)| {
            previous.iter().chain(current).fold(
                ShadowChangeBounds::new(Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
                |bounds, vertex| {
                    let position = Vec3::from_array(vertex.position);
                    ShadowChangeBounds::new(
                        bounds.minimum.min(position),
                        bounds.maximum.max(position),
                    )
                },
            )
        })
        .collect()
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
            vertex_opacities: Vec::new(),
            actor_lighting: Vec::new(),
        }
    }

    #[test]
    fn only_opaque_geometry_casts_shadows() {
        assert_eq!(shadow_vertices(&scene(SurfaceMode::Opaque)).len(), 3);
        assert!(shadow_vertices(&scene(SurfaceMode::Backdrop)).is_empty());
        assert!(shadow_vertices(&scene(SurfaceMode::Translucent)).is_empty());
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

        let vertices = shadow_vertices(&scene);
        assert!(vertices.iter().all(|vertex| vertex.transmission == 1.0));

        scene.textures[0].rgba[..3].fill(0);
        let vertices = shadow_vertices(&scene);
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

        let vertices = shadow_vertices(&scene);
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
        let vertex = |position: Vec3| ShadowVertex {
            position: position.to_array(),
            transmission: 0.0,
        };
        let previous = [vertex(Vec3::ZERO), vertex(Vec3::X), vertex(Vec3::Y)];
        let current = [vertex(-Vec3::X), vertex(Vec3::X), vertex(Vec3::Y * 2.0)];
        assert_eq!(
            changed_shadow_bounds(&previous, &current),
            [ShadowChangeBounds::new(-Vec3::X, Vec3::new(1.0, 2.0, 0.0))]
        );
        assert!(changed_shadow_bounds(&current, &current).is_empty());
    }
}
