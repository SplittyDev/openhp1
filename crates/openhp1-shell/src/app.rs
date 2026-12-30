use std::{
    collections::{BTreeMap, HashSet},
    f32::consts::TAU,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use glam::{Mat3, Quat, Vec3};
use openhp1_audio::{AudioPlayer, SoundFlags};
use openhp1_render::{
    Camera, DisplaySettings, RenderStats, Renderer, RendererMode, RendererSettings,
};
use openhp1_runtime::{
    ActorAction, CanvasFrame, ConsoleCommandAction, ConsoleCommandHost, ConsoleCommands,
    PersistentObjects, PlayerInput, PlayerTravelState, PlayerView, ScriptRuntime, Value,
};
use openhp1_scene::{
    LoadedScene, Rotator, apply_runtime_actions_with, initialize_runtime_with_console,
    initialize_runtime_with_console_unstarted, render_to_unreal, resolve_player_game_state,
    unreal_to_render,
};
use tracing::error;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize, Size},
    event::{DeviceEvent, DeviceId, ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow},
    keyboard::{Key, KeyCode, ModifiersState, PhysicalKey},
    window::{CursorGrabMode, Window, WindowAttributes, WindowId},
};

use self::{
    audio_device::{AudioDevice, audio_settings},
    console::DeveloperConsole,
    drawing::{Drawing, Painter},
    graphics_settings::window_size,
    key_axes::{BoundInput, KeyAxes, KeyButtons},
    presentation::{Presentation, valid_size},
};
pub use self::{
    gameplay_settings::GameplaySettings,
    graphics_settings::{ColorDepth, GraphicsSettings, HudScale, RESOLUTION_PRESETS},
};
use crate::{
    ActorActionOutcome, FrontendAction, FrontendLoad, OptionsState,
    frontend::{DynFrontend, FrontendLoader},
};

mod audio_device;
mod canvas;
mod console;
mod drawing;
mod gameplay_settings;
mod graphics_settings;
mod input_key;
mod key_axes;
mod presentation;

const ROTATOR_RADIANS: f32 = TAU / 65_536.0;
const DEBUG_FAST_FORWARD_TICKS: usize = 16;
const FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);

/// How the first scene uses a save slot.
pub(crate) enum StartSlot {
    /// Restore the slot's saved game.
    Load { slot: u32, bytes: Vec<u8> },
    /// Start a new game in the slot, as the frontend's New Game does.
    New { slot: u32 },
}

/// What stays the same for every level of one game run.
pub(crate) struct RunSetup {
    pub(crate) load_frontend: FrontendLoader,
    /// See [`crate::Frontend::LIGHT_RAY_CLASSES`].
    pub(crate) light_ray_classes: &'static [&'static str],
    /// The folder that holds this run's saves, such as `Saves`, or a save
    /// slot's own folder below it.
    pub(crate) save_dir: PathBuf,
}

pub(crate) struct GameApp {
    scene: Option<LoadedScene>,
    graphics: Option<Graphics>,
    setup: RunSetup,
    renderer_override: Option<RendererSettings>,
    /// The save slot the first scene loads from or starts a new game in.
    start: Option<StartSlot>,
    next_redraw: Option<Instant>,
}

impl GameApp {
    pub(crate) fn new(
        scene: LoadedScene,
        renderer_override: Option<RendererSettings>,
        start: Option<StartSlot>,
        setup: RunSetup,
    ) -> Self {
        Self {
            scene: Some(scene),
            graphics: None,
            setup,
            renderer_override,
            start,
            next_redraw: None,
        }
    }
}

/// When the frame after the one meant to start at `deadline` starts. Counting
/// from the deadline instead of the actual start keeps the timer's late
/// wake-ups from adding up to a lower frame rate.
fn next_redraw_deadline(deadline: Instant, now: Instant) -> Instant {
    (deadline + FRAME_INTERVAL).max(now)
}

fn input_should_be_captured(game_ui_open: bool, console_open: bool) -> bool {
    !game_ui_open && !console_open
}

fn egui_consumes_game_input(consumed: bool, captured: bool) -> bool {
    consumed && !captured
}

/// The cursor icon egui may apply. egui-winit shows the cursor whenever its
/// icon changes, including on the first frame of every rebuilt `Graphics`, so
/// a captured mouse must report a hidden icon or egui undoes the capture's
/// `set_cursor_visible(false)` while the grab stays in place.
fn egui_cursor_icon(requested: egui::CursorIcon, captured: bool) -> egui::CursorIcon {
    if captured {
        egui::CursorIcon::None
    } else {
        requested
    }
}

/// Ctrl+Alt (Ctrl+Option on macOS) releases a captured mouse, like losing
/// focus does; clicking the window captures it again.
fn is_force_release_chord(modifiers: ModifiersState) -> bool {
    modifiers.control_key() && modifiers.alt_key()
}

fn instant_card_pickup_ready(enabled: bool, player_state: Option<&str>) -> bool {
    enabled && player_state.is_some_and(|state| state.eq_ignore_ascii_case("PickingUpWizardCard"))
}

