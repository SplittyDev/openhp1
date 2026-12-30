use glam::{Mat3, Vec3};
use openhp1_map::PolyFlags;

use super::movement::MovementHit;
use super::*;

mod dynamics;
mod events;
mod kinematics;
mod latent;
mod walking;

use kinematics::*;

const PHYSICS_STEP: f32 = 0.02;
pub(super) const PHYS_NONE: u8 = 0;
pub(super) const PHYS_WALKING: u8 = 1;
pub(super) const PHYS_FALLING: u8 = 2;
pub(super) const PHYS_SWIMMING: u8 = 3;
pub(super) const PHYS_FLYING: u8 = 4;
pub(super) const PHYS_ROTATING: u8 = 5;
const PHYS_PROJECTILE: u8 = 6;
const PHYS_ROLLING: u8 = 7;
const PHYS_INTERPOLATING: u8 = 8;
const PHYS_MOVING_BRUSH: u8 = 9;
const PHYS_SPIDER: u8 = 10;
const PHYS_TRAILER: u8 = 11;
const DT_SPRITE: u8 = 1;
const TRAILER_NUDGE: f32 = 0.01;
const STEP_DOWN_FACTOR: f32 = 1.3;
/// Both games' `physWalking` and `physFalling` compare floors with 0.7
/// (HP2 `0x1047ee4c`).
const WALKABLE_FLOOR_Z: f32 = 0.7;
const MIN_FLOOR_DIST: f32 = 1.9;
const AVG_FLOOR_DIST: f32 = 2.1;
const MAX_FLOOR_DIST: f32 = 2.4;

fn direction_pitch(direction: Vec3) -> i32 {
    (direction.z.atan2(direction.x.hypot(direction.y)) * (65_536.0 / std::f32::consts::TAU)) as i32
}

pub(super) fn two_wall_adjust(
    delta: Vec3,
    hit_normal: Vec3,
    old_hit_normal: Vec3,
    desired_direction: Vec3,
    hit_fraction: f32,
) -> Vec3 {
    if old_hit_normal.dot(hit_normal) <= 0.0 {
        let direction = hit_normal.cross(old_hit_normal).normalize_or_zero();
        let adjusted = direction * delta.dot(direction) * (1.0 - hit_fraction);
        if desired_direction.dot(adjusted) < 0.0 {
            -adjusted
        } else {
            adjusted
        }
    } else {
        let adjusted = (delta - hit_normal * delta.dot(hit_normal)) * (1.0 - hit_fraction);
        if adjusted.dot(desired_direction) > 0.0 {
            adjusted
        } else {
            Vec3::ZERO
        }
    }
}

pub(super) struct ZonePhysics {
    pub(super) gravity: Vec3,
    velocity: Vec3,
    ground_friction: f32,
    fluid_friction: f32,
    terminal_velocity: f32,
    pub(in crate::world) water: bool,
    pub(in crate::world) pain: bool,
    pub(in crate::world) damage_type: Option<String>,
}

