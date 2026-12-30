//! Diffuse light that the static world reflects, for the Modern renderer.
//!
//! A grid of probes fills a level's open space. Each traces a fixed set of
//! rays through the static world once per level and remembers the surface
//! patches they meet. While the game runs, the patches take their light from
//! the scene's current light maps, so animated and moving lights reflect too,
//! and the probes gather it a few at a time. A patch also reflects its nearest
//! probe's light, which adds further bounces.

mod bake;
mod trace;

use std::hash::{Hash, Hasher};

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use openhp1_scene::{LightmapImage, RenderScene};
use rayon::prelude::*;
use wgpu::util::DeviceExt;

pub(super) use bake::{WorldTriangles, octahedral_direction, ray_directions};
pub(super) use trace::Tracer;

use super::window_light::WindowLight;
use bake::{Bake, DISTANCE_SPACINGS, DISTANCE_TILE, NO_PATCH, NO_PROBE, Patch, RAYS};

/// How strongly reflected light shows. The levels' authored light already
/// allows for some, as zone ambient.
const STRENGTH: f32 = 1.0;
/// The brightness towards which reflected light levels off.
const LIMIT: f32 = 0.08;
/// Frames over which every probe is refreshed once.
const REFRESH_FRAMES: usize = 8;
/// Seconds in which a probe closes most of the way to its current light.
const RESPONSE_SECONDS: f32 = 0.15;
/// Changes smaller than this are not worth another refresh.
const SETTLED: f32 = 1.0 / 2048.0;
/// Refreshes of every probe before a new level is first drawn.
const INITIAL_BOUNCES: usize = 5;
/// Distance maps along each row of their atlas.
const ATLAS_COLUMNS: usize = 128;

/// Light arriving along each of `+X, -X, +Y, -Y, +Z, -Z`, as linear radiance
/// averaged by cosine. `w` is unused.
type Probe = [[f32; 4]; 6];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuGrid {
    /// `w` is the distance between probes.
    origin: [f32; 4],
    /// `w` is the longest distance the distance maps hold.
    size: [f32; 4],
    /// The strength, and the distance atlas's size in tiles.
    params: [f32; 4],
}

/// The CPU side: what the probes see and how much light reaches them.
struct Probes {
    bake: Bake,
    /// Each patch's reflected light from light maps alone.
    direct: Vec<Vec3>,
    /// Each patch's reflected or, for glass, given window light.
    window: Vec<Vec3>,
    /// Each patch's colour as linear reflectance.
    reflectance: Vec<Vec3>,
    /// The patches each light map lights.
    lit_by: Vec<Vec<u32>>,
    values: Vec<Probe>,
    /// The next probe to refresh.
    cursor: usize,
    /// Probes to refresh before the light has settled; zero when idle.
    pending: usize,
    ray_weights: Vec<[f32; 6]>,
}

impl Probes {
    fn new(
        bake: Bake,
        lightmaps: &[LightmapImage],
        window: impl Fn(Vec3, Vec3) -> Vec3 + Sync,
    ) -> Self {
        let mut lit_by = vec![Vec::new(); lightmaps.len()];
        for (index, patch) in bake.patches.iter().enumerate() {
            if let Some(lightmap) = patch.lightmap {
                lit_by[lightmap].push(index as u32);
            }
        }
        let mut probes = Self {
            direct: vec![Vec3::ZERO; bake.patches.len()],
            window: vec![Vec3::ZERO; bake.patches.len()],
            reflectance: bake.patches.iter().map(|p| to_linear(p.color)).collect(),
            lit_by,
            values: vec![[[0.0; 4]; 6]; bake.probes.len()],
            cursor: 0,
            pending: 0,
            ray_weights: ray_weights(),
            bake,
        };
        probes.light_windows(window);
        probes.relight_all(lightmaps);
        for _ in 0..INITIAL_BOUNCES {
            probes.refresh(probes.values.len(), 1.0);
        }
        probes
    }

    /// Takes every patch's window light from `window`, which gives the light
    /// on a surface at a position facing a normal.
    fn light_windows(&mut self, window: impl Fn(Vec3, Vec3) -> Vec3 + Sync) {
        self.window = self
            .bake
            .patches
            .par_iter()
            .zip(&self.reflectance)
            .map(|(patch, reflectance)| window(patch.position, patch.normal) * reflectance)
            .collect();
        self.pending = self.values.len();
    }

    /// Takes every patch's light from the scene's light maps.
    fn relight_all(&mut self, lightmaps: &[LightmapImage]) {
        self.direct = self
            .bake
            .patches
            .par_iter()
            .map(|patch| direct_light(patch, lightmaps))
            .collect();
        self.pending = self.values.len();
    }

