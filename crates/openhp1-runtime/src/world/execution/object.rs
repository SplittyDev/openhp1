use super::*;

pub(in crate::world) fn host_cast_value(
    object: &ObjectId,
    class_name: &str,
    handle: i32,
) -> Option<Value> {
    let accepted = if object == &host_player_id() {
        class_name.eq_ignore_ascii_case("Player") || class_name.eq_ignore_ascii_case("Viewport")
    } else if object == &host_console_id() {
        class_name.to_ascii_lowercase().ends_with("console")
    } else if object == &host_menu_book_id() {
        class_name.eq_ignore_ascii_case("FEBook")
    } else if object == &host_quidditch_page_id() {
        class_name.eq_ignore_ascii_case("FEQuidMatchPage")
    } else {
        return None;
    };
    Some(if accepted {
        Value::Object(handle)
    } else {
        Value::Object(0)
    })
}

impl ScriptRuntime {
    pub(super) fn meta_cast(
        &mut self,
        source: &Arc<Package>,
        class: i32,
        value: Value,
    ) -> DispatchResult<Value> {
        let value = match value {
            Value::None | Value::Object(0) => return Ok(Value::Object(0)),
            Value::Object(value) => value,
            value => {
                return Err(crate::Error::Type {
                    expected: "class object",
                    actual: value.kind(),
                }
                .into());
            }
        };
        let target = match self.packages.resolve(source, object_reference(class))? {
            Some(target) => target,
            None => {
                return Err(DispatchError::UnresolvedObject {
                    message: "meta cast class is null".to_owned(),
                });
            }
        };
        let object = self.object_for_handle(value)?;
        let candidate = self.resolved_object(&object)?;
        let export = &candidate.package.summary().exports[candidate.export_index];
        if export.class != ObjectReference::None
            && !candidate
                .package
                .summary()
                .class_name(export)
                .is_some_and(|class| class.eq_ignore_ascii_case("Class"))
        {
            return Ok(Value::Object(0));
        }
        Ok(if self.class_is_a(candidate, &target)? {
            Value::Object(value)
        } else {
            Value::Object(0)
        })
    }

    pub(in crate::world) fn dynamic_cast(
        &mut self,
        actor_class: &ResolvedObject,
        source: &Arc<Package>,
        class: i32,
        value: Value,
    ) -> DispatchResult<Value> {
        let value = match value {
            Value::None | Value::Object(0) => return Ok(Value::Object(0)),
            Value::Object(value) => value,
            value => {
                return Err(crate::Error::Type {
                    expected: "object",
                    actual: value.kind(),
                }
                .into());
            }
        };
        let target = match self.packages.resolve(source, object_reference(class)) {
            Ok(Some(target)) => target,
            Ok(None) => {
                return Err(DispatchError::UnresolvedObject {
                    message: "dynamic cast class is null".to_owned(),
                });
            }
            Err(ResolveError::MissingObject { class, path, .. })
                if class.eq_ignore_ascii_case("Class") =>
            {
                if value == -1 {
                    return Ok(Value::Object(0));
                }
                let object = self.object_for_handle(value)?;
                if let Some(value) = host_cast_value(&object, &path, value) {
                    return Ok(value);
                }
                if self.object_actors.contains_key(&object) {
                    return Ok(Value::Object(0));
                }
                let object = self.resolved_object(&object)?;
                let export = &object.package.summary().exports[object.export_index];
                return Ok(
                    if object
                        .package
                        .summary()
                        .class_name(export)
                        .is_some_and(|class| class.eq_ignore_ascii_case(&path))
                    {
                        Value::Object(value)
                    } else {
                        Value::Object(0)
                    },
                );
            }
            Err(error) => return Err(error.into()),
        };
        if value != -1 {
            let host = self.object_for_handle(value)?;
            let summary = target.package.summary();
            let name = summary.name(summary.exports[target.export_index].object_name);
            if let Some(value) = host_cast_value(&host, name, value) {
                return Ok(value);
            }
        }
        let (value, class) = if value == -1 {
            (
                Value::Object(-1),
                ResolvedObject {
                    package: Arc::clone(&actor_class.package),
                    export_index: actor_class.export_index,
                },
            )
        } else {
            let index = usize::try_from(value - 1)
                .ok()
                .filter(|index| *index < self.handle_objects.len())
                .ok_or(DispatchError::InvalidObjectHandle { handle: value })?;
            let object = self.handle_objects[index].clone();
            let value = Value::Object(value);
            let class = if let Some(actor) = self.object_actors.get(&object)
                && let Some(class) = self.execution_class_id(*actor)
            {
                self.resolved_object(&class)?
            } else {
                let object = self.resolved_object(&object)?;
                let reference = object.package.summary().exports[object.export_index].class;
                let Some(class) = self.packages.resolve(&object.package, reference)? else {
                    return Ok(Value::Object(0));
                };
                class
            };
            (value, class)
        };

        Ok(if self.class_is_a(class, &target)? {
            value
        } else {
            Value::Object(0)
        })
    }

