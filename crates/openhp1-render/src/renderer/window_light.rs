//! Light that falls through the static world's windows, for the Modern
//! renderer.
//!
//! Each window glows and casts its picture into the room along one direction,
//! sharp beside the glass and softer farther away. Windows and walls do not
//! move, so what stands in the way of each window is traced once per level,
//! as is the short list of windows that reach each cell of a grid. A pixel
//! then looks up its cell and projects itself back onto those few windows.

use std::{collections::HashMap, mem::offset_of};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4};
use openhp1_scene::{RenderScene, SurfaceMode, TextureImage, TransmissionMask, unreal_to_render};
use rayon::prelude::*;
use wgpu::util::DeviceExt;

use super::DEPTH_FORMAT;
use super::global_illumination::{
    Tracer, WorldTriangles, ray_directions, to_linear, world_fingerprint,
};

/// The most windows a level lights, limited by the cells' eight-bit entries.
/// Matches the array in `windows.wgsl`.
const MAX_WINDOWS: usize = 255;
/// How far light falls below the horizon, so that it lands in the room.
const DOWNWARD_DEGREES: f32 = 40.0;
/// The distance at which a window's light has faded out.
pub(super) const RANGE: f32 = 2400.0;
/// Light on a surface facing a clear window of full brightness.
const CAST: f32 = 10.0;
/// How much light windows may add to a room, compared with the light it has,
/// before they hold back.
const ADDED_LIGHT: f32 = 0.15;
/// The least part of its light a window keeps.
const LEAST_SHARE: f32 = 0.2;
/// The light of a room in which beams show in full. They lie over the picture,
/// so in a darker room they would hide more of it.
const BEAM_ROOM_LIGHT: f32 = 0.4;
/// Light the air scatters per unit of distance. Matches `window_beams.wgsl`.
const BEAM_DENSITY: f32 = 0.000036;
/// How bright beams together may be, compared with the light of the surfaces
/// behind them, before they hold back.
const VEIL: f32 = 0.007;
/// The part of a light ray's card that must lie in window beams for them to
/// stand in for it. Below half, HP2 has rays that beams only graze, which
/// would vanish without a visible replacement.
const RAY_COVER: f32 = 0.45;
/// The part of such a card in one window's beam that breaks it into shafts.
const SHAFT_COVER: f32 = 0.1;
/// Texels along each side of a window's picture.
const PICTURE_SIZE: usize = 256;
/// Texels along each side of a window's map of what stands in the way.
const DEPTH_SIZE: usize = 64;
/// How far behind the first surface still counts as lit. Matches
/// `WINDOW_DEPTH_BIAS` in `windows.wgsl`.
const DEPTH_BIAS: f32 = 10.0;
/// The brightness of the glass itself. Matches `WINDOW_GLOW` in `windows.wgsl`.
const GLOW: f32 = 5.0;
/// How many windows' light actors block at once.
pub(super) const SHADOW_SLOTS: usize = 16;
/// Texels along each side of a window's map of the actors in its light.
const SHADOW_SIZE: u32 = 512;
/// The part of that map beyond each edge of the window, for its soft border.
/// Matches `WINDOW_SHADOW_MARGIN` in `windows.wgsl`.
const SHADOW_MARGIN: f32 = 0.1;
const MIN_CELL: f32 = 96.0;
const MAX_CELLS: usize = 1 << 20;
const WINDOWS_PER_CELL: usize = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuWindow {
    /// The window's texture coordinates at a point, projected back along the
    /// light, are `u · (point, 1)` and `v · (point, 1)`.
    u: [f32; 4],
    v: [f32; 4],
    /// The distance from the glass along the light is `depth · (point, 1)`.
    depth: [f32; 4],
    /// The least and greatest texture coordinates of the window.
    bounds: [f32; 4],
    /// The linear light of the glass; `w` is the picture's layer.
    color: [f32; 4],
    /// The way the light travels; `w` is one plus the window's layer of the
    /// actor shadow maps, or zero without one.
    direction: [f32; 4],
    /// The linear light cast into the room; `w` is how much of it beams show.
    cast: [f32; 4],
    /// The box in the window's actor shadow map, as its texture coordinates
    /// and depth, that holds the actors. Nothing before or beside it is shaded.
    blockers: [[f32; 4]; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuWindows {
    /// The grid's corner; `w` is the size of a cell.
    origin: [f32; 4],
    /// Cells along each axis; `w` is zero without windows.
    size: [f32; 4],
    windows: [GpuWindow; MAX_WINDOWS],
}

/// One window: neighbouring surfaces that continue the same texture.
#[derive(Clone, Debug)]
struct Window {
    texture: usize,
    normal: Vec3,
    direction: Vec3,
    u: Vec4,
    v: Vec4,
    depth: Vec4,
    minimum: Vec2,
    maximum: Vec2,
    /// The triangles of its glass. They may leave parts of the bounds open,
    /// as where a door splits a row of windows.
    glass: Vec<[Vec3; 3]>,
    /// The light of the glass itself.
    color: Vec3,
    /// The light cast into the room.
    cast: Vec3,
    /// How much of that light shows in the air.
    haze: f32,
    /// Whether its beam breaks up into shafts, as one that stands in for a
    /// light ray does.
    shafts: bool,
    area: f32,
}

impl Window {
    /// Whether there is glass at `position`, from zero to one across the
    /// window's bounds.
    fn has_glass(&self, position: Vec2) -> bool {
        let point = self.minimum + (self.maximum - self.minimum) * position;
        self.glass.iter().any(|triangle| {
            let [a, b, c] = triangle.map(|corner| self.coordinates(corner).0);
            let sides = [
                (b - a).perp_dot(point - a),
                (c - b).perp_dot(point - b),
                (a - c).perp_dot(point - c),
            ];
            // Joints between triangles stay closed.
            let slack = (b - a).perp_dot(c - a).abs() * 0.001;
            sides.iter().all(|&side| side >= -slack) || sides.iter().all(|&side| side <= slack)
        })
    }

    fn coordinates(&self, point: Vec3) -> (Vec2, f32) {
        let point = point.extend(1.0);
        (
            Vec2::new(self.u.dot(point), self.v.dot(point)),
            self.depth.dot(point),
        )
    }

    /// Maps a point to clip space across the window, with the distance along
    /// the light as its depth.
    fn shadow_projection(&self) -> Mat4 {
        let scale = 2.0 * (1.0 - 2.0 * SHADOW_MARGIN) / (self.maximum - self.minimum);
        let middle = (self.minimum + self.maximum) * 0.5;
        Mat4::from_cols(
            (self.u - middle.x * Vec4::W) * scale.x,
            // The first row of a texture is the top of the view.
            (self.v - middle.y * Vec4::W) * -scale.y,
            self.depth / RANGE,
            Vec4::W,
        )
        .transpose()
    }

    /// The point of the glass at `position`, from zero to one across its
    /// bounds.
    fn glass_point(&self, position: Vec2) -> Vec3 {
        let uv = self.minimum + (self.maximum - self.minimum) * position;
        // The two texture gradients in the plane, and the plane itself, meet
        // at one point.
        let rows =
            glam::Mat3::from_cols(self.u.truncate(), self.v.truncate(), self.depth.truncate())
                .transpose();
        rows.inverse() * Vec3::new(uv.x - self.u.w, uv.y - self.v.w, -self.depth.w)
    }
}

/// A window texture's light: colour multiplied by transmission, linear, with
/// the transmission in `w`, and its halved copies.
struct Picture {
    /// How colourful the glass is, from zero to one.
    saturation: f32,
    levels: Vec<Vec<Vec4>>,
}

/// The box a window's light fills, slanted along the light.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct BeamBox {
    /// A corner of the window; `w` is how far its light reaches.
    pub(super) corner: [f32; 4],
    /// Along one edge of the window; `w` is the window's index.
    pub(super) across: [f32; 4],
    /// Along the other edge, such that the box is right-handed; `w` is
    /// one for a beam that breaks up into shafts.
    pub(super) along: [f32; 4],
    /// The way the light travels.
    pub(super) direction: [f32; 4],
}

/// The CPU side, also read by the light probes.
struct Windows {
    windows: Vec<Window>,
    /// Each window's layer of `pictures`.
    layers: Vec<usize>,
    pictures: Vec<Picture>,
    /// [`DEPTH_SIZE`] squared distances per window.
    depths: Vec<f32>,
    origin: Vec3,
    cell: f32,
    size: [usize; 3],
    /// Up to four windows per cell, counted from one.
    cells: Vec<[u8; WINDOWS_PER_CELL]>,
}

impl Windows {
    fn new(scene: &RenderScene) -> Option<Self> {
        let mut windows = find_windows(scene);
        if windows.is_empty() {
            return None;
        }
        let mut pictures = Vec::new();
        let mut by_texture = HashMap::new();
        let layers: Vec<usize> = windows
            .iter()
            .map(|window| {
                *by_texture.entry(window.texture).or_insert_with(|| {
                    pictures.push(Picture::new(
                        &scene.textures[window.texture],
                        scene.transmission_masks.get(&window.texture),
                    ));
                    pictures.len() - 1
                })
            })
            .collect();
        // Clear glass casts the authored light's colour. Painted glass casts
        // its own, which that light already matches.
        for (window, &layer) in windows.iter_mut().zip(&layers) {
            let picture: &Picture = &pictures[layer];
            let painted = ((picture.saturation - 0.45) / 0.3).clamp(0.0, 1.0);
            window.cast = window
                .color
                .lerp(Vec3::splat(window.color.max_element()), painted)
                * picture.strength();
        }
        let world = WorldTriangles::new(scene);
        let (minimum, maximum) = world.corners.iter().flatten().fold(
            (Vec3::INFINITY, Vec3::NEG_INFINITY),
            |(minimum, maximum), corner| (minimum.min(*corner), maximum.max(*corner)),
        );
        let tracer = Tracer::new(world.corners.clone());
        let depths = (0..windows.len() * DEPTH_SIZE * DEPTH_SIZE)
            .into_par_iter()
            .map(|index| {
                let window = &windows[index / (DEPTH_SIZE * DEPTH_SIZE)];
                let texel = index % (DEPTH_SIZE * DEPTH_SIZE);
                let position = Vec2::new(
                    (texel % DEPTH_SIZE) as f32 + 0.5,
                    (texel / DEPTH_SIZE) as f32 + 0.5,
                ) / DEPTH_SIZE as f32;
                if !window.has_glass(position) {
                    return 0.0;
                }
                let origin = window.glass_point(position) + window.direction;
                tracer
                    .trace(origin, window.direction, RANGE)
                    .map_or(RANGE, |hit| hit.distance + 1.0)
            })
            .collect::<Vec<_>>();
        let mut cell = MIN_CELL;
        let size = loop {
            let size = ((maximum - minimum) / cell + 1.0).ceil().as_uvec3();
            let size = size.to_array().map(|size| size.max(1) as usize);
            if size.iter().product::<usize>() <= MAX_CELLS {
                break size;
            }
            cell *= 1.1;
        };
        let mut result = Self {
            windows,
            layers,
            pictures,
            depths,
            origin: minimum - 0.5 * cell,
            cell,
            size,
            cells: Vec::new(),
        };
        result.cells = result.reached_cells();
        let shares = result.shares(scene, &world, &tracer);
        for (window, (share, haze)) in result.windows.iter_mut().zip(shares) {
            window.cast *= share;
            window.haze = haze;
        }
        result.mark_shafts(scene);
        let veils = result.veils(scene, &world, &tracer);
        for (window, share) in result.windows.iter_mut().zip(veils) {
            window.haze *= share;
        }
        Some(result)
    }

    /// How much of its light each window keeps and shows in the air, so that windows add to the
    /// light of a room instead of replacing it. From points in its light, each
    /// window looks around and compares what all windows add to the surfaces
    /// it sees with the light the level already has there.
    fn shares(
        &self,
        scene: &RenderScene,
        world: &WorldTriangles,
        tracer: &Tracer,
    ) -> Vec<(f32, f32)> {
        const POINTS: usize = 8;
        let directions = ray_directions();
        self.windows
            .par_iter()
            .zip(self.depths.par_chunks_exact(DEPTH_SIZE * DEPTH_SIZE))
            .map(|(window, depths)| {
                let (mut added, mut authored) = (0.0, 0.0);
                for point in 0..POINTS {
                    let across = (point as f32 + 0.5) / POINTS as f32;
                    let position = Vec2::new(across, (across * 3.0).fract());
                    let texel = (position * DEPTH_SIZE as f32).as_uvec2();
                    let depth = depths[texel.y as usize * DEPTH_SIZE + texel.x as usize];
                    let along = (across * 5.0).fract() * 0.8 + 0.1;
                    let origin = window.glass_point(position) + window.direction * depth * along;
                    for &direction in &directions {
                        let Some(hit) = tracer.trace(origin, direction, RANGE) else {
                            continue;
                        };
                        let Some((normal, light)) = world.lit_surface(scene, &hit, direction)
                        else {
                            continue;
                        };
                        let place = origin + direction * hit.distance;
                        added += brightness(self.light_at(place, normal));
                        authored += brightness(to_linear(light * 2.0));
                    }
                }
                (
                    share(added, authored),
                    haze(authored / (POINTS * directions.len()) as f32),
                )
            })
            .collect()
    }

    /// How much of its light in the air each window keeps where many beams
    /// meet. From points in its beam, each window looks around and compares
    /// the light all beams lay over the surfaces it sees with the light the
    /// level has there.
    fn veils(&self, scene: &RenderScene, world: &WorldTriangles, tracer: &Tracer) -> Vec<f32> {
        const POINTS: usize = 6;
        let directions = ray_directions();
        self.windows
            .par_iter()
            .zip(self.depths.par_chunks_exact(DEPTH_SIZE * DEPTH_SIZE))
            .map(|(window, depths)| {
                let (mut veil, mut authored) = (0.0, 0.0);
                for point in 0..POINTS {
                    let across = (point as f32 + 0.5) / POINTS as f32;
                    let position = Vec2::new(across, (across * 3.0).fract());
                    let texel = (position * DEPTH_SIZE as f32).as_uvec2();
                    let depth = depths[texel.y as usize * DEPTH_SIZE + texel.x as usize];
                    let along = (across * 5.0).fract() * 0.8 + 0.1;
                    let origin = window.glass_point(position) + window.direction * depth * along;
                    for &direction in directions.iter().step_by(3) {
                        let Some(hit) = tracer.trace(origin, direction, RANGE) else {
                            continue;
                        };
                        let Some((_, light)) = world.lit_surface(scene, &hit, direction) else {
                            continue;
                        };
                        veil += self.light_in_air(origin, direction * hit.distance);
                        authored += brightness(to_linear(light * 2.0));
                    }
                }
                veil_share(veil, authored)
            })
            .collect()
    }

    /// The brightness that all beams add along `path` from `start`, coarsely.
    /// Follows `fragment_beam` in `window_beams.wgsl`.
    fn light_in_air(&self, start: Vec3, path: Vec3) -> f32 {
        const STEPS: usize = 6;
        let step = path.length() / STEPS as f32;
        (0..STEPS)
            .map(|index| start + path * ((index as f32 + 0.5) / STEPS as f32))
            .flat_map(|point| {
                self.windows.iter().enumerate().map(move |(index, window)| {
                    let (uv, depth) = window.coordinates(point);
                    if depth <= 0.0
                        || uv.cmplt(window.minimum).any()
                        || uv.cmpgt(window.maximum).any()
                    {
                        return 0.0;
                    }
                    let position = (uv - window.minimum) / (window.maximum - window.minimum);
                    let texel =
                        (position * DEPTH_SIZE as f32).min(Vec2::splat(DEPTH_SIZE as f32 - 1.0));
                    let blocked = self.depths[index * DEPTH_SIZE * DEPTH_SIZE
                        + texel.y as usize * DEPTH_SIZE
                        + texel.x as usize];
                    if depth > blocked {
                        return 0.0;
                    }
                    let picture = &self.pictures[self.layers[index]];
                    let light = window.cast * picture.coarse(uv).truncate();
                    brightness(light) * window.haze * (1.0 - depth / RANGE)
                })
            })
            .sum::<f32>()
            * step
            * BEAM_DENSITY
    }

    fn beams(&self) -> Vec<BeamBox> {
        self.windows
            .iter()
            .zip(self.depths.chunks_exact(DEPTH_SIZE * DEPTH_SIZE))
            .enumerate()
            .filter(|(_, (window, _))| window.cast.max_element() > 0.0)
            .map(|(index, (window, depths))| {
                let corner = window.glass_point(Vec2::ZERO);
                let mut across = window.glass_point(Vec2::X) - corner;
                let mut along = window.glass_point(Vec2::Y) - corner;
                if across.cross(along).dot(window.direction) < 0.0 {
                    std::mem::swap(&mut across, &mut along);
                }
                let reach = depths.iter().copied().fold(0.0, f32::max);
                BeamBox {
                    corner: corner.extend(reach).to_array(),
                    across: across.extend(index as f32).to_array(),
                    along: along.extend(f32::from(window.shafts)).to_array(),
                    direction: window.direction.extend(0.0).to_array(),
                }
            })
            .collect()
    }

    /// Breaks up the beams that stand in for the scene's light rays.
    fn mark_shafts(&mut self, scene: &RenderScene) {
        for &ray in &scene.light_rays {
            let card = card_points(scene, ray);
            for index in 0..self.windows.len() {
                let lit = card.iter().filter(|&&point| self.beam_of(index, point));
                if lit.count() as f32 >= card.len().max(1) as f32 * SHAFT_COVER {
                    self.windows[index].shafts = true;
                }
            }
        }
    }

    /// The part of a light ray's card that lies in the windows' beams.
    fn ray_cover(&self, card: &[Vec3]) -> f32 {
        let lit = card.iter().filter(|&&point| self.beam_reaches(point));
        lit.count() as f32 / card.len().max(1) as f32
    }

    /// Whether any window's beam passes through `point`.
    fn beam_reaches(&self, point: Vec3) -> bool {
        (0..self.windows.len()).any(|index| self.beam_of(index, point))
    }

    /// Whether the beam of window `index` passes through `point`.
    fn beam_of(&self, index: usize, point: Vec3) -> bool {
        let window = &self.windows[index];
        let (uv, depth) = window.coordinates(point);
        let position = (uv - window.minimum) / (window.maximum - window.minimum);
        if window.cast.max_element() <= 0.0
            || position.min_element() < 0.0
            || position.max_element() > 1.0
        {
            return false;
        }
        let texel = (position * DEPTH_SIZE as f32).min(Vec2::splat(DEPTH_SIZE as f32 - 1.0));
        let reach = self.depths
            [index * DEPTH_SIZE * DEPTH_SIZE + texel.y as usize * DEPTH_SIZE + texel.x as usize];
        (0.0..=reach + DEPTH_BIAS).contains(&depth)
    }

    fn cell_at(&self, point: Vec3) -> Option<usize> {
        let cell = ((point - self.origin) / self.cell).floor();
        let [x, y, z] = cell.to_array();
        let [width, height, depth] = self.size;
        (cell.min_element() >= 0.0
            && (x as usize) < width
            && (y as usize) < height
            && (z as usize) < depth)
            .then(|| (z as usize * height + y as usize) * width + x as usize)
    }

    /// Follows each window's light through the grid. Where more windows meet
    /// than a cell holds, those that fill most of it stay.
    fn reached_cells(&self) -> Vec<[u8; WINDOWS_PER_CELL]> {
        const SAMPLES: usize = 28;
        let reached = self
            .windows
            .par_iter()
            .enumerate()
            .map(|(index, window)| {
                let mut reached = HashMap::<usize, f32>::new();
                let depths = &self.depths[index * DEPTH_SIZE * DEPTH_SIZE..];
                for sample in 0..SAMPLES * SAMPLES {
                    // A little past the edges, where the soft border falls.
                    let position =
                        (Vec2::new((sample % SAMPLES) as f32, (sample / SAMPLES) as f32)
                            / (SAMPLES - 1) as f32)
                            * 1.2
                            - 0.1;
                    let texel = (position * DEPTH_SIZE as f32)
                        .clamp(Vec2::ZERO, Vec2::splat(DEPTH_SIZE as f32 - 1.0));
                    let depth =
                        depths[texel.y as usize * DEPTH_SIZE + texel.x as usize] + DEPTH_BIAS;
                    let glass = window.glass_point(position);
                    let step = self.cell * 0.25;
                    for distance in 0..=(depth / step).ceil() as usize {
                        let distance = (distance as f32 * step).min(depth);
                        let point = glass + window.direction * distance;
                        // The glass itself matters most to its own cell.
                        let weight = if distance < step { 100.0 } else { 1.0 };
                        for offset in [
                            Vec3::ZERO,
                            Vec3::X,
                            Vec3::NEG_X,
                            Vec3::Y,
                            Vec3::NEG_Y,
                            Vec3::Z,
                            Vec3::NEG_Z,
                        ] {
                            if let Some(cell) = self.cell_at(point + offset * 10.0) {
                                *reached.entry(cell).or_default() += weight;
                            }
                        }
                    }
                }
                reached
            })
            .collect::<Vec<_>>();
        let mut ranked = HashMap::<usize, Vec<(f32, usize)>>::new();
        for (index, reached) in reached.into_iter().enumerate() {
            for (cell, weight) in reached {
                ranked.entry(cell).or_default().push((weight, index));
            }
        }
        let mut cells = vec![[0; WINDOWS_PER_CELL]; self.size.iter().product()];
        for (cell, mut windows) in ranked {
            windows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            for (slot, (_, index)) in cells[cell].iter_mut().zip(windows) {
                *slot = index as u8 + 1;
            }
        }
        cells
    }

    /// The windows' light on a surface at `point` facing `normal`, coarsely.
    /// Matches `window_light` in `window_light.wgsl`.
    fn light_at(&self, point: Vec3, normal: Vec3) -> Vec3 {
        let Some(cell) = self.cell_at(point) else {
            return Vec3::ZERO;
        };
        let mut light = Vec3::ZERO;
        for index in self.cells[cell].iter().take_while(|&&index| index != 0) {
            let index = usize::from(index - 1);
            let window = &self.windows[index];
            let (uv, depth) = window.coordinates(point);
            let position = (uv - window.minimum) / (window.maximum - window.minimum);
            if position.min_element() < 0.0 || position.max_element() > 1.0 {
                continue;
            }
            let picture = &self.pictures[self.layers[index]];
            if depth.abs() < 1.5 && normal.dot(window.normal) > 0.95 {
                // The probes see the glass by the light it gives.
                light += window.color * picture.average().truncate() * GLOW;
                continue;
            }
            let facing = -normal.dot(window.direction);
            let texel = (position * DEPTH_SIZE as f32).min(Vec2::splat(DEPTH_SIZE as f32 - 1.0));
            let blocked = self.depths[index * DEPTH_SIZE * DEPTH_SIZE
                + texel.y as usize * DEPTH_SIZE
                + texel.x as usize];
            if facing <= 0.0 || depth <= 1.0 || depth > blocked + DEPTH_BIAS {
                continue;
            }
            light += window.cast * picture.coarse(uv).truncate() * facing * falloff(depth);
        }
        light
    }
}

/// How much light is left `distance` from the glass. Matches `window_light.wgsl`.
fn falloff(distance: f32) -> f32 {
    1.0 - (distance / RANGE).min(1.0).powi(4)
}

/// The part of the windows' light that stays where they add `added` to the
/// `authored` light of a room.
fn share(added: f32, authored: f32) -> f32 {
    let allowed = authored * ADDED_LIGHT;
    if added <= allowed {
        1.0
    } else {
        (allowed / added).powf(0.6).max(LEAST_SHARE)
    }
}

/// The part of a window's light that shows in the air of a room with
/// `authored` light.
fn haze(authored: f32) -> f32 {
    (authored / BEAM_ROOM_LIGHT)
        .powf(0.75)
        .clamp(LEAST_SHARE, 1.0)
}

/// The part of a beam that stays where beams lay `veil` over surfaces with
/// `authored` light.
fn veil_share(veil: f32, authored: f32) -> f32 {
    (authored * VEIL / veil.max(1.0e-6))
        .powf(1.5)
        .clamp(LEAST_SHARE, 1.0)
}

fn brightness(color: Vec3) -> f32 {
    color.element_sum() / 3.0
}

/// The way light falls from a window facing `normal`.
fn light_direction(normal: Vec3) -> Vec3 {
    let level = Vec3::new(normal.x, 0.0, normal.z);
    if level.length() < 0.3 {
        return normal;
    }
    let (down, along) = DOWNWARD_DEGREES.to_radians().sin_cos();
    level.normalize() * along + Vec3::NEG_Y * down
}

fn find_windows(scene: &RenderScene) -> Vec<Window> {
    let mesh = &scene.mesh;
    // Only a level whose windows have authored masks casts window light.
    if scene.transmission_masks.is_empty() {
        return Vec::new();
    }
    // An empty mask marks a texture without glass, or one seen from outside.
    let dark = |texture: Option<usize>| {
        texture
            .and_then(|texture| scene.transmission_masks.get(&texture))
            .is_some_and(|mask| {
                !mask.values.is_empty() && mask.values.iter().all(|&value| value == 0)
            })
    };
    let mut surfaces = HashMap::<usize, Vec<[usize; 3]>>::new();
    for (indices, &surface) in mesh
        .indices
        .chunks_exact(3)
        .zip(&mesh.triangle_surfaces)
        .take(mesh.triangle_nodes.len())
    {
        if scene
            .surface_materials
            .get(surface)
            .is_some_and(|material| {
                material.volumetric_source
                    && material.mode != SurfaceMode::Backdrop
                    && !dark(material.texture)
            })
        {
            surfaces
                .entry(surface)
                .or_default()
                .push([0, 1, 2].map(|corner| indices[corner] as usize));
        }
    }
    let mut surfaces = surfaces.into_iter().collect::<Vec<_>>();
    surfaces.sort_by_key(|(surface, _)| *surface);
    let mut windows = Vec::<Window>::new();
    for (surface, triangles) in surfaces {
        let Some(window) = surface_window(scene, surface, &triangles) else {
            continue;
        };
        // The BSP splits windows; the pieces continue one picture.
        let neighbour = windows.iter_mut().find(|other| {
            other.texture == window.texture
                && other.normal.dot(window.normal) > 0.999
                && (other.u - window.u).truncate().length() < 1.0e-4
                && (other.v - window.v).truncate().length() < 1.0e-4
                && (other.u.w - window.u.w).abs() < 0.02
                && (other.v.w - window.v.w).abs() < 0.02
                && (other.depth - window.depth).w.abs() < 1.0
                && other.minimum.cmple(window.maximum + 0.02).all()
                && window.minimum.cmple(other.maximum + 0.02).all()
        });
        match neighbour {
            Some(other) => {
                let area = other.area + window.area;
                other.color = (other.color * other.area + window.color * window.area) / area;
                other.area = area;
                other.minimum = other.minimum.min(window.minimum);
                other.maximum = other.maximum.max(window.maximum);
                other.glass.extend(window.glass);
            }
            None => windows.push(window),
        }
    }
    for window in &mut windows {
        window.color = window_color(window.color);
    }
    windows.sort_by(|a, b| b.area.total_cmp(&a.area));
    windows.truncate(MAX_WINDOWS);
    windows
}

/// The window one surface forms. Its colour is still the light map's.
fn surface_window(scene: &RenderScene, surface: usize, triangles: &[[usize; 3]]) -> Option<Window> {
    let mesh = &scene.mesh;
    let texture = scene.surface_materials[surface].texture?;
    let image = scene.textures.get(texture)?;
    let texels = Vec2::new(image.logical_width as f32, image.logical_height as f32);
    let corners = |triangle: &[usize; 3]| {
        triangle.map(|vertex| {
            (
                unreal_to_render(mesh.positions[vertex]),
                mesh.texture_coordinates[vertex] / texels,
            )
        })
    };
    let area = |triangle: &[usize; 3]| {
        let [a, b, c] = corners(triangle).map(|(position, _)| position);
        (b - a).cross(c - a).length() * 0.5
    };
    let largest = triangles
        .iter()
        .max_by(|a, b| area(a).total_cmp(&area(b)))?;
    let normal = unreal_to_render(*mesh.normals.get(largest[0])?).normalize_or_zero();
    let [(a, a_uv), (b, b_uv), (c, c_uv)] = corners(largest);
    let across = (b - a).cross(c - a);
    if normal == Vec3::ZERO || across.length() < 1.0 {
        return None;
    }
    let direction = light_direction(normal);
    let slope = normal.dot(direction);
    // The texture gradients in the plane, tilted to stay constant along the
    // light.
    let row = |first: f32, second: f32, start: f32| {
        let gradient = (first * (c - a).cross(across) + second * across.cross(b - a))
            / across.length_squared();
        let row = gradient - normal * (gradient.dot(direction) / slope);
        row.extend(start - row.dot(a))
    };
    let u = row(b_uv.x - a_uv.x, c_uv.x - a_uv.x, a_uv.x);
    let v = row(b_uv.y - a_uv.y, c_uv.y - a_uv.y, a_uv.y);
    let depth = normal / slope;
    let coordinates = || triangles.iter().flat_map(corners).map(|(_, uv)| uv);
    let minimum = coordinates().fold(Vec2::INFINITY, Vec2::min);
    let maximum = coordinates().fold(Vec2::NEG_INFINITY, Vec2::max);
    if (maximum - minimum).min_element() < 0.01 {
        return None;
    }
    let lightmap = mesh.vertex_lightmaps[largest[0]].and_then(|index| scene.lightmaps.get(index));
    let color = lightmap.map_or(Vec3::ZERO, |image| {
        let total = image.rgba.chunks_exact(4).fold(Vec3::ZERO, |total, texel| {
            total + Vec3::new(texel[0].into(), texel[1].into(), texel[2].into())
        });
        total / (255.0 * (image.rgba.len() / 4).max(1) as f32)
    });
    Some(Window {
        texture,
        normal,
        direction,
        u,
        v,
        depth: depth.extend(-depth.dot(a)),
        minimum,
        maximum,
        glass: triangles
            .iter()
            .map(|triangle| triangle.map(|vertex| unreal_to_render(mesh.positions[vertex])))
            .collect(),
        color,
        cast: Vec3::ZERO,
        haze: 1.0,
        shafts: false,
        area: triangles.iter().map(area).sum(),
    })
}

/// The light a window gives, from the average of its light map. The level
/// designers lit each window with the colour it should shine in, such as blue
/// moonlight.
fn window_color(lightmap: Vec3) -> Vec3 {
    let brightest = lightmap.max_element();
    if brightest <= 0.0 {
        return Vec3::ZERO;
    }
    to_linear(lightmap / brightest) * (brightest * 2.0).clamp(0.5, 1.0)
}

impl Picture {
    fn new(image: &TextureImage, mask: Option<&TransmissionMask>) -> Self {
        let transmission = Transmission::new(image, mask);
        let mut texels = (0..PICTURE_SIZE * PICTURE_SIZE)
            .map(|index| {
                let position = Vec2::new(
                    (index % PICTURE_SIZE) as f32 + 0.5,
                    (index / PICTURE_SIZE) as f32 + 0.5,
                ) / PICTURE_SIZE as f32;
                let x = (position.x * image.width as f32) as usize;
                let y = (position.y * image.height as f32) as usize;
                let start = (y * image.width as usize + x) * 4;
                let color = image
                    .rgba
                    .get(start..start + 3)
                    .map_or(Vec3::ZERO, |texel| {
                        Vec3::new(texel[0].into(), texel[1].into(), texel[2].into()) / 255.0
                    });
                let through = transmission.at(position);
                // Deep blue and red paint is dark; even it out against yellow
                // and white, which would drown it.
                let color = to_linear(color);
                let depth = color.max_element().max(0.01).sqrt();
                (color / depth * through).extend(through)
            })
            .collect::<Vec<_>>();
        // Painted glass is dark. Light through it is as bright as through
        // any other window and keeps the colours' proportions.
        let colorful = texels
            .iter()
            .map(|texel| texel.truncate().max_element() - texel.truncate().min_element());
        let bright = texels.iter().map(|texel| texel.truncate().max_element());
        let saturation = colorful.sum::<f32>() / bright.sum::<f32>().max(1.0e-3);
        let total = texels.iter().sum::<Vec4>();
        let average = total.truncate() / total.w.max(1.0e-3);
        let scale = 0.6 / average.max_element().max(0.02);
        for texel in &mut texels {
            // Colours mix towards grey as the picture blurs, so they start
            // out deeper than the paint.
            let color = texel.truncate();
            let grey = Vec3::splat(color.element_sum() / 3.0);
            *texel = ((grey + (color - grey) * (1.0 + 0.5 * saturation)) * scale)
                .clamp(Vec3::ZERO, Vec3::ONE)
                .extend(texel.w);
        }
        let mut levels = vec![texels];
        let mut size = PICTURE_SIZE;
        while size > 1 {
            let finer = &levels[levels.len() - 1];
            let half = size / 2;
            let coarser = (0..half * half)
                .map(|index| {
                    let start = index / half * 2 * size + index % half * 2;
                    (finer[start]
                        + finer[start + 1]
                        + finer[start + size]
                        + finer[start + size + 1])
                        * 0.25
                })
                .collect();
            levels.push(coarser);
            size = half;
        }
        Self { saturation, levels }
    }

    fn average(&self) -> Vec4 {
        self.levels[self.levels.len() - 1][0]
    }

    /// The strength of the light this picture casts. Leading would leave
    /// little of it, so windows make up for part of what they block.
    fn strength(&self) -> f32 {
        CAST / self.average().w.max(0.3).sqrt()
    }

    /// The light around `uv`, from a copy eight texels across.
    fn coarse(&self, uv: Vec2) -> Vec4 {
        const LEVEL: usize = PICTURE_SIZE.ilog2() as usize - 3;
        let texel = (uv - uv.floor()) * 8.0;
        self.levels[LEVEL][(texel.y as usize).min(7) * 8 + (texel.x as usize).min(7)]
    }

    /// Every level as sRGB colour with linear transmission.
    fn encoded(&self) -> impl Iterator<Item = u8> + '_ {
        self.levels.iter().flatten().flat_map(|texel| {
            let color = texel.truncate().to_array().map(to_display);
            let byte = |value: f32| (value * 255.0).round() as u8;
            [
                byte(color[0]),
                byte(color[1]),
                byte(color[2]),
                byte(texel.w),
            ]
        })
    }
}

