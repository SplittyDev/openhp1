//! What each light probe sees of the static world, found once per level.

use std::collections::HashMap;

use glam::{IVec3, Vec2, Vec3};
use openhp1_scene::{
    LightmapImage, RenderScene, SurfaceMode, TextureImage, render_to_unreal, unreal_to_render,
};
use rayon::prelude::*;

use super::trace::{Hit, Tracer};

/// Probes are at least this far apart, in world units.
const MIN_SPACING: f32 = 96.0;
/// The spacing widens until a level needs no more probes than this.
const MAX_PROBES: usize = 16_384;
/// Probe distances are stored up to this many spacings, which spans the
/// diagonal of a cell of probes.
pub(super) const DISTANCE_SPACINGS: f32 = 2.0;
/// Rays per probe.
pub(in crate::renderer) const RAYS: usize = 144;
/// Texels along each side of a probe's octahedral distance map, without and
/// with the border that lets it be filtered.
const DISTANCE_TEXELS: usize = 6;
pub(super) const DISTANCE_TILE: usize = DISTANCE_TEXELS + 2;
/// Light-map texels along each side of a surface patch.
const PATCH_TEXELS: u32 = 2;
/// A ray that met nothing that reflects light.
pub(super) const NO_PATCH: u32 = u32::MAX;
/// A grid cell without a probe.
pub(super) const NO_PROBE: u32 = u32::MAX;

/// A piece of a surface that reflects light toward probes.
pub(super) struct Patch {
    /// The light map that lights it, and its texels there.
    pub(super) lightmap: Option<usize>,
    pub(super) texels: [u32; 2],
    /// The surface's average texture colour, as displayed.
    pub(super) color: Vec3,
    pub(super) position: Vec3,
    pub(super) normal: Vec3,
    /// The probe whose light it also reflects.
    pub(super) probe: u32,
}

pub(super) struct Bake {
    pub(super) origin: Vec3,
    pub(super) spacing: f32,
    pub(super) size: [u32; 3],
    /// Each grid cell's probe, or [`NO_PROBE`].
    pub(super) cells: Vec<u32>,
    pub(super) probes: Vec<Vec3>,
    /// [`RAYS`] patches per probe, in ray order.
    pub(super) hits: Vec<u32>,
    pub(super) patches: Vec<Patch>,
    /// [`DISTANCE_TILE`] squared mean and deviation pairs per probe.
    pub(super) distances: Vec<[u8; 2]>,
}

impl Bake {
    pub(super) fn new(scene: &RenderScene) -> Self {
        Self::with_open(scene, |position| {
            scene
                .corona_visibility
                .leaf_at(render_to_unreal(position))
                .is_some()
        })
    }

    /// Places probes at the grid points that are `open`.
    pub(super) fn with_open(scene: &RenderScene, open: impl Fn(Vec3) -> bool + Sync) -> Self {
        let world = WorldTriangles::new(scene);
        let grid = Grid::new(&world.corners, open);
        Self::trace(scene, world, grid)
    }

