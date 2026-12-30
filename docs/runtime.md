# UnrealScript runtime behavior

This document records durable runtime semantics that are easy to lose when
extending native calls, actor state, or animation actions.

## Direct animation-frame assignments

`AnimFrame` is live animation state, not VM-only bookkeeping. The shipped
`Hog2.u` `DevilsSnareNew.PlayRecedingAnim` bytecode starts `retract` and then
assigns `AnimFrame = 1 -` the previous grow frame so the opposite sequence
continues from the matching pose. The shipped `Engine.dll` `AActor::PlayAnim`
stores the new sequence and tween parameters on the actor, while
`USkeletalMesh::ApplyAnim` samples that actor's current `AnimFrame` directly;
a nonnegative assignment therefore selects the authored sequence frame and
ends the negative-frame tween. Runtime assignments to a nonnegative
`AnimFrame` must be projected to the scene animation before its next tick.

## Module layout

`openhp1-runtime` keeps its public interface in `lib.rs`. The bytecode VM is
split into frame state, execution, opcode decoding, value operations, and
focused frame tests. `ScriptRuntime` remains the single owner of package-backed
world state; its implementation is grouped under `world/` by actor lifecycle,
script execution, instance decoding, collision/movement, native functions,
physics modes, and state lookup. Nested modules hold narrower responsibilities
such as scalar natives, spawning, sound, collision geometry, player state, and
physics callbacks. Preserve this ownership when adding behavior instead of
introducing parallel runtime objects.

The 100,000-step frame guard counts executable statements, not expression
tokens within a statement. This retains protection against runaway control flow
without rejecting finite iterator bodies merely because they have nested calls.

Bytecode `0x60` is `ExtendedNative`/`HighNative0`, not a conversion: its next
byte is the low native-index byte, followed by expression arguments through
`EndFunctionParms`. UE1's `MaxConversion = 0x60` is an enum boundary sentinel;
the HP1 binary dispatches this opcode through its high-native handler.
HP1 bytecode can use `ByteToInt` (`0x3a`) for a boolean instance value; that
conversion uses the boolean's UE1 byte representation, zero or one.

`Assert` (`0x09`) reads a line number and an expression; `UObject::execAssert`
(HP2 Core.dll 0x10133ed0) logs a critical error, which ends execution, when it
is false. `StructCmpEq` and `StructCmpNe` (`0x32`, `0x33`) read a struct
reference and two operands and compare them with `UStruct::StructCompare`
(execStructCmpNe at 0x101347d0): member by member through each property's
`Identical`, so floats compare by value and strings ignore case.

## Actor identity and state

Actors use stable package/export identities. Class defaults followed by actor
tagged-property overrides initialize persistent instance state. Remote actor
contexts must resolve registered actor handles so field reads, writes, and
calls affect the target actor rather than a temporary copy.
Fresh map startup resets `LevelInfo.TimeSeconds` to zero before `InitGame`,
sets `bBegunPlay` and `bStartup`, runs the loaded actors' startup events and
native base initialization, then clears `bStartup`. Serialized editor-time
values must not leak into gameplay timers.
The intrinsic `Object.Class` field returns that registered runtime class
identity, so authored class comparisons such as `spell.Class == class'spellFlip'`
use the same object handles as class constants.
Signed `ObjectConst` package references are resolved relative to the function
or state package before context operations use their runtime handles.
`ClassContext` reads instance-variable expressions from the referenced class's
inherited default object. `default.X` on the executing object reads and writes
the runtime class-default table through the host, so a change outlives the
frame and is shared by every instance; HP2's `CutScript.GenerateUniqueCue`
numbers its wait cues with `default.lastCueNum++`. Function calls through a class object execute against
that same default object, including inherited static functions.
`FinalFunction` bytecode executes its serialized function export directly,
bypassing virtual and state lookup; native exports use the normal native
dispatcher, and any target failure propagates through the calling frame.
Serialized `name` indices are package-local. Calls into another package convert
name arguments to their text identity before binding them; otherwise a call such
as Tut2's `TriggerEvent('Intro')` is interpreted as an unrelated Engine name.

Nested remote calls may inspect or call back into their caller, so the caller's
live instance remains addressable while the remote context executes. Serialized
`UStruct` child chains may contain any `UField`; non-property fields are skipped
by following their shared `Next` link.
Destroyed actors remain valid remote contexts for ordinary calls such as
`Object.IsA` while an existing script chain still holds their identity. Direct
event dispatch, ticking, collision, and other active-world processing continue
to exclude them.

The host `Player.Console` bridge retains authored console fields as mutable
instance state. Desktop Space and wand press/release edges update the same
`bSpacePressed` and `bSpaceReleased` fields read and written by HP1 scripts;
host calls and ordinary context field access therefore share one receiver.