    /// Takes the light of the patches lit by the `changed` light maps.
    fn relight(&mut self, lightmaps: &[LightmapImage], changed: &[usize]) {
        for patches in changed.iter().filter_map(|&index| self.lit_by.get(index)) {
            for &patch in patches {
                let patch = patch as usize;
                let light = direct_light(&self.bake.patches[patch], lightmaps);
                if light != self.direct[patch] {
                    self.direct[patch] = light;
                    self.pending = self.values.len();
                }
            }
        }
    }

    /// Moves the next `count` probes `response` of the way to the light they
    /// now receive. Returns the range refreshed.
    fn refresh(&mut self, count: usize, response: f32) -> std::ops::Range<usize> {
        if self.cursor >= self.values.len() {
            self.cursor = 0;
        }
        let range = self.cursor..(self.cursor + count).min(self.values.len());
        let updated = range
            .clone()
            .into_par_iter()
            .with_min_len(16)
            .map(|probe| self.gather(probe))
            .collect::<Vec<_>>();
        let mut change = 0.0_f32;
        for (value, updated) in self.values[range.clone()].iter_mut().zip(updated) {
            for (value, updated) in value.iter_mut().flatten().zip(updated.iter().flatten()) {
                let difference = updated - *value;
                change = change.max(difference.abs());
                *value += difference * response;
            }
        }
        self.cursor = range.end;
        self.pending = if change > SETTLED {
            self.values.len()
        } else {
            self.pending.saturating_sub(range.len())
        };
        range
    }

    /// The light `probe` receives from its patches.
    fn gather(&self, probe: usize) -> Probe {
        let mut sides = [Vec3::ZERO; 6];
        let hits = &self.bake.hits[probe * RAYS..(probe + 1) * RAYS];
        for (&hit, weights) in hits.iter().zip(&self.ray_weights) {
            if hit == NO_PATCH {
                continue;
            }
            let patch = hit as usize;
            let mut light = self.direct[patch] + self.window[patch];
            let Patch { probe, normal, .. } = &self.bake.patches[patch];
            if let Some(received) = self.values.get(*probe as usize) {
                light += self.reflectance[patch] * directional(received, *normal);
            }
            for (side, weight) in sides.iter_mut().zip(weights) {
                *side += light * *weight;
            }
        }
        sides.map(|side| side.extend(0.0).to_array())
    }
}

/// A probe's light on a surface facing `normal`. Matches `probe_light` in
/// `scene.wgsl`.
fn directional(probe: &Probe, normal: Vec3) -> Vec3 {
    let squared = normal * normal;
    let side = |axis: usize| {
        let side = &probe[axis * 2 + usize::from(normal[axis] < 0.0)];
        Vec3::new(side[0], side[1], side[2]) * squared[axis]
    };
    side(0) + side(1) + side(2)
}

/// Each ray's share of the light on each of a probe's sides.
fn ray_weights() -> Vec<[f32; 6]> {
    let axes = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ];
    let directions = bake::ray_directions();
    let totals = axes.map(|axis| directions.iter().map(|d| d.dot(axis).max(0.0)).sum::<f32>());
    directions
        .iter()
        .map(|d| std::array::from_fn(|side| d.dot(axes[side]).max(0.0) / totals[side]))
        .collect()
}

/// The light `patch` reflects from its light map: the displayed colour the
/// scene shader gives it, made linear.
fn direct_light(patch: &Patch, lightmaps: &[LightmapImage]) -> Vec3 {
    bake::patch_light(patch, lightmaps).map_or(Vec3::ZERO, |light| {
        to_linear((patch.color * light * 2.0).min(Vec3::ONE))
    })
}