impl ScriptRuntime {
    pub(super) fn tick_turn_to(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<bool, String> {
        if self.packages.settings().profile().revised_pawn_moves() {
            return self.turn_toward_focus(class, instance);
        }
        let physics = self.actor_byte(class, instance, "Physics")?;
        let location = Vec3::from_array(self.actor_vector(class, instance, "Location")?);
        let focus = Vec3::from_array(self.actor_vector(class, instance, "Focus")?);
        let direction = focus - location;
        let yaw = (direction.y.atan2(direction.x) * (65_536.0 / std::f32::consts::TAU)) as i32;
        let pitch = if physics == PHYS_WALKING {
            0
        } else {
            direction_pitch(direction)
        };
        self.set_actor_value(
            class,
            instance,
            "DesiredRotation",
            Value::Rotator([pitch, yaw, 0]),
        )?;
        let rotation = self.actor_rotator(class, instance, "Rotation")?;
        let difference = yaw.wrapping_sub(rotation[1]) & 0xffff;
        Ok(!(2_000..=0x1_0000 - 2_000).contains(&difference))
    }

    pub(super) fn tick_turn_toward(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
    ) -> std::result::Result<bool, String> {
        let Some(target) = self.actor_object(class, instance, "FaceTarget")? else {
            return Ok(true);
        };
        let Some(target) = self.object_actors.get(&target).copied() else {
            return Ok(true);
        };
        let focus = self.other_actor_vector(target, "Location")?;
        self.set_actor_value(class, instance, "Focus", Value::Vector(focus))?;
        self.tick_turn_to(class, instance)
    }

    pub(super) fn tick_move_to(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        elapsed: f32,
    ) -> std::result::Result<bool, String> {
        if self.packages.settings().profile().revised_pawn_moves() {
            return self.poll_move_to(class, instance);
        }
        let timer = self.actor_float_any(class, instance, "MoveTimer")? - elapsed;
        self.set_actor_value(class, instance, "MoveTimer", Value::Float(timer))?;
        let physics = self.actor_byte(class, instance, "Physics")?;
        let location = Vec3::from_array(self.actor_vector(class, instance, "Location")?);
        let destination = Vec3::from_array(self.actor_vector(class, instance, "Destination")?);
        let velocity = Vec3::from_array(self.actor_vector(class, instance, "Velocity")?);
        let delta = destination - location;
        let yaw = (delta.y.atan2(delta.x) * (65_536.0 / std::f32::consts::TAU)) as i32;
        let pitch = if physics == PHYS_WALKING {
            0
        } else {
            direction_pitch(delta)
        };
        self.set_actor_value(
            class,
            instance,
            "DesiredRotation",
            Value::Rotator([pitch, yaw, 0]),
        )?;
        let Some(direction) = move_to_direction(physics, delta, velocity, timer) else {
            return Ok(true);
        };
        let acceleration_direction = if matches!(physics, PHYS_SWIMMING | PHYS_FLYING)
            && !self.actor_bool(class, instance, "bCanStrafe")?
        {
            Vec3::from_array(
                crate::rotator_axes(self.actor_rotator(class, instance, "Rotation")?)[0],
            )
        } else {
            direction
        };
        let acceleration =
            acceleration_direction * self.actor_float(class, instance, "AccelRate")?;
        self.set_actor_value(
            class,
            instance,
            "Acceleration",
            Value::Vector(acceleration.to_array()),
        )?;
        Ok(false)
    }

    pub(super) fn tick_move_toward(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        elapsed: f32,
    ) -> std::result::Result<bool, String> {
        if self.packages.settings().profile().revised_pawn_moves() {
            return self.poll_move_toward(class, instance);
        }
        let Some(target) = self.actor_object(class, instance, "MoveTarget")? else {
            return Ok(true);
        };
        let Some(target) = self.object_actors.get(&target).copied() else {
            return Ok(true);
        };
        let destination = self.other_actor_vector(target, "Location")?;
        self.set_actor_value(class, instance, "Destination", Value::Vector(destination))?;
        self.set_actor_value(class, instance, "Focus", Value::Vector(destination))?;
        self.tick_move_to(class, instance, elapsed)
    }

    pub(super) fn tick_physics(
        &mut self,
        delta_time: f32,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        let mut actors = self.actor_classes.keys().copied().collect::<Vec<_>>();
        actors.sort_unstable();
        for actor in actors {
            self.tick_actor_physics_by_id(actor, delta_time, actions)?;
        }
        Ok(())
    }

    pub(super) fn tick_actor_physics_by_id(
        &mut self,
        actor: usize,
        delta_time: f32,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        if self.destroyed.contains(&actor) || self.physics_ticked.contains(&actor) {
            return Ok(());
        }
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&actor)
            .ok_or(DispatchError::ActiveActorContext { actor })?;
        let mode = self
            .actor_byte(&class, &instance, "Physics")
            .map_err(|message| DispatchError::UnresolvedObject { message })?;
        let result = self.tick_actor_physics(actor, &class, &mut instance, delta_time, actions);
        self.instances.insert(actor, instance);
        self.physics_ticked.insert(actor);
        match result {
            Ok(()) => {
                self.failed_physics.remove(&actor);
            }
            Err(message) if self.failed_physics.insert(actor, mode) != Some(mode) => {
                actions.push(ActorAction::DeferredCall {
                    actor,
                    message: format!("Physics: {message}"),
                });
            }
            Err(_) => {}
        }
        Ok(())
    }