impl ApplicationHandler for GameApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.graphics.is_some() {
            return;
        }
        let Some(scene) = self.scene.take() else {
            return;
        };
        let window_size = window_size(&scene);
        let title = scene.settings().config_name();
        let attributes = WindowAttributes::default()
            .with_title(title)
            .with_inner_size(Size::Logical(LogicalSize::new(
                f64::from(window_size[0]),
                f64::from(window_size[1]),
            )));
        let result = event_loop
            .create_window(attributes)
            .context("failed to create the game window")
            .and_then(|window| match self.start.take() {
                Some(StartSlot::New { slot }) => Graphics::new_game(
                    Arc::new(window),
                    scene,
                    slot,
                    self.renderer_override.take(),
                    &self.setup,
                ),
                Some(StartSlot::Load { slot, bytes }) => Graphics::new_from_save(
                    Arc::new(window),
                    scene,
                    &bytes,
                    self.renderer_override.take(),
                    &self.setup,
                )
                .map(|mut graphics| {
                    graphics.last_save_slot = Some(slot);
                    graphics
                }),
                None => Graphics::new(
                    Arc::new(window),
                    scene,
                    self.renderer_override.take(),
                    &self.setup,
                ),
            });
        match result {
            Ok(mut graphics) => {
                graphics.sync_input_capture();
                graphics.window.request_redraw();
                self.graphics = Some(graphics);
            }
            Err(error) => {
                error!(%error, game = title, "could not start the game");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        if matches!(&event, WindowEvent::RedrawRequested) {
            let Some(mut graphics) = self.graphics.take() else {
                return;
            };
            if graphics.window.id() != window_id {
                self.graphics = Some(graphics);
                return;
            }
            self.next_redraw = None;
            match graphics.render() {
                RenderOutcome::Continue => {
                    let deadline = next_redraw_deadline(graphics.frame_deadline, Instant::now());
                    graphics.frame_deadline = deadline;
                    self.next_redraw = Some(deadline);
                    event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
                    self.graphics = Some(graphics);
                }
                RenderOutcome::Exit => event_loop.exit(),
                RenderOutcome::Load(saved) => {
                    graphics.show_loading_screen();
                    let settings = graphics.scene.settings().clone();
                    let scene = match saved
                        .map_path(&graphics.scene.path)
                        .and_then(|path| LoadedScene::load(path, &settings))
                    {
                        Ok(scene) => scene,
                        Err(error) => {
                            graphics.loading_failed(format!(
                                "could not load saved game {}: {error:#}",
                                saved.map
                            ));
                            self.graphics = Some(graphics);
                            return;
                        }
                    };
                    let persistent_actors = match read_persistent_actors(&graphics.save_dir) {
                        Ok(actors) => actors,
                        Err(error) => {
                            graphics
                                .loading_failed(format!("could not load saved game: {error:#}"));
                            self.graphics = Some(graphics);
                            return;
                        }
                    };
                    let window = Arc::clone(&graphics.window);
                    let graphics_settings = graphics.graphics_settings;
                    let slot = saved.slot;
                    let mut debug_console = DeveloperConsole::new();
                    std::mem::swap(&mut debug_console, &mut graphics.debug_console);
                    let mut persistent = graphics.runtime.take_persistent_objects();
                    persistent.set_persistent_actors(persistent_actors);
                    // Some Windows configurations reject overlapping wgpu stacks for one window.
                    drop(graphics);
                    match Graphics::new_with_save(
                        window,
                        scene,
                        &saved.bytes,
                        graphics_settings,
                        persistent,
                        &self.setup,
                    ) {
                        Ok(mut replacement) => {
                            replacement.last_save_slot = Some(slot);
                            replacement.debug_console = debug_console;
                            replacement.sync_input_capture();
                            replacement.window.request_redraw();
                            self.graphics = Some(replacement);
                        }
                        Err(error) => {
                            error!(save = saved.map, %error, "could not load saved game");
                            event_loop.exit();
                        }
                    }
                }
                RenderOutcome::LoadLevel(path, save_slot, travel) => {
                    graphics.show_loading_screen();
                    let settings = graphics.scene.settings().clone();
                    let scene = match LoadedScene::load(path.clone(), &settings) {
                        Ok(scene) => scene,
                        Err(error) => {
                            graphics.loading_failed(format!(
                                "could not load {}: {error:#}",
                                path.display()
                            ));
                            self.graphics = Some(graphics);
                            return;
                        }
                    };
                    let window = Arc::clone(&graphics.window);
                    let graphics_settings = graphics.graphics_settings;
                    let session = graphics.game_ui.session();
                    let mut debug_console = DeveloperConsole::new();
                    std::mem::swap(&mut debug_console, &mut graphics.debug_console);
                    let persistent = graphics.runtime.take_persistent_objects();
                    // Some Windows configurations reject overlapping wgpu stacks for one window.
                    drop(graphics);
                    match Graphics::new_with_settings(
                        window,
                        scene,
                        graphics_settings,
                        save_slot.is_some(),
                        travel.as_ref(),
                        persistent,
                        &self.setup,
                    ) {
                        Ok(mut replacement) => {
                            replacement.last_save_slot = save_slot;
                            if let Some(slot) = save_slot
                                && settings.profile().saves_on_level_entry()
                                && let Err(error) = replacement.save_game(slot)
                            {
                                error!(
                                    slot,
                                    error = format!("{error:#}"),
                                    "could not save new level"
                                );
                                replacement.last_error =
                                    Some(format!("could not save new level: {error:#}"));
                            }
                            replacement.game_ui.restore_session(session);
                            replacement.debug_console = debug_console;
                            replacement.sync_input_capture();
                            replacement.window.request_redraw();
                            self.graphics = Some(replacement);
                        }
                        Err(error) => {
                            error!(level = %path.display(), %error, "could not initialize level");
                            event_loop.exit();
                        }
                    }
                }
            }
            return;
        }
        let Some(graphics) = self.graphics.as_mut() else {
            return;
        };
        if graphics.window.id() != window_id {
            return;
        }
        if let WindowEvent::ModifiersChanged(modifiers) = &event
            && graphics.input.captured
            && is_force_release_chord(modifiers.state())
        {
            graphics.release_input();
        }
        if let WindowEvent::KeyboardInput { event, .. } = &event
            && is_console_toggle_key(event.physical_key, &event.logical_key)
            && event.state == ElementState::Pressed
            && !event.repeat
        {
            graphics.debug_console.toggle();
            graphics.release_input();
            return;
        }
        let egui_response = graphics.egui.on_window_event(&graphics.window, &event);
        if graphics.debug_console.is_open() || graphics.game_ui.is_open() {
            match event {
                WindowEvent::CloseRequested => event_loop.exit(),
                WindowEvent::Resized(size) => graphics.resize(size),
                WindowEvent::Focused(false) => graphics.release_input(),
                WindowEvent::KeyboardInput { event, .. }
                    if event.physical_key == PhysicalKey::Code(KeyCode::Escape)
                        && event.state == ElementState::Pressed
                        && !event.repeat =>
                {
                    if graphics.game_ui.escape() {
                        graphics.capture_input();
                    }
                }
                _ => {}
            }
            return;
        }
        if let WindowEvent::MouseInput { state, button, .. } = &event
            && graphics.input.captured
        {
            graphics.mouse_button(*button, *state);
            return;
        }
        if let WindowEvent::KeyboardInput { event, .. } = &event
            && event.physical_key == PhysicalKey::Code(KeyCode::F1)
            && event.state == ElementState::Pressed
            && !event.repeat
        {
            graphics.overlay_visible = !graphics.overlay_visible;
            graphics.release_input();
            return;
        }
        if let WindowEvent::KeyboardInput { event, .. } = &event
            && let PhysicalKey::Code(code) = event.physical_key
            && !egui_response.consumed
            && graphics.console_key(code, event)
        {
            return;
        }
        if let WindowEvent::MouseWheel { delta, .. } = &event
            && graphics.input.captured
        {
            graphics.console_wheel(*delta);
            return;
        }
        if let WindowEvent::KeyboardInput { event, .. } = &event
            && let PhysicalKey::Code(code) = event.physical_key
            && is_fast_forward_key(code)
        {
            graphics.input.set_key(code, event.state);
            return;
        }
        if egui_consumes_game_input(egui_response.consumed, graphics.input.captured) {
            return;
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => graphics.resize(size),
            WindowEvent::Focused(false) => graphics.release_input(),
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                if code == KeyCode::Escape && event.state == ElementState::Pressed {
                    graphics.release_input();
                    graphics.game_ui.open_pause();
                } else {
                    graphics.input.set_key(code, event.state);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                graphics.mouse_button(button, state);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(deadline) = self.next_redraw else {
            return;
        };
        if Instant::now() >= deadline {
            self.next_redraw = None;
            if let Some(graphics) = &self.graphics {
                graphics.window.request_redraw();
            }
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        let Some(graphics) = self.graphics.as_mut() else {
            return;
        };
        if let DeviceEvent::MouseMotion { delta } = event
            && graphics.input.captured
        {
            graphics.mouse_motion(delta);
        }
    }
}

enum RenderOutcome {
    Continue,
    Exit,
    Load(SavedGame),
    LoadLevel(PathBuf, Option<u32>, Option<PlayerTravelState>),
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CutsceneSkipState {
    Inactive,
    Cutscene,
    Camera,
}

struct SavedGame {
    slot: u32,
    map: String,
    bytes: Vec<u8>,
}

impl SavedGame {
    fn map_path(&self, current_map: &Path) -> Result<PathBuf> {
        let game_root = current_map
            .parent()
            .and_then(|directory| directory.parent())
            .context("map path must be inside the game's Maps directory")?;
        let relative = Path::new(&self.map);
        if !relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
            || !relative
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("unr"))
        {
            anyhow::bail!("saved map identifier `{}` is invalid", self.map);
        }
        Ok(game_root.join(relative))
    }
}

#[derive(Default)]
struct InputState {
    keys: HashSet<KeyCode>,
    buttons: HashSet<MouseButton>,
    mouse_delta: (f64, f64),
    cast_mouse: bool,
    boost_mouse: bool,
    cast_requested: bool,
    cast_release_requested: bool,
    space_requested: bool,
    space_release_requested: bool,
    jump_requested: bool,
    captured: bool,
    key_axes: KeyAxes,
    key_buttons: KeyButtons,
}

impl InputState {
    fn set_key(&mut self, key: KeyCode, state: ElementState) {
        match state {
            ElementState::Pressed => {
                let first_press = self.keys.insert(key);
                if first_press {
                    if key == KeyCode::Space {
                        self.space_requested = true;
                        self.jump_requested = true;
                    } else if matches!(key, KeyCode::ControlLeft | KeyCode::ControlRight) {
                        self.jump_requested = true;
                    } else if matches!(key, KeyCode::AltLeft | KeyCode::AltRight) {
                        self.cast_requested = true;
                    }
                }
            }
            ElementState::Released => {
                self.keys.remove(&key);
                if key == KeyCode::Space {
                    self.space_release_requested = true;
                } else if matches!(key, KeyCode::AltLeft | KeyCode::AltRight)
                    && !self.cast_mouse
                    && !self.keys.contains(&KeyCode::AltLeft)
                    && !self.keys.contains(&KeyCode::AltRight)
                {
                    self.cast_release_requested = true;
                }
            }
        }
    }

    fn set_mouse_button(&mut self, button: MouseButton, state: ElementState) {
        if state == ElementState::Pressed {
            self.buttons.insert(button);
        } else {
            self.buttons.remove(&button);
        }
        match button {
            MouseButton::Left => {
                let pressed = state == ElementState::Pressed;
                self.cast_requested |= pressed && !self.cast_mouse;
                self.cast_mouse = pressed;
                self.cast_release_requested |= !pressed
                    && !self.keys.contains(&KeyCode::AltLeft)
                    && !self.keys.contains(&KeyCode::AltRight);
            }
            MouseButton::Right => {
                let pressed = state == ElementState::Pressed;
                self.jump_requested |= pressed && !self.boost_mouse;
                self.boost_mouse = pressed;
            }
            _ => {}
        }
    }

    /// The viewport's key-down table, indexed by `EInputKey`.
    fn keys_down(&self) -> [bool; 255] {
        let mut keys = [false; 255];
        let held = self
            .buttons
            .iter()
            .filter_map(|&button| input_key::mouse_input_key(button));
        for key in held {
            keys[usize::from(key)] = true;
        }
        keys
    }

    /// The `Button` commands the held inputs' bindings name.
    fn held_buttons(&self) -> Vec<(String, bool)> {
        self.key_buttons.held(|input| match input {
            BoundInput::Key(key) => self.keys.contains(&key),
            BoundInput::Mouse(button) => self.buttons.contains(&button),
        })
    }

    fn button_held(&self, name: &str) -> bool {
        self.held_buttons()
            .iter()
            .any(|(button, held)| *held && button.eq_ignore_ascii_case(name))
    }

    fn player_input(&mut self, delta_time: f32) -> PlayerInput {
        let pressed = |keys: &HashSet<KeyCode>, choices: &[KeyCode]| {
            choices.iter().any(|key| keys.contains(key)) as u8 as f32
        };
        let movement = self.key_axes.held(|key| self.keys.contains(&key));
        let broom_yaw_left = pressed(&self.keys, &[KeyCode::KeyA, KeyCode::ArrowLeft]) != 0.0;
        let broom_yaw_right = pressed(&self.keys, &[KeyCode::KeyD, KeyCode::ArrowRight]) != 0.0;
        let broom_pitch_up = pressed(&self.keys, &[KeyCode::KeyW, KeyCode::ArrowUp]) != 0.0;
        let broom_pitch_down = pressed(&self.keys, &[KeyCode::KeyS, KeyCode::ArrowDown]) != 0.0;
        let casting =
            self.cast_mouse || pressed(&self.keys, &[KeyCode::AltLeft, KeyCode::AltRight]) != 0.0;
        let input = PlayerInput {
            base_x: movement.base_x,
            base_y: movement.base_y,
            strafe: movement.strafe,
            mouse_x: mouse_axis(self.mouse_delta.0, delta_time, 6.0),
            mouse_y: mouse_axis(-self.mouse_delta.1, delta_time, 6.0),
            alt_fire: casting,
            alt_fire_pressed: self.cast_requested,
            alt_fire_released: self.cast_release_requested,
            space_pressed: self.space_requested,
            space_released: self.space_release_requested,
            jump: self.jump_requested,
            broom_yaw_left,
            broom_yaw_right,
            broom_pitch_up,
            broom_pitch_down,
            broom_boost: pressed(&self.keys, &[KeyCode::KeyZ]) != 0.0,
            broom_brake: pressed(&self.keys, &[KeyCode::KeyX]) != 0.0,
            broom_action: self.button_held("bBroomAction"),
        };
        self.mouse_delta = (0.0, 0.0);
        self.cast_requested = false;
        self.cast_release_requested = false;
        self.space_requested = false;
        self.space_release_requested = false;
        self.jump_requested = false;
        input
    }

    fn clear(&mut self) {
        self.keys.clear();
        self.buttons.clear();
        self.mouse_delta = (0.0, 0.0);
        self.cast_mouse = false;
        self.boost_mouse = false;
        self.cast_requested = false;
        self.cast_release_requested = false;
        self.space_requested = false;
        self.space_release_requested = false;
        self.jump_requested = false;
    }
}

fn mouse_axis(delta: f64, delta_time: f32, speed: f32) -> f32 {
    if !delta_time.is_finite() || delta_time <= 0.0 {
        return 0.0;
    }
    const DESKTOP_MOUSE_SCALE: f32 = 2.5;
    delta as f32 * 16.0 * speed * DESKTOP_MOUSE_SCALE / (delta_time * 150.0)
}

fn input_action(pressed: bool) -> u8 {
    if pressed {
        input_key::INPUT_PRESS
    } else {
        input_key::INPUT_RELEASE
    }
}

fn is_console_toggle_key(physical: PhysicalKey, logical: &Key) -> bool {
    physical == PhysicalKey::Code(KeyCode::Backquote)
        || matches!(logical, Key::Character(character) if matches!(character.as_str(), "`" | "~"))
}

struct Graphics {
    window: Arc<Window>,
    device: wgpu::Device,
    drawing: Drawing,
    camera: Camera,
    scene: LoadedScene,
    runtime: ScriptRuntime,
    console: ConsoleCommands,
    audio: Option<AudioPlayer>,
    audio_device: AudioDevice,
    player: usize,
    input: InputState,
    last_frame: Instant,
    /// When this frame was meant to start.
    frame_deadline: Instant,
    last_error: Option<String>,
    deferred_calls: usize,
    view_actor: usize,
    render_stats: RenderStats,
    frame_time_ms: f32,
    vertices_dirty: bool,
    /// Game time the renderer's animations have yet to follow.
    undrawn_seconds: f32,
    /// Scene textures to upload before the next frame.
    changed_textures: Vec<usize>,
    overlay_visible: bool,
    debug_console: DeveloperConsole,
    game_ui: Box<dyn DynFrontend>,
    pending_level_load: Option<PathBuf>,
    pending_level_travel: Option<String>,
    fly_camera_active: bool,
    egui: egui_winit::State,
    screenshot_dir: PathBuf,
    save_dir: PathBuf,
    last_save_slot: Option<u32>,
    pending_screenshots: Vec<Option<u32>>,
    cutscene_skip: CutsceneSkipState,
    canvas: canvas::CanvasPainter,
    gameplay_settings: GameplaySettings,
    graphics_settings: GraphicsSettings,
    display_settings: DisplaySettings,
    screen_flash: [f32; 4],
    /// The player's field of view reached half a turn; see
    /// [`view_shows_nothing`].
    view_is_empty: bool,
    /// The viewpoint actor lighting is gathered for: the player view's
    /// Unreal location and rotation.
    light_view: (Vec3, Rotator),
}

/// Starts a saved game's map and restores `saved` into it.
///
/// A save that keeps spawned actors holds the whole level, as retail's save
/// package does. Retail's `UGameEngine::LoadMap` spawns no `GameInfo` while
/// `LevelInfo.Game` is set and skips `InitGame` and the begin-play events for
/// a level that has begun play (HP2 `Engine.dll` `0x103a698e`, `0x103a6bbd`),
/// then logs the player in: `GameInfo.Login` returns the saved `PlayerPawn`
/// that has no `Player`, and `SpawnPlayActor` possesses it and sends the
/// accept events. Older saves leave spawned actors out, so their map starts
/// normally and the saved state is laid over the rebuilt player.
fn initialize_saved_runtime(
    scene: &mut LoadedScene,
    console: ConsoleCommands,
    in_hub_flow: bool,
    persistent: PersistentObjects,
    map: &str,
    saved: &[u8],
    mut external: impl FnMut(ActorAction) -> Result<()>,
) -> Result<(ScriptRuntime, usize)> {
    let mut deferred_calls = 0;
    if ScriptRuntime::saved_game_keeps_spawned_actors(saved)? {
        let mut runtime =
            initialize_runtime_with_console_unstarted(scene, console, in_hub_flow, persistent)?;
        let actions = runtime.restore_game(map, saved)?;
        deferred_calls +=
            apply_runtime_actions_with(scene, &mut runtime, actions, &mut external)?.1;
        let actions = runtime.dispatch_player_event("Possess", &[])?;
        deferred_calls +=
            apply_runtime_actions_with(scene, &mut runtime, actions, &mut external)?.1;
        deferred_calls += resolve_player_game_state(scene, &mut runtime, None, &mut external)?;
        let actions = runtime.initialize_player_hud()?;
        deferred_calls +=
            apply_runtime_actions_with(scene, &mut runtime, actions, &mut external)?.1;
        return Ok((runtime, deferred_calls));
    }
    let mut runtime =
        initialize_runtime_with_console(scene, console, in_hub_flow, persistent, |_| Ok(()))?;
    let actions = runtime.dispatch_player_event("Possess", &[])?;
    deferred_calls += apply_runtime_actions_with(scene, &mut runtime, actions, |_| Ok(()))?.1;
    let actions = runtime.initialize_player_hud()?;
    deferred_calls += apply_runtime_actions_with(scene, &mut runtime, actions, |_| Ok(()))?.1;
    let actions = runtime.restore_game(map, saved)?;
    deferred_calls += apply_runtime_actions_with(scene, &mut runtime, actions, external)?.1;
    Ok((runtime, deferred_calls))
}

impl Graphics {
    fn new(
        window: Arc<Window>,
        scene: LoadedScene,
        renderer_override: Option<RendererSettings>,
        setup: &RunSetup,
    ) -> Result<Self> {
        Self::new_inner(
            window,
            scene,
            None,
            None,
            renderer_override,
            false,
            None,
            PersistentObjects::new(None),
            setup,
        )
    }

    /// Starts a new game in `slot` on `scene`, as the frontend's New Game
    /// does: the level starts in the hub flow, is saved to the slot at once,
    /// and later levels save there.
    fn new_game(
        window: Arc<Window>,
        scene: LoadedScene,
        slot: u32,
        renderer_override: Option<RendererSettings>,
        setup: &RunSetup,
    ) -> Result<Self> {
        let mut graphics = Self::new_inner(
            window,
            scene,
            None,
            None,
            renderer_override,
            true,
            None,
            PersistentObjects::new(None),
            setup,
        )?;
        graphics.last_save_slot = Some(slot);
        if let Err(error) = graphics.save_game(slot) {
            error!(
                slot,
                error = format!("{error:#}"),
                "could not save new level"
            );
            graphics.last_error = Some(format!("could not save new level: {error:#}"));
        }
        Ok(graphics)
    }

    /// Starts the game in a saved game's scene, restoring `bytes` as the
    /// in-game load does.
    fn new_from_save(
        window: Arc<Window>,
        scene: LoadedScene,
        bytes: &[u8],
        renderer_override: Option<RendererSettings>,
        setup: &RunSetup,
    ) -> Result<Self> {
        Self::new_inner(
            window,
            scene,
            Some(bytes),
            None,
            renderer_override,
            true,
            None,
            {
                let mut persistent = PersistentObjects::new(None);
                persistent.set_persistent_actors(read_persistent_actors(&setup.save_dir)?);
                persistent
            },
            setup,
        )?
        .arrived()
    }

    fn new_with_settings(
        window: Arc<Window>,
        scene: LoadedScene,
        graphics_settings: GraphicsSettings,
        in_hub_flow: bool,
        travel: Option<&PlayerTravelState>,
        persistent: PersistentObjects,
        setup: &RunSetup,
    ) -> Result<Self> {
        Self::new_inner(
            window,
            scene,
            None,
            Some(graphics_settings),
            None,
            in_hub_flow,
            travel,
            persistent,
            setup,
        )?
        .arrived()
    }

    fn new_with_save(
        window: Arc<Window>,
        scene: LoadedScene,
        bytes: &[u8],
        graphics_settings: GraphicsSettings,
        persistent: PersistentObjects,
        setup: &RunSetup,
    ) -> Result<Self> {
        Self::new_inner(
            window,
            scene,
            Some(bytes),
            Some(graphics_settings),
            None,
            true,
            None,
            persistent,
            setup,
        )?
        .arrived()
    }

    /// Ends the `LevelInfo.ServerTravel` that brought the player here. Level
    /// changes and `LoadGame` go through it, as does HP2's menu
    /// (`FEBook.Tick` calls `HPConsole.ChangeLevel`). Starting the game on a
    /// save does the same, so both ways to load it leave the same level.
    fn arrived(mut self) -> Result<Self> {
        self.runtime
            .finish_server_travel()
            .context("could not finish the level change")?;
        Ok(self)
    }

    fn new_inner(
        window: Arc<Window>,
        mut scene: LoadedScene,
        saved: Option<&[u8]>,
        graphics_settings: Option<GraphicsSettings>,
        renderer_override: Option<RendererSettings>,
        in_hub_flow: bool,
        travel: Option<&PlayerTravelState>,
        persistent: PersistentObjects,
        setup: &RunSetup,
    ) -> Result<Self> {
        let mut last_error = None;
        let game_root = scene
            .path
            .parent()
            .and_then(|directory| directory.parent())
            .context("map path must be inside the game's Maps directory")?
            .to_path_buf();
        let initial_size = window.inner_size();
        let resolutions = RESOLUTION_PRESETS
            .iter()
            .map(|(size, _)| (size[0], size[1]))
            .collect::<Vec<_>>();
        let settings = scene.settings().clone();
        let console = ConsoleCommands::production(
            &game_root,
            &settings,
            (initial_size.width, initial_size.height),
            resolutions,
        )
        .context("could not configure game console commands")?;
        let initialize_settings = graphics_settings.is_none();
        let graphics_settings = match graphics_settings {
            Some(settings) => settings,
            None => {
                let settings = GraphicsSettings::load(&console, renderer_override);
                if let Err(error) = settings.save(&console) {
                    last_error = Some(format!("could not initialize graphics settings: {error}"));
                }
                settings
            }
        };
        let gameplay_settings = GameplaySettings::load(&console);
        if initialize_settings && let Err(error) = gameplay_settings.save(&console) {
            last_error = Some(format!("could not initialize gameplay settings: {error}"));
        }
        let display_settings = graphics_settings.display();
        let screenshot_dir = settings.dir().join("Screenshots");
        let save_dir = setup.save_dir.clone();
        let (audio_device, audio_settings) = audio_settings(&scene);
        let mut audio = match AudioPlayer::new(
            audio_settings.music_volume,
            audio_settings.sound_volume,
            audio_settings.sound_latency,
        ) {
            Ok(audio) => Some(audio),
            Err(error) => {
                last_error = Some(error.to_string());
                None
            }
        };
        let (mut runtime, mut deferred_calls) = if let Some(saved) = saved {
            let map = map_identifier(&scene.path, &game_root)?;
            initialize_saved_runtime(
                &mut scene,
                console.clone(),
                in_hub_flow,
                persistent,
                &map,
                saved,
                |action| play_audio_action(audio.as_mut(), action),
            )?
        } else {
            (
                initialize_runtime_with_console(
                    &mut scene,
                    console.clone(),
                    in_hub_flow,
                    persistent,
                    |action| play_audio_action(audio.as_mut(), action),
                )?,
                0,
            )
        };
        runtime.preload_localized_packages();
        let player = runtime
            .player_actor()
            .context("the map has no registered PlayerPawn actor")?;
        if saved.is_none() {
            let possessed = (|| -> Result<()> {
                let actions = runtime.dispatch_player_event("Possess", &[])?;
                deferred_calls +=
                    apply_runtime_actions_with(&mut scene, &mut runtime, actions, |action| {
                        play_audio_action(audio.as_mut(), action)
                    })?
                    .1;
                Ok(())
            })();
            deferred_calls +=
                resolve_player_game_state(&mut scene, &mut runtime, travel, |action| {
                    play_audio_action(audio.as_mut(), action)
                })?;
            if let Err(error) = possessed.and_then(|()| {
                let actions = runtime.initialize_player_hud()?;
                deferred_calls +=
                    apply_runtime_actions_with(&mut scene, &mut runtime, actions, |action| {
                        play_audio_action(audio.as_mut(), action)
                    })?
                    .1;
                Ok(())
            }) {
                last_error = Some(format!("player initialization deferred: {error}"));
            }
        }
        let player_actor = scene
            .actors
            .get(player)
            .context("the registered player is missing from the scene")?;
        let player_location = player_actor.location.to_array();
        let player_rotation = [
            player_actor.rotation.pitch,
            player_actor.rotation.yaw,
            player_actor.rotation.roll,
        ];
        let fallback_view = PlayerView {
            actor: player,
            location: player_location,
            rotation: player_rotation,
            fov_degrees: 90.0,
            flash_fog: [0.0, 0.0, 0.0, 1.0],
        };
        let player_view = match runtime.player_view(fallback_view.location, fallback_view.rotation)
        {
            Ok((view, actions)) => {
                deferred_calls +=
                    apply_runtime_actions_with(&mut scene, &mut runtime, actions, |action| {
                        play_audio_action(audio.as_mut(), action)
                    })?
                    .1;
                view
            }
            Err(error) => {
                last_error = Some(format!("player camera deferred: {error}"));
                fallback_view
            }
        };
        scene.sync_particle_emitters(runtime.particle_emitters()?)?;
        scene.tick_particles(1.0 / 60.0);
        for (actor, emitted) in scene.particle_counts() {
            runtime.set_particle_counts(actor, emitted)?;
        }
        scene.sync_weapon_attachments(runtime.weapon_attachments()?)?;
        scene.refresh_moving_brushes()?;
        scene.refresh_mover_lightmaps()?;
        scene.animate_lights(runtime.level_time_seconds()?)?;
        scene.refresh_dynamic_lights()?;
        scene.refresh_corona_movers()?;
        let light_view = player_light_view(&player_view);
        scene.light_actors(light_view.0, light_view.1, 0.0, None)?;

        let size = nonzero_size(window.inner_size());
        let instance = wgpu::Instance::default();
        let surface = instance
            .create_surface(Arc::clone(&window))
            .context("failed to create the game render surface")?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .context("failed to find a compatible graphics adapter")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("OpenHP1 game device"),
            ..Default::default()
        }))
        .context("failed to create the graphics device")?;
        let mut config = surface
            .get_default_config(&adapter, size.width, size.height)
            .context("the graphics adapter does not support this surface")?;
        let linear_format = config.format.remove_srgb_suffix();
        if surface
            .get_capabilities(&adapter)
            .formats
            .contains(&linear_format)
        {
            config.format = linear_format;
        }
        // Frames queue for the display and each shows for a whole refresh. Without
        // vertical sync, macOS shows some for two refreshes, drops others, and
        // now and then keeps every window frame for 10-25 ms.
        config.present_mode = wgpu::PresentMode::Fifo;
        config.usage |= wgpu::TextureUsages::COPY_SRC;
        surface.configure(&device, &config);
        let presentation = Presentation::new(&device, config.format, graphics_settings.resolution);
        scene.render.light_rays = scene.actors_with_classes(setup.light_ray_classes);
        let renderer = Renderer::new_with_settings(
            &device,
            &queue,
            config.format,
            &scene.render,
            presentation.size(),
            graphics_settings.renderer,
        );
        let far = (renderer.bounds().radius().max(100.0) * 10.0).max(10_000.0);
        let camera = camera_from_player_view(
            player_view,
            PhysicalSize::new(presentation.size()[0], presentation.size()[1]),
            far,
        );
        let egui_context = egui::Context::default();
        let egui = egui_winit::State::new(
            egui_context.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(device.limits().max_texture_dimension_2d as usize),
        );
        let egui_renderer = egui_wgpu::Renderer::new(&device, config.format, Default::default());
        let game_ui = (setup.load_frontend)(
            &egui_context,
            FrontendLoad {
                game_root: &game_root,
                map: &scene.path,
                settings: &settings,
                save_dir: &save_dir,
                options: OptionsState {
                    graphics: graphics_settings,
                    gameplay: gameplay_settings,
                    music_volume: audio_settings.music_volume,
                    sound_volume: audio_settings.sound_volume,
                },
            },
        )?;
        let mut graphics = Self {
            window,
            drawing: Drawing::new(Painter {
                device: device.clone(),
                queue,
                surface,
                config,
                hidden: false,
                presentation,
                renderer,
                egui_renderer,
                stats: RenderStats::default(),
                error: None,
            }),
            device,
            camera,
            scene,
            runtime,
            console,
            audio,
            audio_device,
            player,
            input: InputState::default(),
            last_frame: Instant::now(),
            frame_deadline: Instant::now(),
            last_error,
            deferred_calls,
            view_actor: player_view.actor,
            render_stats: RenderStats::default(),
            frame_time_ms: 0.0,
            vertices_dirty: false,
            undrawn_seconds: 0.0,
            changed_textures: Vec::new(),
            overlay_visible: false,
            debug_console: DeveloperConsole::new(),
            game_ui,
            pending_level_load: None,
            pending_level_travel: None,
            fly_camera_active: false,
            egui,
            screenshot_dir,
            save_dir,
            last_save_slot: None,
            pending_screenshots: Vec::new(),
            cutscene_skip: CutsceneSkipState::Inactive,
            canvas: canvas::CanvasPainter::default(),
            gameplay_settings,
            graphics_settings,
            display_settings,
            screen_flash: player_view.flash_fog,
            view_is_empty: view_shows_nothing(&player_view),
            light_view,
        };
        graphics.refresh_key_axes();
        Ok(graphics)
    }

    fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        let painter = self.drawing.wait();
        painter.config.width = size.width;
        painter.config.height = size.height;
        painter.surface.configure(&painter.device, &painter.config);
    }

    fn mouse_button(&mut self, button: MouseButton, state: ElementState) {
        if !self.input.captured && state == ElementState::Pressed {
            self.capture_input();
        }
        let pressed = state == ElementState::Pressed;
        if let Some(key) = input_key::mouse_input_key(button)
            && self.console_input(key, input_action(pressed), 0.0)
            && pressed
        {
            return;
        }
        self.input.set_mouse_button(button, state);
    }

    /// Offers a key event to the script console, as `UEngine::InputEvent`
    /// (HP2 `Engine.dll` `0x1039c2f0`) does before the key bindings, followed
    /// by the characters it types, which `WinDrv`'s `WM_CHAR` handler
    /// (`0x1110bbeb`) sends to `UEngine::Key` except for Enter. Returns whether
    /// the console took a press; a release still reaches the bindings, which
    /// track held keys.
    fn console_key(&mut self, code: KeyCode, event: &winit::event::KeyEvent) -> bool {
        if !self.runtime.has_script_console() {
            return false;
        }
        let Some(key) = input_key::keyboard_input_key(code) else {
            return false;
        };
        let pressed = event.state == ElementState::Pressed;
        let handled = self.console_input(key, input_action(pressed), 0.0);
        if pressed && let Some(text) = &event.text {
            for character in text.chars().filter(|character| *character != '\r') {
                let Ok(character) = u8::try_from(u32::from(character)) else {
                    continue;
                };
                match self.runtime.console_key_type(character) {
                    Ok((_, actions)) => self.apply_actions(actions),
                    Err(error) => {
                        self.last_error = Some(format!("console KeyType failed: {error}"))
                    }
                }
            }
        }
        handled && pressed
    }

    /// Sends one input event to the script console and reports whether it
    /// handled it.
    fn console_input(&mut self, key: u8, action: u8, delta: f32) -> bool {
        if !self.runtime.has_script_console() {
            return false;
        }
        match self.runtime.console_key_event(key, action, delta) {
            Ok((handled, actions)) => {
                self.apply_actions(actions);
                handled
            }
            Err(error) => {
                self.last_error = Some(format!("console KeyEvent failed: {error}"));
                false
            }
        }
    }

    /// Captured mouse motion. `WinDrv` reports it as `IK_MouseX` and
    /// `IK_MouseY` axis events with upward motion positive (`0x1110c926`);
    /// motion the console does not take turns the player.
    fn mouse_motion(&mut self, delta: (f64, f64)) {
        if delta.0 != 0.0
            && !self.console_input(input_key::MOUSE_X, input_key::INPUT_AXIS, delta.0 as f32)
        {
            self.input.mouse_delta.0 += delta.0;
        }
        if delta.1 != 0.0
            && !self.console_input(input_key::MOUSE_Y, input_key::INPUT_AXIS, -delta.1 as f32)
        {
            self.input.mouse_delta.1 += delta.1;
        }
    }

    /// A wheel message, which `WinDrv` (`0x1110c616`) sends as an
    /// `IK_MouseW` axis event carrying `WM_MOUSEWHEEL`'s delta (120 a notch),
    /// then one press and release of `IK_MouseWheelUp` or `IK_MouseWheelDown`.
    fn console_wheel(&mut self, delta: MouseScrollDelta) {
        let up = match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 120.0,
            MouseScrollDelta::PixelDelta(position) => position.y as f32,
        };
        if up == 0.0 {
            return;
        }
        self.console_input(input_key::MOUSE_W, input_key::INPUT_AXIS, up);
        let key = if up > 0.0 {
            input_key::MOUSE_WHEEL_UP
        } else {
            input_key::MOUSE_WHEEL_DOWN
        };
        self.console_input(key, input_key::INPUT_PRESS, 0.0);
        self.console_input(key, input_key::INPUT_RELEASE, 0.0);
    }

    /// Re-reads the movement and button key bindings, which menus may have
    /// changed.
    fn refresh_key_axes(&mut self) {
        let lookup = |key: &str| self.console.config_value("User", "Engine.Input", key);
        self.input.key_axes = KeyAxes::from_config(lookup);
        self.input.key_buttons = KeyButtons::from_config(lookup);
    }

    fn capture_input(&mut self) {
        self.refresh_key_axes();
        let result = self
            .window
            .set_cursor_grab(CursorGrabMode::Locked)
            .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
        match result {
            Ok(()) => {
                self.window.set_cursor_visible(false);
                self.input.captured = true;
            }
            Err(error) => self.last_error = Some(format!("could not capture the mouse: {error}")),
        }
    }

    fn sync_input_capture(&mut self) {
        if input_should_be_captured(self.game_ui.is_open(), self.debug_console.is_open()) {
            self.capture_input();
        } else {
            self.release_input();
        }
    }

    fn release_input(&mut self) {
        self.input.clear();
        if let Err(error) = self.window.set_cursor_grab(CursorGrabMode::None) {
            self.last_error = Some(format!("could not release the mouse: {error}"));
        }
        self.window.set_cursor_visible(true);
        self.input.captured = false;
    }

    fn render(&mut self) -> RenderOutcome {
        if let Some(path) = self.pending_level_load.take() {
            return RenderOutcome::LoadLevel(path, None, None);
        }
        let now = Instant::now();
        let real_delta_time = (now - self.last_frame).as_secs_f32();
        let delta_time = real_delta_time.min(0.1);
        self.last_frame = now;
        self.frame_time_ms = delta_time * 1_000.0;
        let debug_fast_forward = self.input.keys.iter().copied().any(is_fast_forward_key);
        let mut input = if self.fly_camera_active {
            update_fly_camera(
                &mut self.camera,
                &self.input,
                delta_time,
                (self.drawing.wait().renderer.bounds().radius() * 0.35).max(200.0),
            );
            let _ = self.input.player_input(delta_time);
            PlayerInput::default()
        } else {
            self.input.player_input(delta_time)
        };
        if !self.gameplay_settings.jump_skips_cutscenes {
            self.cutscene_skip = CutsceneSkipState::Inactive;
        } else if self.cutscene_skip == CutsceneSkipState::Inactive && input.jump {
            if self.dispatch_cutscene_skip() {
                self.cutscene_skip = CutsceneSkipState::Cutscene;
            }
        } else if self.cutscene_skip == CutsceneSkipState::Cutscene
            && !self.dispatch_cutscene_skip()
        {
            self.cutscene_skip = CutsceneSkipState::Camera;
        }
        if self.cutscene_skip != CutsceneSkipState::Inactive {
            input = PlayerInput::default();
        }
        let ticks = if debug_fast_forward || self.cutscene_skip != CutsceneSkipState::Inactive {
            DEBUG_FAST_FORWARD_TICKS
        } else {
            1
        };
        if !self.game_ui.pauses_game() {
            let outcome = run_frame_ticks(
                self,
                ticks,
                |app| {
                    app.undrawn_seconds += delta_time;
                    app.update_animations(delta_time);
                    app.update_runtime(delta_time, input);
                    input = repeated_player_input(input);
                    if app.cutscene_skip == CutsceneSkipState::Cutscene
                        && !app.dispatch_cutscene_skip()
                    {
                        app.cutscene_skip = CutsceneSkipState::Camera;
                    } else if app.cutscene_skip == CutsceneSkipState::Camera
                        && !app.cutscene_camera_transition_active()
                    {
                        app.cutscene_skip = CutsceneSkipState::Inactive;
                        return debug_fast_forward;
                    }
                    true
                },
                Self::apply_console_commands,
            );
            if !matches!(outcome, RenderOutcome::Continue) {
                return outcome;
            }
        }
        if let Some(url) = self.pending_level_travel.take() {
            if console::commands::is_restart_travel(&url) {
                return RenderOutcome::LoadLevel(
                    self.scene.path.clone(),
                    self.last_save_slot,
                    None,
                );
            }
            // `LoadGame` travels to a save file rather than a map.
            if let Some(slot) = openhp1_runtime::save_url_slot(&url) {
                match self.open_save(slot) {
                    Ok(saved) => return RenderOutcome::Load(saved),
                    Err(error) => {
                        error!(error = format!("{error:#}"), "could not open saved game");
                        self.last_error = Some(format!("could not open saved game: {error:#}"));
                    }
                }
            } else {
                match console::commands::resolve_travel(&self.scene.path, &self.scene.levels, &url)
                {
                    Ok(path) => match self.runtime.player_travel_state() {
                        Ok(travel) => {
                            return RenderOutcome::LoadLevel(
                                path,
                                self.last_save_slot,
                                Some(travel),
                            );
                        }
                        Err(error) => {
                            self.last_error = Some(format!(
                                "could not preserve player state while travelling: {error}"
                            ));
                        }
                    },
                    Err(error) => {
                        self.last_error = Some(format!("could not travel to {url}: {error:#}"))
                    }
                }
            }
        }
        self.update_audio();
        match self.runtime.update_player_hud_game() {
            Ok(actions) => self.apply_actions(actions),
            Err(error) => self.last_error = Some(format!("HUD update failed: {error}")),
        }
        if let Ok(player) = self.runtime.player_ui_state() {
            self.game_ui.set_player_state(player);
        }
        match self.scene.refresh_moving_brushes() {
            Ok(true) => self.vertices_dirty = true,
            Ok(false) => {}
            Err(error) => {
                self.last_error = Some(format!("moving brush placement failed: {error:#}"));
            }
        }
        match self.scene.refresh_mover_lightmaps() {
            Ok(true) => self.vertices_dirty = true,
            Ok(false) => {}
            Err(error) => {
                self.last_error = Some(format!("mover lighting failed: {error:#}"));
            }
        }
        match self
            .runtime
            .level_time_seconds()
            .map_err(anyhow::Error::from)
            .and_then(|time| self.scene.animate_lights(time))
        {
            Ok(true) => self.vertices_dirty = true,
            Ok(false) => {}
            Err(error) => {
                self.last_error = Some(format!("light animation failed: {error:#}"));
            }
        }
        let renderer = self.graphics_settings.renderer;
        self.scene
            .set_spell_light(renderer.mode == RendererMode::Modern && renderer.spell_light);
        match self.scene.refresh_dynamic_lights() {
            Ok(true) => self.vertices_dirty = true,
            Ok(false) => {}
            Err(error) => {
                self.last_error = Some(format!("dynamic lighting failed: {error:#}"));
            }
        }
        match self.scene.refresh_corona_movers() {
            Ok(true) => self.vertices_dirty = true,
            Ok(false) => {}
            Err(error) => {
                self.last_error = Some(format!("corona mover update failed: {error:#}"));
            }
        }
        let (eye, rotation) = self.light_view;
        let painter = self.drawing.wait();
        self.render_stats = painter.stats;
        if let Some(error) = painter.error.take() {
            self.last_error = Some(error);
        }
        painter
            .renderer
            .advance_time(std::mem::take(&mut self.undrawn_seconds));
        let drawn = painter.renderer.drawn_actors(
            &self.scene.render,
            &self.camera,
            painter.presentation.size(),
        );
        match self
            .scene
            .light_actors(eye, rotation, real_delta_time, drawn.as_deref())
        {
            Ok(true) => self.vertices_dirty = true,
            Ok(false) => {}
            Err(error) => {
                self.last_error = Some(format!("actor lighting failed: {error:#}"));
            }
        }
        self.upload_textures();
        if self.vertices_dirty {
            self.update_vertices();
        }
        match self.apply_console_commands() {
            RenderOutcome::Continue => {}
            outcome => return outcome,
        }

        // A window known to be hidden is asked for here, so that nothing is
        // drawn until it shows again. Otherwise the drawing thread asks, as
        // the answer may take until the display is done with an older frame.
        let painter = self.drawing.wait();
        let mut frame = None;
        if painter.hidden {
            frame = painter.next_frame();
            if painter.hidden {
                painter.submit_pending_writes();
                return RenderOutcome::Continue;
            }
        }

        self.draw_frame(frame, self.screen_flash);
        match self.game_ui.take_action() {
            Some(FrontendAction::Exit) => RenderOutcome::Exit,
            Some(FrontendAction::LoadSave(slot)) => match self.open_save(slot) {
                Ok(saved) => RenderOutcome::Load(saved),
                Err(error) => {
                    error!(error = format!("{error:#}"), "could not open saved game");
                    self.last_error = Some(format!("could not open saved game: {error:#}"));
                    RenderOutcome::Continue
                }
            },
            Some(FrontendAction::LoadLevel(level)) => RenderOutcome::LoadLevel(
                self.scene
                    .path
                    .parent()
                    .expect("loaded map has a parent directory")
                    .join(level),
                None,
                None,
            ),
            Some(FrontendAction::NewGame { slot, map }) => {
                // What the last game's levels remember is not this one's.
                self.runtime.clear_persistent_actors();
                RenderOutcome::LoadLevel(
                    self.scene
                        .path
                        .parent()
                        .expect("loaded map has a parent directory")
                        .join(map),
                    Some(slot),
                    None,
                )
            }
            Some(FrontendAction::PlayUiSound(clip)) => {
                if let Some(audio) = self.audio.as_mut()
                    && let Err(error) = audio.play_sound(
                        self.player,
                        &clip,
                        self.camera.position.to_array(),
                        3,
                        3.2,
                        false,
                        2_000.0,
                        1.0,
                        SoundFlags {
                            looping: clip.looping(),
                            disable_3d: false,
                        },
                    )
                {
                    self.last_error = Some(format!("could not play story narration: {error}"));
                }
                RenderOutcome::Continue
            }
            Some(FrontendAction::CallPlayerFunction {
                name,
                arguments,
                capture_input,
            }) => {
                self.dispatch_player_function(name, &arguments);
                if capture_input {
                    self.capture_input();
                }
                RenderOutcome::Continue
            }
            Some(FrontendAction::Resume) => {
                self.capture_input();
                RenderOutcome::Continue
            }
            Some(FrontendAction::ApplyGraphics(settings)) => {
                self.apply_graphics_settings(settings);
                RenderOutcome::Continue
            }
            Some(FrontendAction::SaveGraphics(settings)) => {
                self.apply_graphics_settings(settings);
                if let Err(error) = settings.save(&self.console) {
                    self.last_error = Some(format!("could not save graphics settings: {error}"));
                }
                RenderOutcome::Continue
            }
            Some(FrontendAction::SaveGameplay(settings)) => {
                self.gameplay_settings = settings;
                if let Err(error) = settings.save(&self.console) {
                    self.last_error = Some(format!("could not save gameplay settings: {error}"));
                }
                RenderOutcome::Continue
            }
            Some(FrontendAction::SetMusicVolume(volume)) => {
                self.console.console_command(
                    self.player,
                    "PlayerPawn",
                    &format!("set ini:Engine.Engine.AudioDevice MusicVolume {volume}"),
                );
                self.console
                    .console_command(self.player, "PlayerPawn", "FLUSH");
                RenderOutcome::Continue
            }
            Some(FrontendAction::SetSoundVolume(volume)) => {
                self.console.console_command(
                    self.player,
                    "PlayerPawn",
                    &format!("set ini:Engine.Engine.AudioDevice SoundVolume {volume}"),
                );
                self.console
                    .console_command(self.player, "PlayerPawn", "FLUSH");
                RenderOutcome::Continue
            }
            None => RenderOutcome::Continue,
        }
    }

    /// Runs the UI passes and hands the frame to the drawing thread. Without
    /// a `frame` that thread asks the window for one.
    fn draw_frame(&mut self, frame: Option<wgpu::SurfaceTexture>, flash: [f32; 4]) {
        let egui_context = self.egui.egui_ctx().clone();
        let mut egui_input = self.egui.take_egui_input(&self.window);
        let painter = self.drawing.wait();
        painter.presentation.transform_input(
            &mut egui_input,
            [painter.config.width, painter.config.height],
            self.window.scale_factor() as f32,
        );
        let render_size = painter.presentation.size();
        let canvas_size = self.graphics_settings.hud_scale.canvas_size(render_size);
        let canvas = if self.game_ui.draws_script_canvas() {
            let [width, height] = canvas_size;
            match self.runtime.render_canvas(width, height) {
                Ok((canvas, actions)) => {
                    self.apply_actions(actions);
                    canvas
                }
                Err(error) => {
                    self.last_error = Some(format!("Canvas overlay failed: {error}"));
                    CanvasFrame::default()
                }
            }
        } else {
            CanvasFrame::default()
        };
        let canvas_layers = self.canvas.layers(&canvas.actors);
        let painter = self.drawing.wait();
        painter
            .renderer
            .prepare_overlay_layers(&self.device, render_size, canvas_layers.len());
        let layer_textures = self.canvas.layer_textures(
            &mut painter.egui_renderer,
            &self.device,
            &painter.renderer,
            canvas_layers.len(),
        );
        let painted_layers = canvas_layers
            .iter()
            .map(|layer| layer.after_tiles)
            .zip(layer_textures)
            .collect::<Vec<_>>();
        let egui_output = egui_context.run_ui(egui_input, |ui| {
            self.canvas.paint(
                ui.ctx(),
                &mut self.scene,
                &canvas.tiles,
                &painted_layers,
                egui::vec2(
                    render_size[0] as f32 / canvas_size[0] as f32,
                    render_size[1] as f32 / canvas_size[1] as f32,
                ),
                egui::vec2(render_size[0] as f32, render_size[1] as f32),
            );
            if let Some(error) = self.canvas.errors.pop() {
                self.last_error = Some(error);
            }
            self.game_ui.ui(ui.ctx());
            self.debug_overlay(ui.ctx());
            self.debug_console.ui(ui);
        });
        self.run_debug_console_commands();
        let mut platform_output = egui_output.platform_output;
        platform_output.cursor_icon =
            egui_cursor_icon(platform_output.cursor_icon, self.input.captured);
        self.egui
            .handle_platform_output(&self.window, platform_output);
        let paint_jobs = egui_context.tessellate(egui_output.shapes, egui_output.pixels_per_point);
        let mut textures_delta = egui_output.textures_delta;
        for draw in canvas_layers.iter().flat_map(|layer| &layer.draws) {
            if let Err(error) = self.scene.light_canvas_actor(draw.actor) {
                self.last_error = Some(format!("canvas actor lighting failed: {error:#}"));
            }
        }
        let overlay_actors = canvas_layers
            .iter()
            .map(|layer| {
                layer
                    .draws
                    .iter()
                    .filter_map(|draw| {
                        let (vertices, positions) =
                            self.scene.actor_render_positions(draw.actor)?;
                        let colors = self.scene.actor_render_colors(vertices.clone())?;
                        Some(openhp1_render::OverlayActor {
                            actor_index: draw.actor,
                            vertices,
                            positions: positions.to_vec(),
                            colors: colors.to_vec(),
                            clear_z: draw.clear_z,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let render_size = self.drawing.wait().presentation.size();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: render_size,
            pixels_per_point: egui_output.pixels_per_point,
        };
        let camera = self.camera.clone();
        let listener = self.scene.actors.get(self.player).map_or_else(
            || render_to_unreal(self.camera.position),
            |actor| actor.location,
        );
        let display_settings = self.display_settings;
        let flash = if self.view_is_empty && !self.fly_camera_active {
            [0.0; 4]
        } else {
            self.graphics_settings.visible_flash(flash)
        };
        let color_depth =
            if self.graphics_settings.renderer.mode == openhp1_render::RendererMode::Classic {
                self.graphics_settings.color_depth
            } else {
                ColorDepth::TrueColor
            };
        let pending_screenshots = std::mem::take(&mut self.pending_screenshots);
        let screenshot_dir = self.screenshot_dir.clone();
        self.drawing.start(move |painter| {
            let frame = frame.or_else(|| painter.next_frame());
            let Painter {
                device,
                queue,
                config,
                presentation,
                renderer,
                egui_renderer,
                stats,
                error: last_error,
                ..
            } = painter;
            for (id, deltas) in &textures_delta.set {
                for delta in deltas {
                    egui_renderer.update_texture(device, queue, *id, delta);
                }
            }
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("OpenHP1 game frame"),
            });
            *stats = renderer.render(
                queue,
                &mut encoder,
                presentation.view(),
                &camera,
                listener,
                render_size,
                display_settings,
                flash,
            );
            if !overlay_actors.is_empty() {
                stats.draw_calls += renderer.render_overlays(
                    device,
                    queue,
                    &mut encoder,
                    render_size,
                    &overlay_actors,
                );
            }
            let screenshots = match prepare_screenshots(
                device,
                &mut encoder,
                presentation.texture(),
                config.format,
                render_size[0],
                render_size[1],
                &screenshot_dir,
                pending_screenshots,
            ) {
                Ok(screenshots) => screenshots,
                Err(error) => {
                    *last_error = Some(format!("could not capture screenshot: {error}"));
                    Vec::new()
                }
            };
            let mut commands =
                egui_renderer.update_buffers(device, queue, &mut encoder, &paint_jobs, &screen);
            {
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("OpenHP1 diagnostics overlay"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: presentation.view(),
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                egui_renderer.render(&mut pass.forget_lifetime(), &paint_jobs, &screen);
            }
            if let Some(frame) = &frame {
                presentation.draw(
                    &mut encoder,
                    &frame.texture.create_view(&Default::default()),
                    [config.width, config.height],
                    color_depth,
                );
            }
            commands.push(encoder.finish());
            queue.submit(commands);
            for id in &textures_delta.free {
                egui_renderer.free_texture(id);
            }
            // epaint asserts in debug builds that no delta is dropped unhandled.
            textures_delta.clear();
            if let Some(frame) = frame {
                queue.present(frame);
            }
            for screenshot in screenshots {
                if let Err(error) = write_screenshot(device, screenshot) {
                    *last_error = Some(format!("could not save screenshot: {error}"));
                }
            }
        });
    }

    /// Draws the game's own loading screen, which stays on the window while
    /// the next level loads. Follows `UGameEngine::LoadMap`'s "LoadingScreen"
    /// (HP2 `Engine.dll` `0x103a561c`-`0x103a58f2`): fade the view to black by
    /// lowering `FlashFog.W` over the console's `FadeOutTime`, draw it black
    /// once, then draw it with the level marked as loading, which makes the
    /// console draw the picture.
    fn show_loading_screen(&mut self) {
        let fade_out = match self.runtime.begin_loading_screen() {
            Ok(Some(seconds)) => seconds,
            Ok(None) => return,
            Err(error) => {
                error!(%error, "could not start the loading screen");
                return;
            }
        };
        let mut flash = self.screen_flash;
        if fade_out > 0.0 {
            let mut drawn = Instant::now();
            while flash[3] > 0.0 {
                self.draw_frame(None, flash);
                self.drawing.wait();
                let now = Instant::now();
                flash[3] -= (now - drawn).as_secs_f32() / fade_out;
                drawn = now;
            }
        }
        flash[3] = 0.0;
        self.draw_frame(None, flash);
        if let Err(error) = self.runtime.show_loading_picture() {
            error!(%error, "could not show the loading picture");
        }
        self.draw_frame(None, flash);
        // Loading blocks this thread, so the picture must be on screen first.
        self.drawing.wait();
    }

    /// Reports a level that could not be loaded and returns to this one.
    fn loading_failed(&mut self, message: String) {
        self.last_error = Some(message);
        if let Err(error) = self.runtime.cancel_loading_screen() {
            error!(%error, "could not end the loading screen");
        }
        // The time spent loading is not game time.
        self.last_frame = Instant::now();
        self.window.request_redraw();
    }

    fn run_debug_console_commands(&mut self) {
        for input in self.debug_console.take_submitted() {
            let result = console::commands::execute(self, &input);
            self.debug_console.record_result(result);
        }
    }

    fn apply_graphics_settings(&mut self, settings: GraphicsSettings) {
        let resolution_changed = self.graphics_settings.resolution != settings.resolution;
        let renderer_changed = self.graphics_settings.renderer != settings.renderer;
        let painter = self.drawing.wait();
        if resolution_changed {
            painter
                .presentation
                .resize(&self.device, painter.config.format, settings.resolution);
        }
        if renderer_changed {
            painter.renderer.change_settings(
                &self.device,
                &painter.queue,
                &self.scene.render,
                painter.presentation.size(),
                settings.renderer,
            );
        } else if resolution_changed {
            painter
                .renderer
                .resize(&self.device, painter.presentation.size());
        }
        self.graphics_settings = settings;
        self.display_settings = settings.display();
        self.game_ui.set_graphics_settings(settings);
    }

    fn dispatch_player_function(&mut self, function: &str, arguments: &[Value]) {
        match self.runtime.dispatch_player_event(function, arguments) {
            Ok(actions) => self.apply_actions(actions),
            Err(error) => {
                self.last_error = Some(format!("could not apply {function}: {error:#}"));
            }
        }
    }

    fn apply_console_commands(&mut self) -> RenderOutcome {
        let mut exit = false;
        let mut load = None;
        for action in self.console.take_actions() {
            match action {
                ConsoleCommandAction::Exit => exit = true,
                ConsoleCommandAction::SetResolution { width, height } => {
                    let mut settings = self.graphics_settings;
                    settings.resolution = [width, height];
                    self.apply_graphics_settings(settings);
                }
                ConsoleCommandAction::SetMusicVolume(volume) => {
                    if let Some(audio) = self.audio.as_mut() {
                        audio.set_music_volume(f32::from(volume) / 255.0);
                    }
                }
                ConsoleCommandAction::SetSoundVolume(volume) => {
                    if let Some(audio) = self.audio.as_mut() {
                        audio.set_sound_volume(f32::from(volume) / 255.0);
                    }
                }
                ConsoleCommandAction::Flush { classic_brightness } => {
                    if let Some(brightness) = classic_brightness {
                        self.graphics_settings.classic_display.brightness = brightness;
                    }
                    let painter = self.drawing.wait();
                    painter
                        .renderer
                        .reload_scene(&self.device, &painter.queue, &self.scene.render);
                    self.display_settings = self.graphics_settings.display();
                    self.game_ui.set_graphics_settings(self.graphics_settings);
                }
                ConsoleCommandAction::Open(url) => {
                    if let Err(error) = open_url(&url) {
                        self.last_error = Some(format!("could not open {url}: {error}"));
                    }
                }
                ConsoleCommandAction::Screenshot { snapshot } => {
                    self.pending_screenshots.push(snapshot);
                }
                ConsoleCommandAction::SaveGame { slot } => {
                    let slot = active_save_slot(slot, self.last_save_slot);
                    if let Err(error) = self.save_game(slot) {
                        error!(slot, error = format!("{error:#}"), "could not save game");
                        self.last_error = Some(format!("could not save game: {error:#}"));
                    } else {
                        self.last_save_slot = Some(slot);
                    }
                }
                ConsoleCommandAction::LoadGame { slot } => {
                    match self
                        .runtime
                        .server_travel(&format!("Save{slot}.usa"), false)
                    {
                        Ok(actions) => self.apply_actions(actions),
                        Err(error) => {
                            error!(slot, %error, "LoadGame failed");
                            self.last_error = Some(format!("LoadGame {slot} failed: {error}"));
                        }
                    }
                }
                ConsoleCommandAction::OpenSave { slot } => {
                    match self.open_save(active_save_slot(slot, self.last_save_slot)) {
                        Ok(saved) => load = Some(saved),
                        Err(error) => {
                            error!(error = format!("{error:#}"), "could not open saved game");
                            self.last_error = Some(format!("could not open saved game: {error:#}"));
                        }
                    }
                }
            }
        }
        if exit {
            RenderOutcome::Exit
        } else if let Some(saved) = load {
            RenderOutcome::Load(saved)
        } else {
            RenderOutcome::Continue
        }
    }

    fn save_game(&mut self, slot: u32) -> Result<()> {
        let game_root = self
            .scene
            .path
            .parent()
            .and_then(|directory| directory.parent())
            .context("map path must be inside the game's Maps directory")?;
        let map = map_identifier(&self.scene.path, game_root)?;
        let bytes = self.runtime.save_game(&map)?;
        write_save_atomically(&self.save_path(slot), &bytes)?;
        write_persistent_actors(&self.save_dir, self.runtime.persistent_actors())
    }

    fn open_save(&self, slot: u32) -> Result<SavedGame> {
        let path = self.save_path(slot);
        let bytes =
            fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
        let map = ScriptRuntime::saved_game_map(&bytes)?;
        Ok(SavedGame { slot, map, bytes })
    }

    fn save_path(&self, slot: u32) -> PathBuf {
        self.save_dir.join(format!("save{slot}.usa"))
    }

    fn debug_overlay(&self, context: &egui::Context) {
        if !self.overlay_visible {
            return;
        }
        let player = self.scene.actors.get(self.player);
        let player_name = player.map_or("<missing>", |actor| actor.name.as_str());
        let location = player.map_or(Vec3::ZERO, |actor| actor.location);
        let camera_location = self
            .scene
            .actors
            .get(self.view_actor)
            .map_or(Vec3::ZERO, |actor| actor.location);
        let rotation = player.map_or([0; 3], |actor| {
            [
                actor.rotation.pitch,
                actor.rotation.yaw,
                actor.rotation.roll,
            ]
        });
        let capability_diagnostics = self
            .scene
            .actors
            .iter()
            .map(|actor| actor.diagnostics.len())
            .sum::<usize>();
        egui::Window::new(format!(
            "{} diagnostics",
            self.scene.settings().config_name()
        ))
        .default_pos([12.0, 12.0])
        .resizable(false)
        .show(context, |ui| {
            ui.monospace(format!(
                "{}  {:.1} ms ({:.0} fps)",
                self.scene
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
                self.frame_time_ms,
                1_000.0 / self.frame_time_ms.max(0.001),
            ));
            ui.separator();
            ui.monospace(format!("player: {player_name} #{}", self.player));
            ui.monospace(format!(
                "location: {:.1}, {:.1}, {:.1}",
                location.x, location.y, location.z
            ));
            ui.monospace(format!(
                "rotation: {}, {}, {}",
                rotation[0], rotation[1], rotation[2]
            ));
            ui.monospace(format!("camera actor: #{}", self.view_actor));
            ui.monospace(if self.fly_camera_active {
                "camera mode: fly"
            } else {
                "camera mode: play"
            });
            ui.monospace(format!(
                "camera location: {:.1}, {:.1}, {:.1}",
                camera_location.x, camera_location.y, camera_location.z
            ));
            ui.separator();
            ui.monospace(format!(
                "{} actors  {} triangles  {} draw calls",
                self.runtime.active_actor_count(),
                self.scene.render.mesh.indices.len() / 3,
                self.render_stats.draw_calls
            ));
            ui.monospace(format!("{} deferred runtime calls", self.deferred_calls));
            ui.monospace(format!(
                "{capability_diagnostics} capability diagnostics (see log)"
            ));
            if self.input.keys.iter().copied().any(is_fast_forward_key) {
                ui.colored_label(
                    egui::Color32::YELLOW,
                    format!("{DEBUG_FAST_FORWARD_TICKS}x debug fast-forward"),
                );
            }
            if let Some(error) = &self.last_error {
                ui.colored_label(egui::Color32::LIGHT_RED, error);
            }
            ui.separator();
            ui.label("W/S or ↑/↓ move · A/D or ←/→ turn");
            ui.label("Right click/Ctrl/Space jump · Left click/Alt cast");
            ui.label("Mouse aims · Esc releases mouse · F1 toggles diagnostics");
            ui.label("Hold + or F to fast-forward normal game ticks at 16x");
        });
    }

    fn update_animations(&mut self, delta_time: f32) {
        match self
            .scene
            .tick_animations_with_completions(delta_time, false)
        {
            Ok((changed, completed)) => {
                for (actor, delta) in self.scene.take_root_motions() {
                    match self.runtime.apply_root_motion(actor, delta.to_array()) {
                        Ok(actions) => self.apply_actions(actions),
                        Err(error) => {
                            self.last_error = Some(format!("root motion failed: {error}"));
                        }
                    }
                }
                if changed {
                    self.vertices_dirty = true;
                }
                for actor in completed {
                    match self.runtime.animation_finished(actor) {
                        Ok(actions) => self.apply_actions(actions),
                        Err(error) => {
                            self.last_error = Some(format!("animation callback failed: {error}"));
                        }
                    }
                }
            }
            Err(error) => self.last_error = Some(format!("animation failed: {error:#}")),
        }
        if let Err(error) = openhp1_scene::sync_runtime_pose(&self.scene, &mut self.runtime) {
            self.last_error = Some(format!("animation pose sync failed: {error:#}"));
        }
        match self.scene.tick_textures(delta_time) {
            Ok((changed, materials_changed)) => {
                self.changed_textures.extend(changed);
                let scripted = self.tick_scripted_textures();
                self.changed_textures.extend(scripted);
                if materials_changed {
                    self.changed_textures.clear();
                    let painter = self.drawing.wait();
                    painter
                        .renderer
                        .reload_scene(&self.device, &painter.queue, &self.scene.render);
                }
            }
            Err(error) => self.last_error = Some(format!("texture animation failed: {error:#}")),
        }
    }

    /// Runs each scripted texture's `RenderTexture` event and redraws it, as
    /// `UScriptedTexture::Tick` does when the texture is drawn. Returns the
    /// scene textures that changed.
    fn tick_scripted_textures(&mut self) -> Vec<usize> {
        let mut changed = Vec::new();
        for texture in self.scene.scripted_textures() {
            let draws = match self.runtime.render_scripted_texture(&texture) {
                Ok((draws, actions)) => {
                    self.apply_actions(actions);
                    draws
                }
                Err(error) => {
                    self.last_error = Some(format!("RenderTexture failed: {error}"));
                    Vec::new()
                }
            };
            match self.scene.draw_scripted_texture(&texture, &draws) {
                Ok(textures) => changed.extend(textures),
                Err(error) => {
                    self.last_error = Some(format!("scripted texture failed: {error:#}"));
                }
            }
        }
        changed
    }

    fn update_runtime(&mut self, delta_time: f32, input: PlayerInput) {
        let finish_wizard_card_pickup = instant_card_pickup_ready(
            self.gameplay_settings.instant_pickup_wizard_cards,
            self.runtime.player_state_name(),
        );
        for (key, down) in (0..=u8::MAX).zip(self.input.keys_down()) {
            self.runtime.set_key_down(key, down);
        }
        let buttons = self.input.held_buttons();
        self.runtime
            .set_script_console(self.game_ui.script_console());
        match self
            .runtime
            .set_input_buttons(&buttons)
            .and_then(|_| self.runtime.set_player_input(input))
            .and_then(|_| self.runtime.tick(delta_time))
        {
            Ok(actions) => self.apply_actions(actions),
            Err(error) => self.last_error = Some(format!("runtime tick failed: {error}")),
        }
        if self.gameplay_settings.auto_learn_spells {
            match self.runtime.complete_active_spell_lesson() {
                Ok(actions) => self.apply_actions(actions),
                Err(error) => {
                    self.last_error =
                        Some(format!("could not auto-complete spell lesson: {error}"));
                }
            }
        }
        if finish_wizard_card_pickup {
            match self.runtime.complete_active_wizard_card_pickup() {
                Ok(actions) => self.apply_actions(actions),
                Err(error) => {
                    self.last_error = Some(format!("could not finish wizard card pickup: {error}"));
                }
            }
        }
        let Some(player) = self.scene.actors.get(self.player) else {
            self.last_error = Some("the player disappeared from the scene".to_owned());
            return;
        };
        let location = player.location.to_array();
        let rotation = [
            player.rotation.pitch,
            player.rotation.yaw,
            player.rotation.roll,
        ];
        match self.runtime.update_player_touches(location) {
            Ok(actions) => self.apply_actions(actions),
            Err(error) => self.last_error = Some(format!("trigger update failed: {error}")),
        }
        match self
            .audio_device
            .follows_player_song()
            .then(|| self.runtime.take_player_music())
            .transpose()
            .map(Option::flatten)
        {
            Ok(Some(music)) => {
                if let Some(audio) = self.audio.as_mut() {
                    let result = match music.clip {
                        Some(clip) => audio.play_music(&clip, 1.0),
                        None => {
                            audio.stop_music();
                            Ok(())
                        }
                    };
                    if let Err(error) = result {
                        self.last_error = Some(error.to_string());
                    }
                }
            }
            Ok(None) => {}
            Err(error) => self.last_error = Some(format!("music update failed: {error}")),
        }
        match self.runtime.particle_emitters().and_then(|emitters| {
            self.scene
                .sync_particle_emitters(emitters)
                .map_err(|error| openhp1_runtime::DispatchError::UnresolvedObject {
                    message: error.to_string(),
                })
        }) {
            Ok(topology_changed) => {
                if topology_changed || self.scene.tick_particles(delta_time) {
                    self.vertices_dirty = true;
                }
                for (actor, emitted) in self.scene.particle_counts() {
                    if let Err(error) = self.runtime.set_particle_counts(actor, emitted) {
                        self.last_error = Some(format!("particle count update failed: {error}"));
                        break;
                    }
                }
            }
            Err(error) => self.last_error = Some(format!("particle update failed: {error}")),
        }
        match self.runtime.weapon_attachments().and_then(|attachments| {
            self.scene
                .sync_weapon_attachments(attachments)
                .map_err(|error| openhp1_runtime::DispatchError::UnresolvedObject {
                    message: error.to_string(),
                })
        }) {
            Ok(true) => self.vertices_dirty = true,
            Ok(false) => {}
            Err(error) => self.last_error = Some(format!("weapon attachment failed: {error}")),
        }
        match self.runtime.player_view(location, rotation) {
            Ok((view, actions)) => {
                self.apply_actions(actions);
                self.view_actor = view.actor;
                self.screen_flash = view.flash_fog;
                self.view_is_empty = view_shows_nothing(&view);
                self.light_view = player_light_view(&view);
                if !self.fly_camera_active {
                    self.camera = camera_from_player_view(
                        view,
                        PhysicalSize::from(valid_size(self.graphics_settings.resolution)),
                        self.camera.far,
                    );
                    if self.scene.update_sprite_billboards(
                        Vec3::from_array(view.location),
                        Rotator {
                            pitch: view.rotation[0],
                            yaw: view.rotation[1],
                            roll: view.rotation[2],
                        },
                        self.camera.near,
                    ) {
                        self.vertices_dirty = true;
                    }
                }
            }
            Err(error) => self.last_error = Some(format!("player camera failed: {error}")),
        }
        self.update_lumos_surfaces();
    }

    /// HP2's `Render.dll` reads the viewport player's Lumos fields every frame
    /// to reveal and fade Lumos BSP surfaces in the camera's zone.
    fn update_lumos_surfaces(&mut self) {
        let player = match self.runtime.player_lumos() {
            Ok(player) => player,
            Err(error) => {
                self.last_error = Some(format!("could not read the player's Lumos state: {error}"));
                None
            }
        };
        let view_zone = self.scene.zone_at(self.camera.position);
        if self.scene.update_lumos_surfaces(player, view_zone) {
            self.vertices_dirty = true;
        }
    }

    fn dispatch_cutscene_skip(&mut self) -> bool {
        match self.runtime.skip_active_cutscene() {
            Ok(Some(actions)) => {
                self.apply_actions(actions);
                true
            }
            Ok(None) => false,
            Err(error) => {
                self.last_error = Some(format!("could not skip cutscene: {error}"));
                false
            }
        }
    }

    fn cutscene_camera_transition_active(&mut self) -> bool {
        match self.runtime.cutscene_camera_transition_active() {
            Ok(active) => active,
            Err(error) => {
                self.last_error = Some(format!("could not finish cutscene camera: {error}"));
                false
            }
        }
    }

    fn update_audio(&mut self) {
        let Some(audio) = self.audio.as_mut() else {
            return;
        };
        let actor_positions = self
            .scene
            .actors
            .iter()
            .map(|actor| unreal_to_render(actor.location).to_array())
            .collect::<Vec<_>>();
        audio.update(
            self.camera.position.to_array(),
            camera_orientation(&self.camera),
            &actor_positions,
        );
    }

    fn apply_actions(&mut self, actions: Vec<ActorAction>) {
        let audio = &mut self.audio;
        let game_ui = &mut self.game_ui;
        let pending_level_travel = &mut self.pending_level_travel;
        let mut opened_ui = false;
        match apply_runtime_actions_with(&mut self.scene, &mut self.runtime, actions, |action| {
            let action = match game_ui.handle_actor_action(action)? {
                ActorActionOutcome::Handled { opened_ui: opened } => {
                    opened_ui |= opened;
                    return Ok(());
                }
                ActorActionOutcome::NotHandled(action) => action,
            };
            match action {
                ActorAction::ClientTravel { url, .. } => {
                    *pending_level_travel = Some(url);
                    Ok(())
                }
                action => play_audio_action(audio.as_mut(), action),
            }
        }) {
            Ok((_, deferred, transformed)) => {
                self.deferred_calls += deferred;
                if transformed {
                    self.vertices_dirty = true;
                }
            }
            Err(error) => self.last_error = Some(format!("runtime action failed: {error:#}")),
        }
        if opened_ui {
            self.release_input();
        }
    }

    /// Uploads the textures this frame's ticks changed.
    fn upload_textures(&mut self) {
        self.changed_textures.sort_unstable();
        self.changed_textures.dedup();
        let painter = self.drawing.wait();
        if !painter.renderer.update_textures(
            &self.device,
            &painter.queue,
            &self.scene.render.textures,
            &self.changed_textures,
        ) {
            self.last_error = Some("animation changed the scene textures".to_owned());
        }
        self.changed_textures.clear();
    }

    fn update_vertices(&mut self) {
        self.vertices_dirty = false;
        let Painter {
            renderer, queue, ..
        } = self.drawing.wait();
        let changed_lightmaps = self.scene.take_changed_lightmaps();
        let scene_updated =
            renderer.update_scene_with_device(&self.device, queue, &self.scene.render);
        let lightmaps_updated = scene_updated
            && renderer.update_lightmaps(queue, &self.scene.render.lightmaps, &changed_lightmaps);
        if !scene_updated || !lightmaps_updated {
            renderer.reload_geometry(&self.device, queue, &self.scene.render, &changed_lightmaps);
        }
    }
}

fn active_save_slot(requested: u32, selected: Option<u32>) -> u32 {
    if requested == 99 {
        selected.unwrap_or(requested)
    } else {
        requested
    }
}

fn update_fly_camera(
    camera: &mut Camera,
    input: &InputState,
    delta_time: f32,
    movement_speed: f32,
) {
    camera.yaw += input.mouse_delta.0 as f32 * 0.004;
    camera.pitch = (camera.pitch - input.mouse_delta.1 as f32 * 0.004).clamp(-1.55, 1.55);

    let pressed = |key| input.keys.contains(&key) as u8 as f32;
    let movement = Vec3::new(
        pressed(KeyCode::KeyD) - pressed(KeyCode::KeyA),
        pressed(KeyCode::KeyE) - pressed(KeyCode::KeyQ),
        pressed(KeyCode::KeyW) - pressed(KeyCode::KeyS),
    )
    .normalize_or_zero();
    let fast = pressed(KeyCode::ShiftLeft).max(pressed(KeyCode::ShiftRight));
    let speed = movement_speed * (1.0 + fast * 3.0);
    camera.position +=
        (camera.forward() * movement.z + camera.right() * movement.x + Vec3::Y * movement.y)
            * speed
            * delta_time;
}

fn repeated_player_input(input: PlayerInput) -> PlayerInput {
    PlayerInput {
        mouse_x: 0.0,
        mouse_y: 0.0,
        alt_fire_pressed: false,
        alt_fire_released: false,
        space_pressed: false,
        space_released: false,
        jump: false,
        ..input
    }
}

/// Runs one frame's runtime ticks. `tick` returns whether to keep ticking.
/// The console commands a tick issued run before the next tick, as retail
/// runs them synchronously. In particular, HP2's queued save:
/// `UGameEngine::Tick` (HP2 `Engine.dll` `0x103a9bb7`-`0x103a9ce4`) writes
/// it and returns before the level ticks again. A fast-forwarded frame must
/// not tick on and snapshot a level-start cutscene that the save precedes.
fn run_frame_ticks<S>(
    state: &mut S,
    ticks: usize,
    mut tick: impl FnMut(&mut S) -> bool,
    mut apply_console_commands: impl FnMut(&mut S) -> RenderOutcome,
) -> RenderOutcome {
    for _ in 0..ticks {
        let keep_ticking = tick(state);
        let outcome = apply_console_commands(state);
        if !matches!(outcome, RenderOutcome::Continue) {
            return outcome;
        }
        if !keep_ticking {
            break;
        }
    }
    RenderOutcome::Continue
}

fn is_fast_forward_key(key: KeyCode) -> bool {
    matches!(key, KeyCode::Equal | KeyCode::NumpadAdd | KeyCode::KeyF)
}

fn open_url(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    };
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let mut command = Command::new("xdg-open");
    command.arg(url).spawn().map(|_| ())
}

fn play_audio_action(audio: Option<&mut AudioPlayer>, action: ActorAction) -> Result<()> {
    let Some(audio) = audio else {
        return Ok(());
    };
    match action {
        ActorAction::PlaySound {
            actor,
            clip,
            location,
            slot,
            volume,
            no_override,
            radius,
            pitch,
            disable_3d,
            looping,
        } => audio.play_sound(
            actor,
            &clip,
            unreal_to_render(Vec3::from_array(location)).to_array(),
            slot,
            volume,
            no_override,
            radius,
            pitch,
            SoundFlags {
                looping,
                disable_3d,
            },
        )?,
        ActorAction::ModifySound {
            actor,
            slot,
            parameter,
            value,
        } => {
            audio.modify_sound(actor, slot, parameter, value);
        }
        ActorAction::StopSound { actor, clip, slot } => {
            audio.stop_sound(actor, clip.as_ref(), slot)
        }
        ActorAction::PlayMusic {
            handle,
            path,
            fade_in,
            ..
        } => audio.play_music_stream(handle, &path, fade_in)?,
        ActorAction::StopMusic {
            handle, fade_out, ..
        } => audio.stop_music_stream(handle, fade_out),
        ActorAction::StopAllMusic { fade_out, .. } => audio.stop_all_music_streams(fade_out),
        _ => {}
    }
    Ok(())
}

fn camera_orientation(camera: &Camera) -> [f32; 4] {
    let forward = camera.forward();
    let right = camera.right();
    let up = Quat::from_axis_angle(forward, camera.roll) * right.cross(forward);
    Quat::from_mat3(&Mat3::from_cols(right, up, -forward)).to_array()
}

/// Whether the view cone holds nothing in front of the camera. From 180
/// degrees up `tan(FovAngle / 2)` is negative, so `FSceneNode`'s projection
/// scale is too, and the outcode test in HP2 `Render.dll` `0x10b0e488` puts
/// every point in front of the camera outside the view.
fn view_shows_nothing(view: &PlayerView) -> bool {
    view.fov_degrees >= 180.0
}

fn camera_from_player_view(view: PlayerView, viewport: PhysicalSize<u32>, far: f32) -> Camera {
    let aspect = viewport.width.max(1) as f32 / viewport.height.max(1) as f32;
    let rotation = view.rotation.map(|value| value as f32 * ROTATOR_RADIANS);
    Camera {
        position: unreal_to_render(Vec3::from_array(view.location)),
        yaw: rotation[1],
        pitch: rotation[0],
        roll: -rotation[2],
        vertical_fov: horizontal_to_vertical_fov(
            // Nothing is visible from 180 degrees up; the camera only has to
            // stay valid.
            view.fov_degrees.min(179.9).to_radians(),
            aspect.min(4.0 / 3.0),
        ),
        near: 1.0,
        far,
    }
}

fn horizontal_to_vertical_fov(horizontal: f32, aspect: f32) -> f32 {
    2.0 * ((horizontal * 0.5).tan() / aspect).atan()
}

/// The player view's Unreal location and rotation, from which actor lighting
/// is seen.
fn player_light_view(view: &PlayerView) -> (Vec3, Rotator) {
    (
        Vec3::from_array(view.location),
        Rotator {
            pitch: view.rotation[0],
            yaw: view.rotation[1],
            roll: view.rotation[2],
        },
    )
}

fn nonzero_size(size: PhysicalSize<u32>) -> PhysicalSize<u32> {
    PhysicalSize::new(size.width.max(1), size.height.max(1))
}

fn map_identifier(map: &Path, game_root: &Path) -> Result<String> {
    let identifier = map
        .strip_prefix(game_root)
        .context("map path is outside the game root")?;
    if !identifier
        .components()
        .all(|component| matches!(component, std::path::Component::Normal(_)))
        || !identifier
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("unr"))
    {
        anyhow::bail!("map path `{}` is not a relative .unr map", map.display());
    }
    Ok(identifier.to_string_lossy().to_string())
}

/// The end of the name of a file that holds one map's persistent actors.
/// Retail writes the same `<map>_pa.cache` (HP2 `Engine.dll` `0x103b9030`).
const PERSISTENT_ACTORS_SUFFIX: &str = "_pa.cache";

/// The persistent actor files in `save_dir`, with the map each is for.
fn persistent_actor_files(save_dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(save_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", save_dir.display()));
        }
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .with_context(|| format!("failed to read {}", save_dir.display()))?
            .path();
        let map = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(PERSISTENT_ACTORS_SUFFIX))
            .map(str::to_owned);
        if let Some(map) = map {
            files.push((map, path));
        }
    }
    Ok(files)
}

