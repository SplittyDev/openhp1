//! Authored light-shaft actors: translucent streak meshes that a game places
//! to fake sunbeams. HP2's `LightRay` family is the shipped example; see
//! `docs/hp2-light-shafts.md`.
//!
//! The game names the classes; this module never infers them. Given an actor,
//! it recovers the shaft from what retail draws: the actor's current triangles,
//! the streak direction and bright end of their skins, and the actor lighting
//! baked into the vertex colors.

use std::collections::HashMap;

use glam::{Vec2, Vec3};

use crate::{LoadedScene, RenderScene, TextureImage};

/// Streaks must vary at least this much more across than along their axis.
const STREAK_ANISOTROPY: f32 = 1.2;
/// The luminance centroid must sit this far from the middle of the streak axis
/// for the skin to have a bright end.
const BRIGHT_END_BIAS: f32 = 0.02;
/// Minimum agreement between the triangles' streak directions, as the length of
/// their area-weighted mean unit direction.
const AXIS_COHERENCE: f32 = 0.8;

/// One authored shaft in Unreal coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightShaft {
    /// Center of the bright end's cross-section.
    pub origin: Vec3,
    /// Unit direction from the bright end toward the dim end.
    pub axis: Vec3,
    pub length: f32,
    /// Half extents of the cross-section, perpendicular to `axis` and to each
    /// other.
    pub half_extents: [Vec3; 2],
    /// Area-weighted mean actor lighting of the shaft's vertices, in display
    /// space.
    pub color: Vec3,
    /// Area-weighted mean luminance of the skins, from 0 to 1.
    pub skin_luminance: f32,
}

/// Which texture axis a skin's streaks run along, and its bright end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreakProfile {
    /// Whether the streaks run along V rather than U.
    pub along_v: bool,
    /// Whether the bright end is at coordinate zero of that axis.
    pub bright_at_zero: bool,
    pub mean_luminance: f32,
}

/// Cached [`StreakProfile`] results by texture index.
#[derive(Clone, Debug, Default)]
pub struct StreakProfiles(HashMap<usize, Option<StreakProfile>>);

impl StreakProfiles {
    pub fn get(&mut self, textures: &[TextureImage], texture: usize) -> Option<StreakProfile> {
        *self
            .0
            .entry(texture)
            .or_insert_with(|| textures.get(texture).and_then(streak_profile))
    }

    /// Forgets textures whose pixels changed.
    pub fn invalidate(&mut self, changed: &[usize]) {
        for texture in changed {
            self.0.remove(texture);
        }
    }
}

impl LoadedScene {
    /// Actors whose class is one of `classes`, compared case-insensitively.
    pub fn actors_with_classes(&self, classes: &[&str]) -> Vec<usize> {
        self.actors
            .iter()
            .enumerate()
            .filter(|(_, actor)| {
                classes
                    .iter()
                    .any(|class| actor.class_name.eq_ignore_ascii_case(class))
            })
            .map(|(index, _)| index)
            .collect()
    }
}

