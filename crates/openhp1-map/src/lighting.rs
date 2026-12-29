mod animation;
mod lightmap;
mod vertex;

use std::collections::HashMap;

use glam::Vec3;
use openhp1_package::{ObjectReference, Package, PropertyKind};

use crate::{Actor, ActorProperties, Error, Level, Result, Rotator, decode::skip_object_stack};

pub use animation::{LightAnimation, LightRandoms, effect_is_animated, light_is_animated};
pub use lightmap::{
    AuthoredLight, AuthoredLightmap, BrushLightmap, DYNAMIC_LIGHT_VISIBILITY,
    DynamicLightmapSurface, LightVisibility, LightmapImage, MoverLightSource, SurfaceFrame,
};
pub use vertex::{
    ActorLightCache, ActorLightKey, ActorLightSlot, ActorLightingFrame, ActorVertexLighting,
    DynamicActorLight, LitActor, VertexLighting, bsp_leaf_at, bsp_sphere_leaves, bsp_zone_at,
    bsp_zone_at_checked,
};

/// The light properties of one actor named by a light map's light list.
///
/// A map stores only the properties that differ from the actor's class
/// defaults, so callers that can resolve the class chain should build each
/// light with [`LightActor::apply`] over the class defaults and pass it to the
/// lighting functions. A light they do not supply is decoded from its map
/// tags alone over [`LightActor::default`], whose zero values are `Actor`'s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightActor {
    pub location: Vec3,
    pub rotation: Rotator,
    pub light_type: u8,
    pub effect: u8,
    pub brightness: u8,
    pub hue: u8,
    pub saturation: u8,
    pub radius: u8,
    pub radius_inner: u8,
    pub cone: u8,
    /// `LightPeriod`.
    pub period: u8,
    /// `LightPhase`.
    pub phase: u8,
    pub dark: bool,
    pub volume_brightness: u8,
    pub volume_fog: u8,
    pub volume_radius: u8,
    pub corona: bool,
    pub special_lit: bool,
    pub draw_scale: f32,
    /// `LightSource`: `LD_Point`, `LD_Plane` or `LD_Ambient`.
    pub source: u8,
    /// `bStatic`. Actor lighting caps static lights separately.
    pub static_actor: bool,
    /// `bMovable`. A non-static movable light skips actor line checks.
    pub movable: bool,
}

impl Default for LightActor {
    fn default() -> Self {
        Self {
            location: Vec3::ZERO,
            rotation: Rotator::default(),
            light_type: 0,
            effect: 0,
            brightness: 0,
            hue: 0,
            saturation: 0,
            radius: 0,
            radius_inner: 0,
            cone: 0,
            period: 0,
            phase: 0,
            dark: false,
            volume_brightness: 0,
            volume_fog: 0,
            volume_radius: 0,
            corona: false,
            special_lit: false,
            draw_scale: 1.0,
            source: 0,
            static_actor: false,
            movable: true,
        }
    }
}

impl LightActor {
    /// Overrides every light property `properties` sets.
    pub fn apply(&mut self, properties: &ActorProperties) {
        let ActorProperties {
            location,
            rotation,
            light_type,
            light_effect,
            light_brightness,
            light_hue,
            light_saturation,
            light_radius,
            light_radius_inner,
            light_cone,
            light_period,
            light_phase,
            dark_light,
            volume_brightness,
            volume_fog,
            volume_radius,
            corona,
            special_lit,
            draw_scale,
            light_source,
            static_actor,
            movable,
            ..
        } = properties;
        let set = |target: &mut u8, value: &Option<u8>| {
            if let Some(value) = *value {
                *target = value;
            }
        };
        if let Some(location) = *location {
            self.location = location;
        }
        if let Some(rotation) = *rotation {
            self.rotation = rotation;
        }
        set(&mut self.light_type, light_type);
        set(&mut self.effect, light_effect);
        set(&mut self.brightness, light_brightness);
        set(&mut self.hue, light_hue);
        set(&mut self.saturation, light_saturation);
        set(&mut self.radius, light_radius);
        set(&mut self.radius_inner, light_radius_inner);
        set(&mut self.cone, light_cone);
        set(&mut self.period, light_period);
        set(&mut self.phase, light_phase);
        set(&mut self.volume_brightness, volume_brightness);
        set(&mut self.volume_fog, volume_fog);
        set(&mut self.volume_radius, volume_radius);
        if let Some(dark) = *dark_light {
            self.dark = dark;
        }
        if let Some(corona) = *corona {
            self.corona = corona;
        }
        if let Some(special_lit) = *special_lit {
            self.special_lit = special_lit;
        }
        if let Some(draw_scale) = *draw_scale {
            self.draw_scale = draw_scale;
        }
        set(&mut self.source, light_source);
        if let Some(static_actor) = *static_actor {
            self.static_actor = static_actor;
        }
        if let Some(movable) = *movable {
            self.movable = movable;
        }
    }

