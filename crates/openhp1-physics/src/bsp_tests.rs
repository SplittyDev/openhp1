use glam::{Mat3, Vec3};
use openhp1_map::{BspNode, BspSurface, BspVertex, Model, PolyFlags, PrimitiveBounds, Zone};
use openhp1_package::ObjectReference;

use super::*;

#[test]
fn hull_clip_bounds_match_native_axis_bias() {
    let bounds = hull_clip_bounds(Aabb {
        minimum: Vec3::new(-10.0, -20.0, -30.0),
        maximum: Vec3::new(10.0, 20.0, 30.0),
    });

    assert_eq!(bounds.minimum, Vec3::new(-10.1, -20.1, -30.1));
    assert_eq!(bounds.maximum, Vec3::new(9.9, 19.9, 30.1));
}

#[test]
fn point_region_uses_back_and_front_terminal_leaf_slots() {
    let mut model = empty_model();
    model.nodes.push(BspNode {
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
        leaves: [3, 7],
    });
    model.zones = vec![
        Zone {
            actor: ObjectReference::None,
            connectivity: 0,
            visibility: 0,
        },
        Zone {
            actor: ObjectReference::None,
            connectivity: 0,
            visibility: 0,
        },
    ];
    let collision = BspCollision::from_model(&model).unwrap();

    assert_eq!(
        collision.point_region(-Vec3::X),
        Some(BspPointRegion { leaf: 3, zone: 0 })
    );
    assert_eq!(
        collision.point_region(Vec3::X),
        Some(BspPointRegion { leaf: 7, zone: 1 })
    );
}

#[test]
fn decodes_and_sweeps_serialized_leaf_hull() {
    let mut model = empty_model();
    model.surfaces.push(BspSurface {
        texture: ObjectReference::Export(3),
        poly_flags: PolyFlags::HIGH_LEDGE,
        base_point: 0,
        normal: 0,
        texture_u: 0,
        texture_v: 0,
        light_map: -1,
        brush_poly: -1,
        pan_u: 0,
        pan_v: 0,
        brush_actor: ObjectReference::None,
    });
    model.surfaces.push(BspSurface {
        poly_flags: PolyFlags::default(),
        ..model.surfaces[0].clone()
    });
    let planes = [
        [1.0, 0.0, 0.0, 10.0],
        [-1.0, 0.0, 0.0, 10.0],
        [0.0, 1.0, 0.0, 10.0],
        [0.0, -1.0, 0.0, 10.0],
        [0.0, 0.0, 1.0, 10.0],
        [0.0, 0.0, -1.0, 10.0],
    ];
    model.nodes = planes
        .into_iter()
        .enumerate()
        .map(|(index, plane)| BspNode {
            plane,
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: if index == 0 { 0 } else { 1 },
            back: -1,
            front: -1,
            coplanar: -1,
            collision_bound: if index == 0 { 0 } else { -1 },
            render_bound: -1,
            zones: [0; 2],
            vertex_count: 0,
            leaves: [0; 2],
        })
        .collect();
    model.leaf_hulls = vec![0, 1, 2, 3, 4, 5, -1];
    model.leaf_hulls.extend(
        [-10.0_f32, -10.0, -10.0, 10.0, 10.0, 10.0]
            .map(f32::to_bits)
            .map(|value| value as i32),
    );

    let collision = BspCollision::from_model(&model).unwrap();
    assert!(collision.overlaps_cylinder(Vec3::ZERO, 1.0, 1.0));
    let hit = collision
        .sweep_aabb(Vec3::new(20.0, 0.0, 0.0), Vec3::ZERO, Vec3::ONE)
        .unwrap();

    assert_eq!(collision.hull_count(), 1);
    assert!(collision.node_has_poly_flag(0, PolyFlags::HIGH_LEDGE));
    assert!(collision.overlaps_aabb(Vec3::ZERO, Vec3::ONE));
    assert!(collision.overlaps_cylinder(Vec3::ZERO, 1.0, 1.0));
    assert!(!collision.overlaps_aabb(Vec3::splat(20.0), Vec3::ONE));
    assert!(
        hit.fraction > 0.35 && hit.fraction < 0.45,
        "{}",
        hit.fraction
    );
    assert_eq!(hit.normal, Vec3::X);
    assert_eq!(hit.node, 0);
    assert_eq!(
        collision.surface_hit(hit.node),
        Some(SurfaceHit {
            surface: 0,
            texture: ObjectReference::Export(3),
            poly_flags: PolyFlags::HIGH_LEDGE,
        })
    );
    let opposite = collision
        .sweep_aabb(Vec3::new(-20.0, 0.0, 0.0), Vec3::ZERO, Vec3::ONE)
        .unwrap();
    assert_eq!(opposite.node, 1);
    assert!(!collision.node_has_poly_flag(opposite.node, PolyFlags::HIGH_LEDGE));

    let rotation = Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let hit = collision
        .sweep_transformed_aabb(
            Vec3::new(100.0, 20.0, 0.0),
            Vec3::new(100.0, 0.0, 0.0),
            Vec3::ONE,
            Vec3::new(100.0, 0.0, 0.0),
            rotation,
            Vec3::ZERO,
            Vec3::ONE,
        )
        .unwrap();
    assert!(hit.fraction > 0.35 && hit.fraction < 0.45);
    assert!(hit.normal.abs_diff_eq(Vec3::Y, 1.0e-6));
    let corner = collision
        .sweep_transformed_cylinder(
            Vec3::new(13.0, 11.5, 0.0),
            Vec3::new(0.0, 11.5, 0.0),
            2.0,
            1.0,
            Vec3::ZERO,
            Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Vec3::ZERO,
            Vec3::ONE,
        )
        .unwrap();
    assert!(corner.normal.abs_diff_eq(Vec3::new(0.6, 0.8, 0.0), 1.0e-4));
    assert_eq!(
        collision.transformed_bounds(Vec3::new(100.0, 0.0, 0.0), rotation, Vec3::ZERO, Vec3::ONE,),
        Some((Vec3::new(100.0, 0.0, 0.0), Vec3::splat(10.1)))
    );
    assert!(collision.overlaps_transformed_aabb(
        Vec3::new(100.0, 0.0, 0.0),
        Vec3::splat(0.2),
        Vec3::new(100.0, 0.0, 0.0),
        rotation,
        Vec3::ZERO,
        Vec3::ONE,
    ));
}

