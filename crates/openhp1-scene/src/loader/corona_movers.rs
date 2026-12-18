//! Movers that hide coronas.
//!
//! `Render.dll`'s corona helper (HP1 `0x10b26f10`) admits a corona only when
//! `ULevel::SingleLineCheck` with flags 6 finds nothing between the actor and
//! the camera. Flag 4 selects the level BSP and flag 2 `AMover` (HP1
//! `Engine.dll` `0x103ac0cc`, class `0x105f0780`), among the actors the
//! collision hash holds, which are those with `bCollideActors`.

use openhp1_physics::BspCollision;

use super::*;
use crate::render::CoronaMover;

impl LoadedScene {
    /// Updates the movers the corona line check tests to their current
    /// placement. Returns whether any changed.
    pub fn refresh_corona_movers(&mut self) -> Result<bool> {
        let mut movers = Vec::new();
        for actor_index in 0..self.actors.len() {
            let state = &self.actor_states[actor_index].actor;
            if !state.mover || !state.collide_actors || self.destroyed_actors.contains(&actor_index)
            {
                continue;
            }
            let Some(brush) = state.brush.clone() else {
                continue;
            };
            let collision = match self.mover_collisions.get(&brush.id()) {
                Some(collision) => collision.clone(),
                None => {
                    let collision = openhp1_map::Model::decode(&brush.package, brush.export_index)
                        .ok()
                        .and_then(|model| BspCollision::from_model(&model).ok())
                        .map(Arc::new);
                    self.mover_collisions.insert(brush.id(), collision.clone());
                    collision
                }
            };
            let Some(collision) = collision else {
                continue;
            };
            let actor = &self.actors[actor_index];
            movers.push(CoronaMover {
                actor_index,
                collision,
                location: actor.location,
                rotation: Mat3::from_mat4(rotation_matrix(actor.rotation)),
                pre_pivot: actor.pre_pivot,
                main_scale: actor.main_scale,
            });
        }
        Ok(self.render.corona_visibility.set_movers(movers))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::{Mat3, Vec3};
    use openhp1_physics::BspCollision;

    use super::super::tests::particle_collision_model;
    use crate::{CoronaVisibility, render::CoronaMover};

    #[test]
    fn colliding_movers_hide_coronas_behind_them() {
        // The fixture brush is solid behind its plane at local x = 0.
        let brush = Arc::new(BspCollision::from_model(&particle_collision_model()).unwrap());
        let mut visibility = CoronaVisibility::default();
        let start = Vec3::new(150.0, 0.0, 0.0);
        let end = Vec3::new(50.0, 0.0, 0.0);
        assert!(visibility.corona_line_clear(start, end));
        assert!(visibility.set_movers(vec![CoronaMover {
            actor_index: 3,
            collision: brush,
            location: Vec3::new(100.0, 0.0, 0.0),
            rotation: Mat3::IDENTITY,
            pre_pivot: Vec3::ZERO,
            main_scale: Vec3::ONE,
        }]));
        assert!(!visibility.corona_line_clear(start, end));
        // The world-only check other users rely on ignores movers.
        assert!(visibility.line_clear(start, end));
        // A segment that stays in front of the mover is clear.
        assert!(visibility.corona_line_clear(start, Vec3::new(120.0, 30.0, 0.0)));
    }
}
