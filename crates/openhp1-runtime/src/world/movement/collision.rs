use super::*;

pub(super) struct CollisionSweep {
    pub(super) fraction: f32,
    pub(super) normal: Vec3,
    pub(super) node: Option<usize>,
}

pub(super) fn collision_actor_brush(
    instance: &InstanceState,
    fields: &CollisionFields,
) -> std::result::Result<Option<ObjectId>, String> {
    match instance.get(&fields.brush) {
        Some(StoredValue::Object(value)) => Ok(value.clone()),
        Some(value) => Err(format!("actor property Brush is {value:?}")),
        None => Ok(None),
    }
}

pub(super) fn collision_actor_from_fields(
    actor: usize,
    instance: &InstanceState,
    fields: &CollisionFields,
    brush: Option<Arc<BspCollision>>,
    shape_bounds: Option<(Vec3, Vec3)>,
    player_controlled: bool,
) -> std::result::Result<CollisionActor, String> {
    let vector = |field: &ObjectId, name| match instance.get(field) {
        Some(StoredValue::Value(Value::Vector(value)))
            if value.iter().all(|component| component.is_finite()) =>
        {
            Ok(Vec3::from_array(*value))
        }
        Some(value) => Err(format!("actor property {name} is {value:?}")),
        None => Ok(Vec3::ZERO),
    };
    let boolean = |field: &ObjectId, name| match instance.get(field) {
        Some(StoredValue::Value(Value::Bool(value))) => Ok(*value),
        Some(value) => Err(format!("actor property {name} is {value:?}")),
        None => Ok(false),
    };
    // Engine.dll's FCollisionHash::AddActor asserts bCollideActors, so the
    // engine never reads the collision size of an actor that does not
    // collide. Shipped HP2 maps author unusable sizes on such actors.
    let collide_actors = boolean(&fields.collide_actors, "bCollideActors")?;
    let float = |field: &ObjectId, name| match instance.get(field) {
        // `SetCollisionSize` stores negative sizes unchecked.
        Some(StoredValue::Value(Value::Float(value))) if value.is_finite() || !collide_actors => {
            Ok(*value)
        }
        Some(value) => Err(format!("actor property {name} is {value:?}")),
        None => Ok(0.0),
    };
    let byte = |field: &ObjectId, name| match instance.get(field) {
        Some(StoredValue::Value(Value::Byte(value))) => Ok(*value),
        Some(value) => Err(format!("actor property {name} is {value:?}")),
        None => Ok(0),
    };
    let rotator = |field: &ObjectId, name| match instance.get(field) {
        Some(StoredValue::Value(Value::Rotator(value))) => Ok(*value),
        Some(value) => Err(format!("actor property {name} is {value:?}")),
        None => Ok([0; 3]),
    };
    let main_scale = match fields
        .main_scale
        .as_ref()
        .and_then(|field| instance.get(field))
    {
        Some(StoredValue::Value(Value::Struct(value))) => match value
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("Scale"))
            .map(|(_, value)| value)
        {
            Some(Value::Vector(value)) if value.iter().all(|component| component.is_finite()) => {
                Vec3::from_array(*value)
            }
            Some(value) => return Err(format!("actor property MainScale.Scale is {value:?}")),
            None => Vec3::ONE,
        },
        Some(value) => return Err(format!("actor property MainScale is {value:?}")),
        None => Vec3::ONE,
    };
    let rotation = crate::rotator_axes(rotator(&fields.rotation, "Rotation")?);
    Ok(CollisionActor {
        actor,
        location: vector(&fields.location, "Location")?,
        height: float(&fields.height, "CollisionHeight")?,
        radius: float(&fields.radius, "CollisionRadius")?,
        width: float(&fields.width, "CollisionWidth")?,
        rotation: Mat3::from_cols(
            Vec3::from_array(rotation[0]),
            Vec3::from_array(rotation[1]),
            Vec3::from_array(rotation[2]),
        ),
        collide_type: byte(&fields.collide_type, "CollideType")?,
        b_static: boolean(&fields.b_static, "bStatic")?,
        collide_actors,
        block_actors: boolean(&fields.block_actors, "bBlockActors")?,
        block_players: boolean(&fields.block_players, "bBlockPlayers")?,
        collide_world: boolean(&fields.collide_world, "bCollideWorld")?,
        brush_class: fields.brush_class,
        projectile: fields.projectile,
        player_controlled,
        brush,
        pre_pivot: vector(&fields.pre_pivot, "PrePivot")?,
        main_scale,
        shape_bounds,
    })
}

pub(super) fn collision_actor_local_extents(actor: &CollisionActor) -> Vec3 {
    if actor.collide_type == COLLIDE_SHAPE
        && let Some((minimum, maximum)) = actor.shape_bounds
    {
        (maximum - minimum) * 0.5
    } else if actor.collide_type == COLLIDE_BOX {
        Vec3::new(
            actor.radius,
            if actor.width == 0.0 {
                actor.radius
            } else {
                actor.width
            },
            actor.height,
        )
    } else {
        Vec3::new(actor.radius, actor.radius, actor.height)
    }
}