/// How much light each point of a window texture lets through.
struct Transmission {
    size: [usize; 2],
    values: Vec<u8>,
}

impl Transmission {
    fn new(image: &TextureImage, mask: Option<&TransmissionMask>) -> Self {
        match mask.filter(|mask| {
            !mask.values.is_empty() && mask.values.len() == (mask.width * mask.height) as usize
        }) {
            Some(mask) => Self {
                size: [mask.width as usize, mask.height as usize],
                values: mask.values.clone(),
            },
            None => {
                let values = guess_glass(image);
                let size = values.len().isqrt();
                Self {
                    size: [size, size],
                    values,
                }
            }
        }
    }

    fn at(&self, position: Vec2) -> f32 {
        let [width, height] = self.size;
        let x = ((position.x * width as f32) as usize).min(width - 1);
        let y = ((position.y * height as f32) as usize).min(height - 1);
        f32::from(self.values[y * width + x]) / 255.0
    }
}

/// Side length of a guessed mask.
const GUESS_SIZE: u32 = 128;

/// Guesses the glass of a window texture without a mask: neither the bright
/// wall that reaches the border nor dark frame.
fn guess_glass(image: &TextureImage) -> Vec<u8> {
    if image.width == 0 || image.height == 0 {
        return vec![255; (GUESS_SIZE * GUESS_SIZE) as usize];
    }
    let luminance = (0..GUESS_SIZE)
        .flat_map(|y| {
            (0..GUESS_SIZE).map(move |x| {
                let source_x = x * image.width / GUESS_SIZE;
                let source_y = y * image.height / GUESS_SIZE;
                let offset = ((source_y * image.width + source_x) * 4) as usize;
                let red = u32::from(image.rgba[offset]);
                let green = u32::from(image.rgba[offset + 1]);
                let blue = u32::from(image.rgba[offset + 2]);
                ((red * 54 + green * 183 + blue * 19) >> 8) as u8
            })
        })
        .collect::<Vec<_>>();
    let size = GUESS_SIZE as usize;
    let mut wall = vec![false; luminance.len()];
    let mut queue = std::collections::VecDeque::new();
    for index in 0..luminance.len() {
        let x = index % size;
        let y = index / size;
        if (x == 0 || y == 0 || x + 1 == size || y + 1 == size) && luminance[index] >= 96 {
            wall[index] = true;
            queue.push_back(index);
        }
    }
    while let Some(index) = queue.pop_front() {
        let x = index % size;
        let y = index / size;
        for neighbor in [
            (x > 0).then(|| index - 1),
            (x + 1 < size).then(|| index + 1),
            (y > 0).then(|| index - size),
            (y + 1 < size).then(|| index + size),
        ]
        .into_iter()
        .flatten()
        {
            if !wall[neighbor] && luminance[neighbor] >= 96 {
                wall[neighbor] = true;
                queue.push_back(neighbor);
            }
        }
    }
    blur_guess(
        luminance
            .into_iter()
            .zip(wall)
            .map(|(luminance, wall)| {
                if wall {
                    0
                } else {
                    luminance
                        .saturating_sub(24)
                        .saturating_mul(8)
                        .min(136_u8.saturating_sub(luminance).saturating_mul(8))
                }
            })
            .collect(),
    )
}

