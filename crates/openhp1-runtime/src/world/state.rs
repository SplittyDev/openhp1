use super::*;

/// Upper bound on `state_ignores_event`'s cache; state names built at run
/// time arrive at fresh addresses.
const STATE_IGNORE_MASK_LIMIT: usize = 16 * 1024;

impl ScriptRuntime {
    pub(super) fn set_actor_state(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        state: Option<ResolvedObject>,
        label: &str,
    ) -> DispatchResult<()> {
        let state_name = state.as_ref().map(|state| {
            state
                .package
                .summary()
                .name(state.package.summary().exports[state.export_index].object_name)
                .to_owned()
        });
        let frame = match (state, state_name.as_deref()) {
            (Some(state), Some(state_name)) => {
                Some(self.state_frame(class, state, state_name, label)?)
            }
            _ => None,
        };
        clear_state_events_on_entry(
            &mut self.disabled_events,
            actor,
            self.actor_states
                .get(&actor)
                .and_then(|state| state.as_deref()),
            state_name.as_deref(),
        );
        self.actor_states.insert(actor, state_name.clone());
        *self.state_revisions.entry(actor).or_default() += 1;
        self.pending_latent = None;

        if let Some(frame) = frame {
            self.state_frames.insert(actor, frame);
        } else {
            self.state_frames.remove(&actor);
        }
        self.failed_ticks.remove(&actor);
        self.refresh_tick_actor(actor, class)
    }

    pub(super) fn state_frame(
        &mut self,
        class: &ResolvedObject,
        state: ResolvedObject,
        state_name: &str,
        label: &str,
    ) -> DispatchResult<StateFrame> {
        let label = if label.eq_ignore_ascii_case("None") || label.is_empty() {
            "Begin"
        } else {
            label
        };
        let target = self.find_state_label(class, state_name, label)?;
        let found = target.is_some();
        let (state, target) = target.unwrap_or((state, 0));
        Ok(StateFrame {
            state: object_id(&state.package, state.export_index),
            frame: FrameSnapshot::at(target),
            latent: if found {
                LatentAction::Continue
            } else {
                LatentAction::Stop
            },
        })
    }

    pub(super) fn find_state_label(
        &mut self,
        class: &ResolvedObject,
        state_name: &str,
        label: &str,
    ) -> DispatchResult<Option<(ResolvedObject, usize)>> {
        let mut class = ResolvedObject {
            package: Arc::clone(&class.package),
            export_index: class.export_index,
        };
        for _ in 0..MAX_CALL_DEPTH {
            let summary = class.package.summary();
            if let Some(export_index) = summary.exports.iter().position(|export| {
                export.outer == ObjectReference::Export(class.export_index)
                    && summary
                        .class_name(export)
                        .is_some_and(|name| name.eq_ignore_ascii_case("State"))
                    && summary
                        .name(export.object_name)
                        .eq_ignore_ascii_case(state_name)
            }) {
                // `UObject::GotoLabel` (HP2 `Core.dll` `0x10132960`) searches
                // the state's label table, then each super state's through
                // `SuperField`: a state that `extends` another and declares no
                // code of its own runs its parent's.
                let mut state = ResolvedObject {
                    package: Arc::clone(&class.package),
                    export_index,
                };
                for _ in 0..MAX_CALL_DEPTH {
                    if let Some(target) = self.state_label(&state, label)? {
                        return Ok(Some((state, target)));
                    }
                    let base_field = self.script(&state)?.base_field;
                    match self.packages.resolve(&state.package, base_field)? {
                        Some(base) => state = base,
                        None => return Ok(None),
                    }
                }
                return Err(DispatchError::CallDepth);
            }
            let Some(base) = self.base_class(&class)? else {
                return Ok(None);
            };
            class = base;
        }
        Err(DispatchError::CallDepth)
    }