/// The center of an actor's collision primitive.
///
/// The generic `UPrimitive` aligned cylinder stands `CollisionWidth` above
/// `Location`: its `PointCheck` (HP1 `Engine.dll` `0x103fa453`, HP2
/// `0x10406783`), `LineCheck` (HP2 `0x10406ba7`), and world
/// `GetCollisionBoundingBox` (HP1 `0x103fa2f0`, HP2 `0x10406640`) all add it
/// to `Location.Z`.
pub(super) fn collision_actor_center(actor: &CollisionActor) -> Vec3 {
    if uses_generic_primitive(actor) {
        actor.location + Vec3::Z * actor.width
    } else {
        collision_actor_check_center(actor)
    }
}

/// The point an actor is checked from against another actor's primitive.
///
/// `AActor::IsOverlapping` (HP2 `0x103809c0`) and
/// `FCollisionHash::ActorEncroachmentCheck` (HP2 `0x1036c6c8`) pass the
/// checking actor's plain `Location`, without its own cylinder offset.
pub(super) fn collision_actor_check_center(actor: &CollisionActor) -> Vec3 {
    if actor.collide_type == COLLIDE_SHAPE
        && let Some((minimum, maximum)) = actor.shape_bounds
    {
        actor.location + actor.pre_pivot + actor.rotation * ((minimum + maximum) * 0.5)
    } else {
        actor.location
    }
}

/// Whether `AActor::GetPrimitive` (HP1 `0x1037a880`, HP2 `0x103815e0`)
/// selects the engine's generic `UPrimitive`. The box, oriented, and oval
/// types have primitives of their own, and `CT_Shape` uses its mesh or brush
/// when it has one.
fn uses_generic_primitive(actor: &CollisionActor) -> bool {
    actor.brush.is_none()
        && match actor.collide_type {
            COLLIDE_ORIENTED_CYLINDER
            | COLLIDE_BOX
            | COLLIDE_ALIGNED_OVAL_CYLINDER
            | COLLIDE_ORIENTED_OVAL_CYLINDER => false,
            COLLIDE_SHAPE => actor.shape_bounds.is_none(),
            _ => true,
        }
}

/// `actor` as the source of a `SingleLineCheck` from `start`, which traces
/// its extent from that exact point rather than from its cylinder's center.
pub(super) fn line_check_source(actor: &CollisionActor, start: Vec3) -> CollisionActor {
    let mut source = actor.clone();
    source.location = start;
    if uses_generic_primitive(&source) {
        source.width = 0.0;
    }
    source
}

/// The extent `AActor::GetCylinderExtent` gives the primitive checks: a
/// `CT_Box` actor's own sizes, without its rotation.
pub(super) fn collision_actor_check_extents(actor: &CollisionActor) -> Vec3 {
    if actor.collide_type == COLLIDE_BOX {
        collision_actor_local_extents(actor)
    } else {
        collision_actor_world_extents(actor)
    }
}

pub(super) fn collision_actor_world_extents(actor: &CollisionActor) -> Vec3 {
    if actor.collide_type == COLLIDE_BOX
        || actor.collide_type == COLLIDE_SHAPE && actor.shape_bounds.is_some()
    {
        actor.rotation.abs() * collision_actor_local_extents(actor)
    } else {
        collision_actor_local_extents(actor)
    }
}

/// The center and extents `ULevel::MoveActor` sweeps an actor with.
///
/// Retail asks the actor's primitive for its collision bounding box
/// (`0x103aa719..0x103aa741` in HP1 `Engine.dll`), takes its center and
/// half-size, and shrinks a moving brush's half-size by 0.51 on every axis
/// (`0x103aa80c..0x103aa830`). A brush's primitive is its `UModel`, whose box
/// is the model's own transformed `BoundingBox`, not the collision cylinder.
pub(super) fn collision_actor_sweep_box(actor: &CollisionActor) -> (Vec3, Vec3) {
    match &actor.brush {
        Some(brush) => {
            let (center, extents) = brush.collision_bounding_box(
                actor.location,
                actor.rotation,
                actor.pre_pivot,
                actor.main_scale,
            );
            (
                center,
                (extents - Vec3::splat(MOVING_BRUSH_EXTENT_SHRINK)).max(Vec3::ZERO),
            )
        }
        None => (
            collision_actor_center(actor),
            collision_actor_world_extents(actor),
        ),
    }
}

/// The minimum and maximum corners the level collision hash files an actor
/// under.
///
/// `FCollisionHash::GetActorExtent` (HP1 `0x10303e22`, HP2 `0x1036b4e0`)
/// asks the actor's primitive for `GetCollisionBoundingBox(Actor, 1)`. For a
/// brush that is `UBoxPrim::GetCollisionBoundingBox`, the model's serialized
/// `BoundingBox` placed by the owner, not the bounds of its collision hulls:
/// a hull behind non-CSG nodes can be cut only by the 32768-unit world box.
/// Other actors keep their exact collision bounds; their primitive check
/// cannot hit outside them, so hash cells add no hits for them.
pub(super) fn collision_actor_hash_box(actor: &CollisionActor) -> Option<(Vec3, Vec3)> {
    match &actor.brush {
        Some(brush) => {
            let (center, extents) = brush.collision_bounding_box(
                actor.location,
                actor.rotation,
                actor.pre_pivot,
                actor.main_scale,
            );
            Some((center - extents, center + extents))
        }
        None => collision_actor_world_bounds(actor)
            .map(|(center, extents)| (center - extents, center + extents)),
    }
}