fn blur_guess(mask: Vec<u8>) -> Vec<u8> {
    let size = GUESS_SIZE as usize;
    const RADIUS: isize = 6;
    const WEIGHT_SUM: u32 = 49;
    let mut horizontal = vec![0; mask.len()];
    let mut blurred = vec![0; mask.len()];
    for y in 0..size {
        for x in 0..size {
            let sum = (-RADIUS..=RADIUS).fold(0_u32, |sum, offset| {
                let source_x = (x as isize + offset).clamp(0, size as isize - 1) as usize;
                let weight = (RADIUS + 1 - offset.abs()) as u32;
                sum + u32::from(mask[y * size + source_x]) * weight
            });
            horizontal[y * size + x] = (sum / WEIGHT_SUM) as u8;
        }
    }
    for y in 0..size {
        for x in 0..size {
            let sum = (-RADIUS..=RADIUS).fold(0_u32, |sum, offset| {
                let source_y = (y as isize + offset).clamp(0, size as isize - 1) as usize;
                let weight = (RADIUS + 1 - offset.abs()) as u32;
                sum + u32::from(horizontal[source_y * size + x]) * weight
            });
            blurred[y * size + x] = (sum / WEIGHT_SUM) as u8;
        }
    }
    blurred
}

fn to_display(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

pub(super) struct WindowLight {
    /// `None` when off or in a level without windows; the bindings then hold
    /// placeholders.
    windows: Option<Windows>,
    /// The static world the windows belong to, or `None` when off.
    fingerprint: Option<u64>,
    pub(super) buffer: wgpu::Buffer,
    pub(super) cell_view: wgpu::TextureView,
    pub(super) picture_view: wgpu::TextureView,
    pub(super) depth_view: wgpu::TextureView,
    pub(super) sampler: wgpu::Sampler,
    /// Depth maps of the actors in the light of some windows.
    pub(super) shadow_texture: wgpu::Texture,
    pub(super) shadow_view: wgpu::TextureView,
    pub(super) shadow_sampler: wgpu::Sampler,
    /// The windows that use those maps, in order.
    shadowed: Vec<(usize, [Vec3; 2])>,
    /// The windows for shaders that light the air, at the scene shader's
    /// bindings.
    pub(super) air_layout: wgpu::BindGroupLayout,
    pub(super) air: wgpu::BindGroup,
}

impl WindowLight {
    pub(super) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderScene,
        enabled: bool,
    ) -> Self {
        let windows = enabled.then(|| Windows::new(scene)).flatten();
        let mut gpu = Box::new(GpuWindows::zeroed());
        let mut size = [1; 3];
        let mut cells = vec![[0; WINDOWS_PER_CELL]];
        let mut pictures = vec![0; mip_bytes()];
        let mut depths = vec![0.0; DEPTH_SIZE * DEPTH_SIZE];
        if let Some(windows) = &windows {
            size = windows.size.map(|size| size as u32);
            gpu.origin = windows.origin.extend(windows.cell).to_array();
            gpu.size = [size[0] as f32, size[1] as f32, size[2] as f32, 1.0];
            for ((gpu, window), layer) in gpu
                .windows
                .iter_mut()
                .zip(&windows.windows)
                .zip(&windows.layers)
            {
                *gpu = GpuWindow {
                    u: window.u.to_array(),
                    v: window.v.to_array(),
                    depth: window.depth.to_array(),
                    bounds: [
                        window.minimum.x,
                        window.minimum.y,
                        window.maximum.x,
                        window.maximum.y,
                    ],
                    color: window.color.extend(*layer as f32).to_array(),
                    direction: window.direction.extend(0.0).to_array(),
                    cast: window.cast.extend(window.haze).to_array(),
                    blockers: [[0.0; 4]; 2],
                };
            }
            cells.clone_from(&windows.cells);
            pictures = windows.pictures.iter().flat_map(Picture::encoded).collect();
            depths.clone_from(&windows.depths);
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("OpenHP1 windows"),
            contents: bytemuck::bytes_of(&*gpu),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let texture = |label, size: [u32; 3], levels, dimension, format, data: &[u8]| {
            device.create_texture_with_data(
                queue,
                &wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: size[2],
                    },
                    mip_level_count: levels,
                    sample_count: 1,
                    dimension,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                data,
            )
        };
        let array = wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        };
        let cell_view = texture(
            "OpenHP1 window cells",
            size,
            1,
            wgpu::TextureDimension::D3,
            wgpu::TextureFormat::Rgba8Uint,
            bytemuck::cast_slice(&cells),
        )
        .create_view(&Default::default());
        let picture_size = PICTURE_SIZE as u32;
        let picture_view = texture(
            "OpenHP1 window pictures",
            [
                picture_size,
                picture_size,
                (pictures.len() / mip_bytes()) as u32,
            ],
            picture_size.ilog2() + 1,
            wgpu::TextureDimension::D2,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            &pictures,
        )
        .create_view(&array);
        let depth_size = DEPTH_SIZE as u32;
        let depth_view = texture(
            "OpenHP1 window depths",
            [
                depth_size,
                depth_size,
                (depths.len() / (DEPTH_SIZE * DEPTH_SIZE)) as u32,
            ],
            1,
            wgpu::TextureDimension::D2,
            wgpu::TextureFormat::R32Float,
            bytemuck::cast_slice(&depths),
        )
        .create_view(&array);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("OpenHP1 window picture sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let (layers, side) = if windows.is_some() {
            (SHADOW_SLOTS as u32, SHADOW_SIZE)
        } else {
            (1, 1)
        };
        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("OpenHP1 window shadow maps"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_texture.create_view(&array);
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("OpenHP1 window shadow sampler"),
            compare: Some(wgpu::CompareFunction::LessEqual),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let air_layout = air_layout(device);
        let air = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("OpenHP1 windows in the air"),
            layout: &air_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 16,
                    resource: wgpu::BindingResource::TextureView(&cell_view),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: wgpu::BindingResource::TextureView(&picture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(&depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 19,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 20,
                    resource: wgpu::BindingResource::TextureView(&shadow_view),
                },
                wgpu::BindGroupEntry {
                    binding: 21,
                    resource: wgpu::BindingResource::Sampler(&shadow_sampler),
                },
            ],
        });
        Self {
            windows,
            fingerprint: enabled.then(|| world_fingerprint(scene)),
            buffer,
            cell_view,
            picture_view,
            depth_view,
            sampler,
            shadow_texture,
            shadow_view,
            shadow_sampler,
            shadowed: Vec::new(),
            air_layout,
            air,
        }
    }

    /// Follows a rebuild of the renderer, tracing again only for another
    /// static world.
    pub(super) fn rebuilt(
        mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderScene,
    ) -> Self {
        if self.enabled() && self.fingerprint != Some(world_fingerprint(scene)) {
            return Self::new(device, queue, scene, true);
        }
        self.set_shadows(queue, std::iter::empty());
        self
    }

    /// Gives `windows` the layers of the actor shadow maps in order, with the
    /// clip-space box each one's actors fill, and takes them from all others.
    pub(super) fn set_shadows(
        &mut self,
        queue: &wgpu::Queue,
        windows: impl Iterator<Item = (usize, [Vec3; 2])>,
    ) {
        let windows = windows.collect::<Vec<_>>();
        if windows == self.shadowed {
            return;
        }
        let write = |window: usize, field: usize, data: &[u8]| {
            let offset = offset_of!(GpuWindows, windows) + window * size_of::<GpuWindow>() + field;
            queue.write_buffer(&self.buffer, offset as u64, data);
        };
        let layer = offset_of!(GpuWindow, direction) + 3 * size_of::<f32>();
        for &(window, _) in &self.shadowed {
            write(window, layer, bytemuck::bytes_of(&0.0_f32));
        }
        for (index, &(window, clip)) in windows.iter().enumerate() {
            write(window, layer, bytemuck::bytes_of(&(index as f32 + 1.0)));
            write(
                window,
                offset_of!(GpuWindow, blockers),
                bytemuck::bytes_of(&blocker_box(clip)),
            );
        }
        self.shadowed = windows;
    }

    /// Maps world points to clip space of a window's actor shadow map.
    pub(super) fn shadow_projection(&self, window: usize) -> Mat4 {
        self.windows
            .as_ref()
            .and_then(|windows| windows.windows.get(window))
            .map_or(Mat4::IDENTITY, Window::shadow_projection)
    }

    pub(super) fn enabled(&self) -> bool {
        self.fingerprint.is_some()
    }

    /// Whether the level has windows and they are on.
    pub(super) fn shines(&self) -> bool {
        self.windows.is_some()
    }

    /// Every window's beam, or none when off.
    pub(super) fn beams(&self) -> Vec<BeamBox> {
        self.windows.as_ref().map_or_else(Vec::new, Windows::beams)
    }

    /// The scene's light rays that the windows' beams stand in for.
    pub(super) fn replaced_rays(&self, scene: &RenderScene) -> Vec<usize> {
        let Some(windows) = &self.windows else {
            return Vec::new();
        };
        scene
            .light_rays
            .iter()
            .copied()
            .filter(|&actor| windows.ray_cover(&card_points(scene, actor)) >= RAY_COVER)
            .collect()
    }

    /// The windows' linear light on a surface at `point` facing `normal`.
    pub(super) fn light_at(&self, point: Vec3, normal: Vec3) -> Vec3 {
        self.windows
            .as_ref()
            .map_or(Vec3::ZERO, |windows| windows.light_at(point, normal))
    }

    pub(super) fn memory_bytes(&self) -> usize {
        self.windows.as_ref().map_or(0, |windows| {
            size_of::<GpuWindows>()
                + size_of_val(windows.cells.as_slice())
                + size_of_val(windows.depths.as_slice())
                + windows.pictures.len() * mip_bytes()
                + SHADOW_SLOTS * (SHADOW_SIZE * SHADOW_SIZE) as usize * size_of::<f32>()
        })
    }
}