    fn state_label(
        &mut self,
        state: &ResolvedObject,
        label: &str,
    ) -> DispatchResult<Option<usize>> {
        let script = self.script(state)?;
        let ScriptMetadata::State(_) = &script.metadata else {
            return Err(DispatchError::InvalidClass {
                export_index: state.export_index,
            });
        };
        if script.bytecode.bytes.is_empty() {
            return Ok(None);
        }
        let state_name = state
            .package
            .summary()
            .name(state.package.summary().exports[state.export_index].object_name)
            .to_owned();
        let Some(offset) = script
            .bytecode
            .tokens
            .iter()
            .rev()
            .find(|token| token.depth == 0 && token.opcode == 0x0c)
            .map(|token| token.offset)
        else {
            return Ok(None);
        };
        let mut cursor = offset + 1;
        loop {
            let Some(entry) = script.bytecode.bytes.get(cursor..cursor + 8) else {
                return Err(DispatchError::InvalidStateLabelTable {
                    state: state_name,
                    offset: cursor,
                });
            };
            let name = i32::from_le_bytes(entry[..4].try_into().unwrap());
            let target = usize::try_from(u32::from_le_bytes(entry[4..].try_into().unwrap()))
                .map_err(|_| DispatchError::InvalidStateLabel {
                    state: state_name.clone(),
                    label: label.to_owned(),
                    length: script.bytecode.bytes.len(),
                })?;
            cursor += 8;
            let name = usize::try_from(name)
                .ok()
                .filter(|name| *name < state.package.summary().names.len())
                .map(|name| state.package.summary().name(name))
                .ok_or_else(|| DispatchError::MissingName {
                    package: Arc::clone(&state.package.summary().source),
                    name: format!("#{name}"),
                })?;
            if name.eq_ignore_ascii_case("None") {
                return Ok(None);
            }
            if name.eq_ignore_ascii_case(label) {
                if target >= script.bytecode.bytes.len() {
                    return Err(DispatchError::InvalidStateLabel {
                        state: state_name,
                        label: label.to_owned(),
                        length: script.bytecode.bytes.len(),
                    });
                }
                return Ok(Some(target));
            }
        }
    }

    pub(super) fn find_function(
        &mut self,
        mut class: ResolvedObject,
        name: &str,
        mut depth: usize,
    ) -> DispatchResult<Option<ResolvedObject>> {
        let lookup = FunctionLookup::new(
            object_id(&class.package, class.export_index),
            None,
            name,
            depth,
        );
        if let Some(function) = self.function_lookups.get(&lookup).cloned() {
            return function
                .as_ref()
                .map(|function| self.resolved_object(function))
                .transpose();
        }
        loop {
            if depth >= MAX_CALL_DEPTH {
                return Err(DispatchError::CallDepth);
            }
            if let Some(export_index) = class.package.summary().exports.iter().position(|export| {
                export.outer == ObjectReference::Export(class.export_index)
                    && class
                        .package
                        .summary()
                        .class_name(export)
                        .is_some_and(|class| class.eq_ignore_ascii_case("Function"))
                    && class
                        .package
                        .summary()
                        .name(export.object_name)
                        .eq_ignore_ascii_case(name)
            }) {
                let function = ResolvedObject {
                    package: class.package,
                    export_index,
                };
                self.function_lookups.insert(
                    lookup,
                    Some(object_id(&function.package, function.export_index)),
                );
                return Ok(Some(function));
            }

            let Some(base) = self.base_class(&class)? else {
                self.function_lookups.insert(lookup, None);
                return Ok(None);
            };
            class = base;
            depth += 1;
        }
    }

    pub(super) fn base_class(
        &mut self,
        class: &ResolvedObject,
    ) -> DispatchResult<Option<ResolvedObject>> {
        let id = object_id(&class.package, class.export_index);
        if let Some(base) = self.base_classes.get(&id).cloned() {
            return base.map(|base| self.resolved_object(&base)).transpose();
        }
        let metadata = self.script(class)?;
        if !matches!(metadata.metadata, ScriptMetadata::Class(_)) {
            return Err(DispatchError::InvalidClass {
                export_index: class.export_index,
            });
        }
        let base = self.packages.resolve(&class.package, metadata.base_field)?;
        self.base_classes.insert(
            id,
            base.as_ref()
                .map(|base| object_id(&base.package, base.export_index)),
        );
        Ok(base)
    }