/// Reads what the save folder's levels remember. HP2's `Core.dll`
/// `LoadPersistentActorCache` (`0x10157e20`) copies the same files from the
/// save slot into the running game's cache.
fn read_persistent_actors(save_dir: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    persistent_actor_files(save_dir)?
        .into_iter()
        .map(|(map, path)| {
            let bytes =
                fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?;
            Ok((map, bytes))
        })
        .collect()
}

/// Replaces the save folder's persistent actor files with `actors`, as
/// `SavePersistentActorCache` (`0x10157790`) does whenever a game is saved.
fn write_persistent_actors(save_dir: &Path, actors: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    for (map, bytes) in actors {
        write_save_atomically(
            &save_dir.join(format!("{map}{PERSISTENT_ACTORS_SUFFIX}")),
            bytes,
        )?;
    }
    for (map, path) in persistent_actor_files(save_dir)? {
        if !actors.contains_key(&map) {
            fs::remove_file(&path)
                .with_context(|| format!("failed to remove {}", path.display()))?;
        }
    }
    Ok(())
}

fn write_save_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("save file has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("save file has no valid name")?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = parent.join(format!(".{name}.{}.{}.tmp", std::process::id(), nonce));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .with_context(|| format!("failed to create {}", temporary.display()))?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("failed to write {}", temporary.display()));
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("failed to replace {}", path.display()));
    }
    Ok(())
}

