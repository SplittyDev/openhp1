//! `APawn::physWalking` and `APawn::stepUp`. HP1 (`Engine.dll` `0x103e6b60`,
//! `0x103ec690`) and HP2 (`0x103f4130`, `0x103f94d0`) share both routines apart
//! from field offsets.

use super::*;
use crate::world::native::random_float;

/// `physWalking` stops after eight slices of one tick.
const MAX_ITERATIONS: usize = 8;
const MAX_SLICE: f32 = 0.05;
const MOVE_EPSILON: f32 = 0.0001;
/// A pawn faster than this per slice also has its slice halved.
const LONG_SLICE_SQUARED: f32 = 400.0;
/// Zone currents weaker than this push only players.
const STRONG_ZONE_SPEED_SQUARED: f32 = 90_000.0;
const SLIPPERY_FLOOR: f32 = 3.3;

/// What `physWalking` carries from one slice of a tick to the next.
struct Walk {
    player: bool,
    /// `Acceleration.SafeNormal()`, where the pawn wants to go.
    direction: Vec3,
    gravity_direction: Vec3,
    remaining: f32,
    /// `MayFall` was sent; it is sent at most once a tick.
    asked_may_fall: bool,
    /// `MayFall` left `bCanJump` set, so the pawn leaves the ledge.
    must_fall: bool,
}

/// `bHitSlopedWall`: a surface too steep to stand on but not vertical.
fn is_sloped_wall(hit: MovementHit) -> bool {
    hit.fraction < 1.0 && (0.01..WALKABLE_FLOOR_Z).contains(&hit.normal.z)
}

/// The part of `delta` along the surface with `normal`, for the untraveled
/// share of the move, or none when it would lead backward.
fn slide_along(delta: Vec3, normal: Vec3, fraction: f32) -> Option<Vec3> {
    let aligned = (delta - normal * delta.dot(normal)) * (1.0 - fraction);
    (aligned.dot(delta) >= 0.0).then_some(aligned)
}

/// Lays a horizontal velocity along `floor` without changing its speed.
fn velocity_along_floor(velocity: Vec3, floor: Vec3) -> Vec3 {
    let speed = velocity.length();
    if speed <= 0.0 || floor.z <= 0.0 {
        return velocity;
    }
    let mut along = velocity;
    along.z -= velocity.dot(floor) / floor.z;
    let length = along.length();
    if length > 0.0 {
        along * (speed / length)
    } else {
        along
    }
}