    /// `AActor::WorldLightRadius`: `25 * (LightRadius + 1)` scaled by
    /// `DrawScale` when it is at least one (HP2 `Engine.dll` `0x1031c6a0`,
    /// HP1 `0x1031ba10`). `Render.dll` lights surfaces and actors within this
    /// radius (HP2 `0x10b06516`).
    pub fn world_radius(&self) -> f32 {
        light_world_radius(self.radius, self.draw_scale)
    }

    /// `R / (R - inner)` for the inner radius `LightRadiusInner * R / 256`
    /// that `Render.dll` stores beside the light's radius (HP2 `0x10b06521`).
    pub fn inner_falloff_scale(&self) -> f32 {
        light_inner_falloff_scale(self.radius_inner)
    }
}

/// `R / (R - inner)` for a light's `LightRadiusInner`.
pub fn light_inner_falloff_scale(radius_inner: u8) -> f32 {
    256.0 / (256.0 - f32::from(radius_inner))
}

/// Whether `Render.dll`'s light-effect table (HP2 `0x10b39118`, the same in
/// HP1) lights `effect` with the default spatial function (HP2
/// `0x10b03760`) evaluated by [`default_light_falloff`].
pub fn uses_default_light_falloff(effect: u8) -> bool {
    matches!(effect, 0..=3 | 7 | 11 | 15 | 19)
}

/// The default spatial light function for a point light on a light-mapped
/// surface, before the shadow mask.
///
/// `Render.dll` tabulates `(1 + 2S^3 - 3S^2) / S` over `S^2 = d^2 / R^2`
/// (HP2 `0x10b0266c`) and scales the entry by the plane distance of the light
/// over `R - inner` (`0x10b06999`, `0x10b0c4c0`), so the product is the
/// table's smooth falloff times the incidence cosine. Only an inner radius
/// can take it above one, where the function clamps it (`0x10b0c816`).
pub fn default_light_falloff(
    normalized_distance_squared: f32,
    cosine: f32,
    inner_scale: f32,
) -> f32 {
    let distance = normalized_distance_squared.sqrt();
    let smooth = 1.0 + 2.0 * distance * distance * distance - 3.0 * distance * distance;
    (smooth * cosine.abs() * inner_scale).min(1.0)
}

/// `LE_NonIncidence`'s spatial light function (HP1 `Render.dll`
/// `0x10b05dc0`, HP2 `0x10b05a20`) for a point at `normalized_distance =
/// d / R`, before the shadow mask: the smooth falloff `1 + 2S^3 - 3S^2`
/// (table `0x10b43320`) scaled by `R / (R - inner)` and clamped to one, with
/// no incidence term.
pub fn non_incidence_falloff(normalized_distance: f32, inner_scale: f32) -> f32 {
    let s = normalized_distance;
    ((1.0 + 2.0 * s * s * s - 3.0 * s * s) * inner_scale).min(1.0)
}

/// `AActor::WorldLightRadius` for a light's `LightRadius` and `DrawScale`.
pub fn light_world_radius(radius: u8, draw_scale: f32) -> f32 {
    let scale = if draw_scale < 1.0 { 1.0 } else { draw_scale };
    scale * (f32::from(radius) + 1.0) * 25.0
}

