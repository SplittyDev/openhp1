//! This frame's dynamic lights, as `URender::SetupDynamics` gathers them.
//!
//! Every frame, `Render.dll` turns each actor that passes its light gate into
//! a dynamic light (HP1 `0x10b3051a`, HP2 `0x10b30bd1`), whether or not the
//! actor is hidden. Nothing persists between frames: a dynamic light reaches
//! light-mapped surfaces without a shadow mask and actors through the leaves
//! its radius touches. Placed `Light` actors are `bStatic` and `bNoDelete`, so
//! they stay in the serialized light lists unless they set `bDynamicLight`.

use openhp1_map::{DynamicLightmapSurface, LightVisibility, LightmapImage};

use super::*;

impl LoadedScene {
    /// Rebuilds the dynamic light set from current actor state, and updates
    /// the Modern light records, the Classic light maps and the actor vertex
    /// lighting they reach. Returns whether anything changed.
    pub fn refresh_dynamic_lights(&mut self) -> Result<bool> {
        let mut lights = (0..self.actors.len())
            .filter(|actor_index| !self.destroyed_actors.contains(actor_index))
            .filter_map(|actor_index| {
                dynamic_light(
                    &self.actors[actor_index],
                    &self.actor_states[actor_index].actor,
                )
                .map(|light| (actor_index, light))
            })
            .collect::<Vec<_>>();
        self.add_spell_light(&mut lights);
        // An animated light changes its light maps every frame even when
        // its actor does not move.
        if lights == self.dynamic_lights
            && !lights
                .iter()
                .any(|(_, light)| openhp1_map::light_is_animated(light))
        {
            return Ok(false);
        }
        self.dynamic_lights = lights;
        self.render.dynamic_lights = self
            .dynamic_lights
            .iter()
            .map(|(actor_index, light)| dynamic_render_light(*actor_index, light))
            .collect();
        self.composite_dynamic_lightmaps()?;
        self.refresh_dynamic_actor_lights();
        Ok(true)
    }

    /// Re-adds the dynamic lights to every world and mover light map they
    /// reach, and restores the static image of each light map they no longer
    /// reach.
    fn composite_dynamic_lightmaps(&mut self) -> Result<()> {
        if !self.dynamic_lights.is_empty() {
            self.ensure_dynamic_lightmap_surfaces()?;
        }
        let world = self.actor_render.model.light_maps.len();
        let surfaces = self
            .dynamic_lightmap_surfaces
            .iter()
            .flatten()
            .copied()
            .chain(
                self.actor_render
                    .brush_lightmaps
                    .iter()
                    .map(|lightmap| lightmap.surface),
            );
        let mut reached = std::collections::BTreeMap::<
            usize,
            (
                DynamicLightmapSurface,
                Vec<(usize, openhp1_map::LightActor)>,
            ),
        >::new();
        // World surfaces are listed only once a dynamic light has existed.
        let offset = if self.dynamic_lightmap_surfaces.is_some() {
            0
        } else {
            world
        };
        for (index, surface) in surfaces.enumerate() {
            let Some(surface) = surface else {
                continue;
            };
            for &(actor_index, light) in &self.dynamic_lights {
                if surface.reached_by(&light) {
                    reached
                        .entry(index + offset)
                        .or_insert_with(|| (surface, Vec::new()))
                        .1
                        .push((actor_index, light));
                }
            }
        }
        let restored = self
            .dynamic_base_lightmaps
            .keys()
            .copied()
            .filter(|index| !reached.contains_key(index))
            .collect::<Vec<_>>();
        for index in restored {
            let image = self
                .dynamic_base_lightmaps
                .remove(&index)
                .expect("listed above");
            self.replace_lightmap(index, image)?;
        }
        for (index, (surface, lights)) in reached {
            self.composite_lightmap(index, &surface, &lights)?;
        }
        Ok(())
    }

    fn ensure_dynamic_lightmap_surfaces(&mut self) -> Result<()> {
        if self.dynamic_lightmap_surfaces.is_none() {
            self.dynamic_lightmap_surfaces = Some(
                self.actor_render
                    .model
                    .dynamic_lightmap_surfaces()
                    .context("failed to locate light maps for dynamic lights")?,
            );
        }
        Ok(())
    }

