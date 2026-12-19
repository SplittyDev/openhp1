//! `Engine.dll`'s moving-brush tracker filter.
//!
//! The tracker (`FMovingBrushTracker`, HP1 `UnDynBsp.cpp`) inserts every
//! polygon of a non-static `ABrush` into the level's BSP whenever the brush
//! moves. `FilterPoly` (HP1 `0x1038dd10`) walks each polygon from node 0 with
//! `outside` set, and `AddPolyFragment` (`0x1038d750`) adds a fragment that
//! reaches an empty child of an outside node. A fragment that passed a
//! same-facing coplanar node joins the end of that node's `iPlane` chain.
//! `Render.dll` draws a chain in order through its span buffer
//! (`LAB_10b24d1b`), so a mover fragment there is hidden wherever the world
//! surfaces drawn before it already cover the screen.

use glam::Vec3;

use crate::BspNode;

/// `SplitWithPlaneFast`'s on-plane tolerance.
const THRESH_SPLIT: f32 = 0.25;
/// `NF_NotCsg`.
const NODE_NOT_CSG: u8 = 0x01;
/// `NF_IsNew`, set on tracker nodes while they are being added.
const NODE_IS_NEW: u8 = 0x20;

/// A mover polygon fragment the tracker adds to the world BSP.
#[derive(Clone, Debug, PartialEq)]
pub struct BrushFragment {
    pub points: Vec<Vec3>,
    /// The world node whose coplanar chain the fragment joins, if any.
    pub coplanar_node: Option<usize>,
}

/// Filters a world-space mover polygon through `nodes` as the tracker does
/// and returns the fragments it adds. Fragments that end inside solid space
/// are dropped, as the tracker never adds them.
///
/// The tracker also halves fragments of more than 13 vertices and prunes the
/// walk with `UModel::PrecomputeSphereFilter`; neither changes which region
/// of the polygon is kept or which chain it joins, except that the sphere
/// pruning treats a node the whole brush lies beyond as plain front or back,
/// which is not modelled. Nodes other movers add are not modelled either.
pub fn filter_brush_polygon(
    nodes: &[BspNode],
    points: &[Vec3],
    normal: Vec3,
) -> Vec<BrushFragment> {
    let mut fragments = Vec::new();
    if !nodes.is_empty() && points.len() >= 3 {
        filter(
            nodes,
            0,
            None,
            points.to_vec(),
            normal,
            true,
            &mut fragments,
        );
    }
    fragments
}

enum Split {
    Coplanar,
    Front,
    Back,
    Both(Vec<Vec3>, Vec<Vec3>),
}

/// `FMovingBrushTracker::FilterPoly`.
fn filter(
    nodes: &[BspNode],
    mut index: usize,
    mut coplanar: Option<usize>,
    mut points: Vec<Vec3>,
    normal: Vec3,
    mut outside: bool,
    fragments: &mut Vec<BrushFragment>,
) {
    loop {
        let Some(node) = nodes.get(index) else {
            return;
        };
        let plane = Vec3::new(node.plane[0], node.plane[1], node.plane[2]);
        // A node holding a CSG polygon separates empty space from solid.
        let solid_boundary =
            node.vertex_count != 0 && node.flags & (NODE_NOT_CSG | NODE_IS_NEW) == 0;
        let front = match split_with_plane(&points, plane, node.plane[3]) {
            Split::Coplanar => {
                if plane.dot(normal) >= 0.0 {
                    coplanar = Some(index);
                }
                true
            }
            Split::Front => true,
            Split::Back => false,
            Split::Both(front_points, back_points) => {
                let front_outside = outside || solid_boundary;
                match child(node.front) {
                    Some(front) => filter(
                        nodes,
                        front,
                        coplanar,
                        front_points,
                        normal,
                        front_outside,
                        fragments,
                    ),
                    None if front_outside => fragments.push(BrushFragment {
                        points: front_points,
                        coplanar_node: coplanar,
                    }),
                    None => {}
                }
                points = back_points;
                false
            }
        };
        let next = if front {
            outside = outside || solid_boundary;
            node.front
        } else {
            outside = outside && !solid_boundary;
            node.back
        };
        match child(next) {
            Some(next) => index = next,
            None => {
                if outside {
                    fragments.push(BrushFragment {
                        points,
                        coplanar_node: coplanar,
                    });
                }
                return;
            }
        }
    }
}

fn child(index: i32) -> Option<usize> {
    usize::try_from(index).ok()
}

