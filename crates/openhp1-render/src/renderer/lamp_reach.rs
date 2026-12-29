//! How far the light of each static light gets, for the parts of the Modern
//! renderer that light the air.
//!
//! Lights and walls do not move, so this is traced once per level.

use std::collections::HashMap;

use glam::Vec2;
use openhp1_scene::{RenderLight, RenderScene};
use rayon::prelude::*;
use wgpu::util::DeviceExt;

use super::global_illumination::{Tracer, WorldTriangles, octahedral_direction, world_fingerprint};

/// Directions along each side of a light's map, and the maps in a row. Match
/// `lamp_reach.wgsl`.
const TILE: usize = 16;
const TILES_ACROSS: usize = 64;
const WIDTH: usize = TILE * TILES_ACROSS;
/// Traced at least this far, for glows that are wider than their light.
const LEAST_REACH: f32 = 200.0;

pub(super) struct LampReach {
    fingerprint: u64,
    /// Each light's map by actor index.
    tiles: HashMap<usize, usize>,
    pub(super) view: wgpu::TextureView,
}

impl LampReach {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue, scene: &RenderScene) -> Self {
        let lights = static_lights(scene);
        let reach = trace(&Tracer::new(WorldTriangles::new(scene).corners), &lights);
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("OpenHP1 lamp reach"),
                size: wgpu::Extent3d {
                    width: WIDTH as u32,
                    height: (reach.len() / WIDTH) as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&reach),
        );
        Self {
            fingerprint: world_fingerprint(scene),
            tiles: lights
                .iter()
                .enumerate()
                .map(|(tile, (_, light))| (light.actor_index, tile))
                .collect(),
            view: texture.create_view(&Default::default()),
        }
    }

    /// Follows a rebuild of the renderer, tracing again only for another
    /// static world.
    pub(super) fn rebuilt(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderScene,
    ) -> Self {
        if self.fingerprint == world_fingerprint(scene) {
            self
        } else {
            Self::new(device, queue, scene)
        }
    }

    /// The light's map in [`Self::view`].
    pub(super) fn tile(&self, actor_index: usize) -> Option<usize> {
        self.tiles.get(&actor_index).copied()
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

fn trace(tracer: &Tracer, lights: &[([usize; 2], &RenderLight)]) -> Vec<f32> {
    let rows = lights.len().div_ceil(TILES_ACROSS).max(1);
    (0..WIDTH * rows * TILE)
        .into_par_iter()
        .map(|texel| {
            let (x, y) = (texel % WIDTH, texel / WIDTH);
            let tile = y / TILE * TILES_ACROSS + x / TILE;
            let Some((_, light)) = lights.get(tile) else {
                return 0.0;
            };
            let point = Vec2::new((x % TILE) as f32, (y % TILE) as f32) + 0.5;
            let direction = octahedral_direction(point / TILE as f32);
            let radius = light.world_radius.max(LEAST_REACH);
            tracer
                .trace(light.location, direction, radius)
                .map_or(radius, |hit| hit.distance)
        })
        .collect()
}

#[cfg(test)]
pub(super) mod tests {
    use glam::Vec3;
    use openhp1_scene::LightVisibility;

    use super::*;

    pub(in crate::renderer) fn light(actor_index: usize, location: Vec3) -> RenderLight {
        RenderLight {
            actor_index,
            source_texture: None,
            location,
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
        }
    }

    #[test]
    fn light_reaches_as_far_as_the_nearest_wall() {
        let wall = [
            Vec3::new(130.0, -9000.0, -9000.0),
            Vec3::new(130.0, 9000.0, 0.0),
            Vec3::new(130.0, -9000.0, 9000.0),
        ];
        let light = light(3, Vec3::new(100.0, 0.0, 0.0));
        let reach = trace(&Tracer::new(vec![wall]), &[([0, 0], &light)]);
        let at = |x: usize, y: usize| reach[y * WIDTH + x];
        // The middle of the right edge looks along positive X, the left along
        // negative X.
        assert!((30.0..32.0).contains(&at(TILE - 1, TILE / 2)));
        assert_eq!(at(0, TILE / 2), LEAST_REACH);
    }
}