A frontend whose console is UnrealScript (HP2's `HPConsole`) opts in with
`ScriptRuntime::set_script_console` (`world/host_console.rs`). The runtime then
constructs the configured `[Engine.Engine] Console` class as an object (see
"Constructed objects") on first use, with `Viewport` set to the host player,
whose `Actor` is the player pawn, as `UConsole::_Init` links them.
`Player.Console` reads as that object, and the engine's calls into it run its
script:

- `Tick(DeltaTime)` at the start of each runtime tick, before the level, as
  `UGameEngine::Tick` ticks the console. `HPConsole.Tick` launches UWindow on
  its first call, then runs `HandleFastForward` and `Root.Tick`.
- `PostRender(Canvas)` after the player's `PostRender` in the Canvas pass, as
  `UGameEngine::Draw` (HP2 `Engine.dll` `0x103a8aa0`) orders them. The native
  `UConsole::PostRender` (`0x103941b0`) first stores the frame size in
  `FrameX` and `FrameY` and sets `bDrewWorld` to `!bNoDrawWorld`.
- `KeyEvent(Key, Action, Delta)` and `KeyType(Key)` through
  `ScriptRuntime::console_key_event` and `console_key_type`, which
  `UEngine::InputEvent` (`0x1039c2f0`) offers the console before the key
  bindings. The shell sends them as HP2's `WinDrv.dll` does:
  - every `WM_KEYDOWN`, auto-repeats included, as `IST_Press` of the message's
    virtual-key code, which is the key's `EInputKey` (`0x1110ba40`), and
    `WM_KEYUP` as `IST_Release` (`0x1110baec`);
  - each typed character but Enter to `KeyType` (`WM_CHAR`, `0x1110bbeb`);
  - mouse buttons as presses and releases of `IK_LeftMouse`, `IK_RightMouse`,
    and `IK_MiddleMouse`;
  - captured mouse motion as `IST_Axis` events of `IK_MouseX` and
    `IK_MouseY`, upward positive (`0x1110c926`);
  - a wheel message as an `IK_MouseW` axis event with the wheel delta (120 a
    notch), then a press and release of `IK_MouseWheelUp` or
    `IK_MouseWheelDown` (`0x1110c616`).

  A press, or motion, the console handles does not reach the shell's
  bindings; a release always does, as the engine still lets the input system
  see a handled release. `WinDrv` never sets `Viewport.bWindowsMouseAvailable`,
  so UWindow follows the captured mouse through those axis events, scaled by
  the console's `MouseScale`, and draws its own cursor. With a script console,
  `HPConsole.KeyEvent` keeps `bSpacePressed` and `bSpaceReleased` itself and
  the host no longer writes them.

Each event runs in the console's current state, so `WindowConsole`'s
`UWindow` state handles them while a menu is up. HP2's `RenderUWindow` builds
the UWindow root and the `FEBook` menus on its first call and then closes the
book (`menuBook.bGamePlaying = True; menuBook.CloseBook()`), so a level starts
without a menu; Esc reaches `FEBook.EscFromConsole`, which opens the in-game
page. What opens the main page when the original first boots `Startup.unr`
is not established: no shipped script or DLL path reopens it, and HP2's
`Game.exe` is encrypted. Travel to `startup.unr` opens it through
`harry.LoadLevel`, `TriggerChangeLevel`, and `FEBook.WindowDone`.

Host writes to console fields (the Space and wand edges into `bSpacePressed`
and `bSpaceReleased`, and the shell's `bInHubFlow`) go to the script console
once it exists, and to the host console's fields before that; those fields
are copied onto the script console when it is built.

### Pausing

`GameInfo.SetPause` (HP2 `Engine.u`) pauses a standalone game by setting
`LevelInfo.Pauser` to the player's `PlayerReplicationInfo.PlayerName`, and
clears it to unpause; HP2's `HPConsole.LaunchUWindow` and `CloseUWindow` call it
around every menu. `ULevel::Tick` (HP2 `Engine.dll` `0x103c4480`) first
advances `TimeSeconds`, even while paused (`0x103c47ac`), then tests `Pauser`
(`0x103c48f2`). A paused level does not tick actors, so their states, timers,
physics, and animation stop and newly spawned actors wait. Only the player pawn
with a viewport reads its input and runs `PlayerTick`, and actors with
`bAlwaysTick` tick normally (`0x103c4920`-`0x103c4a7b`). The console and the
viewport flash keep running, since the engine ticks them outside the level.
`ScriptRuntime::tick` follows the same split.

### Objects that outlive a level

`UGameEngine::LoadMap` replaces only the level: objects constructed with `new`
live in the transient package, so the script console, its UWindow root, and
its menus keep their state across travel and save loads. The shell rebuilds
its runtime for each level, so it moves that state with
`ScriptRuntime::take_persistent_objects` and
`restore_persistent_objects` (`world/script_object.rs`), which must run
before the new runtime constructs objects or hands out object handles.
Carried objects keep their execution slots and names, their state, the
viewport's fields, and the whole object-handle table, so values that hold
handles stay valid. Latent state code of a carried object does not resume.
The original's garbage collector nulls only references to pending-kill
objects (`Core.dll` `0x1016ca60`) and keeps any other still-referenced object
alive; the runtime drops the old level whole, so a carried reference to one
of its actors, or to any runtime actor, reads as `None`.

`ScriptRuntime::set_input_buttons` sets the player's `Button` bytes for the
keys a frontend reads from `[Engine.Input]`: 1 while a held key's binding
names the button directly or through an alias, as `UInput` executes `Button`,
otherwise 0. Buttons the player class does not declare as byte properties are
ignored, and the explicit fields of `set_player_input`, called after it, take
precedence. The shell reads keyboard keys and the `LeftMouse`, `RightMouse`,
and `MiddleMouse` bindings: HP2 binds `LeftMouse=AltFire | Button
bBroomAction | Button bVendorReply`, and the trade box's
`VendorManager.VendorTransaction.PlayerInput` accepts Yes or No only while
`bVendorReply` is 1 and the console cursor is over that button.
`HPConsole.KeyEvent` returns false for a left-mouse press, so the click
reaches the bindings. `bBroomAction` is one of the explicit fields: it is 1
while a held input's binding names it and also for the frame of a jump. In
HP2's Quidditch match `BroomHarry.PlayerInput` turns its rising edge into a kick
or push at the nearest opponent, or into the catch once the Snitch is in reach.
A match is lost when the opposing Seeker's `fHealth` recovers to 100, and only
kicks and bumps lower it. HP2 binds `Enter=button bSkipCutScene`; while `myHUD` is in cut
scene mode, `harry.PlayerInput` then calls `HPConsole.StartFastForward`, which
fast-forwards every playing `CutScene`, and `HandleFastForward` restores
normal play once none is still fast-forwarding.

Runtime actions update both persistent actor state and the corresponding scene
state. In particular, later animation ticks must not undo `SetLocation` or
other transform changes. Direct `PrePivot` assignments also move rendered
geometry; HP1 uses this while temporarily shrinking Harry's mount collision.

### Constructed objects

`new(Outer, Name, Flags) Class` constructs a non-Actor object.
`UObject::execNew` (HP2 Core.dll 0x10142e20) evaluates the outer, name,
flags, and class operands in that order, substitutes the transient package for
a null outer, and calls `StaticConstructObject(Class, Outer, Name, Flags &
0x704005)`. That copies the class defaults and runs no script, so UWindow
calls `Created` on each new window itself. An object constructed without a
name is named after its class with the class's next unique number, such as
`UWindowRootWindow0`.

OpenHP1 gives each constructed object an execution slot, starting at
`0x80000000`, that the interpreter treats like an actor index:

- `Self`, the instance a function runs against, its state, and the parking
  of the caller's instance during a context call all use the actor paths.
  A constructed object can therefore call back into the object that called
  it.
- The slots are not registered as actors. Nothing ticks them, they never
  collide, no actor iterator yields them, and their field writes never
  project onto the scene.
- Their identities are runtime objects that belong to the game session, so
  saves leave them and references to them out. The outer and the requested
  name are not kept.

## Native randomness

Random natives share the runtime's deterministic stream. `RotRand` draws yaw,
then pitch, from the full `0..=65535` Unreal angle range; its optional `bRoll`
defaults to false and draws roll from that same stream only when true.
`Sin`, `Cos`, and `Tan` take radians.
`vector * vector` multiplies the matching X, Y, and Z components.
`Cross_VectorVector` computes the ordinary `A × B` in Unreal coordinates;
render-coordinate conversion remains at the renderer boundary.

## State execution

Persistent state frames retain their decoded instruction pointer and local
values across latent `Sleep` and `FinishAnim` actions. `GotoState`,
`GotoLabel`, and `Stop` operate on that retained frame rather than restarting
the state body.

Labels and state functions resolve through the state's `SuperField` chain.
`UObject::GotoLabel` (HP2 `Core.dll` `0x10132960`) walks each super state's
label table. `UObject::FindObjectField` (`0x1015da10`) consults the active
state's linked function hash before the class's. The class's most derived
state of the requested name starts the walk. An implicit override's super
state is the parent class's state of that name; `state B extends A` names `A`.
A state with no code of its own runs its super state's labels, as in HP2's
`HPawn.stateLeadingActor`, which `extends patrol` and so drives cutscene
`LeadActor` movement through `patrol`.

`GotoState` follows HP2 `Core.dll`. `UObject::execGotoState` (`0x10143180`)
calls `UObject::GotoState` (`0x10132720`) only when the requested state
differs from the current one; then and on success it jumps to the label, or
`Begin`. `GotoState` sends `EndState` only when leaving a named state and
not while that object's `EndState` is already running (`RF_InEndState`).
It clears `RF_StateChanged` before `EndState` and again before `BeginState`,
and sets it once the change completes. If either event changed state
itself, the flag is set when it returns and the outer `GotoState` stops
there: the nested change wins, and the outer call enters no state, sends no
`BeginState`, and jumps to no label. Changing to no state returns before
`BeginState`. HP2 depends on this:
`cHarryAnimChannel.stateDrinkWiggenwell.EndState` calls
`harry.DropCarryingActor`, which changes the channel's state again. Without
the guard each nested change re-entered `EndState` until the script call
depth ran out, and every later tick failed, which left Harry unable to cast
or open menus.

Entering a different state restores that state's authored event probe mask.
Runtime `Enable` and `Disable` changes last only for the current activation;
re-entering a state must not inherit an event disabled during an earlier visit.

The probe mask also gates direct script calls. `execVirtualFunction` and
`execFinalFunction` reach `UObject::CallFunction` without checking probes,
but `CallFunction` runs a script body through `UObject::ProcessInternal`, which
returns before the bytecode unless `IsProbing(Function->FriendlyName)` (HP1
`Core.dll` `0x101431df`, HP2 `0x101447bf`). A probe function that `Disable`
turned off or the current state `ignores` therefore does nothing when script
calls it, including `Super` calls. Natives bypass the check. HP2 depends on
this: `Triggers.OnResolveGameState` disables `Trigger` on triggers outside the
current GameState, and `Actor.TriggerEvent` calls `A.Trigger(...)` from script.
When BeanRewardRoom's countdown triggers `EndLevel`, only the in-state
`TriggerChangeLevel` (`GrandStaircase_hub` at `GSTATE065`) may travel. Without
the gate all four would run, and `ServerTravel` would keep the first one,
`EntryHall_Hub`.

Context latent calls suspend the caller's state while movement and animation
completion are polled on the actor that received the call.
Completing latent `MoveTo` and `MoveToward` clears the movement receiver's
acceleration before the caller resumes. The exception is a `PHYS_Swimming` or
`PHYS_Flying` pawn with `bCanStrafe=false`; the shipped native preserves that
pawn's acceleration.
Cancelling latent movement during state replacement still clears acceleration.
Context calls retain caller-owned state frames while the latent action identifies
the receiver, so a controller's own acceleration is not changed when it drives
another pawn.
`FinishInterpolation` resumes the retained frame when mover physics clears
`bInterpolating`.
HP1's native `InterpolationManager` advances even though its own physics mode is
`PHYS_None`. `AInterpolationManager::performPhysics` is a native virtual
override, so script subclasses such as HP2's `SplineManager` (whose physics
mode is `PHYS_Interpolating`) take the same path rather than generic
`Target`-based interpolation. HP2's `Pawn.SplineTick`, called from the
manager's `Tick`, eases the owner's `IPSpeed` toward `SplineSpeed`. It moves its
owner over each cubic path segment that ends at `Dest`, then lets the
destination `InterpolationPoint.InterpolateEnd` choose the next point or pause.
A segment starts at `Dest.Prev` in HP1 (`0x103f8154`) and at the manager's own
`Last` in HP2 (`0x104044d4`). HP2's `InterpolateEnd` sets `Last` to the point it
leaves before it may pick a random `Switches_Forward` branch, so after a branch
`Last` and `Dest.Prev` differ. Starting at `Dest.Prev` instead sent the Snitch
straight across the pitch, through scenery, with sharp turns. With no start
point the segment starts at the owner's location.
The speed is a nonzero `IPSpeed`; otherwise zero if `Dest` has no `Next`, else
`Dest.DesiredSpeed` (or the owner's current speed if that is zero) blended
toward `Next.DesiredSpeed` by the path fraction (HP1 `0x103f7ca0`, HP2
`0x10403f60`). Without a speed, a segment takes one second, eased by the ratio
of `Dest`'s control vector lengths (HP1 `0x103f7dc6`, HP2 `0x10404086`).
Equal steps along a curve cover unequal distances. When the destination has
`bConstantSpeed` (the class default in both games) and not `bInstantNextPath`,
the native measures each step that stays inside the segment and rescales it if
its speed is more than 5% off (HP1 `Engine.dll` `0x103f8304`, HP2
`0x1040467f`). A step past the boundary carries its unused share of the tick
into the next segment, but only while the owner has moved less than a full tick
at its speed. At the end of the tick, an owner that still covered more than 105%
of its speed is pulled back along its movement (HP1 `0x103f91f6`, HP2
`0x10405510`). Without this, HP2's Snitch (`IPSpeed` 800) slowed to about 300
units per second on tight curves at the edge of the pitch. Harry and the
opposing Seeker match its speed, so the whole match appeared to slow down.
The native moves an owner whose `bInterpolating_IgnoreRot` is set (bit `0x10`
beside `bInterpolating`'s `0x8`) with its current `Rotation` instead of the
path rotation (HP2 `Engine.dll` `0x10405148`). `Pawn.FollowSplinePath` sets it
for cut-script `FollowSpline` without `align`, so `BaseCam` keeps aiming at
its `CamTarget` while it flies a spline.
`APawn::performPhysics` has no `PHYS_Interpolating` case in either engine
(HP1's switch; HP2's jump table at `Engine.dll` `0x103f2da0`), so a pawn
following a path is moved only by its interpolation manager, which also sets
its `Velocity`. Running generic interpolation on the pawn as well zeroed that
velocity each frame, and pawn rotation physics turned the apparent
acceleration into camera roll during cut-scene flights. HP2 additionally skips
`physicsRotation` for pawns in modes 8 and 10 (`0x103f2c51`); that branch is
not modeled yet.
`AActor::physTrailer` (HP1 `Engine.dll` `0x103f5f80`, HP2 `0x10402470`)
moves a trailer to its owner's location. A non-sprite trailer also turns: to
the owner's `Rotation` only with `bTrailerSameRotation`, otherwise against the
owner's `Velocity` (`(-Velocity).Rotation()`), or straight up, pitch 16384,
while every velocity component is below 0.0001 (HP1 `0x103f6285`, HP2
`0x1040276a`). HP2's `HPawn.CreateAttachedParticleFX` gives attached effects,
such as wall-torch flames, their class default `Rotation` and `PHYS_Trailer`,
so a still torch's flame rises rather than pointing along the torch.
`bTrailerPrePivot` and `bTrailerSameRotation` add `PrePivot`, turned into the
owner's axes (HP2 `0x10402693..0x10402767`). A nonzero `AnimBone`, which
`AttachToOwner` sets to a bone index plus one, puts the trailer at that bone's
origin with the bone's rotation instead (HP2 `0x10402638..0x1040268e`). HP2's
Venomous Tentacula builds its head and limbs from actors attached this way, so
without the branch they sat at the plant's root and faced the wrong direction.
Retail poses the mesh for the call; the runtime carries the last sampled pose
along with the owner's movement since. The trailer then moves with `MoveActor`,
or, when it collides with the world or blocks actors, is placed and nudged by a
tiny move (HP2 `0x10402844..0x104029ae`), so it still touches what it reaches.
The offsets of sprite trailers are not modeled.
Actors tick in level order, but `AActor::Tick` first ticks the actor's
`TickParent` and `TickParent2`, then its `Owner` unless that owner names the
actor as one of its own tick parents (HP2 `Engine.dll` `0x103c0e3a`; HP1 has
only the `Owner` step). The per-frame ticked bit is tested only afterwards, so
every actor still ticks once. `InterpolationManager.PostBeginPlay` makes the
manager its owner's `TickParent`, and `Actor`'s declaration notes that a
captured camera sets its `TickParent2` to the cut scene. A cut script that starts `FollowSplinePath` on the camera therefore
runs before the camera re-aims at its target. Ticking the camera first showed
the spline's start direction from `InstantMove` for one frame.
`Pawn.StopWaiting` zeros only a receiving pawn's pending `Sleep` delay, so the
normal state tick resumes it without discarding its retained frame or locals.

Nested state execution restores the caller's active-state context. A
Dispatcher may therefore trigger another actor and then enter `Sleep` without
the nested state making that latent call appear to come from ordinary function
code.

Label lookup uses the final top-level `LabelTable` in canonical decoded
bytecode. Serialized state metadata offsets are not canonical decoded-byte
offsets.

Integer scalar shifts preserve UE1's 32-bit behavior: shift counts are masked
to five bits, left-shift results wrap, signed right shifts retain sign extension,
and logical right shifts operate on unsigned 32-bit values.
Native `SubtractEqual_IntInt` (`0x0a2`) stores and returns the wrapped 32-bit
difference.
Native `MultiplyEqual_IntFloat` (`0x09f`) stores its `f32` product back in its
integer target. `DivideEqual_IntFloat` (`0x0a0`) calculates from the original
integer value. Both truncate valid results toward zero and use the x86
integer-indefinite value (`-2147483648`) for non-finite or out-of-range
results. `DivideEqual_IntFloat` stores and returns zero for either floating-point
zero divisor.

## Timers

`Actor.SetTimer` accepts only finite positive rates; a non-positive rate clears
the timer. Timers run after physics in ascending actor order. A looping timer
dispatches every firing elapsed in a host tick, preserving its fractional phase.
Each firing advances the timer before its `Timer` callback, which is dispatched
immediately rather than batched. The callback can therefore reset or clear its
timer, switch it to a one-shot rate, or destroy its actor without stale firings.

## Animation actions

- `PlayAnim` and `LoopAnim` use the scene's existing animation path.
- A request for a sequence absent from the actor's mesh is a successful no-op:
  it does not change the persistent animation fields or report a renderer
  capability gap. Sequence metadata is retained for non-rendered actor meshes
  so this decision follows the authored asset rather than draw visibility.
  Metadata uses the same source as rendering: an explicit `SkelAnim`, otherwise
  the skeletal mesh's default animation, and otherwise legacy mesh sequences.
  Decode failures remain actor capability diagnostics instead of becoming an
  empty sequence list silently. `openhp1_mesh::actor_animation` holds that
  rule for both the scene and the runtime.
- `HasAnim` (native 263) returns false without a `Mesh`; `Engine.dll` logs
  "HasAnim: No mesh" and leaves the result unwritten, which a condition reads
  as false. Otherwise it tests the actor's registered sequences. A freshly
  spawned actor runs `PreBeginPlay` before the scene registers them, so the
  runtime then decodes the sequences from its `Mesh` and `SkelAnim` itself,
  once per pair.
- Their native calls also update the persistent UE animation fields before the
  actor's next script tick. `AnimFrame` advances before `Tick`, including
  tweening and velocity-scaled rates, so authored transition guards observe
  the displayed animation state.
- Animation completion occurs at `AnimLast`, before the sampler wraps toward
  frame zero.
- Repeated `LoopAnim` calls preserve the current phase.
- Mesh animation notifications dispatch their named actor functions when
  forward playback crosses the authored normalized time, before the actor's
  next `Tick`.
- `FinishAnim` ends the current loop.
- Tween-time arguments blend from the displayed pose.
- Skeletal animation tracks bind to mesh bones by case-insensitive name. Tracks
  for bones absent from the mesh are ignored, while mesh bones absent from the
  animation retain their reference pose. Shipped `USkeletalMesh::ApplyAnim`
  builds this mapping at `0x1041bd2a..0x1041be3b`; its negative-map branch at
  `0x1041bf3c..0x1041bf6e` copies the mesh reference-bone pose.
- HP1's `RootBone='Move'` argument extracts skeletal root translation from the
  rendered pose and applies it through UE1 smooth movement so a blocked forward
  component can slide upward during a mount. Translation is measured from the
  reference pose, and starting a new root-motion sequence treats its first pose
  as the movement baseline so a follow-up loop does not apply that offset twice.
- HP1's numeric `BonePos` native uses the current sampled skeletal bone origin
  after the mesh and actor transforms, in Unreal coordinates. Pose updates run
  before script ticks and preserve the displayed tween interpolation.
- HP2's `BoneRot` native (328, `Engine.dll` `0x10418350`) returns the
  `OrthoRotation` of the same bone's axes after the mesh and actor transforms.
- `SetCollisionSize` stores negative sizes unchecked (HP2 `Engine.dll`
  `0x103808b0`). HP2's small fire crabs shrink their radius below zero as they
  fall over a ledge, so collision reads accept negative sizes too.
- `FovAngle` is not clamped: retail takes `tan(FovAngle / 2)` (HP2
  `Engine.dll` `0x1038ae34`), and HP2's diary cutscenes set 200 degrees. From
  180 degrees up the projection scale is negative, and the outcode test in
  `Render.dll` `0x10b0e488` rejects every point in front of the camera, so the
  shell shows a black scene.
- HP1's native `FindPath` follows the level's serialized reach specifications
  while respecting pruned links. Unlike Pawn `FindPathTo`, this HP1-specific
  native does not reject authored links based on the pawn's collision size.
- Pawn `FindPathTo` clears authored navigation endpoint/cost state unless its
  optional `bClearPaths` is false. It sorts player-eligible navigation points
  within 500 units, checks only the nearest four with `FastTrace` from the
  requested destination to each node's eye height, and then uses the first
  visible candidate. It marks up to eight endpoints within 1000 units only
  when the full `ActorReachable` path accepts them, then searches reachspecs
  backward from the target while preserving pruned, collision-size, and
  player-only eligibility. The resulting route cache is passed through the
  first node's authored `SpecialHandling`; its `bCanDoSpecial` and
  `SpecialGoal` state control the returned next actor. If that handler selects
  an unreachable different actor, the guarded nested navigation lookup clears
  `RouteCache` and returns none while preserving `SpecialGoal`.
- `IsAnimating` reflects active `PlayAnim` and `LoopAnim` actions; its HP1
  root-bone overload resolves the parent's skeletal bone and reports that
  bone's animation channel instead.

Unsupported actions should remain nonfatal actor diagnostics until their
subsystem exists; they must not silently claim successful behavior.

The game host projects authored HUD popups through the existing player UI
snapshot because it does not execute UE1 `Canvas` drawing. For `hedLetter`
popups, the runtime follows `PlayerPawn.myHUD` to `baseHud.curPopup` and exposes
the localized `Pickup.[all]` text selected by `textName`; the game draws that
text over the two shipped letter textures at their authored 640x480 positions.
Space-key edges also update `baseHarry.bSkipKeyPressed`, matching
`HPConsole.KeyEvent`, so `baseScroll.popstate` can close the letter and release
the player.

Optional `[OpenHP1.Gameplay]` tweaks remain host policy rather than changes to
UE1 execution. `JumpSkipsCutscenes` repeatedly dispatches the shipped active
`curCutScene.CutSkip()` function under temporary fast-forward after a jump edge,
then continues ordinary camera ticks through `BaseCam.ExitCutState` until the
restored follow camera reaches its target. Player input remains suppressed
during that accelerated tail. `AutoLearnSpells` waits until
the authored `SpellLearnTrigger.Trigger` has granted the spell and entered
`SpellLearning`, then uses that trigger's authored four-round
`iNumHousePoints` values and `Destroyed` cleanup/progression path to complete
the lesson. `InstantPickupWizardCards` keeps `WizzardCardIcon.Touch`'s authored
`addcard(ID)` grant, then immediately runs the card's `Rising.Tick` cleanup and
Harry's `PickingUpWizardCard.EndPickup` cleanup after one initialization tick,
so `fOldGroundSpeed` is captured before it is restored. It does not wait for
either animation. All tweaks default to false.

The same bridge preserves the shipped Quidditch/Flying Keys timing game rather
than recreating its rules in the host. While `QuidHud.bPlayQHUDGame` is true,
the runtime mirrors `QuidHud.PostRender`'s actor lifecycle for
`HPBase.baseQHudGame`; its compiled `Tick`, `Grab`, and match initializers remain
authoritative. The UI snapshot exposes only the target/catch positions, grab
state, game type, and active `baseWarning`, which the host draws with the
shipped HUD textures at their authored 640x480 positions.

`TraceActors` traces colliding actors from its authored `Start` toward `End`,
orders hits from that start, and does not insert a BSP pseudo-actor. Starting
inside an actor does not report that existing overlap. `VisibleActors` skips
hidden actors and BSP-occluded locations; HP1's engine treats an omitted or
zero radius as unbounded, then its scripts apply their own distance filters.
`FastTrace` uses its required `TraceEnd` and optional `TraceStart` (defaulting
to the receiver location) for a zero-extent world-BSP trace; it ignores actors.
Qualified `TraceActors` and `VisibleActors` calls use the receiver's location
and collision context.
`Self` is resolved to the current actor at the common actor-call boundary
before arguments are consumed; a qualified call that passes `Self` retains
the caller's identity.

Runtime assignments to `bHidden` and `DrawType` both update scene visibility.
Runtime assignments are compared with the previous effective value before
scene work or capability reporting, including inherited and typed zero
defaults. Effective `DrawType`, `Mesh`, `Style`, `Skin`, `MultiSkins`,
`Texture`, and `SkelAnim` changes reuse the ordinary actor assembly path. A
mesh material slot draws its `MultiSkins` entry ahead of `Skin` and the mesh's
own texture, as for map-placed actors. Array defaults inherit slot by slot:
HP2's `GFemGry2` sets only `MultiSkins[0]` and keeps its parent's robe in slot 1.
HP2's spell lessons depend on this:
`SpellLessonInterpolationPoint.SetArrowTexture` assigns `MultiSkins[0]` the
idle, hit, or miss arrow it loaded from `SpellShapes` in `PostBeginPlay`, so
without it the lesson shows only the arrow mesh's default skin. `Texture` is what a
sprite draws, so HP2's `SpellCursor` can show its `GestureSprite`: the sprite
spawns hidden without a texture, and `TurnOnSpellGestureFX` assigns the
spell's gesture texture when the cursor locks on. Replacement geometry is
appended while the previous bounded range is collapsed; the current animation
sequence and phase survive display-only rebuilding. Hot scalar state stays
in-place: `DrawScale` resizes mesh or sprite vertices and bounds,
`AmbientGlow` and `ScaleGlow` relight the current vertex range. `Opacity`
updates the actor's materials in place and rebuilds them when crossing 1 to
enter or leave HP1's alpha-blended path. `Mesh=None` removes a weapon's
standalone geometry, while its `ThirdPersonMesh` remains independently
attached while the visible owning pawn supplies an attachment pose. UE1 draws
that carried geometry from inside the pawn mesh path, so hiding, destroying, or
removing the pawn mesh also removes its weapon attachment.

Effective `LightBrightness` and `LightType` changes update movable actor vertex
lighting and rebuild only BSP lightmaps whose serialized light list references
that actor; `LightType` zero turns the light off. `LightEffect`, `LightHue`,
`LightSaturation`, `LightRadius`, `LightRadiusInner`, `LightCone` and
`VolumeBrightness` changes take the same
path through `SetLightProperty`, and also refresh the light's corona colour and
dynamic-light radius. Modern keeps every authored
light in its per-surface lists so a light that starts off can turn on. The
renderer uploads those changed atlas rectangles, including their filtering
gutters, without rebuilding the atlas. `HGame.ThunderLightning` uses this to
flash: `BeginPlay` turns it off and `Timer` alternates `LightType` 4 and 0
on its `flashTiming` schedule, which shows and hides the translucent
`PF_SpecialLit` bolt surfaces it alone lights. The brightness animation of
light types such as `LT_Flicker` is not yet modelled; a light that is on
shines at its `LightBrightness`.

Static `bMeshEnviroMap` uses camera-relative reflection coordinates with the
native Actor → Region.Zone → LevelInfo texture fallback. `HPBase.spellEcto`
authors the actor-texture branch but was cut; a full-package import scan finds
no shipped user, and no class or map authors either fallback value. Actor
`bUnlit` and `bNoSmooth` select `PF_Unlit` and `PF_NoSmooth` for every actor
draw: `DrawActorSprite`'s flag helper (HP1 `Render.dll` `0x10b338f0`) reads
them from `Actor+0x198` bits 0 and 1. Runtime `bUnlit`, `bNoSmooth` and
`bMeshEnviroMap` changes rebuild the actor's render through `SetDisplayFlag`,
and `bCorona` adds or removes its corona. Effective assignments to properties
the scene still cannot show remain deduplicated diagnostics. A restored save reports such a property only when
its saved value differs from the one the scene was built with: the actor's
pre-restore value, else its class default, else the property's zero value. `ParticleFX` is
excluded because its live instance state is synchronized separately each
frame.

## Particle effects

`ParticleFX` configuration remains live UnrealScript instance state. The scene
samples inherited and script-mutated emission, lifetime, source, size, speed,
gravity, texture, style, and unlit fields each frame. A zero `ParticlesMax`
means unlimited total emission; `ParticlesAlive` limits the live set, with the
maximum authored emission rate multiplied by maximum finite lifetime used when
that limit is zero. Unlimited zero-lifetime emitters grow their GPU particle
storage when full instead of silently stopping at their spawn-time capacity. A
particle lifetime of zero means that it remains alive until its emitter is
removed, matching UE1's native `UParticle::Update` semantics.
`ParticlesEmitted` is synchronized back into UnrealScript so the original
`Shutdown` logic can stop finite effects. Removing a `ParticleFX` actor also
removes its live particles. World-relative emitters
interpolate emission between locations using an independent random within-tick
fraction for `DIST_Random` and the native endpoint-inclusive sequence for
`DIST_Uniform`. Source boxes rotate with the emitter. `bSystemRelative`
particles remain attached to their moving system. `bVelocityRelative` adds the owner's
current velocity once when each particle is emitted. Authored size growth,
delay, and end scale, `DripTime`, and sprite `SpinRate` are applied over each
particle's lifetime. `AlphaStart` and `AlphaEnd` are sampled per particle;
`AlphaGrowPeriod` grows from zero to the sampled start over its authored
lifetime fraction, then `AlphaDelay` holds the start before the native fade to
the sampled end. The resulting nonnegative alpha modulates ordinary particle
color, with values below the native `0.001` cutoff collapsed to zero. The
shipped D3D driver overrides `STY_Modulated` triangle vertex RGBA with opaque
white, so those particles retain the texture's neutral-gray background under
2x modulation instead of exposing their billboard rectangles. Particle
velocity uses the authored exponential `Damping` decay. `DIST_OwnerMesh`
(`Distribution=2`) samples the owner's mesh surface,
including source geometry retained while `DrawType=None`; Lev_Tut2 uses that
combination to draw each training hoop entirely from particles. A
`PPRIM_Liquid` particle (`RenderPrimitive=2`) uses a world-horizontal quad,
rather than a camera billboard, and spins about its vertical normal.
`Gesture` assigned to
`Pattern` places emissions along its authored point segments; `Period` selects
the active normalized range, which is how spell lessons progressively draw
their visible template. `DIST_Uniform` samples `Period` when selecting the
current segment for emission density, matching the native engine rather than
using the range midpoint. Authored particle modes that are not implemented are
retained as per-actor capability diagnostics rather than silently discarded.
Particle acceleration combines authored `Gravity` with the emitter's active
zone `ZoneGravity * GravityModifier`, falling back to `LevelInfo` when the BSP
zone has no actor. `WindModifier` samples active `Wind` actors, never
`ZoneInfo.ZoneVelocity`: a source first applies HP1's native
`distance_squared <= (WindRadius^2)^2` gate, then its `WindRadius^2` falloff
clamps its contribution to zero at the authored radius. BSP-blocked sources
require `bPermeating`, and their vectors sum. Particles use the emitter's
once-per-tick sample by default; `bWindPerParticle` resamples at each
particle's world position, independently of `bSystemRelative`.
Current native `Fluc` values participate; time-evolving `WindFluctuation`
state is not yet simulated.
When `Damping * WindModifier > 0`, wind is the terminal-velocity term of HP1's
analytic exponential-damping integration; otherwise wind is omitted. A
nonpositive damping value uses the native ballistic gravity step. A nonzero
`Elasticity` point-traces that advance against
world BSP, stops at the trace fraction, and reflects the normal velocity by
the authored restitution; zero leaves particles non-colliding. `Chaos` applies
the native per-particle, delayed,
normalized cube-direction velocity impulse after integration and attraction;
the impulse is not scaled by frame time. OpenHP1 uses its deterministic
per-emitter random stream and explicitly starts each chaos timer at zero.
Native actor destruction marks `bDeleteMe` and dispatches the authored
`Destroyed` event before removing the actor, allowing effects such as HP1's
targeting reticle to destroy their child emitters.
Before any of that, `ULevel::DestroyActor` sends `EndState` (name 214) to the
actor's current state when it probes it, and returns at once if the actor
was destroyed during that call (HP2 `Engine.dll` `0x103b0ee0`..`0x103b0f44`,
after `Modify` and before `SetBase(None)`; HP1's `UnLevAct.cpp` path is the
same, and its unwind label names the call `EndState`). HP2 pickups depend on
it: `HProp.PickupProp` ends in `Destroy` without leaving the state, and
`FinalStar`, `ChallengeStar`, `Boomslang`, and `Bicorn` do their pickup work
in `PickupProp.EndState`. `FinalStar`'s ends the challenge
(`ChallengeScoreManager.PickedUpFinalStar`) and fires the event that starts
the level's end cutscene.

## Movement and spawning

Walking physics advances when either horizontal velocity component is nonzero;
axis-aligned paths must not wait for `MoveTo` to time out.
Walking `MoveTo` and `MoveToward` use HP1's shipped 16-unit horizontal arrival
radius rather than the generic speed-scaled UE1 threshold.
When a walking pawn has no acceleration, HP1's native `APawn::calcVelocity`
sets velocity exactly to zero below 10 units per second after braking. This
exact stop is observable by scripts that gate state progress on
`VSize(Velocity) == 0`.

Fixed UnrealScript array access clamps indices to the declared array bounds.
This differs from dynamic arrays, whose indexed access can grow their storage.
The shipped `Hub5.u` `ChessBoard.ChessPiecesMove.Tick` bytecode depends on this:
after its eighth piece it increments `iPieceMove` to 8, reads the eight-element
`PieceOrder` array for a debug message, and then performs the authored end-turn
cleanup. Retail reaches that cleanup; treating the read as fatal leaves its
piece camera active and prevents the next selection marker from spawning.

During latent movement, a swimming or flying pawn with `bCanStrafe=false`
accelerates along its current `Rotation` while `DesiredRotation` turns toward
the destination. Other pawns accelerate directly toward the destination. This
lets non-strafing flyers follow the curved approach and retain the final tangent
implemented by the shipped movement native.
Zone `DamageType` and pawn `ReducedDamageType` accept serialized NameProperty
values, including `Name("None")`, so zone physics remains runnable.
`Actor.AutonomousPhysics` uses that same per-actor physics update and suppresses
the later scheduled physics pass for its actor in the current runtime tick.
An idle walking pawn still steps down to a reachable floor; a floor probe alone
must not leave a newly initialized or script-moved pawn suspended above it.
Latent `TurnTo` updates `DesiredRotation` toward `Focus` and resumes its state
frame once the yaw is within the UE1 arrival threshold.
Latent `TurnToward` tracks the target actor's current location while turning.
Both actions belong to the receiving pawn's state frame, so an external call
such as `playerHarry.TurnToward(self)` suspends Harry rather than the caller.
Shipped `APawn::execTurnToward` (`0x10301d52` -> `0x103d9130`) writes latent
code `0x1ff` through the receiving pawn's `StateFrame` at
`0x103d9172..0x103d9181`, then immediately calculates its desired heading.
Unlike ordinary pawns, `PlayerPawn` rotation normally remains script-controlled;
generic `bRotateToDesired` physics must not turn Harry during cutscene movement.
For HP1 compatibility, native latent `TurnTo` and `TurnToward` are the exception:
their state code waits until yaw reaches the arrival threshold. The compiled
`Harry.Mounting` state blocks on `TurnTo`, so an off-angle ledge climb cannot
resume unless pawn rotation follows its `DesiredRotation`. This is not a claim
that every UE1 `PlayerPawn` movement action uses generic pawn rotation.
The games disagree on whether scripts can stop a pawn from turning
(`GameProfile::pawns_always_turn`). HP1's `APawn::physicsRotation` sets
`bRotateToDesired` and clears `bFixedRotationDir` on every call
(`0x103e59a4..0x103e59b6`). HP2's (`0x103f2fe0`) never writes them, and
`APawn::performPhysics` (`0x103f2c4b..0x103f2ce5`) decides whether to call it:
- never in `PHYS_Interpolating` or `PHYS_MovingBrush`, so a pawn on a spline
  keeps the rotation its manager set;
- always for a `PlayerPawn`;
- otherwise when `bRotateToDesired` is set and `Rotation` differs from
  `DesiredRotation`, or when only `bFixedRotationDir` is set. The latter runs
  `AActor::physicsRotation`, a constant spin (`WiggentreeBark`).

With both flags clear, `AActor::fixedTurn` (`0x103f2e70`) returns the current
angle. `MoveTo` still writes `DesiredRotation`, without effect.
Pitch turns like yaw: `APawn::physicsRotation` calls `fixedTurn` for both with
`RotationRate * DeltaTime` in both games. It does not clamp pitch to
`RotationRate.Pitch`. Roll follows, from the turned pitch and yaw. The bank
factor is 4096 in `PHYS_Walking` and 28000 otherwise, and a pawn whose
`RotationRate.Roll` is zero has no roll.

HP2 rewrote the pawn's latent moves (`GameProfile::revised_pawn_moves`;
`moveToward` `0x103e6ed0`, `setMoveTimer` `0x103e6e30`, `rotateToward`
`0x103e7800`). HP1's rules are in
[`lev3-troll-bathroom-encounter.md`](lev3-troll-bathroom-encounter.md). In HP2:

- `MoveTo` and `MoveToward` turn and accelerate the pawn in the tick that
  starts the move.
- A move ends when the pawn passes its destination, not 16 units before it. The
  overshoot may be at most three times the distance moved in the last tick, and
  the height difference at most `max(CollisionHeight, 48)`.
- A pawn that has a speed but did not move is stuck. It arrives only within 4
  units, and otherwise its `MoveTimer` is cut short.
- `MoveTimer` starts at `1 + 1.3 * distance / speed` seconds.
- A swimming or flying pawn without `bCanStrafe` accelerates the way it faces,
  so it flies a curve toward its destination.

The low-gravity steering of a falling pawn, the `Touch` of a reached
`Inventory`, `bAdvancedTactics`, and the strafing moves are not modeled.
`MoveSmooth` first attempts the requested movement and then slides the
untraveled delta along the collision plane; it is not an alias for `Move`.
Actor movement delivers a new nonblocking contact's `Touch` callbacks
synchronously, moving actor first, before returning a blocking world hit to
physics. This preserves the native callback order when the same move then
destroys the moving actor on world impact. The active mover remains addressable
while the other actor's callback runs, so qualified calls back into that mover
execute in the same native callback chain.
Walking players use the same wall-slide response for non-pushable actor
collisions as for BSP walls.
`APawn::physWalking` and `APawn::stepUp` are the same routine in both games
(HP1 `0x103e6b60`, `0x103ec690`; HP2 `0x103f4130`, `0x103f94d0`), ported in
`physics/walking.rs`. Points that decide how creatures behave:

- A floor is walkable from a normal Z of 0.7. The pawn keeps 1.9 to 2.4 units
  above it. A floor within `MaxStepHeight + 2` is followed down without falling.
  Falling off steep trims instead sent HP2's gnomes `Landed`, whose script then
  plays the get-up animation, as if they had been knocked out.
- A pawn other than a running player, and without `bCanFly`, looks ahead for a
  ledge. It turns along the edge, backs away with `bAvoidLedges`, or leaves the
  edge only with `bCanJump` after `MayFall`. A pawn that may not leave goes back
  to where the tick began, and its latent move ends.
  `Pawn`'s movement setup sets `bCanJump`, so an HP2 imp chasing Harry does run
  over an edge that lies squarely between them; that is retail behavior.
- After touching a surface that is too steep but not vertical
  (`bHitSlopedWall`), it follows the foot of that slope instead of climbing it.
- The measured velocity is laid along the floor without changing its speed.

The automatic jump of a player at an edge is not modeled.

`AActor::processHitWall` (HP1 `0x103ecf20`, HP2 `0x103f9d30`) filters `HitWall`
for walking, flying, swimming, and falling without a bounce. A pawn is never a
wall. A pawn hears of a wall only while its `Acceleration` is not zero, and only
when the direction to `Destination` meets the wall more squarely than
`MinHitWall`. A walking pawn gets the normal without its Z. If nothing handles
the event, `bFromWall` is set, and in HP1 `MoveTimer` becomes -1.
Falling actors that hit a second wall use the original engine's
`AActor::TwoWallAdjust` response, projecting the remaining movement along both
surfaces instead of stopping in a corner.
Falling actors with `bBounce=True` call their authored `HitWall` event directly
for pawn collisions before applying the bounce response. Non-bouncing falls
retain `AActor::processHitWall`'s pawn suppression.
`Actor.SetLocation` validates its finite target before changing persistent or
scene state. When `bCollideWorld` or `bCollideWhenPlacing` is set, the target
cylinder or box is checked at the target and its nearby UE1 placement grid;
failure to find a clear point returns false without a location action.
`ULevel::FarMoveActor` then calls `CheckEncroachment(Actor, Dest, Rotation, 1)`
(HP1 `0x103a9fa4`, HP2 `0x103b3a04`). For an actor that is not a moving brush
and has `bCollideActors`, `bBlockActors`, or `bBlockPlayers`, it walks the
collidable actors overlapping the destination (HP1 `0x103ab5f0`, HP2
`0x103b55c0`). An actor counts when the inlined `Actor.IsBlockedBy(Other)`
accepts it (HP1 `0x103ab433..0x103ab5c6`), using the blocking rule below. For
each, it calls the placed actor's `EncroachingOn(Other)` and
refuses the placement at the first true result. `Pawn.EncroachingOn` is true
for brushes and, unless the pawn is a non-warping player, for other pawns. HP2
props such as `harrybed` descend from `HPawn`, so a cutscene `Teleport`'s
`SetLocation2` loop keeps raising Dobby until he clears the bed instead of
dropping him into it. Retail also sends `EncroachedBy` to blocking overlaps
after a successful check; OpenHP1 does not model that yet, nor the
moving-brush branch of this check. A successful placement updates
the cached collision location, emits its scene action, sends `Touch` only for
overlapping collidable non-based actors, and sends `UnTouch` for ended
contacts. Unlike swept `Move`, `SetLocation` does not carry based actors.
Actor collision honors HP1's `CollideType`: `CT_Box` uses the rotated
`CollisionRadius`, `CollisionWidth`, and `CollisionHeight` extents rather than
the default aligned cylinder. As in the original `Engine.dll`, a zero
`CollisionWidth` falls back to `CollisionRadius`. On the default aligned
cylinder `CollisionWidth` is a vertical offset: the cylinder stands that far
above `Location` (`UPrimitive::PointCheck`, `LineCheck`, and
`GetCollisionBoundingBox`, HP1 `0x103fa2f0` onward, HP2 `0x10406640` onward).
`Adv12Chamber`'s `CutScene1`, which starts the basilisk scene, lies 100 units
below the floor and reaches Harry only through its width of 100. An overlap
check raises the actor being checked against, not the checking actor.
`CT_OrientedCylinder` and the two oval types have primitives of their own in
retail; OpenHP1 still treats them as aligned cylinders without the offset.
`CT_Shape` uses the mesh's
offset, rotated primitive bounds. A sweep that starts inside an existing
overlap may move out instead of treating the exit surface as a new impact;
motion deeper into the overlap is a zero-time hit against its nearest
separating face. This also applies to aligned-cylinder sweeps against box-shaped
mover hulls, so a pawn authored slightly inside a platform is based on it.
In the original `res/System/Engine.dll`, `execSetRotation` calls
`ULevel::MoveActor` through vtable slot `0x8c` with a zero vector and proposed
rotator; `execSetLocation` uses FarMove slot `0x90`. OpenHP1 follows that
shared movement path. For a non-brush actor with no based actors, retail
`MoveActor` handles zero-delta rotation directly without collision or
`Touch`/`UnTouch` processing. Brushes and actors carrying based actors continue
through transform, based-actor, and final encroachment processing, but retail
does not run a continuous world or actor sweep when translation is zero. A
moving brush's final overlap is instead decided by its `EncroachingOn` policy;
accepted rotation turns based actors around the base's yaw. A successful
rotation updates the persistent transform, collision index, and scene action,
and every `Pawn` subclass receives that yaw in `ViewRotation`.
After loaded actors finish `SetInitialState`, `ULevel` runs one basing pass
over the actor list (HP2 `Engine.dll` `0x103a6fc5`-`0x103a70f6`, HP1
`0x1039dfcd`-`0x1039e100`; the two are identical apart from field offsets):

- An actor whose native `Actor.AttachTag` is set is based on the first actor
  in list order whose `Tag` matches, with `SetBase(Target, 0)`: the target
  receives `Attach`, the actor gets no `BaseChange`, and tagged actors are not
  changed. The search includes the actor itself, and an actor with an
  `AttachTag` never reaches `FindBase`, even when nothing matches. So the
  actor carrying the `AttachTag` rides the tagged actor: in HP2's
  `Ch4Spongify`, `ChestGold0` (`AttachTag` `LSTrapFloor`) rides
  `ElevatorMover3`, and the `ChallengeStar` actors ride their `StarPlat`
  movers. `Mover` declares a separate script `AttachTag` for its own slave
  setup, whose script bases the tagged actors on the mover before this pass;
  the native pass reads only the field `Actor` declares, so it ignores a
  mover's.
- Any other actor with no `Base`, with `bCollideWorld`, that is a
  `Decoration`, `Inventory` or `Pawn`, and whose `Physics` is `PHYS_None` or
  `PHYS_Rotating` calls `FindBase`. If that leaves its `Base` on the
  `LevelInfo`, the pass clears it with `SetBase(None, 0)`, after `FindBase`'s
  own notifying `SetBase` has already sent `BaseChange`.

`AActor::FindBase` (HP2 `0x103f2460`, HP1 `0x103e4fd0`) calls
`SingleLineCheck` from `Location` to `Location - (0,0,8)` with the actor's
cylinder extent and `TraceFlags` 7, and calls `SetBase(Hit.Actor, 1)` when the
hit differs from `Base`; a BSP hit is the `LevelInfo`.
`AActor::GetCylinderExtent` (HP2 `0x103816a0`, HP1 `0x1037a900`) returns
`(CollisionRadius, CollisionRadius, CollisionHeight)`, or for `CT_Box`
`(CollisionRadius, CollisionWidth, CollisionHeight)` with a zero width falling
back to the radius. For `CT_Shape` it asks the mesh, or else the brush:
`UMesh::GetCollisionExtent` takes `max(-Min, Max)` on each axis of
`GetCollisionBoundingBox(Owner, false)`. OpenHP1 uses half the shape bounds'
size there, which matches only for bounds symmetric about the origin, as both
`CT_Shape` actors that reach `FindBase` in `Grandstaircase_hub` are.
`ULevel::SingleLineCheck` (HP2 `0x103b6300`, HP1 `0x103ac180`; the same code
apart from field offsets) walks the time-sorted `MultiLineCheck` hits, skips the
source and its `Owner` chain, and with these flags stops at the BSP, at any
`Mover` whatever its block flags, or at another actor that blocks the source.
That test is `Source->IsBlockedBy(Hit)` inlined at HP2
`0x103b64d6..0x103b661b`, following the blocking rule described with mover
collision below. `ZoneInfo` hits need `TRACE_ZoneChanges` and are skipped.

`ULevel::SpawnActor` (HP2 `0x103b0749`-`0x103b07d3`, HP1
`0x103a6ce6`-`0x103a6d70`) makes the same `FindBase` call after the spawned
actor's `SetInitialState`, but reads no `AttachTag` and keeps a `LevelInfo`
base.
While a moving actor carries its based actors, its own state stays readable to
their scripts.
`GetWorldCollisionBox(true)` transforms the mesh's serialized primitive bounds
through its mesh and current actor transforms; the default form returns the
actor's collision bounds instead.
Movers participate in world collision through their transformed brush-model
hulls, including `PrePivot`, rotation, and non-uniform `MainScale`.
Normal movement continues to collide with an actor's own base so walking floor
probes stay supported; only movement imparted by that base ignores it.
Whether one actor blocks another follows `AActor::IsBlockedBy(Other)`
(`Engine.dll` HP1 `0x10352140`, HP2 `0x103580c0`). The same test is inlined in
`ULevel::MoveActor`'s hit loop (HP1 `0x103aa606..0x103aa7a8`, HP2
`0x103b443d..0x103b45eb`) and in `CheckEncroachment`; both games are identical:
- Other is the level: the result is `bCollideWorld`. World geometry is swept
  as BSP, so the level never appears as a collision actor.
- Other is a brush (`Brush` set and the class is a `Brush`): the actor needs
  `bCollideWorld`. Then the brush's `bBlockPlayers` applies if the actor is a
  player-controlled `PlayerPawn`, and its `bBlockActors` otherwise.
- The actor is a brush: the same test with the roles swapped. Projectiles get
  no special case in either brush branch.
- Otherwise each side tests the other: its `bBlockPlayers` if the side is a
  player-controlled `PlayerPawn` or a `Projectile`, and its `bBlockActors` if
  not. Both tests must pass.

A player-controlled `PlayerPawn` has a `Player` (`AActor::GetPlayerPawn`, HP1
`0x103520a0`). Only the pawn the host possesses has one, so other
`PlayerPawn`s are ordinary actors.

Movement tests the moving actor against each hit actor, encroachment tests
the moving brush or placed actor against each overlap, and the player touch
probe treats an overlap as a touch only when the player is not blocked by it.
Shipped `GridMover`s keep the class defaults: `bCollideWorld` from
`GridMover`, both block flags from `Mover`, and `bProjTarget` set in the map.
HP1 spells inherit `Projectile.bCollideWorld`; in `HPBase.u` only
`BaseCam.SetCollisionState` and `FireSeeds.pickupSeed` write that property. So
a spell is blocked by a GridMover rather than passing through it, and
`AActor::physProjectile` sends it `HitWall` with the mover as the wall. The
shipped `Mover.IsRelevant` lets a `bProjTarget` mover accept only a projectile
whose `IsRelevantToMover()` is true, and `GridMover.Bump` calls `IsRelevant`
itself. The embedded `HPBase` source of `IsRelevantToMover` returns true only
for `spellFlip`; that has not been checked against its bytecode.

A real mover contact also evaluates the mover's virtual `IsRelevant` callback
to decide whether to send `Bump`. This gate has no counterpart in
`Engine.dll`: HP1's `Engine.dll` never calls `IsRelevant`, and `MoveActor`
bumps blocking hits directly. Callback instance mutations and emitted actions
are retained in call order. A relevant non-blocking mover receives `Bump` at
the swept
contact location before the other actor finishes crossing it, so scripts such
as `GridMover.Bump` observe the actual impact side. Collision-only probes such
as `test_move_actor` and `actorReachable` use only the physical blocking
predicate and do not execute `Mover.IsRelevant`; arbitrary virtual script can
mutate more than instance fields and therefore cannot be made observational by
discarding only its returned actions.

The shipped `GridMover.Bump` derives `KeyPos[1]` from `Location - BasePos`,
then applies `MoveIncrement` on the dominant impact axis, subtracting for a
positive offset and adding for a negative offset. It enters the `BumpMove`
`Move` label; that state calls `DoOpen`, waits in `FinishInterpolation`, and
only then completes the opening sequence. OpenHP1 therefore treats relevance
evaluation, the key-position update, state entry, and latent interpolation as
one ordered authored path rather than replacing it with a fixed destination.
Moving brushes with `bCollideWorld` are swept against static BSP using the
center and half-size of their model's collision bounding box, with each
half-size reduced by 0.51 units (`ULevel::MoveActor`, HP1 `Engine.dll`
`0x103aa719..0x103aa830`). `MoveActor` asks the actor's primitive for that
box through the vtable, and a brush's primitive is its `UModel`, whose slot is
`UBoxPrim::GetCollisionBoundingBox` (HP1 `0x103fe7a0`, HP2 `0x1040be60`): the
model's serialized `BoundingBox` with its eight corners transformed by the
owner's `ToWorld` coordinates. The authored `CollisionRadius` and
`CollisionHeight` play no part, so a thin slab authored with a 128-unit
cylinder, such as Adv1Willow's rising stair movers or Entryhall_hub's Great
Hall doors, sweeps only its own volume. The extent trace covers exactly the requested
segment and applies the model line check's 0.5-unit hit pullback. This lets
authored movers reach a flush endpoint without sampling BSP beyond it, while a
subsequent move into the wall stops immediately.
The model leaf-hull clip preserves the original asymmetric 0.1-unit serialized
bound tolerance: minimum X/Y/Z move outward, maximum X/Y move inward, and
maximum Z moves outward.
The actors a moving sweep tests come from the level collision hash, not from a
bounds overlap test. `FCollisionHash::GetActorExtent` (HP1 `0x10303e22`, HP2
`0x1036b4e0`) files each actor under the cells covered by its primitive's
`GetCollisionBoundingBox(Actor, 1)`, which for a brush is the model box above.
`ActorLineCheck` (HP1 `0x10365cc0`, HP2 `0x1036c8c0`) visits every actor filed
in a cell that the trace box touches and calls that actor's primitive
`LineCheck`. The box spans the trace's start and end, grown by its extent,
including a zero extent. Script `Trace` and `TraceActors` reach the same
`ActorLineCheck`, so `SpellCursor.UpdateCursor`'s aim trace (native 277) skips
any brush whose hash cells it does not touch. A cell index is `(Value + 32768) / 256`, stored as a float and
converted by `fistp` with round-to-nearest-even. Core's only `_controlfp` call
changes precision, not rounding. The index is clamped to `0..0x3fff` with signed
compares, so an unconvertible value lands in cell 0. The distinction matters
for brushes whose leaf hulls are wider than their model box. Adv7SlythComRoom's
`OpenGates` movers are 2-unit slabs whose large faces are `NF_NotCsg` BSP
nodes. Behind their four edge planes the BSP is therefore solid out to the
32768-unit world box. Retail tests that slab only for traces in the gate's own
hash cells. Choosing candidates by hull bounds made the slab an invisible wall
across the common room.
While keyframe interpolation is active, the original `physMovingBrush` also
integrates the mover's velocity along `ZoneGravity` and moves it by that velocity
plus half the gravity acceleration for the tick. Any actual gravity displacement
is added to both `OldPos` and the active `KeyPos`, so the interpolation path
follows the falling brush. The interpolation calculation consumes the same
mutable remaining-frame time as gravity: an unfinished interpolation normally
reduces it to zero, so a falling mover stays active for the next game tick
instead of completing or falling to support in one frame. Only interpolation
overshoot can be processed again in the current tick. It returns immediately
once `bInterpolating` clears; an idle mover does not keep falling between
pushes.
Each interpolation step is one `MoveActor` call that carries both the keyed
location delta and the keyed rotation (HP2 `Engine.dll`
`0x10413e8e..0x10413ed2`). `MoveActor` sweeps the translation from the current
orientation. Unless the remapped hit time is at most 1e-4, in which case it
returns unmoved (`0x103b4602..0x103b4656`), it adds the realized part of the
delta to `Location` and stores the whole new `Rotation`, however short the
slide (`0x103b4ac9..0x103b4b0a`). It also turns the actors based on the brush
by the whole rotation change. Moving or turning those riders runs their
`Touch`, `Bump`, and zone events, which may read or call the mover, so the
runtime stores the mover's current instance for the duration.
`physMovingBrush` advances `PhysAlpha` by
`Hit.Time` only when `MoveActor` succeeds. It clears `bInterpolating` when
`Hit.Time`, which starts at 1.0, ends below 1.0. So a trapdoor whose slide is
jammed still swings open. Adv7SlythComRoom's `TrapDoorFromSlim` (`Mover22`)
rolls 180° while it slides 16 units toward the `Ectoplasma` that blocks it.
Open gaps in this path:

- When `Hit.Time` ends below 1.0, `physMovingBrush` also stores two 12-byte
  vectors at Mover `+0x510` and `+0x51c` (`0x10413f15..0x10413f48`). They are
  `HitPosition` and `HitNormal` (`Mover` fields `+0x208`/`+0x214` after
  `Actor`'s 0x284 and `Brush`'s 0x5c bytes). The runtime writes neither, and
  `GridMover.Tick` reads `HitNormal`.
- The runtime forces a full step for a zero-length move even when
  encroachment refuses the turn. Retail advances `PhysAlpha` only when
  `MoveActor` succeeds.
The outer `AActor::performPhysics` moving-brush branch then derives `Velocity`
from the frame's realized displacement. A completed idle mover consequently
has zero velocity on its following tick. Harry's `DoJump` adds the base's
`Velocity` once when he jumps; the `PHYS_Falling` change then unbases him (see
`setPhysics` below).
HP2's `ULevel::MoveActor` (`Engine.dll` `0x103b4317`-`0x103b433c`) runs that
world and actor line check for a `Mover` only when its `MoverEncroachType` is
`ME_StopWhenEncroach` through `ME_IgnoreWhenEncroach`. HP2 adds four
`ME_Really*` types (4 through 7), and a mover with one of them moves unswept, so
nothing stops it partway; its final overlaps still go through the encroachment
check and `Mover.EncroachingOn`. After the shared damage, destruction, and
player-bump handling, that event returns false for `ME_ReallyIgnoreWhenEncroach`
as it does for `ME_IgnoreWhenEncroach`, so the move stands. Grandstaircase_hub's turning staircases use
that type. Their rotated model box reaches the `LampEntrance` pawns beside
them, which would otherwise stop a staircase after its first few units. HP1's
enum ends at `ME_IgnoreWhenEncroach`.
Moving brushes also take the collision hash's ordinary actor-primitive sweep
with that same model box against each candidate's collision box; the 0.51-unit
extent reduction lets a supported brush travel tangentially
over another mover while real side contacts still stop it. After the move,
blocking actor overlaps run the mover's synchronous `EncroachingOn` event and
restore its previous transform when the event returns true; matching retail
`ActorEncroachmentCheck`, this later overlap pass skips non-static actor-owned
brushes. Accepted remaining overlaps receive `EncroachedBy`.
That final check never begins a touch. `MoveActor` calls
`CheckEncroachment(Actor, Location, Rotation, 0)` (HP1 `0x103aaf4e`, HP2
`0x103b4a44`), and the zero is `bTouchNotify`: `BeginTouch` for a nonblocking
overlap (HP1 `0x103abb6e`, HP2 `0x103b5c99`) needs it set, as `FarMoveActor`
does. A moving mover touches only the nonblocking actors its line check hits
(HP1 `0x103ab16d`, HP2 `0x103b4c77`), whatever `IsRelevant` says, so an unswept
`ME_Really*` mover, or one that only turns, touches nothing. Adv11aCorridor
depends on this: the stalactite `Mover13` (type 6) tilts through the floor into
`Trigger17`, a `Mover`-proximity trigger that the step plate `Mover5` sets off
to seal the corridor and close its crushing walls.
The overlap itself is `UModel::PointCheck` (HP2 `0x10435af0`, hull test
`0x10435f20`), and the sweep is `UModel::LineCheck` (`0x10438320`). Both carry
the brush's hull planes into world space with
`FPlane::TransformPlaneByOrtho` and test the other actor's box there, so that
box keeps its world axes however the brush is turned. The point check needs the
box center nearer to every plane than the box's support, so a flush contact is
no overlap. A model with an owner skips the serialized hull bounds that a level
model is also clipped to. The box is `GetCylinderExtent`, which gives a
`CT_Box` actor's sizes without its rotation.
Pawn mounting follows HP1's native `APawn::Mount` path: the surface must have
the authored `bHighLedge` flag, whether it belongs to the level BSP or an
actor-owned brush such as a mover. HP1 and HP2 share the `Mount` body (HP2
`Engine.dll` `0x103f8e90`): it checks the normal's Z, then that the pawn
faces into the wall, and only then finds the surface with
`FCheckResult::BspNode(Tolerance)` (HP1 RVA `0xFE8B0`, HP2 `0x1040c250`),
passing the largest component of `GetCylinderExtent`, so
`max(CollisionRadius, CollisionHeight)`. That search starts at the hit's
plane node and follows its coplanar chain. It takes the first node whose
plane normal is within `0.99` of the hit normal and whose polygon contains
`Hit.Location`, the pawn's location at the hit, within the tolerance past
every edge. If the location is outside the first edge, the remaining edges
are tested with the opposite sign. Hits on brushes move the location and
normal into the brush's local space first. A nonzero tolerance returns no
node when nothing qualifies. The surface owning that node must carry
`0x1000`. Because the tolerance reaches up to the collision height, a pawn
whose cylinder catches only the top of a ledge face still finds the
HighLedge polygon. Ch3Diffindo's shelf beside the Flipendo pillar, a 32-unit
strip at z 96–128 with open space below, can only be grabbed this way.
`APawn::stepUp` runs the same lookup with the same tolerance. HP2's falling
caller (`0x103fca8d`) passes `(0, 0, 1)` as the raise direction.
The original raised, diagonal, and
destination extent probes use `ULevel::SingleLineCheck` with `TRACE_Level |
TRACE_Movers`, ignoring ordinary actors, before the pawn's `Mount` event runs.
A successful mover mount bases the pawn on that mover. The destination is two
units above the diagonal hit, matching the native constant.
For an aligned-cylinder pawn, the mover portion of those probes preserves the
same cylinder shape used by ordinary actor-owned-brush movement. Using an AABB
only for the clearance probes makes its corners start inside angled ledge faces,
rejecting a mount that the preceding cylinder contact allowed.
In the shipped `Engine.dll` (`7756a2a3df7198d72f4706952196bee8adb3b79edfe7c8b3a5e4d2e3593d8ebc`),
the `APawn::Mount` body at image RVA `0xEBFB0` makes all three virtual
`ULevel::SingleLineCheck` calls with flags `0x6` and adds the `2.0f` constant
at RVA `0x1770EC` to the diagonal hit height. `APawn::stepUp` at RVA `0xEC690`
calls `Mount` before its own step movement.
HP2's `APawn::performPhysics` (`Engine.dll` `0x103f2b80`) ends every
movement mode, after the mode's routine, with a call to `0x103f29a0` that keeps
the HP2-only `Actor.SavedPrePivotZ` ("helps to step up / down stairs"). Off
`PHYS_Walking` it is zero. When walking, it first moves toward zero by the
horizontal distance from `OldLocation` times `StepHeight / StepWidth`, at most
`StepHeight`. A drop of `StepHeight` (within one unit) then sets it to
`StepHeight` less that decay, and a rise of `StepHeight` sets the negation. The
pawn's `Location` still snaps up each step. Script reads the value in
`BaseCamTarget.UpdateOrientation`, which adds it to the followed actor's height, so the
standard camera glides over stairs instead of jumping 16 units per step.
`USkeletalMesh::GetMeshCoords` (`0x10429a00`) also adds it to the Z of the mesh
pivot beside `PrePivot` (`0x10429b3f`), so the pawn's skeletal mesh eases over
the step with the camera; the runtime reports changes as
`ActorAction::SetSavedPrePivotZ`, and the scene folds them into the displayed
pivot of skeletal-mesh actors only. `Render.dll` only prints it in actor stats.
HP1's `Actor` has no such property or routine.
The diagonal probe starts at the raised location plus normalized horizontal
inward direction times `2 * CollisionRadius + MaxMountHeight * Hit.Normal.Z`.
It ends after subtracting `MaxMountHeight * (Up + Inward * Hit.Normal.Z)`, not
the full hit normal. The native arithmetic at RVAs `0xEC1C0..0xEC348`
therefore leaves the endpoint exactly two collision radii inward at the pawn's
original height for a vertical wall.
The flag comes from a polygon trace through the primitive that produced the hit
because convex-hull clipping planes do not necessarily carry the visible
surface's flags.
The horizontal probe offset uses the pawn's collision diameter, not its height.
Aligned cylinders sweep BSP box corners as rounded corners so the resulting
contact normal can slide a pawn through an adjacent opening.
`MakeNoise` records its pawn instigator's two short-lived noise slots, coalesces
nearby equivalent noises, then synchronously dispatches `HearNoise` to linked
pawns that pass the original class, team, range, stimulus, and BSP-visibility
checks.

`InstanceState`, an object's property values, is copy-on-write. Cloning one to
read a few fields is cheap, but changing either copy while both exist copies
every field. Native code that writes an actor should drop its clone first, or
take the instance out of the world and put it back.

Visibility checks use `BspCollision::line_blocked`, which stops at the first
blocker. Both it and the full line trace skip BSP subtrees whose bounds the
line misses.

Runtime-spawned actors use the same class-default mesh, material, lighting, and
animation assembly as actors serialized in the map. Adding their geometry may
grow the scene topology, so render consumers call `Renderer::reload_geometry`
when an in-place vertex update no longer fits.
Local player setup lazily spawns the concrete class in `PlayerPawn.HUDType` and
stores it in `myHUD`; authored HUD types may be `HPHud` subclasses such as
`QuidHud` or `BroomHud`, and a second initialization does not spawn another HUD.
Class-valued native arguments are runtime object handles and take precedence
over numerically overlapping serialized package references. Host-side spawns,
such as the level's `GameInfo`, `HUDType` and the HUD game, therefore pass a
handle for their class rather than a raw export reference: the handle table
carries across travel, so a low raw reference can name an actor of the
previous level.
`Actor.Spawn` runs a `FindSpot`-style BSP placement check before allocating an
actor handle when `bCollideWorld` or `bCollideWhenPlacing` is set. It uses the
class-default local collision extents, searches the adjacent axis and corner
spots, and ignores existing actors. The shared placement query uses a rotated
AABB for `CT_Box` and for `CT_Shape` once primitive bounds are registered;
cylinders and shapes without bounds use the shared cylinder query. Pre-allocation
Spawn has no scene-registered primitive bounds, so it currently takes the latter
path for `CT_Shape`; this is not claimed as HP1 Spawn parity. One-second
release replays attempted all 41 shipped maps (27 completed; 14 stopped in
pre-existing paths) and observed 1,927 Spawn invocations across 53 classes,
all `CT_None`, so the corpus has no exercised `CT_Shape` Spawn case. A found
spot
updates both `Location` and `OldLocation`. Spawned pawns link themselves into
`Level.PawnList` through `nextPawn`, matching the native `AddPawn` bookkeeping
used during `PreBeginPlay`; native `RemovePawn` unlinks the same list during
`Destroyed`.
HP1's `VisibleCollidingActors` uses the cached collision actors for a sphere
query, defaults its location and radius to the receiver, filters class and
hidden state, and does not perform a line-of-sight trace.
`PlayerCanSeeMe` walks that list and succeeds when a non-self pawn is within
500 units, has the actor in its 75-degree `ViewRotation` cone (or uses
`bBehindView`), and has a clear BSP trace from its `BaseEyeHeight`.
`LineOfSightTo` applies the receiver's `SightRadius` and accepts a clear BSP
trace from its `BaseEyeHeight` to the target's center, half-height top, or
half-height bottom; unlike `CanSee`, it does not apply peripheral vision.
`Pawn.actorReachable` is a bounded, non-mutating collision simulation: it
rejects unsuitable or player-only navigation points using their authored,
unpruned reach-spec paths sized for the pawn, rejects water and pain zones the
pawn cannot enter, checks the destination against BSP using UE1's 3x3x3
nearby-location probe, then uses the ordinary movement sweeps and wall-slide
response for up to five walking, flying, or swimming probes. Walking reaches
its horizontal goal first, then makes its final vertical sweep only toward
gravity. It is not a line-of-sight query.
`PickAnyTarget` considers non-Pawn actors with `bProjTarget` set, while
`PickTarget` considers living Pawns. Both retain only the best non-negative
fire-direction dot product within 2,500 units, require the receiver's
`LineOfSightTo` visibility, and write its aim and distance back through their
output arguments.
`SetOwner` updates the persistent `Owner` reference and sends `LostChild` and
`GainedChild` to the old and new owners.
`SetBase` maintains the reverse direct-base index used to carry attachments
during movement. It updates the old and new base's saturating `StandingCount`
before their `Detach` and `Attach` events, rejects self/descendant cycles, and
then sends the child's `BaseChange` when its `bNotifyActor` argument is set
(`AActor::SetBase`, HP2 `Engine.dll` `0x10381430`, HP1 `0x1037a6f0`). Every
retail `SetBase` call in both `Engine.dll`s, `FindBase`'s among them, passes 1
except the two calls in the level-start basing loop, which pass 0. Destroying a base clears its direct
children through the same path after `Destroyed`. An actor's serialized
`Level` base is retained for base-chain reads but is never a direct attachment:
it receives no reverse child, `StandingCount`, `Attach`, or `Detach` update.
`AActor::setPhysics(NewPhysics, NewFloor)` (HP1 `Engine.dll` `0x103e5140`,
HP2 `0x103f25c0`; identical apart from field offsets) is the one path every
physics change takes. Setting the current mode does nothing. Otherwise it
writes `Physics`, then for `PHYS_None`, `PHYS_Walking`, `PHYS_Rotating`,
`PHYS_Rolling`, and `PHYS_Spider` calls `SetBase(NewFloor, 1)` when the floor
differs from `Base`, or `FindBase` when there is no floor. Every other mode,
`PHYS_Falling` included, drops a set base with `SetBase(None, 1)`. Entering
`PHYS_None` or `PHYS_Rotating` finally zeroes `Velocity` and `Acceleration`.
Script's `execSetPhysics` passes no floor. `AActor::processLanded` (HP1
`0x103ed210`, HP2 `0x103f9fe0`, calls at `0x103faf89` and `0x103faf9c`) passes
its hit actor (the level for BSP) with `PHYS_Walking` for pawns and
`PHYS_None` otherwise.

