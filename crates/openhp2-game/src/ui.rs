use anyhow::Result;
use openhp1_runtime::{PlayerUiState, ScriptConsole};
use openhp1_shell::{Frontend, FrontendAction, FrontendLoad, GraphicsSettings};

/// HP2's menus and HUD. The HUD is HP2's own UnrealScript drawing on the
/// viewport Canvas. No menus are implemented yet, so the game starts directly
/// in its configured startup map.
pub(crate) struct GameUi;

impl Frontend for GameUi {
    type Session = ();

    // Retail's launcher (`Game.exe`) names `PrivetDr.unr` as its new-game map,
    // beside `-LOADGAME=` for a saved game.
    const NEW_GAME_MAP: &'static str = "PrivetDr.unr";

    // HGame.u's LightRay family: static, lit, all-PF_Translucent streak meshes
    // that retail draws as fake sunbeams. SecretLightRays is left out because
    // its ribbons share no single shaft axis. See docs/hp2-light-shafts.md.
    const LIGHT_SHAFT_CLASSES: &'static [&'static str] = &["LightRay", "LightRayBig", "ChLightRay"];

    fn load(_context: &egui::Context, _load: FrontendLoad<'_>) -> Result<Self> {
        Ok(Self)
    }

    fn is_open(&self) -> bool {
        false
    }

    fn pauses_game(&self) -> bool {
        false
    }

    fn escape(&mut self) -> bool {
        false
    }

    fn open_pause(&mut self) {}

    fn ui(&mut self, _context: &egui::Context) {}

    fn draws_script_canvas(&self) -> bool {
        true
    }

    /// `HPConsole` runs as the viewport console: it launches UWindow and its
    /// FEBook menus, finishes cutscene skips, and owns save and load.
    fn script_console(&self) -> Option<ScriptConsole> {
        Some(ScriptConsole)
    }

    fn take_action(&mut self) -> Option<FrontendAction> {
        None
    }

    fn set_player_state(&mut self, _player: PlayerUiState) {}

    fn set_graphics_settings(&mut self, _settings: GraphicsSettings) {}

    fn session(&self) {}

    fn restore_session(&mut self, _session: ()) {}
}
