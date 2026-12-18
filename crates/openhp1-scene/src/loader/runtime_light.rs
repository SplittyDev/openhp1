use openhp1_runtime::LightProperty;

use super::*;

impl LoadedScene {
    pub fn set_light_brightness(
        &mut self,
        actor_index: usize,
        light_brightness: u8,
    ) -> Result<bool> {
        let actor = self
            .actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        if self.actor_states[actor_index].actor.light_brightness == light_brightness {
            return Ok(false);
        }
        self.actor_states[actor_index].actor.light_brightness = light_brightness;
        let realtime_changed = self
            .render
            .set_light_brightness(actor_index, light_brightness);
        if !self.actor_states[actor_index].is_light
            || actor.id.package != self.actor_render.map.summary().source.as_ref()
        {
            return Ok(realtime_changed);
        }

        let light_export = actor.id.export_index;
        let vertex_lighting_changed = self
            .actor_render
            .vertex_lighting
            .set_light_brightness(light_export, light_brightness);
        self.actor_render
            .light_brightnesses
            .insert(light_export, light_brightness);
        let lightmaps_changed = self.relight_lightmaps_using(light_export)?;
        let actors_changed = vertex_lighting_changed && self.relight_actor_vertices()?;
        Ok(realtime_changed || lightmaps_changed || actors_changed)
    }

    /// Projects a runtime `LightType` change. Zero turns the light off.
    pub fn set_light_type(&mut self, actor_index: usize, light_type: u8) -> Result<bool> {
        let actor = self
            .actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?;
        let state = &mut self.actor_states[actor_index].actor;
        if state.light_type == light_type && state.light.light_type == light_type {
            return Ok(false);
        }
        state.light_type = light_type;
        state.light.light_type = light_type;
        let realtime_changed = self.render.set_light_type(actor_index, light_type);
        if actor.id.package != self.actor_render.map.summary().source.as_ref() {
            return Ok(realtime_changed);
        }
        let light_export = actor.id.export_index;
        let Some(light) = self.actor_render.lights.get_mut(&light_export) else {
            return Ok(realtime_changed);
        };
        light.light_type = light_type;
        let vertex_lighting_changed = self
            .actor_render
            .vertex_lighting
            .set_light_type(light_export, light_type);
        let lightmaps_changed = self.relight_lightmaps_using(light_export)?;
        let actors_changed = vertex_lighting_changed && self.relight_actor_vertices()?;
        Ok(realtime_changed || lightmaps_changed || actors_changed)
    }

    /// Projects a runtime change to one of the byte light properties that
    /// [`LightProperty`] names. Lightmaps, actor vertex lighting, Modern light
    /// records and the corona all follow, as for `LightBrightness`.
    pub fn set_light_property(
        &mut self,
        actor_index: usize,
        property: LightProperty,
        value: u8,
    ) -> Result<bool> {
        let actor_id = self
            .actors
            .get(actor_index)
            .context("runtime refers to a missing scene actor")?
            .id
            .clone();
        let state = &mut self.actor_states[actor_index].actor;
        let (field, light_field) = match property {
            LightProperty::Effect => (None, &mut state.light.effect),
            LightProperty::Hue => (Some(&mut state.light_hue), &mut state.light.hue),
            LightProperty::Saturation => (
                Some(&mut state.light_saturation),
                &mut state.light.saturation,
            ),
            LightProperty::Radius => (Some(&mut state.light_radius), &mut state.light.radius),
            LightProperty::RadiusInner => (None, &mut state.light.radius_inner),
            LightProperty::Cone => (None, &mut state.light.cone),
            LightProperty::VolumeBrightness => (None, &mut state.light.volume_brightness),
        };
        if *light_field == value && field.as_deref().is_none_or(|field| *field == value) {
            return Ok(false);
        }
        *light_field = value;
        if let Some(field) = field {
            *field = value;
        }
        let light = state.light;
        let brightness = state.light_brightness;
        let realtime_changed = self.render.set_light_properties(actor_index, &light);
        let corona_changed = self.refresh_actor_corona(actor_index);
        if !self.actor_states[actor_index].is_light
            || actor_id.package != self.actor_render.map.summary().source.as_ref()
        {
            return Ok(realtime_changed || corona_changed);
        }
        let light_export = actor_id.export_index;
        let Some(authored) = self.actor_render.lights.get_mut(&light_export) else {
            return Ok(realtime_changed || corona_changed);
        };
        match property {
            LightProperty::Effect => authored.effect = value,
            LightProperty::Hue => authored.hue = value,
            LightProperty::Saturation => authored.saturation = value,
            LightProperty::Radius => authored.radius = value,
            LightProperty::RadiusInner => authored.radius_inner = value,
            LightProperty::Cone => authored.cone = value,
            LightProperty::VolumeBrightness => authored.volume_brightness = value,
        }
        let authored = *authored;
        let vertex_lighting_changed = self.actor_render.vertex_lighting.set_light_properties(
            light_export,
            &authored,
            brightness,
        );
        let lightmaps_changed = self.relight_lightmaps_using(light_export)?;
        let actors_changed = vertex_lighting_changed && self.relight_actor_vertices()?;
        Ok(realtime_changed || corona_changed || lightmaps_changed || actors_changed)
    }

    /// Rebuilds the world and mover light maps whose light list names
    /// `light_export`.
    fn relight_lightmaps_using(&mut self, light_export: usize) -> Result<bool> {
        let lightmaps = self.actor_render.model.relight_lightmaps(
            &self.actor_render.map,
            light_export,
            &self.actor_render.lights,
            &self.actor_render.light_brightnesses,
        )?;
        let mut lightmaps_changed = false;
        for (index, image) in lightmaps {
            let destination = self
                .render
                .lightmaps
                .get_mut(index)
                .context("relit image refers to a missing scene lightmap")?;
            if *destination == image {
                continue;
            }
            *destination = image;
            if !self.changed_lightmaps.contains(&index) {
                self.changed_lightmaps.push(index);
            }
            lightmaps_changed = true;
        }
        let world_lightmaps = self.actor_render.model.light_maps.len();
        for (offset, lightmap) in self.actor_render.brush_lightmaps.iter().enumerate() {
            if !lightmap
                .model
                .lightmap_uses_light(lightmap.lightmap, light_export)?
            {
                continue;
            }
            let image = lightmap
                .model
                .brush_lightmap(
                    &self.actor_render.map,
                    &self.actor_render.model,
                    lightmap.lightmap,
                    lightmap.frame,
                    lightmap.center,
                    &self.actor_render.lights,
                    &self.actor_render.light_brightnesses,
                )?
                .image;
            let index = world_lightmaps + offset;
            let destination = self
                .render
                .lightmaps
                .get_mut(index)
                .context("relit mover image refers to a missing scene lightmap")?;
            if *destination == image {
                continue;
            }
            *destination = image;
            if !self.changed_lightmaps.contains(&index) {
                self.changed_lightmaps.push(index);
            }
            lightmaps_changed = true;
        }
        Ok(lightmaps_changed)
    }

    pub fn take_changed_lightmaps(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.changed_lightmaps)
    }

    fn relight_actor_vertices(&mut self) -> Result<bool> {
        let mut changed = false;
        for actor_index in 0..self.actors.len() {
            changed |= self.relight_actor_vertices_at(actor_index)?;
        }
        Ok(changed)
    }
}
