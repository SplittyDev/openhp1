//! Light from magical sparkles, a Modern enhancement without original
//! counterpart.
//!
//! The original gives nearly every spell projectile the same pale blue
//! `LightHue`, whatever its sparkles look like, and none to the sparkles
//! themselves. While enabled, translucent particles of emitters that scripts
//! spawned light their surroundings in the colour they show on screen, and a
//! spell's own light takes the colour of the sparkles that fly with it.
//! Emitters that belong to the level, such as torch fires and the stars
//! around collectibles, keep to the lights their level authored.
//!
//! The glow only joins the dynamic lights that drawing reads. It never
//! changes an actor, so scripts and saved games do not see it.

use super::*;

/// `LE_NonIncidence` and `LT_Steady`, which the shipped spells use.
const LIGHT_EFFECT: u8 = 13;
const LIGHT_STEADY: u8 = 1;
/// How far apart a light and an emitter may be to belong together. Scripts
/// place a spell's sparkles exactly on the spell.
const ATTACHED: f32 = 16.0;
/// Seconds a glow takes to follow its sparkles up and down.
const RISE: f32 = 0.04;
const FADE: f32 = 0.18;
/// The strength below which a glow is dropped.
const FAINT: f32 = 0.02;
/// The light of sparkles, in square units of full white, that makes a glow
/// about two thirds as strong as it can be.
const FULL: f32 = 900.0;
/// `LightBrightness` and `LightRadius` of the strongest glow. The shipped
/// spells use 201 and 10.
const BRIGHTNESS: f32 = 170.0;
const RADIUS: f32 = 10.0;
/// The `LightSaturation` from which a glow counts as colourless. Smoke is
/// drawn like sparkles but in plain grey, and gives no light.
const COLORLESS: u8 = 250;
/// The most glows that light the level at once. Those that matter most to the
/// view come first.
const MAX_GLOWS: usize = 6;
/// The distance to the view at which a glow counts half as much as up close.
const NEAR: f32 = 500.0;
/// Emitters that scripts spawn within this many seconds of a level's start
/// belong to the level.
const LEVEL_START: f32 = 1.0;

#[derive(Default)]
pub(super) struct SpellLight {
    enabled: bool,
    /// Seconds since the level started, up to [`LEVEL_START`].
    age: f32,
    /// The emitters that belong to the level.
    ambient: HashSet<usize>,
    /// By emitter actor, or by spell for the flash where it ended.
    glows: HashMap<usize, Glow>,
    /// The spells that carried sparkles at the last refresh.
    spells: HashMap<usize, Glow>,
    /// The average displayed colour of each particle texture.
    textures: HashMap<usize, Vec3>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Glow {
    location: Vec3,
    /// The colour of the light, with a largest component of one.
    color: Vec3,
    /// From zero to one.
    strength: f32,
}

impl LoadedScene {
    /// Turns the light of sparkles on or off. The next refresh of the
    /// dynamic lights shows the change.
    pub fn set_spell_light(&mut self, enabled: bool) {
        if self.spell_light.enabled != enabled {
            self.spell_light.enabled = enabled;
            self.spell_light.glows.clear();
            self.spell_light.spells.clear();
        }
    }

