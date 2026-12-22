use std::collections::HashMap;

use glam::Vec3;
use openhp1_package::{ObjectReference, Package};
use rayon::prelude::*;

use crate::{Error, Model, Result, decode::index};

use super::{
    AmbientLight, LightActor, LightLookup,
    animation::{LightAnimation, interference_factor, wave_factor},
    decode_ambient, decode_level_ambient, default_light_falloff, hsv_color, lightmap_ambient_color,
    non_incidence_falloff, uses_default_light_falloff,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LightmapImage {
    pub width: u32,
    pub height: u32,
    /// Linear RGB light values stored in normalized bytes. The renderer
    /// applies UE1's conventional 2x lightmap modulation.
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LightVisibility {
    pub width: u32,
    pub height: u32,
    /// UE1's blurred one-bit shadow mask encoded over the 0..=2 range.
    pub values: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthoredLight {
    pub export_index: usize,
    pub location: Vec3,
    pub rotation: crate::Rotator,
    pub light_type: u8,
    pub effect: u8,
    pub brightness: u8,
    pub hue: u8,
    pub saturation: u8,
    pub radius: u8,
    /// `AActor::WorldLightRadius`.
    pub world_radius: f32,
    pub radius_inner: u8,
    pub cone: u8,
    /// `LightPeriod`.
    pub period: u8,
    /// `LightPhase`.
    pub phase: u8,
    pub dark: bool,
    pub special_lit: bool,
    pub volume_brightness: u8,
    pub volume_fog: u8,
    pub volume_radius: u8,
    pub visibility: LightVisibility,
}

/// A surface's world-space texture frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceFrame {
    pub base: Vec3,
    pub texture_u: Vec3,
    pub texture_v: Vec3,
    pub normal: Vec3,
}

impl SurfaceFrame {
    /// Raw light map texel coordinates of `point`, matching the BSP mesh.
    pub fn lightmap_coordinates(
        &self,
        lightmap: &crate::LightMap,
        lightmap_index: usize,
        point: Vec3,
    ) -> Result<glam::Vec2> {
        crate::mesh::surface_lightmap_coordinates(
            point,
            self.base,
            self.texture_u,
            self.texture_v,
            lightmap,
            lightmap_index,
        )
    }
}

/// A mover brush light map lit at one world-space surface frame.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushLightmap {
    pub image: LightmapImage,
    pub authored: AuthoredLightmap,
}

/// Where a mover polygon's light map takes its lights from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoverLightSource {
    /// The brush light map's baked light list and shadow bits.
    Baked,
    /// A `bDynamicLightMover`'s current leaf (`Region.iLeaf`), or `None`
    /// outside every leaf, and the mover's `bSpecialLit`.
    Leaf {
        leaf: Option<usize>,
        special_lit: bool,
    },
}

/// The lights a light map is built from.
#[derive(Clone, Copy)]
enum LightList<'a> {
    /// The light map's own light list and shadow bits.
    Baked,
    /// The `world` lights permeating a `bDynamicLightMover`'s leaf.
    Leaf {
        world: &'a Model,
        leaf: Option<usize>,
        special_lit: bool,
        frame: SurfaceFrame,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthoredLightmap {
    pub ambient: Vec3,
    pub lights: Vec<AuthoredLight>,
    /// Whether the light-mapped surface is `PF_SpecialLit`.
    pub special_lit: bool,
}

/// A world light map's surface, for adding this frame's dynamic lights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DynamicLightmapSurface {
    frame: SurfaceFrame,
    /// Whether the surface is `PF_SpecialLit`.
    pub special_lit: bool,
    /// Bounds of the light map's texel sample points.
    pub minimum: Vec3,
    pub maximum: Vec3,
}

impl DynamicLightmapSurface {
    /// Whether `light` can reach a texel: its radius meets the texel bounds
    /// and its `bSpecialLit` matches the surface's (`FDynamicLight::Filter`,
    /// HP1 `Render.dll` `0x10b31c70`).
    pub fn reached_by(&self, light: &LightActor) -> bool {
        let radius = light.world_radius();
        light.special_lit == self.special_lit
            && light
                .location
                .clamp(self.minimum, self.maximum)
                .distance_squared(light.location)
                < radius * radius
    }
}

/// The constant shadow of a dynamic light, which has no shadow mask:
/// `Render.dll` fills its shadow buffer with `0x7f` (HP1 `0x10b02970`, HP2
/// `0x10b02990`), against 255 for a fully lit static texel, so it is
/// `127 / 127.5` on the 0..2 visibility scale.
pub const DYNAMIC_LIGHT_VISIBILITY: f32 = 127.0 / 127.5;

struct LightmapContext {
    surfaces: Vec<Option<usize>>,
    zones: Vec<Option<usize>>,
    level_ambient: AmbientLight,
}

impl Model {
    /// Preserves the authored inputs needed to light BSP surfaces at render time.
    pub fn authored_lightmaps(
        &self,
        package: &Package,
        lights: &HashMap<usize, LightActor>,
    ) -> Result<Vec<AuthoredLightmap>> {
        let context = self.lightmap_context(package)?;
        let mut ambient_cache = HashMap::new();
        let mut light_cache = LightLookup::new(lights);
        let mut result = Vec::with_capacity(self.light_maps.len());
        for lightmap_index in 0..self.light_maps.len() {
            let ambient = self.lightmap_ambient(
                package,
                context.zones[lightmap_index],
                context.level_ambient,
                &mut ambient_cache,
            )?;
            let surface = context.surfaces[lightmap_index];
            let mut authored = self.authored_lightmap(
                package,
                lightmap_index,
                surface.is_some(),
                ambient,
                &mut light_cache,
                LightList::Baked,
            )?;
            authored.special_lit = surface.is_some_and(|surface| {
                self.surfaces[surface]
                    .poly_flags
                    .contains(crate::PolyFlags::SPECIAL_LIT)
            });
            result.push(authored);
        }
        Ok(result)
    }

    /// Reconstructs UE1's static lightmaps from the serialized shadow masks,
    /// light actors, and zone ambient colors.
    pub fn lightmap_images(
        &self,
        package: &Package,
        lights: &HashMap<usize, LightActor>,
        animation: &LightAnimation,
    ) -> Result<Vec<LightmapImage>> {
        Ok(self
            .build_lightmap_images(package, lights, &HashMap::new(), None, animation)?
            .into_iter()
            .map(|(_, image)| image)
            .collect())
    }

