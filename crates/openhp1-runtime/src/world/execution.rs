use super::native::{random_unit_vector, runtime_name};
use super::*;
use crate::IteratorValue;
use glam::Vec3;
use openhp1_map::PolyFlags;

mod dispatch;
pub(super) mod object;

pub(in crate::world) struct CallOutput {
    value: Value,
    outputs: Vec<(usize, Value)>,
}

impl CallOutput {
    fn value(value: Value) -> Self {
        Self {
            value,
            outputs: Vec::new(),
        }
    }

    fn from_arguments(value: Value, arguments: &[Value], output_arguments: Vec<Value>) -> Self {
        let outputs = arguments
            .iter()
            .zip(output_arguments)
            .enumerate()
            .filter_map(|(index, (input, output))| {
                (!input.is_identical(&output)).then_some((index, output))
            })
            .collect();
        Self { value, outputs }
    }

    fn into_response(self) -> FrameResponse {
        if self.outputs.is_empty() {
            FrameResponse::Value(self.value)
        } else {
            FrameResponse::ValueWithOutputs {
                value: self.value,
                outputs: self.outputs,
            }
        }
    }
}

impl ScriptRuntime {
    pub(super) fn execute_actor_function(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        function: &ResolvedObject,
        arguments: &[Value],
    ) -> DispatchResult<Vec<ActorAction>> {
        self.execute_actor_function_inner(actor, actor_class, function, arguments, None)
    }

    pub(super) fn execute_actor_function_with_outputs(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        function: &ResolvedObject,
        arguments: &[Value],
        output_arguments: &mut Vec<Value>,
    ) -> DispatchResult<Vec<ActorAction>> {
        self.execute_actor_function_inner(
            actor,
            actor_class,
            function,
            arguments,
            Some(output_arguments),
        )
    }

    fn execute_actor_function_inner(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        function: &ResolvedObject,
        arguments: &[Value],
        output_arguments: Option<&mut Vec<Value>>,
    ) -> DispatchResult<Vec<ActorAction>> {
        let mut actions = Vec::new();
        let mut instance = self.instances.remove(&actor).unwrap_or_default();
        let result = if let Some(output_arguments) = output_arguments {
            self.execute_function_with_outputs(
                actor,
                actor_class,
                function,
                arguments,
                &mut instance,
                &mut actions,
                0,
                Some(output_arguments),
            )
        } else {
            self.execute_function(
                actor,
                actor_class,
                function,
                arguments,
                &mut instance,
                &mut actions,
                0,
            )
        };
        self.instances.insert(actor, instance);
        result?;
        Ok(actions)
    }

    pub(super) fn execute_ready_state(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        for _ in 0..MAX_CALL_DEPTH {
            let Some(mut state_frame) = self.state_frames.remove(&actor) else {
                return Ok(());
            };
            match state_frame.latent {
                LatentAction::Continue => {}
                LatentAction::Sleep(remaining) if remaining <= 0.0 => {
                    state_frame.latent = LatentAction::Continue;
                }
                LatentAction::Stop
                | LatentAction::Sleep(_)
                | LatentAction::FinishAnimation(_)
                | LatentAction::FinishInterpolation(_)
                | LatentAction::MoveTo(_)
                | LatentAction::MoveToward(_)
                | LatentAction::TurnTo(_)
                | LatentAction::TurnToward(_) => {
                    self.state_frames.insert(actor, state_frame);
                    return Ok(());
                }
            }

            let state = self.resolved_object(&state_frame.state)?;
            let script = self.script(&state)?;
            let mut frame = Frame::from_snapshot(&script.bytecode, state_frame.frame);
            self.bind_struct_members(&state, &script.bytecode, &mut frame)?;
            self.bind_frame_zero_values(
                &state.package,
                state.export_index,
                &script.bytecode,
                &mut frame,
            )?;
            let revision = self.state_revision(actor);
            self.state_resumes = self.state_resumes.saturating_add(1);
            self.pending_latent = None;
            let previous_state_actor = self.active_state_actor.replace(actor);
            let run = frame.resume_hosted(|request| {
                let result = match request {
                    FrameRequest::Call {
                        receiver,
                        function: call,
                        arguments,
                    } => self
                        .dispatch_context_call(
                            actor,
                            actor_class,
                            receiver,
                            &state.package,
                            call,
                            &arguments,
                            instance,
                            actions,
                            1,
                        )
                        .map(CallOutput::into_response),
                    FrameRequest::CallIterator {
                        receiver,
                        function: call,
                        arguments,
                    } => self
                        .dispatch_iterator_call(
                            actor,
                            receiver,
                            &state.package,
                            call,
                            &arguments,
                            instance,
                        )
                        .map(FrameResponse::Iterator),
                    FrameRequest::DynamicCast { class, value } => self
                        .dynamic_cast(actor_class, &state.package, class, value)
                        .map(FrameResponse::Value),
                    FrameRequest::MetaCast { class, value } => self
                        .meta_cast(&state.package, class, value)
                        .map(FrameResponse::Value),
                    FrameRequest::New { class } => {
                        self.construct_object(&class).map(FrameResponse::Value)
                    }
                    FrameRequest::ObjectToString { value } => self
                        .object_to_string(actor, value)
                        .map(FrameResponse::Value),
                    FrameRequest::NameToString { value } => runtime_name(&state.package, &value)
                        .map(Value::String)
                        .map(FrameResponse::Value)
                        .map_err(|message| DispatchError::UnresolvedObject { message }),
                    FrameRequest::ResolveObject { reference } => self
                        .object_reference_value(&state.package, reference)
                        .map(FrameResponse::Value),
                    FrameRequest::GetInstance { receiver, field } => self
                        .context_field_value(actor, receiver, &state.package, field, instance)
                        .map(FrameResponse::Value),
                    FrameRequest::GetDefault { receiver, field } => self
                        .context_default_field_value(actor_class, receiver, &state.package, field)
                        .map(FrameResponse::Value),
                    FrameRequest::SetInstance {
                        receiver,
                        field,
                        value,
                    } => self
                        .set_context_field(
                            actor,
                            receiver,
                            &state.package,
                            field,
                            value,
                            instance,
                            actions,
                        )
                        .map(|()| FrameResponse::Value(Value::None)),
                    FrameRequest::SetDefault {
                        receiver,
                        field,
                        value,
                    } => self
                        .set_context_default_field(
                            actor,
                            actor_class,
                            receiver,
                            &state.package,
                            field,
                            value,
                        )
                        .map(|()| FrameResponse::Value(Value::None)),
                };
                result
                    .map(|response| {
                        if self.pending_latent.is_some() || self.state_revision(actor) != revision {
                            match response {
                                FrameResponse::Value(value) => FrameResponse::Suspend(value),
                                response => response,
                            }
                        } else {
                            response
                        }
                    })
                    .map_err(|error| error.to_string())
            });
            self.active_state_actor = previous_state_actor;
            let snapshot = frame.into_snapshot();

            if self.state_revision(actor) != revision {
                self.pending_latent = None;
                run?;
                continue;
            }

            state_frame.frame = snapshot;
            state_frame.latent = match run? {
                FrameRun::Complete(_) | FrameRun::Stopped => LatentAction::Stop,
                FrameRun::Suspended => self.pending_latent.take().unwrap_or(LatentAction::Continue),
                FrameRun::GotoLabel(label) => {
                    let label = runtime_name(&state.package, &label)
                        .map_err(|message| DispatchError::UnresolvedObject { message })?;
                    let state_name = self
                        .actor_states
                        .get(&actor)
                        .and_then(|state| state.as_deref())
                        .unwrap_or_default()
                        .to_owned();
                    if let Some((target_state, target)) =
                        self.find_state_label(actor_class, &state_name, &label)?
                    {
                        state_frame.state =
                            object_id(&target_state.package, target_state.export_index);
                        state_frame.frame = FrameSnapshot::at(target);
                        self.state_frames.insert(actor, state_frame);
                        continue;
                    }
                    LatentAction::Stop
                }
            };
            self.pending_latent = None;
            self.state_frames.insert(actor, state_frame);
            return Ok(());
        }
        Err(DispatchError::CallDepth)
    }

