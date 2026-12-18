//! Mover light maps that follow their mover.
//!
//! `Render.dll` lights an ordinary mover polygon from its brush's baked light
//! list and caches the result by model, light map and zone, without the
//! mover's placement: the baked-list path clears the actor before the cache
//! lookup (HP1 `R:20966`), so the `Location`/`Rotation` comparison at
//! `0x10b08a9b` applies only to `bDynamicLightMover` movers. A moving mover
//! therefore keeps its cached static image. The dynamic lights merged on top
//! each frame are placed against the polygon's current world frame, which
//! the moving-brush tracker rebuilds as the mover moves. A
//! `bDynamicLightMover` is lit again from its new leaf.

use super::*;

impl LoadedScene {
    /// Moves the light map frames of every mover that moved or turned, and
    /// re-adds the dynamic lights that reach them at the new placement.
    /// Returns whether a light map changed.
    pub fn refresh_mover_lightmaps(&mut self) -> Result<bool> {
        let world = self.actor_render.model.light_maps.len();
        let mut moved = Vec::new();
        let mut relit = Vec::new();
        for offset in 0..self.actor_render.brush_lightmaps.len() {
            let lightmap = &self.actor_render.brush_lightmaps[offset];
            let state = &self
                .actor_states
                .get(lightmap.actor_index)
                .context("mover light map refers to a missing actor")?
                .actor;
            if state.location == lightmap.location && state.rotation == lightmap.rotation {
                continue;
            }
            let transform = brush_transform(state);
            let normal_transform = Mat3::from_mat4(transform).inverse().transpose();
            let (frame, center) =
                brush_polygon_frame(&lightmap.polygon, transform, normal_transform);
            let surface = lightmap.model.dynamic_lightmap_surface(
                lightmap.lightmap,
                frame,
                lightmap.authored.special_lit,
            )?;
            let (location, rotation) = (state.location, state.rotation);
            let source = mover_light_source(&self.actor_render.model, state);
            let lightmap = &mut self.actor_render.brush_lightmaps[offset];
            lightmap.location = location;
            lightmap.rotation = rotation;
            lightmap.frame = frame;
            lightmap.center = center;
            lightmap.surface = surface;
            lightmap.source = source;
            if matches!(source, openhp1_map::MoverLightSource::Leaf { .. }) {
                relit.push(offset);
            } else {
                moved.push(world + offset);
            }
        }
        let mut changed = false;
        // A `bDynamicLightMover`'s cache entry also keys on its `Location`,
        // `Rotation` and leaf (HP1 `0x10b08a9b`), so it is lit again where
        // it now is.
        for offset in relit {
            changed |= self.relight_brush_lightmap(offset)?;
        }
        for index in moved {
            // The static image stays; only the dynamic lights move with it.
            let base = match self.dynamic_base_lightmaps.get(&index) {
                Some(base) => base.clone(),
                None => self
                    .render
                    .lightmaps
                    .get(index)
                    .context("mover light map is missing from the scene")?
                    .clone(),
            };
            changed |= self.replace_static_lightmap(index, base)?;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::dynamic_light::tests::lit_wall_scene;

    /// The lit wall fixture with actor 1 as a mover whose one polygon lies on
    /// the wall plane and uses the wall's light map layout.
    fn mover_scene() -> super::LoadedScene {
        let mut scene = lit_wall_scene(false);
        scene.ensure_runtime_actor(1);
        let polygon = openhp1_map::BrushPolygon {
            base: glam::Vec3::ZERO,
            normal: glam::Vec3::X,
            texture_u: glam::Vec3::Y,
            texture_v: glam::Vec3::Z,
            vertices: vec![
                glam::Vec3::ZERO,
                glam::Vec3::new(0.0, 32.0, 0.0),
                glam::Vec3::new(0.0, 32.0, 32.0),
                glam::Vec3::new(0.0, 0.0, 32.0),
            ],
            poly_flags: openhp1_map::PolyFlags::from_bits(0),
            texture: openhp1_package::ObjectReference::None,
            pan_u: 0,
            pan_v: 0,
            link: 0,
            brush_poly: 0,
        };
        let model = Arc::new(scene.actor_render.model.clone());
        let frame = openhp1_map::SurfaceFrame {
            base: glam::Vec3::ZERO,
            texture_u: glam::Vec3::Y,
            texture_v: glam::Vec3::Z,
            normal: glam::Vec3::X,
        };
        let surface = model.dynamic_lightmap_surface(0, frame, false).unwrap();
        let image = scene.render.lightmaps[0].clone();
        scene.render.lightmaps.push(image.clone());
        scene
            .actor_render
            .brush_lightmaps
            .push(super::SceneBrushLightmap {
                model,
                lightmap: 0,
                actor_index: 1,
                polygon,
                location: glam::Vec3::ZERO,
                rotation: Default::default(),
                source: openhp1_map::MoverLightSource::Baked,
                frame,
                center: glam::Vec3::new(0.0, 16.0, 16.0),
                surface,
                image,
                authored: openhp1_map::AuthoredLightmap {
                    ambient: glam::Vec3::ZERO,
                    lights: Vec::new(),
                    special_lit: false,
                },
            });
        scene
    }

    #[test]
    fn dynamic_lights_reach_mover_light_maps_where_the_mover_is() {
        let mut scene = mover_scene();
        let base = scene.render.lightmaps[1].clone();
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_ne!(scene.render.lightmaps[1], base);
        let lit = scene.render.lightmaps[1].clone();
        assert!(scene.take_changed_lightmaps().contains(&1));

        // Moving the mover out of the light's radius moves its light map.
        scene.actor_states[1].actor.location = glam::Vec3::new(0.0, 0.0, 4096.0);
        assert!(scene.refresh_mover_lightmaps().unwrap());
        let moved = &scene.actor_render.brush_lightmaps[0];
        assert_eq!(moved.location, glam::Vec3::new(0.0, 0.0, 4096.0));
        assert!(
            moved
                .frame
                .base
                .abs_diff_eq(glam::Vec3::new(0.0, 0.0, 4096.0), 1.0e-3)
        );
        assert_ne!(scene.render.lightmaps[1], lit);
        assert!(!scene.dynamic_base_lightmaps.contains_key(&1));
    }
}