    pub(super) fn find_actor_function(
        &mut self,
        actor: usize,
        class: ResolvedObject,
        name: &str,
        depth: usize,
    ) -> DispatchResult<Option<ResolvedObject>> {
        let state = self.actor_states.get(&actor).and_then(Clone::clone);
        let lookup = FunctionLookup::new(
            object_id(&class.package, class.export_index),
            state.as_deref(),
            name,
            depth,
        );
        if let Some(function) = self.function_lookups.get(&lookup).cloned() {
            return function
                .as_ref()
                .map(|function| self.resolved_object(function))
                .transpose();
        }
        let function = if let Some(state) = &state
            && let Some(function) = self.find_state_function(
                ResolvedObject {
                    package: Arc::clone(&class.package),
                    export_index: class.export_index,
                },
                state,
                name,
                depth,
            )? {
            Some(function)
        } else {
            self.find_function(class, name, depth)?
        };
        self.function_lookups.insert(
            lookup,
            function
                .as_ref()
                .map(|function| object_id(&function.package, function.export_index)),
        );
        Ok(function)
    }

    /// Finds `function_name` in the actor's state the way `UObject::FindFunction`
    /// does: the class's most derived state named `state_name`, then each
    /// super state through `SuperField` (an implicit override's super state is
    /// the parent class's state of that name; `state A extends B` names `B`).
    pub(super) fn find_state_function(
        &mut self,
        mut class: ResolvedObject,
        state_name: &str,
        function_name: &str,
        mut depth: usize,
    ) -> DispatchResult<Option<ResolvedObject>> {
        let mut state = loop {
            if depth >= MAX_CALL_DEPTH {
                return Err(DispatchError::CallDepth);
            }
            let summary = class.package.summary();
            if let Some(state) = summary.exports.iter().position(|export| {
                export.outer == ObjectReference::Export(class.export_index)
                    && summary
                        .class_name(export)
                        .is_some_and(|name| name.eq_ignore_ascii_case("State"))
                    && summary
                        .name(export.object_name)
                        .eq_ignore_ascii_case(state_name)
            }) {
                break ResolvedObject {
                    package: class.package,
                    export_index: state,
                };
            }
            let Some(base) = self.base_class(&class)? else {
                return Ok(None);
            };
            class = base;
            depth += 1;
        };
        for _ in 0..MAX_CALL_DEPTH {
            let summary = state.package.summary();
            if let Some(function) = summary.exports.iter().position(|export| {
                export.outer == ObjectReference::Export(state.export_index)
                    && summary
                        .class_name(export)
                        .is_some_and(|name| name.eq_ignore_ascii_case("Function"))
                    && summary
                        .name(export.object_name)
                        .eq_ignore_ascii_case(function_name)
            }) {
                return Ok(Some(ResolvedObject {
                    package: state.package,
                    export_index: function,
                }));
            }
            let base_field = self.script(&state)?.base_field;
            match self.packages.resolve(&state.package, base_field)? {
                Some(base) => state = base,
                None => return Ok(None),
            }
        }
        Err(DispatchError::CallDepth)
    }

    pub(super) fn find_state(
        &mut self,
        class: &ResolvedObject,
        name: &str,
    ) -> DispatchResult<Option<ResolvedObject>> {
        let lookup = StateLookup::new(object_id(&class.package, class.export_index), name);
        if let Some(state) = self.state_lookups.get(&lookup).cloned() {
            return state
                .as_ref()
                .map(|state| self.resolved_object(state))
                .transpose();
        }
        let state = if name.eq_ignore_ascii_case("Auto") {
            self.find_matching_state(
                ResolvedObject {
                    package: Arc::clone(&class.package),
                    export_index: class.export_index,
                },
                None,
                0,
            )?
        } else {
            None
        };
        let state = match state {
            Some(state) => Some(state),
            None => self.find_matching_state(
                ResolvedObject {
                    package: Arc::clone(&class.package),
                    export_index: class.export_index,
                },
                Some(name),
                0,
            )?,
        };
        self.state_lookups.insert(
            lookup,
            state
                .as_ref()
                .map(|state| object_id(&state.package, state.export_index)),
        );
        Ok(state)
    }

