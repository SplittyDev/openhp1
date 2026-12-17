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
        let actors_changed = vertex_lighting_changed && self.relight_actor_vertices()?;
        Ok(realtime_changed || lightmaps_changed || actors_changed)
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
