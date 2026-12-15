use anyhow::Result;
use openhp1_runtime::PlayerUiState;
use openhp1_shell::{Frontend, FrontendAction, FrontendLoad, GraphicsSettings};

/// HP2's menus and HUD. None are implemented yet, so the game starts directly
/// in its configured startup map and draws no UI of its own.
pub(crate) struct GameUi;

impl Frontend for GameUi {
    type Session = ();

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

    fn take_action(&mut self) -> Option<FrontendAction> {
        None
    }

    fn set_player_state(&mut self, _player: PlayerUiState) {}

    fn set_graphics_settings(&mut self, _settings: GraphicsSettings) {}

    fn session(&self) {}

    fn restore_session(&mut self, _session: ()) {}
}