/// Points spread over the triangles of an actor.
fn card_points(scene: &RenderScene, actor: usize) -> Vec<Vec3> {
    const WEIGHTS: [[f32; 3]; 4] = [
        [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0],
        [0.8, 0.1, 0.1],
        [0.1, 0.8, 0.1],
        [0.1, 0.1, 0.8],
    ];
    scene
        .actor_submissions
        .iter()
        .filter(|submission| submission.actor_index == actor)
        .filter_map(|submission| scene.mesh.indices.get(submission.indices.clone()))
        .flat_map(|indices| indices.chunks_exact(3))
        .flat_map(|triangle| {
            let corners = [0, 1, 2]
                .map(|corner| unreal_to_render(scene.mesh.positions[triangle[corner] as usize]));
            WEIGHTS.map(|[a, b, c]| corners[0] * a + corners[1] * b + corners[2] * c)
        })
        .collect()
}

/// A clip-space box as texture coordinates and depth, with room for filtering.
fn blocker_box([minimum, maximum]: [Vec3; 2]) -> [[f32; 4]; 2] {
    let texel = 1.0 / SHADOW_SIZE as f32;
    [
        [
            minimum.x * 0.5 + 0.5 - texel,
            0.5 - maximum.y * 0.5 - texel,
            minimum.z,
            0.0,
        ],
        [
            maximum.x * 0.5 + 0.5 + texel,
            0.5 - minimum.y * 0.5 + texel,
            maximum.z,
            0.0,
        ],
    ]
}