/// `FCollisionHash`'s cell index for one coordinate.
///
/// `GetActorExtent` and `ActorLineCheck` (HP1 `0x10365cc0`, HP2
/// `0x1036c8c0`) store `(Value + 32768) * (1/256)` as a float and convert it
/// with `fistp` under the default round-to-nearest-even mode (Core's only
/// `_controlfp` call masks precision, `0x30000`). The result is clamped to
/// `0..0x3fff` with signed compares, so an out-of-range conversion, which
/// yields `0x80000000`, lands in cell 0.
pub(super) fn collision_hash_cell(value: f32) -> i32 {
    const HALF_WORLD: f32 = 32768.0;
    const SCALE: f32 = 1.0 / 256.0;
    const LAST: i32 = 0x3fff;
    let converted = crate::world::scripted_texture::fistp((value + HALF_WORLD) * SCALE);
    converted.clamp(0, LAST)
}

/// The `FCollisionHash` cells a box spans on each axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CollisionHashCells {
    minimum: [i32; 3],
    maximum: [i32; 3],
}

impl CollisionHashCells {
    pub(super) fn new(minimum: Vec3, maximum: Vec3) -> Self {
        Self {
            minimum: minimum.to_array().map(collision_hash_cell),
            maximum: maximum.to_array().map(collision_hash_cell),
        }
    }

    /// Whether the two boxes share a hash cell on every axis.
    pub(super) fn share_cell(&self, other: &Self) -> bool {
        (0..3).all(|axis| {
            self.minimum[axis] <= other.maximum[axis] && self.maximum[axis] >= other.minimum[axis]
        })
    }
}

/// Whether `ActorLineCheck` visits an actor filed under `hash_box` for a
/// trace whose box spans `minimum..maximum`: the two boxes share a hash cell
/// on every axis.
#[cfg(test)]
pub(super) fn collision_hash_boxes_share_cell(
    (hash_minimum, hash_maximum): (Vec3, Vec3),
    minimum: Vec3,
    maximum: Vec3,
) -> bool {
    CollisionHashCells::new(hash_minimum, hash_maximum)
        .share_cell(&CollisionHashCells::new(minimum, maximum))
}

/// The bounds the min-x candidate index sorts by: an actor's collision
/// bounds joined with its hash box, so every query filtering by either one
/// finds it.
pub(super) fn collision_actor_index_bounds(actor: &CollisionActor) -> Option<(Vec3, Vec3)> {
    let (center, extents) = collision_actor_world_bounds(actor)?;
    let Some((hash_minimum, hash_maximum)) = collision_actor_hash_box(actor) else {
        return Some((center, extents));
    };
    let minimum = (center - extents).min(hash_minimum);
    let maximum = (center + extents).max(hash_maximum);
    Some(((minimum + maximum) * 0.5, (maximum - minimum) * 0.5))
}

pub(super) fn collision_actor_world_bounds(actor: &CollisionActor) -> Option<(Vec3, Vec3)> {
    match &actor.brush {
        Some(brush) => brush.transformed_bounds(
            actor.location,
            actor.rotation,
            actor.pre_pivot,
            actor.main_scale,
        ),
        None => Some((
            collision_actor_center(actor),
            collision_actor_world_extents(actor),
        )),
    }
}

pub(super) fn transform_visual_bounds(
    minimum: Vec3,
    maximum: Vec3,
    location: Vec3,
    rotation: Mat3,
) -> (Vec3, Vec3) {
    let center = location + rotation * ((minimum + maximum) * 0.5);
    let extents = rotation.abs() * ((maximum - minimum) * 0.5);
    (center - extents, center + extents)
}

pub(super) fn sweep_collision_actors(
    current: &CollisionActor,
    other: &CollisionActor,
    delta: Vec3,
) -> Option<CollisionSweep> {
    let (current_location, current_extents) = collision_actor_sweep_box(current);
    if let Some(brush) = &other.brush {
        let hit = if current.brush.is_some()
            || current.collide_type == COLLIDE_BOX
            || current.collide_type == COLLIDE_SHAPE && current.shape_bounds.is_some()
        {
            brush.sweep_transformed_aabb(
                current_location,
                current_location + delta,
                current_extents,
                other.location,
                other.rotation,
                other.pre_pivot,
                other.main_scale,
            )
        } else {
            brush.sweep_transformed_cylinder(
                current_location,
                current_location + delta,
                current_extents.x,
                current_extents.z,
                other.location,
                other.rotation,
                other.pre_pivot,
                other.main_scale,
            )
        };
        hit.map(|hit| CollisionSweep {
            fraction: hit.fraction,
            normal: hit.normal,
            node: Some(hit.node),
        })
    } else if other.collide_type == COLLIDE_BOX
        || other.collide_type == COLLIDE_SHAPE && other.shape_bounds.is_some()
    {
        sweep_box(
            current_location,
            current_location + delta,
            current_extents,
            collision_actor_center(other),
            collision_actor_local_extents(other),
            other.rotation,
        )
        .map(actor_collision_sweep)
    } else if current.brush.is_some()
        || current.collide_type == COLLIDE_BOX
        || current.collide_type == COLLIDE_SHAPE && current.shape_bounds.is_some()
    {
        sweep_box(
            current_location,
            current_location + delta,
            current_extents,
            collision_actor_center(other),
            collision_actor_local_extents(other),
            Mat3::IDENTITY,
        )
        .map(actor_collision_sweep)
    } else {
        sweep_cylinder(
            current_location,
            current_location + delta,
            current.height,
            current.radius,
            collision_actor_center(other),
            other.height,
            other.radius,
        )
        .map(actor_collision_sweep)
    }
}

