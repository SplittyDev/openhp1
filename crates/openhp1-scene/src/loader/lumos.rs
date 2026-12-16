//! HP2 Lumos surfaces.
//!
//! HP2's `Render.dll` treats world BSP surfaces flagged with both
//! `PF_Modulated` and HP2's Lumos bit specially, before handing each node to
//! `D3DDrv`, which blends them with `INVSRCALPHA`/`SRCALPHA`:
//!
//! - While the viewport actor is a `PlayerPawn` with `bLumosOn`, every node
//!   whose two zones are both the view zone and that has a vertex closer to
//!   the player than `fLumosRadius` permanently marks its surface as revealed.
//! - An unrevealed surface draws with alpha 0 and depth writes, so it looks
//!   solid. One with `LUMOS_APPEARS` draws with alpha 255 instead, so it is
//!   invisible.
//! - A revealed surface fades by its nearest vertex `d`, using
//!   `x = min(d / (0.8 * fLumosRadius), 1)`. A plain surface gets
//!   `min(trunc(255 - 255x), 200)`, so it opens up near the player. A
//!   `LUMOS_APPEARS` surface gets `max(trunc(255x), 100)`, so it shows near
//!   the player. The fade does not depend on `bLumosOn`.

use std::{collections::HashMap, ops::Range};

use glam::Vec3;
use openhp1_map::{Model, PolyFlags};
use openhp1_runtime::PlayerLumos;

use super::{LoadedScene, is_lumos_surface};
use crate::VertexOpacity;

/// `Render.dll` divides the nearest distance by `0.8 * fLumosRadius`.
const FADE_RADIUS_SCALE: f32 = 0.8;
/// The minimum-distance search starts at this value.
const FAR_DISTANCE: f32 = 99_999.0;

#[derive(Clone, Debug, Default)]
pub(super) struct LumosSurfaces {
    nodes: Vec<LumosNode>,
    /// Surface index to its state.
    surfaces: HashMap<usize, LumosSurface>,
}

#[derive(Clone, Debug)]
struct LumosNode {
    surface: usize,
    zones: [i32; 2],
    vertices: Range<usize>,
}

#[derive(Clone, Copy, Debug)]
struct LumosSurface {
    appears: bool,
    revealed: bool,
}

impl LumosSurfaces {
    /// Collects the Lumos nodes of a world model whose triangulated vertices
    /// start at mesh vertex zero, in node order.
    pub(super) fn new(model: &Model) -> Self {
        let mut lumos = Self::default();
        let mut first_vertex = 0;
        for node in &model.nodes {
            if node.vertex_count < 3 {
                continue;
            }
            let vertices = first_vertex..first_vertex + usize::from(node.vertex_count);
            first_vertex = vertices.end;
            let Some(surface) = usize::try_from(node.surface)
                .ok()
                .filter(|surface| *surface < model.surfaces.len())
            else {
                continue;
            };
            let flags = model.surfaces[surface].poly_flags;
            if !is_lumos_surface(flags) || flags.contains(PolyFlags::INVISIBLE) {
                continue;
            }
            lumos.surfaces.entry(surface).or_insert(LumosSurface {
                appears: flags.contains(PolyFlags::LUMOS_APPEARS),
                revealed: flags.contains(PolyFlags::LUMOS_REVEALED),
            });
            lumos.nodes.push(LumosNode {
                surface,
                zones: node.zones,
                vertices,
            });
        }
        lumos
    }

    pub(super) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Marks surfaces the lit player has come near, then returns each node's
    /// alpha as an opacity.
    pub(super) fn update(
        &mut self,
        positions: &[Vec3],
        player: Option<PlayerLumos>,
        view_zone: usize,
    ) -> Vec<VertexOpacity> {
        if let Some(player) = player.filter(|player| player.on) {
            let location = Vec3::from_array(player.location);
            for node in &self.nodes {
                // The zone mask is a 64-bit `1 << zone`, so zone 64 and up
                // never match.
                let in_view_zone = view_zone < 64
                    && node
                        .zones
                        .iter()
                        .all(|zone| usize::try_from(*zone).is_ok_and(|zone| zone == view_zone));
                if !in_view_zone {
                    continue;
                }
                let Some(surface) = self.surfaces.get_mut(&node.surface) else {
                    continue;
                };
                if surface.revealed {
                    continue;
                }
                surface.revealed = positions
                    .get(node.vertices.clone())
                    .into_iter()
                    .flatten()
                    .any(|position| position.distance(location) < player.radius);
            }
        }
        self.nodes
            .iter()
            .filter_map(|node| {
                let surface = self.surfaces.get(&node.surface)?;
                let alpha = match (surface.revealed, player) {
                    (true, Some(player)) => {
                        let location = Vec3::from_array(player.location);
                        let distance = positions
                            .get(node.vertices.clone())
                            .into_iter()
                            .flatten()
                            .map(|position| position.distance(location))
                            .fold(FAR_DISTANCE, f32::min);
                        revealed_alpha(surface.appears, distance, player.radius)
                    }
                    _ => unrevealed_alpha(surface.appears),
                };
                Some(VertexOpacity {
                    vertices: node.vertices.clone(),
                    opacity: f32::from(alpha) / 255.0,
                })
            })
            .collect()
    }
}

