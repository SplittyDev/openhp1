//! Lights that change every frame.
//!
//! `Render.dll` rebuilds a static light's contribution each frame when its
//! `LightType` is not `LT_Steady` or its `LightEffect` is animated (`AddLight`,
//! HP1 `R:22114-22128`), from `Level.TimeSeconds` and the light manager's
//! random tables (`0x10b1d020`). The scene rebuilds the world and mover light
//! maps whose light lists name such a light, and the Modern renderer reads the
//! same animation state for its light records.

use openhp1_map::light_is_animated;

use super::*;

impl LoadedScene {
    /// Advances light animation to `Level.TimeSeconds` and relights what the
    /// animated lights reach. Returns whether anything changed.
    pub fn animate_lights(&mut self, time_seconds: f32) -> Result<bool> {
        self.actor_render.light_animation.tick(time_seconds);
        self.render.light_animation = self.actor_render.light_animation.clone();
        let animated = self
            .actor_render
            .lights
            .iter()
            .filter(|(_, light)| light_is_animated(light))
            .map(|(&export, _)| export)
            .collect::<HashSet<_>>();
        let previous = std::mem::replace(&mut self.animated_light_exports, animated);
        // Lights that stopped animating are relit once more without it.
        let relit = self
            .animated_light_exports
            .union(&previous)
            .copied()
            .collect::<Vec<_>>();
        let modern_animated = self
            .render
            .dynamic_lights
            .iter()
            .chain(
                self.render
                    .realtime_lightmaps
                    .iter()
                    .flat_map(|lightmap| &lightmap.lights),
            )
            .any(|light| light.animated());
        if relit.is_empty() {
            return Ok(modern_animated);
        }
        self.index_lightmaps_by_light()?;
        let by_light = self.lightmaps_by_light.as_ref().expect("indexed above");
        let world = relit
            .iter()
            .filter_map(|export| by_light.get(export))
            .flatten()
            .copied()
            .collect::<HashSet<_>>();
        let mut changed = modern_animated;
        if !world.is_empty() {
            let images = self.actor_render.model.relight_lightmap_indices(
                &self.actor_render.map,
                &world,
                &self.actor_render.lights,
                &self.actor_render.light_brightnesses,
                &self.actor_render.light_animation,
            )?;
            for (index, image) in images {
                changed |= self.replace_static_lightmap(index, image)?;
            }
        }
        for offset in 0..self.actor_render.brush_lightmaps.len() {
            let lightmap = &self.actor_render.brush_lightmaps[offset];
            let mut uses = false;
            for &export in &relit {
                if lightmap
                    .model
                    .lightmap_uses_light(lightmap.lightmap, export)?
                {
                    uses = true;
                    break;
                }
            }
            if uses {
                changed |= self.relight_brush_lightmap(offset)?;
            }
        }
        Ok(changed)
    }

    /// Indexes each light export's world light maps on first use.
    fn index_lightmaps_by_light(&mut self) -> Result<()> {
        if self.lightmaps_by_light.is_some() {
            return Ok(());
        }
        let mut by_light = HashMap::<usize, Vec<usize>>::new();
        for index in 0..self.actor_render.model.light_maps.len() {
            for export in self.actor_render.model.lightmap_light_exports(index)? {
                by_light.entry(export).or_default().push(index);
            }
        }
        self.lightmaps_by_light = Some(by_light);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::dynamic_light::tests::lit_wall_scene;

    #[test]
    fn pulsing_dynamic_lights_change_their_light_maps_over_time() {
        let mut scene = lit_wall_scene(false);
        let state = &mut scene.actor_states[0].actor;
        state.light_type = 2;
        state.light.light_type = 2;
        state.light.period = 32;
        scene.animate_lights(0.0).unwrap();
        assert!(scene.refresh_dynamic_lights().unwrap());
        let first = scene.render.lightmaps[0].clone();
        // An animated light relights every frame even when it stays put.
        assert!(scene.animate_lights(0.25).unwrap());
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_ne!(scene.render.lightmaps[0], first);
        assert!(scene.render.dynamic_lights[0].animated());
    }

    #[test]
    fn steady_lights_do_not_relight_each_frame() {
        let mut scene = lit_wall_scene(false);
        assert!(!scene.animate_lights(0.0).unwrap());
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert!(!scene.animate_lights(0.5).unwrap());
        assert!(!scene.refresh_dynamic_lights().unwrap());
    }
}