    pub(super) fn object_to_string(
        &mut self,
        current_actor: usize,
        value: Value,
    ) -> DispatchResult<Value> {
        let object = match value {
            Value::None | Value::Object(0) => return Ok(Value::String("None".to_owned())),
            Value::Object(-1) => self.actor_objects.get(&current_actor).cloned().ok_or(
                DispatchError::UnregisteredActor {
                    actor: current_actor,
                },
            )?,
            Value::Object(handle) => {
                let index = usize::try_from(handle - 1)
                    .ok()
                    .filter(|index| *index < self.handle_objects.len())
                    .ok_or(DispatchError::InvalidObjectHandle { handle })?;
                self.handle_objects[index].clone()
            }
            value => {
                return Err(crate::Error::Type {
                    expected: "object",
                    actual: value.kind(),
                }
                .into());
            }
        };
        if object.package.as_ref() == "<runtime>" {
            return self
                .runtime_object_name(object.export_index)
                .map(Value::String);
        }
        let object = self.resolved_object(&object)?;
        let summary = object.package.summary();
        let name = summary.name(summary.exports[object.export_index].object_name);
        let package = Path::new(summary.source.as_ref())
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or(summary.source.as_ref());
        Ok(Value::String(format!("{package}.{name}")))
    }

    pub(super) fn object_reference_value(
        &mut self,
        source: &Arc<Package>,
        reference: i32,
    ) -> DispatchResult<Value> {
        let object =
            match self.resolve_reference(source, reference) {
                Ok(Some(object)) => object,
                Ok(None) => return Ok(Value::Object(0)),
                Err(DispatchError::Resolve(ResolveError::MissingObject {
                    class, path, ..
                })) if class.eq_ignore_ascii_case("Class") => ObjectId {
                    package: Arc::from(format!("<native-class:{path}>")),
                    export_index: usize::MAX,
                },
                Err(error) => return Err(error),
            };
        self.object_handle(object).map(Value::Object)
    }

    pub(super) fn dynamic_load_object(&mut self, arguments: &[Value]) -> DispatchResult<Value> {
        let [Value::String(name), Value::Object(class), rest @ ..] = arguments else {
            return Err(DispatchError::UnresolvedObject {
                message: "DynamicLoadObject expects an object name and class".to_owned(),
            });
        };
        if rest.len() > 1
            || rest
                .first()
                .is_some_and(|value| !matches!(value, Value::Bool(_) | Value::None))
        {
            return Err(DispatchError::UnresolvedObject {
                message: "DynamicLoadObject optional MayFail argument is not a bool".to_owned(),
            });
        }
        let class = self.object_for_handle(*class)?;
        let class_name = if class.export_index == usize::MAX {
            class
                .package
                .strip_prefix("<native-class:")
                .and_then(|name| name.strip_suffix('>'))
                .ok_or_else(|| DispatchError::UnresolvedObject {
                    message: "DynamicLoadObject class token is invalid".to_owned(),
                })?
                .to_owned()
        } else {
            let class = self.resolved_object(&class)?;
            class
                .package
                .summary()
                .name(class.package.summary().exports[class.export_index].object_name)
                .to_owned()
        };
        let Some(object) = self.packages.load_object(name, &class_name)? else {
            return Ok(Value::Object(0));
        };
        self.object_handle(object_id(&object.package, object.export_index))
            .map(Value::Object)
    }

    pub(in crate::world) fn sound_duration(&mut self, arguments: &[Value]) -> DispatchResult<f32> {
        let [sound] = arguments else {
            return Err(DispatchError::UnresolvedObject {
                message: format!(
                    "GetSoundDuration expects one sound, found {} arguments",
                    arguments.len()
                ),
            });
        };
        let handle = match sound {
            Value::None | Value::Object(0) => return Ok(0.0),
            Value::Object(handle) => *handle,
            value => {
                return Err(crate::Error::Type {
                    expected: "sound object",
                    actual: value.kind(),
                }
                .into());
            }
        };
        let object = self.object_for_handle(handle)?;
        let object = self.resolved_object(&object)?;
        let clip = openhp1_audio::AudioClip::decode(&object.package, object.export_index).map_err(
            |error| DispatchError::UnresolvedObject {
                message: error.to_string(),
            },
        )?;
        // Engine.dll's USound::GetDuration returns the serialized Duration and
        // computes it from the sample data only while it is below zero. HP1
        // sounds serialize no duration.
        if let Some(header) = clip.header()
            && header.duration >= 0.0
        {
            return Ok(header.duration);
        }
        let format = clip.format();
        let data = clip.data();
        let duration = if format.eq_ignore_ascii_case("wav") {
            wav_duration(data)
        } else if format.eq_ignore_ascii_case("mp2") {
            mpeg_duration(data)
        } else {
            Err(format!(
                "GetSoundDuration does not support {format} sound data"
            ))
        };
        duration.map_err(|message| DispatchError::UnresolvedObject { message })
    }

