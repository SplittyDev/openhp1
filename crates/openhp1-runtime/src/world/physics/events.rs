use super::*;
use crate::world::{execution::is_empty_function, state::event_disabled};

impl ScriptRuntime {
    /// Whether `Region.ZoneNumber` is zero at `location`, which is how the
    /// native physics modes recognize an actor outside the world. Each mode
    /// reacts differently: see `tick_walking`, `tick_falling`, `tick_flying`,
    /// and `tick_projectile`.
    pub(in crate::world) fn outside_world(&self, location: Vec3) -> bool {
        self.collision
            .as_ref()
            .is_some_and(|collision| collision.zone_at(location).unwrap_or(0) == 0)
    }

    pub(in crate::world) fn phys_landed(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        normal: Vec3,
        hit_actor: Option<usize>,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        if let Err(message) = self.call_actor_event(
            actor,
            class,
            instance,
            "Landed",
            vec![Value::Vector(normal.to_array())],
            actions,
        ) {
            actions.push(ActorAction::DeferredCall {
                actor,
                message: format!("Landed: {message}"),
            });
        }
        if self.actor_byte(class, instance, "Physics")? != PHYS_FALLING {
            return Ok(());
        }
        let pawn = self
            .class_has_name(class, "Pawn")
            .map_err(|error| error.to_string())?;
        // `processLanded` passes `Hit.Actor` as the new floor; a BSP hit is
        // the level.
        let floor = match hit_actor {
            Some(actor) => self.actor_objects.get(&actor).cloned(),
            None => self.actor_object(class, instance, "Level")?,
        };
        self.set_actor_physics(
            actor,
            class,
            instance,
            if pawn { PHYS_WALKING } else { PHYS_NONE },
            floor,
            actions,
        )?;
        if !pawn {
            self.set_actor_value(class, instance, "Velocity", Value::Vector([0.0; 3]))?;
        }
        Ok(())
    }

    /// Whether `actor`'s class or state handles the probe event `event`
    /// (`UObject::IsProbing`).
    pub(super) fn is_probing(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        event: &str,
    ) -> std::result::Result<bool, String> {
        let state = self.actor_states.get(&actor).and_then(Option::as_deref);
        if event_disabled(&self.disabled_events, actor, state, event) {
            return Ok(false);
        }
        let mut probing = || -> DispatchResult<bool> {
            if self.state_ignores_event(actor, class, event)? {
                return Ok(false);
            }
            let class = ResolvedObject {
                package: Arc::clone(&class.package),
                export_index: class.export_index,
            };
            let Some(function) = self.find_actor_function(actor, class, event, 0)? else {
                return Ok(false);
            };
            Ok(!is_empty_function(&*self.script(&function)?))
        };
        probing().map_err(|error| error.to_string())
    }

    /// `AActor::processHitWall` (HP1 `Engine.dll` `0x103ecf20`, HP2
    /// `0x103f9d30`). Walls that are pawns are never reported, and a pawn
    /// hears of a wall only while it accelerates and only when it runs into
    /// it more squarely than `MinHitWall`. A pawn without a handler gets
    /// `bFromWall`, and in HP1 its latent move ends.
    pub(in crate::world) fn process_hit_wall(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        mut normal: Vec3,
        hit_actor: Option<usize>,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        if let Some(other) = hit_actor
            && self
                .actor_has_class(other, "Pawn")
                .map_err(|error| error.to_string())?
        {
            return Ok(());
        }
        if self
            .class_has_name(class, "Pawn")
            .map_err(|error| error.to_string())?
        {
            if self.actor_vector(class, instance, "Acceleration")? == [0.0; 3] {
                return Ok(());
            }
            let destination =
                Vec3::from_array(self.actor_vector(class, instance, "Destination")?);
            let location = Vec3::from_array(self.actor_vector(class, instance, "Location")?);
            let direction = (destination - location).normalize_or_zero();
            let physics = self.actor_byte(class, instance, "Physics")?;
            // The event itself also gets the flattened normal.
            if physics == PHYS_WALKING {
                normal.z = 0.0;
            }
            if direction.dot(normal) > self.actor_float_any(class, instance, "MinHitWall")? {
                return Ok(());
            }
            if physics != PHYS_FALLING && !self.is_probing(actor, class, "HitWall")? {
                if !self.packages.settings().profile().revised_pawn_moves() {
                    self.set_actor_value(class, instance, "MoveTimer", Value::Float(-1.0))?;
                }
                return self.set_actor_value(class, instance, "bFromWall", Value::Bool(true));
            }
        }
        self.call_hit_wall(actor, class, instance, normal, hit_actor, actions)
    }

    pub(super) fn call_hit_wall(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        normal: Vec3,
        hit_actor: Option<usize>,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        let object = match hit_actor {
            Some(actor) => self.actor_objects.get(&actor).cloned(),
            None => self.actor_object(class, instance, "Level")?,
        };
        let handle = match object {
            Some(object) => self
                .object_handle(object)
                .map_err(|error| error.to_string())?,
            None => 0,
        };
        self.call_actor_event(
            actor,
            class,
            instance,
            "HitWall",
            vec![Value::Vector(normal.to_array()), Value::Object(handle)],
            actions,
        )
    }

