use openhp1_runtime::DisplayFlag;

use super::*;

impl LoadedScene {
    pub fn sync_weapon_attachments(&mut self, attachments: Vec<WeaponAttachment>) -> Result<bool> {
        let mut changed = false;
        let mut attached_weapons = HashMap::new();
        let mut attachment_transforms = HashMap::new();
        for attachment in &attachments {
            let Some(pawn) = self.actors.get(attachment.pawn) else {
                continue;
            };
            if pawn.hidden || pawn.render.is_none() {
                continue;
            }
            let Some(attachment_transform) = self
                .animations
                .iter()
                .find(|animation| animation.actor_index == attachment.pawn)
                .map(AnimatedActorMesh::attachment)
                .transpose()?
                .flatten()
            else {
                continue;
            };
            let mesh = self
                .attached_weapons
                .get(&attachment.weapon)
                .filter(|mesh| {
                    mesh.export_index == attachment.mesh.export_index
                        && mesh.package.summary().source.as_ref()
                            == attachment.mesh.package.as_ref()
                })
                .cloned()
                .map(Ok)
                .unwrap_or_else(|| self.resolve_runtime_object(&attachment.mesh))?;
            attached_weapons.insert(attachment.weapon, mesh);
            attachment_transforms.insert(attachment.weapon, attachment_transform);
        }
        let removed = self
            .attached_weapons
            .keys()
            .filter(|weapon| !attached_weapons.contains_key(weapon))
            .copied()
            .collect::<Vec<_>>();
        for weapon in removed {
            changed |= self.rebuild_actor_render(weapon, None)?;
        }
        for (&weapon, mesh) in &attached_weapons {
            let unchanged = self
                .attached_weapons
                .get(&weapon)
                .is_some_and(|current| current.id() == mesh.id());
            if !unchanged {
                changed |= self.rebuild_actor_render(weapon, Some(mesh.clone()))?;
            }
        }
        for attachment in attachments {
            let Some(attachment_transform) = attachment_transforms.remove(&attachment.weapon)
            else {
                continue;
            };
            let Some(weapon) = self.actors.get(attachment.weapon) else {
                continue;
            };
            let (Some(render), Some(current), Some(mesh_to_object)) = (
                weapon.render.as_ref().map(|render| render.vertices.clone()),
                weapon.mesh_transform,
                weapon.mesh_to_object,
            ) else {
                continue;
            };
            let desired = attachment_transform
                * Mat4::from_scale(Vec3::splat(attachment.scale))
                * mesh_to_object;
            let delta = desired * current.inverse();
            if self.hidden_actor_positions.contains_key(&attachment.weapon) {
                let positions = self
                    .hidden_actor_positions
                    .get_mut(&attachment.weapon)
                    .context("collapsed attached weapon has no saved render positions")?;
                transform_positions(positions, delta);
                sync_hidden_attachment(
                    &mut self.render.mesh.positions[render.clone()],
                    positions,
                    true,
                );
            } else {
                transform_positions(&mut self.render.mesh.positions[render.clone()], delta);
            }
            transform_normals(&mut self.render.mesh.normals[render], delta);
            self.actors[attachment.weapon].mesh_transform = Some(desired);
            if let Some(animation) = self
                .animations
                .iter_mut()
                .find(|animation| animation.actor_index == attachment.weapon)
            {
                animation.transform = desired;
            }
            changed = true;
        }
        self.attached_weapons = attached_weapons;
        Ok(changed)
    }

