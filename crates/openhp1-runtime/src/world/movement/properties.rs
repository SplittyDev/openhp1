use super::*;

impl ScriptRuntime {
    pub(super) fn collision_fields(
        &mut self,
        class: &ResolvedObject,
    ) -> std::result::Result<CollisionFields, String> {
        let class_id = object_id(&class.package, class.export_index);
        if let Some(fields) = self.collision_fields.get(&class_id) {
            return Ok(fields.clone());
        }
        let kind = self.blocking_class(class)?;
        let mut field = |name| {
            self.find_property(class, name, 0)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| format!("actor property {name} is missing"))
        };
        let fields = CollisionFields {
            location: field("Location")?,
            height: field("CollisionHeight")?,
            radius: field("CollisionRadius")?,
            width: field("CollisionWidth")?,
            rotation: field("Rotation")?,
            collide_type: field("CollideType")?,
            b_static: field("bStatic")?,
            collide_actors: field("bCollideActors")?,
            block_actors: field("bBlockActors")?,
            block_players: field("bBlockPlayers")?,
            collide_world: field("bCollideWorld")?,
            brush: field("Brush")?,
            pre_pivot: field("PrePivot")?,
            main_scale: self
                .find_property(class, "MainScale", 0)
                .map_err(|error| error.to_string())?,
            brush_class: kind == Some(BlockingClass::Brush),
            projectile: kind == Some(BlockingClass::Projectile),
            player_pawn: kind == Some(BlockingClass::PlayerPawn),
        };
        self.collision_fields.insert(class_id, fields.clone());
        Ok(fields)
    }

    /// Which of the classes `AActor::IsBlockedBy` tests with `IsA` the class
    /// descends from. `Brush`, `Projectile` and `PlayerPawn` are disjoint
    /// subtrees of `Actor`, so the nearest match settles all three.
    fn blocking_class(
        &mut self,
        class: &ResolvedObject,
    ) -> std::result::Result<Option<BlockingClass>, String> {
        let mut class = ResolvedObject {
            package: Arc::clone(&class.package),
            export_index: class.export_index,
        };
        for _ in 0..MAX_CALL_DEPTH {
            let summary = class.package.summary();
            let name = summary.name(summary.exports[class.export_index].object_name);
            for (class_name, kind) in [
                ("Brush", BlockingClass::Brush),
                ("Projectile", BlockingClass::Projectile),
                ("PlayerPawn", BlockingClass::PlayerPawn),
            ] {
                if name.eq_ignore_ascii_case(class_name) {
                    return Ok(Some(kind));
                }
            }
            let Some(base) = self.base_class(&class).map_err(|error| error.to_string())? else {
                return Ok(None);
            };
            class = base;
        }
        Err(DispatchError::CallDepth.to_string())
    }

    pub(super) fn collision_actor_from_fields(
        &mut self,
        actor: usize,
        instance: &InstanceState,
        fields: &CollisionFields,
    ) -> std::result::Result<CollisionActor, String> {
        let brush = collision_actor_brush(instance, fields)?
            .map(|object| self.brush_collision(object))
            .transpose()?;
        // `AActor::GetPlayerPawn` (HP1 `Engine.dll` `0x103520a0`) and HP2's
        // inlined `IsA(APlayerPawn)` tests require a `PlayerPawn` whose
        // `Player` is set; only the possessed player pawn has one.
        let player_controlled = fields.player_pawn && self.player_actor == Some(actor);
        collision_actor_from_fields(
            actor,
            instance,
            fields,
            brush,
            self.actor_visual_bounds.get(&actor).copied(),
            player_controlled,
        )
    }

    pub(super) fn brush_collision(
        &mut self,
        object: ObjectId,
    ) -> std::result::Result<Arc<BspCollision>, String> {
        if let Some(collision) = self.brush_collisions.get(&object) {
            return Ok(Arc::clone(collision));
        }
        let brush = self
            .resolved_object(&object)
            .map_err(|error| error.to_string())?;
        let model = Model::decode(&brush.package, brush.export_index)
            .map_err(|error| format!("could not decode brush model: {error}"))?;
        let collision = Arc::new(
            BspCollision::from_model(&model)
                .map_err(|error| format!("could not build brush collision: {error}"))?,
        );
        self.brush_collisions.insert(object, Arc::clone(&collision));
        Ok(collision)
    }

    pub(super) fn actors_share_base_chain(
        &self,
        first: usize,
        second: usize,
    ) -> DispatchResult<bool> {
        Ok(self.actor_is_based_on(first, second)? || self.actor_is_based_on(second, first)?)
    }

    pub(super) fn actor_is_based_on(&self, mut actor: usize, base: usize) -> DispatchResult<bool> {
        for _ in 0..MAX_CALL_DEPTH {
            let Some(Some(object)) = self.actor_bases.get(&actor) else {
                return Ok(false);
            };
            let Some(next) = self.object_actors.get(object).copied() else {
                return Ok(false);
            };
            if next == base {
                return Ok(true);
            }
            actor = next;
        }
        Err(DispatchError::CallDepth)
    }

    pub(in crate::world) fn class_has_name(
        &mut self,
        class: &ResolvedObject,
        name: &str,
    ) -> DispatchResult<bool> {
        let id = object_id(&class.package, class.export_index);
        if let Some(names) = self.class_names.get(&id) {
            return Ok(names.iter().any(|class| class.eq_ignore_ascii_case(name)));
        }
        // Walk the chain as before so a match short of an unresolvable base
        // still answers; cache only a fully resolved chain.
        let mut class = ResolvedObject {
            package: Arc::clone(&class.package),
            export_index: class.export_index,
        };
        let mut names: Vec<Box<str>> = Vec::new();
        let mut found = false;
        for _ in 0..MAX_CALL_DEPTH {
            let summary = class.package.summary();
            let class_name = summary.name(summary.exports[class.export_index].object_name);
            found |= class_name.eq_ignore_ascii_case(name);
            names.push(Box::from(class_name));
            let base = match self.base_class(&class) {
                Ok(base) => base,
                Err(_) if found => return Ok(true),
                Err(error) => return Err(error),
            };
            let Some(base) = base else {
                self.class_names.insert(id, names.into());
                return Ok(found);
            };
            class = base;
        }
        if found {
            Ok(true)
        } else {
            Err(DispatchError::CallDepth)
        }
    }

    pub(in crate::world) fn required_actor_property(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<StoredValue, String> {
        // Native code reads the same few names for every actor; look each
        // class's field up once, as `instance_property` would.
        let key = (
            Arc::as_ptr(&class.package) as *const () as usize,
            class.export_index,
            name.as_ptr() as usize,
            name.len(),
        );
        if !self.actor_property_fields.contains_key(&key) {
            let field = self
                .find_property(class, name, 0)
                .map_err(|error| error.to_string())?;
            self.actor_property_fields.insert(
                key,
                ActorPropertyField {
                    _package: Arc::clone(&class.package),
                    field,
                    default: None,
                },
            );
        }
        let entry = &self.actor_property_fields[&key];
        let missing = || format!("actor property {name} is missing");
        let Some(field) = &entry.field else {
            return Err(missing());
        };
        if let Some(value) = instance.get(field) {
            return Ok(value.clone());
        }
        if let Some(default) = &entry.default {
            return default.clone().ok_or_else(missing);
        }
        let field = field.clone();
        let default = self
            .default_field_value(&field)
            .map_err(|error| error.to_string())?;
        if let Some(entry) = self.actor_property_fields.get_mut(&key) {
            entry.default = Some(default.clone());
        }
        default.ok_or_else(missing)
    }

    pub(in crate::world) fn actor_bool(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<bool, String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Value(Value::Bool(value)) => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn actor_float(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<f32, String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Value(Value::Float(value)) if value.is_finite() && value >= 0.0 => {
                Ok(value)
            }
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn actor_vector(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<[f32; 3], String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Value(Value::Vector(value))
                if value.iter().all(|component| component.is_finite()) =>
            {
                Ok(value)
            }
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn actor_object(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<Option<ObjectId>, String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Object(value) => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn actor_byte(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<u8, String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Value(Value::Byte(value)) => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }

    pub(in crate::world) fn actor_rotator(
        &mut self,
        class: &ResolvedObject,
        instance: &InstanceState,
        name: &'static str,
    ) -> std::result::Result<[i32; 3], String> {
        match self.required_actor_property(class, instance, name)? {
            StoredValue::Value(Value::Rotator(value)) => Ok(value),
            value => Err(format!("actor property {name} is {value:?}")),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockingClass {
    Brush,
    Projectile,
    PlayerPawn,
}

impl CollisionFields {
    pub(super) fn contains(&self, field: &ObjectId) -> bool {
        [
            &self.location,
            &self.height,
            &self.radius,
            &self.width,
            &self.rotation,
            &self.collide_type,
            &self.b_static,
            &self.collide_actors,
            &self.block_actors,
            &self.block_players,
            &self.collide_world,
            &self.brush,
            &self.pre_pivot,
        ]
        .contains(&field)
            || self.main_scale.as_ref() == Some(field)
    }
}
