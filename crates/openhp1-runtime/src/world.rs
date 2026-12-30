use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    sync::{Arc, OnceLock},
};

use glam::Vec3;
use openhp1_audio::AudioClip;
use openhp1_map::{Level, Model};
use openhp1_package::{
    ConfigEntry, GameSettings, ObjectReader, ObjectReference, Package, PackageStore, PropertyKind,
    ResolveError, ResolvedObject,
};
use openhp1_physics::BspCollision;
use openhp1_script::{
    Bytecode, PropertyMetadata, ScriptExport, ScriptMetadata, class_defaults_reader, enum_names,
};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::{
    Frame, FrameRequest, FrameResponse, FrameRun, FrameSnapshot, FrameTemplate, FunctionCall,
    PlayerInput, PlayerView, StructMember, Value, opcode::Opcode,
};

mod action;
mod actor;
mod canvas;
mod error;
mod execution;
mod host_console;
mod instance;
mod loading_screen;
mod movement;
mod native;
mod physics;
mod save;
mod script_object;
mod scripted_texture;
mod state;

pub use action::{
    ActorAction, AnimationChannelBinding, DisplayFlag, LightProperty, ParticleColor,
    ParticleEmitter, ParticleFloat, ParticleTexture, ParticleWind, PlayerMusic, RuntimeObject,
    WeaponAttachment,
};
pub use actor::{
    BossHealthUiState, FluffyHeadUiState, HudGameKind, HudGameUiState, HudWarningUiState,
    PlayerLumos, PlayerTravelState, PlayerUiState,
};
pub use canvas::{CanvasActorDraw, CanvasFrame, CanvasTile};
pub use error::{DispatchError, DispatchResult};
pub use host_console::ScriptConsole;
pub use save::RestoredPersistentActors;
pub use script_object::PersistentObjects;
pub use scripted_texture::ScriptedTextureDraw;