    pub(in crate::world) fn class_is_a(
        &mut self,
        mut class: ResolvedObject,
        base: &ResolvedObject,
    ) -> DispatchResult<bool> {
        let base = object_id(&base.package, base.export_index);
        let key = (object_id(&class.package, class.export_index), base.clone());
        if let Some(result) = self.class_relations.get(&key) {
            return Ok(*result);
        }
        for _ in 0..MAX_CALL_DEPTH {
            if object_id(&class.package, class.export_index) == base {
                self.class_relations.insert(key, true);
                return Ok(true);
            }
            let Some(parent) = self.base_class(&class)? else {
                self.class_relations.insert(key, false);
                return Ok(false);
            };
            class = parent;
        }
        Err(DispatchError::CallDepth)
    }

    /// The field a frame's bytecode names, with what reading or writing it on
    /// the executing actor needs.
    fn field_info(
        &mut self,
        source: &Arc<Package>,
        reference: i32,
    ) -> DispatchResult<Option<Arc<FieldInfo>>> {
        let key = (Arc::as_ptr(source) as *const () as usize, reference);
        if let Some(info) = self.field_infos.get(&key) {
            return Ok(Some(Arc::clone(info)));
        }
        let Some(field) = self.resolve_reference(source, reference)? else {
            return Ok(None);
        };
        let object = self.resolved_object(&field)?;
        let summary = object.package.summary();
        let name = summary.name(summary.exports[object.export_index].object_name);
        let is = |names: &[&str]| names.iter().any(|other| name.eq_ignore_ascii_case(other));
        let info = Arc::new(FieldInfo {
            _package: Arc::clone(source),
            zero: OnceLock::new(),
            field,
            special_read: is(&["Player", "Class", "Name"]),
            special_write: is_scene_property(name),
        });
        self.field_infos.insert(key, Arc::clone(&info));
        Ok(Some(info))
    }