So a pawn that jumps stops riding its platform. HP1's `Harry.DoJump`
(`HarryPotter.u` export 436) adds `TmpJumpZ`, `JumpZ` scaled by any
`JumpMultiplier` prop Harry stands on, to `Velocity.Z`. HP2's (`HGame.u` export
9282) caps the speed at `GroundJumpSpeed` and sets `Velocity.Z` to
`0.2 * Velocity.Z + JumpZ`. Both then add the base's whole `Velocity` with the
vector `+=` native (HP1 offset `0x01b6`, HP2 `0x01ea`) before
`SetPhysics(PHYS_Falling)`. HP1's `PlayerPawn.DoJump` (`Engine.u` export 3281)
adds only `Base.Velocity.Z`. The platform's momentum is inherited once, at take-off.
A moving brush's `Velocity` is its realized displacement over the tick, so a
mover that only turns contributes nothing, and a translating one contributes
its speed. Because the jump drops the base, the platform no longer carries or
turns Harry while he is airborne.
`SaveConfig` writes only `config` and `globalconfig` properties. Ordinary
`config` properties use the receiving class's `[Package.Class]` section;
`globalconfig` properties use their declaring class's section and config name.
Classes apply those values while constructing defaults, resolving a missing
derived `ClassConfigName` through its base class. `SaveConfig` refreshes cached
defaults afterwards, including cached derived classes that share a
`globalconfig` field.
The writable settings directory holds the executable-named INI for `System`,
`User.ini` for `User`, and one INI per other declared config name. Each
supported game has its own directory because the original games share names
such as `User.ini`. The executable's `GameProfile` names it: for HP1,
`OPENHP1_SETTINGS_DIR` overrides the location; otherwise it is OpenHP1 under
macOS Application Support, Linux XDG config (`openhp1`, or `~/.config`), or
Windows `APPDATA`. HP2 uses the same scheme with OpenHP2, `openhp2`, and
`OPENHP2_SETTINGS_DIR`.
Missing files are seeded from their read-only installed counterparts and,
respectively, `Default.ini` or `DefUser.ini`. Each update is atomic; package
files and all installed INIs remain read-only.
Config serialization is intentionally type-directed: scalars, named byte
enums, package object/class references, `Color`, `Vector`, `Rotator`, dynamic
string arrays, and fixed string/name arrays round-trip through the same parser.
Object paths resolve case-insensitively. Invalid scalar or enum text reports a
configuration error rather than changing an authored default to zero; structs
outside those representations are not written.
The shipped Engine metadata declares `Actor.ConsoleCommand(string)` and
`PlayerPawn.ConsoleCommand(string)` with string returns, while
`Console.ConsoleCommand(coerce string)` returns bool. The runtime preserves
those contracts: Actor and PlayerPawn return the host output, and Console
returns whether the host handled the command. The production game installs
`ConsoleCommands` before level events; `runtime_scan` installs its deterministic
headless equivalent. A runtime without that host reports the named native as
unimplemented rather than inventing an empty result.