#[derive(Clone, Debug, PartialEq)]
pub struct BspDecalAttachment {
    pub actor: usize,
    pub texture: RuntimeObject,
    pub surface: usize,
    /// Quad vertices relative to the authored BSP surface base point.
    pub corners: [[f32; 3]; 4],
    pub saved_nodes: Vec<usize>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ConsoleCommandResponse {
    pub output: String,
    pub handled: bool,
}

/// Handles an Unreal console command in the game host that owns window, input,
/// save, and platform state.
pub trait ConsoleCommandHost {
    fn console_command(
        &mut self,
        actor: usize,
        class: &str,
        command: &str,
    ) -> ConsoleCommandResponse;
}

const GOTO_STATE: u16 = 0x071;
const ENABLE: u16 = 0x075;
const DISABLE: u16 = 0x076;
const DESTROY: u16 = 0x117;
const ALL_ACTORS: u16 = 0x130;
const TRACE_ACTORS: u16 = 0x135;
const RADIUS_ACTORS: u16 = 0x136;
const VISIBLE_ACTORS: u16 = 0x137;
const VISIBLE_COLLIDING_ACTORS: u16 = 0x138;
const SLEEP: u16 = 0x100;
const BONE_POS: u16 = 0x101;
const CLASS_IS_CHILD_OF: u16 = 0x102;
const PLAY_ANIM: u16 = 0x103;
const LOOP_ANIM: u16 = 0x104;
const FINISH_ANIM: u16 = 0x105;
const SET_COLLISION: u16 = 0x106;
const PLAY_SOUND: u16 = 0x108;
const MODIFY_SOUND: u16 = 0x237;
const STOP_SOUND: u16 = 0x238;
const CREATE_ANIM_CHANNEL: u16 = 0x109;
const SET_OWNER: u16 = 0x110;
const MOVE: u16 = 0x10a;
const SET_LOCATION: u16 = 0x10b;
const SPAWN: u16 = 0x116;
const TRACE: u16 = 0x115;
const SET_TIMER: u16 = 0x118;
const IS_IN_STATE: u16 = 0x119;
const IS_ANIMATING: u16 = 0x11a;
const SET_COLLISION_SIZE: u16 = 0x11b;
const GET_STATE_NAME: u16 = 0x11c;
const TRACE_TEXTURE: u16 = 0x11d;
const GET_WORLD_COLLISION_BOX: u16 = 0x11e;
const SET_BASE: u16 = 0x12a;
const SET_ROTATION: u16 = 0x12b;
const ROT_RAND: u16 = 0x140;
const WARP: u16 = 0x13a;
const UNWARP: u16 = 0x13b;
const GET_ANIM_GROUP: u16 = 0x125;
const HAS_ANIM: u16 = 0x107;
const BONE_NUMBER: u16 = 0x10c;
const TWEEN_ANIM: u16 = 0x126;
const FINISH_INTERPOLATION: u16 = 0x12d;
const IS_A: u16 = 0x12f;
/// HP2-only natives; HP1 declares no native at these indices.
const BONE_ROT: u16 = 328;
const IS_SOFTWARE_RENDERING: u16 = 329;
const GET_CURRENT_KEY_STATE: u16 = 330;
/// Size of UInput's key-down table; HP2 clamps `EInputKey` values to 0..=254.
const INPUT_KEY_COUNT: usize = 255;
const MOVE_TO: u16 = 500;
const MOVE_TOWARD: u16 = 502;
const TURN_TO: u16 = 508;
const TURN_TOWARD: u16 = 510;
const MAKE_NOISE: u16 = 512;
const LINE_OF_SIGHT_TO: u16 = 514;
const ACTOR_REACHABLE: u16 = 520;
const FIND_PATH_TO: u16 = 518;
const FIND_STAIR_ROTATION: u16 = 524;
const PICK_TARGET: u16 = 531;
const PICK_ANY_TARGET: u16 = 534;
const ADD_PAWN: u16 = 529;
const REMOVE_PAWN: u16 = 530;
const PLAYER_CAN_SEE_ME: u16 = 532;
const CAN_SEE: u16 = 533;
const FAST_TRACE: u16 = 0x224;
const SAVE_CONFIG: u16 = 536;
const UPDATE_URL: u16 = 546;
const COMPARE_GESTURE: u16 = 426;
const COMPARE_GESTURE_POINT: u16 = 427;
const RAND_RANGE: u16 = 0x409;
const SET_PHYSICS: u16 = 0xf82;
const MOVE_SMOOTH: u16 = 0xf81;
const AUTONOMOUS_PHYSICS: u16 = 0xf83;
const LOG: u16 = 0x0e7;
const V_RAND: u16 = 0x0fc;
const FIND_PATH: u16 = 0x229;
const CLASS_ABSTRACT: u32 = 0x0000_0001;
const CLASS_CONFIG: u32 = 0x0000_0004;
const MAX_CALL_DEPTH: usize = 64;
const PROPERTY_PARAMETER: u32 = 0x80;
const PROPERTY_OUTPUT: u32 = 0x100;
const PROPERTY_RETURN: u32 = 0x400;
const PROPERTY_CONFIG: u32 = 0x0000_4000;
const PROPERTY_TRAVEL: u32 = 0x0001_0000;
const PROPERTY_GLOBAL_CONFIG: u32 = 0x0004_0000;
const FUNCTION_SINGULAR: u32 = 0x0000_0020;
const FUNCTION_NATIVE: u32 = 0x0000_0400;
const STATE_AUTO: u32 = 0x0000_0002;
const PROBE_EVENTS: [&str; 64] = [
    "Spawned",
    "Destroyed",
    "GainedChild",
    "LostChild",
    "Probe4",
    "Probe5",
    "Trigger",
    "UnTrigger",
    "Timer",
    "HitWall",
    "Falling",
    "Landed",
    "ZoneChange",
    "Touch",
    "UnTouch",
    "Bump",
    "BeginState",
    "EndState",
    "BaseChange",
    "Attach",
    "Detach",
    "ActorEntered",
    "ActorLeaving",
    "KillCredit",
    "AnimEnd",
    "EndedRotation",
    "InterpolateEnd",
    "EncroachingOn",
    "EncroachedBy",
    "FootZoneChange",
    "HeadZoneChange",
    "PainTimer",
    "SpeechTimer",
    "MayFall",
    "Probe34",
    "Die",
    "Tick",
    "PlayerTick",
    "Expired",
    "Probe39",
    "SeePlayer",
    "EnemyNotVisible",
    "HearNoise",
    "UpdateEyeHeight",
    "SeeMonster",
    "SeeFriend",
    "SpecialHandling",
    "BotDesireability",
    "Probe48",
    "Probe49",
    "Probe50",
    "Probe51",
    "Probe52",
    "Probe53",
    "Probe54",
    "Probe55",
    "Probe56",
    "Probe57",
    "Probe58",
    "Probe59",
    "Probe60",
    "Probe61",
    "Probe62",
    "All",
];

const MOVER_TRACE_LIMIT: usize = 8_192;

pub struct ScriptRuntime {
    packages: PackageStore,
    console_command_host: Option<Box<dyn ConsoleCommandHost>>,
    scripts: HashMap<ObjectId, Arc<ScriptExport>>,
    function_lookups: HashMap<FunctionLookup, Option<ObjectId>>,
    state_lookups: HashMap<StateLookup, Option<ObjectId>>,
    /// `state_ignores_event`'s answer for a class and state name: the
    /// state's `ignores` mask, or `None` when the class has no such state.
    /// Keyed by the class's package address, export index and the state
    /// name's address and length; the name is compared before use.
    state_ignore_masks: HashMap<(usize, usize, usize, usize), StateIgnoreMask>,
    /// Each class's resolved `SuperField`; class hierarchies never change
    /// once packages load.
    base_classes: HashMap<ObjectId, Option<ObjectId>>,
    /// Fields that bytecode names, by the source package's address and the
    /// reference; each entry keeps that package alive.
    field_infos: HashMap<(usize, i32), Arc<FieldInfo>>,
    /// What each call of a function needs, by its package's address and
    /// export index; each entry keeps that package alive. A function's
    /// script never changes once it has run.
    function_infos: HashMap<(usize, usize), Arc<FunctionInfo>>,
    /// Whether each function is named after a probe event, keyed like
    /// `function_infos`.
    probe_functions: HashMap<(usize, usize), (Arc<Package>, bool)>,
    /// Names of each class and its ancestors, nearest first.
    class_names: HashMap<ObjectId, Arc<[Box<str>]>>,
    instances: HashMap<usize, InstanceState>,
    object_instances: HashMap<ObjectId, (ObjectId, InstanceState)>,
    /// Classes of the non-Actor objects script constructed with `new`, by
    /// execution slot. See `world/script_object.rs`.
    script_objects: HashMap<usize, ObjectId>,
    next_script_object: usize,
    /// Names of constructed objects, and each class's next name number
    /// (`UClass::ClassUnique`).
    script_object_names: HashMap<usize, String>,
    /// What each visited map's persistent actors were when the player left,
    /// by lowercase map name; see `save::persistent`.
    persistent_actors: BTreeMap<String, Vec<u8>>,
    class_unique: HashMap<ObjectId, u32>,
    host_console_instance: HashMap<String, StoredValue>,
    /// Fields of the player's viewport (`Player`) other than the `Actor` and
    /// `Console` the host links, such as `bShowWindowsMouse`.
    host_player_instance: InstanceState,
    /// The viewport's `Canvas`: its `Engine.Canvas` class and instance. It is
    /// rebuilt for each frame's overlay pass and never saved.
    host_canvas: Option<(ObjectId, InstanceState)>,
    /// Tiles the Canvas natives drew during the current overlay pass.
    canvas_output: canvas::CanvasOutput,
    /// Decoded `Font` objects with their page textures resolved.
    canvas_fonts: HashMap<ObjectId, Option<Arc<canvas::CanvasFont>>>,
    /// `PolyFlags` of textures drawn on the Canvas.
    canvas_texture_flags: HashMap<ObjectId, u32>,
    /// Glyphs the `ScriptedTexture` natives drew during the current
    /// `RenderTexture` event.
    scripted_texture_draws: Vec<scripted_texture::ScriptedTextureDraw>,
    /// Whether the console is script, and its constructed object's slot.
    script_console: Option<ScriptConsole>,
    console_slot: Option<usize>,
    class_defaults: HashMap<ObjectId, InstanceState>,
    class_relations: HashMap<(ObjectId, ObjectId), bool>,
    fields: HashMap<(ObjectId, String), Option<ObjectId>>,
    /// Reused lowercase key for `fields` lookups, so cache hits allocate
    /// nothing.
    field_key_scratch: String,
    /// Exact-spelling front cache for `find_property`, keyed by the class
    /// package's address, export, and the name's address and length. Hits
    /// are confirmed against the stored package path and name.
    field_lookups: HashMap<(usize, usize, usize, usize), FieldLookup>,
    /// `tick_dependency` fields by actor class and property name.
    /// Keyed by the class's package path address, export index and the
    /// property name's address and length; each entry keeps that path alive.
    tick_dependency_fields: HashMap<(usize, usize, usize, usize), TickDependencyField>,
    /// Properties the native code reads by a fixed name, keyed by the
    /// class's package address, export index and the name's address and
    /// length; each entry keeps that package alive.
    actor_property_fields: HashMap<(usize, usize, usize, usize), ActorPropertyField>,
    /// Keyed by the source package path's address and length and the
    /// reference; each entry keeps that path alive.
    resolved_references: HashMap<(usize, usize, i32), (Arc<str>, Option<ObjectId>)>,
    /// Loaded packages by `ObjectId` source path, so resolving an object
    /// skips the package store's file-stem lookup.
    packages_by_source: HashMap<Arc<str>, Arc<Package>>,
    /// `packages_by_source` by the path's address and length, so repeated
    /// lookups with the same path skip hashing its text; each entry keeps
    /// that path alive.
    packages_by_source_address: HashMap<(usize, usize), (Arc<str>, Arc<Package>)>,
    zero_values: HashMap<ObjectId, Option<Value>>,
    /// `default_field_value` results by field; fields and their zero values
    /// never change while the world runs.
    default_field_values: HashMap<ObjectId, Option<StoredValue>>,
    frame_arguments: HashMap<ObjectId, ArgumentBindings>,
    /// Last handle returned by HP2's `PlayMusic` native.
    music_handle: i32,
    /// Keys held on the viewport, indexed by `EInputKey`.
    keys_down: [bool; INPUT_KEY_COUNT],
    frame_zero_values: HashMap<ObjectId, Arc<FrameZeroValues>>,
    struct_members: HashMap<ObjectId, Arc<Vec<(i32, StructMember)>>>,
    actor_classes: HashMap<usize, ObjectId>,
    particle_actors: HashSet<usize>,
    wind_actors: HashSet<usize>,
    pawn_actors: HashSet<usize>,
    actor_states: HashMap<usize, Option<String>>,
    state_frames: HashMap<usize, StateFrame>,
    state_revisions: HashMap<usize, u64>,
    /// Objects running `EndState` (`RF_InEndState` in HP2 `Core.dll`'s
    /// `UObject::GotoState`, `0x10132720`), which suppresses a nested
    /// `EndState`.
    in_end_state: HashSet<usize>,
    /// Objects whose state changed since the flag was last cleared
    /// (`RF_StateChanged`), which `GotoState` reads after `EndState` and
    /// `BeginState` to detect a nested state change.
    state_changed: HashSet<usize>,
    active_state_actor: Option<usize>,
    pending_latent: Option<LatentAction>,
    state_resumes: usize,
    tick_functions: HashMap<usize, ResolvedObject>,
    failed_ticks: HashSet<usize>,
    failed_physics: HashMap<usize, u8>,
    physics_ticked: HashSet<usize>,
    disabled_events: HashMap<(usize, String), HashSet<String>>,
    object_actors: HashMap<ObjectId, usize>,
    actor_objects: HashMap<usize, ObjectId>,
    destroyed: HashSet<usize>,
    singular_actors: HashSet<usize>,
    timers: HashMap<usize, ActorTimer>,
    timer_callbacks: usize,
    random_state: u32,
    object_handles: HashMap<ObjectId, i32>,
    handle_objects: Vec<ObjectId>,
    next_actor: usize,
    collision: Option<Arc<BspCollision>>,
    bsp_decal_attachments: HashMap<usize, Vec<BspDecalAttachment>>,
    decal_surface_lists: HashMap<usize, Vec<usize>>,
    reach_specs: Vec<NavigationReachSpec>,
    level_package: Option<Arc<str>>,
    level_info: Option<usize>,
    player_actor: Option<usize>,
    player_alt_fire_pressed: bool,
    player_space_pressed: bool,
    animation_sequences: HashMap<usize, HashMap<String, AnimationSequence>>,
    /// Lowercase sequence names by mesh and `SkelAnim`, for actors the scene
    /// has not registered yet.
    mesh_sequence_names: HashMap<(ObjectId, Option<ObjectId>), Arc<HashSet<String>>>,
    actor_bone_names: HashMap<usize, Vec<String>>,
    actor_bone_positions: HashMap<usize, Vec<[f32; 3]>>,
    actor_bone_axes: HashMap<usize, Vec<[[f32; 3]; 3]>>,
    /// `Location` and `Rotation` of each actor when its bones were posed.
    actor_bone_frames: HashMap<usize, ([f32; 3], [i32; 3])>,
    actor_visual_bounds: HashMap<usize, (Vec3, Vec3)>,
    animation_channels: HashMap<usize, Vec<AnimationChannel>>,
    animation_commands: HashMap<usize, AnimationCommand>,
    animating: HashSet<usize>,
    sound_channels: HashMap<(usize, u8), SoundChannel>,
    player_probe_touching: HashSet<usize>,
    collision_fields: HashMap<ObjectId, movement::CollisionFields>,
    brush_collisions: HashMap<ObjectId, Arc<BspCollision>>,
    collision_actors: Vec<Option<movement::CachedCollisionActor>>,
    collision_actors_by_min_x: Vec<usize>,
    /// At least the widest x extent of any actor in
    /// `collision_actors_by_min_x`; it only grows until the index is rebuilt.
    collision_actor_max_width: f32,
    actor_bases: HashMap<usize, Option<ObjectId>>,
    base_children: HashMap<ObjectId, Vec<usize>>,
    touching: HashSet<(usize, usize)>,
    mover_trace: Option<VecDeque<String>>,
}

impl ScriptRuntime {
    pub fn bsp_decal_attachments(&self) -> impl Iterator<Item = (&usize, &[BspDecalAttachment])> {
        self.bsp_decal_attachments
            .iter()
            .map(|(surface, attachments)| (surface, attachments.as_slice()))
    }

