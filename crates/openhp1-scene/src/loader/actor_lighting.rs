//! Actor vertex lighting, gathered every frame.
//!
//! `Render.dll` gathers an actor's lights each time it draws the actor: the
//! lights fade in and out over frames, `LightType` animation and the
//! `AmbientGlow` pulse change with time, and specular highlights follow the
//! viewpoint. The scene therefore relights every drawn lit actor once a
//! frame.

use openhp1_map::{ActorLightKey, ActorLightingFrame, DynamicActorLight, LightAnimation};
use rayon::prelude::*;

use super::*;

/// One actor's relighting for a frame, gathered before its vertices are
/// shaded.
pub(super) enum ActorRelight {
    /// The actor has no lit vertices.
    Unchanged,
    /// A sprite, whose vertices all take its `ScaleGlow`.
    Fill { vertices: Range<usize>, color: Vec3 },
    /// A lit mesh, shaded vertex by vertex with its gathered lights.
    Shade {
        actor_index: usize,
        vertices: Range<usize>,
        lighting: ActorVertexLighting,
        actor_unlit: bool,
    },
}

/// What an actor's light gathers remember between frames.
pub(super) struct ActorLightMemory {
    cache: Option<openhp1_map::ActorLightCache>,
    /// The last frame that gathered lights for the actor.
    frame: Option<u32>,
}

/// The viewpoint and clock actor lighting is gathered for.
#[derive(Clone, Copy, Debug)]
pub(super) struct ActorLightingView {
    pub(super) eye: Vec3,
    view_axes: [Vec3; 3],
    fade_step: i32,
    frame: u32,
    real_time: f32,
}

impl Default for ActorLightingView {
    fn default() -> Self {
        Self::new(Vec3::ZERO, Rotator::default(), 0, 0.0, 0)
    }
}

impl ActorLightingView {
    fn new(eye: Vec3, rotation: Rotator, frame: u32, real_time: f32, fade_step: i32) -> Self {
        // `GMath.ViewCoords / ViewRotation`: right, down and forward.
        let [forward, right, up] = rotation.axes();
        Self {
            eye,
            view_axes: [right, -up, forward],
            fade_step,
            frame,
            real_time,
        }
    }

    /// The frame as the light manager reads it. An actor gathered again in
    /// the same frame does not fade further.
    pub(super) fn frame<'a>(
        &self,
        animation: &'a LightAnimation,
        repeated: bool,
    ) -> ActorLightingFrame<'a> {
        ActorLightingFrame {
            eye: self.eye,
            view_axes: self.view_axes,
            fade_step: if repeated { 0 } else { self.fade_step },
            frame: self.frame,
            real_time: self.real_time,
            animation,
        }
    }
}

impl LoadedScene {
    /// Starts a frame seen from `eye` looking along `rotation`,
    /// `delta_seconds` after the last, and relights the lit actors drawn
    /// this frame. Returns whether any vertex colour changed.
    ///
    /// `drawn` marks the actors the renderer will draw, by index; `None`
    /// relights every actor. `Render.dll` gathers an actor's lights only in
    /// its draw functions (`DrawMesh`, `DrawLodMesh` and the other mesh
    /// paths call `GLightManager->SetupForActor`), so an actor that is not
    /// drawn keeps its light cache unchanged. Its fades resume from there
    /// with one frame's step when it is drawn again, because the step comes
    /// from the frame time, not the time since the actor was last lit.
    /// Actors `Canvas.DrawActor` draws are lit by `light_canvas_actor`.
    pub fn light_actors(
        &mut self,
        eye: Vec3,
        rotation: Rotator,
        delta_seconds: f32,
        drawn: Option<&[bool]>,
    ) -> Result<bool> {
        let view = self.actor_lighting_view;
        self.actor_lighting_view = ActorLightingView::new(
            eye,
            rotation,
            view.frame.wrapping_add(1),
            view.real_time + delta_seconds,
            ActorLightingFrame::fade_step(delta_seconds),
        );
        let mut sprites = vec![false; self.actors.len()];
        for sprite in &self.sprites {
            if let Some(entry) = sprites.get_mut(sprite.actor_index) {
                *entry = true;
            }
        }
        self.refresh_actor_lighting_records(&sprites);
        // An actor's lighting reads only the scene and its own cache, so
        // actors are lit in parallel and applied in order.
        let mut jobs = Vec::new();
        for (actor_index, &sprite) in sprites.iter().enumerate() {
            // `SetupDynamics` skips `bHidden` actors (flag bit 1 at
            // `+0x28`), whose collapsed copies the renderer still keeps.
            if !sprite
                && drawn.is_some_and(|drawn| {
                    !drawn.get(actor_index).copied().unwrap_or(false)
                        || self.hidden_actor_positions.contains_key(&actor_index)
                })
            {
                continue;
            }
            if self.actors[actor_index].render.is_some() {
                jobs.push((
                    actor_index,
                    sprite,
                    self.take_actor_light_memory(actor_index),
                ));
            }
        }
        let lit = jobs
            .into_par_iter()
            .map(|(actor_index, sprite, mut memory)| {
                let relight = self
                    .prepare_actor_relight(actor_index, sprite, &mut memory)
                    .and_then(|relight| {
                        let colors = self.shade_actor_relight(&relight)?;
                        Ok((relight, colors))
                    });
                (actor_index, memory, relight)
            })
            .collect::<Vec<_>>();
        let mut relights = Vec::with_capacity(lit.len());
        for (actor_index, memory, relight) in lit {
            self.keep_actor_light_memory(actor_index, memory);
            relights.push(relight);
        }
        let mut changed = false;
        for (relight, colors) in relights.into_iter().collect::<Result<Vec<_>>>()? {
            changed |= self.apply_actor_relight(relight, colors);
        }
        Ok(changed)
    }

