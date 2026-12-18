//! `DT_SpriteAnimOnce` sprites, whose frame follows the actor's `LifeSpan`.

use super::*;

impl LoadedScene {
    /// The actors drawn as `DT_SpriteAnimOnce` sprites with an animated
    /// texture, whose frame follows their `LifeSpan`.
    pub fn life_span_sprite_actors(&self) -> Vec<usize> {
        self.sprites
            .iter()
            .filter(|sprite| sprite.life_span_frames.is_some())
            .map(|sprite| sprite.actor_index)
            .collect()
    }

    /// Shows the frame `Render.dll` draws for an actor with `life_span` of its
    /// class's `default_life_span` left. Returns whether the frame changed.
    pub fn set_sprite_life_span(
        &mut self,
        actor_index: usize,
        life_span: f32,
        default_life_span: f32,
    ) -> Result<bool> {
        let Some((surface, frames)) = self
            .sprites
            .iter()
            .find(|sprite| sprite.actor_index == actor_index)
            .and_then(|sprite| sprite.life_span_frames.as_ref())
        else {
            return Ok(false);
        };
        let texture = frames[life_span_frame(frames.len(), life_span, default_life_span)];
        let material = self
            .render
            .surface_materials
            .get_mut(*surface)
            .context("sprite refers to a missing surface material")?;
        if material.texture == Some(texture) {
            return Ok(false);
        }
        material.texture = Some(texture);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::life_span_frame;

    #[test]
    fn spent_life_span_picks_the_frame() {
        // A fresh actor shows the first frame, and the last half frame of
        // life shows the last.
        assert_eq!(life_span_frame(4, 2.0, 2.0), 0);
        assert_eq!(life_span_frame(4, 1.0, 2.0), 2);
        assert_eq!(life_span_frame(4, 0.0, 2.0), 3);
        // n * spent - 0.5 rounds half to even: 1.5 -> 2, 0.5 -> 0.
        assert_eq!(life_span_frame(4, 1.0, 2.0), 2);
        assert_eq!(life_span_frame(2, 1.0, 2.0), 0);
        assert_eq!(life_span_frame(4, 0.75, 2.0), 2);
        // Over-long, negative and undefined fractions clamp.
        assert_eq!(life_span_frame(4, 3.0, 2.0), 0);
        assert_eq!(life_span_frame(4, -1.0, 2.0), 3);
        assert_eq!(life_span_frame(4, 0.0, 0.0), 0);
        assert_eq!(life_span_frame(1, 0.0, 2.0), 0);
    }
}

#[cfg(test)]
mod scene_tests {
    #[test]
    fn life_span_sprites_switch_their_frame_image() {
        let mut scene = super::super::tests::particle_test_scene();
        scene.render.surface_materials = vec![crate::SurfaceMaterial {
            texture: Some(5),
            ..Default::default()
        }];
        scene.sprites.push(super::SpriteActor {
            actor_index: 0,
            half_size: glam::Vec2::splat(8.0),
            proj_forward: 0.0,
            texture: 5,
            life_span_frames: Some((0, vec![5, 6, 7])),
        });
        assert_eq!(scene.life_span_sprite_actors(), [0]);
        assert!(!scene.set_sprite_life_span(0, 4.0, 4.0).unwrap());
        assert!(scene.set_sprite_life_span(0, 2.0, 4.0).unwrap());
        assert_eq!(scene.render.surface_materials[0].texture, Some(6));
        assert!(scene.set_sprite_life_span(0, 0.0, 4.0).unwrap());
        assert_eq!(scene.render.surface_materials[0].texture, Some(7));
        // Other actors have no life span frames.
        assert!(!scene.set_sprite_life_span(1, 0.0, 4.0).unwrap());
    }
}
