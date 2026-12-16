//! The viewport console as script sees it through `Player.Console`.
//!
//! By default calls on the console reach only the host bridges in
//! `execution/dispatch.rs`. A frontend whose console is UnrealScript (HP2's
//! `HPConsole`) opts in with [`ScriptRuntime::set_script_console`]; calls the
//! bridges do not handle then run the configured console class's own script
//! against one persistent console instance.

use super::*;

/// The console functions a script-console frontend names. The console's
/// UWindow half (its root window, menus, and `LaunchUWindow`) belongs to the
/// frontend, so these stand in for the engine calls that would reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptConsole {
    /// Runs once when the console first creates its UWindow root, such as
    /// HP2's `HPConsole.SetupLanguage`, which `RenderUWindow` calls behind its
    /// `bCreatedRoot` guard.
    pub root_setup: String,
    /// Runs each frame before the level ticks, as the engine's console
    /// `Tick` event does: the part of `Tick` that does not drive UWindow, such
    /// as HP2's `HPConsole.HandleFastForward`.
    pub tick: String,
}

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

    /// Creates the console instance once: the class defaults with
    /// `Viewport` set to the player's viewport (as `UConsole::_Init` does),
    /// then the frontend's root setup function.
    pub(super) fn create_console_root(
        &mut self,
        player: usize,
    ) -> DispatchResult<Vec<ActorAction>> {
        let mut actions = Vec::new();
        if self.console_root_created {
            return Ok(actions);
        }
        self.console_root_created = true;
        let Some(script_console) = self.script_console.clone() else {
            return Ok(actions);
        };
        let class = self.console_class()?;
        let mut instance = self.load_class_defaults(&class, 0)?;
        self.set_actor_stored(
            &class,
            &mut instance,
            "Viewport",
            StoredValue::Object(Some(host_player_id())),
        )
        .map_err(|message| DispatchError::UnresolvedObject { message })?;
        self.store_console_instance(instance, false)?;
        if self
            .run_console_function(player, &script_console.root_setup, &[], &mut actions)?
            .is_none()
        {
            return Err(DispatchError::UnresolvedObject {
                message: format!("the console has no function {}", script_console.root_setup),
            });
        }
        Ok(actions)
    }

    /// Runs the frontend's console tick function before the level ticks.
    pub(super) fn tick_script_console(
        &mut self,
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<()> {
        let (Some(player), Some(script_console)) = (self.player_actor, self.script_console.clone())
        else {
            return Ok(());
        };
        actions.extend(self.create_console_root(player)?);
        if self
            .run_console_function(player, &script_console.tick, &[], actions)?
            .is_none()
        {
            return Err(DispatchError::UnresolvedObject {
                message: format!("the console has no function {}", script_console.tick),
            });
        }
        Ok(())
    }

    /// Runs the console class's script function `name` against the console
    /// instance, or returns `None` when the console is not script-backed or
    /// has no such function.
    pub(super) fn run_console_function(
        &mut self,
        actor: usize,
        name: &str,
        arguments: &[Value],
        actions: &mut Vec<ActorAction>,
    ) -> DispatchResult<Option<Value>> {
        if self.script_console.is_none() {
            return Ok(None);
        }
        let class = self.console_class()?;
        let Some(function) = self.find_function(
            ResolvedObject {
                package: Arc::clone(&class.package),
                export_index: class.export_index,
            },
            name,
            0,
        )?
        else {
            return Ok(None);
        };
        let mut instance = InstanceState::default();
        for (name, value) in self.host_console_instance.clone() {
            if let Some(field) = self.find_property(&class, &name, 0)? {
                instance.insert(field, value);
            }
        }
        let result = self.execute_function(
            actor,
            &class,
            &function,
            arguments,
            &mut instance,
            actions,
            0,
        );
        self.store_console_instance(instance, true)?;
        result.map(Some)
    }

    /// Keeps the console's fields by name, where the host bridges and field
    /// reads through `Player.Console` find them.
    fn store_console_instance(
        &mut self,
        instance: InstanceState,
        replace: bool,
    ) -> DispatchResult<()> {
        for (field, value) in instance {
            let field = self.resolved_object(&field)?;
            let summary = field.package.summary();
            let name = summary
                .name(summary.exports[field.export_index].object_name)
                .to_ascii_lowercase();
            if replace {
                self.host_console_instance.insert(name, value);
            } else {
                self.host_console_instance.entry(name).or_insert(value);
            }
        }
        Ok(())
    }
}
