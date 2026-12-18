//! This frame's dynamic lights, as `URender::SetupDynamics` gathers them.
//!
//! Every frame, `Render.dll` turns each actor that passes its light gate into
//! a dynamic light (HP1 `0x10b3051a`, HP2 `0x10b30bd1`), whether or not the
//! actor is hidden. Nothing persists between frames: a dynamic light reaches
//! light-mapped surfaces without a shadow mask and actors through the leaves
//! its radius touches. Placed `Light` actors are `bStatic` and `bNoDelete`, so
//! they stay in the serialized light lists unless they set `bDynamicLight`.

use openhp1_map::{DynamicActorLight, DynamicLightmapSurface, LightVisibility, LightmapImage};

use super::*;

impl LoadedScene {
    /// Rebuilds the dynamic light set from current actor state, and updates
    /// the Modern light records, the Classic light maps and the actor vertex
    /// lighting they reach. Returns whether anything changed.
    pub fn refresh_dynamic_lights(&mut self) -> Result<bool> {
        let lights = (0..self.actors.len())
            .filter(|actor_index| !self.destroyed_actors.contains(actor_index))
            .filter_map(|actor_index| {
                dynamic_light(
                    &self.actors[actor_index],
                    &self.actor_states[actor_index].actor,
                )
                .map(|light| (actor_index, light))
            })
            .collect::<Vec<_>>();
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
        self.relight_dynamically_lit_actors()?;
        Ok(true)
    }

    /// The dynamic lights offered to actor vertex lighting.
    pub(super) fn dynamic_actor_lights(&self) -> Vec<DynamicActorLight> {
        self.dynamic_lights
            .iter()
            .map(|(actor_index, light)| {
                let state = &self.actor_states[*actor_index].actor;
                DynamicActorLight {
                    light: *light,
                    line_check: state.static_actor || !state.movable,
                }
            })
            .collect()
    }