The host reads configuration from the shared settings overlay. `FLUSH` writes
only queued changes through that overlay (and only the headless scan's
in-memory changes are discarded); it never modifies the installed `System`
directory. `SET Input <key> <binding>` does not wait for `FLUSH`. HP2
`Core.dll` `UObject::StaticExec` sends `SET` to `GlobalSetProperty`
(`0x1015f300`) with Immediate set. That updates the live objects and the class
defaults, then calls `SaveConfig` straight away. The host therefore writes the
binding to `User.ini` at once, and the shell picks it up the next time it
captures input. `HPMenu.FEInputPage.SetKey` depends on this: assigning a key
that is already an action's second binding sends `SET Input` for the first
key with the action removed.

`SaveGame N` writes `Saves/saveN.usa` below the same settings directory. `open` and `start` with that save name load it. HP2's
`UGameEngine::Exec` (`Engine.dll` `0x103a29b5`) always takes `LoadGame`, and
when its argument starts with a digit it formats `SaveN.usa` below the save
path and calls `LevelInfo.ServerTravel` with it (`0x103a2b8a`). The script then
runs `GameInfo.ProcessServerTravel` and the player's `PreClientTravel`, and the
travel loads the save. `ScriptRuntime::server_travel` does the same, and the
shell opens slot `N` when a travel URL names a save file. HP2 runs `LoadGame 0`
from `harry.stateDead`. While `Snap N` and
`Shot` are captured by the game surface as numbered top-down 32-bit BMP files.
The queue accepts a command only after it has a game owner; actual asynchronous
readback or file errors remain game diagnostics because these shipped calls
discard their return values.