    /// Whether `UObject::ProcessInternal` (HP1 `Core.dll` `0x101431df`, HP2
    /// `0x101447bf`) would skip `function`'s body on `actor`. It runs script
    /// bytecode only while `IsProbing(Function->FriendlyName)`, so a probe
    /// event that `Disable` turned off or the current state `ignores` does
    /// nothing even when script calls it directly, as `TriggerEvent`'s
    /// `A.Trigger(...)` does. `CallFunction` sends natives past this check.
    pub(super) fn script_call_probe_disabled(
        &mut self,
        actor: usize,
        actor_class: &ResolvedObject,
        function: &ResolvedObject,
    ) -> DispatchResult<bool> {
        let key = (
            Arc::as_ptr(&function.package) as *const () as usize,
            function.export_index,
        );
        let summary = function.package.summary();
        let name = summary.name(summary.exports[function.export_index].object_name);
        let probe = match self.probe_functions.get(&key) {
            Some(probe) => probe.1,
            None => {
                let probe = probe_event_index(name).is_some();
                self.probe_functions
                    .insert(key, (Arc::clone(&function.package), probe));
                probe
            }
        };
        if !probe
            || self.execution_class_id(actor)
                != Some(object_id(&actor_class.package, actor_class.export_index))
        {
            return Ok(false);
        }
        if matches!(
            &self.script(function)?.metadata,
            ScriptMetadata::Function(metadata) if metadata.native_index != 0
        ) {
            return Ok(false);
        }
        Ok(event_disabled(
            &self.disabled_events,
            actor,
            self.actor_states
                .get(&actor)
                .and_then(|state| state.as_deref()),
            name,
        ) || self.state_ignores_event(actor, actor_class, name)?)
    }

    pub(super) fn refresh_tick_actor(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
    ) -> DispatchResult<()> {
        let function = if self.state_ignores_event(actor, class, "Tick")? {
            None
        } else {
            self.find_actor_function(
                actor,
                ResolvedObject {
                    package: Arc::clone(&class.package),
                    export_index: class.export_index,
                },
                "Tick",
                0,
            )?
        };
        // Most actors inherit the empty `Actor.Tick`; running it does nothing.
        if let Some(function) = function
            && !execution::is_empty_function(&*self.script(&function)?)
        {
            self.tick_functions.insert(actor, function);
        } else {
            self.tick_functions.remove(&actor);
        }
        Ok(())
    }

    pub(super) fn state_ignores_event(
        &mut self,
        actor: usize,
        class: &ResolvedObject,
        event: &str,
    ) -> DispatchResult<bool> {
        let Some(index) = probe_event_index(event) else {
            return Ok(false);
        };
        let Some(Some(state_name)) = self.actor_states.get(&actor) else {
            return Ok(false);
        };
        // Events dispatch every tick; answer from the state's constant mask
        // without building the lowercase lookup key.
        let key = (
            Arc::as_ptr(&class.package) as *const () as usize,
            class.export_index,
            state_name.as_ptr() as usize,
            state_name.len(),
        );
        if let Some(cached) = self.state_ignore_masks.get(&key)
            && *cached.state == **state_name
        {
            return Ok(cached.mask.is_some_and(|mask| mask & (1_u64 << index) == 0));
        }
        let state_name = state_name.clone();
        let mask = match self.find_state(class, &state_name)? {
            Some(state) => match &self.script(&state)?.metadata {
                ScriptMetadata::State(state) => Some(state.ignore_mask),
                _ => None,
            },
            None => None,
        };
        if self.state_ignore_masks.len() >= STATE_IGNORE_MASK_LIMIT {
            self.state_ignore_masks.clear();
        }
        self.state_ignore_masks.insert(
            key,
            StateIgnoreMask {
                _package: Arc::clone(&class.package),
                state: state_name.into(),
                mask,
            },
        );
        Ok(mask.is_some_and(|mask| mask & (1_u64 << index) == 0))
    }