    pub(in crate::world) fn context_field_value(
        &mut self,
        current_actor: usize,
        receiver: i32,
        source: &Arc<Package>,
        field: i32,
        current_instance: &InstanceState,
    ) -> DispatchResult<Value> {
        // Most reads are ordinary fields of the executing actor.
        if receiver == -1 {
            let Some(info) = self.field_info(source, field)? else {
                return Ok(Value::None);
            };
            if !info.special_read {
                return match current_instance.get(&info.field) {
                    Some(value) => self.frame_value(value),
                    None => {
                        if info.zero.get().is_none() {
                            let object = self.resolved_object(&info.field)?;
                            let _ = info.zero.set(self.zero_field_value(&object)?);
                        }
                        Ok(info.zero.get().cloned().flatten().unwrap_or(Value::None))
                    }
                };
            }
        }
        let (actor, context_object) = if receiver == -1 {
            (Some(current_actor), None)
        } else {
            let object = self.object_for_handle(receiver)?;
            (self.object_actors.get(&object).copied(), Some(object))
        };
        let Some(field) = self.resolve_reference(source, field)? else {
            return Ok(Value::None);
        };
        let field_object = self.resolved_object(&field)?;
        let field_summary = field_object.package.summary();
        let field_export = &field_summary.exports[field_object.export_index];
        let field_name = field_summary.name(field_export.object_name);
        if actor == self.player_actor && field_name.eq_ignore_ascii_case("Player") {
            return self.object_handle(host_player_id()).map(Value::Object);
        }
        if context_object.as_ref() == Some(&host_player_id())
            && field_name.eq_ignore_ascii_case("Console")
        {
            return self.console_handle().map(Value::Object);
        }
        // `Viewport.Actor`: the pawn the player's viewport possesses.
        if context_object.as_ref() == Some(&host_player_id())
            && field_name.eq_ignore_ascii_case("Actor")
            && let Some(player) = self.player_actor
            && let Some(object) = self.actor_objects.get(&player).cloned()
        {
            return self.object_handle(object).map(Value::Object);
        }
        if context_object.as_ref() == Some(&host_player_id()) {
            return match self.host_player_instance.get(&field).cloned() {
                Some(value) => self.frame_value(&value),
                None => {
                    let field = self.resolved_object(&field)?;
                    Ok(self.zero_field_value(&field)?.unwrap_or(Value::None))
                }
            };
        }
        if context_object.as_ref() == Some(&host_console_id())
            && field_name.eq_ignore_ascii_case("menuBook")
        {
            return self.object_handle(host_menu_book_id()).map(Value::Object);
        }
        if context_object.as_ref() == Some(&host_canvas_id()) {
            let value = self
                .host_canvas
                .as_ref()
                .and_then(|(_, instance)| instance.get(&field).cloned());
            return match value {
                Some(value) => self.frame_value(&value),
                None => {
                    let field = self.resolved_object(&field)?;
                    Ok(self.zero_field_value(&field)?.unwrap_or(Value::None))
                }
            };
        }
        if context_object.as_ref() == Some(&host_console_id()) {
            return match self
                .host_console_instance
                .get(&field_name.to_ascii_lowercase())
                .cloned()
            {
                Some(value) => self.frame_value(&value),
                None => {
                    let field = self.resolved_object(&field)?;
                    Ok(self.zero_field_value(&field)?.unwrap_or(Value::None))
                }
            };
        }
        if context_object.as_ref() == Some(&host_menu_book_id())
            && field_name.eq_ignore_ascii_case("QuidMatchPage")
        {
            return self
                .object_handle(host_quidditch_page_id())
                .map(Value::Object);
        }
        if context_object.as_ref() == Some(&host_menu_book_id()) {
            // The frontend owns the menu book and keeps none of its script
            // state here, so it reads as a closed book: `bIsOpen` is false.
            let field = self.resolved_object(&field)?;
            return Ok(self.zero_field_value(&field)?.unwrap_or(Value::None));
        }
        let Some(actor) = actor else {
            let Some(context_object) = context_object.as_ref() else {
                return Err(DispatchError::InvalidActorHandle { handle: receiver });
            };
            let object = self.resolved_object(context_object)?;
            let export = &object.package.summary().exports[object.export_index];
            let value = if export.class == ObjectReference::None {
                self.load_class_defaults(&object, 0)?.get(&field).cloned()
            } else {
                if !self.object_instances.contains_key(context_object) {
                    let (class, instance) = self.load_object_instance(&object)?;
                    self.object_instances.insert(
                        context_object.clone(),
                        (object_id(&class.package, class.export_index), instance),
                    );
                }
                self.object_instances
                    .get(context_object)
                    .and_then(|(_, instance)| instance.get(&field))
                    .cloned()
            };
            return match value {
                Some(value) => self.frame_value(&value),
                None => {
                    let field = self.resolved_object(&field)?;
                    Ok(self.zero_field_value(&field)?.unwrap_or(Value::None))
                }
            };
        };
        let owned_by_object = || {
            field_summary
                .object_name(field_export.outer)
                .is_some_and(|owner| owner.eq_ignore_ascii_case("Object"))
        };
        let intrinsic_class = field_name.eq_ignore_ascii_case("Class") && owned_by_object();
        if intrinsic_class {
            let class = self
                .execution_class_id(actor)
                .ok_or(DispatchError::UnregisteredActor { actor })?;
            return self.object_handle(class).map(Value::Object);
        }
        let intrinsic_name = field_name.eq_ignore_ascii_case("Name") && owned_by_object();
        if intrinsic_name {
            let object = self
                .actor_objects
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor })?;
            if object.package.as_ref() == "<runtime>" {
                return self.runtime_object_name(actor).map(Value::NameText);
            }
            let object = self.resolved_object(&object)?;
            let summary = object.package.summary();
            return Ok(Value::NameText(
                summary
                    .name(summary.exports[object.export_index].object_name)
                    .to_owned(),
            ));
        }
        let value = if actor == current_actor {
            // The executing actor's state is not in `self`, so convert it
            // without copying it first.
            if let Some(value) = current_instance.get(&field) {
                return self.frame_value(value);
            }
            None
        } else {
            self.instances
                .get(&actor)
                .ok_or(DispatchError::ActiveActorContext { actor })?
                .get(&field)
                .cloned()
        };
        match value {
            Some(value) => self.frame_value(&value),
            None => Ok(self.zero_field_value(&field_object)?.unwrap_or(Value::None)),
        }
    }

    /// The class whose defaults `default.X` addresses: the executing frame's
    /// own class for `receiver == -1` (a class-context call runs against the
    /// referenced class while keeping the calling actor), otherwise the
    /// receiver's class.
    fn context_default_class(
        &mut self,
        self_class: &ResolvedObject,
        receiver: i32,
    ) -> DispatchResult<ResolvedObject> {
        if receiver == -1 {
            return Ok(ResolvedObject {
                package: Arc::clone(&self_class.package),
                export_index: self_class.export_index,
            });
        }
        let object = {
            let object = self.object_for_handle(receiver)?;
            if let Some(actor) = self.object_actors.get(&object) {
                self.execution_class_id(*actor)
                    .ok_or(DispatchError::UnregisteredActor { actor: *actor })?
            } else {
                let object = self.resolved_object(&object)?;
                let class = object.package.summary().exports[object.export_index].class;
                return Ok(self
                    .packages
                    .resolve(&object.package, class)?
                    .unwrap_or(object));
            }
        };
        self.resolved_object(&object)
    }

    pub(in crate::world) fn context_default_field_value(
        &mut self,
        self_class: &ResolvedObject,
        receiver: i32,
        source: &Arc<Package>,
        field: i32,
    ) -> DispatchResult<Value> {
        let Some(field) = self.resolve_reference(source, field)? else {
            return Ok(Value::None);
        };
        let class = self.context_default_class(self_class, receiver)?;
        match self.load_class_defaults(&class, 0)?.get(&field).cloned() {
            Some(value) => self.frame_value(&value),
            None => {
                let field = self.resolved_object(&field)?;
                Ok(self.zero_field_value(&field)?.unwrap_or(Value::None))
            }
        }
    }

    pub(in crate::world) fn set_context_default_field(
        &mut self,
        current_actor: usize,
        self_class: &ResolvedObject,
        receiver: i32,
        source: &Arc<Package>,
        field: i32,
        value: Value,
    ) -> DispatchResult<()> {
        let Some(field) = self.resolve_reference(source, field)? else {
            return Ok(());
        };
        let class = self.context_default_class(self_class, receiver)?;
        let class_id = object_id(&class.package, class.export_index);
        self.load_class_defaults(&class, 0)?;
        let self_handle =
            self.object_handle(self.actor_objects.get(&current_actor).cloned().ok_or(
                DispatchError::UnregisteredActor {
                    actor: current_actor,
                },
            )?)?;
        let value = self.stored_value(source, &concrete_self_value(&value, self_handle))?;
        self.class_defaults
            .get_mut(&class_id)
            .expect("class defaults were loaded")
            .insert(field, value);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::world) fn set_context_field(
        &mut self,
        current_actor: usize,
        receiver: i32,
        source: &Arc<Package>,
        field: i32,
        value: Value,
        current_instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        // Most writes are fields of the executing actor that the scene does not
        // track.
        if receiver == -1 {
            let Some(info) = self.field_info(source, field)? else {
                return Ok(());
            };
            if !info.special_write {
                let value = if super::plain(&value) {
                    self.stored_value(source, &value)?
                } else {
                    let self_handle = self.object_handle(
                        self.actor_objects.get(&current_actor).cloned().ok_or(
                            DispatchError::UnregisteredActor {
                                actor: current_actor,
                            },
                        )?,
                    )?;
                    self.stored_value(source, &concrete_self_value(&value, self_handle))?
                };
                debug_assert!(
                    self.resolved_object(&info.field).is_ok_and(|field| {
                        let summary = field.package.summary();
                        let name = summary.name(summary.exports[field.export_index].object_name);
                        scene_property_action(current_actor, name, &value).is_none()
                    }),
                    "is_scene_property misses a property the scene tracks"
                );
                if let Some(slot) = current_instance.get_mut(&info.field) {
                    *slot = value;
                } else {
                    current_instance.insert(info.field.clone(), value);
                }
                if self.is_script_object(current_actor) {
                    return Ok(());
                }
                return self
                    .update_cached_collision_property(
                        current_actor,
                        &info.field,
                        Some(current_instance),
                    )
                    .map_err(|message| DispatchError::UnresolvedObject { message });
            }
        }
        let Some(field) = self.resolve_reference(source, field)? else {
            return Ok(());
        };
        let field_name = {
            let field = self.resolved_object(&field)?;
            field
                .package
                .summary()
                .name(field.package.summary().exports[field.export_index].object_name)
                .to_owned()
        };
        let self_handle =
            self.object_handle(self.actor_objects.get(&current_actor).cloned().ok_or(
                DispatchError::UnregisteredActor {
                    actor: current_actor,
                },
            )?)?;
        let value = self.stored_value(source, &concrete_self_value(&value, self_handle))?;
        let actor = if receiver == -1 {
            current_actor
        } else {
            let object = self.object_for_handle(receiver)?;
            if object == host_console_id() {
                self.host_console_instance
                    .insert(field_name.to_ascii_lowercase(), value);
                return Ok(());
            }
            if object == host_player_id() {
                self.host_player_instance.insert(field, value);
                return Ok(());
            }
            if object == host_canvas_id() {
                let (_, instance) =
                    self.host_canvas
                        .as_mut()
                        .ok_or_else(|| DispatchError::UnresolvedObject {
                            message: "the Canvas is used outside an overlay pass".to_owned(),
                        })?;
                instance.insert(field, value);
                return Ok(());
            }
            let Some(actor) = self.object_actors.get(&object).copied() else {
                let resolved = self.resolved_object(&object)?;
                let export = &resolved.package.summary().exports[resolved.export_index];
                if export.class == ObjectReference::None {
                    self.load_class_defaults(&resolved, 0)?;
                    self.class_defaults
                        .get_mut(&object)
                        .ok_or_else(|| DispatchError::UnresolvedObject {
                            message: format!("class defaults are missing for {object:?}"),
                        })?
                        .insert(field, value);
                } else {
                    if !self.object_instances.contains_key(&object) {
                        let (class, instance) = self.load_object_instance(&resolved)?;
                        self.object_instances.insert(
                            object.clone(),
                            (object_id(&class.package, class.export_index), instance),
                        );
                    }
                    self.object_instances
                        .get_mut(&object)
                        .ok_or_else(|| DispatchError::UnresolvedObject {
                            message: format!("object instance is missing for {object:?}"),
                        })?
                        .1
                        .insert(field, value);
                }
                return Ok(());
            };
            actor
        };
        if self.is_script_object(actor) {
            // A constructed object is no actor: none of its fields project
            // onto the scene or collision.
            if actor == current_actor {
                current_instance.insert(field, value);
            } else {
                self.instances
                    .get_mut(&actor)
                    .ok_or(DispatchError::ActiveActorContext { actor })?
                    .insert(field, value);
            }
            return Ok(());
        }
        let is_base = field_name.eq_ignore_ascii_case("Base");
        let is_hidden = field_name.eq_ignore_ascii_case("bHidden");
        let is_pre_pivot = field_name.eq_ignore_ascii_case("PrePivot");
        let is_draw_type = field_name.eq_ignore_ascii_case("DrawType");
        let unsupported_scene_property =
            is_unsupported_scene_property(&field_name).then(|| field_name.clone());
        let tracks_scene_value = unsupported_scene_property.is_some()
            || scene_property_action(actor, &field_name, &value).is_some();
        let base = is_base.then(|| match &value {
            StoredValue::Object(base) => base.clone(),
            _ => None,
        });
        let hidden = match (is_hidden, &value) {
            (true, StoredValue::Value(Value::Bool(hidden))) => Some(*hidden),
            _ => None,
        };
        let pre_pivot = match (is_pre_pivot, &value) {
            (true, StoredValue::Value(Value::Vector(pre_pivot))) => Some(*pre_pivot),
            _ => None,
        };
        let draw_type = match (is_draw_type, &value) {
            (true, StoredValue::Value(Value::Byte(draw_type))) => Some(*draw_type),
            _ => None,
        };
        let instance_value = if !tracks_scene_value {
            None
        } else if actor == current_actor {
            current_instance.get(&field).cloned()
        } else {
            self.instances
                .get(&actor)
                .ok_or(DispatchError::ActiveActorContext { actor })?
                .get(&field)
                .cloned()
        };
        let (class_default, zero_default) = if !tracks_scene_value || instance_value.is_some() {
            (None, None)
        } else {
            let class = self
                .actor_classes
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor })?;
            let class = self.resolved_object(&class)?;
            let defaults = self.load_class_defaults(&class, 0)?;
            let class_default = defaults.get(&field).cloned();
            let zero_default = if class_default.is_none() {
                self.default_field_value(&field)?
            } else {
                None
            };
            (class_default, zero_default)
        };
        let (changed, scene_action) = if tracks_scene_value {
            effective_assignment(
                actor,
                &field_name,
                instance_value.as_ref(),
                class_default.as_ref(),
                zero_default.as_ref(),
                &value,
            )
        } else {
            (false, None)
        };
        if actor == current_actor {
            current_instance.insert(field.clone(), value);
            self.update_cached_collision_property(actor, &field, Some(current_instance))
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
        } else {
            self.instances
                .get_mut(&actor)
                .ok_or(DispatchError::ActiveActorContext { actor })?
                .insert(field.clone(), value);
            self.update_cached_collision_property(actor, &field, None)
                .map_err(|message| DispatchError::UnresolvedObject { message })?;
        }
        if let Some(base) = base {
            let class = self
                .actor_classes
                .get(&actor)
                .cloned()
                .ok_or(DispatchError::UnregisteredActor { actor })?;
            let class = self.resolved_object(&class)?;
            let level = if actor == current_actor {
                self.actor_object(&class, current_instance, "Level")
                    .map_err(|message| DispatchError::UnresolvedObject { message })?
            } else {
                let instance = self
                    .instances
                    .get(&actor)
                    .cloned()
                    .ok_or(DispatchError::ActiveActorContext { actor })?;
                self.actor_object(&class, &instance, "Level")
                    .map_err(|message| DispatchError::UnresolvedObject { message })?
            };
            self.update_actor_base(actor, base, level)?;
        }
        if let Some(hidden) = hidden {
            actions.push(ActorAction::SetHidden { actor, hidden });
        }
        if let Some(pre_pivot) = pre_pivot {
            actions.push(ActorAction::SetPrePivot { actor, pre_pivot });
        }
        if let Some(draw_type) = draw_type {
            actions.push(ActorAction::SetDrawType { actor, draw_type });
        }
        if changed {
            if let Some(action) = scene_action {
                actions.push(action);
            }
            if let Some(property) = unsupported_scene_property {
                actions.push(ActorAction::UnsupportedSceneProperty { actor, property });
            }
        }
        Ok(())
    }

    pub(in crate::world) fn actor_for_handle(&self, handle: i32) -> DispatchResult<usize> {
        let object = self.object_for_handle(handle)?;
        self.object_actors
            .get(&object)
            .copied()
            .ok_or(DispatchError::InvalidActorHandle { handle })
    }

    pub(in crate::world) fn object_for_handle(&self, handle: i32) -> DispatchResult<ObjectId> {
        let index = usize::try_from(handle - 1)
            .ok()
            .filter(|index| *index < self.handle_objects.len())
            .ok_or(DispatchError::InvalidObjectHandle { handle })?;
        Ok(self.handle_objects[index].clone())
    }
}