impl ScriptRuntime {
    fn location(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> std::result::Result<Vec3, String> {
        self.actor_vector(class, instance, "Location")
            .map(Vec3::from_array)
    }

    fn pawn_flag(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &str,
    ) -> std::result::Result<bool, String> {
        Ok(self
            .optional_actor_bool(class, instance, name)?
            .unwrap_or(false))
    }

    fn in_physics(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        physics: u8,
    ) -> std::result::Result<bool, String> {
        Ok(self.actor_byte(class, instance, "Physics")? == physics)
    }

    fn end_move(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<(), String> {
        self.set_actor_value(class, instance, "MoveTimer", Value::Float(-1.0))
    }

    fn shorten_move(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        seconds: f32,
    ) -> std::result::Result<(), String> {
        let timer = self.actor_float_any(class, instance, "MoveTimer")? - seconds;
        self.set_actor_value(class, instance, "MoveTimer", Value::Float(timer))
    }

    /// `APawn::stepUp(GravDir, DesiredDir, Delta, Hit)`: climbs over `hit` by
    /// `MaxStepHeight`, goes on by `delta` and settles again, recursing up a
    /// flight of steps. Returns the last hit.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_up(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        gravity_direction: Vec3,
        desired_direction: Vec3,
        delta: Vec3,
        hit: MovementHit,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<MovementHit, String> {
        let location = self.location(class, instance)?;
        if self.try_mount(actor, class, instance, hit, location, actions)? {
            return Ok(hit);
        }
        let down = gravity_direction * self.actor_float(class, instance, "MaxStepHeight")?;
        self.try_move_actor(actor, class, (-down).to_array(), instance, actions)?;
        let mut hit = self.try_move_actor(actor, class, delta.to_array(), instance, actions)?;
        if hit.fraction < 1.0 {
            if let Some(other) = self.pushed_decoration(class, hit, desired_direction)? {
                let mass = self.actor_float(class, instance, "Mass")?;
                let other_mass = self.other_actor_float(other, "Mass")?;
                let velocity = Vec3::from_array(self.actor_vector(class, instance, "Velocity")?)
                    * (mass / (mass + other_mass));
                self.set_actor_value(class, instance, "bJustTeleported", Value::Bool(true))?;
                self.set_actor_value(
                    class,
                    instance,
                    "Velocity",
                    Value::Vector(velocity.to_array()),
                )?;
                self.process_hit_wall(actor, class, instance, hit.normal, hit.actor, actions)?;
                if self.in_physics(class, instance, PHYS_FALLING)? {
                    return Ok(hit);
                }
            } else if hit.normal.z.abs() < 0.2 && delta.length_squared() * hit.fraction > 144.0 {
                hit = self.step_up(
                    actor,
                    class,
                    instance,
                    gravity_direction,
                    desired_direction,
                    delta * (1.0 - hit.fraction),
                    hit,
                    actions,
                )?;
                if self.in_physics(class, instance, PHYS_FALLING)? {
                    return Ok(hit);
                }
            } else {
                self.process_hit_wall(actor, class, instance, hit.normal, hit.actor, actions)?;
                let old_normal = hit.normal;
                if let Some(aligned) = slide_along(delta, hit.normal, hit.fraction) {
                    hit =
                        self.try_move_actor(actor, class, aligned.to_array(), instance, actions)?;
                    if hit.fraction < 1.0 {
                        self.process_hit_wall(
                            actor, class, instance, hit.normal, hit.actor, actions,
                        )?;
                        if self.in_physics(class, instance, PHYS_FALLING)? {
                            return Ok(hit);
                        }
                        let corner = two_wall_adjust(
                            aligned,
                            hit.normal,
                            old_normal,
                            desired_direction,
                            hit.fraction,
                        );
                        self.try_move_actor(actor, class, corner.to_array(), instance, actions)?;
                    }
                }
            }
        }
        hit = self.try_move_actor(actor, class, down.to_array(), instance, actions)?;
        if hit.fraction < 1.0
            && hit.normal.z < 0.5
            && let Some(slide) = slide_along(down, hit.normal, hit.fraction)
        {
            hit = self.try_move_actor(actor, class, slide.to_array(), instance, actions)?;
        }
        Ok(hit)
    }

    /// The pushable `Decoration` a player walks straight into.
    fn pushed_decoration(
        &mut self,
        class: &ResolvedObject,
        hit: MovementHit,
        desired_direction: Vec3,
    ) -> std::result::Result<Option<usize>, String> {
        let Some(other) = hit.actor else {
            return Ok(None);
        };
        let pushes = hit.normal.dot(desired_direction) < -0.9
            && self
                .class_has_name(class, "PlayerPawn")
                .map_err(|error| error.to_string())?
            && self
                .actor_has_class(other, "Decoration")
                .map_err(|error| error.to_string())?
            && self.other_actor_bool(other, "bPushable")?;
        Ok(pushes.then_some(other))
    }

    /// `calcVelocity` for walking.
    fn walking_velocity(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        zone: &ZonePhysics,
        player: bool,
        elapsed: f32,
    ) -> std::result::Result<Vec3, String> {
        let slow_player = player && self.pawn_flag(class, instance, "bIsWalking")?;
        let mut velocity = Vec3::from_array(self.actor_vector(class, instance, "Velocity")?);
        let mut acceleration =
            Vec3::from_array(self.actor_vector(class, instance, "Acceleration")?);
        if acceleration.length_squared() > 0.0001 {
            let mut rate = self.actor_float(class, instance, "AccelRate")?;
            if slow_player {
                rate *= 0.3;
            }
            let magnitude = acceleration.length();
            let direction = acceleration / magnitude;
            if magnitude > rate {
                acceleration = direction * rate;
                self.set_actor_value(
                    class,
                    instance,
                    "Acceleration",
                    Value::Vector(acceleration.to_array()),
                )?;
            }
            velocity -=
                (velocity - direction * velocity.length()) * (zone.ground_friction * elapsed);
        } else {
            velocity = brake_ground_velocity(velocity, zone.ground_friction, elapsed);
        }
        velocity += acceleration * elapsed;

        let mut maximum_speed = self.actor_float(class, instance, "GroundSpeed")?;
        if !player {
            maximum_speed *= self.actor_float(class, instance, "DesiredSpeed")?;
        } else if slow_player {
            maximum_speed *= 0.3;
        }
        let speed = velocity.length();
        if speed > maximum_speed && speed > 0.0 {
            velocity *= maximum_speed / speed;
        }
        self.set_actor_value(
            class,
            instance,
            "Velocity",
            Value::Vector(velocity.to_array()),
        )?;
        Ok(velocity)
    }

    pub(in crate::world) fn tick_walking(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        elapsed: f32,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        if !self
            .class_has_name(class, "Pawn")
            .map_err(|error| error.to_string())?
        {
            return Ok(());
        }
        let old_location = self.location(class, instance)?;
        // `APawn::physWalking` (HP2 `0x103f4158`; HP1 has the same test).
        if self.outside_world(old_location) {
            return self.call_actor_event(
                actor,
                class,
                instance,
                "FellOutOfWorld",
                Vec::new(),
                actions,
            );
        }
        let Some(zone) = self.zone_physics(old_location, actor, instance)? else {
            return Ok(());
        };
        let player = self
            .class_has_name(class, "PlayerPawn")
            .map_err(|error| error.to_string())?;
        let mut acceleration = self.actor_vector(class, instance, "Acceleration")?;
        acceleration[2] = 0.0;
        self.set_actor_value(class, instance, "Acceleration", Value::Vector(acceleration))?;
        let mut desired_move = self.walking_velocity(class, instance, &zone, player, elapsed)?;
        if player || zone.velocity.length_squared() > STRONG_ZONE_SPEED_SQUARED {
            desired_move += zone.velocity * (25.0 * elapsed);
        }
        self.set_actor_value(
            class,
            instance,
            "OldLocation",
            Value::Vector(old_location.to_array()),
        )?;
        self.set_actor_value(class, instance, "bJustTeleported", Value::Bool(false))?;

        let gravity_direction = Vec3::Z * if zone.gravity.z > 0.0 { 1.0 } else { -1.0 };
        let reach = self.actor_float(class, instance, "MaxStepHeight")? + 2.0;
        let down = gravity_direction * reach;
        let mut floor_normal = Vec3::Z;
        let mut walk = Walk {
            player,
            direction: Vec3::from_array(acceleration).normalize_or_zero(),
            gravity_direction,
            remaining: elapsed,
            asked_may_fall: false,
            must_fall: false,
        };

        for _ in 0..MAX_ITERATIONS {
            if walk.remaining <= 0.0 {
                break;
            }
            if self.destroyed.contains(&actor) {
                return Ok(());
            }
            let slice = if walk.remaining > MAX_SLICE
                && (player || (desired_move * walk.remaining).length_squared() > LONG_SLICE_SQUARED)
            {
                (walk.remaining * 0.5).min(MAX_SLICE)
            } else {
                walk.remaining
            };
            walk.remaining -= slice;
            let slice_start = self.location(class, instance)?;
            let mut delta = desired_move * slice;
            let standing = delta.abs().max_element() < MOVE_EPSILON;
            if standing {
                walk.remaining = 0.0;
                self.set_actor_value(class, instance, "bHitSlopedWall", Value::Bool(false))?;
            } else {
                let watches_ledges = (!player || self.pawn_flag(class, instance, "bIsWalking")?)
                    && !self.pawn_flag(class, instance, "bCanFly")?;
                if watches_ledges {
                    delta =
                        self.avoid_ledge(actor, class, instance, &mut walk, delta, slice, actions)?;
                }
                let (moved_by, hit) =
                    self.walk_slice(actor, class, instance, player, delta, actions)?;
                if hit.fraction < 1.0 {
                    if hit.normal.z > WALKABLE_FLOOR_Z {
                        floor_normal = hit.normal;
                    }
                    self.step_up(
                        actor,
                        class,
                        instance,
                        gravity_direction,
                        moved_by.normalize_or_zero(),
                        moved_by * (1.0 - hit.fraction),
                        hit,
                        actions,
                    )?;
                    if self.destroyed.contains(&actor) {
                        return Ok(());
                    }
                    match self.actor_byte(class, instance, "Physics")? {
                        PHYS_FALLING => {
                            walk.remaining +=
                                self.unused_slice(class, instance, slice_start, delta, slice)?;
                            self.call_actor_event(
                                actor,
                                class,
                                instance,
                                "Falling",
                                Vec::new(),
                                actions,
                            )?;
                            return self.leave_walking(
                                actor,
                                class,
                                instance,
                                walk.remaining,
                                actions,
                            );
                        }
                        PHYS_PROJECTILE | PHYS_SWIMMING => return Ok(()),
                        _ => {}
                    }
                }
            }

            // A standing pawn whose feet are already the right height above
            // its base skips the floor sweep.
            if standing {
                let feet = self.location(class, instance)?
                    - Vec3::Z * self.actor_float_any(class, instance, "CollisionHeight")?;
                let ground = self.line_check_between(
                    actor,
                    class,
                    instance,
                    feet,
                    feet - Vec3::Z * 20.0,
                    Some(Vec3::ZERO),
                )?;
                if (4.1..=4.6).contains(&(ground.fraction * 20.0))
                    && self.hit_object(class, instance, ground)?
                        == self.actor_object(class, instance, "Base")?
                {
                    continue;
                }
            }

            let mut floor =
                self.single_line_check_actor(actor, class, down.to_array(), instance)?;
            let floor_distance = reach * floor.fraction;
            let base = self.actor_object(class, instance, "Base")?;
            let same_base = self.hit_object(class, instance, floor)? == base;
            if floor.fraction < 1.0 {
                if floor.normal.z > WALKABLE_FLOOR_Z {
                    floor_normal = floor.normal;
                }
                if !same_base || floor_distance > MAX_FLOOR_DIST {
                    floor =
                        self.try_move_actor(actor, class, down.to_array(), instance, actions)?;
                    let landed_on = self.hit_object(class, instance, floor)?;
                    if landed_on != base {
                        self.set_actor_base(actor, class, instance, landed_on, actions, true)?;
                    }
                    if self.in_physics(class, instance, PHYS_SWIMMING)? {
                        return Ok(());
                    }
                } else if floor_distance < MIN_FLOOR_DIST {
                    let raise = Vec3::Z * (AVG_FLOOR_DIST - floor_distance);
                    self.try_move_actor(actor, class, raise.to_array(), instance, actions)?;
                    floor.fraction = 0.0;
                }
            }

            if !walk.must_fall && floor.fraction < 1.0 && floor.normal.z >= WALKABLE_FLOOR_Z {
                if floor.normal.z < 1.0 && floor.normal.z * zone.ground_friction < SLIPPERY_FLOOR {
                    let pull =
                        zone.gravity * (elapsed * elapsed) / (2.0 * zone.ground_friction.max(0.5));
                    let slide = pull - floor.normal * pull.dot(floor.normal);
                    if slide.dot(pull) >= 0.0 {
                        self.try_move_actor(actor, class, slide.to_array(), instance, actions)?;
                    }
                    if self.in_physics(class, instance, PHYS_SWIMMING)? {
                        return Ok(());
                    }
                }
                continue;
            }

            if !walk.must_fall {
                if self.pawn_flag(class, instance, "bCanJump")?
                    && !walk.asked_may_fall
                    && self.is_probing(actor, class, "MayFall")?
                {
                    walk.asked_may_fall = true;
                    self.call_actor_event(actor, class, instance, "MayFall", Vec::new(), actions)?;
                }
                if !self.pawn_flag(class, instance, "bCanJump")?
                    || self.pawn_flag(class, instance, "bIsWalking")?
                {
                    for property in ["Velocity", "Acceleration"] {
                        self.set_actor_value(class, instance, property, Value::Vector([0.0; 3]))?;
                    }
                    self.set_actor_location(actor, class, instance, old_location, actions)?;
                    return self.end_move(class, instance);
                }
            }
            if floor.fraction < 1.0 {
                self.set_actor_value(class, instance, "bHitSlopedWall", Value::Bool(true))?;
            }
            walk.remaining = if delta == Vec3::ZERO {
                0.0
            } else {
                walk.remaining + self.unused_slice(class, instance, slice_start, delta, slice)?
            };
            let mut velocity = self.actor_vector(class, instance, "Velocity")?;
            velocity[2] = 0.0;
            self.set_actor_value(class, instance, "Velocity", Value::Vector(velocity))?;
            self.call_actor_event(actor, class, instance, "Falling", Vec::new(), actions)?;
            if self.destroyed.contains(&actor) {
                return Ok(());
            }
            if self.in_physics(class, instance, PHYS_WALKING)? {
                self.set_actor_physics(actor, class, instance, PHYS_FALLING, None, actions)?;
            }
            if !walk.must_fall && self.in_physics(class, instance, PHYS_FALLING)? {
                if !self.actor_bool(class, instance, "bJustTeleported")? && walk.remaining < elapsed
                {
                    let height_velocity = self.actor_vector(class, instance, "Velocity")?[2];
                    let mut velocity = (self.location(class, instance)? - old_location)
                        / (elapsed - walk.remaining);
                    velocity.z = height_velocity;
                    self.set_actor_value(
                        class,
                        instance,
                        "Velocity",
                        Value::Vector(velocity.to_array()),
                    )?;
                }
                return self.leave_walking(actor, class, instance, walk.remaining, actions);
            }
            let rest = desired_move * walk.remaining;
            self.try_move_actor(actor, class, rest.to_array(), instance, actions)?;
            walk.remaining = 0.0;
        }

        if !self.actor_bool(class, instance, "bJustTeleported")? {
            let velocity = (self.location(class, instance)? - old_location) / elapsed;
            self.set_actor_value(
                class,
                instance,
                "Velocity",
                Value::Vector(velocity_along_floor(velocity, floor_normal).to_array()),
            )?;
        }
        Ok(())
    }

    /// The share of `slice` left over when the pawn covered less of `delta`
    /// than it wanted.
    fn unused_slice(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        slice_start: Vec3,
        delta: Vec3,
        slice: f32,
    ) -> std::result::Result<f32, String> {
        let moved = (self.location(class, instance)? - slice_start)
            .truncate()
            .length();
        Ok((1.0 - (moved / delta.length()).min(1.0)) * slice)
    }

    /// Spends the rest of the tick in the mode walking switched to.
    fn leave_walking(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        remaining: f32,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        match self.actor_byte(class, instance, "Physics")? {
            PHYS_FALLING if remaining > 0.01 => {
                self.tick_falling(actor, class, instance, remaining, actions)
            }
            PHYS_FLYING => {
                let speed = self.actor_float(class, instance, "AirSpeed")?;
                let rate = self.actor_float(class, instance, "AccelRate")?;
                self.set_actor_value(
                    class,
                    instance,
                    "Velocity",
                    Value::Vector([0.0, 0.0, speed]),
                )?;
                self.set_actor_value(
                    class,
                    instance,
                    "Acceleration",
                    Value::Vector([0.0, 0.0, rate]),
                )?;
                if remaining > 0.01 {
                    self.tick_flying(actor, class, instance, remaining, actions, false)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The object `Hit.Actor` names: a BSP hit is the `Level`.
    fn hit_object(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        hit: MovementHit,
    ) -> std::result::Result<Option<ObjectId>, String> {
        match hit.actor {
            _ if hit.fraction >= 1.0 => Ok(None),
            Some(actor) => Ok(self.actor_objects.get(&actor).cloned()),
            None => self.actor_object(class, instance, "Level"),
        }
    }

    /// Moves one slice. After touching a sloped wall the pawn looks ahead and
    /// moves along the wall's foot instead of climbing it. Returns the delta
    /// it tried and the hit.
    fn walk_slice(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        player: bool,
        mut delta: Vec3,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(Vec3, MovementHit), String> {
        if !self.pawn_flag(class, instance, "bHitSlopedWall")? {
            let hit = self.try_move_actor(actor, class, delta.to_array(), instance, actions)?;
            self.set_actor_value(
                class,
                instance,
                "bHitSlopedWall",
                Value::Bool(is_sloped_wall(hit)),
            )?;
            return Ok((delta, hit));
        }
        let location = self.location(class, instance)?;
        let direction = delta.normalize_or_zero();
        let ahead = location + direction * (delta.length() + 4.0).max(30.0);
        let wall = self.line_check_between(actor, class, instance, location, ahead, None)?;
        let mut sloped = is_sloped_wall(wall);
        if sloped {
            let normal = Vec3::new(wall.normal.x, wall.normal.y, 0.0).normalize_or_zero();
            delta -= normal * delta.dot(normal);
        } else if player {
            let height = self.actor_float_any(class, instance, "CollisionHeight")?;
            let step = self.actor_float(class, instance, "MaxStepHeight")?;
            let start = location + Vec3::Z * (step + 4.0 - height);
            for side in [0.0, -1.0, 1.0] {
                let toward = Vec3::new(
                    direction.x - side * direction.y,
                    direction.y + side * direction.x,
                    direction.z,
                )
                .normalize_or_zero();
                let hit = self.line_check_between(
                    actor,
                    class,
                    instance,
                    start,
                    start + toward * 100.0,
                    Some(Vec3::ZERO),
                )?;
                if is_sloped_wall(hit) {
                    sloped = true;
                    break;
                }
            }
        }
        self.set_actor_value(class, instance, "bHitSlopedWall", Value::Bool(sloped))?;
        let hit = self.try_move_actor(actor, class, delta.to_array(), instance, actions)?;
        Ok((delta, hit))
    }

    /// `physWalking`'s ledge handling: a pawn about to walk off a ledge turns
    /// along it, backs away from it (`bAvoidLedges`), or keeps going when it
    /// can jump and would otherwise have to turn sharply. Returns the delta to
    /// move by.
    #[allow(clippy::too_many_arguments)]
    fn avoid_ledge(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        walk: &mut Walk,
        delta: Vec3,
        slice: f32,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<Vec3, String> {
        let radius = self.actor_float_any(class, instance, "CollisionRadius")?;
        let height = self.actor_float_any(class, instance, "CollisionHeight")?;
        let step = self.actor_float(class, instance, "MaxStepHeight")?;
        let avoids_ledges = self.pawn_flag(class, instance, "bAvoidLedges")?;
        let gravity = walk.gravity_direction;
        let location = self.location(class, instance)?;
        let offset = walk.direction * radius * if avoids_ledges { 1.0 } else { 0.5 };
        let length = delta.length();
        let point = Some(Vec3::ZERO);

        let ahead = location + delta + offset;
        if self
            .line_check_between(actor, class, instance, location, ahead, point)?
            .fraction
            < 1.0
        {
            return Ok(delta);
        }
        let depth = (length + radius + height + 4.0).max(height + step + 4.0);
        let mut below = self.line_check_between(
            actor,
            class,
            instance,
            ahead,
            ahead + gravity * depth,
            point,
        )?;
        let distance = depth * below.fraction;
        let normal = below.normal;
        let half = (radius * 0.5).min(14.0);
        let probe = Some(Vec3::new(half, half, height));
        // A walkable slope may drop farther than a step.
        let too_deep = below.fraction < 1.0
            && normal.z > WALKABLE_FLOOR_Z
            && height + step + 4.0 < distance
            && height
                + 4.0
                + (length + radius) * (1.0 - normal.z * normal.z).max(0.0).sqrt() / normal.z
                < distance;
        if below.fraction == 1.0 || too_deep {
            below = self.line_check_between(
                actor,
                class,
                instance,
                ahead,
                ahead + gravity * (step + 4.0),
                probe,
            )?;
        }
        if below.fraction < 1.0 {
            return Ok(delta);
        }

        let move_direction = delta / length;
        let feet = gravity * (height + 6.0);
        let edge = self.line_check_between(
            actor,
            class,
            instance,
            location + walk.direction * length + offset + feet,
            location - walk.direction * (2.0 * radius) + feet,
            point,
        )?;
        let to_floor = gravity * (step + 6.0);
        let speed = self.actor_float(class, instance, "GroundSpeed")?;
        let desired_speed = self.actor_float(class, instance, "DesiredSpeed")?;
        let mut checked = false;
        let mut must_jump;
        let mut result;
        if edge.fraction >= 1.0 {
            must_jump = true;
            result = Vec3::new(move_direction.y, -move_direction.x, 0.0)
                * (desired_speed.min(0.8) * speed * slice);
            let beside = location + result;
            let clear = self
                .line_check_between(actor, class, instance, location, beside, None)?
                .fraction
                == 1.0;
            if clear
                && self
                    .line_check_between(actor, class, instance, beside, beside + to_floor, None)?
                    .fraction
                    == 1.0
            {
                result = -result;
            } else {
                checked = true;
            }
        } else if avoids_ledges {
            must_jump = false;
            result =
                Vec3::new(edge.normal.x, edge.normal.y, 0.0) * -(speed * desired_speed * slice);
            if self.pawn_flag(class, instance, "bStopAtLedges")? {
                self.end_move(class, instance)?;
            } else {
                self.shorten_move(class, instance, 0.25)?;
            }
        } else {
            let mut along = Vec3::new(edge.normal.y, -edge.normal.x, 0.0).normalize_or_zero();
            if along.dot(walk.direction) < 0.0 {
                along = -along;
            }
            let agreement = along.dot(walk.direction);
            must_jump = agreement < 0.5
                || (agreement < 0.7 && self.pawn_flag(class, instance, "bCanJump")?);
            let share = if agreement >= 0.7 {
                desired_speed
            } else {
                desired_speed.min(0.8)
            };
            result = along * (share * speed * slice);
        }

        if walk.player {
            must_jump = false;
            if !checked {
                let there = location + result + offset;
                if self
                    .line_check_between(actor, class, instance, location, there, None)?
                    .fraction
                    == 1.0
                    && self
                        .line_check_between(actor, class, instance, there, there + to_floor, probe)?
                        .fraction
                        == 1.0
                {
                    self.set_actor_value(class, instance, "Acceleration", Value::Vector([0.0; 3]))?;
                    result = Vec3::ZERO;
                }
            }
        }

        if must_jump && self.pawn_flag(class, instance, "bCanJump")? {
            if !self.is_probing(actor, class, "MayFall")? {
                result = walk.direction * length;
            } else if !walk.asked_may_fall {
                must_jump = false;
                walk.asked_may_fall = true;
                self.call_actor_event(actor, class, instance, "MayFall", Vec::new(), actions)?;
                if self.pawn_flag(class, instance, "bCanJump")? {
                    walk.must_fall = true;
                    result = walk.direction * length;
                }
            }
        }
        if self.pawn_flag(class, instance, "bCanJump")? {
            return Ok(result);
        }

        if must_jump {
            // A narrow gap may have floor again just beyond it.
            let beyond = location + move_direction * (length + radius);
            let mut hit =
                self.line_check_between(actor, class, instance, location, beyond, None)?;
            if hit.fraction == 1.0 {
                hit = self.line_check_between(
                    actor,
                    class,
                    instance,
                    beyond,
                    beyond + to_floor,
                    None,
                )?;
                if hit.fraction < 1.0 {
                    let there = location + delta;
                    hit = self.line_check_between(
                        actor,
                        class,
                        instance,
                        there,
                        there + to_floor,
                        None,
                    )?;
                }
            }
            if hit.fraction < 1.0 {
                return Ok(delta);
            }
            if random_float(&mut self.random_state) < 2.0 * slice {
                self.end_move(class, instance)?;
            } else {
                self.shorten_move(class, instance, 0.1)?;
            }
        }
        if checked {
            return Ok(result);
        }
        let there = location + result + offset;
        let mut hit = self.line_check_between(actor, class, instance, location, there, None)?;
        if hit.fraction == 1.0 {
            hit = self.line_check_between(actor, class, instance, there, there + to_floor, None)?;
        } else if move_direction.dot(hit.normal)
            < self.actor_float_any(class, instance, "MinHitWall")?
        {
            self.end_move(class, instance)?;
        }
        if hit.fraction == 1.0 {
            let under = self.line_check_between(
                actor,
                class,
                instance,
                location,
                location + to_floor,
                probe,
            )?;
            self.set_actor_value(class, instance, "Acceleration", Value::Vector([0.0; 3]))?;
            walk.remaining = 0.0;
            self.end_move(class, instance)?;
            result = if under.fraction == 1.0 {
                move_direction * -(slice * speed)
            } else {
                Vec3::ZERO
            };
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_steep_leaning_surfaces_are_sloped_walls() {
        let hit = |fraction, z: f32| MovementHit {
            fraction,
            normal: Vec3::new((1.0 - z * z).sqrt(), 0.0, z),
            actor: None,
            node: None,
        };
        assert!(is_sloped_wall(hit(0.5, 0.316)));
        assert!(!is_sloped_wall(hit(1.0, 0.316)));
        assert!(!is_sloped_wall(hit(0.5, 0.0)));
        assert!(!is_sloped_wall(hit(0.5, 0.7)));
    }

    #[test]
    fn walking_velocity_follows_the_floor_at_the_same_speed() {
        let floor = Vec3::new(-0.6, 0.0, 0.8);
        let velocity = velocity_along_floor(Vec3::X * 100.0, floor);
        assert!((velocity - Vec3::new(80.0, 0.0, 60.0)).length() < 0.001);
        assert_eq!(velocity_along_floor(Vec3::ZERO, floor), Vec3::ZERO);
        assert_eq!(velocity_along_floor(Vec3::Y * 5.0, Vec3::Z), Vec3::Y * 5.0);
    }
}