    pub(in crate::world) fn call_actor_event(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        event: &str,
        arguments: Vec<Value>,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        if self.instances.contains_key(&actor) {
            return Err(DispatchError::ActiveActorContext { actor }.to_string());
        }
        let active = std::mem::take(instance);
        self.instances.insert(actor, active);
        let result = self.dispatch_event_with_arguments(
            actor,
            Path::new(class.package.summary().source.as_ref()),
            class.export_index,
            event,
            &arguments,
        );
        *instance = self
            .instances
            .remove(&actor)
            .ok_or_else(|| DispatchError::ActiveActorContext { actor }.to_string())?;
        match result {
            Ok(event_actions) => actions.extend(event_actions),
            Err(error) => actions.push(ActorAction::DeferredCall {
                actor,
                message: format!("{event}: {error}"),
            }),
        }
        Ok(())
    }

    pub(in crate::world) fn zone_physics(
        &mut self,
        location: Vec3,
        current_actor: usize,
        current_instance: &InstanceState,
    ) -> std::result::Result<Option<ZonePhysics>, String> {
        let collision = self
            .collision
            .as_ref()
            .ok_or_else(|| "physics requires a configured BSP collision model".to_owned())?;
        let Some(zone_actor) = zone_actor_at(
            collision,
            location,
            self.level_package.as_ref(),
            &self.object_actors,
            self.level_info,
        ) else {
            return Ok(None);
        };
        let class = self
            .actor_classes
            .get(&zone_actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor: zone_actor })
            .map_err(|error| error.to_string())?;
        let class = self
            .resolved_object(&class)
            .map_err(|error| error.to_string())?;
        if zone_actor == current_actor {
            return self.read_zone_physics(&class, current_instance);
        }
        // Borrow the zone's instance rather than copying it: the readers
        // below look up fields and defaults, never `self.instances`.
        let instance = self
            .instances
            .remove(&zone_actor)
            .ok_or_else(|| format!("zone actor {zone_actor} instance is active"))?;
        let physics = self.read_zone_physics(&class, &instance);
        self.instances.insert(zone_actor, instance);
        physics
    }

    fn read_zone_physics(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
    ) -> std::result::Result<Option<ZonePhysics>, String> {
        // `bKillZone` is not read: neither game's `Engine.dll` nor any shipped
        // script tests it, and every shipped kill zone is also a pain zone.
        Ok(Some(ZonePhysics {
            gravity: Vec3::from_array(self.actor_vector(class, instance, "ZoneGravity")?),
            velocity: Vec3::from_array(self.actor_vector(class, instance, "ZoneVelocity")?),
            ground_friction: self.actor_float(class, instance, "ZoneGroundFriction")?,
            fluid_friction: self.actor_float(class, instance, "ZoneFluidFriction")?,
            terminal_velocity: self.actor_float(class, instance, "ZoneTerminalVelocity")?,
            water: self.actor_bool(class, instance, "bWaterZone")?,
            pain: self
                .optional_actor_bool(class, instance, "bPainZone")?
                .unwrap_or(false),
            damage_type: self.optional_actor_name(class, instance, "DamageType")?,
        }))
    }

    pub(super) fn actor_has_class(&mut self, actor: usize, name: &str) -> DispatchResult<bool> {
        let Some(class) = self.actor_classes.get(&actor).cloned() else {
            return Ok(false);
        };
        let class = self.resolved_object(&class)?;
        self.class_has_name(&class, name)
    }

    pub(super) fn other_actor_property(
        &mut self,
        actor: usize,
        name: &'static str,
    ) -> std::result::Result<StoredValue, String> {
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })
            .map_err(|error| error.to_string())?;
        let class = self
            .resolved_object(&class)
            .map_err(|error| error.to_string())?;
        let instance = self
            .instances
            .get(&actor)
            .cloned()
            .ok_or_else(|| format!("actor {actor} instance is active"))?;
        self.required_actor_property(&class, &instance, name)
    }

    pub(super) fn other_actor_bool(
        &mut self,
        actor: usize,
        name: &'static str,
    ) -> std::result::Result<bool, String> {
        match self.other_actor_property(actor, name)? {
            StoredValue::Value(Value::Bool(value)) => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(super) fn other_actor_float(
        &mut self,
        actor: usize,
        name: &'static str,
    ) -> std::result::Result<f32, String> {
        match self.other_actor_property(actor, name)? {
            StoredValue::Value(Value::Float(value)) if value.is_finite() && value >= 0.0 => {
                Ok(value)
            }
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn actor_float_any(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<f32, String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Value(Value::Float(value)) if value.is_finite() => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn other_actor_object(
        &mut self,
        actor: usize,
        name: &'static str,
    ) -> std::result::Result<Option<ObjectId>, String> {
        match self.other_actor_property(actor, name)? {
            StoredValue::Object(value) => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn other_actor_vector(
        &mut self,
        actor: usize,
        name: &'static str,
    ) -> std::result::Result<[f32; 3], String> {
        match self.other_actor_property(actor, name)? {
            StoredValue::Value(Value::Vector(value))
                if value.iter().all(|component| component.is_finite()) =>
            {
                Ok(value)
            }
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn other_actor_rotator(
        &mut self,
        actor: usize,
        name: &'static str,
    ) -> std::result::Result<[i32; 3], String> {
        match self.other_actor_property(actor, name)? {
            StoredValue::Value(Value::Rotator(value)) => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn set_actor_value(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        name: &str,
        value: Value,
    ) -> std::result::Result<(), String> {
        let field = self
            .find_property(class, name, 0)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("actor property {name} is missing"))?;
        instance.insert(field, StoredValue::Value(value));
        Ok(())
    }

    pub(in crate::world) fn set_actor_stored(
        &mut self,
        class: &ResolvedObject,
        instance: &mut InstanceState,
        name: &str,
        value: StoredValue,
    ) -> std::result::Result<(), String> {
        let field = self
            .find_property(class, name, 0)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("actor property {name} is missing"))?;
        instance.insert(field, value);
        Ok(())
    }

    pub(super) fn actor_array_vector(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
        index: usize,
    ) -> std::result::Result<[f32; 3], String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Array(values) => match values.get(index) {
                Some(StoredValue::Value(Value::Vector(value)))
                    if value.iter().all(|component| component.is_finite()) =>
                {
                    Ok(*value)
                }
                Some(value) => Err(format!("actor property {name}[{index}] is {value:?}")),
                None => Err(format!(
                    "actor property {name} has {} elements, requested {index}",
                    values.len()
                )),
            },
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(super) fn actor_array_rotator(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
        index: usize,
    ) -> std::result::Result<[i32; 3], String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Array(values) => match values.get(index) {
                Some(StoredValue::Value(Value::Rotator(value))) => Ok(*value),
                Some(value) => Err(format!("actor property {name}[{index}] is {value:?}")),
                None => Err(format!(
                    "actor property {name} has {} elements, requested {index}",
                    values.len()
                )),
            },
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(super) fn optional_actor_float(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &str,
    ) -> std::result::Result<Option<f32>, String> {
        match self
            .instance_property(class, instance, name)
            .map_err(|error| error.to_string())?
        {
            Some(StoredValue::Value(Value::Float(value))) if value.is_finite() && value >= 0.0 => {
                Ok(Some(value))
            }
            Some(value) => Err(format!("actor property {name} is {value:?}")),
            None => Ok(None),
        }
    }

    pub(in crate::world) fn optional_actor_bool(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &str,
    ) -> std::result::Result<Option<bool>, String> {
        match self
            .instance_property(class, instance, name)
            .map_err(|error| error.to_string())?
        {
            Some(StoredValue::Value(Value::Bool(value))) => Ok(Some(value)),
            Some(value) => Err(format!("actor property {name} is {value:?}")),
            None => Ok(None),
        }
    }

    pub(in crate::world) fn optional_actor_name(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &str,
    ) -> std::result::Result<Option<String>, String> {
        match self
            .instance_property(class, instance, name)
            .map_err(|error| error.to_string())?
        {
            Some(StoredValue::Name(value)) => Ok(Some(value)),
            Some(StoredValue::Value(Value::NameText(value))) => Ok(Some(value)),
            Some(StoredValue::Value(Value::Name(index))) => usize::try_from(index)
                .ok()
                .filter(|&index| index < class.package.summary().names.len())
                .map(|index| Some(class.package.summary().name(index).to_owned()))
                .ok_or_else(|| format!("actor property {name} has invalid name index {index}")),
            Some(StoredValue::Value(Value::None)) => Ok(Some("None".to_owned())),
            Some(value) => Err(format!("actor property {name} is {value:?}")),
            None => Ok(None),
        }
    }

    /// Runs `run` with `actor`'s checked-out instance back in the world, so
    /// that script on other actors can read and call the actor meanwhile.
    pub(in crate::world) fn with_stored_instance<T>(
        &mut self,
        actor: usize,
        instance: &mut InstanceState,
        run: impl FnOnce(&mut Self) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        if self.instances.contains_key(&actor) {
            return Err(DispatchError::ActiveActorContext { actor }.to_string());
        }
        self.instances.insert(actor, std::mem::take(instance));
        let result = run(self);
        *instance = self
            .instances
            .remove(&actor)
            .ok_or_else(|| DispatchError::ActiveActorContext { actor }.to_string())?;
        result
    }

    pub(in crate::world) fn call_other_actor_event(
        &mut self,
        actor: usize,
        event: &str,
        arguments: Vec<Value>,
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<(), String> {
        let class = self
            .actor_classes
            .get(&actor)
            .cloned()
            .ok_or(DispatchError::UnregisteredActor { actor })
            .map_err(|error| error.to_string())?;
        match self.dispatch_event_with_arguments(
            actor,
            Path::new(class.package.as_ref()),
            class.export_index,
            event,
            &arguments,
        ) {
            Ok(event_actions) => actions.extend(event_actions),
            Err(error) => actions.push(ActorAction::DeferredCall {
                actor,
                message: format!("{event}: {error}"),
            }),
        }
        Ok(())
    }
}