    /// Lets the glow of each emitter follow the particles it shows now.
    pub(super) fn tick_spell_light(&mut self, delta_time: f32) {
        let light = &mut self.spell_light;
        if light.age < LEVEL_START {
            light.age += delta_time;
            light.ambient.extend(self.particles.keys());
        }
        light
            .ambient
            .retain(|actor| self.particles.contains_key(actor));
        if !light.enabled {
            return;
        }
        let mut shown = HashMap::new();
        for (&actor, system) in &self.particles {
            let Some(emitter) = self.actors.get(actor) else {
                continue;
            };
            // Only translucent particles add light to the picture.
            if system.config.style != 3
                || self.spell_light.ambient.contains(&actor)
                || emitter.id.package != "<runtime>"
                || emitter.hidden
            {
                continue;
            }
            let mesh = &self.render.mesh;
            let surface = mesh.vertex_surfaces[system.vertices.start];
            let Some(texture) = self.render.surface_materials[surface].texture else {
                continue;
            };
            let texture = *self
                .spell_light
                .textures
                .entry(texture)
                .or_insert_with(|| average_color(&self.render.textures[texture]));
            let quads = system.particles.len().min(system.capacity);
            let vertices = system.vertices.start..system.vertices.start + quads * 4;
            let glow = glow_of(
                &mesh.positions[vertices.clone()],
                &mesh.vertex_colors[vertices],
                texture,
            )
            // Before the first sparkle shows, the spell already takes the
            // colour it is about to have.
            .or_else(|| coming_glow(emitter.location, &system.config, texture));
            if let Some(glow) = glow {
                shown.insert(actor, glow);
            }
        }
        let glows = &mut self.spell_light.glows;
        for (&actor, &glow) in &shown {
            let kept = glows.entry(actor).or_insert(Glow {
                strength: 0.0,
                ..glow
            });
            kept.location = glow.location;
            kept.color = glow.color;
        }
        glows.retain(|actor, glow| {
            let target = shown.get(actor).map_or(0.0, |glow| glow.strength);
            let time = if target > glow.strength { RISE } else { FADE };
            glow.strength += (target - glow.strength) * (1.0 - (-delta_time / time).exp());
            shown.contains_key(actor) || glow.strength >= FAINT
        });
    }