#[test]
fn static_aabb_check_separates_a_slanted_hull_on_a_box_axis() {
    let mut model = empty_model();
    let planes = [
        [1.0, 1.0, 0.0, 1.0],
        [1.0, -1.0, 0.0, 1.0],
        [-1.0, 1.0, 0.0, 1.0],
        [-1.0, -1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 0.0, -1.0, 1.0],
    ];
    model.nodes = planes
        .into_iter()
        .enumerate()
        .map(|(index, plane)| BspNode {
            plane,
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: -1,
            back: -1,
            front: -1,
            coplanar: -1,
            collision_bound: if index == 0 { 0 } else { -1 },
            render_bound: -1,
            zones: [0; 2],
            vertex_count: 0,
            leaves: [0; 2],
        })
        .collect();
    model.leaf_hulls = vec![0, 1, 2, 3, 4, 5, -1];
    model.leaf_hulls.extend(
        [-1.0_f32, -1.0, -1.0, 1.0, 1.0, 1.0]
            .map(f32::to_bits)
            .map(|value| value as i32),
    );

    let collision = BspCollision::from_model(&model).unwrap();
    assert!(collision.overlaps_aabb(Vec3::ZERO, Vec3::splat(0.2)));
    // Every slanted face projection overlaps this box; its x interval is wholly outside the hull.
    assert!(!collision.overlaps_aabb(Vec3::new(1.3, 0.0, 0.0), Vec3::splat(0.2)));
}

#[test]
fn box_sweep_ignores_hulls_in_unreached_bsp_leaves() {
    let mut model = empty_model();
    model.nodes = vec![
        BspNode {
            plane: [1.0, 0.0, 0.0, 0.0],
            front: 1,
            back: 2,
            ..empty_node()
        },
        empty_node(),
    ];
    for plane in [
        [1.0, 0.0, 0.0, 10.0],
        [-1.0, 0.0, 0.0, -8.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, -1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.0, 0.0, -1.0, 1.0],
    ] {
        model.nodes.push(BspNode {
            plane,
            collision_bound: if model.nodes.len() == 2 { 0 } else { -1 },
            ..empty_node()
        });
    }
    model.leaf_hulls = vec![2, 3, 4, 5, 6, 7, -1];
    model.leaf_hulls.extend(
        [8.0_f32, -1.0, -1.0, 10.0, 1.0, 1.0]
            .map(f32::to_bits)
            .map(|value| value as i32),
    );

    let collision = BspCollision::from_model(&model).unwrap();

    assert!(
        collision
            .sweep_aabb(
                Vec3::new(12.0, 0.0, 0.0),
                Vec3::new(8.0, 0.0, 0.0),
                Vec3::ONE
            )
            .is_none()
    );
}

