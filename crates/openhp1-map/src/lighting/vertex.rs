//! Actor vertex lighting as `Render.dll`'s light manager computes it.
//!
//! Each time an actor is drawn, the light manager gathers the lights that can
//! reach it, keeps at most three, fades lights in and out, and shades every
//! vertex in `FLightManager::LightAndFog` (HP1 `0x10b02b10`). The gather is
//! HP1 `0x10b09930` (HP2 `0x10b09500`); both games use the same constants.

use std::collections::HashMap;
use std::sync::OnceLock;

use rustc_hash::{FxHashMap, FxHashSet};

use glam::Vec3;
use openhp1_package::{ObjectReference, Package};

use crate::{Model, Result};

use super::{
    LightActor, LightAnimation, LightLookup, decode_ambient, decode_level_ambient, hsb_to_rgb,
    hsv_color,
};

/// A light in an actor's light cache: a light in the model's light list by
/// its export, or a dynamic light by its actor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActorLightKey {
    Static(usize),
    Dynamic(usize),
}

impl ActorLightKey {
    /// The index that stands in for the light's address in `LT_Flicker`.
    fn flicker_index(self) -> usize {
        match self {
            Self::Static(index) | Self::Dynamic(index) => index,
        }
    }
}

/// A zone's ambient light for actors.
#[derive(Clone, Copy, Debug, Default)]
struct ZoneAmbient {
    /// `FGetHSV(AmbientHue, AmbientSaturation, AmbientBrightness)`.
    color: Vec3,
    /// The ambient the unlit path uses.
    unlit: Vec3,
}

#[derive(Clone, Debug)]
pub struct VertexLighting {
    level_ambient: ZoneAmbient,
    zone_ambient: Vec<ZoneAmbient>,
    lights: Vec<LightActor>,
    /// Each light export's index in `lights`.
    by_export: FxHashMap<usize, usize>,
}

/// One light the light manager keeps for an actor this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActorLightSlot {
    pub key: ActorLightKey,
    pub location: Vec3,
    pub radius: f32,
    /// `1 / max(1, radius - LightRadiusInner * radius / 256)`.
    pub inverse_range: f32,
    /// The light's colour, scaled by its fade and negated when dark.
    pub color: Vec3,
    pub dark: bool,
    /// `LightSource`: 1 is `LD_Plane`, 2 is `LD_Ambient`.
    pub source: u8,
    /// An `LD_Plane` light's direction, as the shading reads it.
    pub direction: Vec3,
}

/// An actor's lighting for a frame, in Unreal space. [`Self::color`] shades
/// one vertex with it; the Modern renderer evaluates the same terms per
/// pixel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActorVertexLighting {
    pub ambient: Vec3,
    pub unlit_ambient: Vec3,
    pub scale_glow: f32,
    /// `2 * ScaleGlow`.
    pub incidence_scale: f32,
    /// `2 * ScaleGlow == 1.4` selects wrapped incidence.
    pub wrapped: bool,
    pub specular: f32,
    pub specular_threshold: f32,
    pub eye: Vec3,
    pub slots: Vec<ActorLightSlot>,
}

/// A dynamic light offered to actor lighting this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DynamicActorLight {
    pub actor_index: usize,
    pub light: LightActor,
    /// Whether the light must see the actor. `Render.dll`'s actor light
    /// manager skips the line check only for a non-static `bMovable` light
    /// (HP1 `0x10b0a223`, HP2 `0x10b09d76`).
    pub line_check: bool,
    /// `bStatic`, which the three-light cap counts separately.
    pub static_actor: bool,
    /// The BSP leaves the light's sphere reaches, whose dynamic light lists
    /// name it.
    pub leaves: Vec<usize>,
}

/// The actor an [`ActorVertexLighting`] is gathered for.
#[derive(Clone, Copy, Debug)]
pub struct LitActor {
    pub location: Vec3,
    pub special_lit: bool,
    /// `bUnlit`, which takes no lights.
    pub unlit: bool,
    pub scale_glow: f32,
    pub specular_glow: f32,
    pub specular_width: u8,
    pub ambient_glow: u8,
    /// The actor's own light export, which never lights it.
    pub own_export: Option<usize>,
    /// The actor's own index, whose dynamic light never lights it.
    pub own_actor: Option<usize>,
}

/// What the light manager reads from the frame being drawn.
#[derive(Clone, Copy, Debug)]
pub struct ActorLightingFrame<'a> {
    /// The viewpoint, from which specular highlights are seen.
    pub eye: Vec3,
    /// The frame's right, down and forward axes. Vertices and normals are
    /// shaded in this space while an `LD_Plane` light's direction stays in
    /// world space (HP1 `0x10b06920` with no surface frame).
    pub view_axes: [Vec3; 3],
    /// `clamp(round(seconds since the last frame * 768), 0, 255)`.
    pub fade_step: i32,
    /// The viewport's frame count, which staggers line checks.
    pub frame: u32,
    /// Viewport seconds, which pulse `AmbientGlow` 255.
    pub real_time: f32,
    pub animation: &'a LightAnimation,
}