/// Recovers an actor's shaft from its currently submitted triangles, or `None`
/// when it is not drawn or its skins and geometry do not agree on one axis.
pub fn light_shaft(
    scene: &RenderScene,
    actor_index: usize,
    profiles: &mut StreakProfiles,
) -> Option<LightShaft> {
    let mut direction_sum = Vec3::ZERO;
    let mut area_sum = 0.0;
    let mut color_sum = Vec3::ZERO;
    let mut luminance_sum = 0.0;
    let mut points = Vec::new();
    for submission in scene
        .actor_submissions
        .iter()
        .filter(|submission| submission.actor_index == actor_index)
    {
        let start_triangle = submission.indices.start / 3;
        let triangles = scene.mesh.indices.get(submission.indices.clone())?;
        for (offset, triangle) in triangles.chunks_exact(3).enumerate() {
            let surface = *scene.mesh.triangle_surfaces.get(start_triangle + offset)?;
            let Some(texture) = scene
                .surface_materials
                .get(surface)
                .and_then(|material| material.texture)
            else {
                continue;
            };
            let Some(profile) = profiles.get(&scene.textures, texture) else {
                continue;
            };
            let image = &scene.textures[texture];
            let texture_size = Vec2::new(
                image.logical_width.max(1) as f32,
                image.logical_height.max(1) as f32,
            );
            let vertices = [triangle[0], triangle[1], triangle[2]].map(|vertex| vertex as usize);
            let positions = vertices.map(|vertex| scene.mesh.positions.get(vertex).copied());
            let coordinates =
                vertices.map(|vertex| scene.mesh.texture_coordinates.get(vertex).copied());
            let ([Some(a), Some(b), Some(c)], [Some(ta), Some(tb), Some(tc)]) =
                (positions, coordinates)
            else {
                return None;
            };
            let [ua, ub, uc] = [ta, tb, tc].map(|coordinates| coordinates / texture_size);
            let (streak, across) = if profile.along_v {
                ([ua.y, ub.y, uc.y], [ua.x, ub.x, uc.x])
            } else {
                ([ua.x, ub.x, uc.x], [ua.y, ub.y, uc.y])
            };
            let (Some(streak_gradient), Some(across_gradient)) = (
                surface_gradient(a, b, c, streak[0], streak[1], streak[2]),
                surface_gradient(a, b, c, across[0], across[1], across[2]),
            ) else {
                continue;
            };
            // A streak is a line of constant cross-streak coordinate, which on
            // a skewed mapping need not follow the streak coordinate's gradient.
            let normal = (b - a).cross(c - a);
            let area = 0.5 * normal.length();
            let mut along = normal.cross(across_gradient).normalize_or_zero();
            if along.dot(streak_gradient) < 0.0 {
                along = -along;
            }
            let toward_dim = if profile.bright_at_zero {
                along
            } else {
                -along
            };
            direction_sum += toward_dim * area;
            area_sum += area;
            let color = vertices.iter().fold(Vec3::ZERO, |sum, &vertex| {
                sum + scene
                    .mesh
                    .vertex_colors
                    .get(vertex)
                    .copied()
                    .unwrap_or(Vec3::ZERO)
            }) / 3.0;
            color_sum += color * area;
            luminance_sum += profile.mean_luminance * area;
            points.extend([a, b, c]);
        }
    }
    if area_sum <= 0.0 || direction_sum.length() < AXIS_COHERENCE * area_sum {
        return None;
    }
    let axis = direction_sum.normalize();
    let center = points.iter().copied().sum::<Vec3>() / points.len() as f32;
    let first = axis
        .cross(Vec3::Z)
        .try_normalize()
        .unwrap_or_else(|| axis.cross(Vec3::X).normalize());
    let second = axis.cross(first);
    let (mut near, mut far) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut first_extent, mut second_extent) = (0.0_f32, 0.0_f32);
    for point in &points {
        let offset = *point - center;
        let along = offset.dot(axis);
        near = near.min(along);
        far = far.max(along);
        first_extent = first_extent.max(offset.dot(first).abs());
        second_extent = second_extent.max(offset.dot(second).abs());
    }
    let length = far - near;
    if length <= 0.0 || first_extent <= 0.0 || second_extent <= 0.0 {
        return None;
    }
    Some(LightShaft {
        origin: center + axis * near,
        axis,
        length,
        half_extents: [first * first_extent, second * second_extent],
        color: color_sum / area_sum,
        skin_luminance: luminance_sum / area_sum,
    })
}

/// The world-space gradient of a value interpolated across a triangle.
fn surface_gradient(a: Vec3, b: Vec3, c: Vec3, va: f32, vb: f32, vc: f32) -> Option<Vec3> {
    let first = b - a;
    let second = c - a;
    let (dv1, dv2) = (vb - va, vc - va);
    let (aa, ab, bb) = (first.dot(first), first.dot(second), second.dot(second));
    let determinant = aa * bb - ab * ab;
    if determinant.abs() <= f32::EPSILON {
        return None;
    }
    let gradient = (first * (dv1 * bb - dv2 * ab) + second * (dv2 * aa - dv1 * ab)) / determinant;
    (gradient.length_squared() > 0.0).then_some(gradient)
}

