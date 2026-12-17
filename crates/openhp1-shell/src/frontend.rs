use std::{any::Any, path::Path};

use anyhow::Result;
use openhp1_audio::AudioClip;
use openhp1_package::GameSettings;
use openhp1_runtime::{ActorAction, PlayerUiState, ScriptConsole, Value};

use crate::{GameplaySettings, GraphicsSettings};

/// A game's own menus and HUD. The shell owns the window, rendering, input,
/// runtime, audio, and saves; the frontend draws the game-specific UI and
/// reports what the player asked for through [`FrontendAction`].
pub trait Frontend: Sized + 'static {
    /// UI state that survives level changes, such as a league in progress.
    type Session: 'static;

    /// The map a new game starts on, named relative to the startup map's
    /// directory.
    const NEW_GAME_MAP: &'static str;

    /// Classes whose actors are authored light shafts: translucent streak
    /// meshes the Modern renderer may draw as volumetric shafts instead. The
    /// shell resolves them to actor indices; shared crates never name them.
    const LIGHT_SHAFT_CLASSES: &'static [&'static str] = &[];

    fn load(context: &egui::Context, load: FrontendLoad<'_>) -> Result<Self>;

    /// Whether a menu or other full-screen UI currently owns input.
    fn is_open(&self) -> bool;

    /// Whether the open UI suspends the game simulation.
    fn pauses_game(&self) -> bool;

    /// Handles the Escape key. Returns whether the UI consumed it.
    fn escape(&mut self) -> bool;

    fn open_pause(&mut self);

    fn ui(&mut self, context: &egui::Context);

    /// Whether the game's HUD is its own UnrealScript drawing on the viewport
    /// `Canvas`. The shell then runs the overlay pass each frame and paints
    /// what script drew beneath [`Self::ui`].
    fn draws_script_canvas(&self) -> bool {
        false
    }

    /// Whether the configured console class's script runs as the viewport
    /// console; see `ScriptRuntime::set_script_console`.
    fn script_console(&self) -> Option<ScriptConsole> {
        None
    }

    fn take_action(&mut self) -> Option<FrontendAction>;

    fn set_player_state(&mut self, player: PlayerUiState);

    fn set_graphics_settings(&mut self, settings: GraphicsSettings);

    fn session(&self) -> Self::Session;

    fn restore_session(&mut self, session: Self::Session);

    /// Handles a runtime action addressed to the game's own UI. Actions the
    /// frontend does not own are returned for the shell to handle.
    fn handle_actor_action(&mut self, action: ActorAction) -> Result<ActorActionOutcome> {
        Ok(ActorActionOutcome::NotHandled(action))
    }
}

/// What a frontend needs to build its UI for one loaded level.
pub struct FrontendLoad<'a> {
    pub game_root: &'a Path,
    pub map: &'a Path,
    pub settings: &'a GameSettings,
    pub save_dir: &'a Path,
    pub options: OptionsState,
}

pub struct OptionsState {
    pub graphics: GraphicsSettings,
    pub gameplay: GameplaySettings,
    pub music_volume: f32,
    pub sound_volume: f32,
}

pub enum ActorActionOutcome {
    NotHandled(ActorAction),
    Handled {
        /// The action opened UI that should take input from the game.
        opened_ui: bool,
    },
}

pub enum FrontendAction {
    Exit,
    LoadSave(u32),
    /// Loads a map, named relative to the current map's directory.
    LoadLevel(String),
    /// Starts a new game in a save slot from the given map.
    NewGame {
        slot: u32,
        map: String,
    },
    PlayUiSound(AudioClip),
    /// Calls a function on the player pawn's script.
    CallPlayerFunction {
        name: &'static str,
        arguments: Vec<Value>,
        capture_input: bool,
    },
    Resume,
    ApplyGraphics(GraphicsSettings),
    SaveGraphics(GraphicsSettings),
    SaveGameplay(GameplaySettings),
    SetMusicVolume(u8),
    SetSoundVolume(u8),
}

/// Builds the frontend for a newly loaded level.
pub(crate) type FrontendLoader =
    fn(&egui::Context, FrontendLoad<'_>) -> Result<Box<dyn DynFrontend>>;

pub(crate) fn frontend_loader<F: Frontend>() -> FrontendLoader {
    |context, load| Ok(Box::new(F::load(context, load)?))
}

/// Object-safe view of a [`Frontend`], so the shell's state and console
/// commands do not need a type parameter.
pub(crate) trait DynFrontend {
    fn is_open(&self) -> bool;
    fn pauses_game(&self) -> bool;
    fn escape(&mut self) -> bool;
    fn open_pause(&mut self);
    fn ui(&mut self, context: &egui::Context);
    fn draws_script_canvas(&self) -> bool;
    fn script_console(&self) -> Option<ScriptConsole>;
    fn take_action(&mut self) -> Option<FrontendAction>;
    fn set_player_state(&mut self, player: PlayerUiState);
    fn set_graphics_settings(&mut self, settings: GraphicsSettings);
    fn session(&self) -> Box<dyn Any>;
    fn restore_session(&mut self, session: Box<dyn Any>);
    fn handle_actor_action(&mut self, action: ActorAction) -> Result<ActorActionOutcome>;
}

impl<F: Frontend> DynFrontend for F {
    fn is_open(&self) -> bool {
        Frontend::is_open(self)
    }

    fn pauses_game(&self) -> bool {
        Frontend::pauses_game(self)
    }

    fn escape(&mut self) -> bool {
        Frontend::escape(self)
    }

    fn open_pause(&mut self) {
        Frontend::open_pause(self);
    }

    fn ui(&mut self, context: &egui::Context) {
        Frontend::ui(self, context);
    }

    fn draws_script_canvas(&self) -> bool {
        Frontend::draws_script_canvas(self)
    }

    fn script_console(&self) -> Option<ScriptConsole> {
        Frontend::script_console(self)
    }

    fn take_action(&mut self) -> Option<FrontendAction> {
        Frontend::take_action(self)
    }

    fn set_player_state(&mut self, player: PlayerUiState) {
        Frontend::set_player_state(self, player);
    }

    fn set_graphics_settings(&mut self, settings: GraphicsSettings) {
        Frontend::set_graphics_settings(self, settings);
    }

    fn session(&self) -> Box<dyn Any> {
        Box::new(Frontend::session(self))
    }

    fn restore_session(&mut self, session: Box<dyn Any>) {
        // Sessions only ever move between frontends of the same game.
        if let Ok(session) = session.downcast::<F::Session>() {
            Frontend::restore_session(self, *session);
        }
    }

    fn handle_actor_action(&mut self, action: ActorAction) -> Result<ActorActionOutcome> {
        Frontend::handle_actor_action(self, action)
    }
}