impl ActorLightingFrame<'_> {
    /// `clamp(round(delta_seconds * 768), 0, 255)`, the fade step of a frame
    /// `delta_seconds` after the last.
    pub fn fade_step(delta_seconds: f32) -> i32 {
        (delta_seconds * 768.0).round_ties_even().clamp(0.0, 255.0) as i32
    }
}

/// The lights an actor kept last frame and how far each has faded in.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ActorLightCache {
    entries: Vec<(ActorLightKey, u8)>,
    exists: bool,
}

/// A light the gather considers.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    key: ActorLightKey,
    light: LightActor,
    line_check: bool,
    static_actor: bool,
    priority: i32,
    fade: i32,
}

/// `Render.dll`'s table square root (filled at HP1 `0x10b0a9a0`): ten
/// mantissa bits and the exponent's parity select a table entry, and the
/// rest of the exponent is halved.
fn fast_sqrt(value: f32) -> f32 {
    static TABLE: OnceLock<Vec<u32>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = vec![0; 2048];
        for index in 0..1024u32 {
            let mantissa = f32::from_bits(index * 0x2000 + 0x3f80_0000);
            let root = (f64::from(mantissa).sqrt() as f32).to_bits();
            let scaled = f32::from_bits(root.wrapping_sub(0x2000_0000));
            table[index as usize] = (scaled * (2.0f64.sqrt() as f32)).to_bits();
            table[index as usize + 1024] = (scaled + scaled).to_bits();
        }
        table
    });
    let bits = value.to_bits();
    f32::from_bits(table[((bits >> 13) & 0x7ff) as usize].wrapping_add((bits & 0x7f00_0000) >> 1))
}

/// Sorts `candidates` by descending priority exactly as `Render.dll`'s
/// quicksort does (HP1 `0x10b0d030`), so equal priorities keep its order.
fn sort_candidates(candidates: &mut [Candidate]) {
    let count = candidates.len();
    if count < 2 {
        return;
    }
    let priority = |candidates: &[Candidate], index: usize| candidates[index].priority;
    let mut stack = vec![(0usize, count - 1)];
    while let Some((mut low, mut high)) = stack.pop() {
        loop {
            if high - low + 1 <= 8 {
                while low < high {
                    let mut lowest = low;
                    for index in low + 1..=high {
                        if priority(candidates, lowest) >= priority(candidates, index) {
                            lowest = index;
                        }
                    }
                    candidates.swap(lowest, high);
                    high -= 1;
                }
                break;
            }
            candidates.swap(low + (high - low + 1) / 2, low);
            let mut front = low;
            let mut back = high + 1;
            loop {
                front += 1;
                while front <= high && priority(candidates, low) < priority(candidates, front) {
                    front += 1;
                }
                back -= 1;
                while low < back && priority(candidates, low) >= priority(candidates, back) {
                    back -= 1;
                }
                if back < front {
                    break;
                }
                candidates.swap(front, back);
            }
            candidates.swap(low, back);
            if (back as isize - 1 - low as isize) < (high as isize - front as isize) {
                if front < high {
                    stack.push((front, high));
                }
                if back <= low + 1 {
                    break;
                }
                high = back - 1;
            } else {
                if low + 1 < back {
                    stack.push((low, back - 1));
                }
                if high <= front {
                    break;
                }
                low = front;
            }
        }
    }
}