    fn trace(scene: &RenderScene, world: WorldTriangles, grid: Grid) -> Self {
        let directions = ray_directions();
        let limit = grid.spacing * 64.0;
        let tracer = Tracer::new(world.corners);
        let texel_rays = distance_texel_rays(&directions);
        let traced = grid
            .probes
            .par_iter()
            .map(|&probe| {
                let hits = directions
                    .iter()
                    .map(|&direction| tracer.trace(probe, direction, limit))
                    .collect::<Vec<_>>();
                let range = grid.spacing * DISTANCE_SPACINGS;
                let distances = hits
                    .iter()
                    .map(|hit| hit.map_or(range, |hit| hit.distance.min(range)) / range)
                    .collect::<Vec<_>>();
                (hits, distance_tile(&distances, &texel_rays))
            })
            .collect::<Vec<_>>();

        let mut colors = HashMap::new();
        let mut indices = HashMap::new();
        let mut patches = Vec::new();
        let mut hits = Vec::with_capacity(traced.len() * RAYS);
        let mut distances = Vec::with_capacity(traced.len() * DISTANCE_TILE * DISTANCE_TILE);
        for ((probe_hits, tile), &probe) in traced.into_iter().zip(&grid.probes) {
            distances.extend(tile);
            for (hit, &direction) in probe_hits.into_iter().zip(&directions) {
                hits.push(match hit {
                    Some(hit) => {
                        let vertices = world.vertices[hit.triangle];
                        let position = probe + direction * hit.distance;
                        reflected_patch(scene, vertices, hit.barycentric, direction).map_or(
                            NO_PATCH,
                            |(key, normal)| {
                                *indices.entry(key).or_insert_with(|| {
                                    let (surface, lightmap, texels) = key;
                                    let texture = scene.surface_materials[surface].texture;
                                    patches.push(Patch {
                                        lightmap,
                                        texels,
                                        color: *colors.entry(texture).or_insert_with(|| {
                                            texture
                                                .and_then(|texture| scene.textures.get(texture))
                                                .map_or(Vec3::ZERO, average_color)
                                        }),
                                        position,
                                        normal,
                                        probe: grid.nearest(position + normal * grid.spacing * 0.5),
                                    });
                                    (patches.len() - 1) as u32
                                })
                            },
                        )
                    }
                    None => NO_PATCH,
                });
            }
        }
        Self {
            origin: grid.origin,
            spacing: grid.spacing,
            size: grid.size.to_array().map(|size| size as u32),
            cells: grid.cells,
            probes: grid.probes,
            hits,
            patches,
            distances,
        }
    }
}

/// The surface, light map and light-map texels a patch covers. Unlit surfaces
/// have no light map and form one patch each.
type PatchKey = (usize, Option<usize>, [u32; 2]);

/// The patch a ray along `direction` hits and its normal, unless it meets the
/// surface from behind or the surface is a backdrop.
fn reflected_patch(
    scene: &RenderScene,
    vertices: [usize; 3],
    barycentric: [f32; 2],
    direction: Vec3,
) -> Option<(PatchKey, Vec3)> {
    let mesh = &scene.mesh;
    let surface = mesh.vertex_surfaces[vertices[0]];
    let material = scene.surface_materials.get(surface)?;
    let normal = unreal_to_render(*mesh.normals.get(vertices[0])?).normalize_or_zero();
    if material.mode == SurfaceMode::Backdrop {
        return None;
    }
    let behind = normal.dot(direction) >= 0.0;
    if behind && !material.two_sided {
        return None;
    }
    let normal = if behind { -normal } else { normal };
    let lightmap = mesh
        .vertex_lightmaps
        .get(vertices[0])
        .copied()
        .flatten()
        .filter(|&lightmap| !material.unlit && lightmap < scene.lightmaps.len());
    let texels = lightmap.map_or([0; 2], |lightmap| {
        let [a, b, c] = vertices.map(|vertex| mesh.lightmap_coordinates[vertex]);
        let coordinates: Vec2 = a + (b - a) * barycentric[0] + (c - a) * barycentric[1];
        let image = &scene.lightmaps[lightmap];
        [
            (coordinates.x.max(0.0) as u32).min(image.width.saturating_sub(1)) / PATCH_TEXELS
                * PATCH_TEXELS,
            (coordinates.y.max(0.0) as u32).min(image.height.saturating_sub(1)) / PATCH_TEXELS
                * PATCH_TEXELS,
        ]
    });
    Some(((surface, lightmap, texels), normal))
}

/// The average displayed colour a patch's light map gives its texels.
pub(super) fn patch_light(patch: &Patch, lightmaps: &[LightmapImage]) -> Option<Vec3> {
    texel_light(lightmaps.get(patch.lightmap?)?, patch.texels)
}

