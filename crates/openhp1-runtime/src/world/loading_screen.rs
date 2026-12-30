//! The viewport changes `UGameEngine::LoadMap` makes around its loading
//! screen, in the native scope it calls "LoadingScreen" (HP2 Engine.dll
//! 0x103a561c-0x103a58f2).
//!
//! The picture itself is script: with `Level.LevelAction` at
//! `LEVACT_Loading`, the console's `PostRender` calls `DrawLevelAction`, which
//! HP2's `baseConsole` overrides to draw `LoadingBackground` and its message.
//! These functions therefore do nothing without a script console.

use super::*;

const LEVACT_NONE: u8 = 0;
const LEVACT_LOADING: u8 = 1;

impl ScriptRuntime {
    /// Starts the loading screen by clearing the player's `bShowMenu`.
    /// Returns the console's `FadeOutTime`, the seconds over which the engine
    /// then fades the view to black, or zero when the console did not draw
    /// the world last frame. `None` when there is no script console, and so
    /// no loading screen.
    pub fn begin_loading_screen(&mut self) -> DispatchResult<Option<f32>> {
        let Some(console) = self.script_console_slot()? else {
            return Ok(None);
        };
        let player = self.player_actor.ok_or(DispatchError::MissingPlayer)?;
        self.with_slot_instance(player, |runtime, class, instance| {
            runtime.set_actor_value(class, instance, "bShowMenu", Value::Bool(false))
        })?;
        self.with_slot_instance(console, |runtime, class, instance| {
            if runtime.actor_bool(class, instance, "bDrewWorld")? {
                runtime.actor_float(class, instance, "FadeOutTime")
            } else {
                Ok(0.0)
            }
        })
        .map(Some)
    }

    /// Empties `Level.Pauser`, whose message would otherwise take the place
    /// of the loading picture, and marks the level as loading. The next
    /// Canvas pass draws the picture.
    pub fn show_loading_picture(&mut self) -> DispatchResult<()> {
        let level = self.level_info.ok_or(DispatchError::MissingLevelInfo)?;
        self.with_slot_instance(level, |runtime, class, instance| {
            runtime.set_actor_value(class, instance, "Pauser", Value::String(String::new()))?;
            runtime.set_actor_value(class, instance, "LevelAction", Value::Byte(LEVACT_LOADING))
        })
    }

    /// Returns to the current level after its replacement could not be
    /// loaded, as `LoadMap` does when it fails (HP2 Engine.dll 0x103a7e9f).
    pub fn cancel_loading_screen(&mut self) -> DispatchResult<()> {
        if self.script_console_slot()?.is_none() {
            return Ok(());
        }
        let level = self.level_info.ok_or(DispatchError::MissingLevelInfo)?;
        self.with_slot_instance(level, |runtime, class, instance| {
            runtime.set_actor_value(class, instance, "LevelAction", Value::Byte(LEVACT_NONE))
        })
    }

    fn with_slot_instance<T>(
        &mut self,
        slot: usize,
        access: impl FnOnce(&mut Self, &ResolvedObject, &mut InstanceState) -> Result<T, String>,
    ) -> DispatchResult<T> {
        let class = self
            .execution_class_id(slot)
            .ok_or(DispatchError::UnregisteredActor { actor: slot })?;
        let class = self.resolved_object(&class)?;
        let mut instance = self
            .instances
            .remove(&slot)
            .ok_or(DispatchError::ActiveActorContext { actor: slot })?;
        let result = access(self, &class, &mut instance);
        self.instances.insert(slot, instance);
        result.map_err(|message| DispatchError::UnresolvedObject { message })
    }
}