#[test]
fn point_trace_hits_bsp_polygons_from_both_sides() {
    let mut model = empty_model();
    model.points = vec![
        Vec3::new(0.0, -10.0, -10.0),
        Vec3::new(0.0, 10.0, -10.0),
        Vec3::new(0.0, 10.0, 10.0),
        Vec3::new(0.0, -10.0, 10.0),
    ];
    model.vertices = (0..4).map(|point| BspVertex { point, side: -1 }).collect();
    model.surfaces.push(BspSurface {
        texture: ObjectReference::None,
        poly_flags: PolyFlags::default(),
        base_point: 0,
        normal: 0,
        texture_u: 0,
        texture_v: 0,
        light_map: -1,
        brush_poly: -1,
        pan_u: 0,
        pan_v: 0,
        brush_actor: ObjectReference::None,
    });
    model.nodes.push(BspNode {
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
        vertex_count: 4,
        leaves: [0; 2],
    });

    let collision = BspCollision::from_model(&model).unwrap();
    let front = collision
        .sweep_aabb(Vec3::X * 10.0, Vec3::NEG_X * 10.0, Vec3::ZERO)
        .unwrap();
    let back = collision
        .sweep_aabb(Vec3::NEG_X * 10.0, Vec3::X * 10.0, Vec3::ZERO)
        .unwrap();

    assert!((front.fraction - 0.475).abs() < 0.0001);
    assert_eq!(front.normal, Vec3::X);
    assert!((back.fraction - 0.475).abs() < 0.0001);
    assert_eq!(back.normal, Vec3::NEG_X);
}

#[test]
fn single_line_check_uses_csg_state_instead_of_render_polygons() {
    let mut model = empty_model();
    model.root_outside = true;
    model.points = vec![
        Vec3::new(0.0, -10.0, -10.0),
        Vec3::new(0.0, 10.0, -10.0),
        Vec3::new(0.0, 10.0, 10.0),
        Vec3::new(0.0, -10.0, 10.0),
    ];
    model.vertices = (0..4).map(|point| BspVertex { point, side: -1 }).collect();
    model.surfaces.push(BspSurface {
        texture: ObjectReference::None,
        poly_flags: PolyFlags::default(),
        base_point: 0,
        normal: 0,
        texture_u: 0,
        texture_v: 0,
        light_map: -1,
        brush_poly: -1,
        pan_u: 0,
        pan_v: 0,
        brush_actor: ObjectReference::None,
    });
    model.nodes.push(BspNode {
        plane: [1.0, 0.0, 0.0, 0.0],
        flags: 0x02,
        vertex_pool: 0,
        surface: 0,
        vertex_count: 4,
        ..empty_node()
    });

    let collision = BspCollision::from_model(&model).unwrap();
    let start = Vec3::X * 10.0;
    let end = Vec3::NEG_X * 10.0;
    assert!(collision.line_trace(start, end).is_some());
    assert!(collision.single_line_clear(start, end));

    model.nodes[0].flags = 0;
    let collision = BspCollision::from_model(&model).unwrap();
    assert!(!collision.single_line_clear(start, end));
}

fn empty_node() -> BspNode {
    BspNode {
        plane: [0.0; 4],
        zone_mask: 0,
        flags: 0,
        vertex_pool: 0,
        surface: -1,
        back: -1,
        front: -1,
        coplanar: -1,
        collision_bound: -1,
        render_bound: -1,
        zones: [0; 2],
        vertex_count: 0,
        leaves: [0; 2],
    }
}