fn texel_light(image: &LightmapImage, [x, y]: [u32; 2]) -> Option<Vec3> {
    let mut total = Vec3::ZERO;
    let mut count = 0.0;
    for y in y..(y + PATCH_TEXELS).min(image.height) {
        for x in x..(x + PATCH_TEXELS).min(image.width) {
            let texel = ((y * image.width + x) * 4) as usize;
            let texel = image.rgba.get(texel..texel + 3)?;
            total += Vec3::new(texel[0].into(), texel[1].into(), texel[2].into());
            count += 255.0;
        }
    }
    (count > 0.0).then(|| total / count)
}

fn average_color(texture: &TextureImage) -> Vec3 {
    let mut total = Vec3::ZERO;
    for texel in texture.rgba.chunks_exact(4) {
        // Masked texels are holes, which reflect nothing.
        if texel[3] != 0 {
            total += Vec3::new(texel[0].into(), texel[1].into(), texel[2].into());
        }
    }
    total / (255.0 * (texture.rgba.len() / 4).max(1) as f32)
}

/// The static world's solid triangles, in render space.
pub(in crate::renderer) struct WorldTriangles {
    pub(in crate::renderer) corners: Vec<[Vec3; 3]>,
    vertices: Vec<[usize; 3]>,
}

impl WorldTriangles {
    pub(in crate::renderer) fn new(scene: &RenderScene) -> Self {
        let mesh = &scene.mesh;
        let mut corners = Vec::new();
        let mut vertices = Vec::new();
        // The world's triangles come first; actor triangles have no node.
        for (indices, &surface) in mesh
            .indices
            .chunks_exact(3)
            .zip(&mesh.triangle_surfaces)
            .take(mesh.triangle_nodes.len())
        {
            let solid = scene
                .surface_materials
                .get(surface)
                .is_some_and(|material| {
                    matches!(material.mode, SurfaceMode::Opaque | SurfaceMode::Backdrop)
                });
            if solid {
                let triangle = [0, 1, 2].map(|corner| indices[corner] as usize);
                corners.push(triangle.map(|vertex| unreal_to_render(mesh.positions[vertex])));
                vertices.push(triangle);
            }
        }
        Self { corners, vertices }
    }

    /// The normal and the light map's displayed colour where a ray along
    /// `direction` meets a lit surface. Windows do not count.
    pub(in crate::renderer) fn lit_surface(
        &self,
        scene: &RenderScene,
        hit: &Hit,
        direction: Vec3,
    ) -> Option<(Vec3, Vec3)> {
        let vertices = self.vertices[hit.triangle];
        let ((surface, lightmap, texels), normal) =
            reflected_patch(scene, vertices, hit.barycentric, direction)?;
        if scene.surface_materials[surface].volumetric_source {
            return None;
        }
        Some((normal, texel_light(&scene.lightmaps[lightmap?], texels)?))
    }
}

struct Grid {
    origin: Vec3,
    spacing: f32,
    size: IVec3,
    cells: Vec<u32>,
    probes: Vec<Vec3>,
}

impl Grid {
    /// Covers `triangles` with probes at the grid points that are `open`.
    fn new(triangles: &[[Vec3; 3]], open: impl Fn(Vec3) -> bool + Sync) -> Self {
        let corners = triangles.iter().flatten();
        let minimum = corners.clone().copied().fold(Vec3::INFINITY, Vec3::min);
        let maximum = corners.copied().fold(Vec3::NEG_INFINITY, Vec3::max);
        if minimum.cmpgt(maximum).any() {
            return Self {
                origin: Vec3::ZERO,
                spacing: MIN_SPACING,
                size: IVec3::ONE,
                cells: vec![NO_PROBE],
                probes: Vec::new(),
            };
        }
        let mut spacing = MIN_SPACING;
        loop {
            let size = ((maximum - minimum) / spacing)
                .ceil()
                .as_ivec3()
                .max(IVec3::ONE);
            let cells = size.x as usize * size.y as usize * size.z as usize;
            // Half a cell in from the bounds, so no probe lies on them.
            let origin = (minimum + maximum - (size - IVec3::ONE).as_vec3() * spacing) * 0.5;
            // Even a mostly solid level's empty cells take memory.
            if cells <= MAX_PROBES * 64 {
                let open = (0..cells)
                    .into_par_iter()
                    .map(|cell| origin + cell_position(cell, size).as_vec3() * spacing)
                    .map(|position| open(position).then_some(position))
                    .collect::<Vec<_>>();
                let count = open.iter().flatten().count();
                if count <= MAX_PROBES {
                    let mut next = 0;
                    let cells = open
                        .iter()
                        .map(|position| {
                            position.map_or(NO_PROBE, |_| {
                                next += 1;
                                next - 1
                            })
                        })
                        .collect();
                    return Self {
                        origin,
                        spacing,
                        size,
                        cells,
                        probes: open.into_iter().flatten().collect(),
                    };
                }
            }
            spacing *= 1.1;
        }
    }

