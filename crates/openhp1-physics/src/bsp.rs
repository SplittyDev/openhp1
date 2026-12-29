//! UE1-compatible collision queries over decoded map geometry.

use glam::{Mat3, Vec3};
use openhp1_map::{BspNode, BspVertex, Model, PolyFlags};
use openhp1_package::ObjectReference;
use thiserror::Error;

use crate::actor::sweep_cylinder_aabb;

const HULL_FLIP: i32 = 0x4000_0000;
const NODE_NOT_CSG_MASK: u8 = 0x21;
const BOX_EPSILON: f32 = 0.1;
const RAY_BOX_MARGIN: f32 = 1.0;
const TRACE_PULLBACK: f32 = 0.5;
const TRAVERSAL_EXTENT_SCALE: f32 = 1.1;
const SINGLE_LINE_NODE_MASK: u8 = 0x27;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollisionHit {
    pub fraction: f32,
    pub normal: Vec3,
    pub node: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SurfaceHit {
    pub surface: usize,
    pub texture: ObjectReference,
    pub poly_flags: PolyFlags,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceGeometry {
    pub surface: usize,
    pub texture: ObjectReference,
    pub poly_flags: PolyFlags,
    pub base: Vec3,
    pub normal: Vec3,
}

#[derive(Clone, Debug)]
pub struct BspCollision {
    bounding_box: (Vec3, Vec3),
    hulls: Vec<ConvexHull>,
    hull_by_node: Vec<Option<usize>>,
    root_outside: bool,
    zone_nodes: Vec<BspNode>,
    points: Vec<Vec3>,
    vertices: Vec<BspVertex>,
    zone_actors: Vec<Option<usize>>,
    node_surfaces: Vec<Option<SurfaceHit>>,
    surfaces: Vec<Option<SurfaceGeometry>>,
    /// The box around every polygon each node's subtree holds.
    subtree_bounds: Vec<Aabb>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BspPointRegion {
    pub leaf: i32,
    pub zone: usize,
}

#[cfg(test)]
#[path = "bsp_tests.rs"]
mod tests;

#[derive(Clone, Debug)]
struct ConvexHull {
    node: usize,
    bounds: Aabb,
    planes: Vec<HullPlane>,
}

#[derive(Clone, Copy, Debug)]
struct Aabb {
    minimum: Vec3,
    maximum: Vec3,
}

fn hull_clip_bounds(bounds: Aabb) -> Aabb {
    Aabb {
        minimum: bounds.minimum - Vec3::splat(BOX_EPSILON),
        maximum: bounds.maximum + Vec3::new(-BOX_EPSILON, -BOX_EPSILON, BOX_EPSILON),
    }
}

#[derive(Clone, Copy, Debug)]
struct Plane {
    normal: Vec3,
    distance: f32,
}

#[derive(Clone, Copy, Debug)]
struct HullPlane {
    node: usize,
    plane: Plane,
}

/// An owning actor's `ToWorld` placement of a brush model.
#[derive(Clone, Copy)]
struct ModelPlacement {
    location: Vec3,
    rotation: Mat3,
    pre_pivot: Vec3,
    scale: Vec3,
}

impl ModelPlacement {
    fn is_valid(self) -> bool {
        self.location.is_finite()
            && self.rotation.is_finite()
            && self.pre_pivot.is_finite()
            && self.scale.is_finite()
            && !self.scale.abs().cmple(Vec3::splat(f32::EPSILON)).any()
    }

    fn point_to_local(self, point: Vec3) -> Vec3 {
        self.rotation.transpose() * (point - self.location) / self.scale + self.pre_pivot
    }

    /// Half-size, on the model's axes, of a box enclosing the world-aligned
    /// box `extents`.
    fn extents_to_local(self, extents: Vec3) -> Vec3 {
        self.rotation.transpose().abs() * extents / self.scale.abs()
    }

    /// `FPlane::TransformPlaneByOrtho` through the owner's coordinates.
    fn plane_to_world(self, plane: Plane) -> Plane {
        let point = plane.normal * plane.distance;
        let point = self.location + self.rotation * ((point - self.pre_pivot) * self.scale);
        let normal = (self.rotation * (plane.normal / self.scale)).normalize();
        Plane {
            normal,
            distance: normal.dot(point),
        }
    }

    fn hull_to_world(self, hull: &ConvexHull) -> Vec<HullPlane> {
        hull.planes
            .iter()
            .map(|plane| HullPlane {
                node: plane.node,
                plane: self.plane_to_world(plane.plane),
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
enum SweepShape {
    Aabb(Vec3),
    Cylinder {
        radius: f32,
        height: f32,
        support_transform: Mat3,
    },
}

impl SweepShape {
    fn bounds(self) -> Vec3 {
        match self {
            Self::Aabb(extents) => extents,
            Self::Cylinder { .. } => Vec3::new(
                self.support(Vec3::X),
                self.support(Vec3::Y),
                self.support(Vec3::Z),
            ),
        }
    }

    fn support(self, normal: Vec3) -> f32 {
        match self {
            Self::Aabb(extents) => normal.abs().dot(extents),
            Self::Cylinder {
                radius,
                height,
                support_transform,
            } => {
                let normal = support_transform * normal;
                normal.truncate().length() * radius + normal.z.abs() * height
            }
        }
    }

    fn axis_aligned_cylinder(self) -> Option<(f32, f32)> {
        let Self::Cylinder {
            radius,
            height,
            support_transform,
        } = self
        else {
            return None;
        };
        let x = support_transform * Vec3::X;
        let y = support_transform * Vec3::Y;
        let z = support_transform * Vec3::Z;
        let x_scale = x.truncate().length();
        let y_scale = y.truncate().length();
        (x.z.abs() <= 1.0e-5
            && y.z.abs() <= 1.0e-5
            && z.truncate().length_squared() <= 1.0e-10
            && (x_scale - y_scale).abs() <= 1.0e-5
            && x.truncate().dot(y.truncate()).abs() <= 1.0e-5)
            .then_some((radius * x_scale, height * z.z.abs()))
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("BSP node {node} collision hull starts outside the leaf-hull stream at {offset}")]
    InvalidHullOffset { node: usize, offset: i32 },

    #[error("BSP node {node} collision hull at {offset} has no terminating marker")]
    UnterminatedHull { node: usize, offset: usize },

    #[error("BSP node {node} collision hull at {offset} is missing its bounds")]
    MissingHullBounds { node: usize, offset: usize },

    #[error("BSP node {node} collision hull references missing plane node {plane}")]
    InvalidHullPlane { node: usize, plane: usize },

    #[error("BSP node {node} collision hull has non-finite bounds")]
    NonFiniteHullBounds { node: usize },

    #[error("BSP node {node} collision hull has inverted bounds")]
    InvertedHullBounds { node: usize },

    #[error("BSP node {node} collision hull has a non-finite plane")]
    NonFiniteHullPlane { node: usize },
}

impl BspCollision {
    pub fn from_model(model: &Model) -> Result<Self> {
        let mut hulls = Vec::new();
        for (node_index, node) in model.nodes.iter().enumerate() {
            if node.collision_bound < 0 {
                continue;
            }
            let offset =
                usize::try_from(node.collision_bound).map_err(|_| Error::InvalidHullOffset {
                    node: node_index,
                    offset: node.collision_bound,
                })?;
            let stream = model
                .leaf_hulls
                .get(offset..)
                .ok_or(Error::InvalidHullOffset {
                    node: node_index,
                    offset: node.collision_bound,
                })?;
            let plane_count =
                stream
                    .iter()
                    .position(|value| *value < 0)
                    .ok_or(Error::UnterminatedHull {
                        node: node_index,
                        offset,
                    })?;
            let bounds =
                stream
                    .get(plane_count + 1..plane_count + 7)
                    .ok_or(Error::MissingHullBounds {
                        node: node_index,
                        offset,
                    })?;
            let bounds = Aabb {
                minimum: Vec3::new(
                    f32::from_bits(bounds[0] as u32),
                    f32::from_bits(bounds[1] as u32),
                    f32::from_bits(bounds[2] as u32),
                ),
                maximum: Vec3::new(
                    f32::from_bits(bounds[3] as u32),
                    f32::from_bits(bounds[4] as u32),
                    f32::from_bits(bounds[5] as u32),
                ),
            };
            if !bounds.minimum.is_finite() || !bounds.maximum.is_finite() {
                return Err(Error::NonFiniteHullBounds { node: node_index });
            }
            if !bounds.minimum.cmple(bounds.maximum).all() {
                return Err(Error::InvertedHullBounds { node: node_index });
            }

            let mut planes = Vec::with_capacity(plane_count);
            for &encoded in &stream[..plane_count] {
                let flipped = encoded & HULL_FLIP != 0;
                let plane_index = (encoded & !HULL_FLIP) as usize;
                let node = model
                    .nodes
                    .get(plane_index)
                    .ok_or(Error::InvalidHullPlane {
                        node: node_index,
                        plane: plane_index,
                    })?;
                let mut plane = Plane {
                    normal: Vec3::from_array([node.plane[0], node.plane[1], node.plane[2]]),
                    distance: node.plane[3],
                };
                if !plane.normal.is_finite() || !plane.distance.is_finite() {
                    return Err(Error::NonFiniteHullPlane { node: node_index });
                }
                if flipped {
                    plane.normal = -plane.normal;
                    plane.distance = -plane.distance;
                }
                planes.push(HullPlane {
                    node: plane_index,
                    plane,
                });
            }
            hulls.push(ConvexHull {
                node: node_index,
                bounds,
                planes,
            });
        }
        let zone_actors = model
            .zones
            .iter()
            .map(|zone| match zone.actor {
                ObjectReference::Export(export) => Some(export),
                _ => None,
            })
            .collect();
        let mut hull_by_node = vec![None; model.nodes.len()];
        for (hull_index, hull) in hulls.iter().enumerate() {
            hull_by_node[hull.node] = Some(hull_index);
        }
        Ok(Self {
            bounding_box: (model.bounds.minimum, model.bounds.maximum),
            hulls,
            hull_by_node,
            root_outside: model.root_outside,
            subtree_bounds: subtree_bounds(model),
            zone_nodes: model.nodes.clone(),
            points: model.points.clone(),
            vertices: model.vertices.clone(),
            zone_actors,
            node_surfaces: model
                .nodes
                .iter()
                .map(|node| {
                    usize::try_from(node.surface)
                        .ok()
                        .and_then(|surface_index| {
                            model.surfaces.get(surface_index).map(|surface| SurfaceHit {
                                surface: surface_index,
                                texture: surface.texture,
                                poly_flags: surface.poly_flags,
                            })
                        })
                })
                .collect(),
            surfaces: model
                .surfaces
                .iter()
                .enumerate()
                .map(|(surface_index, surface)| {
                    let base = usize::try_from(surface.base_point)
                        .ok()
                        .and_then(|index| model.points.get(index))
                        .copied()?;
                    let normal = usize::try_from(surface.normal)
                        .ok()
                        .and_then(|index| model.vectors.get(index))
                        .copied()?;
                    Some(SurfaceGeometry {
                        surface: surface_index,
                        texture: surface.texture,
                        poly_flags: surface.poly_flags,
                        base,
                        normal,
                    })
                })
                .collect(),
        })
    }

    pub fn sweep_aabb(&self, start: Vec3, end: Vec3, extents: Vec3) -> Option<CollisionHit> {
        if !start.is_finite()
            || !end.is_finite()
            || !extents.is_finite()
            || extents.cmplt(Vec3::ZERO).any()
        {
            return None;
        }
        if extents == Vec3::ZERO {
            self.line_trace(start, end)
        } else {
            self.sweep_shape(start, end, SweepShape::Aabb(extents))
        }
    }

    pub fn sweep_point(&self, start: Vec3, end: Vec3) -> Option<CollisionHit> {
        if !start.is_finite() || !end.is_finite() {
            return None;
        }
        self.sweep_shape(start, end, SweepShape::Aabb(Vec3::ZERO))
    }

    pub fn sweep_cylinder(
        &self,
        start: Vec3,
        end: Vec3,
        radius: f32,
        height: f32,
    ) -> Option<CollisionHit> {
        if !start.is_finite()
            || !end.is_finite()
            || !radius.is_finite()
            || !height.is_finite()
            || radius < 0.0
            || height < 0.0
        {
            return None;
        }
        self.sweep_shape(
            start,
            end,
            SweepShape::Cylinder {
                radius,
                height,
                support_transform: Mat3::IDENTITY,
            },
        )
    }

    pub fn overlaps_aabb(&self, location: Vec3, extents: Vec3) -> bool {
        location.is_finite()
            && extents.is_finite()
            && !extents.cmplt(Vec3::ZERO).any()
            && self.overlaps_shape(location, SweepShape::Aabb(extents))
    }
    pub fn overlaps_cylinder(&self, location: Vec3, radius: f32, height: f32) -> bool {
        location.is_finite()
            && radius.is_finite()
            && height.is_finite()
            && radius >= 0.0
            && height >= 0.0
            && self.overlaps_shape(
                location,
                SweepShape::Cylinder {
                    radius,
                    height,
                    support_transform: Mat3::IDENTITY,
                },
            )
    }

    /// Sweeps a world-aligned box against the model placed by its owner.
    ///
    /// `UModel::LineCheck` (HP2 `Engine.dll` `0x10438320`) carries each hull
    /// plane into world space and clips the box there, so the box keeps its
    /// world axes however the owner is turned. A model with an owner skips the
    /// serialized hull bounds, which only bound it on its own axes.
    #[allow(clippy::too_many_arguments)]
    pub fn sweep_transformed_aabb(
        &self,
        start: Vec3,
        end: Vec3,
        extents: Vec3,
        location: Vec3,
        rotation: Mat3,
        pre_pivot: Vec3,
        scale: Vec3,
    ) -> Option<CollisionHit> {
        let placement = ModelPlacement {
            location,
            rotation,
            pre_pivot,
            scale,
        };
        let distance = start.distance(end);
        if !start.is_finite()
            || !end.is_finite()
            || !extents.is_finite()
            || extents.cmplt(Vec3::ZERO).any()
            || !placement.is_valid()
            || distance <= f32::EPSILON
        {
            return None;
        }
        let mut nearest: Option<CollisionHit> = None;
        visit_reached_hulls(
            &self.zone_nodes,
            &self.hull_by_node,
            self.root_outside,
            placement.point_to_local(start),
            placement.point_to_local(end),
            placement.extents_to_local(extents),
            &mut |hull_index| {
                let hull = &self.hulls[hull_index];
                let planes = placement.hull_to_world(hull);
                let mut cursor = SweepCursor::new(start, end, SweepShape::Aabb(extents));
                if !planes
                    .iter()
                    .all(|plane| cursor.clip_plane(plane.plane, Some(plane.node)))
                {
                    return;
                }
                visit_bevels(&planes, &mut |bevel| {
                    cursor.clip_plane(bevel, None);
                    true
                });
                let Some(hit) = cursor.collision_hit(&planes, hull.node, distance) else {
                    return;
                };
                if nearest.is_none_or(|current| hit.fraction < current.fraction) {
                    nearest = Some(hit);
                }
            },
        );
        nearest
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sweep_transformed_cylinder(
        &self,
        start: Vec3,
        end: Vec3,
        radius: f32,
        height: f32,
        location: Vec3,
        rotation: Mat3,
        pre_pivot: Vec3,
        scale: Vec3,
    ) -> Option<CollisionHit> {
        if !start.is_finite()
            || !end.is_finite()
            || !radius.is_finite()
            || !height.is_finite()
            || !location.is_finite()
            || !rotation.is_finite()
            || !pre_pivot.is_finite()
            || !scale.is_finite()
            || radius < 0.0
            || height < 0.0
            || scale.abs().cmple(Vec3::splat(f32::EPSILON)).any()
        {
            return None;
        }
        let world_to_local = rotation.transpose();
        let to_local = |point| world_to_local * (point - location) / scale + pre_pivot;
        self.sweep_shape(
            to_local(start),
            to_local(end),
            SweepShape::Cylinder {
                radius,
                height,
                support_transform: rotation * Mat3::from_diagonal(scale.recip()),
            },
        )
        .map(|mut hit| {
            hit.normal = (rotation * (hit.normal / scale)).normalize();
            hit
        })
    }

    /// Whether a world-aligned box overlaps the model placed by its owner.
    ///
    /// `UModel::PointCheck` (HP2 `Engine.dll` `0x10435af0`, hull test
    /// `0x10435f20`; the same in HP1) carries each hull plane into world space
    /// and requires the box center to be nearer to it than the box's support,
    /// so a flush contact is no overlap. The box keeps its world axes however
    /// the owner is turned, and a model with an owner skips the serialized
    /// hull bounds.
    pub fn overlaps_transformed_aabb(
        &self,
        center: Vec3,
        extents: Vec3,
        location: Vec3,
        rotation: Mat3,
        pre_pivot: Vec3,
        scale: Vec3,
    ) -> bool {
        let placement = ModelPlacement {
            location,
            rotation,
            pre_pivot,
            scale,
        };
        if !center.is_finite()
            || !extents.is_finite()
            || extents.cmplt(Vec3::ZERO).any()
            || !placement.is_valid()
        {
            return false;
        }
        let local_center = placement.point_to_local(center);
        let reaches = |plane: Plane| {
            plane.normal.dot(center) - plane.distance < plane.normal.abs().dot(extents)
        };
        let mut overlaps = false;
        visit_reached_hulls(
            &self.zone_nodes,
            &self.hull_by_node,
            self.root_outside,
            local_center,
            local_center,
            placement.extents_to_local(extents),
            &mut |hull_index| {
                if overlaps {
                    return;
                }
                let planes = placement.hull_to_world(&self.hulls[hull_index]);
                overlaps = planes.iter().all(|plane| reaches(plane.plane))
                    && visit_bevels(&planes, &mut |bevel| reaches(bevel));
            },
        );
        overlaps
    }

    /// The world-space center and half-size of the model's serialized
    /// `UPrimitive::BoundingBox` placed by an owning actor's transform.
    ///
    /// This is `UBoxPrim::GetCollisionBoundingBox(Owner, true)` (HP1
    /// `Engine.dll` `0x103fe7a0`, HP2 `0x1040be60`), which `UModel`'s vtable
    /// uses: it transforms the eight corners of the box through the owner's
    /// `ToWorld` coordinates and returns their axis-aligned bounds. The
    /// owner's collision cylinder plays no part.
    pub fn collision_bounding_box(
        &self,
        location: Vec3,
        rotation: Mat3,
        pre_pivot: Vec3,
        scale: Vec3,
    ) -> (Vec3, Vec3) {
        let (minimum, maximum) = self.bounding_box;
        let center = (minimum + maximum) * 0.5;
        let extents = (maximum - minimum) * 0.5;
        (
            location + rotation * ((center - pre_pivot) * scale),
            rotation.abs() * (extents * scale.abs()),
        )
    }

    pub fn transformed_bounds(
        &self,
        location: Vec3,
        rotation: Mat3,
        pre_pivot: Vec3,
        scale: Vec3,
    ) -> Option<(Vec3, Vec3)> {
        if !location.is_finite()
            || !rotation.is_finite()
            || !pre_pivot.is_finite()
            || !scale.is_finite()
        {
            return None;
        }
        let minimum = self
            .hulls
            .iter()
            .map(|hull| hull.bounds.minimum)
            .reduce(Vec3::min)?;
        let maximum = self
            .hulls
            .iter()
            .map(|hull| hull.bounds.maximum)
            .reduce(Vec3::max)?;
        let center = (minimum + maximum) * 0.5;
        let extents = (maximum - minimum) * 0.5;
        Some((
            location + rotation * ((center - pre_pivot) * scale),
            rotation.abs() * (extents * scale.abs()) + Vec3::splat(BOX_EPSILON),
        ))
    }

    fn sweep_shape(&self, start: Vec3, end: Vec3, shape: SweepShape) -> Option<CollisionHit> {
        let extents = shape.bounds();
        let delta = end - start;
        let distance = delta.length();
        if distance <= f32::EPSILON {
            return None;
        }
        let query_bounds = Aabb {
            minimum: start.min(end) - extents,
            maximum: start.max(end) + extents,
        };
        let mut nearest = None;
        let hulls = &self.hulls;
        visit_reached_hulls(
            &self.zone_nodes,
            &self.hull_by_node,
            self.root_outside,
            start,
            end,
            extents,
            &mut |hull_index| {
                let hull = &hulls[hull_index];
                if hull.bounds.minimum.x > query_bounds.maximum.x
                    || hull.bounds.maximum.x < query_bounds.minimum.x
                    || hull.bounds.maximum.y < query_bounds.minimum.y
                    || hull.bounds.minimum.y > query_bounds.maximum.y
                    || hull.bounds.maximum.z < query_bounds.minimum.z
                    || hull.bounds.minimum.z > query_bounds.maximum.z
                {
                    return;
                }
                let bounds = hull_clip_bounds(hull.bounds);
                if let Some((radius, height)) = shape.axis_aligned_cylinder()
                    && hull_is_axis_aligned_box(hull)
                {
                    let target = (bounds.minimum + bounds.maximum) * 0.5;
                    let target_extents = (bounds.maximum - bounds.minimum) * 0.5;
                    let Some(hit) =
                        sweep_cylinder_aabb(start, end, height, radius, target, target_extents)
                    else {
                        return;
                    };
                    let hit = CollisionHit {
                        fraction: hit.fraction,
                        normal: hit.normal,
                        node: hull
                            .planes
                            .iter()
                            .find(|plane| plane.plane.normal.abs_diff_eq(hit.normal, 0.00001))
                            .map_or(hull.node, |plane| plane.node),
                    };
                    if nearest.is_none_or(|(_, current): (usize, CollisionHit)| {
                        hit.fraction < current.fraction
                    }) {
                        nearest = Some((hull_index, hit));
                    }
                    return;
                }
                let mut cursor = SweepCursor::new(start, end, shape);
                if !cursor.clip_box(bounds) {
                    return;
                }
                if !hull
                    .planes
                    .iter()
                    .copied()
                    .all(|plane| cursor.clip_plane(plane.plane, Some(plane.node)))
                {
                    return;
                }
                visit_bevels(&hull.planes, &mut |bevel| {
                    cursor.clip_plane(bevel, None);
                    true
                });
                let Some(hit) = cursor.collision_hit(&hull.planes, hull.node, distance) else {
                    return;
                };
                if nearest.is_none_or(|(_, current): (usize, CollisionHit)| {
                    hit.fraction < current.fraction
                }) {
                    nearest = Some((hull_index, hit));
                }
            },
        );
        nearest.map(|(_, hit)| hit)
    }

    fn overlaps_shape(&self, location: Vec3, shape: SweepShape) -> bool {
        let extents = shape.bounds();
        let query_bounds = Aabb {
            minimum: location - extents,
            maximum: location + extents,
        };
        let mut overlaps = false;
        visit_reached_hulls(
            &self.zone_nodes,
            &self.hull_by_node,
            self.root_outside,
            location,
            location,
            extents,
            &mut |hull_index| {
                if overlaps {
                    return;
                }
                let hull = &self.hulls[hull_index];
                if hull.bounds.minimum.x > query_bounds.maximum.x
                    || hull.bounds.maximum.x < query_bounds.minimum.x
                    || hull.bounds.maximum.y < query_bounds.minimum.y
                    || hull.bounds.minimum.y > query_bounds.maximum.y
                    || hull.bounds.maximum.z < query_bounds.minimum.z
                    || hull.bounds.minimum.z > query_bounds.maximum.z
                {
                    return;
                }
                let bounds = hull_clip_bounds(hull.bounds);
                let mut cursor = SweepCursor::new(location, location, shape);
                if !cursor.clip_box(bounds)
                    || !hull
                        .planes
                        .iter()
                        .copied()
                        .all(|plane| cursor.clip_plane(plane.plane, Some(plane.node)))
                {
                    return;
                }
                visit_bevels(&hull.planes, &mut |bevel| {
                    cursor.clip_plane(bevel, None);
                    true
                });
                if !cursor.no_hit {
                    overlaps = true;
                }
            },
        );
        overlaps
    }

    pub fn line_trace(&self, start: Vec3, end: Vec3) -> Option<CollisionHit> {
        let delta = end - start;
        let distance = delta.length();
        if distance <= f32::EPSILON || self.zone_nodes.is_empty() {
            return None;
        }
        let direction = delta / distance;
        let mut nearest = None;
        self.line_trace_node(
            0,
            start,
            direction,
            direction.recip(),
            distance,
            &mut nearest,
        );
        nearest.map(|(hit_distance, normal, node)| CollisionHit {
            fraction: ((hit_distance - TRACE_PULLBACK).max(0.0) / distance).min(1.0),
            normal,
            node,
        })
    }

    /// Whether [`Self::line_trace`] hits anything. It stops at the first
    /// polygon found instead of searching for the nearest one.
    pub fn line_blocked(&self, start: Vec3, end: Vec3) -> bool {
        let delta = end - start;
        let distance = delta.length();
        if !distance.is_finite() || distance <= f32::EPSILON {
            return false;
        }
        let direction = delta / distance;
        let inverse_direction = direction.recip();
        let mut pending = vec![0];
        while let Some(node_index) = pending.pop() {
            let Some(node) = self.zone_nodes.get(node_index) else {
                continue;
            };
            if !ray_reaches_box(
                &self.subtree_bounds[node_index],
                start,
                inverse_direction,
                distance,
            ) {
                continue;
            }
            if self
                .node_hit(node_index, start, direction, distance)
                .is_some()
            {
                return true;
            }
            let from_side = plane_side(node.plane, start);
            let to_side = plane_side(node.plane, start + direction * distance);
            let front = usize::try_from(node.front)
                .ok()
                .filter(|_| from_side >= 0.0 || to_side >= 0.0);
            let back = usize::try_from(node.back)
                .ok()
                .filter(|_| from_side <= 0.0 || to_side <= 0.0);
            // The side the trace starts on is searched first.
            let [far, near] = if from_side >= 0.0 {
                [back, front]
            } else {
                [front, back]
            };
            pending.extend(far);
            pending.extend(near);
        }
        false
    }

    /// Returns whether the zero-extent model trace used by `SingleLineCheck`
    /// remains in BSP outside space. Trace flags `6` make nodes carrying any
    /// bit in `0x27` non-CSG in the shipped engine.
    pub fn single_line_clear(&self, start: Vec3, end: Vec3) -> bool {
        if !start.is_finite() || !end.is_finite() || self.zone_nodes.is_empty() {
            return true;
        }
        self.single_line_clear_node(0, start, end, self.root_outside)
    }

    /// [`Self::single_line_clear`] for a model placed by its owner.
    ///
    /// Given no extent, `UModel::LineCheck` walks the nodes with the segment
    /// in the owner's coordinates instead of clipping hulls (HP2 `Engine.dll`
    /// `0x10438392..0x10438430`).
    pub fn transformed_single_line_clear(
        &self,
        start: Vec3,
        end: Vec3,
        location: Vec3,
        rotation: Mat3,
        pre_pivot: Vec3,
        scale: Vec3,
    ) -> bool {
        let placement = ModelPlacement {
            location,
            rotation,
            pre_pivot,
            scale,
        };
        !placement.is_valid()
            || self.single_line_clear(
                placement.point_to_local(start),
                placement.point_to_local(end),
            )
    }

    fn single_line_clear_node(
        &self,
        node_index: usize,
        start: Vec3,
        end: Vec3,
        outside: bool,
    ) -> bool {
        let Some(node) = self.zone_nodes.get(node_index) else {
            return outside;
        };
        let start_distance = plane_side(node.plane, start);
        let end_distance = plane_side(node.plane, end);
        let is_csg = node.vertex_count != 0 && node.flags & SINGLE_LINE_NODE_MASK == 0;
        let outside_on = |side| {
            if side == 1 {
                outside || is_csg
            } else {
                outside && !is_csg
            }
        };
        let child = |side| [node.back, node.front][side];

        if start_distance >= -0.001 && end_distance >= -0.001 {
            return usize::try_from(child(1)).map_or(outside_on(1), |child| {
                self.single_line_clear_node(child, start, end, outside_on(1))
            });
        }
        if start_distance <= 0.001 && end_distance <= 0.001 {
            return usize::try_from(child(0)).map_or(outside_on(0), |child| {
                self.single_line_clear_node(child, start, end, outside_on(0))
            });
        }

        let fraction = start_distance / (start_distance - end_distance);
        let middle = start.lerp(end, fraction);
        let near = usize::from(start_distance > 0.0);
        let near_clear = usize::try_from(child(near)).map_or(outside_on(near), |child| {
            self.single_line_clear_node(child, start, middle, outside_on(near))
        });
        if !near_clear {
            return false;
        }
        let far = 1 - near;
        usize::try_from(child(far)).map_or(outside_on(far), |child| {
            self.single_line_clear_node(child, middle, end, outside_on(far))
        })
    }

    fn line_trace_node(
        &self,
        node_index: usize,
        origin: Vec3,
        direction: Vec3,
        inverse_direction: Vec3,
        maximum: f32,
        nearest: &mut Option<(f32, Vec3, usize)>,
    ) {
        let Some(node) = self.zone_nodes.get(node_index) else {
            return;
        };
        // Bounds of the polygons themselves only skip nodes that cannot hold
        // a nearer hit. The planes above a node cannot serve for that: some
        // shipped polygons reach units past them.
        let limit = nearest.map_or(maximum, |(distance, _, _)| distance);
        if !ray_reaches_box(
            &self.subtree_bounds[node_index],
            origin,
            inverse_direction,
            limit,
        ) {
            return;
        }
        if let Some((distance, index)) = self.node_hit(node_index, origin, direction, maximum)
            && nearest.is_none_or(|(current, _, _)| distance < current)
        {
            let mut normal = Vec3::from_slice(&self.zone_nodes[index].plane[..3]);
            if normal.dot(direction) > 0.0 {
                normal = -normal;
            }
            *nearest = Some((distance, normal, index));
        }

        let from_side = plane_side(node.plane, origin);
        let to_side = plane_side(node.plane, origin + direction * maximum);
        if let Ok(front) = usize::try_from(node.front)
            && (from_side >= 0.0 || to_side >= 0.0)
        {
            self.line_trace_node(
                front,
                origin,
                direction,
                inverse_direction,
                maximum,
                nearest,
            );
        }
        if let Ok(back) = usize::try_from(node.back)
            && (from_side <= 0.0 || to_side <= 0.0)
        {
            self.line_trace_node(back, origin, direction, inverse_direction, maximum, nearest);
        }
    }

    /// The nearest solid polygon the trace hits among a node and the nodes
    /// coplanar with it, with its distance.
    fn node_hit(
        &self,
        node_index: usize,
        origin: Vec3,
        direction: Vec3,
        maximum: f32,
    ) -> Option<(f32, usize)> {
        let mut nearest = None;
        let mut polygon_index = Some(node_index);
        while let Some(index) = polygon_index {
            let Some(polygon) = self.zone_nodes.get(index) else {
                break;
            };
            if !self
                .surface_hit(index)
                .is_some_and(|surface| surface.poly_flags.contains(PolyFlags::NOT_SOLID))
                && let Some(distance) =
                    self.node_ray_intersection(polygon, origin, direction, maximum)
                && nearest.is_none_or(|(current, _)| distance < current)
            {
                nearest = Some((distance, index));
            }
            polygon_index = usize::try_from(polygon.coplanar).ok();
        }
        nearest
    }

    fn node_ray_intersection(
        &self,
        node: &BspNode,
        origin: Vec3,
        direction: Vec3,
        maximum: f32,
    ) -> Option<f32> {
        if node.vertex_count < 3 {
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
        let point = |vertex: &BspVertex| {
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

    pub fn hull_count(&self) -> usize {
        self.hulls.len()
    }

    pub fn node_has_poly_flag(&self, node: usize, flag: PolyFlags) -> bool {
        self.surface_hit(node)
            .is_some_and(|surface| surface.poly_flags.contains(flag))
    }

    /// Finds the polygon a hit landed on, as the native
    /// `FCheckResult::BspNode(Tolerance)` does (HP1 `Engine.dll` RVA
    /// `0xFE8B0`, HP2 `0x1040c250`).
    ///
    /// The search starts at the hit's plane node and follows its coplanar
    /// chain. A node qualifies when it has a polygon whose plane normal is
    /// within `0.99` of `normal` and `location` lies inside every edge, or
    /// at most `tolerance` units outside it. The first edge fixes the winding:
    /// if `location` is outside it, the remaining edges are tested with the
    /// opposite sign. With no qualifying node, a zero tolerance returns the
    /// last node whose normal matched, and any other tolerance returns none.
    pub fn hit_node(
        &self,
        item: usize,
        location: Vec3,
        normal: Vec3,
        tolerance: f32,
    ) -> Option<usize> {
        let mut candidate = None;
        let mut index = item;
        loop {
            let node = self.zone_nodes.get(index)?;
            let plane = Vec3::new(node.plane[0], node.plane[1], node.plane[2]);
            let count = usize::from(node.vertex_count);
            if count != 0 && normal.dot(plane) >= 0.99 {
                candidate = Some(index);
                if self.polygon_contains(node, plane, location, tolerance) == Some(true) {
                    return Some(index);
                }
            }
            let Ok(next) = usize::try_from(node.coplanar) else {
                return if tolerance == 0.0 { candidate } else { None };
            };
            if next == index {
                return None;
            }
            index = next;
        }
    }

    /// Runs [`Self::hit_node`] for a hit on an actor-owned brush, moving the
    /// hit location and normal into the brush's local space first as the
    /// native lookup does through the brush's `ToLocal` coordinates.
    #[allow(clippy::too_many_arguments)]
    pub fn transformed_hit_node(
        &self,
        item: usize,
        location: Vec3,
        normal: Vec3,
        tolerance: f32,
        brush_location: Vec3,
        rotation: Mat3,
        pre_pivot: Vec3,
        scale: Vec3,
    ) -> Option<usize> {
        if scale.abs().cmple(Vec3::splat(f32::EPSILON)).any() {
            return None;
        }
        let world_to_local = rotation.transpose();
        self.hit_node(
            item,
            world_to_local * (location - brush_location) / scale + pre_pivot,
            world_to_local * normal / scale,
            tolerance,
        )
    }

    fn polygon_contains(
        &self,
        node: &BspNode,
        plane: Vec3,
        location: Vec3,
        tolerance: f32,
    ) -> Option<bool> {
        let pool = usize::try_from(node.vertex_pool).ok()?;
        let count = usize::from(node.vertex_count);
        let point = |offset: usize| -> Option<Vec3> {
            let vertex = self.vertices.get(pool.checked_add(offset)?)?;
            self.points
                .get(usize::try_from(vertex.point).ok()?)
                .copied()
        };
        let mut sign = 1.0;
        let mut previous = point(count - 1)?;
        for offset in 0..count {
            let current = point(offset)?;
            let mut side = plane.cross(current - previous);
            let length_squared = side.length_squared();
            if length_squared >= 1.0e-8 {
                side /= length_squared.sqrt();
            }
            if (location - current).dot(side) * sign < -tolerance {
                if offset != 0 {
                    return Some(false);
                }
                sign = -1.0;
            }
            previous = current;
        }
        Some(true)
    }

    pub fn surface_hit(&self, node: usize) -> Option<SurfaceHit> {
        self.node_surfaces.get(node).copied().flatten()
    }

    pub fn surface_geometry(&self, surface: usize) -> Option<SurfaceGeometry> {
        self.surfaces.get(surface).copied().flatten()
    }

    /// Returns the authored BSP nodes from `surface` whose polygons overlap
    /// the coplanar decal quad, matching the native saved-node collector.
    pub fn clipped_surface_nodes(&self, surface: usize, corners: [Vec3; 4]) -> Vec<usize> {
        self.zone_nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| usize::try_from(node.surface) == Ok(surface))
            .filter(|(_, node)| node.vertex_count != 0)
            .filter(|(_, node)| self.node_overlaps_quad(node, corners))
            .map(|(node, _)| node)
            .collect()
    }

    fn node_overlaps_quad(&self, node: &BspNode, corners: [Vec3; 4]) -> bool {
        let first = match usize::try_from(node.vertex_pool) {
            Ok(first) => first,
            Err(_) => return false,
        };
        let Some(vertices) = self
            .vertices
            .get(first..first.saturating_add(usize::from(node.vertex_count)))
        else {
            return false;
        };
        let polygon = vertices
            .iter()
            .filter_map(|vertex| usize::try_from(vertex.point).ok())
            .filter_map(|point| self.points.get(point).copied())
            .collect::<Vec<_>>();
        if polygon.len() < 3 {
            return false;
        }
        let centroid = polygon.iter().copied().sum::<Vec3>() / polygon.len() as f32;
        let normal = Vec3::from_array([node.plane[0], node.plane[1], node.plane[2]]);
        let mut clipped = corners.to_vec();
        for (&a, &b) in polygon
            .iter()
            .zip(polygon.iter().cycle().skip(1))
            .take(polygon.len())
        {
            let edge_normal = (b - a).cross(normal);
            let sign = if edge_normal.dot(centroid - a) < 0.0 {
                -1.0
            } else {
                1.0
            };
            clipped = clip_polygon(&clipped, a, edge_normal * sign);
            if clipped.is_empty() {
                return false;
            }
        }
        true
    }

    pub fn zone_at(&self, point: Vec3) -> Option<usize> {
        self.point_region(point).map(|region| region.zone)
    }

    pub fn point_region(&self, point: Vec3) -> Option<BspPointRegion> {
        let mut node_index = 0;
        loop {
            let node = self.zone_nodes.get(node_index)?;
            let side = Vec3::from_array([node.plane[0], node.plane[1], node.plane[2]]).dot(point)
                - node.plane[3];
            if side >= 0.0
                && let Ok(front) = usize::try_from(node.front)
            {
                node_index = front;
            } else if side <= 0.0
                && let Ok(back) = usize::try_from(node.back)
            {
                node_index = back;
            } else {
                let index = usize::from(side >= 0.0);
                let zone = usize::try_from(node.zones[index]).ok()?;
                return (zone < self.zone_actors.len()).then_some(BspPointRegion {
                    leaf: node.leaves[index],
                    zone,
                });
            }
        }
    }

    pub fn zone_actor_export(&self, zone: usize) -> Option<usize> {
        self.zone_actors.get(zone).copied().flatten()
    }
}

#[allow(clippy::too_many_arguments)]
fn visit_reached_hulls(
    nodes: &[BspNode],
    hull_by_node: &[Option<usize>],
    root_outside: bool,
    start: Vec3,
    end: Vec3,
    extents: Vec3,
    visit: &mut impl FnMut(usize),
) {
    #[allow(clippy::too_many_arguments)]
    fn visit_node(
        nodes: &[BspNode],
        hull_by_node: &[Option<usize>],
        parent: Option<usize>,
        node: Option<usize>,
        outside: bool,
        start: Vec3,
        end: Vec3,
        extents: Vec3,
        visit: &mut impl FnMut(usize),
    ) {
        let Some(index) = node else {
            if !outside && let Some(hull) = parent.and_then(|parent| hull_by_node[parent]) {
                visit(hull);
            }
            return;
        };
        let Some(node) = nodes.get(index) else {
            return;
        };
        let normal = Vec3::from_array([node.plane[0], node.plane[1], node.plane[2]]);
        let start_distance = normal.dot(start) - node.plane[3];
        let end_distance = normal.dot(end) - node.plane[3];
        let support = normal.abs().dot(extents * TRAVERSAL_EXTENT_SCALE);
        let reaches = [
            start_distance <= support || end_distance <= support,
            start_distance >= -support || end_distance >= -support,
        ];
        let near = usize::from(start_distance >= -support);
        let is_csg = node.vertex_count > 0 && node.flags & NODE_NOT_CSG_MASK == 0;

        for side in [near, 1 - near] {
            if !reaches[side] {
                continue;
            }
            let outside = if side == 1 {
                outside || is_csg
            } else {
                outside && !is_csg
            };
            let child = [node.back, node.front][side];
            visit_node(
                nodes,
                hull_by_node,
                Some(index),
                usize::try_from(child).ok(),
                outside,
                start,
                end,
                extents,
                visit,
            );
        }
    }

    if !nodes.is_empty() {
        visit_node(
            nodes,
            hull_by_node,
            None,
            Some(0),
            root_outside,
            start,
            end,
            extents,
            visit,
        );
    }
}

fn hull_is_axis_aligned_box(hull: &ConvexHull) -> bool {
    if hull.planes.len() != 6 {
        return false;
    }
    let mut axes = 0_u8;
    for plane in &hull.planes {
        let normal = plane.plane.normal;
        let bit = if normal.abs_diff_eq(Vec3::X, 0.00001) {
            0
        } else if normal.abs_diff_eq(Vec3::NEG_X, 0.00001) {
            1
        } else if normal.abs_diff_eq(Vec3::Y, 0.00001) {
            2
        } else if normal.abs_diff_eq(Vec3::NEG_Y, 0.00001) {
            3
        } else if normal.abs_diff_eq(Vec3::Z, 0.00001) {
            4
        } else if normal.abs_diff_eq(Vec3::NEG_Z, 0.00001) {
            5
        } else {
            return false;
        };
        axes |= 1 << bit;
    }
    axes == 0b11_1111
}

struct SweepCursor {
    start: Vec3,
    end: Vec3,
    shape: SweepShape,
    start_fraction: f32,
    end_fraction: f32,
    hit_normal: Vec3,
    hit_node: Option<usize>,
    no_hit: bool,
}

impl SweepCursor {
    fn new(start: Vec3, end: Vec3, shape: SweepShape) -> Self {
        Self {
            start,
            end,
            shape,
            start_fraction: -1.0,
            end_fraction: 2.0,
            hit_normal: Vec3::ZERO,
            hit_node: None,
            no_hit: false,
        }
    }

    fn clip_plane(&mut self, plane: Plane, node: Option<usize>) -> bool {
        let push_out = self.shape.support(plane.normal);
        let start_distance = plane.normal.dot(self.start) - plane.distance;
        let end_distance = plane.normal.dot(self.end) - plane.distance;
        let front_face = start_distance - end_distance;
        let mut box_distance = start_distance - push_out;
        if start_distance > end_distance && box_distance >= -push_out && box_distance < 0.0 {
            box_distance = 0.0;
        }
        let denominator = start_distance - end_distance;
        let fraction = if denominator.abs() <= f32::EPSILON {
            0.0
        } else {
            box_distance / denominator
        };

        if front_face > 0.00001 {
            if fraction > self.start_fraction
                || (fraction == self.start_fraction && self.hit_node.is_none() && node.is_some())
            {
                self.start_fraction = fraction;
                self.hit_normal = plane.normal;
                self.hit_node = node;
            }
        } else if front_face < -0.00001 {
            self.end_fraction = self.end_fraction.min(fraction);
        } else if start_distance > push_out && end_distance > push_out {
            self.no_hit = true;
            return false;
        }

        if self.start_fraction < self.end_fraction {
            true
        } else {
            self.no_hit = true;
            false
        }
    }

    fn clip_box(&mut self, bounds: Aabb) -> bool {
        [
            Plane {
                normal: Vec3::X,
                distance: bounds.maximum.x,
            },
            Plane {
                normal: Vec3::NEG_X,
                distance: -bounds.minimum.x,
            },
            Plane {
                normal: Vec3::Y,
                distance: bounds.maximum.y,
            },
            Plane {
                normal: Vec3::NEG_Y,
                distance: -bounds.minimum.y,
            },
            Plane {
                normal: Vec3::Z,
                distance: bounds.maximum.z,
            },
            Plane {
                normal: Vec3::NEG_Z,
                distance: -bounds.minimum.z,
            },
        ]
        .into_iter()
        .all(|plane| self.clip_plane(plane, None))
    }

    fn hit_distance(&self, trace_distance: f32) -> Option<f32> {
        (!self.no_hit
            && self.start_fraction > -1.0
            && self.start_fraction < self.end_fraction
            && self.end_fraction > 0.0)
            .then(|| (self.start_fraction * trace_distance).max(0.0))
    }

    fn collision_hit(
        &self,
        planes: &[HullPlane],
        hull_node: usize,
        distance: f32,
    ) -> Option<CollisionHit> {
        let hit_distance = self.hit_distance(distance)?;
        Some(CollisionHit {
            fraction: ((hit_distance - TRACE_PULLBACK).max(0.0) / distance).min(1.0),
            normal: self.hit_normal,
            node: self.hit_node.unwrap_or_else(|| {
                planes
                    .iter()
                    .find(|plane| plane.plane.normal.abs_diff_eq(self.hit_normal, 0.00001))
                    .map_or(hull_node, |plane| plane.node)
            }),
        })
    }
}

/// Visits the axis bevels between a hull's planes until `visit` returns false,
/// and returns whether it reached the end.
fn visit_bevels(planes: &[HullPlane], visit: &mut impl FnMut(Plane) -> bool) -> bool {
    for (index, plane) in planes.iter().enumerate() {
        for other in &planes[..index] {
            for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                if opposite_axis_signs(plane.plane.normal, other.plane.normal, axis)
                    && let Some(bevel) = bevel_plane(plane.plane, other.plane, axis)
                    && !visit(bevel)
                {
                    return false;
                }
            }
        }
    }
    true
}

fn bevel_plane(first: Plane, second: Plane, axis: Vec3) -> Option<Plane> {
    let first_cross = axis.cross(first.normal);
    let second_cross = axis.cross(second.normal);
    if first_cross.dot(second_cross) <= 0.00001 {
        return None;
    }
    let line = first.normal.cross(second.normal);
    let length_squared = line.length_squared();
    if length_squared < 0.000001 {
        return None;
    }
    let point = (first.distance * second.normal.cross(line)
        + second.distance * line.cross(first.normal))
        / length_squared;
    let mut normal = axis.cross(line.normalize()).normalize();
    if first.normal.dot(normal) < 0.0 {
        normal = -normal;
    }
    Some(Plane {
        normal,
        distance: point.dot(normal),
    })
}

fn opposite_axis_signs(first: Vec3, second: Vec3, axis: Vec3) -> bool {
    let first = first.dot(axis);
    let second = second.dot(axis);
    (first < 0.0 && second > 0.0) || (first > 0.0 && second < 0.0)
}

fn plane_side(plane: [f32; 4], point: Vec3) -> f32 {
    Vec3::from_array([plane[0], plane[1], plane[2]]).dot(point) - plane[3]
}

fn clip_polygon(points: &[Vec3], plane_point: Vec3, inward_normal: Vec3) -> Vec<Vec3> {
    let mut clipped = Vec::new();
    let Some(mut previous) = points.last().copied() else {
        return clipped;
    };
    let mut previous_distance = inward_normal.dot(previous - plane_point);
    for &current in points {
        let current_distance = inward_normal.dot(current - plane_point);
        if (current_distance >= 0.0) != (previous_distance >= 0.0) {
            let fraction = previous_distance / (previous_distance - current_distance);
            clipped.push(previous + (current - previous) * fraction);
        }
        if current_distance >= 0.0 {
            clipped.push(current);
        }
        previous = current;
        previous_distance = current_distance;
    }
    clipped
}

/// The box around every polygon in each node's subtree, coplanar nodes
/// included.
fn subtree_bounds(model: &Model) -> Vec<Aabb> {
    const EVERYWHERE: Aabb = Aabb {
        minimum: Vec3::NEG_INFINITY,
        maximum: Vec3::INFINITY,
    };
    const EMPTY: Aabb = Aabb {
        minimum: Vec3::INFINITY,
        maximum: Vec3::NEG_INFINITY,
    };
    let nodes = &model.nodes;
    let mut bounds = vec![EMPTY; nodes.len()];
    let mut order = Vec::with_capacity(nodes.len());
    let mut visited = vec![false; nodes.len()];
    let mut pending = vec![0];
    while let Some(index) = pending.pop() {
        let Some(node) = nodes.get(index) else {
            continue;
        };
        if std::mem::replace(&mut visited[index], true) {
            // Not a tree, so no order puts every child before its parent.
            return vec![EVERYWHERE; nodes.len()];
        }
        order.push(index);
        pending.extend(
            [node.front, node.back]
                .into_iter()
                .flat_map(usize::try_from),
        );
    }
    for &index in order.iter().rev() {
        let mut total = EMPTY;
        let mut polygon_index = Some(index);
        for _ in 0..nodes.len() {
            let Some(polygon) = polygon_index.and_then(|index| nodes.get(index)) else {
                break;
            };
            let first = usize::try_from(polygon.vertex_pool).unwrap_or(usize::MAX);
            let last = first.saturating_add(usize::from(polygon.vertex_count));
            for vertex in model.vertices.get(first..last).unwrap_or_default() {
                if let Some(&point) = usize::try_from(vertex.point)
                    .ok()
                    .and_then(|index| model.points.get(index))
                {
                    total.minimum = total.minimum.min(point);
                    total.maximum = total.maximum.max(point);
                }
            }
            polygon_index = usize::try_from(polygon.coplanar).ok();
        }
        for child in [nodes[index].front, nodes[index].back] {
            if let Some(child) = usize::try_from(child)
                .ok()
                .and_then(|child| bounds.get(child))
            {
                total.minimum = total.minimum.min(child.minimum);
                total.maximum = total.maximum.max(child.maximum);
            }
        }
        bounds[index] = total;
    }
    bounds
}

/// Whether a ray comes within `RAY_BOX_MARGIN` of `bounds` before `limit`. The
/// margin covers the rounding of the polygon tests this stands in for.
fn ray_reaches_box(bounds: &Aabb, origin: Vec3, inverse_direction: Vec3, limit: f32) -> bool {
    let low = bounds.minimum - RAY_BOX_MARGIN - origin;
    let high = bounds.maximum + RAY_BOX_MARGIN - origin;
    let (mut near, mut far) = (-RAY_BOX_MARGIN, limit + RAY_BOX_MARGIN);
    for axis in 0..3 {
        if inverse_direction[axis].is_finite() {
            let (first, second) = (
                low[axis] * inverse_direction[axis],
                high[axis] * inverse_direction[axis],
            );
            near = near.max(first.min(second));
            far = far.min(first.max(second));
        } else if low[axis] > 0.0 || high[axis] < 0.0 {
            return false;
        }
    }
    near <= far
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