    pub(super) fn tick_actor_physics(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        delta_time: f32,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        // `AInterpolationManager::performPhysics` is a native virtual override,
        // so script subclasses such as HP2's `SplineManager` inherit it.
        let interpolation_manager = self
            .class_has_name(class, "InterpolationManager")
            .map_err(|error| error.to_string())?;
        if !interpolation_manager && self.actor_byte(class, instance, "Physics")? == PHYS_NONE {
            return Ok(());
        }
        let pawn = self
            .class_has_name(class, "Pawn")
            .map_err(|error| error.to_string())?;
        let maximum_step = if pawn { delta_time } else { PHYSICS_STEP };
        let mut time_left = delta_time;
        while time_left > 0.0 && !self.destroyed.contains(&actor) {
            let elapsed = time_left.min(maximum_step);
            time_left -= maximum_step;
            if interpolation_manager {
                self.tick_interpolation_manager(actor, class, instance, elapsed, actions)?;
                continue;
            }
            let mode = self.actor_byte(class, instance, "Physics")?;
            if mode == PHYS_NONE {
                continue;
            }
            let old_velocity = if pawn {
                Vec3::from_array(self.actor_vector(class, instance, "Velocity")?)
            } else {
                Vec3::ZERO
            };
            match mode {
                PHYS_WALKING => {
                    self.tick_walking(actor, class, instance, elapsed, actions)?;
                }
                PHYS_FALLING => {
                    self.tick_falling(actor, class, instance, elapsed, actions)?;
                }
                PHYS_SWIMMING => {
                    self.tick_flying(actor, class, instance, elapsed, actions, true)?;
                }
                PHYS_FLYING => {
                    self.tick_flying(actor, class, instance, elapsed, actions, false)?;
                }
                PHYS_ROTATING => {}
                PHYS_PROJECTILE => {
                    self.tick_projectile(actor, class, instance, elapsed, actions)?;
                }
                PHYS_ROLLING => {
                    self.tick_rolling(actor, class, instance, elapsed, actions)?;
                }
                // `APawn::performPhysics` has no interpolating case in either
                // engine (HP1 `Engine.dll` switch; HP2 jump table `0x103f2da0`
                // sends mode 8 past every movement routine). An interpolation
                // manager moves the pawn and sets its `Velocity` instead.
                PHYS_INTERPOLATING if pawn => {}
                PHYS_INTERPOLATING => {
                    self.tick_interpolating(actor, class, instance, elapsed, actions)?;
                }
                PHYS_MOVING_BRUSH => {
                    self.tick_moving_brush(actor, class, instance, elapsed, actions)?;
                }
                PHYS_TRAILER => {
                    self.tick_trailer(actor, class, instance, actions)?;
                }
                _ => return Err(format!("physics mode {mode} is not implemented")),
            }
            if pawn {
                self.update_saved_pre_pivot_z(actor, class, instance, actions)?;
            }
            self.tick_rotating(actor, class, instance, elapsed, old_velocity, actions)?;
            if pawn && self.packages.settings().profile().revised_pawn_moves() {
                self.count_pawn_tick(class, instance, elapsed)?;
            }
        }
        Ok(())
    }

    /// HP2's `APawn::performPhysics` ends every movement mode with
    /// `Engine.dll` `0x103f29a0`, which keeps `SavedPrePivotZ` ("helps to step
    /// up / down stairs"). Off `PHYS_Walking` it is zero. Otherwise it moves
    /// toward zero by the horizontal distance since `OldLocation` scaled by
    /// `StepHeight / StepWidth` (at most `StepHeight`), then a move of
    /// `StepHeight` within one unit down or up resets it to `StepHeight` or
    /// `-StepHeight` less that decay. `BaseCamTarget.UpdateOrientation` adds
    /// it to the followed pawn's height, so the camera glides over steps
    /// instead of jumping with each one, and `USkeletalMesh::GetMeshCoords`
    /// (`0x10429a00`) adds it to the mesh pivot's Z, so the pawn's skeletal
    /// mesh eases over the step with the camera. HP1's `Actor` has no such
    /// property.
    pub(in crate::world) fn update_saved_pre_pivot_z(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        if self
            .instance_property(class, instance, "SavedPrePivotZ")
            .map_err(|error| error.to_string())?
            .is_none()
        {
            return Ok(());
        }
        let previous = self.actor_signed_float(class, instance, "SavedPrePivotZ")?;
        let saved = if self.actor_byte(class, instance, "Physics")? == PHYS_WALKING {
            let location = Vec3::from_array(self.actor_vector(class, instance, "Location")?);
            let old_location =
                Vec3::from_array(self.actor_vector(class, instance, "OldLocation")?);
            let step_height = self.actor_signed_float(class, instance, "StepHeight")?;
            let step_width = self.actor_signed_float(class, instance, "StepWidth")?;
            let moved = (location - old_location).truncate().length();
            let decay = (moved * step_height / step_width).min(step_height);
            let mut saved = previous;
            if saved < 0.0 {
                saved = (saved + decay).min(0.0);
            } else if saved > 0.0 {
                saved = (saved - decay).max(0.0);
            }
            let step = |rise: f32| rise > step_height - 1.0 && rise < step_height + 1.0;
            if step(old_location.z - location.z) {
                saved = step_height - decay;
            }
            if step(location.z - old_location.z) {
                saved = decay - step_height;
            }
            saved
        } else {
            0.0
        };
        if saved != previous {
            actions.push(ActorAction::SetSavedPrePivotZ { actor, z: saved });
        }
        self.set_actor_value(class, instance, "SavedPrePivotZ", Value::Float(saved))
    }

