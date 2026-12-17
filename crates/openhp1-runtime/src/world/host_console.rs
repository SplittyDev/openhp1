//! The viewport console as script sees it through `Player.Console`.
//!
//! By default calls on the console reach only the host bridges in
//! `execution/dispatch.rs`. A frontend whose console is UnrealScript (HP2's
//! `HPConsole`) opts in with [`ScriptRuntime::set_script_console`]. The
//! runtime then constructs one object of the configured `[Engine.Engine]
//! Console` class, which `Player.Console` returns, and sends it the events the
//! engine sends a console:
//!
//! - `Tick(DeltaSeconds)` before the level ticks.
//! - `PostRender(Canvas)` after the player's `PostRender`, as
//!   `UGameEngine::Draw` (HP2 Engine.dll 0x103a8aa0) calls the native
//!   `UConsole::PostRender` and then the event.
//! - `KeyEvent(Key, Action, Delta)` and `KeyType(Key)` for each input event,
//!   before the key bindings ([`ScriptRuntime::console_key_event`]).

use super::*;

/// Marks a frontend whose console is the configured UnrealScript class.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptConsole;

impl ScriptRuntime {
    pub fn set_script_console(&mut self, console: Option<ScriptConsole>) {
        self.script_console = console;
    }

    fn console_class(&mut self) -> DispatchResult<ResolvedObject> {
        let class_name = self
            .packages
            .config_value("Engine.Engine", "Console")
            .ok_or_else(|| DispatchError::UnresolvedObject {
                message: "[Engine.Engine] Console is not configured".to_owned(),
            })?;
        self.packages
            .find_object(&class_name, "Class")?
            .ok_or_else(|| DispatchError::UnresolvedObject {
                message: format!("console class {class_name} is missing"),
            })
    }

    /// The execution slot of the script console, constructed on first use
    /// with `Viewport` set to the player's viewport, as `UConsole::_Init`
    /// links them. `None` when the frontend's console is not script.
    pub(super) fn script_console_slot(&mut self) -> DispatchResult<Option<usize>> {
        if self.script_console.is_none() {
            return Ok(None);
        }
        if let Some(slot) = self.console_slot {
            return Ok(Some(slot));
        }
        let class = self.console_class()?;
        let handle = self.construct_class_object(&class)?;
        let object = self.object_for_handle(handle)?;
        let slot = self.object_actors[&object];
        let mut instance = self
            .instances
            .remove(&slot)
            .ok_or(DispatchError::ActiveActorContext { actor: slot })?;
        let mut result = self.set_actor_stored(
            &class,
            &mut instance,
            "Viewport",
            StoredValue::Object(Some(host_player_id())),
        );
        // Values the host gave the console before it existed.
        for (name, value) in std::mem::take(&mut self.host_console_instance) {
            if result.is_ok() {
                result = self.set_actor_stored(&class, &mut instance, &name, value);
            }
        }
        self.instances.insert(slot, instance);
        result.map_err(|message| DispatchError::UnresolvedObject { message })?;
        self.console_slot = Some(slot);
        Ok(Some(slot))
    }