fn runtime_object_value(object: &Option<ObjectId>) -> Option<RuntimeObject> {
    object.as_ref().map(|object| RuntimeObject {
        package: Arc::clone(&object.package),
        export_index: object.export_index,
    })
}

pub(super) fn effective_assignment(
    actor: usize,
    field_name: &str,
    instance: Option<&StoredValue>,
    class_default: Option<&StoredValue>,
    zero_default: Option<&StoredValue>,
    value: &StoredValue,
) -> (bool, Option<ActorAction>) {
    let changed = instance.or(class_default).or(zero_default) != Some(value);
    let action = changed
        .then(|| scene_property_action(actor, field_name, value))
        .flatten();
    (changed, action)
}

/// Whether writing a field of this name can project onto the scene. It must
/// cover every name `set_context_field` and `scene_property_action` handle.
fn is_scene_property(name: &str) -> bool {
    const NAMES: [&str; 21] = [
        "Base",
        "bHidden",
        "PrePivot",
        "DrawType",
        "Mesh",
        "Physics",
        "CollisionHeight",
        "DrawScale",
        "Style",
        "ScaleGlow",
        "Skin",
        "MultiSkins",
        "Texture",
        "SkelAnim",
        "AmbientGlow",
        "LightBrightness",
        "LightType",
        "Fatness",
        "Opacity",
        "OtherSideActor",
        "AnimFrame",
    ];
    NAMES.iter().any(|other| name.eq_ignore_ascii_case(other))
        || is_unsupported_scene_property(name)
        || DisplayFlag::from_field_name(name).is_some()
        || LightProperty::from_field_name(name).is_some()
}

