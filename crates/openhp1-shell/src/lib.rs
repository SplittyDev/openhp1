//! The shared game executable shell: window, rendering, input, runtime, audio,
//! saves, and the developer console. Each game supplies its menus and HUD as a
//! [`Frontend`] and starts the shell with [`run`].

mod app;
mod frontend;
mod run;

pub use app::{ColorDepth, GameplaySettings, GraphicsSettings, HudScale, RESOLUTION_PRESETS};
pub use frontend::{ActorActionOutcome, Frontend, FrontendAction, FrontendLoad, OptionsState};
pub use run::run;