fn actor_collision_sweep(hit: openhp1_physics::ActorCollisionHit) -> CollisionSweep {
    CollisionSweep {
        fraction: hit.fraction,
        normal: hit.normal,
        node: None,
    }
}

/// Whether `first`, checked from its own location, overlaps `second`'s
/// collision primitive.
pub(super) fn collision_actors_overlap(first: &CollisionActor, second: &CollisionActor) -> bool {
    if let Some(brush) = &first.brush {
        let (center, extents) = if second.brush.is_none() {
            (
                collision_actor_check_center(second),
                collision_actor_world_extents(second),
            )
        } else if let Some(bounds) = collision_actor_world_bounds(second) {
            bounds
        } else {
            return false;
        };
        brush.overlaps_transformed_aabb(
            center,
            extents,
            first.location,
            first.rotation,
            first.pre_pivot,
            first.main_scale,
        )
    } else if second.brush.is_some() {
        collision_actors_overlap(second, first)
    } else if second.collide_type == COLLIDE_BOX
        || second.collide_type == COLLIDE_SHAPE && second.shape_bounds.is_some()
    {
        boxes_overlap(
            collision_actor_check_center(first),
            collision_actor_world_extents(first),
            collision_actor_center(second),
            collision_actor_local_extents(second),
            second.rotation,
        )
    } else if first.collide_type == COLLIDE_BOX
        || first.collide_type == COLLIDE_SHAPE && first.shape_bounds.is_some()
    {
        boxes_overlap(
            collision_actor_center(second),
            collision_actor_world_extents(second),
            collision_actor_center(first),
            collision_actor_local_extents(first),
            first.rotation,
        )
    } else {
        cylinders_overlap(
            first.location,
            first.height,
            first.radius,
            collision_actor_center(second),
            second.height,
            second.radius,
        )
    }
}

pub(super) fn sphere_collision_actor_overlap(
    center: Vec3,
    radius: f32,
    actor: &CollisionActor,
) -> bool {
    if !center.is_finite() || !radius.is_finite() || radius < 0.0 || actor.brush.is_some() {
        return false;
    }
    if actor.collide_type == COLLIDE_BOX
        || actor.collide_type == COLLIDE_SHAPE && actor.shape_bounds.is_some()
    {
        let local = actor.rotation.transpose() * (center - collision_actor_center(actor));
        let extents = collision_actor_local_extents(actor);
        return (local - local.clamp(-extents, extents)).length_squared() <= radius * radius;
    }
    let half_height = (actor.height - actor.radius).max(0.0);
    let closest =
        actor.location + Vec3::Z * (center.z - actor.location.z).clamp(-half_height, half_height);
    center.distance_squared(closest) <= (radius + actor.radius).powi(2)
}

pub(super) fn collision_actor_min_x(actors: &[Option<CachedCollisionActor>], actor: usize) -> f32 {
    let (location, extents) = actors[actor].as_ref().unwrap().world_bounds.unwrap();
    location.x - extents.x
}

/// `AActor::IsBlockedBy(Other)` (`Engine.dll` HP1 `0x10352140`, HP2
/// `0x103580c0`), which `ULevel::MoveActor`'s hit loop (HP1
/// `0x103aa606..0x103aa7a8`, HP2 `0x103b443d..0x103b45eb`) and
/// `ULevel::CheckEncroachment` (HP1 `0x103ab433..0x103ab5c6`) inline.
/// The `Other == Level` case returns `bCollideWorld`; the level is never a
/// collision actor here, because world geometry is swept as BSP.
///
/// A brush on either side blocks only an actor that collides with the world,
/// by the brush's `bBlockPlayers` for a player-controlled `PlayerPawn` and its
/// `bBlockActors` otherwise. Between other actors each side tests the other's
/// `bBlockPlayers` when it is a player-controlled `PlayerPawn` or a
/// `Projectile`, and its `bBlockActors` when it is not.
pub(super) fn is_blocked_by(actor: &CollisionActor, other: &CollisionActor) -> bool {
    let brush_blocks = |brush: &CollisionActor, actor: &CollisionActor| {
        actor.collide_world
            && if actor.player_controlled {
                brush.block_players
            } else {
                brush.block_actors
            }
    };
    let flags_block = |blocker: &CollisionActor, actor: &CollisionActor| {
        if actor.player_controlled || actor.projectile {
            blocker.block_players
        } else {
            blocker.block_actors
        }
    };
    if is_brush(other) {
        brush_blocks(other, actor)
    } else if is_brush(actor) {
        brush_blocks(actor, other)
    } else {
        flags_block(other, actor) && flags_block(actor, other)
    }
}