pub(super) fn to_linear(color: Vec3) -> Vec3 {
    let convert = |value: f32| {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    Vec3::new(convert(color.x), convert(color.y), convert(color.z))
}

/// Identifies the static world a bake belongs to.
pub(super) fn world_fingerprint(scene: &RenderScene) -> u64 {
    let mesh = &scene.mesh;
    let mut hasher = std::hash::DefaultHasher::new();
    mesh.triangle_nodes.len().hash(&mut hasher);
    scene
        .lightmaps
        .len()
        .min(scene.realtime_lightmaps.len())
        .hash(&mut hasher);
    let world = mesh.triangle_nodes.len();
    for (&index, _) in mesh.indices.iter().zip(0..world * 3) {
        index.hash(&mut hasher);
        if let Some(position) = mesh.positions.get(index as usize) {
            position.to_array().map(f32::to_bits).hash(&mut hasher);
        }
    }
    mesh.triangle_surfaces[..world.min(mesh.triangle_surfaces.len())].hash(&mut hasher);
    hasher.finish()
}

pub(super) struct GlobalIllumination {
    /// `None` when off or without open space; the bindings then hold
    /// placeholders.
    probes: Option<Probes>,
    /// The static world the probes belong to, or `None` when off.
    fingerprint: Option<u64>,
    /// Whether the probes gather window light.
    windows: bool,
    last_time: Option<f32>,
    pub(super) grid_buffer: wgpu::Buffer,
    pub(super) probe_buffer: wgpu::Buffer,
    pub(super) cell_view: wgpu::TextureView,
    pub(super) distance_view: wgpu::TextureView,
}

impl GlobalIllumination {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderScene,
        enabled: bool,
        windows: &WindowLight,
    ) -> Self {
        let probes = enabled
            .then(|| {
                Probes::new(Bake::new(scene), &scene.lightmaps, |point, normal| {
                    windows.light_at(point, normal)
                })
            })
            .filter(|probes| !probes.values.is_empty());
        let bake = probes.as_ref().map(|probes| &probes.bake);
        let rows = bake
            .map_or(1, |bake| bake.probes.len().div_ceil(ATLAS_COLUMNS))
            .max(1);
        let grid = bake.map_or(GpuGrid::zeroed(), |bake| GpuGrid {
            origin: bake.origin.extend(bake.spacing).to_array(),
            size: Vec3::from(bake.size.map(|size| size as f32))
                .extend(bake.spacing * DISTANCE_SPACINGS)
                .to_array(),
            params: [STRENGTH, ATLAS_COLUMNS as f32, rows as f32, LIMIT],
        });
        let grid_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("OpenHP1 probe grid"),
            contents: bytemuck::bytes_of(&grid),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let probe_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("OpenHP1 probes"),
            contents: match &probes {
                Some(probes) => bytemuck::cast_slice(&probes.values),
                None => bytemuck::bytes_of(&[[0.0_f32; 4]; 6]),
            },
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });
        let cells = bake.map_or(&[NO_PROBE][..], |bake| &bake.cells);
        let [width, height, depth] = bake.map_or([1; 3], |bake| bake.size);
        let cell_view = data_texture(
            device,
            queue,
            "OpenHP1 probe cells",
            wgpu::TextureFormat::R32Uint,
            wgpu::TextureDimension::D3,
            [width, height, depth],
            bytemuck::cast_slice(cells),
        );
        let atlas = bake.map_or_else(
            || vec![[0; 2]; ATLAS_COLUMNS * DISTANCE_TILE * DISTANCE_TILE],
            |bake| distance_atlas(&bake.distances, rows),
        );
        let distance_view = data_texture(
            device,
            queue,
            "OpenHP1 probe distances",
            wgpu::TextureFormat::Rg8Unorm,
            wgpu::TextureDimension::D2,
            [
                (ATLAS_COLUMNS * DISTANCE_TILE) as u32,
                (rows * DISTANCE_TILE) as u32,
                1,
            ],
            bytemuck::cast_slice(&atlas),
        );
        Self {
            probes,
            fingerprint: enabled.then(|| world_fingerprint(scene)),
            windows: windows.enabled(),
            last_time: None,
            grid_buffer,
            probe_buffer,
            cell_view,
            distance_view,
        }
    }

    /// Follows a rebuild of the renderer, baking again only for another
    /// static world.
    pub(super) fn rebuilt(
        mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderScene,
        windows: &WindowLight,
    ) -> Self {
        if self.enabled() && self.fingerprint != Some(world_fingerprint(scene)) {
            return Self::new(device, queue, scene, true, windows);
        }
        if let Some(probes) = &mut self.probes {
            if self.windows != windows.enabled() {
                probes.light_windows(|point, normal| windows.light_at(point, normal));
            }
            probes.relight_all(&scene.lightmaps);
        }
        self.windows = windows.enabled();
        self
    }

    pub(super) fn enabled(&self) -> bool {
        self.fingerprint.is_some()
    }

    /// Follows light maps that changed since the last call.
    pub(super) fn relight(&mut self, lightmaps: &[LightmapImage], changed: &[usize]) {
        if let Some(probes) = &mut self.probes {
            probes.relight(lightmaps, changed);
        }
    }

    /// Refreshes this frame's share of the probes. `time` is the renderer's
    /// running clock in seconds.
    pub(super) fn update(&mut self, queue: &wgpu::Queue, time: f32) {
        let elapsed = self.last_time.map_or(0.0, |last| (time - last).max(0.0));
        self.last_time = Some(time);
        let Some(probes) = &mut self.probes else {
            return;
        };
        // A paused clock moves nothing, so nothing counts as refreshed.
        if probes.pending == 0 || elapsed == 0.0 {
            return;
        }
        // Each probe waits REFRESH_FRAMES frames between its refreshes.
        let response = 1.0 - (-elapsed * REFRESH_FRAMES as f32 / RESPONSE_SECONDS).exp();
        let count = probes.values.len().div_ceil(REFRESH_FRAMES);
        let range = probes.refresh(count, response);
        queue.write_buffer(
            &self.probe_buffer,
            (range.start * size_of::<Probe>()) as u64,
            bytemuck::cast_slice(&probes.values[range]),
        );
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.probes.as_ref().map_or(0, |probes| {
            size_of_val(probes.values.as_slice())
                + size_of_val(probes.bake.cells.as_slice())
                + size_of_val(probes.bake.distances.as_slice())
        })
    }
}