    pub(super) fn state_revision(&self, actor: usize) -> u64 {
        self.state_revisions.get(&actor).copied().unwrap_or(0)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_function(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        function: &ResolvedObject,
        arguments: &[Value],
        instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
        depth: usize,
    ) -> DispatchResult<Value> {
        self.execute_function_with_outputs(
            actor,
            actor_class,
            function,
            arguments,
            instance,
            actions,
            depth,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_function_with_outputs(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        function: &ResolvedObject,
        arguments: &[Value],
        instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
        depth: usize,
        output_arguments: Option<&mut Vec<Value>>,
    ) -> DispatchResult<Value> {
        if depth >= MAX_CALL_DEPTH {
            return Err(DispatchError::CallDepth);
        }
        let key = (
            Arc::as_ptr(&function.package) as *const () as usize,
            function.export_index,
        );
        let info = match self.function_infos.get(&key) {
            Some(info) => Arc::clone(info),
            None => {
                let script = self.script(function)?;
                let info = Arc::new(FunctionInfo {
                    _package: Arc::clone(&function.package),
                    empty: is_empty_function(&script),
                    singular: matches!(
                        &script.metadata,
                        ScriptMetadata::Function(metadata) if metadata.flags & FUNCTION_SINGULAR != 0
                    ),
                    script,
                    template: OnceLock::new(),
                });
                self.function_infos.insert(key, Arc::clone(&info));
                info
            }
        };
        if info.empty {
            // Native hosts call at depth 0 and read back every argument.
            if depth == 0
                && let Some(output) = output_arguments
            {
                output.clear();
                output.extend_from_slice(arguments);
            }
            return Ok(Value::None);
        }
        let singular = info.singular;
        if singular && !self.singular_actors.insert(actor) {
            return Ok(Value::None);
        }
        let result = self.execute_function_body(
            actor,
            actor_class,
            function,
            arguments,
            instance,
            actions,
            depth,
            output_arguments,
            &info,
        );
        if singular {
            self.singular_actors.remove(&actor);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_function_body(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        function: &ResolvedObject,
        arguments: &[Value],
        instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
        depth: usize,
        output_arguments: Option<&mut Vec<Value>>,
        info: &FunctionInfo,
    ) -> DispatchResult<Value> {
        let script = &*info.script;
        if let ScriptMetadata::Function(metadata) = &script.metadata {
            if metadata.native_index != 0 {
                let output = self.dispatch_native_call(
                    actor,
                    actor_class,
                    &function.package,
                    metadata.native_index,
                    arguments,
                    instance,
                    actions,
                    depth,
                )?;
                // Script callers only look at arguments that changed.
                if let Some(output_arguments) = output_arguments
                    && (depth == 0 || !output.outputs.is_empty())
                {
                    output_arguments.clear();
                    output_arguments.extend_from_slice(arguments);
                    for (index, value) in &output.outputs {
                        if let Some(argument) = output_arguments.get_mut(*index) {
                            *argument = value.clone();
                        }
                    }
                }
                return Ok(output.value);
            }
            if metadata.flags & FUNCTION_NATIVE != 0 {
                let summary = function.package.summary();
                let export = &summary.exports[function.export_index];
                let class = summary.object_name(export.outer).unwrap_or("<unknown>");
                let function_name = summary.name(export.object_name);
                if class.eq_ignore_ascii_case("Object")
                    && function_name.eq_ignore_ascii_case("Localize")
                {
                    let [
                        Value::String(section),
                        Value::String(key),
                        Value::String(package),
                    ] = arguments
                    else {
                        return Err(DispatchError::UnimplementedNamedNative {
                            class: class.to_owned(),
                            function: function_name.to_owned(),
                        });
                    };
                    return Ok(Value::String(self.packages.localize(package, section, key)));
                }
                if class.eq_ignore_ascii_case("Object")
                    && function_name.eq_ignore_ascii_case("GetLanguage")
                    && arguments.is_empty()
                {
                    return Ok(Value::String(
                        self.packages
                            .config_value("Engine.Engine", "Language")
                            .unwrap_or_else(|| "int".to_owned()),
                    ));
                }
                if class.eq_ignore_ascii_case("Object")
                    && function_name.eq_ignore_ascii_case("DynamicLoadObject")
                {
                    return self.dynamic_load_object(arguments);
                }
                if class.eq_ignore_ascii_case("Actor")
                    && function_name.eq_ignore_ascii_case("GetSoundDuration")
                {
                    return self.sound_duration(arguments).map(Value::Float);
                }
                if class.eq_ignore_ascii_case("Actor")
                    && function_name.eq_ignore_ascii_case("PlayOwnedSound")
                {
                    self.play_sound(
                        actor,
                        actor_class,
                        instance,
                        "PlayOwnedSound",
                        arguments,
                        actions,
                    )
                    .map_err(|message| DispatchError::UnresolvedObject { message })?;
                    return Ok(Value::None);
                }
                if class.eq_ignore_ascii_case("Pawn")
                    && function_name.eq_ignore_ascii_case("CheckValidSkinPackage")
                {
                    let [Value::String(skin_package), Value::String(mesh_name)] = arguments else {
                        return Err(DispatchError::UnimplementedNamedNative {
                            class: class.to_owned(),
                            function: function_name.to_owned(),
                        });
                    };
                    return Ok(Value::Bool(
                        skin_package_is_compatible(skin_package, mesh_name)
                            && self.packages.load(skin_package).is_ok(),
                    ));
                }
                if class.eq_ignore_ascii_case("Actor")
                    && let Some(value) = self.music_native(actor, function_name, arguments, actions)
                {
                    return value;
                }
                if class.eq_ignore_ascii_case("Decal")
                    && function_name.eq_ignore_ascii_case("AttachDecal")
                {
                    return self
                        .attach_decal_native(actor, actor_class, instance, arguments, actions)
                        .map_err(|message| DispatchError::UnresolvedObject { message });
                }
                if class.eq_ignore_ascii_case("Decal")
                    && function_name.eq_ignore_ascii_case("DetachDecal")
                    && arguments.is_empty()
                {
                    self.detach_decal_native(actor);
                    return Ok(Value::None);
                }
                if class.eq_ignore_ascii_case("PlayerPawn")
                    && function_name.eq_ignore_ascii_case("ClientTravel")
                    && self.player_actor == Some(actor)
                {
                    self.send_pre_client_travel(actor, instance, actions, depth)?;
                }
                if class.eq_ignore_ascii_case("LevelInfo")
                    && function_name.eq_ignore_ascii_case("GetLocalURL")
                    && arguments.is_empty()
                {
                    return Ok(Value::String(self.local_url()));
                }
                if function_name.eq_ignore_ascii_case("ConsoleCommand")
                    && ["Actor", "PlayerPawn", "Console"]
                        .iter()
                        .any(|name| class.eq_ignore_ascii_case(name))
                    && let [Value::String(command)] = arguments
                    && command.trim().eq_ignore_ascii_case("SavePActors")
                {
                    // The record is taken here rather than by the host, so it
                    // holds the level as it is when the command runs.
                    let held = self.instances.insert(actor, std::mem::take(instance));
                    let saved = self.save_persistent_actors();
                    *instance = self.instances.remove(&actor).unwrap_or_default();
                    if let Some(held) = held {
                        self.instances.insert(actor, held);
                    }
                    if let Err(error) = saved {
                        actions.push(ActorAction::DeferredCall {
                            actor,
                            message: format!("SavePActors: {error}"),
                        });
                    }
                    return Ok(if class.eq_ignore_ascii_case("Console") {
                        Value::Bool(true)
                    } else {
                        Value::String(String::new())
                    });
                }
                if let Some(value) = named_native(
                    &mut self.state_frames,
                    actor,
                    class,
                    function_name,
                    arguments,
                    actions,
                    self.console_command_host.as_deref_mut(),
                ) {
                    return Ok(value);
                }
                return Err(DispatchError::UnimplementedNamedNative {
                    class: class.to_owned(),
                    function: function_name.to_owned(),
                });
            }
        }

        let (template, argument_bindings) = match info.template.get() {
            Some(template) => template,
            None => {
                let mut frame = Frame::new(&script.bytecode);
                self.bind_struct_members(function, &script.bytecode, &mut frame)?;
                // Core.dll's UObject::CallFunction zero-fills the new frame
                // before it evaluates the arguments, so an omitted optional
                // parameter keeps the zero value of its declared type.
                self.bind_frame_zero_values(
                    &function.package,
                    script.export_index,
                    &script.bytecode,
                    &mut frame,
                )?;
                let bindings = self.argument_bindings(&function.package, script)?;
                info.template
                    .get_or_init(|| (frame.into_template(), bindings))
            }
        };
        let mut frame = Frame::from_template(&script.bytecode, template);
        for &(field, argument, _) in argument_bindings.iter() {
            if let Some(value) = arguments.get(argument)
                && !matches!(value, Value::None)
            {
                frame.set_local(field, value.clone());
            }
        }
        let result = frame
            .execute_hosted(|request| {
                let result = match request {
                    FrameRequest::Call {
                        receiver,
                        function: call,
                        arguments,
                    } => self
                        .dispatch_context_call(
                            actor,
                            actor_class,
                            receiver,
                            &function.package,
                            call,
                            &arguments,
                            instance,
                            actions,
                            depth + 1,
                        )
                        .map(CallOutput::into_response),
                    FrameRequest::CallIterator {
                        receiver,
                        function: call,
                        arguments,
                    } => self
                        .dispatch_iterator_call(
                            actor,
                            receiver,
                            &function.package,
                            call,
                            &arguments,
                            instance,
                        )
                        .map(FrameResponse::Iterator),
                    FrameRequest::DynamicCast { class, value } => self
                        .dynamic_cast(actor_class, &function.package, class, value)
                        .map(FrameResponse::Value),
                    FrameRequest::MetaCast { class, value } => self
                        .meta_cast(&function.package, class, value)
                        .map(FrameResponse::Value),
                    FrameRequest::New { class } => {
                        self.construct_object(&class).map(FrameResponse::Value)
                    }
                    FrameRequest::ObjectToString { value } => self
                        .object_to_string(actor, value)
                        .map(FrameResponse::Value),
                    FrameRequest::NameToString { value } => runtime_name(&function.package, &value)
                        .map(Value::String)
                        .map(FrameResponse::Value)
                        .map_err(|message| DispatchError::UnresolvedObject { message }),
                    FrameRequest::ResolveObject { reference } => self
                        .object_reference_value(&function.package, reference)
                        .map(FrameResponse::Value),
                    FrameRequest::GetInstance { receiver, field } => self
                        .context_field_value(actor, receiver, &function.package, field, instance)
                        .map(FrameResponse::Value),
                    FrameRequest::GetDefault { receiver, field } => self
                        .context_default_field_value(
                            actor_class,
                            receiver,
                            &function.package,
                            field,
                        )
                        .map(FrameResponse::Value),
                    FrameRequest::SetInstance {
                        receiver,
                        field,
                        value,
                    } => self
                        .set_context_field(
                            actor,
                            receiver,
                            &function.package,
                            field,
                            value,
                            instance,
                            actions,
                        )
                        .map(|()| FrameResponse::Value(Value::None)),
                    FrameRequest::SetDefault {
                        receiver,
                        field,
                        value,
                    } => self
                        .set_context_default_field(
                            actor,
                            actor_class,
                            receiver,
                            &function.package,
                            field,
                            value,
                        )
                        .map(|()| FrameResponse::Value(Value::None)),
                };
                result.map_err(|error| error.to_string())
            })
            .map_err(DispatchError::from);
        // Script callers only look at arguments that changed.
        if let Some(output_arguments) = output_arguments
            && (depth == 0 || argument_bindings.iter().any(|binding| binding.2))
        {
            copy_output_arguments(arguments, argument_bindings, &frame, output_arguments);
        }
        result
    }

    pub(super) fn script(&mut self, object: &ResolvedObject) -> DispatchResult<Arc<ScriptExport>> {
        let id = object_id(&object.package, object.export_index);
        if let Some(script) = self.scripts.get(&id) {
            return Ok(Arc::clone(script));
        }
        let script = Arc::new(ScriptExport::decode(&object.package, object.export_index)?);
        self.scripts.insert(id, Arc::clone(&script));
        Ok(script)
    }
}

fn is_unsupported_scene_property(name: &str) -> bool {
    ["bLensFlare", "LightPeriod", "LightPhase", "LODBias"]
        .iter()
        .any(|property| name.eq_ignore_ascii_case(property))
}

impl ScriptRuntime {
    /// Sends the player `PreClientTravel` ahead of a travel. HP2's native
    /// `APlayerPawn::execClientTravel` (`Engine.dll` `0x10414890`) calls it
    /// when the pawn has a `Player`, and `GameInfo.ProcessServerTravel` calls
    /// it on the local player before a `ServerTravel`. `current_actor` and
    /// `current_instance` are the frame that asked for the travel.
    pub(super) fn send_pre_client_travel(
        &mut self,
        current_actor: usize,
        current_instance: &mut InstanceState,
        actions: &mut Vec<ActorAction>,
        depth: usize,
    ) -> DispatchResult<()> {
        let Some(player) = self.player_actor else {
            return Ok(());
        };
        let Some(class) = self.actor_classes.get(&player).cloned() else {
            return Ok(());
        };
        let lookup = self.resolved_object(&class)?;
        let Some(function) = self.find_function(lookup, "PreClientTravel", 0)? else {
            return Ok(());
        };
        let class = self.resolved_object(&class)?;
        if player == current_actor {
            self.execute_function(
                player,
                &class,
                &function,
                &[],
                current_instance,
                actions,
                depth + 1,
            )?;
            return Ok(());
        }
        let mut instance = self
            .instances
            .remove(&player)
            .ok_or(DispatchError::ActiveActorContext { actor: player })?;
        let result = self.execute_function(
            player,
            &class,
            &function,
            &[],
            &mut instance,
            actions,
            depth + 1,
        );
        self.instances.insert(player, instance);
        result.map(|_| ())
    }
}

pub(super) fn named_native(
    state_frames: &mut HashMap<usize, StateFrame>,
    actor: usize,
    class: &str,
    function: &str,
    arguments: &[Value],
    actions: &mut Vec<ActorAction>,
    console_command_host: Option<&mut (dyn ConsoleCommandHost + '_)>,
) -> Option<Value> {
    if class.eq_ignore_ascii_case("PlayerPawn")
        && function.eq_ignore_ascii_case("ClientTravel")
        && let [
            Value::String(url),
            Value::Byte(travel_type),
            Value::Bool(transfer_items),
        ] = arguments
    {
        actions.push(ActorAction::ClientTravel {
            actor,
            url: url.clone(),
            travel_type: *travel_type,
            transfer_items: *transfer_items,
        });
        return Some(Value::None);
    }
    if (class.eq_ignore_ascii_case("Actor")
        || class.eq_ignore_ascii_case("PlayerPawn")
        || class.eq_ignore_ascii_case("Console"))
        && function.eq_ignore_ascii_case("ConsoleCommand")
        && let [Value::String(command)] = arguments
        && let Some(console_command_host) = console_command_host
    {
        let response = console_command_host.console_command(actor, class, command);
        return Some(if class.eq_ignore_ascii_case("Console") {
            Value::Bool(response.handled)
        } else {
            Value::String(response.output)
        });
    }
    if class.eq_ignore_ascii_case("PlayerPawn")
        && function.eq_ignore_ascii_case("GetPlayerNetworkAddress")
        && arguments.is_empty()
    {
        // ponytail: OpenHP1 is a local-only host; surface an address when a
        // network host is introduced.
        return Some(Value::String(String::new()));
    }
    // HP2 `Object.Normalize` (Core.dll 0x1013f790) wraps each axis into
    // -32768..=32767.
    if class.eq_ignore_ascii_case("Object")
        && function.eq_ignore_ascii_case("Normalize")
        && let [Value::Rotator(rotation)] = arguments
    {
        return Some(Value::Rotator(rotation.map(|axis| {
            let axis = axis & 0xffff;
            if axis > 0x7fff { axis - 0x10000 } else { axis }
        })));
    }
    if class.eq_ignore_ascii_case("Pawn")
        && function.eq_ignore_ascii_case("StopWaiting")
        && arguments.is_empty()
    {
        if let Some(StateFrame {
            latent: LatentAction::Sleep(remaining),
            ..
        }) = state_frames.get_mut(&actor)
        {
            *remaining = 0.0;
        }
        return Some(Value::None);
    }
    None
}

impl ScriptRuntime {
    /// HP2's `Actor.PlayMusic`, `StopMusic`, and `StopAllMusic`. `Engine.dll`
    /// forwards them to the audio subsystem; see `docs/audio.md`.
    pub(super) fn music_native(
        &mut self,
        actor: usize,
        function: &str,
        arguments: &[Value],
        actions: &mut Vec<ActorAction>,
    ) -> Option<DispatchResult<Value>> {
        let invalid = || {
            Some(Err(DispatchError::UnimplementedNamedNative {
                class: "Actor".to_owned(),
                function: function.to_owned(),
            }))
        };
        if function.eq_ignore_ascii_case("PlayMusic") {
            let [Value::String(song), Value::Float(fade_in)] = arguments else {
                return invalid();
            };
            let Some(path) = self.packages.music_path(song) else {
                return Some(Ok(Value::Int(0)));
            };
            self.music_handle = self.music_handle.checked_add(1).unwrap_or(1);
            actions.push(ActorAction::PlayMusic {
                actor,
                handle: self.music_handle,
                path,
                fade_in: *fade_in,
            });
            return Some(Ok(Value::Int(self.music_handle)));
        }
        if function.eq_ignore_ascii_case("StopMusic") {
            let [Value::Int(handle), Value::Float(fade_out)] = arguments else {
                return invalid();
            };
            actions.push(ActorAction::StopMusic {
                actor,
                handle: *handle,
                fade_out: *fade_out,
            });
            return Some(Ok(Value::None));
        }
        if function.eq_ignore_ascii_case("StopAllMusic") {
            let [Value::Float(fade_out)] = arguments else {
                return invalid();
            };
            actions.push(ActorAction::StopAllMusic {
                actor,
                fade_out: *fade_out,
            });
            return Some(Ok(Value::None));
        }
        None
    }

    fn attach_decal_native(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        instance: &mut InstanceState,
        arguments: &[Value],
        actions: &mut Vec<ActorAction>,
    ) -> std::result::Result<Value, String> {
        let [Value::Float(trace_distance), Value::Vector(decal_direction)] = arguments else {
            return Err(format!(
                "AttachDecal expects a trace distance and decal direction, found {}",
                arguments
                    .iter()
                    .map(Value::kind)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        let Some(collision) = self.collision.clone() else {
            return Ok(Value::Object(0));
        };
        if self.level_package.is_none() {
            return Ok(Value::Object(0));
        }
        let Some(texture) = self.actor_object(actor_class, instance, "Texture")? else {
            actions.push(ActorAction::Log {
                actor,
                message: "AttachDecal: No Texture".to_owned(),
                tag: None,
            });
            return Ok(Value::Object(0));
        };
        let mut multi_decal_level =
            match self.required_actor_property(actor_class, instance, "MultiDecalLevel")? {
                StoredValue::Value(Value::Int(value)) => value,
                value => return Err(format!("actor property MultiDecalLevel is {value:?}")),
            };
        if multi_decal_level > 4 {
            multi_decal_level = 4;
            self.set_actor_value(
                actor_class,
                instance,
                "MultiDecalLevel",
                Value::Int(multi_decal_level),
            )?;
        }
        let location = Vec3::from_array(self.actor_vector(actor_class, instance, "Location")?);
        let rotation = self.actor_rotator(actor_class, instance, "Rotation")?;
        let draw_scale = match self.required_actor_property(actor_class, instance, "DrawScale")? {
            StoredValue::Value(Value::Float(value)) if value.is_finite() => value,
            value => return Err(format!("actor property DrawScale is {value:?}")),
        };
        if !trace_distance.is_finite()
            || !Vec3::from_array(*decal_direction).is_finite()
            || !location.is_finite()
        {
            return Err("AttachDecal arguments are not finite".to_owned());
        }

        let forward = Vec3::from_array(crate::rotator_axes(rotation)[0]);
        let trace_end = location - forward * *trace_distance;
        let Some(hit) = collision.line_trace(location, trace_end) else {
            return Ok(Value::Object(0));
        };
        let Some(surface_hit) = collision.surface_hit(hit.node) else {
            return Ok(Value::Object(0));
        };
        let Some(base_surface) = collision.surface_geometry(surface_hit.surface) else {
            return Ok(Value::Object(0));
        };
        if base_surface
            .poly_flags
            .contains(PolyFlags::from_bits(0x600))
        {
            return Ok(Value::Object(0));
        }
        let normal = base_surface.normal.normalize_or_zero();
        if normal == Vec3::ZERO {
            return Ok(Value::Object(0));
        }
        let center = project_to_plane(location, base_surface.base, normal);
        let random_direction = Vec3::from_array(*decal_direction) == Vec3::ZERO;
        let direction = if random_direction {
            random_unit_vector(&mut self.random_state)
        } else {
            Vec3::from_array(*decal_direction)
        };
        let Some((first_axis, second_axis)) = decal_basis(normal, direction, !random_direction)
        else {
            return Ok(Value::Object(0));
        };
        let half_size =
            (draw_scale * draw_scale * self.texture_u_size(&texture)?.powi(2) * 0.5).sqrt();
        let corners = [
            center + first_axis * half_size,
            center + second_axis * half_size,
            center - first_axis * half_size,
            center - second_axis * half_size,
        ];
        let runtime_texture = RuntimeObject {
            package: Arc::clone(&texture.package),
            export_index: texture.export_index,
        };
        self.attach_decal_to_surface(
            actor,
            runtime_texture.clone(),
            &collision,
            base_surface,
            corners,
        );

        if multi_decal_level > 0 {
            for probe in decal_probe_points(corners, multi_decal_level) {
                let Some(neighbor_hit) =
                    collision.line_trace(probe - normal * 50.0, probe + normal * 50.0)
                else {
                    continue;
                };
                let Some(neighbor_hit) = collision.surface_hit(neighbor_hit.node) else {
                    continue;
                };
                if self.decal_surface_lists[&actor].contains(&neighbor_hit.surface) {
                    continue;
                }
                let Some(neighbor) = collision.surface_geometry(neighbor_hit.surface) else {
                    continue;
                };
                let neighbor_normal = neighbor.normal.normalize_or_zero();
                if !decal_neighbor_allowed(normal, neighbor_normal, neighbor.poly_flags) {
                    continue;
                }
                let warped =
                    corners.map(|corner| project_to_plane(corner, neighbor.base, neighbor_normal));
                self.attach_decal_to_surface(
                    actor,
                    runtime_texture.clone(),
                    &collision,
                    neighbor,
                    warped,
                );
            }
        }
        self.surface_texture_value(surface_hit.texture)
    }

    fn attach_decal_to_surface(
        &mut self,
        actor: usize,
        texture: RuntimeObject,
        collision: &BspCollision,
        surface: openhp1_physics::SurfaceGeometry,
        corners: [Vec3; 4],
    ) {
        let attachments = self
            .bsp_decal_attachments
            .entry(surface.surface)
            .or_default();
        let attachment = BspDecalAttachment {
            actor,
            texture,
            surface: surface.surface,
            corners: corners.map(|corner| (corner - surface.base).to_array()),
            saved_nodes: collision.clipped_surface_nodes(surface.surface, corners),
        };
        if let Some(index) = attachments
            .iter()
            .position(|current| current.texture == attachment.texture)
        {
            attachments.insert(index, attachment);
        } else {
            attachments.push(attachment);
        }
        self.decal_surface_lists
            .entry(actor)
            .or_default()
            .push(surface.surface);
    }

    fn detach_decal_native(&mut self, actor: usize) {
        while let Some(surface) = self.decal_surface_lists.get_mut(&actor).and_then(Vec::pop) {
            let remove_surface =
                self.bsp_decal_attachments
                    .get_mut(&surface)
                    .is_some_and(|attachments| {
                        attachments.retain(|attachment| attachment.actor != actor);
                        attachments.is_empty()
                    });
            if remove_surface {
                self.bsp_decal_attachments.remove(&surface);
            }
        }
        self.decal_surface_lists.remove(&actor);
    }

    fn texture_u_size(&mut self, texture: &ObjectId) -> std::result::Result<f32, String> {
        let texture = self
            .resolved_object(texture)
            .map_err(|error| error.to_string())?;
        let export = texture
            .package
            .summary()
            .exports
            .get(texture.export_index)
            .ok_or_else(|| format!("texture export {} is missing", texture.export_index))?;
        let mut reader = texture
            .package
            .export_reader(texture.export_index)
            .map_err(|error| error.to_string())?;
        reader
            .read_object_stack(export.object_flags)
            .map_err(|error| error.to_string())?;
        while let Some(property) = reader.next_property().map_err(|error| error.to_string())? {
            if reader
                .summary()
                .name(property.name)
                .eq_ignore_ascii_case("USize")
                && property.kind == PropertyKind::Int
            {
                return reader
                    .property_reader(&property)
                    .read_u32()
                    .map(|value| value as f32)
                    .map_err(|error| error.to_string());
            }
        }
        Err("decal texture has no USize".to_owned())
    }

    fn surface_texture_value(
        &mut self,
        texture: ObjectReference,
    ) -> std::result::Result<Value, String> {
        let Some(level_package) = self.level_package.clone() else {
            return Ok(Value::Object(0));
        };
        let package = self
            .packages
            .load_path(Path::new(level_package.as_ref()))
            .map_err(|error| error.to_string())?;
        let Some(texture) = self
            .packages
            .resolve(&package, texture)
            .map_err(|error| error.to_string())?
        else {
            return Ok(Value::Object(0));
        };
        self.object_handle(object_id(&texture.package, texture.export_index))
            .map(Value::Object)
            .map_err(|error| error.to_string())
    }
}

fn project_to_plane(point: Vec3, base: Vec3, normal: Vec3) -> Vec3 {
    point - normal * (point - base).dot(normal)
}

fn decal_basis(normal: Vec3, direction: Vec3, provided: bool) -> Option<(Vec3, Vec3)> {
    let projected = (direction - normal * direction.dot(normal)).normalize_or_zero();
    if projected == Vec3::ZERO {
        return None;
    }
    let perpendicular = projected.cross(normal).normalize_or_zero();
    if perpendicular == Vec3::ZERO {
        return None;
    }
    let axes = if provided {
        (projected + perpendicular, projected - perpendicular)
    } else {
        (projected, perpendicular)
    };
    Some(axes)
}

fn decal_probe_points(corners: [Vec3; 4], level: i32) -> Vec<Vec3> {
    if level <= 0 {
        return Vec::new();
    }
    let level = level.min(4) as usize;
    let across = corners[3] - corners[0];
    let down = corners[1] - corners[0];
    (0..level)
        .flat_map(|row| {
            (0..level).map(move |column| {
                corners[0]
                    + across * ((column + 1) as f32 / level as f32)
                    + down * ((row + 1) as f32 / level as f32)
            })
        })
        .collect()
}

fn decal_neighbor_allowed(base: Vec3, neighbor: Vec3, flags: PolyFlags) -> bool {
    neighbor != Vec3::ZERO
        && !flags.contains(PolyFlags::from_bits(0x600))
        && base.dot(neighbor).abs() > 0.7
}

fn skin_package_is_compatible(skin_package: &str, mesh_name: &str) -> bool {
    let skin_package = skin_package.to_ascii_lowercase();
    let mesh_name = mesh_name.to_ascii_lowercase();
    if skin_package.is_empty()
        || mesh_name.is_empty()
        || !skin_package.contains("skins")
        || matches!(skin_package.as_str(), "unrealshare" | "botpack" | "skins")
    {
        return false;
    }
    skin_package.contains(&format!("{mesh_name}skins"))
}

/// Whether a function is script whose whole body is `return;`, which the
/// compiler emits for an empty one. Version 61 encodes `Return` without the
/// value expression, so its functions never match.
pub(super) fn is_empty_function(script: &ScriptExport) -> bool {
    let ScriptMetadata::Function(metadata) = &script.metadata else {
        return false;
    };
    let version = script.bytecode.version;
    metadata.native_index == 0
        && metadata.flags & FUNCTION_NATIVE == 0
        && version > 61
        && matches!(
            script.bytecode.bytes[..],
            [first, second]
                if Opcode::decode(first, version) == Opcode::Return
                    && Opcode::decode(second, version) == Opcode::Nothing
        )
}

/// Whether a value means the same in every package and on every receiver, so
/// that `concrete_self_value` and `portable_call_value` leave it unchanged.
fn plain(value: &Value) -> bool {
    !matches!(
        value,
        Value::Object(-1) | Value::Name(_) | Value::Array(_) | Value::Struct(_)
    )
}

fn concrete_self_value(value: &Value, self_handle: i32) -> Value {
    match value {
        Value::Object(-1) => Value::Object(self_handle),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| concrete_self_value(value, self_handle))
                .collect(),
        ),
        Value::Struct(values) => Value::Struct(
            values
                .iter()
                .map(|(name, value)| (name.clone(), concrete_self_value(value, self_handle)))
                .collect(),
        ),
        value => value.clone(),
    }
}

pub(super) fn portable_call_value(
    source: &Package,
    value: &Value,
) -> std::result::Result<Value, String> {
    Ok(match value {
        Value::Name(_) => Value::NameText(runtime_name(source, value)?),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| portable_call_value(source, value))
                .collect::<std::result::Result<_, _>>()?,
        ),
        Value::Struct(values) => Value::Struct(
            values
                .iter()
                .map(|(name, value)| {
                    portable_call_value(source, value).map(|value| (name.clone(), value))
                })
                .collect::<std::result::Result<_, _>>()?,
        ),
        value => value.clone(),
    })
}

fn portable_call_arguments<'a>(
    source: &Arc<Package>,
    target: &Arc<Package>,
    arguments: &'a [Value],
) -> std::result::Result<std::borrow::Cow<'a, [Value]>, String> {
    if Arc::ptr_eq(source, target)
        || arguments.iter().all(plain)
        || source.summary().source == target.summary().source
    {
        return Ok(std::borrow::Cow::Borrowed(arguments));
    }
    arguments
        .iter()
        .map(|value| portable_call_value(source, value))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map(std::borrow::Cow::Owned)
}

fn copy_output_arguments(
    arguments: &[Value],
    bindings: &[(i32, usize, bool)],
    frame: &Frame<'_>,
    output_arguments: &mut Vec<Value>,
) {
    output_arguments.clear();
    output_arguments.extend_from_slice(arguments);
    for &(field, argument, output) in bindings {
        if !output {
            continue;
        }
        if let Some(value) = frame.local(field)
            && let Some(output) = output_arguments.get_mut(argument)
        {
            *output = value.clone();
        }
    }
}

fn copy_native_output_arguments(
    index: u16,
    arguments: &[Value],
    output_arguments: &mut Vec<Value>,
) -> std::result::Result<(), String> {
    output_arguments.clear();
    output_arguments.extend_from_slice(arguments);
    let [Value::Rotator(rotation), _, _, _] = arguments else {
        return Err(format!(
            "GetAxes expects a rotator and three vectors, found {}",
            arguments
                .iter()
                .map(Value::kind)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    };
    let mut axes = crate::rotator_axes(*rotation);
    if index == 0xe6 {
        axes = [
            [axes[0][0], axes[1][0], axes[2][0]],
            [axes[0][1], axes[1][1], axes[2][1]],
            [axes[0][2], axes[1][2], axes[2][2]],
        ];
    }
    for (output, axis) in output_arguments[1..].iter_mut().zip(axes) {
        *output = Value::Vector(axis);
    }
    Ok(())
}

fn closest_trace_hit(
    actor: Option<(f32, usize, Vec3)>,
    bsp: Option<(f32, Vec3)>,
) -> Option<(f32, Option<usize>, Vec3)> {
    match (actor, bsp) {
        (Some((fraction, actor, normal)), Some((bsp_fraction, _))) if fraction < bsp_fraction => {
            Some((fraction, Some(actor), normal))
        }
        (_, Some((fraction, normal))) => Some((fraction, None, normal)),
        (Some((fraction, actor, normal)), None) => Some((fraction, Some(actor), normal)),
        (None, None) => None,
    }
}

pub(super) fn local_fields(bytecode: &Bytecode) -> impl Iterator<Item = i32> + '_ {
    fields(bytecode, 0x00)
}

pub(super) fn fields(bytecode: &Bytecode, opcode: u8) -> impl Iterator<Item = i32> + '_ {
    bytecode
        .tokens
        .iter()
        .filter(move |token| token.opcode == opcode)
        .filter_map(|token| {
            bytecode
                .bytes
                .get(token.offset + 1..token.offset + 5)
                .and_then(|bytes| bytes.try_into().ok())
                .map(i32::from_le_bytes)
        })
}

fn wav_duration(data: &[u8]) -> std::result::Result<f32, String> {
    if data.get(..4) != Some(b"RIFF") || data.get(8..12) != Some(b"WAVE") || data.len() < 12 {
        return Err("sound data is not a RIFF/WAVE stream".to_owned());
    }
    let mut offset = 12;
    let mut bytes_per_second = None;
    let mut data_size = None;
    while offset + 8 <= data.len() {
        let chunk = &data[offset..offset + 4];
        let size = u32::from_le_bytes(data[offset + 4..offset + 8].try_into().unwrap()) as usize;
        offset += 8;
        let Some(payload) = data.get(offset..offset.saturating_add(size)) else {
            return Err("WAV chunk exceeds sound data".to_owned());
        };
        if chunk == b"fmt " && payload.len() >= 12 {
            bytes_per_second = Some(u32::from_le_bytes(payload[8..12].try_into().unwrap()) as f32);
        } else if chunk == b"data" {
            data_size = Some(size as f32);
        }
        offset = offset.saturating_add(size).saturating_add(size & 1);
    }
    match (data_size, bytes_per_second) {
        (Some(size), Some(rate)) if rate > 0.0 => Ok(size / rate),
        _ => Err("WAV sound is missing its format or data chunk".to_owned()),
    }
}

/// Sums MPEG audio frames for `GetSoundDuration`. HP1 `mp2` sound data uses
/// Layer II in the English release and Layer I in localized dialogue such as
/// the Dutch `AllDialog`; both are counted from their frame headers.
fn mpeg_duration(data: &[u8]) -> std::result::Result<f32, String> {
    const MPEG1_LAYER_ONE_BITRATES: [u32; 16] = [
        0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 0,
    ];
    const MPEG2_LAYER_ONE_BITRATES: [u32; 16] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256, 0,
    ];
    const MPEG1_LAYER_TWO_BITRATES: [u32; 16] = [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 0,
    ];
    const MPEG2_LAYER_TWO_BITRATES: [u32; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];
    const SAMPLE_RATES: [u32; 3] = [44_100, 48_000, 32_000];
    // Layer bits: 3 is Layer I, 2 is Layer II.
    const LAYER_ONE: u32 = 3;
    const LAYER_TWO: u32 = 2;

    let mut offset = 0;
    let mut duration = 0.0;
    let mut frames = 0;
    while offset + 4 <= data.len() {
        let header = u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap());
        let version = (header >> 19) & 0x3;
        let layer = (header >> 17) & 0x3;
        let bitrate_index = ((header >> 12) & 0xf) as usize;
        let sample_rate_index = ((header >> 10) & 0x3) as usize;
        if header >> 21 != 0x7ff
            || version == 1
            || (layer != LAYER_ONE && layer != LAYER_TWO)
            || sample_rate_index == 3
            || bitrate_index == 0
            || bitrate_index == 15
        {
            offset += 1;
            continue;
        }
        let bitrates = match (version, layer) {
            (3, LAYER_ONE) => &MPEG1_LAYER_ONE_BITRATES,
            (_, LAYER_ONE) => &MPEG2_LAYER_ONE_BITRATES,
            (3, _) => &MPEG1_LAYER_TWO_BITRATES,
            _ => &MPEG2_LAYER_TWO_BITRATES,
        };
        let bitrate = bitrates[bitrate_index] * 1_000;
        let divisor = match version {
            3 => 1,
            2 => 2,
            0 => 4,
            _ => unreachable!(),
        };
        let sample_rate = SAMPLE_RATES[sample_rate_index] / divisor;
        let padding = (header >> 9) & 1;
        let (frame_size, samples) = if layer == LAYER_ONE {
            (((12 * bitrate / sample_rate + padding) * 4) as usize, 384.0)
        } else {
            ((144 * bitrate / sample_rate + padding) as usize, 1_152.0)
        };
        if frame_size < 4 || offset + frame_size > data.len() {
            break;
        }
        duration += samples / sample_rate as f32;
        frames += 1;
        offset += frame_size;
    }
    (frames > 0)
        .then_some(duration)
        .ok_or_else(|| "MP2 sound has no complete Layer I or Layer II frames".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openhp1_script::FunctionMetadata;

    #[test]
    fn self_is_concrete_for_call_arguments_and_object_comparisons() {
        let value = Value::Array(vec![Value::Object(-1), Value::Object(7)]);
        assert_eq!(
            concrete_self_value(&value, 42),
            Value::Array(vec![Value::Object(42), Value::Object(7)])
        );
        assert_eq!(
            crate::world::native::scalar_native(
                0x77,
                &[
                    Value::Object(42),
                    concrete_self_value(&Value::Object(-1), 42),
                ],
            ),
            Ok(Value::Bool(false))
        );
    }

    #[test]
    fn identifies_scene_properties_that_runtime_does_not_project() {
        assert!(!is_unsupported_scene_property("MultiSkins"));
        assert!(!is_unsupported_scene_property("Texture"));
        assert!(!is_unsupported_scene_property("LightHue"));
        assert!(!is_unsupported_scene_property("LightRadius"));
        assert!(!is_unsupported_scene_property("bUnlit"));
        assert!(!is_unsupported_scene_property("bMeshEnviroMap"));
        assert!(!is_unsupported_scene_property("Fatness"));
        assert!(!is_unsupported_scene_property("DrawScale"));
        assert!(!is_unsupported_scene_property("Style"));
        assert!(!is_unsupported_scene_property("AmbientGlow"));
        assert!(!is_unsupported_scene_property("ScaleGlow"));
        assert!(!is_unsupported_scene_property("Skin"));
        assert!(!is_unsupported_scene_property("SkelAnim"));
        assert!(!is_unsupported_scene_property("Opacity"));
        assert!(!is_unsupported_scene_property("Mesh"));
        assert!(!is_unsupported_scene_property("DrawType"));
        assert!(!is_unsupported_scene_property("Velocity"));
    }

    #[test]
    fn validates_mesh_specific_skin_package_names() {
        assert!(skin_package_is_compatible("CommandoSkins", "commando"));
        assert!(!skin_package_is_compatible("SoldierSkins", "commando"));
        assert!(!skin_package_is_compatible("Botpack", "commando"));
    }

    #[test]
    fn effective_display_assignments_suppress_defaults_and_emit_typed_actions() {
        let object = ObjectId {
            package: Arc::from("Engine.u"),
            export_index: 42,
        };
        let runtime_object = RuntimeObject {
            package: Arc::from("Engine.u"),
            export_index: 42,
        };
        let float_default = StoredValue::Value(Value::Float(1.0));
        assert_eq!(
            object::effective_assignment(
                7,
                "ScaleGlow",
                None,
                Some(&float_default),
                None,
                &float_default,
            ),
            (false, None),
        );
        let object_default = StoredValue::Object(None);
        assert_eq!(
            object::effective_assignment(
                7,
                "Skin",
                None,
                None,
                Some(&object_default),
                &object_default,
            ),
            (false, None),
        );

        let skin = StoredValue::Object(Some(object.clone()));
        assert_eq!(
            object::effective_assignment(
                7,
                "ScaleGlow",
                None,
                Some(&float_default),
                None,
                &StoredValue::Value(Value::Float(2.0)),
            ),
            (
                true,
                Some(ActorAction::SetScaleGlow {
                    actor: 7,
                    scale_glow: 2.0,
                }),
            ),
        );
        assert_eq!(
            object::effective_assignment(7, "Skin", None, None, Some(&object_default), &skin,),
            (
                true,
                Some(ActorAction::SetSkin {
                    actor: 7,
                    skin: Some(runtime_object.clone()),
                }),
            ),
        );
        assert_eq!(
            object::effective_assignment(7, "Texture", None, None, Some(&object_default), &skin),
            (
                true,
                Some(ActorAction::SetTexture {
                    actor: 7,
                    texture: Some(runtime_object.clone()),
                }),
            ),
        );
        assert_eq!(
            object::effective_assignment(7, "SkelAnim", Some(&object_default), None, None, &skin,),
            (
                true,
                Some(ActorAction::SetSkelAnim {
                    actor: 7,
                    skel_anim: Some(runtime_object),
                }),
            ),
        );
        assert_eq!(
            object::effective_assignment(
                7,
                "Opacity",
                None,
                Some(&float_default),
                None,
                &StoredValue::Value(Value::Float(0.5)),
            ),
            (
                true,
                Some(ActorAction::SetOpacity {
                    actor: 7,
                    opacity: 0.5,
                }),
            ),
        );
    }

    #[test]
    fn only_script_that_just_returns_is_an_empty_function() {
        let function = |version, bytes: &[u8], native_index, flags| ScriptExport {
            export_index: 0,
            class_name: "Function".to_owned(),
            base_field: ObjectReference::None,
            next_field: ObjectReference::None,
            script_text: ObjectReference::None,
            children: ObjectReference::None,
            friendly_name: 0,
            line: 0,
            text_position: 0,
            bytecode: Bytecode {
                version,
                raw_len: bytes.len(),
                bytes: bytes.to_vec(),
                tokens: Vec::new(),
            },
            metadata: ScriptMetadata::Function(FunctionMetadata {
                parameter_size: None,
                native_index,
                parameter_count: None,
                operator_precedence: 0,
                return_value_offset: None,
                flags,
                replication_offset: None,
            }),
        };
        let empty = [0x04, 0x0b];
        assert!(is_empty_function(&function(76, &empty, 0, 0)));
        assert!(is_empty_function(&function(79, &empty, 0, 0)));
        // Version 61 returns without reading a value.
        assert!(!is_empty_function(&function(61, &empty, 0, 0)));
        assert!(!is_empty_function(&function(79, &empty, 130, 0)));
        assert!(!is_empty_function(&function(
            79,
            &empty,
            0,
            FUNCTION_NATIVE
        )));
        // `return true;`
        assert!(!is_empty_function(&function(79, &[0x04, 0x27], 0, 0)));
        assert!(!is_empty_function(&function(79, &[0x0b, 0x04, 0x0b], 0, 0)));
    }

    #[test]
    fn returns_mutated_event_arguments_to_the_engine_host() {
        let bytecode = Bytecode {
            version: 76,
            raw_len: 1,
            bytes: vec![0x08],
            tokens: Vec::new(),
        };
        let mut frame = Frame::new(&bytecode);
        frame.set_local(10, Value::Vector([4.0, 5.0, 6.0]));
        frame.set_local(11, Value::Rotator([7, 8, 9]));
        let mut output = Vec::new();
        copy_output_arguments(
            &[
                Value::Object(1),
                Value::Vector([1.0, 2.0, 3.0]),
                Value::Rotator([1, 2, 3]),
            ],
            &[(10, 1, true), (11, 2, true)],
            &frame,
            &mut output,
        );
        assert_eq!(
            output,
            [
                Value::Object(1),
                Value::Vector([4.0, 5.0, 6.0]),
                Value::Rotator([7, 8, 9]),
            ]
        );
    }

    #[test]
    fn effective_light_brightness_assignments_emit_typed_actions() {
        assert!(!is_unsupported_scene_property("LightBrightness"));
        assert_eq!(
            object::effective_assignment(
                7,
                "LightBrightness",
                Some(&StoredValue::Value(Value::Byte(0))),
                None,
                None,
                &StoredValue::Value(Value::Byte(64)),
            ),
            (
                true,
                Some(ActorAction::SetLightBrightness {
                    actor: 7,
                    light_brightness: 64,
                }),
            ),
        );
    }

    #[test]
    fn effective_light_type_assignments_emit_typed_actions() {
        assert!(!is_unsupported_scene_property("LightType"));
        assert_eq!(
            object::effective_assignment(
                7,
                "LightType",
                Some(&StoredValue::Value(Value::Byte(4))),
                None,
                None,
                &StoredValue::Value(Value::Byte(0)),
            ),
            (
                true,
                Some(ActorAction::SetLightType {
                    actor: 7,
                    light_type: 0,
                }),
            ),
        );
    }

    #[test]
    fn trace_returns_the_closest_actor_or_bsp_hit() {
        let normal = Vec3::Z;
        assert_eq!(
            closest_trace_hit(Some((0.25, 7, normal)), Some((0.75, Vec3::X))),
            Some((0.25, Some(7), normal))
        );
        assert_eq!(
            closest_trace_hit(Some((0.75, 7, normal)), Some((0.25, Vec3::X))),
            Some((0.25, None, Vec3::X))
        );
    }

    #[test]
    fn reads_wav_duration_from_byte_rate_and_data_size() {
        let mut wav = b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\x04\0\0\0\0\0\0\0".to_vec();
        assert_eq!(wav_duration(&wav).unwrap(), 4.0 / 8_000.0);
        wav[0] = 0;
        assert!(wav_duration(&wav).is_err());
    }

    #[test]
    fn reads_mp2_duration_from_layer_two_frames() {
        let header = (0x7ff << 21) | (3 << 19) | (2 << 17) | (1 << 16) | (8 << 12);
        let frame_size = 144 * 128_000 / 44_100;
        let mut mp2 = vec![0; frame_size * 2];
        mp2[..4].copy_from_slice(&u32::to_be_bytes(header));
        mp2[frame_size..frame_size + 4].copy_from_slice(&u32::to_be_bytes(header));
        assert!((mpeg_duration(&mp2).unwrap() - 2.0 * 1_152.0 / 44_100.0).abs() < f32::EPSILON);
    }

    #[test]
    fn reads_mp2_duration_from_layer_one_frames() {
        // The Dutch dialogue header 0xFFFF20C0: MPEG-1 Layer I, 64 kbps,
        // 44.1 kHz, mono, no CRC.
        let header = 0xffff_20c0_u32;
        let frame_size = 12 * 64_000 / 44_100 * 4;
        let padded = 0xffff_22c0_u32;
        let padded_size = (12 * 64_000 / 44_100 + 1) * 4;
        let mut mp1 = vec![0; frame_size + padded_size];
        mp1[..4].copy_from_slice(&u32::to_be_bytes(header));
        mp1[frame_size..frame_size + 4].copy_from_slice(&u32::to_be_bytes(padded));
        assert!((mpeg_duration(&mp1).unwrap() - 2.0 * 384.0 / 44_100.0).abs() < f32::EPSILON);
    }

    #[test]
    fn rejects_mp2_data_without_layer_one_or_two_frames() {
        let layer_three = (0x7ff << 21) | (3 << 19) | (1 << 17) | (1 << 16) | (9 << 12);
        let mut mp3 = vec![0; 512];
        mp3[..4].copy_from_slice(&u32::to_be_bytes(layer_three));
        assert!(mpeg_duration(&mp3).is_err());
    }
}