    pub fn set_actor_mesh(
        &mut self,
        actor_index: usize,
        mesh: Option<RuntimeObject>,
    ) -> Result<bool> {
        let mesh = mesh
            .as_ref()
            .map(|mesh| self.resolve_runtime_object(mesh))
            .transpose()?;
        let mesh_id = mesh.as_ref().map(SceneObject::id);
        let actor = self
            .actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if actor.mesh == mesh_id {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.mesh = mesh;
        self.actors[actor_index].mesh = mesh_id;
        self.actors[actor_index].mesh_name = self.actor_states[actor_index]
            .actor
            .mesh
            .as_ref()
            .map(SceneObject::name);
        if self.attached_weapons.contains_key(&actor_index) {
            return Ok(false);
        }
        self.rebuild_actor_render(actor_index, None)
    }

    pub fn set_actor_physics(&mut self, actor_index: usize, physics: u8) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let previous = self.actor_states[actor_index].actor.physics;
        if previous == physics {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.physics = physics;
        if (previous == 0) == (physics == 0) {
            return Ok(false);
        }
        self.rebuild_current_actor_render(actor_index)
    }

    /// Updates the `CollisionHeight` that aligns a skeletal mesh with the
    /// bottom of its collision cylinder. HP2's `USkeletalMesh::GetMeshCoords`
    /// (`Engine.dll` `0x10429acb`) reads the live field at actor `+0x1f8`,
    /// so a script `SetCollisionSize` moves the drawn mesh immediately.
    pub fn set_actor_collision_height(&mut self, actor_index: usize, height: f32) -> Result<bool> {
        ensure!(height.is_finite(), "actor collision height is not finite");
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if self.actor_states[actor_index].actor.collision_height == height {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.collision_height = height;
        self.rebuild_current_actor_render(actor_index)
    }

    pub fn set_actor_draw_scale(&mut self, actor_index: usize, draw_scale: f32) -> Result<bool> {
        ensure!(draw_scale.is_finite(), "actor draw scale is not finite");
        let actor = self
            .actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let previous = actor.draw_scale;
        if previous == draw_scale {
            return Ok(false);
        }
        let render = actor.render.as_ref().map(|render| render.vertices.clone());
        let mesh_transform = actor.mesh_transform;
        let mesh_to_object = actor.mesh_to_object;
        let actor_location = actor.location;
        let actor_from_world = (Mat4::from_translation(actor.location + actor.pre_pivot)
            * rotation_matrix(actor.rotation))
        .inverse();
        self.actors[actor_index].draw_scale = draw_scale;
        self.actor_states[actor_index].actor.draw_scale = draw_scale;
        let (dynamic_light_radius, dynamic_admission_radius) = corona_dynamic_light_radii(
            &self.actor_states[actor_index].actor,
            self.actor_states[actor_index].is_light,
        )
        .unzip();
        let mut corona_changed = false;
        for corona in self
            .render
            .coronas
            .iter_mut()
            .filter(|corona| corona.actor_index == actor_index)
        {
            corona_changed = true;
            corona.draw_scale = draw_scale;
            corona.dynamic_light_radius = dynamic_light_radius;
            corona.dynamic_admission_radius = dynamic_admission_radius;
            corona.dynamic_leaves = dynamic_light_radius.map_or_else(Vec::new, |radius| {
                bsp_sphere_leaves(&self.actor_render.model.nodes, actor_location, radius)
            });
        }

        if self.attached_weapons.contains_key(&actor_index) || render.is_none() {
            return Ok(corona_changed);
        }
        // `Fatness` pushes vertices a fixed world distance after scaling, so a
        // fattened actor is rebuilt rather than rescaled.
        if previous == 0.0 || self.actor_states[actor_index].actor.fatness != 128 {
            return Ok(self.rebuild_current_actor_render(actor_index)? || corona_changed);
        }
        let ratio = draw_scale / previous;
        if let Some(sprite) = self
            .sprites
            .iter_mut()
            .find(|sprite| sprite.actor_index == actor_index)
        {
            sprite.half_size *= ratio;
            let actor = &self.actors[actor_index];
            let positions = sprite_positions(
                actor.location + actor.pre_pivot,
                sprite.half_size,
                self.particle_view_rotation,
            );
            let vertices = render.expect("checked above");
            if let Some(hidden) = self.hidden_actor_positions.get_mut(&actor_index) {
                hidden.copy_from_slice(&positions);
            } else {
                self.render.mesh.positions[vertices].copy_from_slice(&positions);
            }
            return Ok(true);
        }

        let (Some(vertices), Some(current), Some(mesh_to_object)) =
            (render, mesh_transform, mesh_to_object)
        else {
            return Ok(corona_changed);
        };
        let world_pivot = (current * mesh_to_object.inverse()).transform_point3(Vec3::ZERO);
        ensure!(
            world_pivot.is_finite(),
            "actor draw scale has a non-invertible mesh transform"
        );
        let transform = Mat4::from_translation(world_pivot)
            * Mat4::from_scale(Vec3::splat(ratio))
            * Mat4::from_translation(-world_pivot);
        if let Some(hidden) = self.hidden_actor_positions.get_mut(&actor_index) {
            transform_positions(hidden, transform);
        } else {
            transform_positions(&mut self.render.mesh.positions[vertices.clone()], transform);
        }
        self.actors[actor_index].mesh_transform = Some(transform * current);
        // `DrawLodMesh` derives normals from the drawn positions, whose scale
        // the padded normalization depends on (see `drawn_corner_normals`).
        let mesh = self.actors[actor_index]
            .mesh
            .as_ref()
            .and_then(|mesh| self.actor_render.mesh_cache.get(mesh))
            .and_then(Option::as_ref)
            .filter(|mesh| mesh.animation_faces().len().checked_mul(3) == Some(vertices.len()));
        if let Some(mesh) = mesh {
            let corners = self
                .hidden_actor_positions
                .get(&actor_index)
                .map(Vec::as_slice)
                .unwrap_or(&self.render.mesh.positions[vertices.clone()]);
            let normals = super::drawn_corner_normals(mesh, corners, transform * current);
            self.render.mesh.normals[vertices].copy_from_slice(&normals);
        } else if ratio < 0.0 {
            for normal in &mut self.render.mesh.normals[vertices] {
                *normal = -*normal;
            }
        }
        let local_pivot = actor_from_world.transform_point3(world_pivot);
        if let Some(bounds) = self.actors[actor_index].visual_bounds {
            self.actors[actor_index].visual_bounds =
                Some(scale_bounds_about(bounds, local_pivot, ratio));
        }
        if let Some(animation) = self
            .animations
            .iter_mut()
            .find(|animation| animation.actor_index == actor_index)
        {
            animation.transform = transform * animation.transform;
            animation.root_motion_position *= ratio;
            super::transform_animation_pose_positions(
                &mut animation.bone_positions,
                animation.tween_from.as_deref_mut(),
                animation.tween_bone_positions_from.as_deref_mut(),
                transform,
            );
        }
        self.relight_actor_vertices_at(actor_index)?;
        Ok(true)
    }

    pub fn set_actor_style(&mut self, actor_index: usize, style: u8) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if self.actor_states[actor_index].actor.style == style {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.style = style;
        self.rebuild_current_actor_render(actor_index)
    }

    /// Projects a runtime `Fatness` change, which moves every mesh vertex
    /// along its normal (see `fatness_offset`).
    pub fn set_actor_fatness(&mut self, actor_index: usize, fatness: u8) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if self.actor_states[actor_index].actor.fatness == fatness {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.fatness = fatness;
        self.rebuild_current_actor_render(actor_index)
    }

    /// Projects a runtime change to an actor display flag. `bUnlit`,
    /// `bNoSmooth` and `bMeshEnviroMap` select the actor's draw flags and
    /// environment texture, so they rebuild its render; `bCorona` gates its
    /// corona.
    pub fn set_actor_display_flag(
        &mut self,
        actor_index: usize,
        flag: DisplayFlag,
        value: bool,
    ) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let state = &mut self.actor_states[actor_index].actor;
        let field = match flag {
            DisplayFlag::Unlit => &mut state.unlit,
            DisplayFlag::NoSmooth => &mut state.no_smooth,
            DisplayFlag::MeshEnvironmentMap => &mut state.mesh_environment_map,
            DisplayFlag::Corona => &mut state.corona,
        };
        if *field == value {
            return Ok(false);
        }
        *field = value;
        if flag == DisplayFlag::Corona {
            return Ok(self.refresh_actor_corona(actor_index));
        }
        self.rebuild_current_actor_render(actor_index)
    }

    pub fn set_actor_scale_glow(&mut self, actor_index: usize, scale_glow: f32) -> Result<bool> {
        ensure!(scale_glow.is_finite(), "actor scale glow is not finite");
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if self.actor_states[actor_index].actor.scale_glow == scale_glow {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.scale_glow = scale_glow;
        self.relight_actor_vertices_at(actor_index)
    }

    pub fn set_actor_skin(
        &mut self,
        actor_index: usize,
        skin: Option<RuntimeObject>,
    ) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let skin = skin
            .as_ref()
            .map(|skin| self.resolve_runtime_object(skin))
            .transpose()?;
        let previous = self.actor_states[actor_index]
            .actor
            .skin
            .as_ref()
            .map(SceneObject::id);
        let current = skin.as_ref().map(SceneObject::id);
        if previous == current {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.skin = skin;
        let corona_changed = self.refresh_actor_corona(actor_index);
        Ok(self.rebuild_current_actor_render(actor_index)? || corona_changed)
    }

    /// Applies a runtime `Actor.MultiSkins` change. Mesh material slots draw
    /// their `MultiSkins` entry first, as they do for map-placed actors.
    pub fn set_actor_multi_skins(
        &mut self,
        actor_index: usize,
        multi_skins: Vec<Option<RuntimeObject>>,
    ) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let multi_skins = multi_skins
            .iter()
            .map(|skin| {
                skin.as_ref()
                    .map(|skin| self.resolve_runtime_object(skin))
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        let ids = |skins: &[Option<SceneObject>]| {
            skins
                .iter()
                .map(|skin| skin.as_ref().map(SceneObject::id))
                .collect::<Vec<_>>()
        };
        if ids(&self.actor_states[actor_index].actor.multi_skins) == ids(&multi_skins) {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.multi_skins = multi_skins;
        self.rebuild_current_actor_render(actor_index)
    }

    /// Applies a runtime `Actor.Texture` change. Sprites draw the actor's
    /// current `Texture`, which is also a mesh's environment map.
    pub fn set_actor_texture(
        &mut self,
        actor_index: usize,
        texture: Option<RuntimeObject>,
    ) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let texture = texture
            .as_ref()
            .map(|texture| self.resolve_runtime_object(texture))
            .transpose()?;
        let previous = self.actor_states[actor_index]
            .actor
            .texture
            .as_ref()
            .map(SceneObject::id);
        let current = texture.as_ref().map(SceneObject::id);
        if previous == current {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.texture = texture;
        let corona_changed = self.refresh_actor_corona(actor_index);
        Ok(self.rebuild_current_actor_render(actor_index)? || corona_changed)
    }

    pub(super) fn refresh_actor_corona(&mut self, actor_index: usize) -> bool {
        let previous = self
            .render
            .coronas
            .iter()
            .find(|corona| corona.actor_index == actor_index)
            .cloned();
        self.render
            .coronas
            .retain(|corona| corona.actor_index != actor_index);
        let state = self.actor_states[actor_index].actor.clone();
        append_scene_actor_corona(
            &mut self.actor_render,
            actor_index,
            &state,
            self.actor_states[actor_index].is_light,
            &mut self.render.textures,
            &mut self.render.coronas,
            &mut self.water_animations,
        );
        let actor_indices = self
            .actors
            .iter()
            .enumerate()
            .filter(|(_, actor)| {
                actor.id.package == self.actor_render.map.summary().source.as_ref()
            })
            .map(|(index, actor)| (actor.id.export_index, index))
            .collect::<HashMap<_, _>>();
        assign_static_corona_leaves(
            &self.actor_render.model,
            &actor_indices,
            &mut self.render.coronas,
        );
        previous
            != self
                .render
                .coronas
                .iter()
                .find(|corona| corona.actor_index == actor_index)
                .cloned()
    }

    pub fn set_actor_skeletal_animation(
        &mut self,
        actor_index: usize,
        animation: Option<RuntimeObject>,
    ) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let animation = animation
            .as_ref()
            .map(|animation| self.resolve_runtime_object(animation))
            .transpose()?;
        let previous = self.actor_states[actor_index]
            .actor
            .skeletal_animation
            .as_ref()
            .map(SceneObject::id);
        let current = animation.as_ref().map(SceneObject::id);
        if previous == current {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.skeletal_animation = animation;
        self.rebuild_current_actor_render(actor_index)
    }

    pub fn set_actor_ambient_glow(&mut self, actor_index: usize, ambient_glow: u8) -> Result<bool> {
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if self.actor_states[actor_index].actor.ambient_glow == ambient_glow {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.ambient_glow = ambient_glow;
        self.relight_actor_vertices_at(actor_index)
    }

    pub fn set_actor_opacity(&mut self, actor_index: usize, opacity: f32) -> Result<bool> {
        ensure!(opacity.is_finite(), "actor opacity is not finite");
        self.actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let previous = self.actor_states[actor_index].actor.opacity;
        if previous == opacity {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.opacity = opacity;
        if (previous < 1.0) != (opacity < 1.0) {
            return self.rebuild_current_actor_render(actor_index);
        }
        let Some(vertices) = self.actors[actor_index]
            .render
            .as_ref()
            .map(|render| render.vertices.clone())
        else {
            return Ok(false);
        };
        ensure!(
            vertices.end <= self.render.mesh.vertex_surfaces.len(),
            "actor render range is outside the scene mesh"
        );
        let opacity = opacity.clamp(0.0, 1.0);
        let mut changed = false;
        for vertex in vertices {
            let surface = self.render.mesh.vertex_surfaces[vertex];
            let material = self
                .render
                .surface_materials
                .get_mut(surface)
                .context("actor vertex refers to a missing material")?;
            if material.opacity != opacity {
                material.opacity = opacity;
                changed = true;
            }
        }
        Ok(changed)
    }

    pub(super) fn relight_actor_vertices_at(&mut self, actor_index: usize) -> Result<bool> {
        let sprite = self
            .sprites
            .iter()
            .any(|sprite| sprite.actor_index == actor_index);
        let mut memory = self.take_actor_light_memory(actor_index);
        let relight = self.prepare_actor_relight(actor_index, sprite, &mut memory);
        self.keep_actor_light_memory(actor_index, memory);
        let relight = relight?;
        let colors = self.shade_actor_relight(&relight)?;
        Ok(self.apply_actor_relight(relight, colors))
    }

    /// Gathers `actor_index`'s lights for this frame. `sprite` says whether
    /// the actor draws as a sprite. Gathering advances the light fades in
    /// `memory` and changes nothing else.
    pub(super) fn prepare_actor_relight(
        &self,
        actor_index: usize,
        sprite: bool,
        memory: &mut ActorLightMemory,
    ) -> Result<ActorRelight> {
        let state = &self.actor_states[actor_index].actor;
        let Some(vertices) = self.actors[actor_index]
            .render
            .as_ref()
            .map(|render| render.vertices.clone())
        else {
            return Ok(ActorRelight::Unchanged);
        };
        ensure!(
            vertices.start <= vertices.end
                && vertices.end <= self.render.mesh.positions.len()
                && vertices.end <= self.render.mesh.normals.len()
                && vertices.end <= self.render.mesh.vertex_colors.len(),
            "actor render range is outside the scene mesh"
        );
        if sprite {
            return Ok(ActorRelight::Fill {
                vertices,
                color: Vec3::splat(state.scale_glow.clamp(0.0, 1.0)),
            });
        }
        if state.draw_type == 8 {
            return Ok(ActorRelight::Unchanged);
        }

        let Some(center) = self.actor_lighting_center(actor_index)? else {
            return Ok(ActorRelight::Unchanged);
        };
        let lighting = self.gather_actor_lighting(actor_index, memory);
        let actor_unlit = self.actor_states[actor_index].actor.unlit
            || self.actor_render.model.zone_at(center) == 0;
        Ok(ActorRelight::Shade {
            actor_index,
            vertices,
            lighting,
            actor_unlit,
        })
    }

    /// Shades a prepared actor's vertices without changing the scene, so
    /// actors can be shaded in parallel. Returns no colours for an actor
    /// that is not shaded vertex by vertex.
    pub(super) fn shade_actor_relight(&self, relight: &ActorRelight) -> Result<Vec<Vec3>> {
        let ActorRelight::Shade {
            actor_index,
            vertices,
            lighting,
            actor_unlit,
        } = relight
        else {
            return Ok(Vec::new());
        };
        let positions = self
            .hidden_actor_positions
            .get(actor_index)
            .map(Vec::as_slice)
            .unwrap_or(&self.render.mesh.positions[vertices.clone()]);
        let mut colors = Vec::with_capacity(positions.len());
        for (offset, &position) in positions.iter().enumerate() {
            let destination = vertices.start + offset;
            let surface = self.render.mesh.vertex_surfaces[destination];
            let unlit = *actor_unlit
                || self
                    .render
                    .surface_materials
                    .get(surface)
                    .context("actor vertex refers to a missing material")?
                    .unlit;
            colors.push(lighting.color(position, self.render.mesh.normals[destination], unlit));
        }
        Ok(colors)
    }

    /// Writes a shaded actor's colours and hands its lighting to its
    /// animation. Returns whether any vertex colour changed.
    pub(super) fn apply_actor_relight(&mut self, relight: ActorRelight, colors: Vec<Vec3>) -> bool {
        match relight {
            ActorRelight::Unchanged => false,
            ActorRelight::Fill { vertices, color } => {
                let target = &mut self.render.mesh.vertex_colors[vertices];
                let changed = target.iter().any(|&existing| existing != color);
                target.fill(color);
                changed
            }
            ActorRelight::Shade {
                actor_index,
                vertices,
                lighting,
                actor_unlit,
            } => {
                let target = &mut self.render.mesh.vertex_colors
                    [vertices.start..vertices.start + colors.len()];
                let mut changed = target != colors.as_slice();
                target.copy_from_slice(&colors);
                changed |=
                    self.record_actor_lighting(actor_index, vertices, actor_unlit, &lighting);
                if let Some(animation) = self
                    .animations
                    .iter_mut()
                    .find(|animation| animation.actor_index == actor_index)
                {
                    animation.lighting = lighting;
                    animation.unlit = actor_unlit;
                }
                changed
            }
        }
    }

    /// The centre of a lit mesh actor's posed vertices, where its lighting
    /// is evaluated, or `None` when it has no vertices. The caller has
    /// already excluded sprites and `DT_None` actors.
    fn actor_lighting_center(&self, actor_index: usize) -> Result<Option<Vec3>> {
        let Some(vertices) = self.actors[actor_index]
            .render
            .as_ref()
            .map(|render| render.vertices.clone())
        else {
            return Ok(None);
        };
        ensure!(
            vertices.start <= vertices.end && vertices.end <= self.render.mesh.positions.len(),
            "actor render range is outside the scene mesh"
        );
        let positions = self
            .hidden_actor_positions
            .get(&actor_index)
            .map(Vec::as_slice)
            .unwrap_or(&self.render.mesh.positions[vertices.clone()]);
        ensure!(
            positions.len() == vertices.len(),
            "hidden actor position count differs from its render range"
        );
        let Some(&first) = positions.first() else {
            return Ok(None);
        };
        let (minimum, maximum) = positions
            .iter()
            .copied()
            .fold((first, first), |(minimum, maximum), position| {
                (minimum.min(position), maximum.max(position))
            });
        Ok(Some((minimum + maximum) * 0.5))
    }

    pub(super) fn rebuild_current_actor_render(&mut self, actor_index: usize) -> Result<bool> {
        if self.actors[actor_index].draw_type == 8 {
            return Ok(false);
        }
        let mesh_override = self.attached_weapons.get(&actor_index).cloned();
        self.rebuild_actor_render(actor_index, mesh_override)
    }

    /// Decodes a texture a Canvas native drew, as RGBA at its authored size.
    /// `masked` makes palette index zero transparent.
    pub fn canvas_texture_image(
        &mut self,
        texture: &RuntimeObject,
        masked: bool,
    ) -> Result<TextureImage> {
        let object = self.resolve_runtime_object(texture)?;
        let resolved = ResolvedObject {
            package: object.package,
            export_index: object.export_index,
        };
        let decoded = decode_texture(&mut self.actor_render.packages, &resolved, false)?;
        if let Some(image) = decoded.override_image {
            return Ok(image);
        }
        authored_texture_image(&decoded.texture, &decoded.palette, masked)
    }

    fn resolve_runtime_object(&mut self, object: &RuntimeObject) -> Result<SceneObject> {
        let package = self
            .actor_render
            .packages
            .load_path(Path::new(object.package.as_ref()))?;
        ensure!(
            object.export_index < package.summary().exports.len(),
            "runtime object export {} is outside package {}",
            object.export_index,
            package.summary().source
        );
        Ok(SceneObject {
            package,
            export_index: object.export_index,
        })
    }

    fn rebuild_actor_render(
        &mut self,
        actor_index: usize,
        mesh_override: Option<SceneObject>,
    ) -> Result<bool> {
        let actor = self
            .actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let old_render = actor.render.clone();
        let render = actor.render.as_ref().map(|render| render.vertices.clone());
        if let Some(vertices) = &render {
            ensure!(
                vertices.start <= vertices.end && vertices.end <= self.render.mesh.positions.len(),
                "actor render range is outside the scene mesh"
            );
        }
        let playback = actor.animation.as_ref().and_then(|_| {
            self.animations
                .iter()
                .find(|animation| animation.actor_index == actor_index)
                .map(AnimationPlayback::from)
        });
        // The channel array is native actor state: a display rebuild
        // replaces the rendered mesh but keeps the owner's channels.
        let channels = self
            .animations
            .iter()
            .find(|animation| animation.actor_index == actor_index)
            .map(SavedAnimationChannels::from);
        let mut state = self.actor_states[actor_index].actor.clone();
        if let Some(mesh) = mesh_override {
            state.draw_type = 2;
            state.mesh = Some(mesh);
        }
        if let Some(playback) = &playback {
            state.anim_sequence = Some(playback.sequence.clone());
            state.anim_frame = playback.phase;
            state.anim_rate = playback.rate;
        }

        self.hidden_actor_positions.remove(&actor_index);
        self.animations
            .retain(|animation| animation.actor_index != actor_index);
        self.sprites
            .retain(|sprite| sprite.actor_index != actor_index);
        let mut changed = render.is_some();
        if let Some(vertices) = render {
            changed |= collapse_positions(&mut self.render.mesh.positions[vertices]);
        }
        if let Some(old_render) = &old_render {
            self.free_actor_geometry(actor_index, old_render);
        }
        let mark =
            geometry_reuse::GeometryMark::new(&self.render.mesh, &self.render.surface_materials);
        {
            let actor = &mut self.actors[actor_index];
            actor.render = None;
            actor.animation = None;
            actor.mesh_transform = None;
            actor.mesh_to_object = None;
            actor.visual_bounds = None;
            append_scene_actor_render(
                &mut self.actor_render,
                actor,
                &state,
                actor_index,
                &mut self.render.mesh,
                &mut self.render.textures,
                &mut self.render.surface_materials,
                &mut self.animations,
                &mut self.sprites,
                &mut self.water_animations,
            );
            changed |= actor.render.is_some();
        }
        if let Some(render) = self.actors[actor_index].render.take() {
            let render = self.place_actor_geometry(actor_index, &mark, render);
            self.actors[actor_index].render = Some(render);
        }
        self.render
            .actor_submissions
            .retain(|submission| submission.actor_index != actor_index);
        if let Some(render) = &self.actors[actor_index].render {
            self.render.actor_submissions.push(crate::ActorSubmission {
                actor_index,
                indices: render.indices.clone(),
                translucent_pass: state.style == 3 || state.opacity < 1.0,
            });
            self.render
                .actor_submissions
                .sort_by_key(|submission| submission.actor_index);
        }
        if let Some(channels) = channels
            && let Some(animation) = self
                .animations
                .iter_mut()
                .find(|animation| animation.actor_index == actor_index)
        {
            channels.restore(animation);
        }
        if let Some(playback) = playback {
            playback.restore(
                self.animations
                    .iter_mut()
                    .find(|animation| animation.actor_index == actor_index),
                self.actors[actor_index].animation.as_mut(),
            );
        }
        if self.actors[actor_index].render.is_some()
            && (self.actors[actor_index].hidden || self.actors[actor_index].draw_type == 0)
        {
            self.sync_actor_render_visibility(actor_index)?;
        }
        self.actor_meshes = self
            .actors
            .iter()
            .filter(|actor| actor.render.is_some())
            .count();
        self.animated_actor_meshes = self
            .actors
            .iter()
            .filter(|actor| actor.animation.is_some())
            .count();
        // Rebuilt geometry is lit without the actor's light cache until the
        // frame's `light_actors` pass relights it.
        // ponytail: authored display transitions append replacement geometry and
        // collapse the old range; compact only if a shipped trace shows churn.
        Ok(changed)
    }

    pub fn set_actor_draw_type(&mut self, actor_index: usize, draw_type: u8) -> Result<bool> {
        let actor = self
            .actors
            .get_mut(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if actor.draw_type == draw_type {
            return Ok(false);
        }
        actor.draw_type = draw_type;
        self.actor_states[actor_index].actor.draw_type = draw_type;
        if draw_type == 0 {
            return self.sync_actor_render_visibility(actor_index);
        }
        self.rebuild_current_actor_render(actor_index)
    }
}

struct AnimationPlayback {
    sequence: String,
    phase: f32,
    rate: f32,
    playing: bool,
    looping: bool,
    root_motion: bool,
    root_motion_position: Vec3,
}

impl From<&AnimatedActorMesh> for AnimationPlayback {
    fn from(animation: &AnimatedActorMesh) -> Self {
        Self {
            sequence: animation.sequences()[animation.sequence].name.clone(),
            phase: animation.phase,
            rate: animation.rate,
            playing: animation.playing,
            looping: animation.looping,
            root_motion: animation.root_motion,
            root_motion_position: animation.root_motion_position,
        }
    }
}

impl AnimationPlayback {
    fn restore(
        self,
        animation: Option<&mut AnimatedActorMesh>,
        actor: Option<&mut SceneActorAnimation>,
    ) {
        let Some(animation) = animation else {
            return;
        };
        let Some(sequence) = animation
            .sequences()
            .iter()
            .position(|sequence| sequence.name.eq_ignore_ascii_case(&self.sequence))
        else {
            return;
        };
        animation.sequence = sequence;
        animation.phase = self.phase;
        animation.rate = self.rate;
        animation.playing = self.playing;
        animation.looping = self.looping;
        animation.root_motion = self.root_motion;
        animation.root_motion_position = self.root_motion_position;
        // ponytail: a display rebuild preserves the sampled sequence but ends an
        // in-flight tween; retain transformed tween vertices if a shipped trace
        // ever changes display properties during a tween.
        animation.tween_from = None;
        animation.tween_bone_positions_from = None;
        if let Some(actor) = actor {
            actor.sequence = self.sequence;
            actor.phase = self.phase;
            actor.rate = self.rate;
            actor.frame_count = animation.sequences()[sequence].frame_count;
        }
    }
}

/// An owner's animation channels across a display rebuild, with each
/// channel's sequence by name so a replacement mesh resolves it again.
struct SavedAnimationChannels(Vec<(AnimationChannelState, Option<String>)>);

impl From<&AnimatedActorMesh> for SavedAnimationChannels {
    fn from(animation: &AnimatedActorMesh) -> Self {
        let sequences = animation.sequences();
        Self(
            animation
                .channels
                .iter()
                .map(|channel| {
                    let name = channel
                        .sequence
                        .and_then(|sequence| sequences.get(sequence))
                        .map(|sequence| sequence.name.clone());
                    (
                        AnimationChannelState {
                            actor_index: channel.actor_index,
                            root_bone: channel.root_bone,
                            sequence: channel.sequence,
                            phase: channel.phase,
                            rate: channel.rate,
                            playing: channel.playing,
                            looping: channel.looping,
                        },
                        name,
                    )
                })
                .collect(),
        )
    }
}

impl SavedAnimationChannels {
    fn restore(self, animation: &mut AnimatedActorMesh) {
        animation.channels = self
            .0
            .into_iter()
            .map(|(mut channel, name)| {
                channel.sequence = name.and_then(|name| {
                    animation
                        .sequences()
                        .iter()
                        .position(|sequence| sequence.name.eq_ignore_ascii_case(&name))
                });
                if channel.sequence.is_none() {
                    channel.playing = false;
                    channel.rate = 0.0;
                }
                channel
            })
            .collect();
    }
}