/// Lays the probes' distance maps out in rows of [`ATLAS_COLUMNS`].
fn distance_atlas(tiles: &[[u8; 2]], rows: usize) -> Vec<[u8; 2]> {
    let width = ATLAS_COLUMNS * DISTANCE_TILE;
    let mut atlas = vec![[0; 2]; width * rows * DISTANCE_TILE];
    for (probe, tile) in tiles
        .chunks_exact(DISTANCE_TILE * DISTANCE_TILE)
        .enumerate()
    {
        let left = probe % ATLAS_COLUMNS * DISTANCE_TILE;
        let top = probe / ATLAS_COLUMNS * DISTANCE_TILE;
        for (row, texels) in tile.chunks_exact(DISTANCE_TILE).enumerate() {
            let start = (top + row) * width + left;
            atlas[start..start + DISTANCE_TILE].copy_from_slice(texels);
        }
    }
    atlas
}

fn data_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    format: wgpu::TextureFormat,
    dimension: wgpu::TextureDimension,
    [width, height, depth_or_array_layers]: [u32; 3],
    data: &[u8],
) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            data,
        )
        .create_view(&Default::default())
}

#[cfg(test)]
mod tests {
    use openhp1_scene::{SurfaceMaterial, TextureImage, TriangleMesh, render_to_unreal};

    use super::*;

    const LIT: u8 = 96;