fn air_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let visibility = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let texture = |binding, sample_type, view_dimension| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("OpenHP1 windows in the air layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 15,
                visibility,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            texture(
                16,
                wgpu::TextureSampleType::Uint,
                wgpu::TextureViewDimension::D3,
            ),
            texture(
                17,
                wgpu::TextureSampleType::Float { filterable: true },
                wgpu::TextureViewDimension::D2Array,
            ),
            texture(
                18,
                wgpu::TextureSampleType::Float { filterable: false },
                wgpu::TextureViewDimension::D2Array,
            ),
            wgpu::BindGroupLayoutEntry {
                binding: 19,
                visibility,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            texture(
                20,
                wgpu::TextureSampleType::Depth,
                wgpu::TextureViewDimension::D2Array,
            ),
            wgpu::BindGroupLayoutEntry {
                binding: 21,
                visibility,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
        ],
    })
}

/// The size of one encoded picture with all its levels.
fn mip_bytes() -> usize {
    (0..=PICTURE_SIZE.ilog2())
        .map(|level| (PICTURE_SIZE >> level).pow(2) * 4)
        .sum()
}

#[cfg(test)]
mod tests {
    use openhp1_scene::{LightmapImage, SurfaceMaterial, TriangleMesh, render_to_unreal};

    use super::*;

