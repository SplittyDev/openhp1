//! HP2's latent pawn moves, `APawn::moveToward` and `APawn::rotateToward`
//! (`Engine.dll` `0x103e6ed0`, `0x103e7800`), used when
//! `GameProfile::revised_pawn_moves` is set.

use super::*;

/// How long `MoveToward` follows another pawn before it gives up.
const FOLLOW_PAWN_SECONDS: f32 = 1.2;

/// What one `moveToward` call sees of the pawn.
#[derive(Clone, Copy)]
struct MoveProgress {
    location: Vec3,
    /// Where the pawn was before its last physics tick.
    old_location: Vec3,
    destination: Vec3,
    speed: f32,
    /// `CollisionHeight`.
    height: f32,
    walking: bool,
}

impl MoveProgress {
    fn offset(&self) -> Vec3 {
        let mut offset = self.destination - self.location;
        if self.walking {
            offset.z = 0.0;
        }
        offset
    }

    /// The pawn has speed but its last tick did not move it.
    fn is_stuck(&self) -> bool {
        self.location == self.old_location && self.speed != 0.0
    }

    /// The pawn passed its destination during the last tick, at most three
    /// times the tick's distance away. A stuck pawn must be within 4 units.
    fn has_arrived(&self) -> bool {
        let offset = self.offset();
        let distance_squared = offset.truncate().length_squared();
        let passed = if self.is_stuck() {
            distance_squared < 16.0
        } else {
            let moved = self.location - self.old_location;
            (self.destination - self.old_location).dot(moved) > 0.0
                && moved.dot(offset) < 0.0
                && distance_squared / 9.0 < moved.truncate().length_squared()
        };
        passed && offset.z.abs() < self.height.max(48.0)
    }
}

impl ScriptRuntime {
    /// `APawn::setMoveTimer`.
    pub(in crate::world) fn move_duration(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        distance: f32,
        desired_speed: f32,
    ) -> std::result::Result<f32, String> {
        let speed = match self.actor_byte(class, instance, "Physics")? {
            PHYS_WALKING | PHYS_FALLING | PHYS_SPIDER => {
                self.actor_float(class, instance, "GroundSpeed")?
            }
            PHYS_SWIMMING => self.actor_float(class, instance, "WaterSpeed")?,
            PHYS_FLYING => self.actor_float(class, instance, "AirSpeed")?,
            _ => 200.0,
        } * desired_speed;
        Ok(if speed == 0.0 {
            0.5
        } else {
            1.0 + 1.3 * distance / speed
        })
    }

    /// The rest of `execMoveTo` and `execMoveToward`: the pawn turns and
    /// accelerates in the tick that starts the move.
    pub(in crate::world) fn start_revised_move(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        follows_pawn: bool,
    ) -> std::result::Result<(), String> {
        let duration = if follows_pawn {
            FOLLOW_PAWN_SECONDS
        } else {
            let location = Vec3::from_array(self.actor_vector(class, instance, "Location")?);
            let destination =
                Vec3::from_array(self.actor_vector(class, instance, "Destination")?);
            let desired_speed = self.actor_float(class, instance, "DesiredSpeed")?;
            self.move_duration(
                class,
                instance,
                (destination - location).length(),
                desired_speed,
            )?
        };
        self.set_actor_value(class, instance, "MoveTimer", Value::Float(duration))?;
        self.rotate_toward(class, instance)?;
        self.move_toward(class, instance)?;
        Ok(())
    }

