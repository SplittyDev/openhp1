//! UnrealScript execution and package-backed runtime state.

mod console;
mod error;
mod frame;
mod opcode;
mod player;
mod value;
mod world;

pub use console::{ConsoleCommandAction, ConsoleCommands, save_url_slot};
pub use error::{Error, Result};
pub use frame::{Frame, FunctionCall};
pub use player::{PlayerInput, PlayerView};
pub use value::Value;
pub use world::{
    ActorAction, AnimationChannelBinding, BossHealthUiState, BspDecalAttachment, CanvasActorDraw,
    CanvasFrame, CanvasTile, ConsoleCommandHost, ConsoleCommandResponse, DispatchError,
    DispatchResult, DisplayFlag, FluffyHeadUiState, HudGameKind, HudGameUiState, HudWarningUiState,
    LightProperty, ParticleColor, ParticleEmitter, ParticleFloat, ParticleTexture, ParticleWind,
    PersistentObjects, PlayerLumos, PlayerMusic, PlayerTravelState, PlayerUiState,
    RestoredPersistentActors, RuntimeObject, ScriptConsole, ScriptRuntime, ScriptedTextureDraw,
    WeaponAttachment,
};

pub use frame::ortho_rotation;
pub(crate) use frame::{
    FrameRequest, FrameResponse, FrameRun, FrameSnapshot, FrameTemplate, IteratorValue,
    StructMember, rotator_axes,
};

const MAX_EXPRESSION_DEPTH: usize = 64;