    /// The probe of the grid point nearest `position`, or of the nearest
    /// neighbour that has one.
    fn nearest(&self, position: Vec3) -> u32 {
        let center = ((position - self.origin) / self.spacing).round().as_ivec3();
        let mut best = (f32::INFINITY, NO_PROBE);
        for z in -1..=1 {
            for y in -1..=1 {
                for x in -1..=1 {
                    let cell = center + IVec3::new(x, y, z);
                    if cell.cmplt(IVec3::ZERO).any() || cell.cmpge(self.size).any() {
                        continue;
                    }
                    let index = (cell.z * self.size.y + cell.y) * self.size.x + cell.x;
                    let probe = self.cells[index as usize];
                    let distance =
                        position.distance_squared(self.origin + cell.as_vec3() * self.spacing);
                    if probe != NO_PROBE && distance < best.0 {
                        best = (distance, probe);
                    }
                }
            }
        }
        best.1
    }
}

fn cell_position(cell: usize, size: IVec3) -> IVec3 {
    let cell = cell as i32;
    IVec3::new(
        cell % size.x,
        cell / size.x % size.y,
        cell / size.x / size.y,
    )
}

/// Evenly spread directions (a Fibonacci sphere).
pub(in crate::renderer) fn ray_directions() -> [Vec3; RAYS] {
    std::array::from_fn(|ray| {
        let y = 1.0 - (2.0 * ray as f32 + 1.0) / RAYS as f32;
        let angle = ray as f32 * 2.399_963_1;
        let radius = (1.0 - y * y).sqrt();
        Vec3::new(radius * angle.cos(), y, radius * angle.sin())
    })
}

/// The direction of a point of the octahedral map's unit square. Matches
/// `octahedral` in `scene.wgsl`.
pub(in crate::renderer) fn octahedral_direction(point: Vec2) -> Vec3 {
    let point = point * 2.0 - 1.0;
    let mut direction = Vec3::new(point.x, point.y, 1.0 - point.x.abs() - point.y.abs());
    if direction.z < 0.0 {
        let folded = (1.0 - Vec2::new(direction.y, direction.x).abs())
            * Vec2::new(1.0_f32.copysign(direction.x), 1.0_f32.copysign(direction.y));
        direction.x = folded.x;
        direction.y = folded.y;
    }
    direction.normalize()
}

/// The weight of each ray in each inner texel of a distance map.
fn distance_texel_rays(directions: &[Vec3; RAYS]) -> Vec<Vec<(usize, f32)>> {
    (0..DISTANCE_TEXELS * DISTANCE_TEXELS)
        .map(|texel| {
            let point = Vec2::new(
                (texel % DISTANCE_TEXELS) as f32 + 0.5,
                (texel / DISTANCE_TEXELS) as f32 + 0.5,
            ) / DISTANCE_TEXELS as f32;
            let direction = octahedral_direction(point);
            directions
                .iter()
                .enumerate()
                .map(|(ray, other)| (ray, direction.dot(*other).max(0.0).powi(24)))
                .filter(|(_, weight)| *weight > 0.01)
                .collect()
        })
        .collect()
}