    /// A pawn that flies or swims without `bCanStrafe` can only accelerate
    /// the way it faces.
    fn glides(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> std::result::Result<bool, String> {
        Ok(matches!(
            self.actor_byte(class, instance, "Physics")?,
            PHYS_SWIMMING | PHYS_FLYING
        ) && !self.actor_bool(class, instance, "bCanStrafe")?)
    }

    fn accelerate(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        direction: Vec3,
    ) -> std::result::Result<Vec3, String> {
        let acceleration = direction * self.actor_float(class, instance, "AccelRate")?;
        self.set_actor_value(
            class,
            instance,
            "Acceleration",
            Value::Vector(acceleration.to_array()),
        )?;
        Ok(acceleration)
    }

    fn facing(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> std::result::Result<Vec3, String> {
        let rotation = self.actor_rotator(class, instance, "Rotation")?;
        Ok(Vec3::from_array(crate::rotator_axes(rotation)[0]))
    }

    fn move_target(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> std::result::Result<Option<usize>, String> {
        Ok(self
            .actor_object(class, instance, "MoveTarget")?
            .and_then(|target| self.object_actors.get(&target).copied()))
    }

    fn pawn_move_target(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> std::result::Result<Option<usize>, String> {
        let Some(target) = self.move_target(class, instance)? else {
            return Ok(None);
        };
        Ok(self
            .actor_has_class(target, "Pawn")
            .map_err(|error| error.to_string())?
            .then_some(target))
    }

    /// `APawn::rotateToward(Focus)`: whether the pawn faces `Focus`.
    fn rotate_toward(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<bool, String> {
        let physics = self.actor_byte(class, instance, "Physics")?;
        if physics == PHYS_SPIDER {
            return Ok(true);
        }
        let location = Vec3::from_array(self.actor_vector(class, instance, "Location")?);
        let focus = Vec3::from_array(self.actor_vector(class, instance, "Focus")?);
        let mut desired = direction_rotator(focus - location);
        desired[1] &= 0xffff;
        if physics == PHYS_WALKING && self.pawn_move_target(class, instance)?.is_none() {
            desired[0] = 0;
        }
        self.set_actor_value(class, instance, "DesiredRotation", Value::Rotator(desired))?;
        let yaw = self.actor_rotator(class, instance, "Rotation")?[1] & 0xffff;
        let difference = (desired[1] - yaw).abs();
        Ok(difference < 100 || difference > 0xffff - 99)
    }

    /// `TurnTo` and `TurnToward`, when they start and on every later tick.
    pub(in crate::world) fn turn_toward_focus(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<bool, String> {
        if self.glides(class, instance)? {
            let facing = self.facing(class, instance)?;
            self.accelerate(class, instance, facing)?;
        }
        self.rotate_toward(class, instance)
    }

    /// A walking pawn stops turning when its move ends.
    fn keep_yaw(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<(), String> {
        if self.actor_byte(class, instance, "Physics")? != PHYS_WALKING {
            return Ok(());
        }
        let mut desired = self.actor_rotator(class, instance, "DesiredRotation")?;
        desired[1] = self.actor_rotator(class, instance, "Rotation")?[1];
        self.set_actor_value(class, instance, "DesiredRotation", Value::Rotator(desired))
    }

    /// `APawn::moveToward(Destination)`: steers the pawn and returns whether
    /// the move is over. The low-gravity steering of falling pawns and the
    /// `Touch` of an `Inventory` target are not modeled.
    fn move_toward(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<bool, String> {
        let physics = self.actor_byte(class, instance, "Physics")?;
        if physics == PHYS_FALLING {
            return Ok(false);
        }
        let velocity = Vec3::from_array(self.actor_vector(class, instance, "Velocity")?);
        let speed = velocity.length();
        let progress = MoveProgress {
            location: Vec3::from_array(self.actor_vector(class, instance, "Location")?),
            old_location: Vec3::from_array(self.actor_vector(class, instance, "OldLocation")?),
            destination: Vec3::from_array(self.actor_vector(class, instance, "Destination")?),
            speed,
            height: self.actor_float_any(class, instance, "CollisionHeight")?,
            walking: physics == PHYS_WALKING,
        };
        let glides = self.glides(class, instance)?;
        if progress.has_arrived() {
            if !glides {
                self.accelerate(class, instance, Vec3::ZERO)?;
            }
            self.keep_yaw(class, instance)?;
            return Ok(true);
        }

        let distance = progress.offset().length();
        let direction = if glides {
            self.facing(class, instance)?
        } else {
            progress.offset().normalize_or_zero()
        };
        let acceleration = self.accelerate(class, instance, direction)?;
        let mut timer = self.actor_float_any(class, instance, "MoveTimer")?;
        if progress.is_stuck() {
            timer = timer.min(0.25);
            self.set_actor_value(class, instance, "MoveTimer", Value::Float(timer))?;
        }
        if timer < 0.0 {
            self.keep_yaw(class, instance)?;
            return Ok(true);
        }
        if let Some(target) = self.pawn_move_target(class, instance)? {
            let reach = self.other_actor_float(target, "CollisionRadius")?
                + self.actor_float(class, instance, "CollisionRadius")?
                + 0.8 * self.actor_float(class, instance, "MeleeRange")?;
            if distance < reach {
                self.keep_yaw(class, instance)?;
                return Ok(true);
            }
            return Ok(false);
        }

        // Take the speed off the pawn's old heading.
        if !glides && speed > 100.0 {
            let heading = velocity / speed;
            let correction = (heading - direction) * ((1.0 - heading.dot(direction)) * speed * 0.2);
            self.set_actor_value(
                class,
                instance,
                "Acceleration",
                Value::Vector((acceleration - correction).to_array()),
            )?;
        }
        let tick = self.actor_float_any(class, instance, "AvgPhysicsTime")?;
        if distance < 1.4 * tick * speed {
            let mut desired_speed = self.actor_float(class, instance, "DesiredSpeed")?;
            if !self.actor_bool(class, instance, "bReducedSpeed")? {
                desired_speed *= 0.5;
                self.set_actor_value(class, instance, "bReducedSpeed", Value::Bool(true))?;
            }
            if speed > 0.0 {
                desired_speed = desired_speed.min(200.0 / speed);
            }
            self.set_actor_value(class, instance, "DesiredSpeed", Value::Float(desired_speed))?;
            if glides {
                self.keep_yaw(class, instance)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `execPollMoveTo`.
    pub(super) fn poll_move_to(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<bool, String> {
        self.rotate_toward(class, instance)?;
        self.move_toward(class, instance)
    }

    /// `execPollMoveToward`.
    pub(super) fn poll_move_toward(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<bool, String> {
        let Some(target) = self.move_target(class, instance)? else {
            return Ok(true);
        };
        let pawn = self.pawn_move_target(class, instance)?.is_some();
        let mut destination = self.other_actor_vector(target, "Location")?;
        if pawn && self.actor_byte(class, instance, "Physics")? == PHYS_FLYING {
            destination[2] += 0.7 * self.other_actor_float(target, "CollisionHeight")?;
        }
        for property in ["Destination", "Focus"] {
            self.set_actor_value(class, instance, property, Value::Vector(destination))?;
        }
        self.rotate_toward(class, instance)?;
        let finished = self.move_toward(class, instance)?;
        if pawn && !self.actor_bool(class, instance, "bCanSwim")? {
            let location = Vec3::from_array(self.other_actor_vector(target, "Location")?);
            let mine = usize::MAX;
            if self
                .zone_physics(location, mine, instance)?
                .is_some_and(|zone| zone.water)
            {
                self.set_actor_value(class, instance, "MoveTimer", Value::Float(-1.0))?;
            }
        }
        Ok(finished)
    }

    /// The end of `APawn::performPhysics`: every physics tick counts
    /// `MoveTimer` down and averages the tick length.
    pub(super) fn count_pawn_tick(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        elapsed: f32,
    ) -> std::result::Result<(), String> {
        let timer = self.actor_float_any(class, instance, "MoveTimer")? - elapsed;
        self.set_actor_value(class, instance, "MoveTimer", Value::Float(timer))?;
        let average = self.actor_float_any(class, instance, "AvgPhysicsTime")?;
        self.set_actor_value(
            class,
            instance,
            "AvgPhysicsTime",
            Value::Float(0.8 * average + 0.2 * elapsed),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(from: f32, to: f32) -> MoveProgress {
        MoveProgress {
            location: Vec3::X * to,
            old_location: Vec3::X * from,
            destination: Vec3::new(100.0, 0.0, 30.0),
            speed: 300.0,
            height: 20.0,
            walking: true,
        }
    }

    #[test]
    fn a_move_ends_when_the_pawn_passes_its_destination() {
        // HP1 stops 16 units short; HP2 goes on to the point itself.
        assert!(!walk(85.0, 95.0).has_arrived());
        assert!(walk(95.0, 105.0).has_arrived());
        // Walking away from it is not an arrival.
        assert!(!walk(105.0, 115.0).has_arrived());
    }

    #[test]
    fn a_stuck_pawn_arrives_only_within_four_units() {
        assert!(walk(97.0, 97.0).has_arrived());
        assert!(!walk(95.0, 95.0).has_arrived());
        assert!(walk(95.0, 95.0).is_stuck());
    }

    #[test]
    fn a_flying_pawn_must_also_be_near_the_destinations_height() {
        let mut fly = walk(95.0, 105.0);
        fly.walking = false;
        fly.old_location.z = 90.0;
        fly.location.z = 30.0;
        assert!(fly.has_arrived());
        fly.location.z = 80.0;
        assert!(!fly.has_arrived());
    }
}