Save files contain an OpenHP1-owned, versioned snapshot rather than a copied
map package: a normalized map identifier and stable package-stem/export
identities identify mutable state. The decoder bounds file size, collection
counts, nesting, names, and version before restoring into a freshly
registered authored map. Script property floats and vectors are stored bit
for bit, NaN and infinities included, because retail writes them that way:
HP2 `Core.dll` `UFloatProperty::SerializeItem` (`0x10171580`) is a plain
`Ar.Serialize(Value, 4)`. Shipped maps depend on this. Several oversized
`GreenJellyBean` exports in `Ch3Diffindo.unr` carry garbage serialized
values, such as a NaN `OldLocation`, and a save that refused them failed for
the whole level. Engine-owned timing values (timers, latent sleeps,
animation commands) must still be finite. It rejects snapshots taken during an active
iterator or script execution. Restore rebuilds runtime caches, projects saved
instance fields through the ordinary scene-property path, and resumes saved
animations at their saved phase. Platform mixer voices are intentionally
transient: they are omitted from a save and an empty audio host is used after
load.
Destroyed actors retain their saved identity for references but are excluded
from rebuilt tick, collision, and attachment caches.
Version-3 saves keep the actors script spawned, as retail's save package
keeps every actor of the level: each is written with its class, slot, and
values, and references to it survive. Objects that script constructs with
`new` (the console and its UWindow objects) are left out, since they belong to
the game session rather than the level. Retail's `UGameEngine::SaveGame` runs
`ULevel::CleanupDestroyed(1)` before writing (HP2 `Engine.dll` `0x103ab621`,
vtable slot `0x9c`), which clears every reference to a destroyed actor, and a
destroyed actor has already left the level's actor list. A save therefore
leaves destroyed spawned actors out and writes references to any destroyed
actor as `None`; a state's latent wait on a left-out actor resumes. Destroyed
authored actors stay recorded as destroyed, because a restore registers the
authored map first. A version-3 save restores into a map
that is registered but not started, because retail's `UGameEngine::LoadMap`
spawns no `GameInfo` while `LevelInfo.Game` is set and skips `InitGame` and the
begin-play events for a level that has begun play (HP2 `Engine.dll`
`0x103a698e` and the `bBegunPlay` test at `0x103a6bbd`). Restore recreates each
spawned actor in its saved slot from its class defaults, emits the same scene
spawn action `Spawn` does before any value is projected onto it, then lays the
saved values over it. The host then logs the player in as on any map start:
`GameInfo.Login` returns the saved `PlayerPawn` that has no `Player`, so the
host possesses it and runs `SpawnPlayActor`'s accept events and
`ScreenActorsByGameState`. HUD setup finds the saved `myHUD` and spawns none.