    /// Gives `lights` the colour of the sparkles that fly with them, and adds
    /// the glow of all other sparkles.
    pub(super) fn add_spell_light(&mut self, lights: &mut Vec<(usize, LightActor)>) {
        if !self.spell_light.enabled {
            return;
        }
        let mut free = self
            .spell_light
            .glows
            .iter()
            .map(|(&actor, &glow)| (actor, glow))
            .collect::<Vec<_>>();
        let eye = self.actor_lighting_view.eye;
        let weight = |glow: &Glow| {
            glow.strength / (1.0 + glow.location.distance_squared(eye) / (NEAR * NEAR))
        };
        free.sort_by(|left, right| {
            weight(&right.1)
                .total_cmp(&weight(&left.1))
                .then(left.0.cmp(&right.0))
        });
        let mut spells = HashMap::new();
        for (actor, light) in lights.iter_mut() {
            if self.actors[*actor].id.package != "<runtime>" {
                continue;
            }
            let attached = free.iter().position(|(emitter, _)| {
                self.particles.contains_key(emitter)
                    && self.actors[*emitter].location.distance(light.location) < ATTACHED
            });
            if let Some(attached) = attached {
                let (_, glow) = free.remove(attached);
                (light.hue, light.saturation) = hue_and_saturation(glow.color);
                let flash = Glow {
                    location: light.location,
                    color: glow.color,
                    strength: 1.0,
                };
                spells.insert(*actor, flash);
            }
        }
        // A spell that ended since the last refresh leaves a flash behind,
        // which fades like the glow of an emitter that is gone.
        for (actor, flash) in std::mem::replace(&mut self.spell_light.spells, spells) {
            if !self.spell_light.spells.contains_key(&actor) {
                self.spell_light.glows.insert(actor, flash);
                free.insert(0, (actor, flash));
            }
        }
        lights.extend(
            free.into_iter()
                .filter(|(_, glow)| glow.strength >= FAINT)
                .take(MAX_GLOWS)
                .map(|(actor, glow)| (actor, glow.light())),
        );
    }
}

impl Glow {
    fn light(self) -> LightActor {
        let (hue, saturation) = hue_and_saturation(self.color);
        LightActor {
            location: self.location,
            light_type: LIGHT_STEADY,
            effect: LIGHT_EFFECT,
            brightness: (BRIGHTNESS * self.strength).round() as u8,
            hue,
            saturation,
            radius: (RADIUS * (0.5 + 0.5 * self.strength)).round() as u8,
            draw_scale: 1.0,
            ..LightActor::default()
        }
    }
}

/// The glow of particle quads with the given corners and colours, or `None`
/// when they show nothing.
fn glow_of(corners: &[Vec3], colors: &[Vec3], texture: Vec3) -> Option<Glow> {
    let mut total = Vec3::ZERO;
    let mut center = Vec3::ZERO;
    let mut weight = 0.0;
    for (corners, colors) in corners.chunks_exact(4).zip(colors.chunks_exact(4)) {
        let area = (corners[1] - corners[0])
            .cross(corners[3] - corners[0])
            .length();
        let light = colors[0].max(Vec3::ZERO) * texture * area;
        let amount = light.element_sum();
        total += light;
        center += corners.iter().sum::<Vec3>() * 0.25 * amount;
        weight += amount;
    }
    let peak = total.max_element();
    if !(peak.is_finite() && peak > 0.0) {
        return None;
    }
    let color = total / peak;
    let strength = if hue_and_saturation(color).1 < COLORLESS {
        1.0 - (-peak / FULL).exp()
    } else {
        0.0
    };
    Some(Glow {
        location: center / weight,
        color,
        strength,
    })
}

/// The glow of an emitter that shows nothing yet: no light, but the average
/// colour its particles start with.
fn coming_glow(location: Vec3, config: &ParticleEmitter, texture: Vec3) -> Option<Glow> {
    let color = Vec3::from_array([0, 1, 2].map(|channel| {
        f32::from(config.color_start.base[channel])
            + 0.5 * f32::from(config.color_start.random[channel])
    }));
    let color = color.min(Vec3::splat(255.0)) * texture;
    let peak = color.max_element();
    (peak > 0.0).then(|| Glow {
        location,
        color: color / peak,
        strength: 0.0,
    })
}

fn average_color(texture: &TextureImage) -> Vec3 {
    let total = texture
        .rgba
        .chunks_exact(4)
        .map(|texel| Vec3::new(texel[0].into(), texel[1].into(), texel[2].into()))
        .sum::<Vec3>();
    total / (255.0 * (texture.rgba.len() / 4).max(1) as f32)
}

/// The `LightHue` and `LightSaturation` whose [`openhp1_map::hue_saturation_color`]
/// is proportional to `color`. That mix is a hue whose components add up to
/// one, blended towards white by the saturation.
fn hue_and_saturation(color: Vec3) -> (u8, u8) {
    let low = color.min_element();
    let scale = color.element_sum() - 2.0 * low;
    if scale <= low {
        return (0, 255);
    }
    let base = (color - low) / (scale - low);
    let hue = if base.z <= 0.0 {
        85.0 * base.y
    } else if base.x <= 0.0 {
        85.0 + 85.0 * base.z
    } else {
        170.0 + 85.0 * base.x
    };
    (hue.round() as u8, (255.0 * low / scale).round() as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_and_saturation_invert_the_light_colour() {
        for color in [
            Vec3::new(1.0, 0.5, 0.1),
            Vec3::new(0.2, 1.0, 0.6),
            Vec3::new(0.7, 0.3, 1.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::ONE,
        ] {
            let (hue, saturation) = hue_and_saturation(color);
            let shown = openhp1_map::hue_saturation_color(hue, saturation);
            let shown = shown / shown.max_element();
            assert!(shown.distance(color) < 0.03, "{color} became {shown}");
        }
    }

    fn quad(center: Vec3) -> [Vec3; 4] {
        [
            Vec3::new(0.0, -5.0, -5.0),
            Vec3::new(0.0, 5.0, -5.0),
            Vec3::new(0.0, 5.0, 5.0),
            Vec3::new(0.0, -5.0, 5.0),
        ]
        .map(|corner| center + corner)
    }

    #[test]
    fn a_glow_sits_among_its_particles_and_grows_with_them() {
        let near = quad(Vec3::ZERO);
        let far = quad(Vec3::X * 10.0);
        let orange = [Vec3::new(1.0, 0.5, 0.0); 4];
        let one = glow_of(&near, &orange, Vec3::ONE).unwrap();
        assert_eq!(one.location, Vec3::ZERO);
        assert_eq!(one.color, Vec3::new(1.0, 0.5, 0.0));
        let two = glow_of(&[near, far].concat(), &[orange; 2].concat(), Vec3::ONE).unwrap();
        assert!(two.location.distance(Vec3::X * 5.0) < 1.0e-3);
        assert!(one.strength > 0.0 && two.strength > one.strength && two.strength < 1.0);
        // Smoke is grey, and faded particles show nothing.
        let smoke = glow_of(&near, &[Vec3::splat(0.5); 4], Vec3::ONE).unwrap();
        assert_eq!(smoke.strength, 0.0);
        assert_eq!(glow_of(&near, &[Vec3::ZERO; 4], Vec3::ONE), None);
    }

    /// The lit wall with actor 0 as a runtime spell, and actor 1 as the
    /// emitter whose orange sparkles fly with it.
    fn spell_scene() -> LoadedScene {
        let mut scene = super::super::dynamic_light::tests::lit_wall_scene(false);
        scene.actors[0].id.package = "<runtime>".to_owned();
        scene.actor_states[0].actor.light.hue = 165;
        scene.actor_states[0].actor.light.saturation = 72;
        scene.ensure_runtime_actor(1);
        scene.actors[1].location = scene.actors[0].location;
        let mut system = scene.particles.remove(&0).unwrap();
        system.config.actor = 1;
        scene.particles.insert(1, system);
        scene
    }

    #[test]
    fn a_spell_takes_the_colour_of_its_sparkles_and_leaves_a_flash() {
        let mut scene = spell_scene();
        let location = scene.actors[0].location;
        let orange = Glow {
            location,
            color: Vec3::new(1.0, 0.5, 0.0),
            strength: 0.5,
        };
        // Without the setting the light stays as authored.
        scene.refresh_dynamic_lights().unwrap();
        assert_eq!(scene.render.dynamic_lights[0].hue, 165);

        scene.set_spell_light(true);
        scene.spell_light.glows.insert(1, orange);
        assert!(scene.refresh_dynamic_lights().unwrap());
        let [light] = &scene.render.dynamic_lights[..] else {
            panic!("the sparkles share the spell's light");
        };
        assert_eq!(
            (light.hue, light.saturation),
            hue_and_saturation(orange.color)
        );
        assert_eq!(light.brightness, 128);
        // Scripts keep seeing the authored light.
        assert_eq!(scene.actor_states[0].actor.light.hue, 165);

        // The spell ends and its emitter goes.
        scene.actor_states[0].actor.light_type = 0;
        scene.particles.clear();
        scene.spell_light.glows.clear();
        assert!(scene.refresh_dynamic_lights().unwrap());
        let flash = scene.render.dynamic_lights[0].brightness;
        assert_eq!(f32::from(flash), BRIGHTNESS);
        scene.tick_spell_light(0.1);
        scene.refresh_dynamic_lights().unwrap();
        assert!(scene.render.dynamic_lights[0].brightness < flash);
        scene.tick_spell_light(2.0);
        scene.refresh_dynamic_lights().unwrap();
        assert!(scene.render.dynamic_lights.is_empty());
    }

    #[test]
    fn only_emitters_from_the_start_of_a_level_give_no_light() {
        let mut scene = spell_scene();
        scene.particles.get_mut(&1).unwrap().config.style = 3;
        scene.actors[1].id.package = "<runtime>".to_owned();
        scene.render.mesh.positions = quad(Vec3::ZERO).to_vec();
        scene.render.mesh.vertex_colors = vec![Vec3::new(1.0, 0.5, 0.0); 4];
        scene.render.mesh.vertex_surfaces = vec![0; 4];
        scene.render.surface_materials = vec![SurfaceMaterial {
            texture: Some(0),
            ..SurfaceMaterial::default()
        }];
        scene.render.textures = vec![TextureImage {
            width: 1,
            height: 1,
            logical_width: 1,
            logical_height: 1,
            rgba: vec![255; 4],
            mips: Vec::new(),
        }];
        scene.set_spell_light(true);
        scene.tick_spell_light(0.1);
        assert!(scene.spell_light.glows.is_empty());

        // The same emitter spawned later belongs to a spell.
        scene.spell_light = SpellLight {
            enabled: true,
            age: LEVEL_START,
            ..SpellLight::default()
        };
        scene.tick_spell_light(0.1);
        let glow = scene.spell_light.glows[&1];
        assert_eq!(glow.color, Vec3::new(1.0, 0.5, 0.0));
        assert!(glow.strength > 0.0);
    }
}