    /// `AActor::setPhysics(NewPhysics, NewFloor)` (HP1 `Engine.dll`
    /// `0x103e5140`, HP2 `0x103f25c0`; identical apart from field offsets).
    /// Setting the current mode does nothing. Otherwise, after writing
    /// `Physics`, the supported modes (none, walking, rotating, rolling and
    /// spider) take `NewFloor` as their base when it differs, or run
    /// `FindBase` without one; every other mode drops a set base with
    /// `SetBase(None, 1)`. Entering `PHYS_None` or `PHYS_Rotating` then zeroes
    /// `Velocity` and `Acceleration`. Script's `execSetPhysics` passes no
    /// floor, so a pawn that jumps (`SetPhysics(PHYS_Falling)`) stops riding
    /// its platform.
    pub(in crate::world) fn set_actor_physics(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        physics: u8,
        floor: Option<ObjectId>,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        if self.actor_byte(class, instance, "Physics")? == physics {
            return Ok(());
        }
        self.set_actor_value(class, instance, "Physics", Value::Byte(physics))?;
        actions.push(ActorAction::SetPhysics { actor, physics });
        if matches!(
            physics,
            PHYS_NONE | PHYS_WALKING | PHYS_ROTATING | PHYS_ROLLING | PHYS_SPIDER
        ) {
            match floor {
                Some(floor) => {
                    if self.actor_object(class, instance, "Base")?.as_ref() != Some(&floor) {
                        self.set_actor_base(actor, class, instance, Some(floor), actions, true)?;
                    }
                }
                None => self.find_actor_base(actor, class, instance, actions)?,
            }
        } else if self.actor_object(class, instance, "Base")?.is_some() {
            self.set_actor_base(actor, class, instance, None, actions, true)?;
        }
        if matches!(
            self.actor_byte(class, instance, "Physics")?,
            PHYS_NONE | PHYS_ROTATING
        ) {
            for property in ["Velocity", "Acceleration"] {
                self.set_actor_value(class, instance, property, Value::Vector([0.0; 3]))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_wall_adjustment_matches_original_corner_branches() {
        let old_normal = Vec3::new(1.0, -3.0, 1.0).normalize();
        let hit_normal = Vec3::new(-3.0, 0.0, 1.0).normalize();
        let desired = Vec3::NEG_Z;
        let delta = desired - old_normal * desired.dot(old_normal);

        let adjusted = two_wall_adjust(delta, hit_normal, old_normal, desired, 0.0);

        assert!(adjusted.z < 0.0);
        assert!(adjusted.dot(old_normal).abs() < 1.0e-6);
        assert!(adjusted.dot(hit_normal).abs() < 1.0e-6);

        let hit_normal = Vec3::new(1.0, 1.0, 0.0).normalize();
        let adjusted = two_wall_adjust(Vec3::Y, hit_normal, Vec3::Y, Vec3::Y, 0.0);
        assert!(adjusted.abs_diff_eq(Vec3::new(-0.5, 0.5, 0.0), 1.0e-6));
        assert_eq!(
            two_wall_adjust(Vec3::Y, hit_normal, Vec3::Y, Vec3::X, 0.0),
            Vec3::ZERO
        );
    }

    #[test]
    fn upward_targets_use_positive_ue1_pitch() {
        assert_eq!(direction_pitch(Vec3::Z), 16_384);
    }
}