/// Light actors the caller resolved through their class chain, with lights it
/// did not supply decoded once from their map tags.
struct LightLookup<'a> {
    resolved: &'a HashMap<usize, LightActor>,
    decoded: HashMap<usize, LightActor>,
}

impl<'a> LightLookup<'a> {
    fn new(resolved: &'a HashMap<usize, LightActor>) -> Self {
        Self {
            resolved,
            decoded: HashMap::new(),
        }
    }

    fn get(&mut self, package: &Package, export_index: usize) -> Result<LightActor> {
        if let Some(light) = self.resolved.get(&export_index) {
            return Ok(*light);
        }
        if let Some(light) = self.decoded.get(&export_index) {
            return Ok(*light);
        }
        let light = decode_light(package, export_index)?;
        self.decoded.insert(export_index, light);
        Ok(light)
    }
}

#[derive(Clone, Copy)]
struct AmbientLight {
    brightness: u8,
    hue: u8,
    saturation: u8,
}

impl Default for AmbientLight {
    fn default() -> Self {
        Self {
            brightness: 0,
            hue: 0,
            saturation: 255,
        }
    }
}

fn decode_level_ambient(package: &Package) -> Result<AmbientLight> {
    let Some(level_index) = package
        .summary()
        .exports
        .iter()
        .position(|export| package.summary().class_name(export) == Some("Level"))
    else {
        return Err(Error::MissingLevel);
    };
    let level = Level::decode(package, level_index)?;
    match level.actors.into_iter().find_map(|actor| match actor {
        ObjectReference::Export(index)
            if package
                .summary()
                .exports
                .get(index)
                .and_then(|export| package.summary().class_name(export))
                == Some("LevelInfo") =>
        {
            Some(index)
        }
        _ => None,
    }) {
        Some(index) => decode_ambient(package, index),
        None => Ok(AmbientLight::default()),
    }
}

fn decode_light(package: &Package, export_index: usize) -> Result<LightActor> {
    let actor = Actor::decode(package, export_index)?;
    let mut light = LightActor::default();
    light.apply(&actor.properties);
    Ok(light)
}

fn decode_ambient(package: &Package, export_index: usize) -> Result<AmbientLight> {
    let mut reader = package.export_reader(export_index)?;
    skip_object_stack(package, export_index, &mut reader)?;
    let mut ambient = AmbientLight::default();
    while let Some(property) = reader.next_property()? {
        let name = reader.summary().name(property.name);
        let mut value = reader.property_reader(&property);
        match (name, property.kind) {
            ("AmbientBrightness", PropertyKind::Byte) => {
                ambient.brightness = value.read_u8()?;
            }
            ("AmbientHue", PropertyKind::Byte) => ambient.hue = value.read_u8()?,
            ("AmbientSaturation", PropertyKind::Byte) => {
                ambient.saturation = value.read_u8()?;
            }
            _ => {}
        }
    }
    Ok(ambient)
}

/// The hue and saturation mix `FGetHSV` (HP1 `Engine.dll` ordinal 1182)
/// scales by its brightness term: three 85-step hue sectors, mixed toward
/// white by `saturation / 255`. `Render.dll` inlines the same mix for corona
/// colours (HP1 `0x10b26f10` caller, `R:3062-3097`).
pub fn hue_saturation_color(hue: u8, saturation: u8) -> Vec3 {
    let base = if hue < 0x56 {
        Vec3::new(
            f32::from(0x55 - hue) * (1.0 / 85.0),
            f32::from(hue) * (1.0 / 85.0),
            0.0,
        )
    } else if hue < 0xab {
        Vec3::new(
            0.0,
            f32::from(0xaa - hue) * (1.0 / 85.0),
            f32::from(hue - 0x55) * (1.0 / 85.0),
        )
    } else {
        Vec3::new(
            f32::from(hue - 0xaa) * (1.0 / 85.0),
            0.0,
            f32::from(0xff - hue) * (1.0 / 84.0),
        )
    };
    let saturation = f32::from(saturation) * (1.0 / 255.0);
    (Vec3::ONE - base) * saturation + base
}