/// Finds the axis a skin's streaks run along and which end is bright: streaks
/// change little along their axis and much across it.
pub fn streak_profile(image: &TextureImage) -> Option<StreakProfile> {
    let (width, height) = (image.width as usize, image.height as usize);
    if width < 2 || height < 2 || image.rgba.len() < width * height * 4 {
        return None;
    }
    let luminance = |x: usize, y: usize| {
        let pixel = &image.rgba[(y * width + x) * 4..][..3];
        (f32::from(pixel[0]) + f32::from(pixel[1]) + f32::from(pixel[2])) / (3.0 * 255.0)
    };
    let (mut across_u, mut across_v, mut total) = (0.0, 0.0, 0.0);
    let (mut weighted_u, mut weighted_v) = (0.0, 0.0);
    for y in 0..height {
        for x in 0..width {
            let value = luminance(x, y);
            total += value;
            weighted_u += value * (x as f32 + 0.5) / width as f32;
            weighted_v += value * (y as f32 + 0.5) / height as f32;
            if x + 1 < width {
                across_u += (luminance(x + 1, y) - value).abs();
            }
            if y + 1 < height {
                across_v += (luminance(x, y + 1) - value).abs();
            }
        }
    }
    if total <= 0.0 {
        return None;
    }
    across_u /= ((width - 1) * height) as f32;
    across_v /= (width * (height - 1)) as f32;
    let along_v = if across_u > across_v * STREAK_ANISOTROPY {
        true
    } else if across_v > across_u * STREAK_ANISOTROPY {
        false
    } else {
        return None;
    };
    let centroid = if along_v { weighted_v } else { weighted_u } / total;
    if (centroid - 0.5).abs() < BRIGHT_END_BIAS {
        return None;
    }
    Some(StreakProfile {
        along_v,
        bright_at_zero: centroid < 0.5,
        mean_luminance: total / (width * height) as f32,
    })
}

#[cfg(test)]
mod tests {
    use super::{StreakProfile, streak_profile, surface_gradient};
    use crate::TextureImage;
    use glam::Vec3;

    fn image(width: u32, height: u32, value: impl Fn(u32, u32) -> u8) -> TextureImage {
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let v = value(x, y);
                rgba.extend([v, v, v, 255]);
            }
        }
        TextureImage {
            width,
            height,
            logical_width: width,
            logical_height: height,
            rgba,
            mips: Vec::new(),
        }
    }

    #[test]
    fn vertical_streaks_fading_downward_run_along_v_from_zero() {
        let texture = image(
            16,
            32,
            |x, y| {
                if x % 4 == 0 { 255 - (y * 7) as u8 } else { 0 }
            },
        );
        let profile = streak_profile(&texture).unwrap();
        assert!(profile.along_v);
        assert!(profile.bright_at_zero);
    }

    #[test]
    fn horizontal_streaks_brightening_rightward_run_along_u_to_one() {
        let texture = image(32, 16, |x, y| if y % 4 == 0 { (x * 7) as u8 } else { 0 });
        assert_eq!(
            streak_profile(&texture).map(|profile| (profile.along_v, profile.bright_at_zero)),
            Some((false, false))
        );
    }

    #[test]
    fn uniform_skins_have_no_streak_axis() {
        assert_eq!(
            streak_profile(&image(16, 16, |_, _| 128)),
            None::<StreakProfile>
        );
    }

    #[test]
    fn surface_gradient_follows_the_interpolated_value() {
        let gradient = surface_gradient(
            Vec3::ZERO,
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(0.0, 10.0, 0.0),
            0.0,
            1.0,
            0.0,
        )
        .unwrap();
        assert!((gradient - Vec3::new(0.1, 0.0, 0.0)).length() < 1e-6);
    }
}