/// A probe's distance map: the mean and standard deviation of `distances`
/// around each texel's direction, with a border copied across the edges the
/// octahedral map joins.
fn distance_tile(
    distances: &[f32],
    texel_rays: &[Vec<(usize, f32)>],
) -> [[u8; 2]; DISTANCE_TILE * DISTANCE_TILE] {
    let inner = texel_rays
        .iter()
        .map(|rays| {
            let total = rays.iter().map(|(_, weight)| weight).sum::<f32>();
            let average = |value: &dyn Fn(f32) -> f32| {
                rays.iter()
                    .map(|&(ray, weight)| value(distances[ray]) * weight)
                    .sum::<f32>()
                    / total
            };
            let mean = average(&|distance| distance);
            let variance = average(&|distance| (distance - mean) * (distance - mean));
            [mean, variance.sqrt()].map(|value| (value * 255.0).round() as u8)
        })
        .collect::<Vec<_>>();
    std::array::from_fn(|texel| {
        let last = DISTANCE_TEXELS as i32 - 1;
        let mut x = (texel % DISTANCE_TILE) as i32 - 1;
        let mut y = (texel / DISTANCE_TILE) as i32 - 1;
        // Crossing an edge continues from the mirrored point of that edge.
        if x < 0 || x > last {
            x = x.clamp(0, last);
            y = last - y;
        }
        if y < 0 || y > last {
            y = y.clamp(0, last);
            x = last - x;
        }
        inner[y as usize * DISTANCE_TEXELS + x as usize]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_skip_solid_points_and_widen_to_the_probe_limit() {
        let corners = |extent: f32| vec![[Vec3::ZERO, Vec3::splat(extent), Vec3::X * extent]];
        let grid = Grid::new(&corners(960.0), |position| position.x < 480.0);
        assert_eq!(grid.spacing, MIN_SPACING);
        assert_eq!(grid.size, IVec3::splat(10));
        assert_eq!(grid.probes.len(), 500);
        assert!(grid.probes.iter().all(|probe| probe.x < 480.0));
        assert_eq!(grid.cells[0], 0);
        assert_eq!(grid.cells[9], NO_PROBE);
        assert_eq!(grid.nearest(grid.probes[3] + 10.0), 3);
        // A solid point uses the open point beside it.
        let solid = grid.origin + Vec3::X * grid.spacing * 5.0;
        assert_eq!(grid.nearest(solid), 4);
        assert_eq!(grid.nearest(Vec3::splat(9000.0)), NO_PROBE);

        let wide = Grid::new(&corners(9600.0), |_| true);
        assert!(wide.spacing > MIN_SPACING);
        assert!(wide.probes.len() <= MAX_PROBES);
        assert!(Grid::new(&[], |_| true).probes.is_empty());
    }

    #[test]
    fn distance_maps_keep_each_direction_and_join_at_their_borders() {
        let directions = ray_directions();
        let rays = distance_texel_rays(&directions);
        assert!(rays.iter().all(|rays| rays.len() >= 3));
        // A wall close by along +X and open space elsewhere.
        let distances = directions.map(|direction| if direction.x > 0.6 { 0.2 } else { 1.0 });
        let tile = distance_tile(&distances, &rays);
        for y in 0..DISTANCE_TEXELS {
            for x in 0..DISTANCE_TEXELS {
                let point = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / DISTANCE_TEXELS as f32;
                let mean = f32::from(tile[(y + 1) * DISTANCE_TILE + x + 1][0]) / 255.0;
                let direction = octahedral_direction(point);
                if direction.x > 0.9 {
                    assert!(mean < 0.35, "{direction} {mean}");
                } else if direction.x < 0.2 {
                    assert!(mean > 0.9, "{direction} {mean}");
                }
            }
        }
        // The border left of a row holds the mirrored row's first texel.
        assert_eq!(
            tile[2 * DISTANCE_TILE],
            tile[(DISTANCE_TEXELS - 1) * DISTANCE_TILE + 1]
        );
    }

    #[test]
    fn rays_cover_the_sphere_evenly() {
        let directions = ray_directions();
        assert!(directions.iter().sum::<Vec3>().length() < 0.05 * RAYS as f32);
        assert!(directions.iter().all(|d| (d.length() - 1.0).abs() < 1.0e-5));
    }
}