    /// The surface of scene light map `index`: a world surface, or a mover
    /// polygon at its current placement.
    fn dynamic_lightmap_surface(&mut self, index: usize) -> Result<Option<DynamicLightmapSurface>> {
        let world = self.actor_render.model.light_maps.len();
        if let Some(offset) = index.checked_sub(world) {
            return Ok(self
                .actor_render
                .brush_lightmaps
                .get(offset)
                .context("dynamic light reaches a missing mover lightmap")?
                .surface);
        }
        self.ensure_dynamic_lightmap_surfaces()?;
        Ok(self
            .dynamic_lightmap_surfaces
            .as_ref()
            .and_then(|surfaces| surfaces.get(index).copied().flatten()))
    }

    /// Adds `lights` to the static image of light map `index`.
    fn composite_lightmap(
        &mut self,
        index: usize,
        surface: &DynamicLightmapSurface,
        lights: &[(usize, openhp1_map::LightActor)],
    ) -> Result<()> {
        let base = match self.dynamic_base_lightmaps.get(&index) {
            Some(base) => base,
            None => {
                let image = self
                    .render
                    .lightmaps
                    .get(index)
                    .context("dynamic light reaches a missing scene lightmap")?
                    .clone();
                self.dynamic_base_lightmaps.entry(index).or_insert(image)
            }
        };
        // A mover polygon's light map belongs to its brush model.
        let world = self.actor_render.model.light_maps.len();
        let (model, local) = match index.checked_sub(world) {
            Some(offset) => {
                let lightmap = &self.actor_render.brush_lightmaps[offset];
                (&*lightmap.model, lightmap.lightmap)
            }
            None => (&self.actor_render.model, index),
        };
        let image = model.add_dynamic_lights(
            local,
            surface,
            base,
            lights,
            &self.actor_render.light_animation,
        )?;
        self.replace_lightmap(index, image)
    }

    /// Stores a light map image, marking it for upload when it changed.
    pub(super) fn replace_lightmap(&mut self, index: usize, image: LightmapImage) -> Result<()> {
        let destination = self
            .render
            .lightmaps
            .get_mut(index)
            .context("lightmap update refers to a missing scene lightmap")?;
        if *destination == image {
            return Ok(());
        }
        *destination = image;
        if !self.changed_lightmaps.contains(&index) {
            self.changed_lightmaps.push(index);
        }
        Ok(())
    }

    /// Stores a rebuilt static light map image and adds the dynamic lights
    /// that reach the light map on top of it. Returns whether the stored
    /// image changed.
    pub(super) fn replace_static_lightmap(
        &mut self,
        index: usize,
        image: LightmapImage,
    ) -> Result<bool> {
        let surface = if self.dynamic_lights.is_empty() {
            None
        } else {
            self.dynamic_lightmap_surface(index)?
        };
        let lights = surface.map_or_else(Vec::new, |surface| {
            self.dynamic_lights
                .iter()
                .copied()
                .filter(|(_, light)| surface.reached_by(light))
                .collect::<Vec<_>>()
        });
        let before = self.render.lightmaps.get(index).cloned();
        match surface.filter(|_| !lights.is_empty()) {
            Some(surface) => {
                self.dynamic_base_lightmaps.insert(index, image);
                self.composite_lightmap(index, &surface, &lights)?;
            }
            None => {
                self.dynamic_base_lightmaps.remove(&index);
                self.replace_lightmap(index, image)?;
            }
        }
        Ok(self.render.lightmaps.get(index) != before.as_ref())
    }
}

/// `URender::SetupDynamics`' light gate (HP1 `Render.dll` `0x10b3051a`, HP2
/// `0x10b30bd1`): an actor is a dynamic light unless its `LightType`,
/// `LightBrightness` or `LightRadius` is zero, or it is `bStatic` or
/// `bNoDelete` without `bDynamicLight`.
fn dynamic_light(actor: &SceneActor, state: &ActorState) -> Option<openhp1_map::LightActor> {
    if state.light_type == 0
        || state.light_brightness == 0
        || state.light_radius == 0
        || ((state.static_actor || state.no_delete) && !state.dynamic_light)
    {
        return None;
    }
    Some(openhp1_map::LightActor {
        location: actor.location,
        rotation: state.rotation,
        light_type: state.light_type,
        brightness: state.light_brightness,
        radius: state.light_radius,
        draw_scale: state.draw_scale,
        ..state.light
    })
}