impl ActorVertexLighting {
    /// Whether any light reaches the actor.
    pub fn has_lights(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Shades one vertex as `FLightManager::LightAndFog` does (HP1
    /// `0x10b02b10`).
    pub fn color(&self, location: Vec3, normal: Vec3, unlit: bool) -> Vec3 {
        if unlit {
            return (self.unlit_ambient + self.scale_glow * 0.5) * 2.0;
        }
        let mut color = self.ambient;
        let view = location - self.eye;
        let view_squared = view.length_squared();
        for slot in &self.slots {
            let offset = slot.location - location;
            let distance_squared = offset.length_squared();
            let distance = fast_sqrt(distance_squared);
            let (toward, mut incidence) = match slot.source {
                2 => (normal * distance, 1.0),
                1 => (slot.direction * distance, normal.dot(slot.direction)),
                _ => (offset, offset.dot(normal) / distance),
            };
            if self.wrapped {
                incidence = (incidence + 1.0) * (incidence + 1.0) - 1.5;
            }
            incidence *= self.incidence_scale;
            if incidence < 0.0 {
                incidence = 0.0;
            }
            if self.specular > 0.0 {
                let reflected = toward - normal * (2.0 * toward.dot(normal));
                let along = reflected.dot(view);
                if along > 0.0 {
                    let highlight =
                        along / (distance_squared * view_squared) * along - self.specular_threshold;
                    if highlight > 0.0 {
                        incidence += self.specular * highlight;
                    }
                }
            }
            if incidence > 0.0 {
                let mut falloff = (slot.radius - distance) * slot.inverse_range;
                if falloff >= 1.0 {
                    falloff = 1.0;
                }
                color += slot.color * (falloff * incidence);
                if slot.dark {
                    color = Vec3::new(
                        if color.x < 0.0 { 0.0 } else { color.x },
                        if color.y < 0.0 { 0.0 } else { color.y },
                        if color.z < 0.0 { 0.0 } else { color.z },
                    );
                }
            }
        }
        // An unsigned compare of the float bits: negative totals become one.
        let clamp = |value: f32| {
            if value.to_bits() > 0x3f7f_ffff {
                1.0
            } else {
                value
            }
        };
        Vec3::new(clamp(color.x), clamp(color.y), clamp(color.z))
    }
}

impl Model {
    pub fn vertex_lighting(
        &self,
        package: &Package,
        lights: &HashMap<usize, LightActor>,
    ) -> Result<VertexLighting> {
        let ambient = |hue, saturation, brightness| ZoneAmbient {
            color: hsv_color(hue, saturation, brightness),
            unlit: hsb_to_rgb(hue, saturation, brightness),
        };
        let level = decode_level_ambient(package)?;
        let level_ambient = ambient(level.hue, level.saturation, level.brightness);
        let mut zone_ambient = Vec::with_capacity(self.zones.len());
        for zone in &self.zones {
            zone_ambient.push(match zone.actor {
                ObjectReference::Export(export_index) => {
                    let zone = decode_ambient(package, export_index)?;
                    ambient(zone.hue, zone.saturation, zone.brightness)
                }
                _ => level_ambient,
            });
        }

        let mut lookup = LightLookup::new(lights);
        let mut vertex_lights = Vec::new();
        let mut by_export = FxHashMap::default();
        for reference in &self.lights {
            let ObjectReference::Export(export_index) = *reference else {
                continue;
            };
            if by_export.contains_key(&export_index) {
                continue;
            }
            let light = lookup.get(package, export_index)?;
            by_export.insert(export_index, vertex_lights.len());
            vertex_lights.push(light);
        }
        Ok(VertexLighting {
            level_ambient,
            zone_ambient,
            lights: vertex_lights,
            by_export,
        })
    }

    pub fn zone_at(&self, point: Vec3) -> usize {
        bsp_zone_at(&self.nodes, self.zones.len(), point)
    }

    fn blocks_light(&self, from: Vec3, to: Vec3) -> bool {
        let offset = to - from;
        let distance = offset.length();
        if self.nodes.is_empty() || distance < 0.01 {
            return false;
        }
        self.trace_light_node(0, from, offset / distance, 0.01, distance + 1.0)
    }

    fn trace_light_node(
        &self,
        node_index: usize,
        origin: Vec3,
        direction: Vec3,
        minimum: f32,
        maximum: f32,
    ) -> bool {
        let Some(node) = self.nodes.get(node_index) else {
            return false;
        };
        let mut polygon_index = Some(node_index);
        while let Some(index) = polygon_index {
            let Some(polygon) = self.nodes.get(index) else {
                break;
            };
            if polygon.flags & 4 == 0
                && self
                    .node_ray_intersection(polygon, origin, direction, maximum)
                    .is_some_and(|distance| distance >= minimum && distance < maximum)
            {
                return true;
            }
            polygon_index = usize::try_from(polygon.coplanar).ok();
        }

        let from_side = plane_side(node.plane, origin);
        let to_side = plane_side(node.plane, origin + direction * maximum);
        if let Ok(front) = usize::try_from(node.front)
            && (from_side >= 0.0 || to_side >= 0.0)
            && self.trace_light_node(front, origin, direction, minimum, maximum)
        {
            return true;
        }
        if let Ok(back) = usize::try_from(node.back)
            && (from_side <= 0.0 || to_side <= 0.0)
            && self.trace_light_node(back, origin, direction, minimum, maximum)
        {
            return true;
        }
        false
    }

    fn node_ray_intersection(
        &self,
        node: &crate::BspNode,
        origin: Vec3,
        direction: Vec3,
        maximum: f32,
    ) -> Option<f32> {
        if node.vertex_count < 3 {
            return None;
        }
        let surface = usize::try_from(node.surface)
            .ok()
            .and_then(|index| self.surfaces.get(index))?;
        if surface.poly_flags.contains(crate::PolyFlags::NOT_SOLID) {
            return None;
        }
        let from_side = plane_side(node.plane, origin);
        let to_side = plane_side(node.plane, origin + direction * maximum);
        if from_side.is_sign_positive() == to_side.is_sign_positive()
            && from_side != 0.0
            && to_side != 0.0
        {
            return None;
        }
        let first = usize::try_from(node.vertex_pool).ok()?;
        let polygon = self
            .vertices
            .get(first..first.checked_add(usize::from(node.vertex_count))?)?;
        let point = |vertex: &crate::BspVertex| {
            usize::try_from(vertex.point)
                .ok()
                .and_then(|index| self.points.get(index))
                .copied()
        };
        let a = point(&polygon[0])?;
        let mut b = point(&polygon[1])?;
        let mut nearest = None;
        for vertex in &polygon[2..] {
            let c = point(vertex)?;
            if let Some(distance) = ray_triangle(origin, direction, maximum, [a, b, c]) {
                nearest = Some(nearest.map_or(distance, |current: f32| current.min(distance)));
            }
            b = c;
        }
        nearest
    }
}

impl VertexLighting {
    pub fn set_light_brightness(&mut self, export_index: usize, brightness: u8) -> bool {
        let Some(&index) = self.by_export.get(&export_index) else {
            return false;
        };
        let light = &mut self.lights[index];
        let changed = light.brightness != brightness;
        light.brightness = brightness;
        changed
    }

    /// Replaces the hue, saturation, radius and effect of `export_index`'s
    /// vertex light from `light`, keeping its runtime brightness.
    pub fn set_light_properties(
        &mut self,
        export_index: usize,
        light: &LightActor,
        brightness: u8,
    ) -> bool {
        let Some(&index) = self.by_export.get(&export_index) else {
            return false;
        };
        let current = &mut self.lights[index];
        let updated = LightActor {
            hue: light.hue,
            saturation: light.saturation,
            radius: light.radius,
            draw_scale: light.draw_scale,
            effect: light.effect,
            brightness,
            ..*current
        };
        let changed = updated != *current;
        *current = updated;
        changed
    }

    pub fn set_light_type(&mut self, export_index: usize, light_type: u8) -> bool {
        let Some(&index) = self.by_export.get(&export_index) else {
            return false;
        };
        let light = &mut self.lights[index];
        let changed = light.light_type != light_type;
        light.light_type = light_type;
        changed
    }

    /// Whether `export_index` is a light in the model's light list whose
    /// actor lighting changes every frame.
    pub fn light_is_animated(&self, export_index: usize) -> bool {
        self.by_export
            .get(&export_index)
            .is_some_and(|&index| super::light_is_animated(&self.lights[index]))
    }

    /// Gathers the lights that reach `actor` this frame and returns how its
    /// vertices are shaded, as `Render.dll`'s light manager does each time it
    /// draws an actor (HP1 `0x10b09930`, HP2 `0x10b09500`).
    ///
    /// Candidates are last frame's lights, then the model lights permeating
    /// the actor's leaf, then the dynamic lights reaching that leaf; each
    /// must share the actor's `bSpecialLit` and hold it within its radius.
    /// They are ranked by `(1 - distance / radius) * LightBrightness * 1024`.
    /// A light is kept unless it ranks below an eighth of the first kept
    /// light, three lights (three static ones, for a static light) are
    /// already kept, or its line check fails. Kept lights fade in and others
    /// fade out by `frame.fade_step` a frame, and fading lights still shade.
    pub fn light_actor(
        &self,
        model: &Model,
        actor: &LitActor,
        dynamic_lights: &[DynamicActorLight],
        cache: &mut ActorLightCache,
        frame: &ActorLightingFrame,
    ) -> ActorVertexLighting {
        let zone = self
            .zone_ambient
            .get(model.zone_at(actor.location))
            .copied()
            .unwrap_or(self.level_ambient);
        let incidence_scale = actor.scale_glow + actor.scale_glow;
        let glow = if actor.ambient_glow == 255 {
            (frame.real_time * 8.0).sin() * 0.2 + 0.25
        } else {
            f32::from(actor.ambient_glow) * (1.0 / 255.0)
        };
        let width = 1.0 - f32::from(actor.specular_width) * (1.0 / 170.0);
        let specular_threshold = width * width;
        let wrapped = incidence_scale == 1.4;
        let specular = if wrapped {
            6.0
        } else {
            (actor.specular_glow + actor.specular_glow)
                / ((1.0 - specular_threshold) * (1.0 - specular_threshold))
        };
        let mut lighting = ActorVertexLighting {
            ambient: zone.color * incidence_scale + glow,
            unlit_ambient: zone.unlit
                + if actor.ambient_glow == 255 {
                    0.2
                } else {
                    f32::from(actor.ambient_glow) / 255.0
                },
            scale_glow: actor.scale_glow,
            incidence_scale,
            wrapped,
            specular,
            specular_threshold,
            eye: frame.eye,
            slots: Vec::new(),
        };
        let Some(leaf) =
            bsp_leaf_at(&model.nodes, actor.location).filter(|&leaf| leaf < model.leaves.len())
        else {
            return lighting;
        };
        if actor.unlit {
            return lighting;
        }
        let fresh = !cache.exists;
        cache.exists = true;

        let mut seen = FxHashSet::default();
        let mut candidates = Vec::new();
        let mut consider = |key: ActorLightKey,
                            light: LightActor,
                            line_check: bool,
                            static_actor: bool,
                            fade: i32,
                            candidates: &mut Vec<Candidate>| {
            if !seen.insert(key) {
                return;
            }
            let radius = light.world_radius();
            let distance_squared = (light.location - actor.location).length_squared();
            if light.special_lit != actor.special_lit || distance_squared >= radius * radius {
                return;
            }
            let distance = fast_sqrt(distance_squared);
            let priority = ((1.0 - distance / radius) * f32::from(light.brightness) * 1024.0)
                .round_ties_even() as i32;
            candidates.push(Candidate {
                key,
                light,
                line_check,
                static_actor,
                priority,
                fade,
            });
        };
        let static_light = |export_index: usize| {
            self.by_export.get(&export_index).map(|&index| {
                let light = self.lights[index];
                (
                    light,
                    light.static_actor || !light.movable,
                    light.static_actor,
                )
            })
        };
        for &(key, fade) in &cache.entries {
            let found = match key {
                ActorLightKey::Static(export_index) => static_light(export_index),
                ActorLightKey::Dynamic(actor_index) => dynamic_lights
                    .iter()
                    .find(|light| light.actor_index == actor_index)
                    .map(|light| (light.light, light.line_check, light.static_actor)),
            };
            if let Some((light, line_check, static_actor)) = found {
                consider(
                    key,
                    light,
                    line_check,
                    static_actor,
                    i32::from(fade),
                    &mut candidates,
                );
            }
        }
        const MAX_CANDIDATES: usize = 0x78;
        if let Ok(first) = usize::try_from(model.leaves[leaf].permeating) {
            for reference in model.lights.iter().skip(first) {
                if candidates.len() >= MAX_CANDIDATES {
                    break;
                }
                let ObjectReference::Export(export_index) = *reference else {
                    break;
                };
                if let Some((light, line_check, static_actor)) = static_light(export_index) {
                    consider(
                        ActorLightKey::Static(export_index),
                        light,
                        line_check,
                        static_actor,
                        0,
                        &mut candidates,
                    );
                }
            }
        }
        for light in dynamic_lights {
            if candidates.len() >= MAX_CANDIDATES {
                break;
            }
            if light.leaves.contains(&leaf) {
                consider(
                    ActorLightKey::Dynamic(light.actor_index),
                    light.light,
                    light.line_check,
                    light.static_actor,
                    255,
                    &mut candidates,
                );
            }
        }
        sort_candidates(&mut candidates);

        let [view_right, view_down, view_forward] = frame.view_axes;
        let add_slot = |candidate: &Candidate, slots: &mut Vec<ActorLightSlot>| {
            let light = &candidate.light;
            let own = match candidate.key {
                ActorLightKey::Static(export_index) => actor.own_export == Some(export_index),
                ActorLightKey::Dynamic(actor_index) => actor.own_actor == Some(actor_index),
            };
            if light.light_type == 0 || light.brightness == 0 || own {
                return;
            }
            let radius = light.world_radius();
            let inner = f32::from(light.radius_inner) * radius * (1.0 / 256.0);
            let range = radius - inner;
            let fade = candidate.fade as f32 * (1.0 / 255.0);
            let color = hsv_color(light.hue, light.saturation, 255)
                * frame
                    .animation
                    .brightness(light, candidate.key.flicker_index())
                * fade;
            let forward = light.rotation.axes()[0];
            slots.push(ActorLightSlot {
                key: candidate.key,
                location: light.location,
                radius,
                inverse_range: 1.0 / if range <= 1.0 { 1.0 } else { range },
                color: if light.dark { -color } else { color },
                dark: light.dark,
                source: light.source,
                direction: view_right * forward.x
                    + view_down * forward.y
                    + view_forward * forward.z,
            });
        };
        let mut threshold = -1;
        let mut kept = 0;
        let mut kept_static = 0;
        let mut shaded = vec![false; candidates.len()];
        for (candidate, shaded) in candidates.iter_mut().zip(&mut shaded) {
            let admitted = 'admit: {
                if candidate.priority < threshold {
                    break 'admit false;
                }
                let count = if candidate.static_actor {
                    kept_static
                } else {
                    kept
                };
                if count > 2 {
                    break 'admit false;
                }
                if candidate.line_check {
                    let visible = if !fresh
                        && (candidate.key.flicker_index() as u32 ^ frame.frame) & 0xf != 0
                    {
                        candidate.fade & 1 != 0
                    } else {
                        let visible = !model.blocks_light(candidate.light.location, actor.location);
                        if visible && fresh {
                            candidate.fade = 255;
                        }
                        visible
                    };
                    if !visible {
                        break 'admit false;
                    }
                }
                true
            };
            if admitted {
                kept += 1;
                if candidate.static_actor {
                    kept_static += 1;
                }
                if threshold == -1 {
                    threshold = candidate.priority / 8;
                }
                *shaded = true;
                candidate.fade = (candidate.fade + frame.fade_step).min(255) | 1;
            } else {
                let fade = candidate.fade - frame.fade_step;
                candidate.fade = if fade < 0 { 0 } else { fade & !1 };
                *shaded = candidate.fade > 0;
            }
        }
        // The light colours read each light's fade after this update.
        for (candidate, _) in candidates
            .iter()
            .zip(&shaded)
            .filter(|(_, shaded)| **shaded)
        {
            add_slot(candidate, &mut lighting.slots);
        }
        cache.entries = candidates
            .iter()
            .filter(|candidate| candidate.fade > 1)
            .take(16)
            .map(|candidate| (candidate.key, candidate.fade as u8))
            .collect();
        lighting
    }
}

pub fn bsp_zone_at(nodes: &[crate::BspNode], zone_count: usize, point: Vec3) -> usize {
    bsp_zone_at_checked(nodes, zone_count, point).unwrap_or(0)
}

/// Returns the terminal leaves reached by the native dynamic-light sphere
/// traversal, in its back-before-front walk order.
pub fn bsp_sphere_leaves(nodes: &[crate::BspNode], center: Vec3, radius: f32) -> Vec<usize> {
    fn visit(
        nodes: &[crate::BspNode],
        node_index: usize,
        center: Vec3,
        radius: f32,
        leaves: &mut Vec<usize>,
    ) {
        let Some(node) = nodes.get(node_index) else {
            return;
        };
        let distance = plane_side(node.plane, center);
        for (front, reached) in [(false, distance < radius), (true, distance > -radius)] {
            if !reached {
                continue;
            }
            let child = if front { node.front } else { node.back };
            if let Ok(child) = usize::try_from(child) {
                visit(nodes, child, center, radius, leaves);
            } else if let Ok(leaf) = usize::try_from(node.leaves[usize::from(front)])
                && !leaves.contains(&leaf)
            {
                leaves.push(leaf);
            }
        }
    }

    let mut leaves = Vec::new();
    if radius > 0.0 && radius.is_finite() {
        visit(nodes, 0, center, radius, &mut leaves);
    }
    leaves
}

/// The BSP leaf containing `point`, as `UModel::PointRegion` sets
/// `Region.iLeaf`, or `None` outside every leaf.
pub fn bsp_leaf_at(nodes: &[crate::BspNode], point: Vec3) -> Option<usize> {
    let mut node_index = 0;
    loop {
        let node = nodes.get(node_index)?;
        let side = plane_side(node.plane, point);
        let child = if side >= 0.0 { node.front } else { node.back };
        if let Ok(child) = usize::try_from(child) {
            node_index = child;
            continue;
        }
        return usize::try_from(node.leaves[usize::from(side >= 0.0)]).ok();
    }
}

pub fn bsp_zone_at_checked(
    nodes: &[crate::BspNode],
    zone_count: usize,
    point: Vec3,
) -> Option<usize> {
    let mut node_index = 0;
    loop {
        let node = nodes.get(node_index)?;
        let side = plane_side(node.plane, point);
        let child = if side >= 0.0 { node.front } else { node.back };
        if let Ok(child) = usize::try_from(child) {
            node_index = child;
            continue;
        }
        return usize::try_from(if side >= 0.0 {
            node.zones[1]
        } else {
            node.zones[0]
        })
        .ok()
        .filter(|zone| *zone < zone_count);
    }
}

fn plane_side(plane: [f32; 4], point: Vec3) -> f32 {
    Vec3::from_array([plane[0], plane[1], plane[2]]).dot(point) - plane[3]
}

fn ray_triangle(origin: Vec3, direction: Vec3, maximum: f32, points: [Vec3; 3]) -> Option<f32> {
    let edge1 = points[1] - points[0];
    let edge2 = points[2] - points[0];
    let p = direction.cross(edge2);
    let determinant = edge1.dot(p);
    if determinant.abs() < f32::EPSILON {
        return None;
    }
    let inverse = determinant.recip();
    let t = origin - points[0];
    let u = t.dot(p) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = t.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = edge2.dot(q) * inverse;
    (distance > f32::EPSILON && distance <= maximum).then_some(distance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_zone_on_each_side_of_a_bsp_leaf() {
        let node = crate::BspNode {
            plane: [1.0, 0.0, 0.0, 0.0],
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: 0,
            back: -1,
            front: -1,
            coplanar: -1,
            collision_bound: -1,
            render_bound: -1,
            zones: [2, 1],
            vertex_count: 0,
            leaves: [-1; 2],
        };
        let nodes = [node];
        assert_eq!(bsp_zone_at(&nodes, 3, Vec3::X), 1);
        assert_eq!(bsp_zone_at(&nodes, 3, -Vec3::X), 2);
    }

    #[test]
    fn checked_zone_lookup_distinguishes_zone_zero_from_outside_the_model() {
        let node = crate::BspNode {
            plane: [1.0, 0.0, 0.0, 0.0],
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: 0,
            back: -1,
            front: -1,
            coplanar: -1,
            collision_bound: -1,
            render_bound: -1,
            zones: [0, 1],
            vertex_count: 0,
            leaves: [-1; 2],
        };
        assert_eq!(bsp_zone_at_checked(&[node], 2, -Vec3::X), Some(0));
        assert_eq!(bsp_zone_at_checked(&[], 2, Vec3::ZERO), None);
    }

    #[test]
    fn dynamic_light_sphere_marks_only_reached_terminal_leaves() {
        let node = crate::BspNode {
            plane: [1.0, 0.0, 0.0, 0.0],
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: 0,
            back: -1,
            front: -1,
            coplanar: -1,
            collision_bound: -1,
            render_bound: -1,
            zones: [0; 2],
            vertex_count: 0,
            leaves: [3, 7],
        };
        assert_eq!(
            bsp_sphere_leaves(&[node.clone()], Vec3::X * 2.0, 1.0),
            vec![7]
        );
        assert_eq!(bsp_sphere_leaves(&[node], Vec3::ZERO, 1.0), vec![3, 7]);
    }

    fn leaf_model(lights: &[usize]) -> Model {
        let node = crate::BspNode {
            plane: [0.0, 0.0, 1.0, -100_000.0],
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: 0,
            back: -1,
            front: -1,
            coplanar: -1,
            collision_bound: -1,
            render_bound: -1,
            zones: [0; 2],
            vertex_count: 0,
            leaves: [0; 2],
        };
        let mut references = lights
            .iter()
            .map(|&export| ObjectReference::Export(export))
            .collect::<Vec<_>>();
        references.push(ObjectReference::None);
        Model {
            bounds: crate::PrimitiveBounds {
                minimum: Vec3::ZERO,
                maximum: Vec3::ZERO,
                valid: false,
                sphere: [0.0; 4],
            },
            vectors: Vec::new(),
            points: Vec::new(),
            nodes: vec![node],
            surfaces: Vec::new(),
            vertices: Vec::new(),
            shared_side_count: 0,
            zones: Vec::new(),
            polys: ObjectReference::None,
            light_maps: Vec::new(),
            light_bits: Vec::new(),
            collision_bounds: Vec::new(),
            leaf_hulls: Vec::new(),
            leaves: vec![crate::ConvexLeaf {
                zone: 0,
                permeating: 0,
                volumetric: -1,
                visible_zones: 0,
            }],
            lights: references,
            root_outside: false,
            linked: true,
        }
    }

    fn point_light(x: f32, brightness: u8) -> LightActor {
        LightActor {
            location: Vec3::new(x, 0.0, 0.0),
            light_type: 1,
            brightness,
            saturation: 255,
            radius: 10,
            static_actor: true,
            movable: false,
            ..LightActor::default()
        }
    }

    fn lighting_with(lights: &[(usize, LightActor)]) -> VertexLighting {
        let ambient = ZoneAmbient::default();
        VertexLighting {
            level_ambient: ambient,
            zone_ambient: Vec::new(),
            lights: lights.iter().map(|&(_, light)| light).collect(),
            by_export: lights
                .iter()
                .enumerate()
                .map(|(index, &(export_index, _))| (export_index, index))
                .collect(),
        }
    }

    fn lit_actor() -> LitActor {
        LitActor {
            location: Vec3::ZERO,
            special_lit: false,
            unlit: false,
            scale_glow: 1.0,
            specular_glow: 0.0,
            specular_width: 170,
            ambient_glow: 0,
            own_export: None,
            own_actor: None,
        }
    }

    fn frame(animation: &LightAnimation, fade_step: i32) -> ActorLightingFrame<'_> {
        ActorLightingFrame {
            eye: Vec3::new(0.0, 0.0, 1000.0),
            view_axes: [Vec3::Y, -Vec3::Z, Vec3::X],
            fade_step,
            frame: 1,
            real_time: 0.0,
            animation,
        }
    }

    #[test]
    fn fast_sqrt_matches_the_native_table() {
        assert_eq!(fast_sqrt(4.0), 2.0);
        assert_eq!(fast_sqrt(16.0), 4.0);
        assert_eq!(fast_sqrt(2.0), 2.0f32.sqrt());
        for value in [0.5f32, 3.0, 10.0, 12_345.6, 1.0e6] {
            let error = (fast_sqrt(value) - value.sqrt()).abs() / value.sqrt();
            assert!(error < 1.0 / 1024.0, "{value}: {error}");
        }
    }

    #[test]
    fn candidates_sort_by_descending_priority() {
        let light = LightActor::default();
        let mut candidates = [5, 30, 7, 7, 100, -3, 64, 0, 12, 99, 1, 7, 45]
            .map(|priority| Candidate {
                key: ActorLightKey::Static(priority as usize),
                light,
                line_check: false,
                static_actor: true,
                priority,
                fade: 0,
            })
            .to_vec();
        sort_candidates(&mut candidates);
        assert!(
            candidates
                .windows(2)
                .all(|pair| pair[0].priority >= pair[1].priority)
        );
    }

    #[test]
    fn actor_lighting_keeps_three_lights_and_fades_others_out() {
        let lights = [
            (1, point_light(50.0, 200)),
            (2, point_light(100.0, 255)),
            (3, point_light(20.0, 255)),
            (4, point_light(150.0, 255)),
            (5, point_light(30.0, 255)),
        ];
        let model = leaf_model(&[1, 2, 3, 4, 5]);
        let lighting = lighting_with(&lights);
        let animation = LightAnimation::default();
        let mut cache = ActorLightCache::default();
        let lit = lighting.light_actor(
            &model,
            &lit_actor(),
            &[],
            &mut cache,
            &frame(&animation, 10),
        );
        // The three nearest bright lights snap on in a fresh cache.
        let kept = lit
            .slots
            .iter()
            .map(|slot| slot.location.x)
            .collect::<Vec<_>>();
        assert_eq!(kept, [20.0, 30.0, 50.0]);
        assert!(
            lit.slots
                .iter()
                .all(|slot| slot.color == Vec3::ONE * slot.color.x)
        );
        assert_eq!(cache.entries.len(), 3);
        assert!(cache.entries.iter().all(|&(_, fade)| fade == 255));

        // Moving toward the far lights: a new light is traced only on its
        // staggered frame, `(index ^ frame) & 15 == 0`, so on frame 4 light 4
        // fades in from zero while light 2 waits. Lights 5 and 3 keep their
        // cached visibility and light 1, over the cap, fades out.
        let mut moved = lit_actor();
        moved.location = Vec3::new(150.0, 0.0, 0.0);
        let mut view = frame(&animation, 10);
        view.frame = 4;
        let lit = lighting.light_actor(&model, &moved, &[], &mut cache, &view);
        let fades = cache.entries.iter().copied().collect::<HashMap<_, _>>();
        assert_eq!(fades[&ActorLightKey::Static(4)], 11);
        assert_eq!(fades[&ActorLightKey::Static(5)], 255);
        assert_eq!(fades[&ActorLightKey::Static(3)], 255);
        assert_eq!(fades[&ActorLightKey::Static(1)], 244);
        assert_eq!(fades.get(&ActorLightKey::Static(2)), None);
        let shaded = lit
            .slots
            .iter()
            .map(|slot| slot.location.x)
            .collect::<Vec<_>>();
        assert_eq!(shaded, [150.0, 30.0, 20.0, 50.0]);
        // A light's colour carries its fade.
        assert!(lit.slots[0].color.x < lit.slots[1].color.x * 0.1);
    }

    #[test]
    fn lights_below_an_eighth_of_the_brightest_are_dropped() {
        let lights = [(1, point_light(10.0, 255)), (2, point_light(260.0, 255))];
        let model = leaf_model(&[1, 2]);
        let lighting = lighting_with(&lights);
        let animation = LightAnimation::default();
        let mut cache = ActorLightCache::default();
        let lit = lighting.light_actor(
            &model,
            &lit_actor(),
            &[],
            &mut cache,
            &frame(&animation, 10),
        );
        assert_eq!(lit.slots.len(), 1);
        assert_eq!(lit.slots[0].location.x, 10.0);
    }

    #[test]
    fn vertex_shading_matches_light_and_fog() {
        let animation = LightAnimation::default();
        let lighting = lighting_with(&[(1, point_light(100.0, 255))]);
        let mut cache = ActorLightCache::default();
        let lit = lighting.light_actor(
            &leaf_model(&[1]),
            &lit_actor(),
            &[],
            &mut cache,
            &frame(&animation, 10),
        );
        // Facing the light at 100 of 275 units: incidence 2 * ScaleGlow and
        // linear falloff, clamped to one.
        let radius = 275.0;
        let falloff = (radius - 100.0) / radius;
        let expected = (hsv_color(0, 255, 255) * 2.0 * falloff).min(Vec3::ONE);
        let color = lit.color(Vec3::ZERO, Vec3::X, false);
        assert!(
            (color - expected).abs().max_element() < 0.001,
            "{color} {expected}"
        );
        assert_eq!(lit.color(Vec3::ZERO, -Vec3::X, false), Vec3::ZERO);

        // A dark light subtracts, never below zero.
        let mut dark = point_light(100.0, 255);
        dark.dark = true;
        let lit = lighting_with(&[(1, dark)]).light_actor(
            &leaf_model(&[1]),
            &lit_actor(),
            &[],
            &mut ActorLightCache::default(),
            &frame(&animation, 10),
        );
        assert_eq!(lit.color(Vec3::ZERO, Vec3::X, false), Vec3::ZERO);
    }

    #[test]
    fn specular_highlights_follow_the_eye() {
        let animation = LightAnimation::default();
        let mut actor = lit_actor();
        actor.specular_glow = 1.0;
        actor.scale_glow = 0.1;
        let light = point_light(100.0, 64);
        let lighting = lighting_with(&[(1, light)]);
        let lit = |eye: Vec3| {
            let mut view = frame(&animation, 10);
            view.eye = eye;
            lighting.light_actor(
                &leaf_model(&[1]),
                &actor,
                &[],
                &mut ActorLightCache::default(),
                &view,
            )
        };
        // A normal toward both the light and the eye reflects the light at
        // the viewer.
        let normal = Vec3::X;
        let toward = lit(Vec3::new(500.0, 0.0, 0.0)).color(Vec3::ZERO, normal, false);
        let away = lit(Vec3::new(0.0, 500.0, 0.0)).color(Vec3::ZERO, normal, false);
        assert!(toward.x > away.x, "{toward} <= {away}");
    }

    #[test]
    fn brightness_updates_the_matching_light_export() {
        let mut lighting = lighting_with(&[(7, point_light(1.0, 64))]);
        assert!(!lighting.set_light_brightness(8, 0));
        assert!(lighting.set_light_brightness(7, 0));
        assert_eq!(lighting.lights[0].brightness, 0);
    }

    #[test]
    fn light_trace_intersects_two_sided_triangle() {
        let triangle = [
            Vec3::new(2.0, -1.0, -1.0),
            Vec3::new(2.0, 1.0, -1.0),
            Vec3::new(2.0, 0.0, 1.0),
        ];
        assert_eq!(ray_triangle(Vec3::ZERO, Vec3::X, 10.0, triangle), Some(2.0));
        assert_eq!(
            ray_triangle(Vec3::new(4.0, 0.0, 0.0), -Vec3::X, 10.0, triangle),
            Some(2.0)
        );
    }
}