    fn find_matching_state(
        &mut self,
        mut class: ResolvedObject,
        name: Option<&str>,
        mut depth: usize,
    ) -> DispatchResult<Option<ResolvedObject>> {
        loop {
            if depth >= MAX_CALL_DEPTH {
                return Err(DispatchError::CallDepth);
            }
            let states = class
                .package
                .summary()
                .exports
                .iter()
                .enumerate()
                .filter(|(_, export)| {
                    export.outer == ObjectReference::Export(class.export_index)
                        && class
                            .package
                            .summary()
                            .class_name(export)
                            .is_some_and(|name| name.eq_ignore_ascii_case("State"))
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            for export_index in states {
                let state_name = class
                    .package
                    .summary()
                    .name(class.package.summary().exports[export_index].object_name);
                let matches = match name {
                    Some(name) => state_name.eq_ignore_ascii_case(name),
                    None => matches!(
                        ScriptExport::decode(&class.package, export_index)?.metadata,
                        ScriptMetadata::State(state) if state.flags & STATE_AUTO != 0
                    ),
                };
                if matches {
                    return Ok(Some(ResolvedObject {
                        package: class.package,
                        export_index,
                    }));
                }
            }

            let Some(base) = self.base_class(&class)? else {
                return Ok(None);
            };
            class = base;
            depth += 1;
        }
    }
}

pub(super) fn probe_event_index(event: &str) -> Option<usize> {
    PROBE_EVENTS
        .iter()
        .position(|candidate| candidate.eq_ignore_ascii_case(event))
}

fn event_key(actor: usize, state: Option<&str>) -> (usize, String) {
    (actor, state.unwrap_or_default().to_ascii_lowercase())
}

fn clear_state_events_on_entry(
    disabled_events: &mut HashMap<(usize, String), HashSet<String>>,
    actor: usize,
    old_state: Option<&str>,
    new_state: Option<&str>,
) {
    let changed = match (old_state, new_state) {
        (Some(old), Some(new)) => !old.eq_ignore_ascii_case(new),
        (None, None) => false,
        _ => true,
    };
    if changed {
        disabled_events.remove(&event_key(actor, new_state));
    }
}

pub(super) fn set_event_disabled(
    disabled_events: &mut HashMap<(usize, String), HashSet<String>>,
    actor: usize,
    state: Option<&str>,
    event: &str,
    disabled: bool,
) {
    let events = disabled_events.entry(event_key(actor, state)).or_default();
    let event = event.to_ascii_lowercase();
    if disabled {
        events.insert(event);
    } else {
        events.remove(&event);
    }
}

pub(super) fn event_disabled(
    disabled_events: &HashMap<(usize, String), HashSet<String>>,
    actor: usize,
    state: Option<&str>,
    event: &str,
) -> bool {
    // Events are checked on every dispatch, and usually none is disabled;
    // skip building the lowercase key then.
    if disabled_events.is_empty() {
        return false;
    }
    disabled_events
        .get(&event_key(actor, state))
        .is_some_and(|events| events.contains(&event.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entering_a_state_restores_events_disabled_during_its_previous_activation() {
        let mut disabled = HashMap::default();
        set_event_disabled(&mut disabled, 7, Some("Judge"), "Tick", true);
        assert!(event_disabled(&disabled, 7, Some("Judge"), "Tick"));

        clear_state_events_on_entry(&mut disabled, 7, Some("Draw"), Some("Judge"));
        assert!(!event_disabled(&disabled, 7, Some("Judge"), "Tick"));

        set_event_disabled(&mut disabled, 7, Some("Judge"), "Tick", true);
        clear_state_events_on_entry(&mut disabled, 7, Some("judge"), Some("JUDGE"));
        assert!(event_disabled(&disabled, 7, Some("Judge"), "Tick"));
    }
}