/// `Brush != None && IsA(ABrush)`, the brush test of `AActor::IsBlockedBy`.
fn is_brush(actor: &CollisionActor) -> bool {
    actor.brush.is_some() && actor.brush_class
}

#[cfg(test)]
pub(super) fn placement_blocked(first: &CollisionActor, second: &CollisionActor) -> bool {
    is_blocked_by(first, second) && collision_actors_overlap(first, second)
}

pub(in crate::world) fn actor_pair(first: usize, second: usize) -> (usize, usize) {
    if first < second {
        (first, second)
    } else {
        (second, first)
    }
}

pub(super) fn within_sight(
    eye: Vec3,
    target: Vec3,
    forward: Vec3,
    sight_radius: f32,
    peripheral_vision: f32,
) -> bool {
    let direction = target - eye;
    direction.length() <= sight_radius
        && (peripheral_vision <= 0.0
            || direction
                .try_normalize()
                .is_some_and(|direction| forward.dot(direction) >= peripheral_vision))
}

pub(super) fn player_can_see_me_candidate(
    pawn: Vec3,
    target: Vec3,
    forward: Vec3,
    behind_view: bool,
) -> bool {
    const SIGHT_RADIUS: f32 = 500.0;
    const VIEW_CONE_COSINE: f32 = 0.258_819_04;

    let direction = target - pawn;
    let distance_squared = direction.length_squared();
    distance_squared <= SIGHT_RADIUS * SIGHT_RADIUS
        && (behind_view
            || distance_squared == 0.0
            || within_sight(pawn, target, forward, SIGHT_RADIUS, VIEW_CONE_COSINE))
}

