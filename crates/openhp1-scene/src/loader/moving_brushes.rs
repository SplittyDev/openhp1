//! Mover polygons placed in the world BSP as `Engine.dll`'s moving-brush
//! tracker places them.
//!
//! The tracker admits every actor with a `Brush` that is an `ABrush` and not
//! `bStatic` (HP1 `0x1038cb80`), and filters its polygons into the level BSP
//! again whenever its `Location` or `Rotation` differs from the placement it
//! saved (`actor+0x3f8`, `+0x41c`; `0x1038c260`). A polygon that comes to
//! lie on a same-facing world surface joins that surface's coplanar chain
//! and `Render.dll` draws it after the world surface through its span
//! buffer, so the world surface shows where both cover the screen. The
//! scene records that as [`SurfaceMaterial::behind_coplanar_world`].

use super::*;

/// A brush the tracker follows, with the placement its polygons were last
/// filtered at.
pub(super) struct TrackedBrush {
    pub(super) actor_index: usize,
    location: Vec3,
    rotation: Rotator,
}

impl TrackedBrush {
    pub(super) fn new(actor_index: usize, actor: &ActorState) -> Self {
        Self {
            actor_index,
            location: actor.location,
            rotation: actor.rotation,
        }
    }
}

impl LoadedScene {
    /// Filters again the polygons of every tracked brush that moved or
    /// turned. Returns whether a surface changed.
    pub fn refresh_moving_brushes(&mut self) -> Result<bool> {
        let mut changed = false;
        for offset in 0..self.actor_render.tracked_brushes.len() {
            let tracked = &self.actor_render.tracked_brushes[offset];
            let actor_index = tracked.actor_index;
            let state = &self
                .actor_states
                .get(actor_index)
                .context("tracked brush refers to a missing actor")?
                .actor;
            if state.location == tracked.location && state.rotation == tracked.rotation {
                continue;
            }
            let (location, rotation) = (state.location, state.rotation);
            let tracked = &mut self.actor_render.tracked_brushes[offset];
            tracked.location = location;
            tracked.rotation = rotation;
            let Some(vertices) = self.actors[actor_index]
                .render
                .as_ref()
                .map(|render| render.vertices.clone())
            else {
                continue;
            };
            let mesh = &self.render.mesh;
            ensure!(
                vertices.end <= mesh.positions.len()
                    && vertices.end <= mesh.normals.len()
                    && vertices.end <= mesh.vertex_surfaces.len(),
                "tracked brush render range is outside the scene mesh"
            );
            let positions = match self.hidden_actor_positions.get(&actor_index) {
                Some(positions) => positions.as_slice(),
                None => &mesh.positions[vertices.clone()],
            };
            changed |= place_brush_polygons(
                &self.actor_render.model.nodes,
                positions,
                &mesh.normals[vertices.clone()],
                &mesh.vertex_surfaces[vertices],
                &mut self.render.surface_materials,
            );
        }
        Ok(changed)
    }
}

/// Marks each brush polygon that the tracker appends to a world coplanar
/// chain. A brush keeps one surface per polygon, laid out as consecutive
/// vertices. Returns whether a surface changed.
pub(super) fn place_brush_polygons(
    nodes: &[openhp1_map::BspNode],
    positions: &[Vec3],
    normals: &[Vec3],
    surfaces: &[usize],
    materials: &mut [SurfaceMaterial],
) -> bool {
    let mut changed = false;
    let mut start = 0;
    while start < surfaces.len().min(positions.len()).min(normals.len()) {
        let surface = surfaces[start];
        let end = surfaces[start..]
            .iter()
            .position(|&other| other != surface)
            .map_or(surfaces.len(), |length| start + length)
            .min(positions.len());
        let behind =
            openhp1_map::filter_brush_polygon(nodes, &positions[start..end], normals[start])
                .iter()
                .any(|fragment| fragment.coplanar_node.is_some());
        if let Some(material) = materials.get_mut(surface)
            && material.behind_coplanar_world != behind
        {
            material.behind_coplanar_world = behind;
            changed = true;
        }
        start = end;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor() -> Vec<openhp1_map::BspNode> {
        vec![openhp1_map::BspNode {
            plane: [0.0, 0.0, 1.0, 0.0],
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: 0,
            back: -1,
            front: -1,
            coplanar: -1,
            collision_bound: -1,
            render_bound: -1,
            zones: [0, 0],
            vertex_count: 4,
            leaves: [-1, -1],
        }]
    }

    #[test]
    fn only_brush_polygons_on_a_same_facing_world_surface_draw_behind_it() {
        let quad = |z: f32| {
            [
                Vec3::new(0.0, 0.0, z),
                Vec3::new(32.0, 0.0, z),
                Vec3::new(32.0, 32.0, z),
                Vec3::new(0.0, 32.0, z),
            ]
        };
        let positions = [quad(0.0), quad(16.0)].concat();
        let normals = vec![Vec3::Z; 8];
        let surfaces = [0, 0, 0, 0, 1, 1, 1, 1];
        let mut materials = vec![SurfaceMaterial::default(); 2];
        assert!(place_brush_polygons(
            &floor(),
            &positions,
            &normals,
            &surfaces,
            &mut materials
        ));
        assert!(materials[0].behind_coplanar_world);
        assert!(!materials[1].behind_coplanar_world);

        // Lifted off the floor, the first polygon is an ordinary one again.
        let lifted = [quad(16.0), quad(16.0)].concat();
        assert!(place_brush_polygons(
            &floor(),
            &lifted,
            &normals,
            &surfaces,
            &mut materials
        ));
        assert!(!materials[0].behind_coplanar_world);
    }
}