    pub fn decal_surface_list(&self, actor: usize) -> &[usize] {
        self.decal_surface_lists
            .get(&actor)
            .map_or(&[], Vec::as_slice)
    }

    pub fn set_mover_trace_enabled(&mut self, enabled: bool) {
        self.mover_trace = enabled.then(VecDeque::new);
    }

    pub fn mover_trace(&self) -> Option<&VecDeque<String>> {
        self.mover_trace.as_ref()
    }

    fn record_mover_trace(&mut self, event: String) {
        let Some(trace) = &mut self.mover_trace else {
            return;
        };
        if trace.len() == MOVER_TRACE_LIMIT {
            trace.pop_front();
        }
        trace.push_back(event);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ObjectId {
    package: Arc<str>,
    export_index: usize,
}

/// Hashes the package path's length and final bytes instead of the whole
/// path. Paths differ in their file names, so this stays well distributed,
/// and equality still compares the full path. `ObjectId` keys sit on every
/// runtime lookup, where hashing the full path was a measurable cost.
impl std::hash::Hash for ObjectId {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let bytes = self.package.as_bytes();
        state.write_usize(bytes.len());
        state.write(&bytes[bytes.len().saturating_sub(24)..]);
        state.write_usize(self.export_index);
    }
}

/// A property `AActor::Tick` follows, looked up once per actor class.
struct TickDependencyField {
    /// Holds the class's package path so the address in the key stays
    /// unique.
    _package: Arc<str>,
    field: Option<ObjectId>,
    /// The field's constant zero value, filled when first needed.
    default: Option<Option<StoredValue>>,
}

/// A property native code reads by a fixed name, looked up once per class.
struct ActorPropertyField {
    /// Holds the class's package so the address in the key stays unique.
    _package: Arc<Package>,
    field: Option<ObjectId>,
    /// The field's constant zero value, filled when first needed.
    default: Option<Option<StoredValue>>,
}

struct StateIgnoreMask {
    /// Holds the class's package so the address in the key stays unique.
    _package: Arc<Package>,
    state: Box<str>,
    mask: Option<u64>,
}

struct FieldLookup {
    package: Arc<str>,
    name: Box<str>,
    field: Option<ObjectId>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct FunctionLookup {
    class: ObjectId,
    state: Option<String>,
    function: String,
    depth: usize,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct StateLookup {
    class: ObjectId,
    state: String,
}

impl StateLookup {
    fn new(class: ObjectId, state: &str) -> Self {
        Self {
            class,
            state: state.to_ascii_lowercase(),
        }
    }
}

impl FunctionLookup {
    fn new(class: ObjectId, state: Option<&str>, function: &str, depth: usize) -> Self {
        Self {
            class,
            state: state.map(str::to_ascii_lowercase),
            function: function.to_ascii_lowercase(),
            depth,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum StoredValue {
    Value(Value),
    Array(Vec<StoredValue>),
    Name(String),
    Object(Option<ObjectId>),
    UnresolvedObject(String),
    SelfObject,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ActorTimer {
    remaining: f32,
    rate: f32,
    looping: bool,
}

#[derive(Clone, Debug)]
struct AnimationSequence {
    group: String,
    rate: f32,
    frame_count: usize,
    notifications: Vec<(f32, String)>,
}

#[derive(Clone, Debug)]
struct AnimationCommand {
    sequence: String,
    relative_rate: f32,
    tween_time: f32,
    looping: bool,
    tween_only: bool,
    root_motion: bool,
}

#[derive(Clone, Copy, Debug)]
struct AnimationChannel {
    root_bone: usize,
    actor: usize,
    /// `CreateAnimChannel`'s `bTransient`: an `AT_Replace` request on the
    /// owner destroys the channel instead of clearing its sequence.
    transient: bool,
    /// HP2's `bNotReplaceable`: `AT_Replace` requests leave the channel alone.
    not_replaceable: bool,
}

#[derive(Clone, Debug)]
struct SoundChannel {
    sound: ObjectId,
    remaining: f32,
    pitch: f32,
}

#[derive(Clone, Debug)]
struct NavigationReachSpec {
    index: usize,
    distance: i32,
    start: ObjectId,
    end: ObjectId,
    collision_radius: i32,
    collision_height: i32,
    pruned: bool,
}

struct StateFrame {
    state: ObjectId,
    frame: FrameSnapshot,
    latent: LatentAction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum LatentAction {
    Continue,
    Stop,
    Sleep(f32),
    FinishAnimation(usize),
    FinishInterpolation(usize),
    MoveTo(usize),
    MoveToward(usize),
    TurnTo(usize),
    TurnToward(usize),
}

/// See `ScriptRuntime::function_infos`.
struct FunctionInfo {
    /// Keeps the address in the cache key from being reused.
    _package: Arc<Package>,
    script: Arc<ScriptExport>,
    /// The body only returns nothing, so running it has no effect.
    empty: bool,
    singular: bool,
    /// Built by the first call that runs the bytecode.
    template: OnceLock<(FrameTemplate, ArgumentBindings)>,
}

/// See `ScriptRuntime::field_infos`.
struct FieldInfo {
    /// Keeps the address in the cache key from being reused.
    _package: Arc<Package>,
    field: ObjectId,
    /// Decoded only when an instance lacks the field.
    zero: OnceLock<Option<Value>>,
    /// Reading it on the executing actor may not come from its instance.
    special_read: bool,
    /// Writing it may project onto the scene.
    special_write: bool,
}

/// An object's property values. Copies share one map until either side
/// changes it, because native code often copies a whole actor to read a few
/// of its fields while it goes on using the world.
#[derive(Clone, Debug, Default, PartialEq)]
struct InstanceState(Arc<HashMap<ObjectId, StoredValue>>);

impl std::ops::Deref for InstanceState {
    type Target = HashMap<ObjectId, StoredValue>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for InstanceState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl FromIterator<(ObjectId, StoredValue)> for InstanceState {
    fn from_iter<T: IntoIterator<Item = (ObjectId, StoredValue)>>(values: T) -> Self {
        Self(Arc::new(values.into_iter().collect()))
    }
}

impl<'a> IntoIterator for &'a InstanceState {
    type Item = (&'a ObjectId, &'a StoredValue);
    type IntoIter = std::collections::hash_map::Iter<'a, ObjectId, StoredValue>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}
type ArgumentBindings = Arc<Vec<(i32, usize, bool)>>;

struct FrameZeroValues {
    locals: Vec<(i32, Value)>,
    array_elements: Vec<(i32, Value)>,
}

fn object_id(package: &Arc<Package>, export_index: usize) -> ObjectId {
    ObjectId {
        package: Arc::clone(&package.summary().source),
        export_index,
    }
}

fn runtime_actor_id(actor: usize) -> ObjectId {
    ObjectId {
        package: Arc::from("<runtime>"),
        export_index: actor,
    }
}

fn host_player_id() -> ObjectId {
    ObjectId {
        package: Arc::clone(&HOST_PLAYER),
        export_index: 0,
    }
}

fn host_console_id() -> ObjectId {
    ObjectId {
        package: Arc::clone(&HOST_CONSOLE),
        export_index: 0,
    }
}

fn host_canvas_id() -> ObjectId {
    ObjectId {
        package: Arc::clone(&HOST_CANVAS),
        export_index: 0,
    }
}

fn host_menu_book_id() -> ObjectId {
    ObjectId {
        package: Arc::clone(&HOST_MENU_BOOK),
        export_index: 0,
    }
}

fn host_quidditch_page_id() -> ObjectId {
    ObjectId {
        package: Arc::clone(&HOST_QUIDDITCH_PAGE),
        export_index: 0,
    }
}

fn particle_acceleration(gravity: Vec3, zone_gravity: Vec3, modifier: f32) -> Vec3 {
    gravity + zone_gravity * modifier
}

fn zone_actor_at(
    collision: &BspCollision,
    location: Vec3,
    level_package: Option<&Arc<str>>,
    object_actors: &HashMap<ObjectId, usize>,
    level_info: Option<usize>,
) -> Option<usize> {
    // `UModel::PointRegion` starts from the level's own zone, so a point
    // outside every zone keeps the `LevelInfo`.
    collision
        .zone_at(location)
        .and_then(|zone| collision.zone_actor_export(zone))
        .and_then(|export_index| {
            level_package.and_then(|package| {
                object_actors
                    .get(&ObjectId {
                        package: Arc::clone(package),
                        export_index,
                    })
                    .copied()
            })
        })
        .or(level_info)
}

fn object_reference(index: i32) -> ObjectReference {
    if index == 0 {
        ObjectReference::None
    } else if index > 0 {
        ObjectReference::Export(index as usize - 1)
    } else {
        ObjectReference::Import(index.unsigned_abs() as usize - 1)
    }
}

#[cfg(test)]
#[path = "world_tests.rs"]
mod tests;

// Shared package names for host-owned objects, so building their
// `ObjectId`s does not allocate.
static HOST_PLAYER: std::sync::LazyLock<Arc<str>> =
    std::sync::LazyLock::new(|| Arc::from("<host-player>"));
static HOST_CONSOLE: std::sync::LazyLock<Arc<str>> =
    std::sync::LazyLock::new(|| Arc::from("<host-console>"));
static HOST_CANVAS: std::sync::LazyLock<Arc<str>> =
    std::sync::LazyLock::new(|| Arc::from("<host-canvas>"));
static HOST_MENU_BOOK: std::sync::LazyLock<Arc<str>> =
    std::sync::LazyLock::new(|| Arc::from("<host-menu-book>"));
static HOST_QUIDDITCH_PAGE: std::sync::LazyLock<Arc<str>> =
    std::sync::LazyLock::new(|| Arc::from("<host-quidditch-page>"));