pub(super) fn smooth_remaining_delta(delta: Vec3, normal: Vec3, fraction: f32) -> Option<Vec3> {
    if fraction >= 1.0 {
        return None;
    }
    let aligned = (delta - normal * delta.dot(normal)) * (1.0 - fraction);
    (delta.dot(aligned) >= 0.0).then_some(aligned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collision_actor(actor: usize, location: Vec3, block_players: bool) -> CollisionActor {
        CollisionActor {
            actor,
            location,
            height: 10.0,
            radius: 10.0,
            width: 0.0,
            rotation: Mat3::IDENTITY,
            collide_type: 0,
            b_static: false,
            collide_actors: true,
            block_actors: block_players,
            block_players,
            collide_world: false,
            brush_class: false,
            projectile: false,
            player_controlled: actor == 0,
            brush: None,
            pre_pivot: Vec3::ZERO,
            main_scale: Vec3::ONE,
            shape_bounds: None,
        }
    }

    fn test_collision_fields() -> CollisionFields {
        let field = |index: usize| runtime_actor_id(900 + index);
        CollisionFields {
            location: field(0),
            height: field(1),
            radius: field(2),
            width: field(3),
            rotation: field(4),
            collide_type: field(5),
            b_static: field(6),
            collide_actors: field(7),
            block_actors: field(8),
            block_players: field(9),
            collide_world: field(12),
            brush: field(10),
            pre_pivot: field(11),
            main_scale: None,
            brush_class: false,
            projectile: false,
            player_pawn: false,
        }
    }

    #[test]
    fn only_colliding_actors_require_a_usable_collision_size() {
        let fields = test_collision_fields();
        let mut instance = InstanceState::default();
        instance.insert(
            fields.width.clone(),
            StoredValue::Value(Value::Float(-553_295_800_000.0)),
        );
        instance.insert(
            fields.collide_actors.clone(),
            StoredValue::Value(Value::Bool(false)),
        );
        let actor = collision_actor_from_fields(1, &instance, &fields, None, None, false).unwrap();
        assert!(!actor.collide_actors);
        assert_eq!(actor.width, -553_295_800_000.0);

        instance.insert(
            fields.collide_actors.clone(),
            StoredValue::Value(Value::Bool(true)),
        );
        // `AActor::SetCollisionSize` stores negative sizes unchecked.
        assert!(collision_actor_from_fields(1, &instance, &fields, None, None, false).is_ok());
        instance.insert(
            fields.width.clone(),
            StoredValue::Value(Value::Float(f32::NAN)),
        );
        assert!(collision_actor_from_fields(1, &instance, &fields, None, None, false).is_err());
    }

    #[test]
    fn player_probe_accepts_trigger_overlaps_but_not_blocking_actors() {
        let player = collision_actor(0, Vec3::ZERO, true);
        let trigger = collision_actor(1, Vec3::X * 5.0, false);
        let wall = collision_actor(2, Vec3::X * 5.0, true);

        assert!(!is_blocked_by(&player, &trigger));
        assert!(cylinders_overlap(
            player.location,
            player.height,
            player.radius,
            trigger.location,
            trigger.height,
            trigger.radius,
        ));
        assert!(is_blocked_by(&player, &wall));
        assert!(!placement_blocked(&player, &trigger));
        assert!(placement_blocked(&player, &wall));
    }

    #[test]
    fn blocking_follows_engine_is_blocked_by() {
        let actor = |player_controlled: bool, projectile: bool, block_actors, block_players| {
            CollisionActor {
                block_actors,
                block_players,
                collide_world: true,
                projectile,
                player_controlled,
                ..collision_actor(1, Vec3::ZERO, false)
            }
        };
        let brush = |block_actors, block_players| CollisionActor {
            brush_class: true,
            brush: Some(crate::world::tests::solid_box_collision()),
            ..actor(false, false, block_actors, block_players)
        };

        // Each non-brush side tests the other's bBlockPlayers when it is a
        // player-controlled PlayerPawn or a Projectile, and its bBlockActors
        // otherwise, so both directions must agree.
        let player = actor(true, false, true, true);
        let pawn = actor(false, false, true, false);
        let projectile = actor(false, true, false, false);
        let player_blocker = actor(false, false, false, true);
        assert!(!is_blocked_by(&player, &pawn));
        assert!(!is_blocked_by(&pawn, &player));
        assert!(is_blocked_by(&player, &player_blocker));
        assert!(is_blocked_by(&player_blocker, &player));
        let player_without_block_actors = actor(true, false, false, true);
        assert!(!is_blocked_by(
            &player_without_block_actors,
            &player_blocker
        ));
        assert!(!is_blocked_by(&projectile, &pawn));
        assert!(!is_blocked_by(&projectile, &player_blocker));
        assert!(is_blocked_by(
            &actor(false, true, true, false),
            &player_blocker
        ));
        // A PlayerPawn without a Player is an ordinary actor.
        let unpossessed = actor(false, false, true, true);
        assert!(is_blocked_by(&unpossessed, &pawn));

        // A brush blocks an actor that collides with the world by its own
        // flag alone, with no projectile case, in either argument order.
        let solid_to_actors = brush(true, false);
        let solid_to_players = brush(false, true);
        assert!(is_blocked_by(&projectile, &solid_to_actors));
        assert!(is_blocked_by(&solid_to_actors, &projectile));
        assert!(!is_blocked_by(&projectile, &solid_to_players));
        assert!(is_blocked_by(&player, &solid_to_players));
        assert!(!is_blocked_by(&player, &solid_to_actors));
        assert!(is_blocked_by(&solid_to_players, &player));
        let no_world = CollisionActor {
            collide_world: false,
            ..pawn.clone()
        };
        assert!(!is_blocked_by(&no_world, &solid_to_actors));
        assert!(!is_blocked_by(&solid_to_actors, &no_world));
        // The brush test needs both a Brush model and the Brush class.
        let model_only = CollisionActor {
            brush_class: false,
            ..solid_to_actors.clone()
        };
        assert!(!is_blocked_by(&projectile, &model_only));
    }

    #[test]
    fn aligned_cylinder_stands_its_width_above_its_location() {
        // The shape of HP2's trigger for the basilisk cutscene: a thin, wide
        // cylinder placed well below the floor and raised back up to it.
        let mut trigger = collision_actor(1, Vec3::new(0.0, 0.0, -140.0), false);
        trigger.radius = 650.0;
        trigger.height = 5.0;
        let mut player = collision_actor(0, Vec3::X * 300.0, true);
        player.height = 42.0;
        player.radius = 15.0;
        let step_in = Vec3::X * -900.0;
        let outside = CollisionActor {
            location: Vec3::X * 800.0,
            ..player.clone()
        };
        assert!(!collision_actors_overlap(&player, &trigger));
        assert!(sweep_collision_actors(&outside, &trigger, step_in).is_none());

        trigger.width = 100.0;
        assert_eq!(collision_actor_center(&trigger).z, -40.0);
        assert!(collision_actors_overlap(&player, &trigger));
        assert!(sweep_collision_actors(&outside, &trigger, step_in).is_some());

        // The checking actor's own offset plays no part, and neither the
        // other primitives nor a line check's start point are raised.
        assert!(!collision_actors_overlap(&trigger, &player));
        assert_eq!(line_check_source(&trigger, Vec3::ONE).width, 0.0);
        for collide_type in [
            COLLIDE_ORIENTED_CYLINDER,
            COLLIDE_BOX,
            COLLIDE_ALIGNED_OVAL_CYLINDER,
            COLLIDE_ORIENTED_OVAL_CYLINDER,
        ] {
            trigger.collide_type = collide_type;
            assert_eq!(collision_actor_center(&trigger), trigger.location);
        }
    }

    #[test]
    fn hp1_box_collision_uses_width_and_actor_rotation() {
        let pawn = collision_actor(0, Vec3::new(20.0, -30.0, 0.0), true);
        let mut wall = collision_actor(1, Vec3::ZERO, true);
        wall.radius = 10.0;
        wall.width = 2.0;
        wall.rotation = Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2);
        wall.collide_type = COLLIDE_BOX;

        assert!(sweep_collision_actors(&pawn, &wall, Vec3::Y * 60.0).is_none());
        let mut pawn = pawn;
        pawn.location.x = 0.0;
        assert!(sweep_collision_actors(&pawn, &wall, Vec3::Y * 60.0).is_some());
    }

    #[test]
    fn hp1_box_collision_uses_radius_when_width_is_zero() {
        let pawn = collision_actor(0, Vec3::new(-30.0, 15.0, 0.0), true);
        let mut wall = collision_actor(1, Vec3::ZERO, true);
        wall.width = 0.0;
        wall.collide_type = COLLIDE_BOX;

        assert!(sweep_collision_actors(&pawn, &wall, Vec3::X * 60.0).is_some());
    }

    #[test]
    fn hp1_shape_collision_uses_offset_mesh_bounds_instead_of_the_cylinder() {
        let pawn = collision_actor(0, Vec3::new(-40.0, 20.0, 0.0), true);
        let mut table = collision_actor(1, Vec3::ZERO, true);
        table.radius = 100.0;
        table.collide_type = COLLIDE_SHAPE;
        table.shape_bounds = Some((Vec3::new(0.0, -2.0, -5.0), Vec3::new(40.0, 2.0, 5.0)));

        assert!(sweep_collision_actors(&pawn, &table, Vec3::X * 80.0).is_none());
        let mut pawn = pawn;
        pawn.location.y = 0.0;
        assert!(sweep_collision_actors(&pawn, &table, Vec3::X * 80.0).is_some());
    }

    #[test]
    fn visual_bounds_follow_actor_translation_and_rotation() {
        let (minimum, maximum) = transform_visual_bounds(
            Vec3::new(-1.0, -2.0, -3.0),
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(10.0, 20.0, 30.0),
            Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2),
        );
        assert!(minimum.abs_diff_eq(Vec3::new(8.0, 19.0, 27.0), 1.0e-5));
        assert!(maximum.abs_diff_eq(Vec3::new(12.0, 21.0, 33.0), 1.0e-5));
    }

    #[test]
    fn sight_rejects_targets_outside_radius_or_view_cone() {
        assert!(within_sight(Vec3::ZERO, Vec3::X * 10.0, Vec3::X, 20.0, 0.5));
        assert!(!within_sight(
            Vec3::ZERO,
            Vec3::Y * 10.0,
            Vec3::X,
            20.0,
            0.5
        ));
        assert!(!within_sight(
            Vec3::ZERO,
            Vec3::X * 30.0,
            Vec3::X,
            20.0,
            0.5
        ));
    }

    #[test]
    fn smooth_move_slides_the_untraveled_distance_along_a_wall() {
        assert_eq!(
            smooth_remaining_delta(Vec3::new(2.0, 4.0, 0.0), -Vec3::X, 0.25),
            Some(Vec3::new(0.0, 3.0, 0.0))
        );
        assert_eq!(smooth_remaining_delta(Vec3::X, -Vec3::X, 1.0), None);
    }

    #[test]
    fn a_moving_brush_sweeps_its_model_box_instead_of_its_collision_cylinder() {
        // A thin ±10 brush whose authored collision cylinder is far larger,
        // like Adv1Willow's rising stair slabs.
        let mut mover = collision_actor(1, Vec3::ZERO, false);
        mover.radius = 128.0;
        mover.height = 128.0;
        mover.brush = Some(crate::world::tests::solid_box_collision());
        assert_eq!(
            collision_actor_sweep_box(&mover),
            (Vec3::ZERO, Vec3::splat(9.49)),
            "UBoxPrim::GetCollisionBoundingBox less the 0.51 moving-brush shrink"
        );
        let beside = collision_actor(2, Vec3::new(60.0, 0.0, 25.0), true);
        assert!(
            sweep_collision_actors(&mover, &beside, Vec3::new(0.0, 0.0, 20.0)).is_none(),
            "a pawn beside the brush's real box is outside the sweep"
        );
        let above = collision_actor(3, Vec3::new(0.0, 0.0, 25.0), true);
        let hit = sweep_collision_actors(&mover, &above, Vec3::new(0.0, 0.0, 20.0))
            .expect("a pawn over the brush stops it");
        assert_eq!(hit.normal, Vec3::NEG_Z);
    }

    #[test]
    fn hash_cells_round_to_nearest_even_and_clamp_signed() {
        assert_eq!(collision_hash_cell(0.0), 128);
        assert_eq!(collision_hash_cell(127.9), 128);
        // 128 maps to 128.5 exactly, and 384 to 129.5: ties go to even.
        assert_eq!(collision_hash_cell(128.0), 128);
        assert_eq!(collision_hash_cell(384.0), 130);
        assert_eq!(collision_hash_cell(-32768.0), 0);
        assert_eq!(collision_hash_cell(-40_000.0), 0);
        assert_eq!(collision_hash_cell(5_000_000.0), 0x3fff);
        // fistp stores 0x80000000 for values it cannot convert.
        assert_eq!(collision_hash_cell(1.0e12), 0);
        assert_eq!(collision_hash_cell(f32::NAN), 0);
    }

    /// A brush whose only collision hull is cut by its own plane and the
    /// 32768-unit world box, as behind a shipped gate's non-CSG faces, while
    /// its serialized bounding box is the 20-unit cube it was built from.
    fn open_hull_brush() -> Arc<BspCollision> {
        use openhp1_map::{BspNode, Model, PrimitiveBounds};
        let model = Model {
            bounds: PrimitiveBounds {
                minimum: Vec3::splat(-10.0),
                maximum: Vec3::splat(10.0),
                valid: true,
                sphere: [0.0; 4],
            },
            vectors: Vec::new(),
            points: Vec::new(),
            nodes: vec![BspNode {
                plane: [0.0, -1.0, 0.0, 10.0],
                zone_mask: 0,
                flags: 0,
                vertex_pool: 0,
                surface: -1,
                back: -1,
                front: -1,
                coplanar: -1,
                collision_bound: 0,
                render_bound: -1,
                zones: [0; 2],
                vertex_count: 4,
                leaves: [0; 2],
            }],
            surfaces: Vec::new(),
            vertices: Vec::new(),
            shared_side_count: 0,
            zones: Vec::new(),
            polys: openhp1_package::ObjectReference::None,
            light_maps: Vec::new(),
            light_bits: Vec::new(),
            collision_bounds: Vec::new(),
            leaf_hulls: [0, -1]
                .into_iter()
                .chain(
                    [-10.0_f32, -10.0, -10.0, 32768.0, 10.0, 10.0]
                        .map(|value| value.to_bits() as i32),
                )
                .collect(),
            leaves: Vec::new(),
            lights: Vec::new(),
            root_outside: true,
            linked: false,
        };
        Arc::new(BspCollision::from_model(&model).unwrap())
    }

    #[test]
    fn line_checks_find_brushes_by_their_model_box_hash_cells() {
        let gate = CollisionActor {
            brush_class: true,
            brush: Some(open_hull_brush()),
            ..collision_actor(1, Vec3::ZERO, true)
        };
        let pawn_at = |x| collision_actor(0, Vec3::new(x, -40.0, 0.0), true);
        let delta = Vec3::new(0.0, 40.0, 0.0);
        let trace_box = |pawn: &CollisionActor| {
            let (center, extents) = collision_actor_sweep_box(pawn);
            (
                center.min(center + delta) - extents,
                center.max(center + delta) + extents,
            )
        };
        let hash_box = collision_actor_hash_box(&gate).unwrap();
        assert_eq!(hash_box, (Vec3::splat(-10.0), Vec3::splat(10.0)));
        // The index still sorts by bounds that reach the hull's far end.
        let (center, extents) = collision_actor_index_bounds(&gate).unwrap();
        assert!(center.x + extents.x >= 32768.0);

        // The hull itself stops a pawn 420 units along it, but that pawn's
        // trace shares no hash cell with the brush, so the hash never offers
        // the brush to the line check.
        let far = pawn_at(420.0);
        assert!(sweep_collision_actors(&far, &gate, delta).is_some());
        let (minimum, maximum) = trace_box(&far);
        assert!(!collision_hash_boxes_share_cell(hash_box, minimum, maximum));

        // In the brush's own cell the hull is tested, and blocks, as retail.
        let near = pawn_at(100.0);
        assert!(sweep_collision_actors(&near, &gate, delta).is_some());
        let (minimum, maximum) = trace_box(&near);
        assert!(collision_hash_boxes_share_cell(hash_box, minimum, maximum));
    }
    #[test]
    fn traces_offer_brushes_only_in_their_model_box_hash_cells() {
        let root = std::env::temp_dir().join(format!(
            "openhp1-runtime-trace-hash-cells-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("System")).unwrap();
        std::fs::write(
            root.join("System/Default.ini"),
            "[Core.System]\nPaths=*.u\n",
        )
        .unwrap();
        let mut runtime =
            ScriptRuntime::new(&root, &openhp1_package::GameProfile::HP1.settings()).unwrap();
        let gate = CollisionActor {
            brush_class: true,
            brush: Some(open_hull_brush()),
            ..collision_actor(1, Vec3::ZERO, true)
        };
        runtime.collision_actors = vec![
            None,
            Some(CachedCollisionActor::new(gate, test_collision_fields())),
        ];
        let mut trace = |x| {
            runtime
                .trace_collision_actors(
                    Vec3::new(x, -40.0, 0.0),
                    Vec3::new(x, 0.0, 0.0),
                    Vec3::ZERO,
                    0,
                    &InstanceState::default(),
                    true,
                )
                .unwrap()
                .into_iter()
                .map(|hit| hit.actor)
                .collect::<Vec<_>>()
        };

        // The gate's hull reaches x = 420, but a trace there shares no hash
        // cell with the gate's model box; one in the gate's cell hits it.
        assert!(trace(420.0).is_empty());
        assert_eq!(trace(100.0), [1]);
        let _ = std::fs::remove_dir_all(root);
    }
}