    /// The surface of each world light map that has one, for adding dynamic
    /// lights.
    pub fn dynamic_lightmap_surfaces(&self) -> Result<Vec<Option<DynamicLightmapSurface>>> {
        let surfaces = self.lightmap_surfaces()?;
        let mut result = Vec::with_capacity(surfaces.len());
        for (lightmap_index, surface_index) in surfaces.into_iter().enumerate() {
            let Some(surface_index) = surface_index else {
                result.push(None);
                continue;
            };
            result.push(
                self.dynamic_lightmap_surface(
                    lightmap_index,
                    self.surface_frame(surface_index)?,
                    self.surfaces[surface_index]
                        .poly_flags
                        .contains(crate::PolyFlags::SPECIAL_LIT),
                )?,
            );
        }
        Ok(result)
    }

    /// The surface of light map `lightmap_index` laid out on `frame`, for
    /// adding dynamic lights. A mover polygon passes its current world frame.
    pub fn dynamic_lightmap_surface(
        &self,
        lightmap_index: usize,
        frame: SurfaceFrame,
        special_lit: bool,
    ) -> Result<Option<DynamicLightmapSurface>> {
        let lightmap = self
            .light_maps
            .get(lightmap_index)
            .ok_or(Error::InvalidIndex {
                field: "dynamic lightmap",
                value: i32::try_from(lightmap_index).unwrap_or(i32::MAX),
                length: self.light_maps.len(),
            })?;
        let (width, height) = lightmap_dimensions(lightmap_index, lightmap.clamp)?;
        let locations = lightmap_locations(
            lightmap_index,
            lightmap,
            frame.base,
            frame.texture_u,
            frame.texture_v,
            width,
            height,
        )?;
        let Some(&first) = locations.first() else {
            return Ok(None);
        };
        let (minimum, maximum) = locations
            .iter()
            .fold((first, first), |(minimum, maximum), point| {
                (minimum.min(*point), maximum.max(*point))
            });
        Ok(Some(DynamicLightmapSurface {
            frame,
            special_lit,
            minimum,
            maximum,
        }))
    }

    /// Adds dynamic lights to a world light map's static image, as
    /// `Render.dll`'s light manager merges them into a copy of the cached
    /// static light map each frame: each light is unshadowed
    /// ([`DYNAMIC_LIGHT_VISIBILITY`]) and saturates on top of the static
    /// result.
    pub fn add_dynamic_lights(
        &self,
        lightmap_index: usize,
        surface: &DynamicLightmapSurface,
        image: &LightmapImage,
        lights: &[(usize, LightActor)],
        animation: &LightAnimation,
    ) -> Result<LightmapImage> {
        let lightmap = self
            .light_maps
            .get(lightmap_index)
            .ok_or(Error::InvalidIndex {
                field: "dynamic lightmap",
                value: i32::try_from(lightmap_index).unwrap_or(i32::MAX),
                length: self.light_maps.len(),
            })?;
        let (width, height) = lightmap_dimensions(lightmap_index, lightmap.clamp)?;
        if image.rgba.len() != width * height * 4 {
            return Err(Error::InvalidIndex {
                field: "dynamic lightmap image",
                value: i32::try_from(image.rgba.len()).unwrap_or(i32::MAX),
                length: width * height * 4,
            });
        }
        let SurfaceFrame {
            base,
            texture_u,
            texture_v,
            normal,
        } = surface.frame;
        let locations = lightmap_locations(
            lightmap_index,
            lightmap,
            base,
            texture_u,
            texture_v,
            width,
            height,
        )?;
        let mut pixels = image
            .rgba
            .chunks_exact(4)
            .map(|texel| Vec3::new(texel[0] as f32, texel[1] as f32, texel[2] as f32) / 255.0)
            .collect::<Vec<_>>();
        let shadow = vec![DYNAMIC_LIGHT_VISIBILITY; pixels.len()];
        let normal = normal.normalize_or_zero();
        for &(key, light) in lights {
            add_light(
                &mut pixels,
                &locations,
                normal,
                &shadow,
                light,
                key,
                animation,
            );
        }
        Ok(lightmap_image(width, height, &pixels))
    }

    fn surface_frame(&self, surface_index: usize) -> Result<SurfaceFrame> {
        let surface = &self.surfaces[surface_index];
        Ok(SurfaceFrame {
            base: self.points[index(surface.base_point, self.points.len(), "surface base point")?],
            texture_u: self.vectors
                [index(surface.texture_u, self.vectors.len(), "surface texture U")?],
            texture_v: self.vectors
                [index(surface.texture_v, self.vectors.len(), "surface texture V")?],
            normal: self.vectors[index(surface.normal, self.vectors.len(), "surface normal")?],
        })
    }

    /// Rebuilds only lightmaps whose serialized light list contains the
    /// changed actor export.
    pub fn relight_lightmaps(
        &self,
        package: &Package,
        light_export: usize,
        lights: &HashMap<usize, LightActor>,
        brightnesses: &HashMap<usize, u8>,
        animation: &LightAnimation,
    ) -> Result<Vec<(usize, LightmapImage)>> {
        self.build_lightmap_images(
            package,
            lights,
            brightnesses,
            Some(&|lightmap_index| self.lightmap_uses_light(lightmap_index, light_export)),
            animation,
        )
    }

    /// Rebuilds the world light maps `indices` names, as each frame does for
    /// those an animated light reaches.
    pub fn relight_lightmap_indices(
        &self,
        package: &Package,
        indices: &std::collections::HashSet<usize>,
        lights: &HashMap<usize, LightActor>,
        brightnesses: &HashMap<usize, u8>,
        animation: &LightAnimation,
    ) -> Result<Vec<(usize, LightmapImage)>> {
        self.build_lightmap_images(
            package,
            lights,
            brightnesses,
            Some(&|lightmap_index| Ok(indices.contains(&lightmap_index))),
            animation,
        )
    }