    /// Re-adds the dynamic lights to every world light map they reach, and
    /// restores the static image of each light map they no longer reach.
    fn composite_dynamic_lightmaps(&mut self) -> Result<()> {
        if self.dynamic_lightmap_surfaces.is_none() {
            if self.dynamic_lights.is_empty() {
                return Ok(());
            }
            self.dynamic_lightmap_surfaces = Some(
                self.actor_render
                    .model
                    .dynamic_lightmap_surfaces()
                    .context("failed to locate light maps for dynamic lights")?,
            );
        }
        let surfaces = self
            .dynamic_lightmap_surfaces
            .as_ref()
            .expect("computed above");
        let mut reached = std::collections::BTreeMap::<
            usize,
            (
                DynamicLightmapSurface,
                Vec<(usize, openhp1_map::LightActor)>,
            ),
        >::new();
        for (index, surface) in surfaces.iter().enumerate() {
            let Some(surface) = surface else {
                continue;
            };
            for &(actor_index, light) in &self.dynamic_lights {
                if surface.reached_by(&light) {
                    reached
                        .entry(index)
                        .or_insert_with(|| (*surface, Vec::new()))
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
        let image = self.actor_render.model.add_dynamic_lights(
            index,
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

    /// Stores a rebuilt static light map image. When dynamic lights reach the
    /// light map, they are added on top of it again.
    pub(super) fn replace_static_lightmap(
        &mut self,
        index: usize,
        image: LightmapImage,
    ) -> Result<bool> {
        let Some(base) = self.dynamic_base_lightmaps.get_mut(&index) else {
            let changed = self.render.lightmaps.get(index) != Some(&image);
            self.replace_lightmap(index, image)?;
            return Ok(changed);
        };
        *base = image;
        let surface = self
            .dynamic_lightmap_surfaces
            .as_ref()
            .and_then(|surfaces| surfaces.get(index).copied().flatten())
            .context("composited lightmap has no dynamic light surface")?;
        let lights = self
            .dynamic_lights
            .iter()
            .copied()
            .filter(|(_, light)| surface.reached_by(light))
            .collect::<Vec<_>>();
        let before = self.render.lightmaps.get(index).cloned();
        self.composite_lightmap(index, &surface, &lights)?;
        Ok(self.render.lightmaps.get(index) != before.as_ref())
    }

    /// Relights the actors the dynamic lights reach now or reached before.
    /// `relight_actor_vertices_at` records which ones a dynamic light lit.
    fn relight_dynamically_lit_actors(&mut self) -> Result<()> {
        let mut relit = self.dynamically_lit_actors.clone();
        if !self.dynamic_lights.is_empty() {
            for actor_index in 0..self.actors.len() {
                if self.dynamic_light_reaches_actor(actor_index)? {
                    relit.insert(actor_index);
                }
            }
        }
        let mut relit = relit.into_iter().collect::<Vec<_>>();
        relit.sort_unstable();
        for actor_index in relit {
            self.relight_actor_vertices_at(actor_index)?;
        }
        Ok(())
    }

    /// Relights one actor whose geometry was rebuilt when a dynamic light
    /// reaches it. Returns whether its vertex colours changed.
    pub(super) fn relight_dynamically_lit_actor(&mut self, actor_index: usize) -> Result<bool> {
        if self.dynamic_lights.is_empty() || !self.dynamic_light_reaches_actor(actor_index)? {
            self.dynamically_lit_actors.remove(&actor_index);
            return Ok(false);
        }
        self.relight_actor_vertices_at(actor_index)
    }

    /// Whether a dynamic light other than the actor's own reaches the centre
    /// where its lighting is evaluated.
    fn dynamic_light_reaches_actor(&self, actor_index: usize) -> Result<bool> {
        let Some(center) = self.actor_lighting_center(actor_index)? else {
            return Ok(false);
        };
        Ok(self.dynamic_lights.iter().any(|(light_actor, light)| {
            *light_actor != actor_index
                && light.location.distance_squared(center) < light.world_radius().powi(2)
        }))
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
    fn dynamic_lights_reach_actor_vertex_lighting() {
        let mut scene = lit_wall_scene(false);
        scene.refresh_dynamic_lights().unwrap();
        let center = glam::Vec3::new(40.0, 0.0, 0.0);
        let model = &scene.actor_render.model;
        let mut lighting = scene
            .actor_render
            .vertex_lighting
            .for_actor(model, center, 0, 1.0);
        let unlit = lighting.color(center, glam::Vec3::NEG_X, false);
        lighting.add_dynamic_lights(model, center, &scene.dynamic_actor_lights());
        let lit = lighting.color(center, glam::Vec3::NEG_X, false);
        assert!(lit.x > unlit.x, "{lit} <= {unlit}");
        // A non-static bMovable light skips the line check.
        assert!(!scene.dynamic_actor_lights()[0].line_check);
    }

    #[test]
    fn dynamic_lights_relight_actor_vertices_and_restore_them() {
        let mut scene = lit_wall_scene(false);
        scene.ensure_runtime_actor(1);
        scene.actors[1].render = Some(crate::SceneActorRenderRange {
            vertices: 0..4,
            indices: 0..0,
        });
        // Zone zero is unlit; put the space in front of the wall in zone 1.
        let model = &mut scene.actor_render.model;
        model.nodes[0].zones = [0, 1];
        model.zones = vec![
            openhp1_map::Zone {
                actor: openhp1_package::ObjectReference::None,
                connectivity: 0,
                visibility: 0,
            };
            2
        ];
        let mesh = &mut scene.render.mesh;
        mesh.positions = vec![glam::Vec3::new(40.0, 0.0, 0.0); 4];
        mesh.normals = vec![glam::Vec3::NEG_X; 4];
        scene.render.surface_materials = vec![crate::SurfaceMaterial::default()];
        scene.relight_actor_vertices_at(1).unwrap();
        let base = scene.render.mesh.vertex_colors.clone();

        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_ne!(scene.render.mesh.vertex_colors, base);
        assert!(scene.dynamically_lit_actors.contains(&1));

        // A relight for another reason keeps the light and its record.
        scene.relight_actor_vertices_at(1).unwrap();
        assert_ne!(scene.render.mesh.vertex_colors, base);

        scene.actor_states[0].actor.light_type = 0;
        assert!(scene.refresh_dynamic_lights().unwrap());
        assert_eq!(scene.render.mesh.vertex_colors, base);
        assert!(scene.dynamically_lit_actors.is_empty());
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