struct ScreenshotReadback {
    path: PathBuf,
    buffer: wgpu::Buffer,
    bytes_per_row: u32,
    width: u32,
    height: u32,
    bgra: bool,
}

fn prepare_screenshots(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    directory: &Path,
    snapshots: Vec<Option<u32>>,
) -> Result<Vec<ScreenshotReadback>> {
    let bgra = match format.remove_srgb_suffix() {
        wgpu::TextureFormat::Bgra8Unorm => true,
        wgpu::TextureFormat::Rgba8Unorm => false,
        format => anyhow::bail!("surface format {format:?} cannot be saved as a BMP"),
    };
    let row_bytes = width.checked_mul(4).context("screenshot row is too wide")?;
    let bytes_per_row = (row_bytes + 255) & !255;
    let size = u64::from(bytes_per_row)
        .checked_mul(u64::from(height))
        .context("screenshot is too large")?;
    snapshots
        .into_iter()
        .map(|snapshot| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("OpenHP1 screenshot readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(bytes_per_row),
                        rows_per_image: Some(height),
                    },
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            Ok(ScreenshotReadback {
                path: next_screenshot_path(directory, snapshot)?,
                buffer,
                bytes_per_row,
                width,
                height,
                bgra,
            })
        })
        .collect()
}

fn next_screenshot_path(directory: &Path, snapshot: Option<u32>) -> Result<PathBuf> {
    fs::create_dir_all(directory)
        .with_context(|| format!("could not create {}", directory.display()))?;
    let prefix = snapshot.map_or_else(|| "Shot".to_owned(), |value| format!("Snap{value}"));
    for index in 0..=u16::MAX {
        let path = directory.join(format!("{prefix}{index:04}.bmp"));
        if !path.exists() {
            return Ok(path);
        }
    }
    anyhow::bail!("all screenshot names for {prefix} are in use")
}