fn unrevealed_alpha(appears: bool) -> u8 {
    if appears { 255 } else { 0 }
}

fn revealed_alpha(appears: bool, distance: f32, radius: f32) -> u8 {
    let fade = distance / (radius * FADE_RADIUS_SCALE);
    let fade = if fade <= 1.0 { fade } else { 1.0 };
    // `_ftol` truncates toward zero.
    if appears {
        let alpha = (fade * 255.0) as i32;
        alpha.clamp(100, 255) as u8
    } else {
        let alpha = (255.0 - fade * 255.0) as i32;
        alpha.clamp(0, 200) as u8
    }
}

impl LoadedScene {
    /// Applies the player's Lumos state to HP2 Lumos surfaces. `view_zone` is
    /// the zone containing the camera. Returns whether any alpha changed.
    pub fn update_lumos_surfaces(&mut self, player: Option<PlayerLumos>, view_zone: usize) -> bool {
        if self.lumos.is_empty() {
            return false;
        }
        let opacities = self
            .lumos
            .update(&self.render.mesh.positions, player, view_zone);
        if opacities == self.render.vertex_opacities {
            return false;
        }
        self.render.vertex_opacities = opacities;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surfaces(appears: bool, revealed: bool) -> LumosSurfaces {
        LumosSurfaces {
            nodes: vec![LumosNode {
                surface: 0,
                zones: [2, 2],
                vertices: 0..3,
            }],
            surfaces: HashMap::from([(0, LumosSurface { appears, revealed })]),
        }
    }

    fn positions() -> Vec<Vec3> {
        vec![
            Vec3::new(100.0, 0.0, 0.0),
            Vec3::new(100.0, 10.0, 0.0),
            Vec3::new(100.0, 0.0, 10.0),
        ]
    }

    fn player(on: bool, x: f32) -> Option<PlayerLumos> {
        Some(PlayerLumos {
            location: [x, 0.0, 0.0],
            on,
            radius: 100.0,
        })
    }

    #[test]
    fn unrevealed_lumos_surfaces_are_solid_or_invisible() {
        let opacity = |appears| {
            surfaces(appears, false).update(&positions(), player(false, 50.0), 2)[0].opacity
        };
        assert_eq!(opacity(false), 0.0);
        assert_eq!(opacity(true), 1.0);
    }

    #[test]
    fn lit_player_in_the_view_zone_reveals_within_the_radius() {
        let mut lumos = surfaces(false, false);
        // Outside the view zone, nothing is marked.
        lumos.update(&positions(), player(true, 50.0), 3);
        assert!(!lumos.surfaces[&0].revealed);
        // Exactly at the radius is not closer than it.
        lumos.update(&positions(), player(true, 0.0), 2);
        assert!(!lumos.surfaces[&0].revealed);
        let opacities = lumos.update(&positions(), player(true, 50.0), 2);
        assert!(lumos.surfaces[&0].revealed);
        // d = 50, x = 50 / 80, alpha = trunc(255 - 159.375) = 95.
        assert_eq!(opacities[0].opacity, 95.0 / 255.0);
        // The mark is permanent and the fade ignores bLumosOn.
        let opacities = lumos.update(&positions(), player(false, 90.0), 2);
        assert_eq!(opacities[0].opacity, 200.0 / 255.0);
        let opacities = lumos.update(&positions(), player(false, -500.0), 2);
        assert_eq!(opacities[0].opacity, 0.0);
    }

    #[test]
    fn revealed_alpha_follows_render_dll_clamps() {
        assert_eq!(revealed_alpha(false, 0.0, 100.0), 200);
        assert_eq!(revealed_alpha(false, 40.0, 100.0), 127);
        assert_eq!(revealed_alpha(false, 80.0, 100.0), 0);
        assert_eq!(revealed_alpha(true, 0.0, 100.0), 100);
        assert_eq!(revealed_alpha(true, 60.0, 100.0), 191);
        assert_eq!(revealed_alpha(true, 1000.0, 100.0), 255);
    }
}