    /// A closed box 960 units across with a grey, light-mapped inside. Only
    /// the floor's light map is lit.
    fn lit_box(grey: u8) -> RenderScene {
        let half = 480.0;
        let mut mesh = TriangleMesh::default();
        for side in 0..6 {
            let axis = side / 2;
            let sign = if side % 2 == 0 { -1.0 } else { 1.0 };
            let mut normal = Vec3::ZERO;
            normal[axis] = -sign;
            let mut across = Vec3::ZERO;
            across[(axis + 1) % 3] = half;
            let mut along = Vec3::ZERO;
            along[(axis + 2) % 3] = half;
            let center = normal * -half;
            let first = mesh.positions.len() as u32;
            for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                mesh.positions
                    .push(render_to_unreal(center + across * u + along * v));
                mesh.normals.push(render_to_unreal(normal));
                mesh.lightmap_coordinates
                    .push(glam::Vec2::new(u + 1.0, v + 1.0) * 2.0);
                mesh.vertex_lightmaps.push(Some(side));
                mesh.vertex_surfaces.push(0);
            }
            mesh.indices
                .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
            mesh.triangle_surfaces.extend([0, 0]);
            mesh.triangle_nodes.extend([0, 0]);
        }
        // Sides 2 and 3 are the render-space floor and ceiling.
        let lightmaps = (0..6).map(|side| lightmap(if side == 2 { LIT } else { 0 }));
        RenderScene {
            lightmaps: lightmaps.collect(),
            textures: vec![TextureImage {
                width: 1,
                height: 1,
                logical_width: 1,
                logical_height: 1,
                rgba: vec![grey, grey, grey, 255],
                mips: Vec::new(),
            }],
            surface_materials: vec![SurfaceMaterial {
                texture: Some(0),
                ..Default::default()
            }],
            mesh,
            realtime_lightmaps: Vec::new(),
            dynamic_lights: Vec::new(),
            light_animation: Default::default(),
            coronas: Vec::new(),
            corona_visibility: Default::default(),
            actor_submissions: Vec::new(),
            transmission_masks: Default::default(),
            warp_portals: Vec::new(),
            sky_zone: None,
            light_rays: Vec::new(),
            vertex_opacities: Vec::new(),
            actor_lighting: Vec::new(),
        }
    }

    fn lightmap(value: u8) -> LightmapImage {
        LightmapImage {
            width: 4,
            height: 4,
            rgba: [value, value, value, 255].repeat(16),
        }
    }

    fn box_probes(grey: u8) -> Probes {
        let scene = lit_box(grey);
        Probes::new(
            Bake::with_open(&scene, |_| true),
            &scene.lightmaps,
            |_, _| Vec3::ZERO,
        )
    }

    /// The average of the eight probes around the middle of the box, so
    /// that no single probe's position favours a side.
    fn center(probes: &Probes) -> Probe {
        let middle = probes.bake.probes.iter().zip(&probes.values);
        let middle = middle.filter(|(position, _)| position.abs().max_element() < 50.0);
        let mut average = Probe::default();
        let mut count = 0;
        for (_, probe) in middle {
            count += 1;
            for (total, value) in average.iter_mut().flatten().zip(probe.iter().flatten()) {
                *total += value / 8.0;
            }
        }
        assert_eq!(count, 8);
        average
    }

    #[test]
    fn a_lit_floor_lights_what_faces_down_and_then_the_whole_room() {
        let probe = center(&box_probes(128));
        let floor = to_linear(Vec3::splat(128.0 / 255.0 * f32::from(LIT) / 255.0 * 2.0)).x;
        let [right, left, up, down, ..] = probe.map(|side| side[0]);
        assert!(down > up * 3.0, "{down} {up}");
        assert!((right - left).abs() < right * 0.2);
        // Walls and ceiling have no light of their own; they bounce it back.
        assert!(up > 0.0);
        assert!(down < floor * 1.5);
        // Without reflectance there is nothing to gather.
        assert!(center(&box_probes(0)).iter().flatten().all(|&v| v == 0.0));
    }

    #[test]
    fn repeated_bounces_settle_and_then_the_probes_rest() {
        let mut probes = box_probes(200);
        for _ in 0..200 {
            probes.refresh(probes.values.len(), 1.0);
        }
        let settled = probes.values.clone();
        assert_eq!(probes.pending, 0);
        probes.refresh(probes.values.len(), 1.0);
        for (before, after) in settled.iter().flatten().zip(probes.values.iter().flatten()) {
            assert!(after[0].is_finite() && (after[0] - before[0]).abs() < SETTLED);
        }
    }

    #[test]
    fn changed_light_maps_reach_the_probes_gradually() {
        let mut probes = box_probes(128);
        let before = center(&probes)[3][0];
        let mut lightmaps = lit_box(128).lightmaps;
        probes.pending = 0;
        probes.relight(&lightmaps, &[2]);
        assert_eq!(probes.pending, 0, "an unchanged light map needs no work");

        lightmaps[2] = lightmap(0);
        probes.relight(&lightmaps, &[2]);
        assert!(probes.pending > 0);
        probes.refresh(probes.values.len(), 0.5);
        let after = center(&probes)[3][0];
        assert!(after < before && after > before * 0.3, "{before} {after}");
        for _ in 0..100 {
            probes.refresh(probes.values.len(), 0.5);
        }
        assert!(center(&probes)[3][0] < before * 0.01);
    }

    #[test]
    fn a_surface_takes_light_from_the_sides_it_faces() {
        let mut probe = Probe::default();
        probe[0] = [1.0, 0.0, 0.0, 0.0];
        probe[3] = [0.0, 0.0, 1.0, 0.0];
        assert_eq!(directional(&probe, Vec3::X), Vec3::X);
        assert_eq!(directional(&probe, Vec3::NEG_X), Vec3::ZERO);
        let slanted = directional(&probe, Vec3::new(1.0, -1.0, 0.0).normalize());
        assert!((slanted - Vec3::new(0.5, 0.0, 0.5)).length() < 1.0e-5);
    }

    #[test]
    fn a_moved_world_is_another_world_but_actors_are_not() {
        let mut scene = lit_box(128);
        let original = world_fingerprint(&scene);
        // Actor geometry follows the world's.
        scene.mesh.positions.push(Vec3::ONE);
        scene.mesh.indices.extend([24, 24, 24]);
        scene.mesh.triangle_surfaces.push(0);
        assert_eq!(world_fingerprint(&scene), original);
        scene.mesh.positions[0].x += 1.0;
        assert_ne!(world_fingerprint(&scene), original);
    }

    #[test]
    fn shader_constants_match() {
        let shader = crate::renderer::SCENE_SHADER;
        assert!(shader.contains(&format!("PROBE_DISTANCE_TILE = {DISTANCE_TILE}.0;")));
        assert!(shader.contains(&format!("PROBE_DISTANCE_TEXELS = {}.0;", DISTANCE_TILE - 2)));
    }
}