Versions 1 and 2 left spawned actors and references to them out. Those saves
still restore over a freshly started map: the host rebuilds the game and the
player's possession and HUD, then lays authored actor state over them. HP2's
wand is spawned by `harry.TravelPostAccept`, which that rebuild does not run, so
an HP2 version-2 save loads without a wand.

### Persistent actors (HP2)

HP2's levels remember their `bPersistent` actors between visits. The hub maps
set the flag on their one-time cutscenes, chests, cauldrons, and some
characters, and `CutScene.Play` returns at once when `bPlayOnce` is set and
the kept `nPlayedCount` is above zero. HP1 has no such mechanism.

`harry.LoadLevel` runs the console command `SAVEPACTORS` before it travels.
`UGameEngine::Exec` answers it with `ULevel::SavePersistentActors` (HP2
`Engine.dll` `0x103b9030`), which writes `cache\<map>_pa.cache`: the map's
name, file size, and file time, then each `bPersistent` actor in the level's
actor list with its name, class, and properties.
`UStruct::SerializeTaggedPersistentProperties` (`Core.dll` `0x10129300`) writes
every property, equal to its default or not, except native and transient ones
and `AuxAnims`. Object references are not kept, because the file archive in
`Game.exe` inherits `FArchive`'s empty `operator<<(UObject*&)`; the scripts copy
the names they need into `PersistentLeadingActor` and `PersistentNavPName`. The
actor's state is not written either: `Characters.PostBeginPlay` returns to the
state that `LoadLevel` stored in `PersistentState`.

`UGameEngine::LoadMap` calls `ULevel::LoadPersistentActors` (`0x103b9e40`) for
every map but `Entry`, before it spawns the `GameInfo`. It matches actors by
name, spawns the ones the map lacks at the origin, overwrites the properties,
and clears `bScriptInitialized` so that the begin-play loops, which skip actors
with that flag, include them. Persistent actors the file does not name were
destroyed on the last visit and are destroyed again. None of this runs script:
`AActor::ProcessEvent` (`0x10380690`) drops every event until `bBegunPlay` is
set. A map whose size or time changed keeps its authored actors. A loaded save
travels to `SaveN.usa`, which has no such file, so its actors come from the save
alone.

`ScriptRuntime` takes the record when the script issues `SavePActors`
(`world/save/persistent.rs`), keeps the records of all maps in memory, and hands
them to the next level through `PersistentObjects`.
`initialize_runtime_with_console` applies the map's record at the same point as
`LoadMap`. The record also holds the actor's timer and running animation, which
retail keeps in ordinary properties and OpenHP1 outside them.

A saved game carries the records: `SavePersistentActorCache` (`Core.dll`
`0x10157790`) replaces the save slot's `*_pa.*` files with the cache whenever a
game is saved, and `LoadPersistentActorCache` (`0x10157e20`) empties the cache
and copies them back when one is loaded. The shell does the same with
`<map>_pa.cache` files next to `saveN.usa`, in OpenHP1's own format. A new game
starts without records, and its first save removes the previous game's files.
A save made before this existed has none, so its hubs replay their cutscenes
once more.