fn dynamic_render_light(actor_index: usize, light: &openhp1_map::LightActor) -> RenderLight {
    RenderLight {
        actor_index,
        source_texture: None,
        location: unreal_to_render(light.location),
        direction: unreal_to_render(light_direction(light.rotation)).normalize_or_zero(),
        light_type: light.light_type,
        effect: light.effect,
        brightness: light.brightness,
        hue: light.hue,
        saturation: light.saturation,
        radius: light.radius,
        world_radius: light.world_radius(),
        inner_falloff_scale: light_inner_falloff_scale(light.radius_inner),
        cone: light.cone,
        period: light.period,
        phase: light.phase,
        dark: light.dark,
        special_lit: light.special_lit,
        volume_brightness: light.volume_brightness,
        volume_fog: light.volume_fog,
        volume_radius: light.volume_radius,
        visibility: LightVisibility {
            width: 0,
            height: 0,
            values: Vec::new(),
        },
    }
}

#[cfg(test)]
pub(super) mod tests {
    use openhp1_map::{LightMap, LightmapImage, PolyFlags};

    use super::super::tests::particle_test_scene;

    /// Gives the fixture's wall at `x = 0` a 4x4 light map and makes actor
    /// zero a non-static light 20 units in front of it.
    pub(in crate::loader) fn lit_wall_scene(special_lit: bool) -> super::LoadedScene {
        let mut scene = particle_test_scene();
        let model = &mut scene.actor_render.model;
        model.vectors = vec![glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z];
        let surface = &mut model.surfaces[0];
        surface.normal = 0;
        surface.texture_u = 1;
        surface.texture_v = 2;
        surface.light_map = 0;
        if special_lit {
            surface.poly_flags = PolyFlags::SPECIAL_LIT;
        }
        model.light_maps = vec![LightMap {
            data_offset: 0,
            pan: glam::Vec3::ZERO,
            clamp: [4, 4],
            scale: [8.0, 8.0],
            light_actors: -1,
        }];
        scene.render.lightmaps = vec![LightmapImage {
            width: 4,
            height: 4,
            rgba: [64, 64, 64, 255].repeat(16),
        }];
        scene.actors[0].location = glam::Vec3::new(20.0, 0.0, 0.0);
        let state = &mut scene.actor_states[0].actor;
        state.light_type = 1;
        state.light_brightness = 128;
        state.light_radius = 4;
        state.light.saturation = 255;
        state.light.effect = 13;
        scene
    }

    #[test]
    fn spawned_lights_light_surfaces_and_restore_them_when_off() {
        let mut scene = lit_wall_scene(false);
        let base = scene.render.lightmaps[0].clone();
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_eq!(scene.render.dynamic_lights.len(), 1);
        assert_eq!(scene.render.dynamic_lights[0].actor_index, 0);
        assert_ne!(scene.render.lightmaps[0], base);
        assert_eq!(scene.take_changed_lightmaps(), [0]);
        // An unchanged light set changes nothing.
        assert!(!scene.refresh_dynamic_lights().unwrap());

        // Moving the light recomposites from the static image.
        scene.actors[0].location.x = 60.0;
        assert!(scene.refresh_dynamic_lights().unwrap());
        let moved = scene.render.lightmaps[0].clone();
        scene.actors[0].location.x = 20.0;
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_ne!(scene.render.lightmaps[0], moved);

        scene.actor_states[0].actor.light_type = 0;
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert!(scene.render.dynamic_lights.is_empty());
        assert_eq!(scene.render.lightmaps[0], base);
    }

    #[test]
    fn placed_lights_need_bdynamiclight_to_be_dynamic() {
        let mut scene = lit_wall_scene(false);
        scene.actor_states[0].actor.no_delete = true;
        assert!(!scene.refresh_dynamic_lights().unwrap());
        scene.actor_states[0].actor.dynamic_light = true;
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_eq!(scene.render.dynamic_lights.len(), 1);
        scene.actor_states[0].actor.light_brightness = 0;
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert!(scene.render.dynamic_lights.is_empty());
    }

    #[test]
    fn dynamic_lights_skip_surfaces_of_the_other_special_lit_class() {
        let mut scene = lit_wall_scene(true);
        let base = scene.render.lightmaps[0].clone();
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_eq!(scene.render.lightmaps[0], base);
        assert!(!scene.render.dynamic_lights[0].special_lit);
    }
}