fn empty_model() -> Model {
    Model {
        bounds: PrimitiveBounds {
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
        linked: false,
    }
}

/// A wall plane facing +Y at y = 0 holding two coplanar polygons: node 0 is a
/// plain strip from z = 0 to 96 and node 1, reached through node 0's coplanar
/// link, a HighLedge strip from z = 96 to 128. Both span x = -64 to 64.
fn coplanar_ledge_model(second_winding_reversed: bool) -> Model {
    let mut model = empty_model();
    let plain = BspSurface {
        texture: ObjectReference::Export(3),
        poly_flags: PolyFlags::default(),
        base_point: 0,
        normal: 0,
        texture_u: 0,
        texture_v: 0,
        light_map: -1,
        brush_poly: -1,
        pan_u: 0,
        pan_v: 0,
        brush_actor: ObjectReference::None,
    };
    model.surfaces.push(plain.clone());
    model.surfaces.push(BspSurface {
        poly_flags: PolyFlags::HIGH_LEDGE,
        ..plain
    });
    let quad = |bottom: f32, top: f32| {
        [
            Vec3::new(-64.0, 0.0, bottom),
            Vec3::new(-64.0, 0.0, top),
            Vec3::new(64.0, 0.0, top),
            Vec3::new(64.0, 0.0, bottom),
        ]
    };
    let mut ledge = quad(96.0, 128.0);
    if second_winding_reversed {
        ledge.reverse();
    }
    model.points = quad(0.0, 96.0).into_iter().chain(ledge).collect();
    model.vertices = (0..8).map(|point| BspVertex { point, side: 0 }).collect();
    model.nodes = (0..2)
        .map(|index| BspNode {
            plane: [0.0, 1.0, 0.0, 0.0],
            zone_mask: 0,
            flags: 0,
            vertex_pool: index * 4,
            surface: index,
            back: -1,
            front: -1,
            coplanar: if index == 0 { 1 } else { -1 },
            collision_bound: -1,
            render_bound: -1,
            zones: [0; 2],
            vertex_count: 4,
            leaves: [0; 2],
        })
        .collect();
    model
}

#[test]
fn hit_node_follows_coplanar_chain_within_tolerance() {
    let collision = BspCollision::from_model(&coplanar_ledge_model(false)).unwrap();
    let ledge = |location: Vec3, tolerance: f32| {
        collision
            .hit_node(0, location, Vec3::Y, tolerance)
            .is_some_and(|node| collision.node_has_poly_flag(node, PolyFlags::HIGH_LEDGE))
    };

    // A location inside the plain strip resolves to that strip.
    assert_eq!(
        collision.hit_node(0, Vec3::new(0.0, 15.0, 40.0), Vec3::Y, 42.0),
        Some(0)
    );
    // Outside the plain strip, the chain reaches the HighLedge strip.
    assert!(ledge(Vec3::new(0.0, 15.0, 110.0), 0.0));
    assert!(!ledge(Vec3::new(0.0, 15.0, 58.0), 0.0));
    assert_eq!(
        collision.hit_node(0, Vec3::new(0.0, 15.0, 58.0), Vec3::Y, 42.0),
        Some(0)
    );
    // Past the side of both strips: within tolerance only.
    assert_eq!(
        collision.hit_node(0, Vec3::new(100.0, 15.0, 40.0), Vec3::Y, 42.0),
        Some(0)
    );
    assert_eq!(
        collision.hit_node(0, Vec3::new(110.0, 15.0, 40.0), Vec3::Y, 42.0),
        None
    );
    // A zero tolerance falls back to the last node whose normal matched.
    assert_eq!(
        collision.hit_node(0, Vec3::new(500.0, 15.0, 40.0), Vec3::Y, 0.0),
        Some(1)
    );
    // Normals that differ from the plane by more than the 0.99 cosine skip
    // every node.
    let tilted = Vec3::new(0.0, 0.9, 0.436).normalize();
    assert_eq!(
        collision.hit_node(0, Vec3::new(0.0, 15.0, 40.0), tilted, 42.0),
        None
    );
}

#[test]
fn hit_node_starts_from_the_hit_item() {
    let collision = BspCollision::from_model(&coplanar_ledge_model(false)).unwrap();

    // Starting at the HighLedge node, a location below it within tolerance
    // accepts that node even though the plain strip contains the location.
    assert_eq!(
        collision.hit_node(1, Vec3::new(0.0, 15.0, 58.0), Vec3::Y, 42.0),
        Some(1)
    );
    assert_eq!(
        collision.hit_node(1, Vec3::new(0.0, 15.0, 50.0), Vec3::Y, 42.0),
        None
    );
}

#[test]
fn hit_node_first_edge_fixes_winding() {
    let collision = BspCollision::from_model(&coplanar_ledge_model(true)).unwrap();

    assert_eq!(
        collision.hit_node(1, Vec3::new(0.0, 15.0, 110.0), Vec3::Y, 0.0),
        Some(1)
    );
    assert_eq!(
        collision.hit_node(1, Vec3::new(0.0, 15.0, 60.0), Vec3::Y, 0.0),
        Some(1),
        "a zero-tolerance miss returns the matching node as the fallback"
    );
    assert_eq!(
        collision.hit_node(1, Vec3::new(0.0, 15.0, 60.0), Vec3::Y, 30.0),
        None
    );
}

#[test]
fn transformed_hit_node_uses_brush_local_space() {
    let collision = BspCollision::from_model(&coplanar_ledge_model(false)).unwrap();
    let rotation = Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let brush = Vec3::new(1000.0, 0.0, 0.0);
    // The brush's +Y face points along world -X after the rotation.
    let world = |local: Vec3| rotation * local + brush;

    assert_eq!(
        collision.transformed_hit_node(
            0,
            world(Vec3::new(0.0, 15.0, 120.0)),
            rotation * Vec3::Y,
            42.0,
            brush,
            rotation,
            Vec3::ZERO,
            Vec3::ONE,
        ),
        Some(0),
        "the plain strip contains the location within tolerance first"
    );
    assert_eq!(
        collision.transformed_hit_node(
            1,
            world(Vec3::new(0.0, 15.0, 120.0)),
            rotation * Vec3::Y,
            42.0,
            brush,
            rotation,
            Vec3::ZERO,
            Vec3::ONE,
        ),
        Some(1)
    );
    assert_eq!(
        collision.transformed_hit_node(
            1,
            world(Vec3::new(0.0, 15.0, 120.0)),
            Vec3::Y,
            42.0,
            brush,
            rotation,
            Vec3::ZERO,
            Vec3::ONE,
        ),
        None
    );
}

#[test]
fn turned_brush_keeps_the_other_box_on_world_axes() {
    let mut model = empty_model();
    model.nodes = [
        [1.0, 0.0, 0.0, 10.0],
        [-1.0, 0.0, 0.0, 10.0],
        [0.0, 1.0, 0.0, 10.0],
        [0.0, -1.0, 0.0, 10.0],
        [0.0, 0.0, 1.0, 10.0],
        [0.0, 0.0, -1.0, 10.0],
    ]
    .into_iter()
    .enumerate()
    .map(|(index, plane)| BspNode {
        plane,
        collision_bound: if index == 0 { 0 } else { -1 },
        ..empty_node()
    })
    .collect();
    model.leaf_hulls = vec![0, 1, 2, 3, 4, 5, -1];
    model
        .leaf_hulls
        .extend([-10.0_f32, -10.0, -10.0, 10.0, 10.0, 10.0].map(|value| value.to_bits() as i32));
    let collision = BspCollision::from_model(&model).unwrap();
    let extents = Vec3::new(8.0, 1.0, 1.0);
    let overlaps = |center, rotation| {
        collision.overlaps_transformed_aabb(
            center,
            extents,
            Vec3::ZERO,
            rotation,
            Vec3::ZERO,
            Vec3::ONE,
        )
    };

    // A quarter turn leaves the cube alone, so the long box still reaches 8
    // along world X and only 1 along world Y.
    let quarter = Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2);
    assert!(overlaps(Vec3::new(17.0, 0.0, 0.0), quarter));
    assert!(!overlaps(Vec3::new(0.0, 12.0, 0.0), quarter));
    let sweep = |start: Vec3| {
        collision.sweep_transformed_aabb(
            start,
            Vec3::ZERO,
            extents,
            Vec3::ZERO,
            quarter,
            Vec3::ZERO,
            Vec3::ONE,
        )
    };
    let along_x = sweep(Vec3::new(100.0, 0.0, 0.0)).unwrap();
    assert!((along_x.fraction - 0.815).abs() < 1.0e-4);
    let along_y = sweep(Vec3::new(0.0, 100.0, 0.0)).unwrap();
    assert!((along_y.fraction - 0.885).abs() < 1.0e-4);

    // Tilted a little, the cube's top corner stays short of the box, which a
    // box turned with the brush would touch.
    let tilted = Mat3::from_rotation_y(-0.1);
    let corner = tilted * Vec3::new(10.0, 0.0, 10.0);
    let beyond = Vec3::new(corner.x + 8.1, 0.0, corner.z + 0.9);
    assert!(!overlaps(beyond, tilted));
    assert!(overlaps(beyond - Vec3::X * 0.2, tilted));

    // Flush contact is no overlap.
    assert!(!overlaps(Vec3::new(0.0, 11.0, 0.0), Mat3::IDENTITY));
    assert!(overlaps(Vec3::new(0.0, 10.99, 0.0), Mat3::IDENTITY));
}