    const HEIGHT: f32 = 400.0;

    /// Adds a square from `corner` along `across` and `along`.
    fn add_square(
        mesh: &mut TriangleMesh,
        surface: usize,
        corner: Vec3,
        across: Vec3,
        along: Vec3,
        normal: Vec3,
        texture_start: f32,
    ) {
        let first = mesh.positions.len() as u32;
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            mesh.positions
                .push(render_to_unreal(corner + across * u + along * v));
            mesh.normals.push(render_to_unreal(normal));
            mesh.texture_coordinates
                .push(Vec2::new(texture_start + u, v * 2.0));
            mesh.lightmap_coordinates.push(Vec2::ONE);
            mesh.vertex_lightmaps.push(Some(0));
            mesh.vertex_surfaces.push(surface);
        }
        mesh.indices
            .extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
        mesh.triangle_surfaces.extend([surface; 2]);
        mesh.triangle_nodes.extend([0; 2]);
    }

    /// A floor below a window facing +X. The window's half towards -Z is red
    /// and the other blue, and the BSP cut it between them.
    fn room(blocked: bool) -> RenderScene {
        let mut mesh = TriangleMesh::default();
        let (across, along) = (Vec3::Z * 100.0, Vec3::Y * 200.0);
        for half in 0..2 {
            let corner = Vec3::new(0.0, HEIGHT, 100.0 * (half as f32 - 1.0));
            add_square(&mut mesh, half, corner, across, along, Vec3::X, half as f32);
        }
        let mut floor = |height: f32| {
            let corner = Vec3::new(1.0, height, -900.0);
            let (across, along) = (Vec3::X * 1800.0, Vec3::Z * 1800.0);
            add_square(&mut mesh, 2, corner, across, along, Vec3::Y, 0.0);
        };
        floor(0.0);
        if blocked {
            floor(HEIGHT * 0.5);
        }
        let window = SurfaceMaterial {
            texture: Some(0),
            volumetric_source: true,
            ..Default::default()
        };
        RenderScene {
            lightmaps: vec![LightmapImage {
                width: 1,
                height: 1,
                rgba: vec![128, 128, 128, 255],
            }],
            textures: vec![TextureImage {
                width: 2,
                height: 2,
                logical_width: 2,
                logical_height: 2,
                rgba: [[200, 0, 0, 255], [0, 0, 200, 255]].repeat(2).concat(),
                mips: Vec::new(),
            }],
            surface_materials: vec![window, window, SurfaceMaterial::default()],
            transmission_masks: HashMap::from([(
                0,
                TransmissionMask {
                    width: 1,
                    height: 1,
                    values: vec![255],
                },
            )]),
            mesh,
            realtime_lightmaps: Vec::new(),
            dynamic_lights: Vec::new(),
            light_animation: Default::default(),
            coronas: Vec::new(),
            corona_visibility: Default::default(),
            actor_submissions: Vec::new(),
            warp_portals: Vec::new(),
            sky_zone: None,
            light_rays: Vec::new(),
            vertex_opacities: Vec::new(),
            actor_lighting: Vec::new(),
        }
    }

    /// Where the light from the window's middle meets the floor, at `z`.
    fn landing(z: f32) -> Vec3 {
        let distance = (HEIGHT + 100.0) / DOWNWARD_DEGREES.to_radians().tan();
        Vec3::new(distance, 0.0, z)
    }

    #[test]
    fn a_window_casts_its_picture_onto_the_floor() {
        let windows = Windows::new(&room(false)).unwrap();
        assert_eq!(windows.windows.len(), 1);
        let window = &windows.windows[0];
        let (uv, _) = window.coordinates(landing(0.0));
        assert!(uv.distance(Vec2::new(0.5, 0.5)) < 0.01, "{uv}");
        assert!(
            window
                .glass_point(Vec2::splat(0.5))
                .distance(Vec3::new(0.0, 500.0, 0.0))
                < 0.1
        );

        let red = windows.light_at(landing(-60.0), Vec3::Y);
        let blue = windows.light_at(landing(60.0), Vec3::Y);
        assert!(red.x > 0.5 && red.z < 0.01, "{red}");
        assert!(blue.z > 0.5 && blue.x < 0.01, "{blue}");
        // Beside the light, and on a surface facing away.
        assert_eq!(windows.light_at(landing(300.0), Vec3::Y), Vec3::ZERO);
        assert_eq!(windows.light_at(landing(-60.0), Vec3::X), Vec3::ZERO);
        // The glass itself.
        assert!(windows.light_at(Vec3::new(0.0, 500.0, 50.0), Vec3::X).z > 0.5);
    }

    #[test]
    fn the_world_stops_window_light() {
        let windows = Windows::new(&room(true)).unwrap();
        assert_eq!(windows.light_at(landing(-60.0), Vec3::Y), Vec3::ZERO);
    }

    #[test]
    fn windows_hold_back_in_a_dark_room() {
        let strength = |level: u8| {
            let mut scene = room(false);
            // The window keeps its own light map.
            scene.lightmaps.push(LightmapImage {
                width: 1,
                height: 1,
                rgba: vec![level, level, level, 255],
            });
            let mesh = &mut scene.mesh;
            for (lightmap, &surface) in mesh.vertex_lightmaps.iter_mut().zip(&mesh.vertex_surfaces)
            {
                *lightmap = Some(usize::from(surface == 2));
            }
            let window = &Windows::new(&scene).unwrap().windows[0];
            (window.cast.max_element(), window.haze)
        };
        let (bright, dim, dark) = (strength(255), strength(60), strength(10));
        assert!(
            bright.0 > dim.0 && dim.0 > dark.0,
            "{bright:?} {dim:?} {dark:?}"
        );
        assert!(bright.1 > dim.1 && dim.1 > dark.1);
        assert!(dark.0 >= bright.0 * LEAST_SHARE * 0.99);
        assert_eq!((share(0.1, 1.0), haze(1.0)), (1.0, 1.0));
    }

    #[test]
    fn beams_hold_back_where_they_would_veil_a_room() {
        assert_eq!(veil_share(0.0, 1.0), 1.0);
        assert_eq!(veil_share(VEIL * 0.5, 1.0), 1.0);
        let (some, many) = (veil_share(VEIL * 2.0, 1.0), veil_share(VEIL * 2.5, 1.0));
        assert!(1.0 > some && some > many && many > LEAST_SHARE);
        assert_eq!(veil_share(1.0, 0.0), LEAST_SHARE);

        // Air is lit in front of the window and dark behind it.
        let windows = Windows::new(&room(false)).unwrap();
        let window = &windows.windows[0];
        let start = window.glass_point(Vec2::splat(0.5)) + window.direction * 5.0;
        assert!(windows.light_in_air(start, window.direction * 20.0) > 0.0);
        assert_eq!(
            windows.light_in_air(start - window.direction * 10.0, window.direction * -20.0),
            0.0
        );
        assert!(
            include_str!("../shaders/window_beams.wgsl")
                .contains(&format!("const BEAM_DENSITY = {BEAM_DENSITY};"))
        );
    }

    #[test]
    fn shadow_maps_lie_across_the_window() {
        let windows = Windows::new(&room(false)).unwrap();
        let window = &windows.windows[0];
        let projection = window.shadow_projection();
        for (uv, distance) in [(Vec2::new(0.25, 0.75), 300.0), (Vec2::new(0.9, 0.1), 0.0)] {
            let point = window.glass_point(uv) + window.direction * distance;
            let clip = projection.project_point3(point);
            let place = Vec2::new(clip.x, -clip.y) * 0.5 + 0.5;
            let expected = SHADOW_MARGIN + uv * (1.0 - 2.0 * SHADOW_MARGIN);
            assert!(place.distance(expected) < 1.0e-3, "{place} {expected}");
            assert!((clip.z - distance / RANGE).abs() < 1.0e-4);
        }
        let shader = include_str!("../shaders/windows.wgsl");
        assert!(shader.contains(&format!("const WINDOW_SHADOW_MARGIN = {SHADOW_MARGIN:?};")));
        assert!(shader.contains(&format!("const WINDOW_RANGE = {RANGE:?};")));
    }

    #[test]
    fn blocker_boxes_hold_the_actors_shadows() {
        let clip = [Vec3::new(-0.5, 0.0, 0.1), Vec3::new(0.0, 0.5, 0.2)];
        let [low, high] = blocker_box(clip);
        // Clip space points up and texture coordinates down.
        assert!(low[0] < 0.25 && low[1] < 0.25 && low[2] <= 0.1);
        assert!(high[0] > 0.5 && high[1] > 0.5 && high[2] >= 0.2);
        assert!(low[0] > 0.24 && high[1] < 0.51);
    }

    #[test]
    fn levels_without_window_masks_cast_no_window_light() {
        let mut scene = room(false);
        scene.transmission_masks.clear();
        assert!(Windows::new(&scene).is_none());
    }

    #[test]
    fn beams_stand_in_for_the_rays_they_cover() {
        let mut scene = room(false);
        let middle = landing(0.0) * 0.5 + Vec3::Y * (HEIGHT + 100.0) * 0.5;
        for (actor, corner) in [middle, middle + Vec3::Z * 600.0].into_iter().enumerate() {
            let start = scene.mesh.indices.len();
            let (across, along) = (Vec3::Z * 20.0, Vec3::Y * 20.0);
            add_square(&mut scene.mesh, 2, corner, across, along, Vec3::X, 0.0);
            scene
                .actor_submissions
                .push(openhp1_scene::ActorSubmission {
                    actor_index: actor,
                    indices: start..scene.mesh.indices.len(),
                    translucent_pass: false,
                });
        }
        // The cards are actors, not part of the world the light is traced in.
        scene.mesh.triangle_nodes.truncate(6);
        scene.light_rays = vec![0, 1];
        let windows = Windows::new(&scene).unwrap();
        let cover = |actor| windows.ray_cover(&card_points(&scene, actor));
        assert_eq!(cover(0), 1.0);
        assert_eq!(cover(1), 0.0);

        // Only a beam with a ray in it breaks up into shafts.
        assert!(windows.windows[0].shafts);
        assert_eq!(windows.beams()[0].along[3], 1.0);
        for rays in [Vec::new(), vec![1]] {
            scene.light_rays = rays;
            let even = Windows::new(&scene).unwrap();
            assert!(!even.windows[0].shafts);
            assert_eq!(even.beams()[0].along[3], 0.0);
            assert!(even.windows[0].haze <= windows.windows[0].haze);
        }
    }

    #[test]
    fn no_light_starts_from_the_wall_between_panes() {
        let mut scene = room(false);
        // One surface with a doorway between its two panes.
        let mut mesh = TriangleMesh::default();
        for (z, start) in [(-100.0, 0.0), (300.0, 4.0)] {
            let corner = Vec3::new(0.0, HEIGHT, z);
            let (across, along) = (Vec3::Z * 100.0, Vec3::Y * 200.0);
            add_square(&mut mesh, 0, corner, across, along, Vec3::X, start);
        }
        let (across, along) = (Vec3::X * 1800.0, Vec3::Z * 1800.0);
        let corner = Vec3::new(1.0, 0.0, -900.0);
        add_square(&mut mesh, 2, corner, across, along, Vec3::Y, 0.0);
        scene.mesh = mesh;
        let windows = Windows::new(&scene).unwrap();
        assert_eq!(windows.windows.len(), 1);
        let lit = |z: f32| {
            let glass = Vec3::new(0.0, HEIGHT + 100.0, z);
            windows.beam_reaches(glass + windows.windows[0].direction * 100.0)
        };
        assert!(lit(-50.0) && lit(350.0));
        assert!(!lit(100.0) && !lit(200.0));
    }

    #[test]
    fn windows_with_an_empty_mask_do_not_count() {
        let mut scene = room(false);
        for mask in scene.transmission_masks.values_mut() {
            mask.values.fill(0);
        }
        assert!(Windows::new(&scene).is_none());
    }

    #[test]
    fn guessed_glass_leaves_out_wall_and_painted_frame() {
        let mut rgba = vec![200; 5 * 5 * 4];
        for y in 1..4 {
            for x in 1..4 {
                rgba[(y * 5 + x) * 4..(y * 5 + x + 1) * 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        rgba[(2 * 5 + 2) * 4..(2 * 5 + 3) * 4].copy_from_slice(&[40, 70, 140, 255]);
        let mask = guess_glass(&TextureImage {
            width: 5,
            height: 5,
            logical_width: 5,
            logical_height: 5,
            rgba,
            mips: Vec::new(),
        });

        assert_eq!(mask.len(), (GUESS_SIZE * GUESS_SIZE) as usize);
        assert_eq!(mask[0], 0);
        assert_eq!(mask[64 * GUESS_SIZE as usize + 32], 0);
        assert!(mask[64 * GUESS_SIZE as usize + 64] > 200);
    }
}