fn write_screenshot(device: &wgpu::Device, screenshot: ScreenshotReadback) -> Result<()> {
    let slice = screenshot.buffer.slice(..);
    let (sender, receiver) = mpsc::sync_channel(1);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .context("GPU readback failed")?;
    receiver
        .recv()
        .context("GPU screenshot readback was cancelled")?
        .context("GPU screenshot readback failed")?;
    let mapped = slice
        .get_mapped_range()
        .context("GPU screenshot mapping failed")?;
    let bmp = bmp_bytes(
        &mapped,
        screenshot.bytes_per_row,
        screenshot.width,
        screenshot.height,
        screenshot.bgra,
    )?;
    drop(mapped);
    screenshot.buffer.unmap();
    let temporary = screenshot.path.with_extension("tmp");
    fs::write(&temporary, bmp)
        .with_context(|| format!("could not write {}", temporary.display()))?;
    fs::rename(&temporary, &screenshot.path)
        .with_context(|| format!("could not finalize {}", screenshot.path.display()))?;
    Ok(())
}

fn bmp_bytes(
    pixels: &[u8],
    bytes_per_row: u32,
    width: u32,
    height: u32,
    bgra: bool,
) -> Result<Vec<u8>> {
    let row_bytes = usize::try_from(width.checked_mul(4).context("screenshot row is too wide")?)?;
    let bytes_per_row = usize::try_from(bytes_per_row)?;
    let height = usize::try_from(height)?;
    if bytes_per_row < row_bytes
        || pixels.len()
            < bytes_per_row
                .checked_mul(height)
                .context("screenshot is too large")?
    {
        anyhow::bail!("screenshot readback has an invalid row layout");
    }
    let image_size = row_bytes
        .checked_mul(height)
        .context("screenshot is too large")?;
    let file_size = 54_usize
        .checked_add(image_size)
        .context("screenshot is too large")?;
    let width = i32::try_from(width)?;
    let height = i32::try_from(height)?;
    let mut output = Vec::with_capacity(file_size);
    output.extend(b"BM");
    output.extend(u32::try_from(file_size)?.to_le_bytes());
    output.extend([0; 4]);
    output.extend(54_u32.to_le_bytes());
    output.extend(40_u32.to_le_bytes());
    output.extend(width.to_le_bytes());
    output.extend((-height).to_le_bytes());
    output.extend(1_u16.to_le_bytes());
    output.extend(32_u16.to_le_bytes());
    output.extend(0_u32.to_le_bytes());
    output.extend(u32::try_from(image_size)?.to_le_bytes());
    output.extend([0; 16]);
    for source in pixels.chunks(bytes_per_row).take(height as usize) {
        for pixel in source[..row_bytes].chunks_exact(4) {
            let [red, green, blue, alpha] = if bgra {
                [pixel[2], pixel[1], pixel[0], pixel[3]]
            } else {
                [pixel[0], pixel[1], pixel[2], pixel[3]]
            };
            output.extend([blue, green, red, alpha]);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redraw_deadlines_keep_sixty_hertz_and_never_sleep_after_overruns() {
        let deadline = Instant::now();
        // A late wake-up does not move the next frame.
        assert_eq!(
            next_redraw_deadline(deadline, deadline + Duration::from_millis(1)),
            deadline + FRAME_INTERVAL
        );
        assert_eq!(
            next_redraw_deadline(deadline, deadline + Duration::from_millis(20)),
            deadline + Duration::from_millis(20)
        );
    }

    #[test]
    fn menus_and_console_release_cursor_capture() {
        assert!(input_should_be_captured(false, false));
        assert!(!input_should_be_captured(true, false));
        assert!(!input_should_be_captured(false, true));
    }

    #[test]
    fn captured_mouse_hides_egui_cursor() {
        assert_eq!(
            egui_cursor_icon(egui::CursorIcon::Default, true),
            egui::CursorIcon::None
        );
        assert_eq!(
            egui_cursor_icon(egui::CursorIcon::PointingHand, false),
            egui::CursorIcon::PointingHand
        );
    }

    #[test]
    fn ctrl_alt_force_releases_the_mouse() {
        assert!(is_force_release_chord(
            ModifiersState::CONTROL | ModifiersState::ALT
        ));
        assert!(is_force_release_chord(
            ModifiersState::CONTROL | ModifiersState::ALT | ModifiersState::SHIFT
        ));
        assert!(!is_force_release_chord(ModifiersState::CONTROL));
        assert!(!is_force_release_chord(ModifiersState::ALT));
    }

    #[test]
    fn captured_gameplay_input_bypasses_egui_consumption() {
        assert!(!egui_consumes_game_input(true, true));
        assert!(egui_consumes_game_input(true, false));
        assert!(!egui_consumes_game_input(false, false));
    }

    #[test]
    fn instant_card_pickup_waits_until_the_pickup_state_was_already_active() {
        assert!(!instant_card_pickup_ready(true, Some("PlayerWalking")));
        assert!(instant_card_pickup_ready(true, Some("PickingUpWizardCard")));
        assert!(!instant_card_pickup_ready(
            false,
            Some("PickingUpWizardCard")
        ));
    }

    #[test]
    fn preserves_the_authored_vertical_view_on_widescreen() {
        let camera = camera_from_player_view(
            PlayerView {
                actor: 7,
                location: [10.0, 20.0, 30.0],
                rotation: [8_192, 16_384, -8_192],
                fov_degrees: 90.0,
                flash_fog: [0.0, 0.0, 0.0, 1.0],
            },
            PhysicalSize::new(1600, 900),
            10_000.0,
        );
        assert_eq!(camera.position, Vec3::new(20.0, 30.0, -10.0));
        assert!((camera.yaw - TAU * 0.25).abs() < 0.000_001);
        assert!((camera.pitch - TAU * 0.125).abs() < 0.000_001);
        assert!((camera.roll - TAU * 0.125).abs() < 0.000_001);
        assert!((camera.vertical_fov - 2.0 * (1.0_f32 / (4.0 / 3.0)).atan()).abs() < 0.000_001);
    }

    #[test]
    fn a_view_past_half_a_turn_shows_nothing_and_keeps_a_valid_camera() {
        let view = |fov_degrees| PlayerView {
            actor: 7,
            location: [0.0; 3],
            rotation: [0; 3],
            fov_degrees,
            flash_fog: [0.0, 0.0, 0.0, 1.0],
        };
        assert!(!view_shows_nothing(&view(179.9)));
        for fov_degrees in [180.0, 200.0] {
            let view = view(fov_degrees);
            assert!(view_shows_nothing(&view));
            let camera = camera_from_player_view(view, PhysicalSize::new(800, 600), 1_000.0);
            assert!(camera.vertical_fov > 0.0 && camera.vertical_fov < TAU / 2.0);
        }
    }

    #[test]
    fn maps_desktop_controls_to_original_input_axes() {
        let mut input = InputState::default();
        input.set_key(KeyCode::KeyW, ElementState::Pressed);
        input.set_key(KeyCode::KeyD, ElementState::Pressed);
        input.set_key(KeyCode::Space, ElementState::Pressed);
        input.mouse_delta = (2.0, -1.0);
        let player = input.player_input(1.0 / 60.0);
        assert_eq!(player.base_x, 3_000.0);
        assert_eq!(player.base_y, 6_000.0);
        assert_eq!(player.strafe, 6_000.0);
        assert!((player.mouse_x - 192.0).abs() < 1e-4);
        assert!((player.mouse_y - 96.0).abs() < 1e-4);
        assert!(!player.alt_fire);
        assert!(!player.alt_fire_pressed);
        assert!(player.space_pressed);
        assert!(player.jump);
        assert!(player.broom_pitch_up);
        assert!(!player.broom_pitch_down);
        assert!(!player.broom_boost);
        assert!(!player.broom_brake);
        assert!(!input.player_input(1.0 / 60.0).space_pressed);
        input.set_key(KeyCode::Space, ElementState::Released);
        let player = input.player_input(1.0 / 60.0);
        assert!(player.space_released);
        assert!(!input.player_input(1.0 / 60.0).space_released);

        input.set_key(KeyCode::KeyW, ElementState::Released);
        input.set_key(KeyCode::KeyS, ElementState::Pressed);
        let player = input.player_input(1.0 / 60.0);
        assert!(!player.broom_pitch_up);
        assert!(player.broom_pitch_down);
        input.set_key(KeyCode::ArrowDown, ElementState::Pressed);
        assert!(input.player_input(1.0 / 60.0).broom_pitch_down);
        input.set_key(KeyCode::KeyS, ElementState::Released);
        input.set_key(KeyCode::ArrowDown, ElementState::Released);
        input.set_key(KeyCode::ArrowUp, ElementState::Pressed);
        assert!(input.player_input(1.0 / 60.0).broom_pitch_up);

        input.set_mouse_button(MouseButton::Left, ElementState::Pressed);
        input.mouse_delta = (2.0, -1.0);
        let player = input.player_input(1.0 / 60.0);
        assert_eq!(player.base_x, 3_000.0);
        assert_eq!(player.base_y, 6_000.0);
        assert!((player.mouse_x - 192.0).abs() < 1e-4);
        assert!((player.mouse_y - 96.0).abs() < 1e-4);
        assert!(player.alt_fire);
        assert!(player.alt_fire_pressed);
        assert!(!player.alt_fire_released);
        assert!(!player.broom_brake);
        assert!(!input.player_input(1.0 / 60.0).alt_fire_pressed);

        input.set_mouse_button(MouseButton::Left, ElementState::Released);
        let player = input.player_input(1.0 / 60.0);
        assert!(!player.alt_fire);
        assert!(player.alt_fire_released);
        assert!(!player.broom_brake);
        input.set_mouse_button(MouseButton::Right, ElementState::Pressed);
        let player = input.player_input(1.0 / 60.0);
        assert!(player.jump);
        assert!(!player.broom_boost);
        let player = input.player_input(1.0 / 60.0);
        assert!(!player.jump);
        assert!(!player.broom_boost);
        input.set_mouse_button(MouseButton::Right, ElementState::Released);
        assert!(!input.player_input(1.0 / 60.0).broom_boost);
        input.set_key(KeyCode::AltLeft, ElementState::Pressed);
        let player = input.player_input(1.0 / 60.0);
        assert!(player.alt_fire);
        assert!(player.alt_fire_pressed);
        assert!(!player.broom_brake);
        input.set_key(KeyCode::KeyZ, ElementState::Pressed);
        assert!(input.player_input(1.0 / 60.0).broom_boost);
        input.set_key(KeyCode::KeyZ, ElementState::Released);
        input.set_key(KeyCode::KeyX, ElementState::Pressed);
        assert!(input.player_input(1.0 / 60.0).broom_brake);
    }

    #[test]
    fn hp2_broom_kicks_with_a_held_click_and_steers_with_both_key_sets() {
        // HP2's `DefUser.ini`: a left click is a broom action but no jump, and
        // A and D strafe instead of turning.
        let lookup = |key: &str| {
            [
                (
                    "LeftMouse",
                    "AltFire | Button bBroomAction | Button bVendorReply",
                ),
                ("Left", "Axis aBaseX Speed=-200.0 | Button bBroomYawLeft"),
                ("Right", "Axis aBaseX Speed=+200.0 | Button bBroomYawRight"),
                ("A", "Axis aStrafe Speed=-300.0"),
                ("D", "Axis aStrafe Speed=+300.0"),
            ]
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, binding)| (*binding).to_owned())
        };
        let mut input = InputState {
            key_axes: KeyAxes::from_config(lookup),
            key_buttons: KeyButtons::from_config(lookup),
            ..InputState::default()
        };
        input.set_mouse_button(MouseButton::Left, ElementState::Pressed);
        for _ in 0..2 {
            let player = input.player_input(1.0 / 60.0);
            assert!(player.broom_action);
            assert!(!player.jump);
        }
        input.set_mouse_button(MouseButton::Left, ElementState::Released);
        assert!(!input.player_input(1.0 / 60.0).broom_action);

        for (key, left) in [
            (KeyCode::KeyA, true),
            (KeyCode::ArrowLeft, true),
            (KeyCode::KeyD, false),
            (KeyCode::ArrowRight, false),
        ] {
            input.set_key(key, ElementState::Pressed);
            let player = input.player_input(1.0 / 60.0);
            assert_eq!(player.broom_yaw_left, left);
            assert_eq!(player.broom_yaw_right, !left);
            input.set_key(key, ElementState::Released);
        }
    }

    #[test]
    fn console_toggle_accepts_physical_and_logical_backquote_keys() {
        assert!(is_console_toggle_key(
            PhysicalKey::Code(KeyCode::Backquote),
            &Key::Character("x".into()),
        ));
        assert!(is_console_toggle_key(
            PhysicalKey::Code(KeyCode::KeyA),
            &Key::Character("`".into()),
        ));
        assert!(is_console_toggle_key(
            PhysicalKey::Code(KeyCode::KeyA),
            &Key::Character("~".into()),
        ));
        assert!(!is_console_toggle_key(
            PhysicalKey::Code(KeyCode::KeyA),
            &Key::Character("a".into()),
        ));
    }

    #[test]
    fn fly_camera_uses_viewer_controls() {
        let mut camera = Camera::looking_at(Vec3::ZERO, -Vec3::Z, 10_000.0);
        let mut input = InputState::default();
        input.set_key(KeyCode::KeyW, ElementState::Pressed);
        input.set_key(KeyCode::KeyE, ElementState::Pressed);
        input.set_key(KeyCode::ShiftLeft, ElementState::Pressed);
        input.mouse_delta = (2.0, -1.0);

        update_fly_camera(&mut camera, &input, 0.5, 200.0);

        assert!((camera.yaw - 0.008).abs() < 0.000_001);
        assert!((camera.pitch - 0.004).abs() < 0.000_001);
        let expected = (camera.forward() + Vec3::Y) * (400.0 / 2.0_f32.sqrt());
        assert!((camera.position - expected).length() < 0.001);
    }

    #[test]
    fn mouse_axes_are_frame_rate_independent_rates() {
        assert!((mouse_axis(2.0, 1.0 / 60.0, 6.0) - mouse_axis(4.0, 1.0 / 30.0, 6.0)).abs() < 1e-5);
    }

    #[test]
    fn fast_forward_repeats_held_but_not_transient_input() {
        let repeated = repeated_player_input(PlayerInput {
            base_y: 6_000.0,
            mouse_x: 76.8,
            alt_fire: true,
            alt_fire_pressed: true,
            space_pressed: true,
            space_released: true,
            jump: true,
            broom_boost: true,
            broom_brake: true,
            broom_action: true,
            ..PlayerInput::default()
        });
        assert_eq!(repeated.base_y, 6_000.0);
        assert!(repeated.alt_fire);
        assert!(repeated.broom_boost);
        assert!(repeated.broom_brake);
        assert!(repeated.broom_action);
        assert!(!repeated.alt_fire_pressed);
        assert!(!repeated.space_pressed);
        assert!(!repeated.space_released);
        assert_eq!(repeated.mouse_x, 0.0);
        assert!(!repeated.jump);

        assert!(is_fast_forward_key(KeyCode::Equal));
        assert!(is_fast_forward_key(KeyCode::NumpadAdd));
        assert!(is_fast_forward_key(KeyCode::KeyF));
        assert!(!is_fast_forward_key(KeyCode::F2));
    }

    #[test]
    fn saving_replaces_the_slots_persistent_actor_files() {
        let folder =
            std::env::temp_dir().join(format!("openhp1-persistent-actors-{}", std::process::id()));
        assert!(read_persistent_actors(&folder).unwrap().is_empty());
        let old = BTreeMap::from([("hub".to_owned(), vec![1]), ("grounds".to_owned(), vec![2])]);
        write_persistent_actors(&folder, &old).unwrap();
        fs::write(folder.join("save0.usa"), [9]).unwrap();
        assert_eq!(read_persistent_actors(&folder).unwrap(), old);

        // A new game's first save leaves nothing of the old one's levels.
        let new = BTreeMap::from([("grounds".to_owned(), vec![3])]);
        write_persistent_actors(&folder, &new).unwrap();
        assert_eq!(read_persistent_actors(&folder).unwrap(), new);
        assert!(folder.join("save0.usa").exists());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn frame_ticks_run_each_ticks_console_commands_before_the_next_tick() {
        let mut log = Vec::new();
        let outcome = run_frame_ticks(
            &mut log,
            3,
            |log| {
                log.push("tick");
                true
            },
            |log| {
                log.push("console");
                RenderOutcome::Continue
            },
        );
        assert!(matches!(outcome, RenderOutcome::Continue));
        assert_eq!(
            log,
            ["tick", "console", "tick", "console", "tick", "console"]
        );

        let mut ticks = 0;
        let outcome = run_frame_ticks(
            &mut ticks,
            16,
            |ticks| {
                *ticks += 1;
                true
            },
            |_| RenderOutcome::Exit,
        );
        assert!(matches!(outcome, RenderOutcome::Exit));
        assert_eq!(ticks, 1);

        let mut ticks = 0;
        let outcome = run_frame_ticks(
            &mut ticks,
            16,
            |ticks| {
                *ticks += 1;
                *ticks < 2
            },
            |_| RenderOutcome::Continue,
        );
        assert!(matches!(outcome, RenderOutcome::Continue));
        assert_eq!(ticks, 2);
    }

    #[test]
    fn selected_slot_bridge_keeps_direct_level_slot_99_as_the_fallback() {
        assert_eq!(active_save_slot(99, Some(3)), 3);
        assert_eq!(active_save_slot(99, None), 99);
        assert_eq!(active_save_slot(2, Some(3)), 2);
    }

    #[test]
    #[ignore = "requires the local original-game corpus"]
    fn saved_quidditch_runtime_reconstructs_hoop_particle_owners() {
        let game_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../res");
        let map = game_root.join("Maps/Lev_Tut2.unr");
        let settings = openhp1_package::GameProfile::HP1.settings();
        let mut source_scene = LoadedScene::load(map.clone(), &settings).unwrap();
        let source_console = ConsoleCommands::headless(&game_root, &settings).unwrap();
        let mut source = initialize_runtime_with_console(
            &mut source_scene,
            source_console,
            true,
            PersistentObjects::new(None),
            |_| Ok(()),
        )
        .unwrap();
        let actions = source.dispatch_player_event("Possess", &[]).unwrap();
        apply_runtime_actions_with(&mut source_scene, &mut source, actions, |_| Ok(())).unwrap();
        resolve_player_game_state(&mut source_scene, &mut source, None, |_| Ok(())).unwrap();
        let actions = source.initialize_player_hud().unwrap();
        apply_runtime_actions_with(&mut source_scene, &mut source, actions, |_| Ok(())).unwrap();
        let snapshot = source.save_game("Maps/Lev_Tut2.unr").unwrap();

        let mut scene = LoadedScene::load(map, &settings).unwrap();
        let console = ConsoleCommands::headless(&game_root, &settings).unwrap();
        let (mut runtime, _) = initialize_saved_runtime(
            &mut scene,
            console,
            true,
            PersistentObjects::new(None),
            "Maps/Lev_Tut2.unr",
            &snapshot,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(scene.actors.len(), source_scene.actors.len());

        let hoop_actors = scene
            .actors
            .iter()
            .enumerate()
            .filter(|(_, actor)| actor.name.to_ascii_lowercase().starts_with("broomhoop"))
            .map(|(actor, _)| actor)
            .collect::<HashSet<_>>();
        let emitters = runtime.particle_emitters().unwrap();
        let hoop_emitters = emitters
            .iter()
            .filter(|emitter| {
                emitter
                    .owner
                    .is_some_and(|owner| hoop_actors.contains(&owner))
            })
            .collect::<Vec<_>>();
        assert_eq!(hoop_emitters.len(), hoop_actors.len());
        assert_eq!(
            hoop_emitters.iter().filter(|emitter| emitter.emit).count(),
            3
        );
    }

    #[test]
    fn bmp_readback_uses_top_down_bgra_pixels_and_numbered_names() {
        let mut readback = vec![0; 256];
        readback[..8].copy_from_slice(&[1, 2, 3, 4, 20, 30, 40, 50]);
        let bmp = bmp_bytes(&readback, 256, 2, 1, false).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(u32::from_le_bytes(bmp[2..6].try_into().unwrap()), 62);
        assert_eq!(u32::from_le_bytes(bmp[10..14].try_into().unwrap()), 54);
        assert_eq!(i32::from_le_bytes(bmp[18..22].try_into().unwrap()), 2);
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -1);
        assert_eq!(&bmp[54..62], &[3, 2, 1, 4, 40, 30, 20, 50]);

        let directory = std::env::temp_dir().join(format!(
            "openhp1-screenshot-name-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let first = next_screenshot_path(&directory, Some(3)).unwrap();
        assert_eq!(first.file_name().unwrap(), "Snap30000.bmp");
        fs::write(&first, []).unwrap();
        assert_eq!(
            next_screenshot_path(&directory, Some(3))
                .unwrap()
                .file_name()
                .unwrap(),
            "Snap30001.bmp"
        );
        fs::remove_dir_all(directory).unwrap();
    }
}