/// `FPoly::SplitWithPlaneFast`: points with a negative distance go behind,
/// and the polygon is coplanar unless a point lies more than 0.25 off the
/// plane.
fn split_with_plane(points: &[Vec3], normal: Vec3, distance: f32) -> Split {
    let distances = points
        .iter()
        .map(|point| normal.dot(*point) - distance)
        .collect::<Vec<_>>();
    let any_front = distances.iter().any(|&d| d > THRESH_SPLIT);
    let any_back = distances.iter().any(|&d| d < -THRESH_SPLIT);
    match (any_front, any_back) {
        (false, false) => return Split::Coplanar,
        (true, false) => return Split::Front,
        (false, true) => return Split::Back,
        (true, true) => {}
    }
    let mut front = Vec::new();
    let mut back = Vec::new();
    let mut previous = points.len() - 1;
    for current in 0..points.len() {
        let previous_behind = distances[previous] < 0.0;
        let current_behind = distances[current] < 0.0;
        if previous_behind != current_behind {
            let (from, to) = (points[previous], points[current]);
            let scale = (distance - normal.dot(from)) / normal.dot(to - from);
            let crossing = from + (to - from) * scale;
            front.push(crossing);
            back.push(crossing);
        }
        if current_behind {
            back.push(points[current]);
        } else {
            front.push(points[current]);
        }
        previous = current;
    }
    Split::Both(front, back)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(plane: [f32; 4], front: i32, back: i32, vertex_count: u8) -> BspNode {
        BspNode {
            plane,
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: 0,
            back,
            front,
            coplanar: -1,
            collision_bound: -1,
            render_bound: -1,
            zones: [0, 0],
            vertex_count,
            leaves: [-1, -1],
        }
    }

    fn square(z: f32, x: [f32; 2]) -> Vec<Vec3> {
        vec![
            Vec3::new(x[0], 0.0, z),
            Vec3::new(x[1], 0.0, z),
            Vec3::new(x[1], 32.0, z),
            Vec3::new(x[0], 32.0, z),
        ]
    }

    /// A floor at z = 0 facing up, with solid space below it.
    fn floor() -> Vec<BspNode> {
        vec![node([0.0, 0.0, 1.0, 0.0], -1, -1, 4)]
    }

    #[test]
    fn a_polygon_on_a_same_facing_world_surface_joins_its_coplanar_chain() {
        let fragments = filter_brush_polygon(&floor(), &square(0.2, [0.0, 32.0]), Vec3::Z);
        assert_eq!(fragments.len(), 1);
        assert_eq!(fragments[0].coplanar_node, Some(0));
    }

    #[test]
    fn an_opposite_facing_coplanar_polygon_is_added_without_a_chain() {
        let fragments = filter_brush_polygon(&floor(), &square(0.0, [0.0, 32.0]), -Vec3::Z);
        assert_eq!(fragments.len(), 1);
        assert_eq!(fragments[0].coplanar_node, None);
    }

    #[test]
    fn polygons_beyond_the_split_tolerance_are_front_or_solid() {
        let above = filter_brush_polygon(&floor(), &square(0.3, [0.0, 32.0]), Vec3::Z);
        assert_eq!(above.len(), 1);
        assert_eq!(above[0].coplanar_node, None);
        // Behind a CSG node with no back child is solid, which drops it.
        assert!(filter_brush_polygon(&floor(), &square(-0.3, [0.0, 32.0]), Vec3::Z).is_empty());
    }

    #[test]
    fn a_split_polygon_keeps_only_its_empty_space_part() {
        // A wall at x = 16 facing +X with solid behind it.
        let nodes = vec![node([1.0, 0.0, 0.0, 16.0], -1, -1, 4)];
        let fragments = filter_brush_polygon(&nodes, &square(8.0, [0.0, 32.0]), Vec3::Z);
        assert_eq!(fragments.len(), 1);
        assert!(
            fragments[0]
                .points
                .iter()
                .all(|point| point.x >= 16.0 - 1e-4)
        );
        assert_eq!(fragments[0].points.len(), 4);
    }

    #[test]
    fn a_node_without_a_csg_polygon_keeps_the_back_side_outside() {
        let mut nodes = floor();
        nodes[0].vertex_count = 0;
        let fragments = filter_brush_polygon(&nodes, &square(-8.0, [0.0, 32.0]), Vec3::Z);
        assert_eq!(fragments.len(), 1);
    }
}