`PlayerPawn.ClientTravel` emits a host action with its URL, raw UE1 travel-type
byte, and `bItems` flag; the script runtime neither parses nor opens the next
map. Before the game host opens that map, it captures the player's compiled
`0x00010000` (`travel`) value properties and restores matching properties on
the destination player before the automatic slot save. As in retail
`ULevel::SpawnPlayActor`, which imports them after `SetPlayer` fires `Possess`
(HP2 `Engine.dll` `0x103b210c`), they are restored after the destination
player's `Possess` and before GameState screening and HUD setup. Around the
import the same function sends the player's `TravelPreAccept`, then
`GameInfo.AcceptInventory`, the player's `TravelPostAccept`, and
`GameInfo.PostLogin` (HP2 `0x103b215c`, `0x103b2996`, `0x103b29eb`,
`0x103b2a7c`; HP1's `SpawnPlayActor` has the same sequence). Every map start
runs them, travel or not: HP2's `harry.TravelPostAccept` spawns his
`baseWand` when his inventory is empty. This preserves HP1's
beans, house points, wizard-card array, health, and quest flags. Retail
matches each destination property to a saved one by name
(HP2 `0x103b27a4..0x103b289d`): an object property whose class derives from
`AActor` (`0x105de700`) takes the travelling actor of the same name, and every
other property, class references included, goes through the property's
`ImportText`. The runtime therefore copies references to package objects
outside the old level, such as the spell classes in HP2's `harry.SpellBook`.
Actor-valued travel properties are omitted until the runtime can remap the
travelling actors; references to the old level's objects are never copied.
`LevelInfo.ServerTravel` uses the same host action.

The compiled `LevelInfo.ServerTravel` (HP1 and HP2 `Engine.u`) stores the URL
in `NextURL` and calls `GameInfo.ProcessServerTravel` only while `NextURL` is
empty, and the engine travels to `NextURL`. The first request a level
receives therefore wins, and later ones do nothing. The runtime asks the host
to travel only when `NextURL` was empty before the call. The host console's
`ChangeLevel` stand-in also stores its URL in `NextURL`. HP2's BeanRewardRoom
sends four requests when its timer ends and no GameState screens its
`TriggerChangeLevel` actors; the first, `EntryHall_Hub`, is the one that
travels.

`UGameEngine::Tick` travels by calling `Browse`, then empties `NextURL` on the
level in `GLevel`, which by then is the new one (HP2 `Engine.dll`
`0x103aa323`-`0x103aa3f1`, HP1 `0x103a11ea`-`0x103a12b8`). A travel the new
level requests while it loads is therefore dropped. Ch6WizardCard depends on
this: `SmartStart2`, where Harry arrives from Grandstaircase_hub, lies inside
`TriggerChangeLevel0`, the exit back there, so placing him touches the exit.
`ScriptRuntime::finish_server_travel` does the same once the shell has set up a
level change or a saved game. Without it the dropped request stays in `NextURL`
and blocks every later travel. OpenHP1 once wrote saves in that state; loading
one clears it. Retail reaches this code for `LoadGame`, which calls
`ServerTravel`. Its launcher's `-LOADGAME=0` start was not traced, but a retail
save holds no such leftover request, so the result is the same. A map or new
game the game is started on directly keeps `NextURL`.

Harry then stands in the exit without leaving, because `AActor::BeginTouch`
(HP2 `0x10380bd0`) sends nothing for an actor already in `Touching`
(`0x10380d32`). The player's per-frame touch check shares the touching pairs
that movement and placement record, so each contact sends `Touch` once.

Before travelling, the player receives `PreClientTravel` once. Native
`APlayerPawn::execClientTravel` (HP2 `Engine.dll` `0x10414890`) sends it when
the pawn has a `Player`. A standalone `GameInfo.ProcessServerTravel` sends it to
the local player instead of calling `ClientTravel`. Without a script
console, the host console's `ChangeLevel` stands in for
`HPConsole.ChangeLevel` → `Level.ServerTravel`, so it sends `PreClientTravel`
before its host action; HP2's script console runs `HPConsole.ChangeLevel`
itself. HP2's
`harry.PreClientTravel` stores `Level.LevelEnterText` up to its first `.` as
the travel property `PreviousLevelName`. `UGameEngine::LoadMap` (HP2
`0x103a5c56`-`0x103a5cf4`, HP1 `0x1039cc04`) fills an empty
`LevelInfo0.LevelEnterText` with the travel URL's map. The runtime uses the map's file name for it, the form the
original's own level changes pass. On arrival, `harry.TravelPostAccept` moves
Harry to the `SmartStart` whose `PreviousLevelName` matches
case-insensitively, and saves if that start sets `bDoLevelSave`. This is how
leaving `Adv1Willow` starts Harry at Grounds_Night's `SmartStart1` by the
Whomping Willow. There, under `GSTATE010`, `CutScene4` brings Ron to
`ronstart1`. `PreClientTravel` records the name only while no save is queued.
`PlayerPawn.SaveGame` just sets `bQueuedToSaveGame`, as `TravelPostAccept`
does on arrival at a `bDoLevelSave` start such as Adv1Willow's. The next
`UGameEngine::Tick` (`0x103a9bb7`-`0x103a9ce4`) clears the flag and calls
`UGameEngine::SaveGame(0)` (`0x103ab430`), then returns without ticking the
level. That save sends `PreSaveGame` to every level actor and writes
`Save0.usa`, the save HP2's menus open with `LoadGame 0`. The runtime does
the same at the start of its tick and asks the host to save slot 0. HP1's
`PlayerPawn` has no such flag.
The game shell runs the console commands a tick issued before it ticks
again, even inside a fast-forwarded frame of several ticks, so the snapshot
is taken right after the servicing tick, as in retail. The save then comes
before a level-start cutscene: `CutScene.Idle` waits `Sleep(0.2)` before
`Play` when `bDoImmediateStart` is set, which `PostBeginPlay` does for
`bLevelLoadStarts`. On load, `OnResolveGameState` sends each cutscene in the
current GameState back to `Idle`, so that cutscene plays from the start.
A save taken in the middle of a cutscene cannot resume it. Logging in sends
the player `Possess`, and HP2's `PlayerPawn.Possess` → `StartWalk` →
`Pawn.ClientReStart` ends in `GotoState(PlayerReStartState)`. The captured
Harry leaves his cutscene state, so a thread waiting for his cue never
continues and `BaseCam` stays in `StateCutSceneCam`. The shell once deferred
the save to the end of a 16-tick fast-forward frame, which wrote saves like
this when Entryhall_hub's `04020GoToPotions` started on arrival.
With no matching start, Harry keeps the map's `PlayerStart`, which
in Grounds_Night is the castle door. The shipped `CutScene4` releases `BaseCam`
before sending it `FadeIn`, so the original logs the same `CutError`.

HP2's map loader (`Engine.dll` `0x103a5430`) calls
`ULevel::ScreenActorsByGameState` (`0x103b86d0`) for every level package but
`Entry`, after `SetInitialState`, the base pass, and `SpawnPlayActor`, before
the first tick. The first `bIsPlayer` pawn's upper-cased `CurrentGameState`
selects the state; an empty or `NONE` state, or one absent from its
`GameStateMasterList`, skips the pass. For every actor, an
`ExcludeGameStates` string containing the state clears `bInCurrentGameState`.
Otherwise the upper-cased `Group` name is scanned for comma-terminated
`GSTATE` tokens of `GameStateTokenLen` characters that occur in the master
list (others are logged as invalid): one equal to the state sets the flag, and
a `Group` with only other tokens clears it. Actors with neither keep their
flag. The pass then sends every actor `OnResolveGameState`, whose HP2 overrides
hide and disable out-of-state actors and put a `CutScene` into `disabled` or
`Idle`. OpenHP1 runs it from `resolve_player_game_state`; the
viewer path without a player login runs it at the end of startup. The
original's `GAMESTATE=` command-line override is not exposed. HP1's
`Engine.dll` has no such pass and its `PlayerPawn` no `CurrentGameState`, so
HP1 maps take the empty-state exit. The authored
`ServerTravel("?Restart", false)` death path reloads the current map without
restoring the dead player's travel state.
Compiled `GameInfo.ProcessServerTravel` distinguishes remote players with
`NetConnection(P.Player)`. The local `Player` object is a `Viewport`, so the
host bridge must make that cast false without trying to resolve its synthetic
`<host-player>` identity as a package; the remaining standalone path then
queues the authored travel normally.
`PlayerPawn.UpdateURL` emits a host action carrying the option/value for
case-insensitive replacement and an optional `User.DefaultPlayer` persistence
request; the runtime never mutates map packages. OpenHP1 is a local-only host, so
`PlayerPawn.GetPlayerNetworkAddress` intentionally returns an empty string
until a network host supplies an address.
`Pawn.CheckValidSkinPackage` accepts only a scanned, parseable local package
whose skin-package name is compatible with the requested mesh; it never treats
the requested name as an arbitrary filesystem path.

Cutscene cameras use UE1 vector/rotator transforms, `Trace`, and pawn visibility
tests. BSP trace hits return the active `LevelInfo`, as UE1 UnrealScript
expects. Native `Actor.Trace` always checks world BSP and moving brushes;
`bTraceActors` additionally enables other colliding actors. This matters for
the compiled `BaseCam` positioning code, which avoids walls with traces while
its normal state disables physical camera collision. The closest enabled actor
or BSP hit wins.
`TraceActors` returns actor and BSP hits with their output locations and
normals.
The shipped game authors its horizontal `FOVAngle` for a 640x480 viewport.
Wider viewports preserve that 4:3 vertical span and extend the horizontal view,
so authored follow cameras do not lose their subjects above or below the frame.
HP2's Quidditch matches use the player's default 90 degrees.
`QuidditchDirector.SetCameraToFollowSnitch` places `BaseCam` 175 units
(`CameraTrailDist`) behind a `QuidditchCameraTarget`, which chases the Snitch
beside Harry, with a move tightness of 10. At the Snitch's speed of 800 the
camera therefore trails that target by about 240 to 250 units. When the match is
lost the script aims it at the opposing Seeker instead.
In the runtime's Unreal coordinate representation, `vector >> rotator` turns
an authored local offset into world space and `vector << rotator` reverses that
transform. Camera scripts rely on this distinction for their follow offsets.
Positive pitch points toward positive Unreal Z, matching the actor transform;
`rotator()` and `vector()` preserve that inverse relationship. Broom acceleration
and spell-target rays both consume this shared direction conversion.
`WarpZoneInfo.Warp` and `UnWarp` apply the corresponding inverse coordinate
transforms to their location, velocity, and rotation output parameters.
Harry's authored `PostBeginPlay` selects `BaseCam`; the game does not override
that view target. Returning Harry to `PlayerWalking` is not the end of the
cutscene camera sequence: its later `ExitCutState` action restores the saved
third-person camera state and position.
Lev_Tut2 intentionally possesses its authored `BroomHarry0`; `CutHarry0` and
`CutPotionHarry0` inherit `baseChar` and exist only for cutscenes. The broom
pawn's `Possess` calls `BroomPracticeReferee.OnPlayerPossessed`, which triggers
the `Intro` cutscene and transfers the view to its `BaseCam`.
Desktop input follows the original ground controls: W/S or up/down move,
A/D or left/right turn, right click/Control jump, and left click/Alt cast.
Ground left/right also feeds `aStrafe` at twice the `aBaseX` rate from the
shipped bindings, preserving lateral movement while Harry's facing is fixed.
The original `DefUser.ini` leaves W/S unbound and maps arrow up/down to
`bBroomPitchUp`/`bBroomPitchDown`; its `bInvertBroomPitch` default is false.
OpenHP1 retains that arrow-key mapping while its added WASD controls use W to
pitch up and S to pitch down. A/D and left/right feed broom yaw. As displayed
by OpenHP1's options page, Z boosts and X brakes; this avoids conflicting with
the added A/D steering controls. Ordinary jump activates broom action but does
not boost.
This is the original non-inverted behavior when `bInvertBroomPitch` is false;
setting it true gives flight-stick controls (W/down and S/up) and reverses mouse
broom pitch too.
The shipped `DefUser.ini` gives vertical `aMouseY` speed `6.0` and
`aBroomPitch` speed `-6.0`; OpenHP1 preserves those opposite signs.
`PHYS_Flying` retains all three measured velocity components after movement;
only walking lays velocity along the floor. This lets BroomHarry's
authored `Acceleration = 200000 * vector(Rotation)` sustain its full vertical
speed at the configured 60-degree pitch limits.
Pawn physics runs once with the actor tick's full delta, matching retail
`APawn::performPhysics`; it is not split into host-only fixed substeps. A flying
pawn that meets a wall (normal Z below 0.2) without diving or climbing steeply
steps over it with `stepUp`. Any other collision performs the original
first-plane slide and second-plane `TwoWallAdjust` before its final corner
move. After movement, pawn rotation
derives roll from actual local lateral acceleration, caps it at the authored
`RotationRate.Roll`, blends toward the bank at 5/s, and relaxes at 8/s.
Keyboard axes use UE1's press delta of 20; mouse axes use its raw-motion delta
of 16, followed by the authored `Speed=6.0` and UE1's
`DeltaTime * 150` rate normalization. Desktop raw motion receives an additional
2.5x scale so a full-height spell gesture fits within a modern trackpad stroke;
its downward-positive window Y is inverted to the original upward-positive
`aMouseY` axis before the separate negative `aBroomPitch` binding is applied.
The held cast button is exposed through the player input properties, while its
press dispatches the original `AltFire` exec so the active state owns sound,
animation, and spell logic. Space remains separate from jump, matching
`HPConsole.KeyEvent`: its press/release state persists until Harry's shipped
`PlayerInput` consumes the press while `CarryingActor` is set, after updating
that actor from `WeaponLoc` and `WeaponRot`, and then dispatches `AltFire`.
The original renderer derives those pawn fields every frame from the authored
mesh attachment triangle's coordinate frame (`FCoords::OrthoRotation`), so
OpenHP1 synchronizes the same attachment origin and rotation after animation
sampling and before script input. `PlayerInput` and `PlayerTick` run at the
player's position in the actor tick order, so later actors observe the current
frame's processed mouse values as they do in UE1.
Captured mouse-button events always reach gameplay after egui observes them, so
releasing cast cannot leave the held `bAltFire` input stuck.
Holding + (main keyboard or numpad) or F in the game shell runs 16 ordinary
world, animation, player, trigger, camera, and audio-action ticks per rendered
frame. This debug fast-forward preserves event ordering and latent callbacks
rather than jumping runtime state; held movement/casting input repeats while
one-shot jump and mouse input do not.

The shell resolves movement keys from the active user configuration's
`[Engine.Input]` section as `UInput::Exec` does: a key's `|`-separated commands
run `Axis <name> Speed=<value>` directly or through the first alias with that
name, and each held key adds `Speed * 20` to `aBaseX`, `aBaseY`, or `aStrafe`.
HP2's `DefUser.ini` binds `A`/`D` to `StrafeLeft`/`StrafeRight` and the arrow
keys to `RotLeft`/`RotRight` (`aBaseX` speed 200) without strafing, while HP1
binds `Left`/`Right` to `RotLeft | StrafeLeft` and leaves `W`, `S`, and `D`
unbound. A letter key whose binding has no movement axis keeps the shell's
convenience copy of the matching arrow key, which preserves HP1's WASD. The
shell re-reads the bindings when play regains input after a menu.

The `` ` `` key toggles a resizable developer console pinned to the bottom of
the game window. While it is open, egui receives keyboard and mouse input and
game input remains released. Its vertically scrollable, wrapping output and
command history last for the current process. Command metadata and handlers
live under `crates/openhp1-shell/src/app/console/commands`; the same registry
dispatches commands and generates `help`, so adding a command in one handler
module also documents it in the console.

The registered developer commands are:

- `load <level>` resolves a case-insensitive `.unr` name inside the active
  installation's `Maps` directory and starts a fresh level runtime.
- `travel <level>` resolves the level the same way and calls
  `LevelInfo.ServerTravel(level, True)`, as HP2's `HPConsole.ChangeLevel`
  does. The player arrives with their travel properties (GameState,
  collectibles, cards, spells) and the level's arrival events run, so a
  level-start cutscene plays again. Travelling to the current level this way
  recovers a save taken mid-cutscene (see the queued-save notes above).
- `reset` starts the current level again from its original state.
- `respawn` restores the most recent authored save point reached in the current
  level; it reports an error when no save point has been reached yet.
- `fly` preserves the player while enabling the no-clip camera. WASD moves,
  Q/E moves vertically, the mouse looks around, and Shift increases speed.
  `play` returns to the normal player camera, while `here` places the player at
  the fly camera through the runtime's normal collision-aware placement seam.
- `report <issue>` writes a timestamped Markdown file under the writable
  settings `Reports` directory. It records level/player/camera/runtime/renderer
  state, current errors and capability diagnostics, and named actors within
  2048 Unreal units of the player. `movertrace on` clears and starts a bounded
  moving-brush collision trace that the next report includes; `movertrace off`
  disables it.
- `help [command]` is generated from the command registry.

Console scrollback and command history survive fresh and saved level loads for
the lifetime of the game process.

Script `Name` comparisons treat a missing object/name value as UE's canonical
`None` name.
`MetaCast` returns a class object only when it is the requested class or derives
from it; non-class and incompatible objects become `None`.
Numeric natives interpret a null-context scalar result as the typed zero value
that UE writes into the expression result buffer. Mixed-type natives zero each
argument by its declared parameter type, so HP2's
`Spider.getNewDirection` reads `vToMarker * currentMarker.CollisionRadius`
with no `currentMarker` as a zero vector. The 12-byte zero fill is represented
as the zero vector because the context does not name its type; natives whose
parameter is a rotator, including `GetAxes` and `GetUnAxes`, read it as the
zero rotator, as HP2's `QuidditchCameraTarget.Pursue.Tick` requires for
`LookForTarget.Rotation` with no target.
Assignments likewise preserve the destination type when a null context zeroes
a 12-byte `Vector` or `Rotator` result.
Shipped `Core.dll::execContext` (`0x10102ae0` -> `0x10133510`) reads the encoded
skip and zero-fill size at `0x10133589..0x101335a6`, then zeroes that many bytes
in the caller's result buffer at `0x101335c1..0x101335d5`. This distinction is
required by `Hub4.u`'s compiled `SneakFilch.LookAround` assignment at `0x0024`,
whose nullable `LastBaseStation.Rotation` result is a rotator, not a vector.
Switches likewise compare an untyped null-context result as zero when their
case values establish a numeric or boolean type.
String switch cases compare without regard to case: `Core.dll::execSwitch`
(`0x101029d7` -> `0x10133a60`) compares zero-sized (string) case values with
`appStricmp` and all other types with `appMemcmp`. HP2's `CutScript.ParseCommand`
relies on this, switching on authored keywords such as `Capture` with
upper-case cases such as `"CAPTURE"`.

HP1 `CreateAnimChannel` creates the requested channel through the normal actor
spawn lifecycle with the source actor as `Owner`, matching
`AActor::CreateAnimChannel` in the shipped `Engine.dll`. Channel scripts such
as `Hub5.fluffyHead` dereference that owner for the parent mesh and gameplay
state. The channel retains the parent's animation sequences and notifications,
matching the skeletal-mesh pointer copied by the native function. A save
keeps the channel but not that table, so a restored channel, and every
channel whose owner registers its sequences again, takes the owner's
sequences. Without them the channel's `PlayAnim` finds no sequence and
`FinishAnim` returns at once: HP2's `cHarryAnimChannel.stateCast` is
`FinishAnim(); Owner.StopAiming();`, and the spell is cast from the cast
animation's notify, so a loaded game would cancel every cast.
Each registered channel is mirrored to the scene as `SetAnimationChannels`
with its actor and root bone index, after creation and after a restored save;
animation requests addressed to a channel actor drive that channel's clock on
the owner's mesh, and destroying the channel actor removes it. The channel
array is actor state that changing the owner's display (draw type, mesh,
physics and other properties that rebuild its rendered mesh) leaves alone, so
the scene carries each channel, its clock, and its sequence (by name) across
such a rebuild. Dropping them there left HP2 Harry's `cHarryAnimChannel`
without effect: the `CastAim` and cast poses never raised his arm, and the
spell, which `baseWand.ProjectileFire2` spawns at
`WeaponLoc + (vect(0,0,20) >> WeaponRot)`, started from the idle wand by his
legs.
`CreateAnimChannel`'s optional `bTransient` (HP1 and HP2) and
`bNotReplaceable` (HP2 only) become channel flag bits 8 and 9 (HP2
`Engine.dll` `0x104160da..0x10416117`). `PlayAnim`, `LoopAnim`, and
`TweenAnim` all reach `AActor::PlayAnim`, which, for an `AT_Replace` request
(the default `Type`; `TweenAnim` always passes it) without a root bone or on a
mesh without bones, walks the caller's own channels from last to first before
it looks up the sequence (HP1 `0x10409256`, HP2 `0x10416c9c`). It skips
`bNotReplaceable` channels, destroys `bTransient` ones, and sets the rest's
`AnimSequence` to `None`, so they stop layering over the pose. Their latent
`FinishAnim` keeps waiting, since `execPollFinishAnim` resumes only on
`bAnimFinished`. HP2 Harry depends on this to drop the aiming pose: on
release, `PlayerWalking.PlayerTick` sends `HarryAnimChannel` to
`stateCancelCasting` and, through `StopAiming`, straight on to `stateIdle`, so
the channel's own idle `PlayAnim` never runs. Harry's next replacing idle
`LoopAnim` clears `CastAim` instead. No shipped script passes either flag. The
transient channels native `PlayAnim` creates for a root-bone request, and the
reuse of a matching existing channel in `CreateAnimChannel`, are not modeled.
`PickTarget` selects visible living pawns within 2500 units using the authored
fire direction and updates its `bestAim` and `bestDist` output parameters.
`Object.Localize` reads case-insensitive section/key values from the package's
file for the selected language, retries `Package.int` for a missing key when
that language is not `int` (as Core's `Localize` does), and returns an empty
string when no entry is available. Each file is read once per map load.
A package name containing `\` or `/` is a path relative to the `System`
directory, as in HP2's `Cutscenes\00001PrivetIntro`; each directory matches
case-insensitively.
Native class imports without serialized class exports remain opaque class
handles so `DynamicLoadObject` can resolve qualified resources such as sounds.
`DynamicLoadObject` follows `StaticLoadObject`: only the outermost package and
the object name and class select the export, ignoring groups, and the
highest matching export index wins (the linker's export hash chain order).
`GetSoundDuration` reads embedded WAV metadata or sums MPEG Layer I and Layer
II frames for dialogue timing without requiring audio playback. Layer I frames
hold 384 samples and span `(12 * bitrate / rate + padding) * 4` bytes; Layer II
frames hold 1152 samples and span `144 * bitrate / rate + padding` bytes.
Kira's decoded length is up to one frame shorter than the summed frame
durations for both layers; which length the original engine used is unverified.
`Pawn.FindStairRotation` samples the current and forward floor through the
walking collision path. It selects `5400` for a rising forward floor and
`-5000` for a falling one, otherwise neutral. Delta times above `0.33` return
the current pitch; smaller values use UE1's capped interpolation, including
its faster final 1000 rotator units. Raw pitches above `0x8000` are stored back
as `(pitch & 0xffff) - 0x10000` before sampling.
HP1 `TraceTexture` performs a zero-extent world BSP trace, never an actor
trace. It returns the hit surface's base texture and writes its `Flags` out
parameter as the surface and texture polyflags combined; a miss returns `None`
and writes zero. `bTraceDecals` falls back to that base texture when no decal is
attached. The runtime tracks non-transient actor sound channels until their WAV
or MP2 duration expires; serialized looping sounds remain until `StopSound`.
HP2's `StopSound(optional sound, optional slot, optional float FadeOutTime)`
adds the fade-out time. The audio subsystem's fade is not modeled: the sound
stops immediately. Rejecting the argument aborted state code such as
`WhompWRController.ThrashingAndSmashing` after its first slam.
Authored sound volumes use UE1's compressed playback curve rather than
becoming literal linear gain; for example, `1.0` remains `1.0` while `3.2`
becomes `1.55`. An explicit zero remains silent. `ModifySound(parameter, value,
optional sound, optional slot)` returns true only for a live actor/slot channel,
optionally filters by sound (`None` is a wildcard), and changes volume, radius,
or pitch for parameter values 0, 1, or 2. Slot zero uses an allocated transient
channel and is not selectable by `ModifySound`.
`Decal.AttachDecal` traces from `Location` backward along the actor rotation,
rejects auto-panning BSP surfaces, and retains surface-relative USize-only quad
corners plus the clipped authored node identities. `MultiDecalLevel` is
upper-clamped to four while zero and negative values remain unchanged; its
grid adds only unique, non-auto-panning neighbors whose normalized plane
alignment is strictly greater than `0.7`. A zero `DecalDir` consumes a random
unit vector only for in-plane orientation and never changes the trace.
New same-texture records insert before the first match, preserving every decal
actor while grouping equal textures consecutively on each surface.
`Decal.DetachDecal` walks the actor's saved surface list backward, removes all
of that actor's surface records, and empties the list. These are runtime/model
semantics only; scene consumption, clipping, draw order, style, timestamps,
and ActorShadow refresh policy remain separate renderer-parity work.

Non-bouncing falling actors call `Landed` directly on walkable floor contacts;
`HitWall` is reserved for wall or slope contacts. Bouncing actors still receive
`HitWall` for every blocking contact, including floors and pawns.

The release `runtime_scan` advances both world and player scripts every frame
after `Possess`, matching the game loop closely enough to expose player-tick
deferrals during local corpus scans.

## Canvas overlay pass

A frontend whose HUD is UnrealScript (HP2) opts in with
`Frontend::draws_script_canvas`. Each rendered frame the shell then calls
`ScriptRuntime::render_canvas(width, height)` at the presentation size and
paints the returned tiles with egui beneath the frontend's own UI. HP1 keeps
its egui HUD and never runs the pass.

The `HudScale` setting divides that size before the pass and enlarges the
tiles by the same ratio when painting, so the script sees exactly the Canvas
it would at the lower resolution. Retail draws some of its HUD at a fixed
pixel size: `CutSceneManager.DrawText` centres the fast-forward hourglass at
the texture's own size with `DrawIcon(textureFFIcons[...], 1.0)`, and
`HPConsole.SetupLanguage` picks bitmap fonts by language, never by resolution.
The HUD item managers (`HudItemManager.GetScaleFactor` is `SizeX / 640`) and
UWindow (`GUIScale` is `RealWidth / 640`, set once when `HPConsole.RenderUWindow`
creates the root) already scale with the Canvas, so they keep their size.
The default, `1`, is retail's presentation.

The pass follows HP2 `Engine.dll`:

- `UCanvas::Update` (`0x10391170`) runs the script `Reset` event, then sets
  `ClipX`/`ClipY` to the frame size and `SizeX`/`SizeY` to their truncation.
  `UCanvas::Init` only stores the viewport.
- The viewport actor's `PostRender(Canvas)` follows. `PlayerPawn.PostRender`
  spawns `myHUD` from `HUDType` if needed and calls `myHUD.PostRender`.
- The Canvas is a host object (`<host-canvas>`) with a real `Engine.Canvas`
  instance, so its script functions (`SetPos`, `Reset`, `DrawShadowText`,
  `GetHudScaleFactor`) run normally. It is kept out of saves.
- The HP2 menu book is owned by the frontend and is not modeled, so reads of
  its properties return zero values: `bIsOpen` is false.

Natives (`world/canvas.rs`, addresses in HP2 `Engine.dll`):

- `DrawTile` (466, `0x103918b0`) draws at `Org + Cur` unless `Style` is
  `STY_None`, then always advances `CurX += XL + SpaceX` and sets
  `CurYL = max(CurYL, YL)` (no `SpaceY`). A missing texture returns first.
- `UCanvas::DrawTile` (`0x1038f810`) rejects tiles with `XL` or `YL` ≤ 0 or
  outside the frame, and crops the rest to the frame (not to `ClipX`),
  scaling the UVs.
- `DrawTileClipped` (468, `0x103921d0`) crops to `[0, Clip]` in cursor space,
  scaling UVs, and moves a negative cursor to zero.
- Flags: `STY_Translucent` → `PF_Translucent`, `STY_Modulated` →
  `PF_Modulated`; tiles add `PF_TwoSided`, `PF_NoSmooth` for `bNoSmooth`,
  and the texture's own `PF_Masked` (`STY_Masked` adds nothing). Glyphs use
  `PF_Masked | PF_NoSmooth | 0x01000000`, and `STY_None` text is
  `PF_Invisible`. Only `DrawColor`'s RGB is used; text passes alpha 0.
- `DrawText` (465, `0x10391590`; HP2 adds `numChars` and an unread
  `bCursor`) calls `WrappedPrint`, then `CurX += XL`, raises `CurYL`, and
  with `CR` (default true) `CurY += CurYL; CurX = 0; CurYL = 0`.
  `WrappedPrint` has already moved `CurY` down by every line it printed, so
  a `CR` draw moves down twice.
- `WrappedPrint` (`0x1038fe30`): glyph `c` is page `c / CharactersPerPage`,
  index `c % CharactersPerPage`; a zero-width lowercase letter retries as
  uppercase. Each glyph advances `trunc(USize + SpaceX)`; the line height is
  the largest `trunc(SpaceY) + VSize`. Lines break before the glyph that
  passes `ClipX`, at the last word boundary, or mid-word when the first word
  does not fit. Uncentred lines start at `trunc(CurX)` and their width
  includes it; `bCenter` centres on `CurX`. Text after the first `'\n'` is
  neither drawn nor measured. Glyphs sample from `max(StartV - 1, 0)`.
  Outside `INT`, `BigFont` and `LargeFont` text uses `MedFont`.
- `DrawTextClipped` (469, `0x10392630`) prints one line at the truncated
  cursor, cropping each glyph texel for texel to `[0, Clip]`, handles `&`
  hot keys, and does not move the cursor.
- `StrLen` (464) and `TextSize` (470) measure with `WrappedPrint` without
  drawing, from a cursor moved to zero, so earlier text on the line does
  not widen the result. `StrLen` wraps at `ClipX`; `TextSize` sets `ClipX` to 32767. Both
  leave `CurX`/`CurY` (and `TextSize` `ClipX`) truncated.
- `DrawActor` (467, `0x10391c00`) reads no Canvas state. It saves the
  viewport actor's `RendMap` and sets it to `REN_Wire` for `WireFrame`. It
  clears `A.bHidden`, calls `RenDev->ClearZ` for `ClearZ`, has the
  viewport's renderer draw `A` in the scene's view (`Render->DrawActor`), and
  then sets `A.bHidden` and restores `RendMap`. `A` is left hidden whatever
  it was before. The runtime handles the call in the Canvas branch of
  `dispatch_context_call`, where the calling actor's instance is reachable,
  because the actor is usually the caller. It returns the draw in the pass's
  `CanvasFrame` with the number of tiles drawn before it. The renderer side
  is in `docs/renderer.md`. HP2's only reached caller is `HProp.RenderHud`,
  `Canvas.DrawActor(self, false, true)`. `HPHud.PostRender` calls it for each
  prop in `propArray` after `RenderHudItemManager`. `HProp.HitWall` adds a
  prop there when it hits a wall while in `PickupProp` or `DropOffProp`, and
  hides it and turns off its collision first. `PickupProp` removes it once
  `managerStatus` has counted it. `Weapon.RenderOverlays` and
  `Inventory.RenderOverlays` also call `DrawActor` (with `ClearZ` false).
  `URender::DrawWorld` (HP2 `Render.dll` `0x10b27a1b..0x10b27a88`) calls the
  viewport actor's `ViewTarget`, or the actor itself without one,
  `RenderOverlays(Canvas)` after `DrawFrame`. It skips the call when
  `Pawn.bBehindView` (`+0x2ac` bit 0) is set or `ShowFlags & 8` is clear. HP2
  views through a camera `ViewTarget` whose `Actor.RenderOverlays` is empty.
  The runtime does not make that call yet.

### Loading screen

HP2's loading screen is its own script. While `Level.LevelAction` is
`LEVACT_Loading` (1), `Console.PostRender` calls `DrawLevelAction`, which
`HGame.baseConsole` overrides (export 10354). It draws the six
`LoadingBackground` textures (`FELoadingBackground1` to `6`) through
`Root.DrawStretchedTexture`, and the localized `HPMenu` `Options_0058`
("Loading Game") centered a quarter across the frame and 1/4.5 down it.
`Root.GUIScale` is the frame width over 640, so a frame wider than 4:3 cuts off
the bottom of the picture, as the shipped script does at any such size.

`UGameEngine::LoadMap` sets this up in a scope it names "LoadingScreen" (HP2
`Engine.dll` `0x103a561c`-`0x103a58f2`), when a level and viewport exist:

1. It clears the player's `bShowMenu`.
2. If the console has `bDrewWorld` and a positive `FadeOutTime` (0.5 in
   `HPConsole`), it redraws the frame while `FlashFog.W` is above zero, taking
   the elapsed seconds over `FadeOutTime` off it each time. It then draws once
   more with `FlashFog.W` at zero.
3. It empties `Level.Pauser`, since `DrawLevelAction` shows the pause message
   first, sets `LevelAction` to 1, and draws. That frame stays up while the map
   loads.

A failed load sets `LevelAction` back to 0 (`0x103a7e9f`). OpenHP2 follows the
same steps for level travel, loaded saves, and restarts:
`ScriptRuntime::begin_loading_screen`, `show_loading_picture`, and
`cancel_loading_screen` change the script state, and the shell's
`show_loading_screen` draws the frames before it loads the next level. As in
`UGameEngine::Draw`, the fade does nothing when screen flashes are off.

Without a script console there is no loading screen, so HP1 shows none yet.
The first level after the game starts shows none either: OpenHP loads it
before any console exists. The "Saving Game" message (`LEVACT_Saving`, which
`UGameEngine::SaveGame` paints unless `bShowLoadingScreen` is set) is not
shown.

## Scripted textures

`UScriptedTexture::Tick` (HP2 `Engine.dll` `0x10426780`) restores a
`ScriptedTexture`'s source image and calls `NotifyActor.RenderTexture(self)`.
Script sets `NotifyActor` at runtime: HP2's `CeremonySTextures.BeginPlay`
assigns itself to the four house-points plaques in `Entryhall_hub`, and its
`RenderTexture` draws each house's score with `TextSize` and
`DrawColoredText` in `Console.IntMedFont`, which `HPConsole.SetupLanguage`
sets to `BigInkFont`.

The texture is an ordinary object instance in the runtime, so `NotifyActor`
and `Tex == stexGryffindor` use the same object identity as the actor's
properties. Each rendered frame the shell asks the scene for its scripted
textures, runs `ScriptRuntime::render_scripted_texture` for each, and has the
scene redraw the returned glyphs over the source image
(`LoadedScene::draw_scripted_texture`). Natives 476 (`TextSize`) and 474
(`DrawColoredText`) are implemented in `world/scripted_texture.rs`; a call on
a texture of native 472, 473, or 475 is an error. Retail ticks a texture only
when it is drawn at a new time (`UTexture::Update`, `0x1042f9d0`); OpenHP1
ticks every scripted texture the scene uses once per frame whether or not it
is visible, which differs only for `RenderTexture` script with effects other
than drawing.

## Console commands and saved games

The shipped Engine metadata declares `Actor.ConsoleCommand(string)` and
`PlayerPawn.ConsoleCommand(string)` with string returns, while
`Console.ConsoleCommand(coerce string)` returns bool. Actor and PlayerPawn
return host output; Console returns whether the command was accepted. The game
installs the production host before level events and `runtime_scan` installs a
deterministic headless host. A runtime without either host leaves the named
native unimplemented rather than inventing an empty result.

`FLUSH` uses the shared writable settings overlay and never writes installed
INI files. `SaveGame N` stores `Saves/saveN.usa` below that same directory,
or below `Saves/Slot<n>` when the game was started with `--save-slot <n>`
(see `docs/hp2-compatibility.md`);
`open` and `start` with a save name restore it. `Snap N` and `Shot` are queued
for game-surface BMP capture. The shipped call sites discard the asynchronous
action result, so later readback/file errors remain game diagnostics.

An `.usa` file contains OpenHP1-owned, versioned state rather than copied map
bytes. It records a normalized map identifier and stable package-stem/export
identities, bounds decoding before restore, rejects active iterators or active
script execution before write, rebuilds runtime caches after loading the
authored map, projects restored fields through the normal scene-property path,
and resumes animation at its saved phase. Platform mixer voices are transient:
they are omitted and the new host starts empty after load.
Destroyed actors retain their saved identity for references but are excluded
from rebuilt tick, collision, and attachment caches.