/// `FGetHSV(hue, saturation, value)` (HP1 `Engine.dll` ordinal 1182): the hue
/// and saturation mix times `clamp(0.7 / (sqrt(x) + 0.01) * x, 0, 1)` with
/// `x = value * 1.4 / 255`.
pub fn hsv_color(hue: u8, saturation: u8, value: u8) -> Vec3 {
    let scaled = f32::from(value) * 0.005_490_196;
    let brightness = (0.7 / (scaled.sqrt() + 0.01) * scaled).clamp(0.0, 1.0);
    hue_saturation_color(hue, saturation) * brightness
}

/// A light's colour: `URender::GlobalLighting` (HP1 `0x10b06810`) takes
/// `FGetHSV(LightHue, LightSaturation, 255)`, and the light setup scales it
/// by `LightBrightness / 255` (`R:20350-20372`). One unit is light map
/// byte 127.5, the value of a fully lit shadow texel.
pub fn light_color(hue: u8, saturation: u8, brightness: u8) -> Vec3 {
    hsv_color(hue, saturation, 255) * (f32::from(brightness) / 255.0)
}

/// A zone's light map ambient in the units of [`light_color`].
/// `Render.dll` fills the light map with `FGetHSV(AmbientHue,
/// AmbientSaturation, AmbientBrightness) * 64` (HP1 `0x10b08c11`), and a fully
/// lit texel adds a light's colour times 127.5.
pub fn lightmap_ambient_color(hue: u8, saturation: u8, brightness: u8) -> Vec3 {
    hsv_color(hue, saturation, brightness) * (64.0 / 127.5)
}

pub fn hsb_to_rgb(hue: u8, saturation: u8, brightness: u8) -> Vec3 {
    let value = 6.512_735 * f32::from(brightness).sqrt();
    if saturation >= 250 {
        return Vec3::splat(value / 255.0);
    }
    if brightness == 0 {
        return Vec3::ZERO;
    }
    let mut saturation = f32::from(saturation) / 2.5;
    if saturation > 32.0 {
        saturation += 2.0;
    }
    let sector = f32::from(hue) / 85.0;
    let fraction = sector.fract();
    let low = saturation * value / 104.0;
    let falling = (1.0 - fraction) * value + low * fraction;
    let rising = fraction * value + low * (1.0 - fraction);
    let rgb = if hue < 85 {
        Vec3::new(falling, rising, low)
    } else if hue < 170 {
        Vec3::new(low, falling, rising)
    } else {
        Vec3::new(rising, low, falling)
    };
    rgb / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_color_matches_fgethsv() {
        // White at full value is the brightness term alone.
        let white = hsv_color(0, 255, 255);
        assert!((white.x - 0.821_3).abs() < 0.000_1);
        assert_eq!(white.x, white.y);
        assert_eq!(white.y, white.z);
        // Hue 0 at saturation 0 is pure red.
        assert_eq!(hue_saturation_color(0, 0), Vec3::new(1.0, 0.0, 0.0));
        // The third sector divides by 84.
        assert_eq!(hue_saturation_color(255, 0), Vec3::new(1.0, 0.0, 0.0));
        assert!(hsv_color(0, 255, 0).length() == 0.0);
        // Light colour is linear in LightBrightness.
        assert!((light_color(0, 255, 255).x - white.x).abs() < 0.000_001);
        assert!((light_color(0, 255, 51).x - white.x * 0.2).abs() < 0.000_001);
    }

    #[test]
    fn default_unreal_saturation_produces_grey_light() {
        let color = hsb_to_rgb(123, 255, 64);
        assert_eq!(color.x, color.y);
        assert_eq!(color.y, color.z);
        assert!((color.x - 0.204_321_1).abs() < 0.000_001);
    }
}