fn scene_property_action(
    actor: usize,
    field_name: &str,
    value: &StoredValue,
) -> Option<ActorAction> {
    Some(match (field_name, value) {
        (name, StoredValue::Object(mesh)) if name.eq_ignore_ascii_case("Mesh") => {
            ActorAction::SetMesh {
                actor,
                mesh: runtime_object_value(mesh),
            }
        }
        (name, StoredValue::Value(Value::Byte(physics)))
            if name.eq_ignore_ascii_case("Physics") =>
        {
            ActorAction::SetPhysics {
                actor,
                physics: *physics,
            }
        }
        (name, StoredValue::Value(Value::Float(height)))
            if name.eq_ignore_ascii_case("CollisionHeight") =>
        {
            ActorAction::SetCollisionHeight {
                actor,
                height: *height,
            }
        }
        (name, StoredValue::Value(Value::Float(draw_scale)))
            if name.eq_ignore_ascii_case("DrawScale") =>
        {
            ActorAction::SetDrawScale {
                actor,
                draw_scale: *draw_scale,
            }
        }
        (name, StoredValue::Value(Value::Byte(style))) if name.eq_ignore_ascii_case("Style") => {
            ActorAction::SetStyle {
                actor,
                style: *style,
            }
        }
        (name, StoredValue::Value(Value::Float(scale_glow)))
            if name.eq_ignore_ascii_case("ScaleGlow") =>
        {
            ActorAction::SetScaleGlow {
                actor,
                scale_glow: *scale_glow,
            }
        }
        (name, StoredValue::Object(skin)) if name.eq_ignore_ascii_case("Skin") => {
            ActorAction::SetSkin {
                actor,
                skin: runtime_object_value(skin),
            }
        }
        (name, StoredValue::Array(multi_skins)) if name.eq_ignore_ascii_case("MultiSkins") => {
            ActorAction::SetMultiSkins {
                actor,
                multi_skins: multi_skins
                    .iter()
                    .map(|skin| match skin {
                        StoredValue::Object(skin) => runtime_object_value(skin),
                        _ => None,
                    })
                    .collect(),
            }
        }
        (name, StoredValue::Object(texture)) if name.eq_ignore_ascii_case("Texture") => {
            ActorAction::SetTexture {
                actor,
                texture: runtime_object_value(texture),
            }
        }
        (name, StoredValue::Object(skel_anim)) if name.eq_ignore_ascii_case("SkelAnim") => {
            ActorAction::SetSkelAnim {
                actor,
                skel_anim: runtime_object_value(skel_anim),
            }
        }
        (name, StoredValue::Value(Value::Byte(ambient_glow)))
            if name.eq_ignore_ascii_case("AmbientGlow") =>
        {
            ActorAction::SetAmbientGlow {
                actor,
                ambient_glow: *ambient_glow,
            }
        }
        (name, StoredValue::Value(Value::Byte(light_brightness)))
            if name.eq_ignore_ascii_case("LightBrightness") =>
        {
            ActorAction::SetLightBrightness {
                actor,
                light_brightness: *light_brightness,
            }
        }
        (name, StoredValue::Value(Value::Byte(light_type)))
            if name.eq_ignore_ascii_case("LightType") =>
        {
            ActorAction::SetLightType {
                actor,
                light_type: *light_type,
            }
        }
        (name, StoredValue::Value(Value::Byte(fatness)))
            if name.eq_ignore_ascii_case("Fatness") =>
        {
            ActorAction::SetFatness {
                actor,
                fatness: *fatness,
            }
        }
        (name, StoredValue::Value(Value::Bool(value)))
            if DisplayFlag::from_field_name(name).is_some() =>
        {
            ActorAction::SetDisplayFlag {
                actor,
                flag: DisplayFlag::from_field_name(name)?,
                value: *value,
            }
        }
        (name, StoredValue::Value(Value::Byte(value)))
            if LightProperty::from_field_name(name).is_some() =>
        {
            ActorAction::SetLightProperty {
                actor,
                property: crate::LightProperty::from_field_name(name)?,
                value: *value,
            }
        }
        (name, StoredValue::Value(Value::Float(opacity)))
            if name.eq_ignore_ascii_case("Opacity") =>
        {
            ActorAction::SetOpacity {
                actor,
                opacity: *opacity,
            }
        }
        (name, StoredValue::Object(destination)) if name.eq_ignore_ascii_case("OtherSideActor") => {
            ActorAction::SetWarpDestination {
                actor,
                destination: runtime_object_value(destination),
            }
        }
        (name, StoredValue::Value(Value::Float(frame)))
            if name.eq_ignore_ascii_case("AnimFrame") && frame.is_finite() && *frame >= 0.0 =>
        {
            ActorAction::SetAnimationFrame {
                actor,
                frame: *frame,
            }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{ActorAction, StoredValue, Value, scene_projection_actions, scene_property_action};

    #[test]
    fn multi_skins_assignment_projects_every_slot_to_the_scene() {
        let skin = super::ObjectId {
            package: std::sync::Arc::from("SpellShapes"),
            export_index: 4,
        };
        assert_eq!(
            scene_property_action(
                7,
                "MultiSkins",
                &StoredValue::Array(vec![
                    StoredValue::Object(Some(skin)),
                    StoredValue::Object(None),
                ]),
            ),
            Some(ActorAction::SetMultiSkins {
                actor: 7,
                multi_skins: vec![
                    Some(super::RuntimeObject {
                        package: std::sync::Arc::from("SpellShapes"),
                        export_index: 4,
                    }),
                    None,
                ],
            })
        );
    }

    #[test]
    fn collision_height_assignment_projects_to_the_scene() {
        assert_eq!(
            scene_property_action(
                7,
                "CollisionHeight",
                &StoredValue::Value(Value::Float(21.0))
            ),
            Some(ActorAction::SetCollisionHeight {
                actor: 7,
                height: 21.0,
            })
        );
    }

    #[test]
    fn light_byte_properties_project_to_the_scene() {
        assert_eq!(
            scene_projection_actions(7, "lighthue", &StoredValue::Value(Value::Byte(40))),
            [ActorAction::SetLightProperty {
                actor: 7,
                property: crate::LightProperty::Hue,
                value: 40,
            }]
        );
        assert_eq!(
            scene_projection_actions(7, "LightRadiusInner", &StoredValue::Value(Value::Byte(5))),
            [ActorAction::SetLightProperty {
                actor: 7,
                property: crate::LightProperty::RadiusInner,
                value: 5,
            }]
        );
        assert_eq!(
            scene_projection_actions(7, "LightRadius", &StoredValue::Value(Value::Byte(9))),
            [ActorAction::SetLightProperty {
                actor: 7,
                property: crate::LightProperty::Radius,
                value: 9,
            }]
        );
    }

    #[test]
    fn nonnegative_anim_frame_projects_to_the_scene() {
        assert_eq!(
            scene_projection_actions(7, "AnimFrame", &StoredValue::Value(Value::Float(0.625)),),
            [ActorAction::SetAnimationFrame {
                actor: 7,
                frame: 0.625,
            }]
        );
    }

    #[test]
    fn warp_destination_projects_to_the_scene() {
        let destination = super::ObjectId {
            package: std::sync::Arc::from("WarpTest"),
            export_index: 3,
        };
        assert_eq!(
            scene_projection_actions(7, "OtherSideActor", &StoredValue::Object(Some(destination)),),
            [ActorAction::SetWarpDestination {
                actor: 7,
                destination: Some(super::RuntimeObject {
                    package: std::sync::Arc::from("WarpTest"),
                    export_index: 3,
                }),
            }]
        );
    }
}

/// Projects a stored actor property through the shared runtime-to-scene seam.
/// Restore uses the same mapping after rebuilding mutable instances.
pub(in crate::world) fn scene_projection_actions(
    actor: usize,
    field_name: &str,
    value: &StoredValue,
) -> Vec<ActorAction> {
    let mut actions = Vec::new();
    if field_name.eq_ignore_ascii_case("Location")
        && let StoredValue::Value(Value::Vector(location)) = value
    {
        actions.push(ActorAction::SetLocation {
            actor,
            location: *location,
        });
    }
    if field_name.eq_ignore_ascii_case("Rotation")
        && let StoredValue::Value(Value::Rotator(rotation)) = value
    {
        actions.push(ActorAction::SetRotation {
            actor,
            rotation: *rotation,
        });
    }
    if field_name.eq_ignore_ascii_case("bHidden")
        && let StoredValue::Value(Value::Bool(hidden)) = value
    {
        actions.push(ActorAction::SetHidden {
            actor,
            hidden: *hidden,
        });
    }
    if field_name.eq_ignore_ascii_case("PrePivot")
        && let StoredValue::Value(Value::Vector(pre_pivot)) = value
    {
        actions.push(ActorAction::SetPrePivot {
            actor,
            pre_pivot: *pre_pivot,
        });
    }
    if field_name.eq_ignore_ascii_case("DrawType")
        && let StoredValue::Value(Value::Byte(draw_type)) = value
    {
        actions.push(ActorAction::SetDrawType {
            actor,
            draw_type: *draw_type,
        });
    }
    if let Some(action) = scene_property_action(actor, field_name, value) {
        actions.push(action);
    }
    if super::is_unsupported_scene_property(field_name) {
        actions.push(ActorAction::UnsupportedSceneProperty {
            actor,
            property: field_name.to_owned(),
        });
    }
    actions
}