    /// Relights an actor `Canvas.DrawActor` draws this frame. The original
    /// reaches the same light gather through `DrawActor` and `DrawMesh`. A
    /// gather repeated in the same frame does not fade further.
    pub fn light_canvas_actor(&mut self, actor_index: usize) -> Result<()> {
        self.relight_actor_vertices_at(actor_index).map(|_| ())
    }

    /// Points every lighting record at its actor's current vertices, and
    /// drops those of actors that are no longer lit meshes.
    fn refresh_actor_lighting_records(&mut self, sprites: &[bool]) {
        for (actor_index, entry) in self.render.actor_lighting.iter_mut().enumerate() {
            let vertices = self
                .actors
                .get(actor_index)
                .and_then(|actor| actor.render.as_ref())
                .filter(|_| {
                    !sprites[actor_index] && self.actor_states[actor_index].actor.draw_type != 8
                })
                .map(|render| render.vertices.clone());
            match (vertices, &mut *entry) {
                (Some(vertices), Some(lighting)) => lighting.vertices = vertices,
                (None, entry) => *entry = None,
                (Some(_), None) => {}
            }
        }
    }

    /// Keeps the lighting an actor's vertices were shaded with for the
    /// renderer. Returns whether it changed.
    pub(super) fn record_actor_lighting(
        &mut self,
        actor_index: usize,
        vertices: Range<usize>,
        unlit: bool,
        lighting: &ActorVertexLighting,
    ) -> bool {
        let light_actors = lighting
            .slots
            .iter()
            .map(|slot| match slot.key {
                ActorLightKey::Static(export) => self.map_export_actors.get(&export).copied(),
                ActorLightKey::Dynamic(actor) => Some(actor),
            })
            .collect();
        let records = &mut self.render.actor_lighting;
        if records.len() < self.actors.len() {
            records.resize(self.actors.len(), None);
        }
        let record = Some(crate::ActorLighting {
            vertices,
            unlit,
            lighting: lighting.clone(),
            light_actors,
        });
        let changed = records[actor_index] != record;
        records[actor_index] = record;
        changed
    }

    /// Takes what `actor_index`'s light gathers remember out of the scene.
    pub(super) fn take_actor_light_memory(&mut self, actor_index: usize) -> ActorLightMemory {
        ActorLightMemory {
            cache: self.actor_light_caches.remove(&actor_index),
            frame: self.actor_light_frames.get(&actor_index).copied(),
        }
    }

    /// Puts back what [`Self::take_actor_light_memory`] took.
    pub(super) fn keep_actor_light_memory(&mut self, actor_index: usize, memory: ActorLightMemory) {
        if let Some(cache) = memory.cache {
            self.actor_light_caches.insert(actor_index, cache);
        }
        if let Some(frame) = memory.frame {
            self.actor_light_frames.insert(actor_index, frame);
        }
    }

    /// Gathers `actor_index`'s lights for the current frame.
    pub(super) fn gather_actor_lighting(
        &self,
        actor_index: usize,
        memory: &mut ActorLightMemory,
    ) -> openhp1_map::ActorVertexLighting {
        let state = &self.actor_states[actor_index].actor;
        let mut actor = lit_actor(state);
        actor.own_actor = Some(actor_index);
        let id = &self.actors[actor_index].id;
        actor.own_export = (id.package == self.actor_render.map.summary().source.as_ref())
            .then_some(id.export_index);
        let frame = self.actor_lighting_view.frame;
        let repeated = memory.frame.replace(frame) == Some(frame);
        self.actor_render.vertex_lighting.light_actor(
            &self.actor_render.model,
            &actor,
            &self.dynamic_actor_lights,
            memory.cache.get_or_insert_default(),
            &self
                .actor_lighting_view
                .frame(&self.actor_render.light_animation, repeated),
        )
    }