    /// Sets a console field the host owns. Before the console exists, or
    /// when the frontend's console is not script, the value is kept for the
    /// host console and carried onto the script console when it is built.
    pub(super) fn set_console_flag(&mut self, field: &str, value: bool) -> DispatchResult<()> {
        let Some(slot) = self.console_slot else {
            self.host_console_instance.insert(
                field.to_ascii_lowercase(),
                StoredValue::Value(Value::Bool(value)),
            );
            return Ok(());
        };
        let class = self
            .execution_class_id(slot)
            .ok_or(DispatchError::UnregisteredActor { actor: slot })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&slot)
            .ok_or(DispatchError::ActiveActorContext { actor: slot })?;
        let result = self.set_actor_value(&class, &mut instance, field, Value::Bool(value));
        self.instances.insert(slot, instance);
        result.map_err(|message| DispatchError::UnresolvedObject { message })
    }

    /// The handle `Player.Console` reads as: the script console when there
    /// is one, otherwise the host console bridge.
    pub(super) fn console_handle(&mut self) -> DispatchResult<i32> {
        match self.script_console_slot()? {
            Some(slot) => {
                let object = self
                    .actor_objects
                    .get(&slot)
                    .cloned()
                    .ok_or(DispatchError::UnregisteredActor { actor: slot })?;
                self.object_handle(object)
            }
            None => self.object_handle(host_console_id()),
        }
    }

    /// Sends the script console the event `name`, honoring its state, and
    /// returns the event's value. `None` when there is no script console or
    /// it does not handle the event.
    pub(super) fn console_event(
        &mut self,
        name: &str,
        arguments: &[Value],
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<Option<Value>> {
        let Some(slot) = self.script_console_slot()? else {
            return Ok(None);
        };
        let class = self
            .execution_class_id(slot)
            .ok_or(DispatchError::UnregisteredActor { actor: slot })?;
        let class = self.resolved_object(&class)?;
        let lookup = ResolvedObject {
            package: Arc::clone(&class.package),
            export_index: class.export_index,
        };
        let Some(function) = self.find_actor_function(slot, lookup, name, 0)? else {
            return Ok(None);
        };
        let mut instance = self
            .instances
            .remove(&slot)
            .ok_or(DispatchError::ActiveActorContext { actor: slot })?;
        let result = self.execute_function(
            slot,
            &class,
            &function,
            arguments,
            &mut instance,
            actions,
            0,
        );
        self.instances.insert(slot, instance);
        result.map(Some)
    }

    /// Sends the console's `Tick` event, which the engine does before the
    /// level ticks.
    pub(super) fn tick_script_console(
        &mut self,
        delta_time: f32,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        self.console_event("Tick", &[Value::Float(delta_time)], actions)?;
        Ok(())
    }

    /// Runs the console's half of the overlay pass on `canvas`, a
    /// `width` x `height` frame. The native `UConsole::PostRender` (HP2
    /// Engine.dll 0x103941b0) stores the frame size in `FrameX` and `FrameY`
    /// and sets `bDrewWorld` to `!bNoDrawWorld` before the event runs.
    pub(super) fn render_script_console(
        &mut self,
        canvas: &Value,
        width: u32,
        height: u32,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        let Some(slot) = self.script_console_slot()? else {
            return Ok(());
        };
        let class = self
            .execution_class_id(slot)
            .ok_or(DispatchError::UnregisteredActor { actor: slot })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&slot)
            .ok_or(DispatchError::ActiveActorContext { actor: slot })?;
        let result = (|| {
            self.set_actor_value(&class, &mut instance, "FrameX", Value::Float(width as f32))?;
            self.set_actor_value(&class, &mut instance, "FrameY", Value::Float(height as f32))?;
            let no_draw_world = self.actor_bool(&class, &instance, "bNoDrawWorld")?;
            self.set_actor_value(
                &class,
                &mut instance,
                "bDrewWorld",
                Value::Bool(!no_draw_world),
            )
        })();
        self.instances.insert(slot, instance);
        result.map_err(|message| DispatchError::UnresolvedObject { message })?;
        self.console_event("PostRender", std::slice::from_ref(canvas), actions)?;
        Ok(())
    }

    /// Offers an input event to the script console, as `UEngine::InputEvent`
    /// (HP2 Engine.dll 0x1039c2f0) does before the key bindings, and reports
    /// whether the console handled it. `key` is an `EInputKey` and `action`
    /// an `EInputAction`. A handled event does not reach the bindings, though
    /// the engine still lets the input system see a handled release.
    pub fn console_key_event(
        &mut self,
        key: u8,
        action: u8,
        delta: f32,
    ) -> DispatchResult<(bool, Vec<ActorAction>)> {
        let mut actions = Vec::new();
        let handled = self.console_event(
            "KeyEvent",
            &[Value::Byte(key), Value::Byte(action), Value::Float(delta)],
            &mut actions,
        )?;
        Ok((
            handled.is_some_and(|value| value.truthy().unwrap_or(false)),
            actions,
        ))
    }

    /// Offers a typed character to the script console's `KeyType` event and
    /// reports whether the console handled it.
    pub fn console_key_type(&mut self, key: u8) -> DispatchResult<(bool, Vec<ActorAction>)> {
        let mut actions = Vec::new();
        let handled = self.console_event("KeyType", &[Value::Byte(key)], &mut actions)?;
        Ok((
            handled.is_some_and(|value| value.truthy().unwrap_or(false)),
            actions,
        ))
    }

    /// Reports whether the frontend's console is script.
    pub fn has_script_console(&self) -> bool {
        self.script_console.is_some()
    }
}