    /// The light exports each light map's serialized light list names.
    pub fn lightmap_light_exports(&self, lightmap_index: usize) -> Result<Vec<usize>> {
        let lightmap = &self.light_maps[lightmap_index];
        let Ok(mut list_index) = usize::try_from(lightmap.light_actors) else {
            return Ok(Vec::new());
        };
        let mut exports = Vec::new();
        loop {
            let reference = *self.lights.get(list_index).ok_or(Error::InvalidLightList {
                index: lightmap_index,
                offset: lightmap.light_actors,
                length: self.lights.len(),
            })?;
            list_index += 1;
            match reference {
                ObjectReference::None => return Ok(exports),
                ObjectReference::Export(export_index) => exports.push(export_index),
                _ => {}
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn build_lightmap_images(
        &self,
        package: &Package,
        lights: &HashMap<usize, LightActor>,
        brightnesses: &HashMap<usize, u8>,
        selected: Option<&dyn Fn(usize) -> Result<bool>>,
        animation: &LightAnimation,
    ) -> Result<Vec<(usize, LightmapImage)>> {
        let context = self.lightmap_context(package)?;
        let mut ambient_cache = HashMap::new();
        let mut selection = Vec::new();
        for lightmap_index in 0..self.light_maps.len() {
            if let Some(selected) = selected
                && !selected(lightmap_index)?
            {
                continue;
            }
            let ambient = self.lightmap_ambient(
                package,
                context.zones[lightmap_index],
                context.level_ambient,
                &mut ambient_cache,
            )?;
            selection.push((lightmap_index, ambient));
        }
        // Each image reads only shared state, so they build in parallel and
        // keep their order; the first error in that order is reported.
        selection
            .par_iter()
            .map_init(
                || LightLookup::new(lights),
                |light_cache, &(lightmap_index, ambient)| {
                    let image = self.build_lightmap(
                        package,
                        lightmap_index,
                        context.surfaces[lightmap_index],
                        ambient,
                        brightnesses,
                        light_cache,
                        animation,
                    )?;
                    Ok((lightmap_index, image))
                },
            )
            .collect::<Vec<_>>()
            .into_iter()
            .collect()
    }

    /// The first surface of each light map, in BSP node order.
    fn lightmap_surfaces(&self) -> Result<Vec<Option<usize>>> {
        let mut lightmap_surfaces = vec![None; self.light_maps.len()];
        for node in &self.nodes {
            let surface_index = index(node.surface, self.surfaces.len(), "node surface")?;
            let lightmap = self.surfaces[surface_index].light_map;
            let Ok(lightmap_index) = usize::try_from(lightmap) else {
                continue;
            };
            let slot = lightmap_surfaces
                .get_mut(lightmap_index)
                .ok_or(Error::InvalidIndex {
                    field: "surface lightmap",
                    value: lightmap,
                    length: self.light_maps.len(),
                })?;
            slot.get_or_insert(surface_index);
        }
        Ok(lightmap_surfaces)
    }

    fn lightmap_context(&self, package: &Package) -> Result<LightmapContext> {
        let mut lightmap_surfaces = vec![None; self.light_maps.len()];
        let mut lightmap_zones = vec![None; self.light_maps.len()];
        for node in &self.nodes {
            let surface_index = index(node.surface, self.surfaces.len(), "node surface")?;
            let lightmap = self.surfaces[surface_index].light_map;
            let Ok(lightmap_index) = usize::try_from(lightmap) else {
                continue;
            };
            if lightmap_index >= self.light_maps.len() {
                return Err(Error::InvalidIndex {
                    field: "surface lightmap",
                    value: lightmap,
                    length: self.light_maps.len(),
                });
            }
            lightmap_surfaces[lightmap_index].get_or_insert(surface_index);
            let zone = node.zones[1];
            if let Ok(zone) = usize::try_from(zone)
                && zone < self.zones.len()
            {
                lightmap_zones[lightmap_index].get_or_insert(zone);
            }
        }
        Ok(LightmapContext {
            surfaces: lightmap_surfaces,
            zones: lightmap_zones,
            level_ambient: decode_level_ambient(package)?,
        })
    }

    fn lightmap_ambient(
        &self,
        package: &Package,
        zone: Option<usize>,
        level_ambient: AmbientLight,
        cache: &mut HashMap<usize, AmbientLight>,
    ) -> Result<AmbientLight> {
        match zone
            .and_then(|zone| self.zones.get(zone))
            .map(|zone| zone.actor)
        {
            Some(ObjectReference::Export(export_index)) => {
                if let Some(ambient) = cache.get(&export_index) {
                    Ok(*ambient)
                } else {
                    let ambient = decode_ambient(package, export_index)?;
                    cache.insert(export_index, ambient);
                    Ok(ambient)
                }
            }
            _ => Ok(level_ambient),
        }
    }

    fn authored_lightmap(
        &self,
        package: &Package,
        lightmap_index: usize,
        has_surface: bool,
        ambient: AmbientLight,
        light_cache: &mut LightLookup<'_>,
        list: LightList<'_>,
    ) -> Result<AuthoredLightmap> {
        let mut lights = Vec::new();
        if has_surface {
            let (width, height) =
                lightmap_dimensions(lightmap_index, self.light_maps[lightmap_index].clamp)?;
            for (export_index, light, shadow) in self.surface_lights(
                package,
                lightmap_index,
                (width, height),
                &HashMap::new(),
                light_cache,
                true,
                list,
            )? {
                lights.push(AuthoredLight {
                    export_index,
                    location: light.location,
                    rotation: light.rotation,
                    light_type: light.light_type,
                    effect: light.effect,
                    brightness: light.brightness,
                    hue: light.hue,
                    saturation: light.saturation,
                    radius: light.radius,
                    world_radius: light.world_radius(),
                    radius_inner: light.radius_inner,
                    cone: light.cone,
                    period: light.period,
                    phase: light.phase,
                    dark: light.dark,
                    special_lit: light.special_lit,
                    volume_brightness: light.volume_brightness,
                    volume_fog: light.volume_fog,
                    volume_radius: light.volume_radius,
                    visibility: LightVisibility {
                        width: width as u32,
                        height: height as u32,
                        values: shadow
                            .into_iter()
                            .map(|value| (value.clamp(0.0, 2.0) * 127.5 + 0.5) as u8)
                            .collect(),
                    },
                });
            }
        }
        Ok(AuthoredLightmap {
            ambient: lightmap_ambient_color(ambient.hue, ambient.saturation, ambient.brightness),
            lights,
            special_lit: false,
        })
    }

    /// Lights one light map of a mover's brush model.
    ///
    /// `Engine.dll`'s moving-brush tracker (`0x10395c50` in HP2) adds each
    /// brush polygon to the level BSP as a new surface whose `iLightMap` is
    /// the polygon's `iBrushPoly`, and `Render.dll` (`0x10b07526`) reads the
    /// light map of such a dynamic surface from `Actor->Brush` instead of the
    /// level model. `frame` is the polygon's world-space texture frame, and
    /// `world` supplies the ambient light of the zone in front of `center`.
    ///
    /// `source` picks the lights. An ordinary mover uses the light map's
    /// baked light list and shadow bits. For a `bDynamicLightMover`
    /// (HP2 actor `+0x340` bit `0x20`, HP1 `+0x2d0` bit `0x10`), `Render.dll`
    /// (HP2 `0x10b075e2`, HP1 decompile lines 20985-21004) instead walks the
    /// world lights permeating the mover's leaf (HP2 `+0xb8`, HP1 `+0xa4`;
    /// none when it is -1). It adds those whose `Location` lies in front of
    /// the surface, `(Location - Base) . Normal > 0`, and whose `bSpecialLit`
    /// matches the mover's (HP2 `+0x214`, HP1 `+0x1f0` bit 0), without
    /// shadow bits. The visibility map of a light without shadow bits is
    /// filled with `0x7f` (HP1 `0x10b02970`).
    #[allow(clippy::too_many_arguments)]
    pub fn brush_lightmap(
        &self,
        package: &Package,
        world: &Model,
        lightmap_index: usize,
        frame: SurfaceFrame,
        center: Vec3,
        source: MoverLightSource,
        lights: &HashMap<usize, LightActor>,
        brightnesses: &HashMap<usize, u8>,
        animation: &LightAnimation,
    ) -> Result<BrushLightmap> {
        let list = match source {
            MoverLightSource::Baked => LightList::Baked,
            MoverLightSource::Leaf { leaf, special_lit } => LightList::Leaf {
                world,
                leaf,
                special_lit,
                frame,
            },
        };
        index(
            i32::try_from(lightmap_index).unwrap_or(i32::MAX),
            self.light_maps.len(),
            "brush polygon lightmap",
        )?;
        let zone = world.zone_at(center + frame.normal.normalize_or_zero());
        let ambient = match world.zones.get(zone).map(|zone| zone.actor) {
            Some(ObjectReference::Export(export_index)) => decode_ambient(package, export_index)?,
            _ => decode_level_ambient(package)?,
        };
        let mut light_cache = LightLookup::new(lights);
        Ok(BrushLightmap {
            image: self.light_surface(
                package,
                lightmap_index,
                Some(frame),
                ambient,
                brightnesses,
                &mut light_cache,
                animation,
                list,
            )?,
            authored: self.authored_lightmap(
                package,
                lightmap_index,
                true,
                ambient,
                &mut light_cache,
                list,
            )?,
        })
    }

    /// Whether the serialized light list of `lightmap_index` names
    /// `light_export`.
    pub fn lightmap_uses_light(&self, lightmap_index: usize, light_export: usize) -> Result<bool> {
        let lightmap = &self.light_maps[lightmap_index];
        let Ok(mut list_index) = usize::try_from(lightmap.light_actors) else {
            return if lightmap.light_actors == -1 {
                Ok(false)
            } else {
                Err(Error::InvalidLightList {
                    index: lightmap_index,
                    offset: lightmap.light_actors,
                    length: self.lights.len(),
                })
            };
        };
        loop {
            let reference = *self.lights.get(list_index).ok_or(Error::InvalidLightList {
                index: lightmap_index,
                offset: lightmap.light_actors,
                length: self.lights.len(),
            })?;
            list_index += 1;
            match reference {
                ObjectReference::None => return Ok(false),
                ObjectReference::Export(export_index) if export_index == light_export => {
                    return Ok(true);
                }
                _ => {}
            }
        }
    }

    fn build_lightmap(
        &self,
        package: &Package,
        lightmap_index: usize,
        surface_index: Option<usize>,
        ambient: AmbientLight,
        brightnesses: &HashMap<usize, u8>,
        light_cache: &mut LightLookup<'_>,
        animation: &LightAnimation,
    ) -> Result<LightmapImage> {
        let frame = surface_index
            .map(|surface_index| self.surface_frame(surface_index))
            .transpose()?;
        self.light_surface(
            package,
            lightmap_index,
            frame,
            ambient,
            brightnesses,
            light_cache,
            animation,
            LightList::Baked,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn light_surface(
        &self,
        package: &Package,
        lightmap_index: usize,
        frame: Option<SurfaceFrame>,
        ambient: AmbientLight,
        brightnesses: &HashMap<usize, u8>,
        light_cache: &mut LightLookup<'_>,
        animation: &LightAnimation,
        list: LightList<'_>,
    ) -> Result<LightmapImage> {
        let lightmap = &self.light_maps[lightmap_index];
        let (width, height) = lightmap_dimensions(lightmap_index, lightmap.clamp)?;
        if !lightmap.scale[0].is_finite()
            || !lightmap.scale[1].is_finite()
            || lightmap.scale[0] <= 0.0
            || lightmap.scale[1] <= 0.0
        {
            return Err(Error::InvalidLightmapScale {
                index: lightmap_index,
                u: lightmap.scale[0],
                v: lightmap.scale[1],
            });
        }
        let mut pixels =
            vec![
                lightmap_ambient_color(ambient.hue, ambient.saturation, ambient.brightness);
                width * height
            ];
        let Some(SurfaceFrame {
            base,
            texture_u,
            texture_v,
            normal,
        }) = frame
        else {
            return Ok(lightmap_image(width, height, &pixels));
        };
        let normal = normal.normalize_or_zero();
        let locations = lightmap_locations(
            lightmap_index,
            lightmap,
            base,
            texture_u,
            texture_v,
            width,
            height,
        )?;

        for (key, light, shadow) in self.surface_lights(
            package,
            lightmap_index,
            (width, height),
            brightnesses,
            light_cache,
            false,
            list,
        )? {
            add_light(
                &mut pixels,
                &locations,
                normal,
                &shadow,
                light,
                key,
                animation,
            );
        }
        Ok(lightmap_image(width, height, &pixels))
    }

    #[allow(clippy::too_many_arguments)]
    fn surface_lights(
        &self,
        package: &Package,
        lightmap_index: usize,
        dimensions: (usize, usize),
        brightnesses: &HashMap<usize, u8>,
        light_cache: &mut LightLookup<'_>,
        include_inactive: bool,
        list: LightList<'_>,
    ) -> Result<Vec<(usize, LightActor, Vec<f32>)>> {
        match list {
            LightList::Baked => self.lightmap_lights(
                package,
                lightmap_index,
                dimensions,
                brightnesses,
                light_cache,
                include_inactive,
            ),
            LightList::Leaf {
                world,
                leaf,
                special_lit,
                frame,
            } => leaf_lights(
                world,
                leaf,
                special_lit,
                frame,
                dimensions.0 * dimensions.1,
                include_inactive,
                |export_index| {
                    let mut light = light_cache.get(package, export_index)?;
                    if let Some(&brightness) = brightnesses.get(&export_index) {
                        light.brightness = brightness;
                    }
                    Ok(light)
                },
            ),
        }
    }

    fn lightmap_lights(
        &self,
        package: &Package,
        lightmap_index: usize,
        dimensions: (usize, usize),
        brightnesses: &HashMap<usize, u8>,
        light_cache: &mut LightLookup<'_>,
        include_inactive: bool,
    ) -> Result<Vec<(usize, LightActor, Vec<f32>)>> {
        let (width, height) = dimensions;
        let lightmap = &self.light_maps[lightmap_index];
        let Ok(mut list_index) = usize::try_from(lightmap.light_actors) else {
            return if lightmap.light_actors == -1 {
                Ok(Vec::new())
            } else {
                Err(Error::InvalidLightList {
                    index: lightmap_index,
                    offset: lightmap.light_actors,
                    length: self.lights.len(),
                })
            };
        };
        let mut result = Vec::new();
        let mut shadow_index = 0;
        loop {
            let reference = *self.lights.get(list_index).ok_or(Error::InvalidLightList {
                index: lightmap_index,
                offset: lightmap.light_actors,
                length: self.lights.len(),
            })?;
            list_index += 1;
            if reference == ObjectReference::None {
                break;
            }
            if let ObjectReference::Export(export_index) = reference {
                let mut light = light_cache.get(package, export_index)?;
                if let Some(&brightness) = brightnesses.get(&export_index) {
                    light.brightness = brightness;
                }
                // Authored lists keep every light so runtime `LightType` and
                // `LightBrightness` changes can turn it on.
                if include_inactive || (light.light_type != 0 && light.brightness != 0) {
                    result.push((
                        export_index,
                        light,
                        self.shadowmap(lightmap_index, shadow_index, width, height)?,
                    ));
                }
            }
            shadow_index += 1;
        }
        Ok(result)
    }

    fn shadowmap(
        &self,
        lightmap_index: usize,
        shadow_index: usize,
        width: usize,
        height: usize,
    ) -> Result<Vec<f32>> {
        let lightmap = &self.light_maps[lightmap_index];
        let pitch = width.div_ceil(8);
        let mask_size = pitch
            .checked_mul(height)
            .ok_or(Error::InvalidLightmapDimensions {
                index: lightmap_index,
                width: lightmap.clamp[0],
                height: lightmap.clamp[1],
            })?;
        let data_offset =
            usize::try_from(lightmap.data_offset).map_err(|_| Error::InvalidLightBits {
                index: lightmap_index,
                start: 0,
                end: mask_size,
                length: self.light_bits.len(),
            })?;
        let start = shadow_index
            .checked_mul(mask_size)
            .and_then(|offset| data_offset.checked_add(offset))
            .ok_or(Error::InvalidLightBits {
                index: lightmap_index,
                start: data_offset,
                end: usize::MAX,
                length: self.light_bits.len(),
            })?;
        let end = start
            .checked_add(mask_size)
            .ok_or(Error::InvalidLightBits {
                index: lightmap_index,
                start,
                end: usize::MAX,
                length: self.light_bits.len(),
            })?;
        let bits = self
            .light_bits
            .get(start..end)
            .ok_or(Error::InvalidLightBits {
                index: lightmap_index,
                start,
                end,
                length: self.light_bits.len(),
            })?;
        Ok(blur_shadow_bits(bits, width, height))
    }
}

fn lightmap_dimensions(index: usize, clamp: [i32; 2]) -> Result<(usize, usize)> {
    let width = usize::try_from(clamp[0]).ok();
    let height = usize::try_from(clamp[1]).ok();
    match (width, height) {
        (Some(width), Some(height)) if width != 0 && height != 0 => Ok((width, height)),
        _ => Err(Error::InvalidLightmapDimensions {
            index,
            width: clamp[0],
            height: clamp[1],
        }),
    }
}

#[allow(clippy::too_many_arguments)]
fn lightmap_locations(
    lightmap_index: usize,
    lightmap: &crate::LightMap,
    base: Vec3,
    texture_u: Vec3,
    texture_v: Vec3,
    width: usize,
    height: usize,
) -> Result<Vec<Vec3>> {
    let pan_u = texture_u.dot(base) + lightmap.pan.x - 0.5 * lightmap.scale[0];
    let pan_v = texture_v.dot(base) + lightmap.pan.y - 0.5 * lightmap.scale[1];
    let points = [base, base + texture_u, base + texture_v];
    let coordinates = points.map(|point| {
        glam::Vec2::new(
            (texture_u.dot(point) - pan_u) / lightmap.scale[0],
            (texture_v.dot(point) - pan_v) / lightmap.scale[1],
        )
    });
    let left_step = (coordinates[2].x - coordinates[0].x) / (coordinates[2].y - coordinates[0].y);
    let right_step = (coordinates[2].x - coordinates[1].x) / (coordinates[2].y - coordinates[1].y);
    let mut locations = Vec::with_capacity(width * height);
    for y in 0..height {
        let sample_y = y as f32 + 0.5;
        let mut x0 = coordinates[0].x + left_step * (sample_y - coordinates[0].y) + 0.5;
        let mut x1 = coordinates[1].x + right_step * (sample_y - coordinates[1].y) + 0.5;
        let t0 = (sample_y - coordinates[0].y) / (coordinates[2].y - coordinates[0].y);
        let t1 = (sample_y - coordinates[1].y) / (coordinates[2].y - coordinates[1].y);
        let mut point0 = points[0].lerp(points[2], t0);
        let mut point1 = points[1].lerp(points[2], t1);
        if x1 < x0 {
            std::mem::swap(&mut x0, &mut x1);
            std::mem::swap(&mut point0, &mut point1);
        }
        for x in 0..width {
            let t = (x as f32 + 0.5 - x0) / (x1 - x0);
            locations.push(point0.lerp(point1, t));
        }
    }
    if locations.iter().any(|point| !point.is_finite()) {
        return Err(Error::InvalidLightmapScale {
            index: lightmap_index,
            u: lightmap.scale[0],
            v: lightmap.scale[1],
        });
    }
    Ok(locations)
}

/// The lights `Render.dll` lights a `bDynamicLightMover`'s light map with
/// (see `Model::brush_lightmap`): the `world` lights permeating `leaf` in
/// front of the surface and of the mover's `bSpecialLit`, each unshadowed.
/// `light` resolves a light export.
fn leaf_lights(
    world: &Model,
    leaf: Option<usize>,
    special_lit: bool,
    frame: SurfaceFrame,
    texels: usize,
    include_inactive: bool,
    mut light: impl FnMut(usize) -> Result<LightActor>,
) -> Result<Vec<(usize, LightActor, Vec<f32>)>> {
    let Some(first) = leaf
        .and_then(|leaf| world.leaves.get(leaf))
        .and_then(|leaf| usize::try_from(leaf.permeating).ok())
    else {
        return Ok(Vec::new());
    };
    let normal = frame.normal.normalize_or_zero();
    let mut result = Vec::new();
    for reference in world.lights.iter().skip(first) {
        let ObjectReference::Export(export_index) = *reference else {
            break;
        };
        let light = light(export_index)?;
        if (light.location - frame.base).dot(normal) <= 0.0 || light.special_lit != special_lit {
            continue;
        }
        if include_inactive || (light.light_type != 0 && light.brightness != 0) {
            result.push((export_index, light, vec![DYNAMIC_LIGHT_VISIBILITY; texels]));
        }
    }
    Ok(result)
}

fn blur_shadow_bits(bits: &[u8], width: usize, height: usize) -> Vec<f32> {
    let pitch = width.div_ceil(8);
    let mut source = vec![0.0; width * height];
    for y in 0..height {
        for x in 0..width {
            source[y * width + x] = f32::from(bits[y * pitch + x / 8] & (1 << (x & 7)) != 0);
        }
    }
    const WEIGHTS: [f32; 9] = [0.125, 0.25, 0.125, 0.25, 0.5, 0.25, 0.125, 0.25, 0.125];
    let mut result = vec![0.0; width * height];
    for y in 0..height {
        for x in 0..width {
            let mut value = 0.0;
            for offset_y in -1..=1 {
                let sample_y = y.saturating_add_signed(offset_y).min(height - 1);
                for offset_x in -1..=1 {
                    let sample_x = x.saturating_add_signed(offset_x).min(width - 1);
                    let weight = WEIGHTS[((offset_y + 1) * 3 + offset_x + 1) as usize];
                    value += source[sample_y * width + sample_x] * weight;
                }
            }
            result[y * width + x] = value;
        }
    }
    result
}

/// Adds one light to a light map. `key` identifies the light for
/// `LT_Flicker`'s random entry.
#[allow(clippy::too_many_arguments)]
fn add_light(
    pixels: &mut [Vec3],
    locations: &[Vec3],
    normal: Vec3,
    shadow: &[f32],
    light: LightActor,
    key: usize,
    animation: &LightAnimation,
) {
    let radius = light.world_radius();
    let radius_squared = radius * radius;
    let color = hsv_color(light.hue, light.saturation, 255) * animation.brightness(&light, key);
    if color == Vec3::ZERO {
        return;
    }
    let spot_direction = spotlight_direction(light.rotation);
    let wave_offset = animation.wave_offset(&light);
    for (texel, ((pixel, point), &shadow)) in
        pixels.iter_mut().zip(locations).zip(shadow).enumerate()
    {
        let direction = light.location - *point;
        let distance_squared = direction.length_squared();
        let distance = distance_squared.sqrt();
        let illumination = match light.effect {
            13 if distance_squared < radius_squared => {
                shadow * non_incidence_falloff(distance / radius, light.inner_falloff_scale())
            }
            13 => 0.0,
            // LE_SlowWave and LE_FastWave (HP1 `0x10b04360`, `0x10b04700`):
            // the non-incidence falloff times a travelling wave.
            5 | 6 if distance_squared < radius_squared => {
                let scale = if light.effect == 5 { 1024.0 } else { 512.0 };
                shadow
                    * non_incidence_falloff(distance / radius, light.inner_falloff_scale())
                    * wave_factor(distance, scale, wave_offset)
            }
            5 | 6 => 0.0,
            // LE_Interference (HP1 `0x10b05330`).
            16 if distance_squared < radius_squared => {
                shadow
                    * non_incidence_falloff(distance / radius, light.inner_falloff_scale())
                    * interference_factor(-direction, wave_offset)
            }
            16 => 0.0,
            14 => {
                let normalized = distance / radius;
                shadow
                    * if (0.8..1.0).contains(&normalized) {
                        1.0 - 10.0 * (normalized - 0.9).abs()
                    } else {
                        0.0
                    }
            }
            17 => {
                let planar = direction.x * direction.x + direction.y * direction.y;
                shadow * (1.0 - planar / radius_squared).max(0.0)
            }
            8 | 12 => {
                let normalized_distance = distance_squared / radius_squared;
                if normalized_distance >= 1.0 || light.cone == 0 || distance == 0.0 {
                    0.0
                } else {
                    let outer = 1.0 - f32::from(light.cone) / 255.0;
                    let cosine = (direction / distance).dot(spot_direction);
                    let spot = (1.0 - ((1.0 - cosine) / (1.0 - outer)).min(1.0)).max(0.0);
                    shadow
                        * distance_falloff(normalized_distance)
                        * (direction / distance).dot(normal).abs()
                        * spot
                        * spot
                }
            }
            4 => 0.0,
            effect
                if uses_default_light_falloff(effect)
                    && distance_squared < radius_squared
                    && distance != 0.0 =>
            {
                shadow
                    * default_light_falloff(
                        distance_squared / radius_squared,
                        (direction / distance).dot(normal),
                        light.inner_falloff_scale(),
                    )
            }
            _ if distance_squared < radius_squared && distance != 0.0 => {
                shadow
                    * distance_falloff(distance_squared / radius_squared)
                    * (direction / distance).dot(normal).abs()
            }
            _ => 0.0,
        };
        let illumination = illumination * animation.waver(light.effect, texel);
        let contribution = (color * illumination).min(Vec3::ONE);
        if light.dark {
            *pixel = (*pixel - contribution).max(Vec3::ZERO);
        } else {
            *pixel += contribution;
        }
    }
}

fn spotlight_direction(rotation: crate::Rotator) -> Vec3 {
    let radians = rotation.radians();
    let (sin_pitch, cos_pitch) = radians.x.sin_cos();
    let (sin_yaw, cos_yaw) = radians.y.sin_cos();
    Vec3::new(-cos_pitch * cos_yaw, cos_pitch * sin_yaw, sin_pitch)
}

fn distance_falloff(distance_squared: f32) -> f32 {
    let value = (distance_squared + 0.0001).sqrt();
    ((1.0 + 2.0 * value.powi(3) - 3.0 * value.powi(2)) / value).min(1.0)
}

fn lightmap_image(width: usize, height: usize, pixels: &[Vec3]) -> LightmapImage {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for color in pixels {
        for channel in color.to_array() {
            rgba.push((channel.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
        rgba.push(255);
    }
    LightmapImage {
        width: width as u32,
        height: height as u32,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn animated_light(light_type: u8, effect: u8) -> LightActor {
        LightActor {
            location: Vec3::new(40.0, 0.0, 0.0),
            light_type,
            effect,
            brightness: 255,
            saturation: 255,
            radius: 8,
            period: 32,
            ..LightActor::default()
        }
    }

    fn lit(light: LightActor, animation: &LightAnimation) -> Vec<Vec3> {
        let locations = (0..32)
            .map(|step| Vec3::new(0.0, step as f32 * 4.0, 0.0))
            .collect::<Vec<_>>();
        let mut pixels = vec![Vec3::ZERO; locations.len()];
        add_light(
            &mut pixels,
            &locations,
            Vec3::X,
            &vec![1.0; locations.len()],
            light,
            0,
            animation,
        );
        pixels
    }

    #[test]
    fn animated_lights_change_light_maps_over_time() {
        for (light_type, effect) in [(2, 0), (7, 0), (1, 5), (1, 6), (1, 16)] {
            let light = animated_light(light_type, effect);
            let mut animation = LightAnimation::default();
            animation.tick(1.0);
            let before = lit(light, &animation);
            animation.tick(1.3);
            let after = lit(light, &animation);
            assert!(before.iter().any(|pixel| *pixel != Vec3::ZERO));
            assert_ne!(before, after, "type {light_type} effect {effect}");
        }
    }

    #[test]
    fn wavers_scale_each_texel_by_its_random_entry() {
        let steady = animated_light(1, 0);
        let mut animation = LightAnimation::default();
        animation.tick(2.0);
        let base = lit(steady, &animation);
        for effect in [1, 2, 3] {
            let waver = lit(LightActor { effect, ..steady }, &animation);
            for (texel, (waver, base)) in waver.iter().zip(&base).enumerate() {
                let expected = *base * animation.waver(effect, texel);
                assert!((*waver - expected).length() < 0.000_01);
            }
        }
    }

    fn permeated_world(lights: &[usize]) -> Model {
        let mut world = Model {
            bounds: crate::PrimitiveBounds {
                minimum: Vec3::ZERO,
                maximum: Vec3::ZERO,
                valid: false,
                sphere: [0.0; 4],
            },
            vectors: Vec::new(),
            points: Vec::new(),
            nodes: Vec::new(),
            surfaces: Vec::new(),
            vertices: Vec::new(),
            shared_side_count: 0,
            zones: Vec::new(),
            polys: ObjectReference::None,
            light_maps: Vec::new(),
            light_bits: Vec::new(),
            collision_bounds: Vec::new(),
            leaf_hulls: Vec::new(),
            leaves: Vec::new(),
            lights: Vec::new(),
            root_outside: false,
            linked: true,
        };
        world.leaves = vec![
            crate::ConvexLeaf {
                zone: 0,
                permeating: 2,
                volumetric: -1,
                visible_zones: 0,
            },
            crate::ConvexLeaf {
                zone: 0,
                permeating: -1,
                volumetric: -1,
                visible_zones: 0,
            },
        ];
        // Leaf 0's list starts after another leaf's terminated list.
        world.lights = vec![ObjectReference::Export(99), ObjectReference::None];
        world
            .lights
            .extend(lights.iter().map(|&export| ObjectReference::Export(export)));
        world.lights.push(ObjectReference::None);
        world
    }

    #[test]
    fn dynamic_light_movers_take_unshadowed_leaf_lights_in_front_of_the_surface() {
        let world = permeated_world(&[1, 2, 3, 4]);
        let light = |x: f32, special_lit: bool, brightness: u8| LightActor {
            location: Vec3::new(x, 0.0, 0.0),
            light_type: 1,
            brightness,
            special_lit,
            ..LightActor::default()
        };
        let lights = HashMap::from([
            (1, light(10.0, false, 64)),
            // Behind the surface.
            (2, light(-10.0, false, 64)),
            // Another `bSpecialLit` class.
            (3, light(10.0, true, 64)),
            // Off until a runtime change.
            (4, light(10.0, false, 0)),
            (99, light(10.0, false, 64)),
        ]);
        let frame = SurfaceFrame {
            base: Vec3::ZERO,
            texture_u: Vec3::Y,
            texture_v: Vec3::Z,
            normal: Vec3::X * 2.0,
        };
        let get = |export: usize| Ok(lights[&export]);
        let keys = |list: Vec<(usize, LightActor, Vec<f32>)>| {
            list.into_iter().map(|(key, _, _)| key).collect::<Vec<_>>()
        };

        let lit = leaf_lights(&world, Some(0), false, frame, 4, false, get).unwrap();
        assert_eq!(lit.len(), 1);
        assert_eq!(lit[0].0, 1);
        assert_eq!(lit[0].2, vec![DYNAMIC_LIGHT_VISIBILITY; 4]);
        assert_eq!(
            keys(leaf_lights(&world, Some(0), false, frame, 4, true, get).unwrap()),
            [1, 4]
        );
        assert_eq!(
            keys(leaf_lights(&world, Some(0), true, frame, 4, false, get).unwrap()),
            [3]
        );
        // A leaf without permeating lights, or no leaf, lights nothing.
        assert!(
            leaf_lights(&world, Some(1), false, frame, 4, true, get)
                .unwrap()
                .is_empty()
        );
        assert!(
            leaf_lights(&world, None, false, frame, 4, true, get)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn shadow_mask_uses_little_endian_bits_and_ue1_blur() {
        assert_eq!(blur_shadow_bits(&[0b0000_0001], 1, 1), vec![2.0]);
        assert_eq!(blur_shadow_bits(&[0b0000_0010], 1, 1), vec![0.0]);
    }

    #[test]
    fn zero_brightness_removes_the_authored_lightmap_contribution() {
        let mut light = LightActor {
            location: Vec3::new(25.0, 0.0, 0.0),
            light_type: 1,
            brightness: 64,
            saturation: 255,
            radius: 64,
            ..Default::default()
        };
        let locations = [Vec3::ZERO];
        let shadow = [1.0];
        let mut authored = [Vec3::ZERO];
        add_light(
            &mut authored,
            &locations,
            Vec3::X,
            &shadow,
            light,
            0,
            &LightAnimation::default(),
        );
        assert!(authored[0].length_squared() > 0.0);

        light.brightness = 0;
        let mut dark = [Vec3::ZERO];
        add_light(
            &mut dark,
            &locations,
            Vec3::X,
            &shadow,
            light,
            0,
            &LightAnimation::default(),
        );
        assert_eq!(dark[0], Vec3::ZERO);
    }

    #[test]
    fn dark_light_subtracts_and_clamps_the_authored_contribution() {
        let light = LightActor {
            location: Vec3::new(25.0, 0.0, 0.0),
            light_type: 1,
            brightness: 64,
            saturation: 255,
            radius: 64,
            dark: true,
            ..Default::default()
        };
        let mut pixels = [Vec3::splat(0.1)];
        add_light(
            &mut pixels,
            &[Vec3::ZERO],
            Vec3::X,
            &[1.0],
            light,
            0,
            &LightAnimation::default(),
        );
        assert_eq!(pixels[0], Vec3::ZERO);
    }

    #[test]
    fn draw_scale_above_one_widens_the_world_light_radius() {
        let light = LightActor {
            radius: 6,
            draw_scale: 15.0,
            ..Default::default()
        };
        assert_eq!(light.world_radius(), 15.0 * 7.0 * 25.0);
        let small = LightActor {
            radius: 6,
            draw_scale: 0.2,
            ..Default::default()
        };
        assert_eq!(small.world_radius(), 7.0 * 25.0);

        let near_far_light = LightActor {
            location: Vec3::new(500.0, 0.0, 0.0),
            light_type: 1,
            brightness: 255,
            saturation: 255,
            radius: 6,
            ..Default::default()
        };
        let mut unscaled = [Vec3::ZERO];
        add_light(
            &mut unscaled,
            &[Vec3::ZERO],
            Vec3::X,
            &[1.0],
            near_far_light,
            0,
            &LightAnimation::default(),
        );
        assert_eq!(unscaled[0], Vec3::ZERO);
        let mut scaled = [Vec3::ZERO];
        add_light(
            &mut scaled,
            &[Vec3::ZERO],
            Vec3::X,
            &[1.0],
            LightActor {
                draw_scale: 15.0,
                ..near_far_light
            },
            0,
            &LightAnimation::default(),
        );
        assert!(scaled[0].length_squared() > 0.0);
    }

    #[test]
    fn default_falloff_is_smooth_times_cosine_scaled_by_the_inner_radius() {
        // Half the radius away along the normal: 1 + 2/8 - 3/4 = 0.5.
        assert!((default_light_falloff(0.25, 1.0, 1.0) - 0.5).abs() < 1e-6);
        assert!((default_light_falloff(0.25, -0.5, 1.0) - 0.25).abs() < 1e-6);
        assert_eq!(default_light_falloff(1.0, 1.0, 1.0), 0.0);
        // LE_NonIncidence ignores incidence and clamps after the inner scale.
        assert_eq!(non_incidence_falloff(0.0, 1.0), 1.0);
        assert_eq!(non_incidence_falloff(0.5, 1.0), 0.5);
        assert_eq!(non_incidence_falloff(1.0, 1.0), 0.0);
        assert_eq!(non_incidence_falloff(0.5, 4.0), 1.0);
        // LightRadiusInner 156 scales by 2.56 and clamps at one.
        let scale = LightActor {
            radius_inner: 156,
            ..Default::default()
        }
        .inner_falloff_scale();
        assert!((scale - 2.56).abs() < 1e-6);
        assert_eq!(default_light_falloff(0.25, 1.0, scale), 1.0);
        assert!((default_light_falloff(0.25, 0.25, scale) - 0.32).abs() < 1e-6);
    }

    #[test]
    fn default_effect_lights_texels_with_the_retail_falloff() {
        let light = LightActor {
            location: Vec3::new(100.0, 0.0, 0.0),
            light_type: 1,
            brightness: 255,
            saturation: 0,
            radius: 7,
            ..Default::default()
        };
        let mut pixels = [Vec3::ZERO];
        add_light(
            &mut pixels,
            &[Vec3::ZERO],
            Vec3::X,
            &[1.0],
            light,
            0,
            &LightAnimation::default(),
        );
        let expected = crate::light_color(0, 0, 255) * (1.0 + 2.0 * 0.125 - 3.0 * 0.25);
        assert!(
            (pixels[0] - expected).abs().max_element() < 1e-5,
            "{}",
            pixels[0]
        );
    }
}