    /// Rebuilds the dynamic lights offered to actor lighting.
    pub(super) fn refresh_dynamic_actor_lights(&mut self) {
        let nodes = &self.actor_render.model.nodes;
        self.dynamic_actor_lights = self
            .dynamic_lights
            .iter()
            .map(|&(actor_index, light)| {
                let state = &self.actor_states[actor_index].actor;
                DynamicActorLight {
                    actor_index,
                    light,
                    line_check: state.static_actor || !state.movable,
                    static_actor: state.static_actor,
                    leaves: bsp_sphere_leaves(nodes, light.location, light.world_radius()),
                }
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::super::dynamic_light::tests::lit_wall_scene;

    /// The lit wall fixture with actor 1 as a four-vertex mesh 40 units in
    /// front of the wall, facing actor 0's light, in a lit zone and leaf.
    fn lit_actor_scene() -> super::LoadedScene {
        let mut scene = lit_wall_scene(false);
        scene.ensure_runtime_actor(1);
        scene.actors[1].render = Some(crate::SceneActorRenderRange {
            vertices: 0..4,
            indices: 0..0,
        });
        scene.actors[1].location = glam::Vec3::new(40.0, 0.0, 0.0);
        scene.actor_states[1].actor.location = glam::Vec3::new(40.0, 0.0, 0.0);
        let model = &mut scene.actor_render.model;
        model.nodes[0].zones = [0, 1];
        model.nodes[0].leaves = [0, 0];
        model.leaves = vec![openhp1_map::ConvexLeaf {
            zone: 1,
            permeating: -1,
            volumetric: -1,
            visible_zones: 0,
        }];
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
        scene
    }

    #[test]
    fn dynamic_lights_light_actors_each_frame_and_leave_when_off() {
        let mut scene = lit_actor_scene();
        let eye = glam::Vec3::new(200.0, 0.0, 0.0);
        let rotation = openhp1_map::Rotator {
            yaw: 32768,
            ..Default::default()
        };
        scene.light_actors(eye, rotation, 1.0 / 60.0, None).unwrap();
        let base = scene.render.mesh.vertex_colors.clone();

        assert!(scene.refresh_dynamic_lights().unwrap());
        // A non-static bMovable light skips the line check.
        assert!(!scene.dynamic_actor_lights[0].line_check);
        assert!(scene.light_actors(eye, rotation, 1.0 / 60.0, None).unwrap());
        let lit = scene.render.mesh.vertex_colors.clone();
        assert!(lit[0].x > base[0].x, "{} <= {}", lit[0], base[0]);
        // An unchanged frame relights to the same colours.
        assert!(!scene.light_actors(eye, rotation, 1.0 / 60.0, None).unwrap());

        scene.actor_states[0].actor.light_type = 0;
        assert!(scene.refresh_dynamic_lights().unwrap());
        scene.light_actors(eye, rotation, 1.0 / 60.0, None).unwrap();
        assert_eq!(scene.render.mesh.vertex_colors, base);
    }

    #[test]
    fn only_drawn_actors_are_relit_and_others_keep_their_cache() {
        let mut scene = lit_actor_scene();
        let eye = glam::Vec3::new(200.0, 0.0, 0.0);
        let rotation = openhp1_map::Rotator {
            yaw: 32768,
            ..Default::default()
        };
        scene.light_actors(eye, rotation, 1.0 / 60.0, None).unwrap();
        let base = scene.render.mesh.vertex_colors.clone();
        let cache = scene.actor_light_caches.get(&1).cloned();
        assert!(scene.refresh_dynamic_lights().unwrap());

        // Not drawn: no gather, so neither colours nor the cache change.
        assert!(
            !scene
                .light_actors(eye, rotation, 1.0 / 60.0, Some(&[true, false]))
                .unwrap()
        );
        assert_eq!(scene.render.mesh.vertex_colors, base);
        assert_eq!(scene.actor_light_caches.get(&1).cloned(), cache);

        // Drawn again, it picks up the dynamic light.
        assert!(
            scene
                .light_actors(eye, rotation, 1.0 / 60.0, Some(&[false, true]))
                .unwrap()
        );
        assert!(scene.render.mesh.vertex_colors[0].x > base[0].x);
    }

    #[test]
    fn an_actor_is_not_lit_by_its_own_light() {
        let mut scene = lit_actor_scene();
        // Make the light itself the lit mesh.
        scene.actors[0].render = scene.actors[1].render.take();
        scene.actors[0].location = glam::Vec3::new(40.0, 0.0, 0.0);
        scene.actor_states[0].actor.location = glam::Vec3::new(40.0, 0.0, 0.0);
        let eye = glam::Vec3::new(200.0, 0.0, 0.0);
        scene
            .light_actors(eye, Default::default(), 1.0 / 60.0, None)
            .unwrap();
        let base = scene.render.mesh.vertex_colors.clone();
        scene.refresh_dynamic_lights().unwrap();
        scene
            .light_actors(eye, Default::default(), 1.0 / 60.0, None)
            .unwrap();
        assert_eq!(scene.render.mesh.vertex_colors, base);
    }
}
