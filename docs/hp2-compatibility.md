# Harry Potter and the Chamber of Secrets compatibility survey

This note records a first survey of whether the PC release of Harry Potter and
the Chamber of Secrets (HP2) can share OpenHP1's decoders and runtime. It
covers what was measured, what differs from HP1, and what remains unverified.
It is a feasibility assessment, not a claim of HP2 support. The package loader
now accepts versions 61 through 79, and HP2's script bytecode decodes, but
HP2's natives and audio are not yet supported.

All measurements were taken by temporarily raising `MAX_SUPPORTED_VERSION` in
`openhp1-package` to 79 and running the repository's own scan examples, plus
throwaway probes, against an installation that had been unpacked locally. No
HP2 files, extracted data, or script source belong in the repository. Any
future HP2 engine work must be based on a legally obtained HP2 installation
and its own shipped binaries, under the same evidence rules as HP1 in
[`AGENTS.md`](../AGENTS.md).

## Distribution layout

The retail disc stores the game in an InstallShield 6 cabinet
(`setup/data1.hdr`, `data1.cab`, `data2.cab`, with the `ISc(` magic). The only
game package outside the cabinet is `setup/hgame.u`, which the setup script
(`setup.inx`) copies into `System`; unpacking the cabinet alone gives an
incomplete game. The installed game uses a conventional UE1 layout with
`System/`, `Maps/`, `Textures/`, `Sounds/`, and `Music/` directories. Its
`Default.ini` lists the standard `[Core.System] Paths` entries
(`../System/*.u`, `../Maps/*.unr`, `../Textures/*.utx`, `../Sounds/*.uax`,
`../Music/*.umx`, `../save/*.usa`). The cabinet names the folder `system`, so
these paths must be followed case-insensitively on Linux.

`openhp2-launcher` accepts either of two sources:

- **An installed game** is used where it is. On Windows it is also found
  through `Install Dir` below `HKEY_LOCAL_MACHINE\SOFTWARE`, in the 32-bit view.
  `setup.inx` names the key `EA Games\Harry Potter and the Chamber of Secrets`,
  and `autorun.cfg` names `EA Games\Harry Potter II`; both are tried. This has
  not been tested with a real installation. The default install folder is not
  evidenced: HP1's known folder, `Harry Potter TM`, differs from its installer's
  product name, so HP2's cannot be derived from its own.
- **The disc**, or a copy of it, is imported by `openhp1-installer` without
  running the Windows installer. See
  [`installshield-cabinet.md`](installshield-cabinet.md) for the format.

The retail installer installs one language, whose `default.ini` replaces the
shared one. The import installs every language on the disc. English, or else the
first language, replaces the shared files as in retail. Files of another
language that would replace something go into a subfolder named after its
language ID, such as `System/040c/default.ini`. This matches the numbered
language folders on HP1's disc, so the launcher's language menu can switch
between them.

Notable differences in the file inventory:

- Localized texture overlays use the same suffix convention as HP1, for example
  `.ger_utx` and `.fre_utx`.
- Dialogue lives in per-language sound packages (`AllDialog.USA_uax`,
  `.FRE_uax`, `.SPA_uax`). Other sounds are in `HPSounds.u` and map packages.
  `appFindPackageFile` (`Core.dll` `0x10155630`) tries `Name.<lang>_<ext>`
  before `Name.<ext>` in each `Paths` directory, but only when the language
  is not `int`; files suffixed for other languages are never found. Each
  dialogue package keeps its sounds in a group named after the language
  (`AllDialog.usa.PC_Hry_DiagonAlley_82`), while scripts request
  `AllDialog.<id>`: `StaticLoadObject` (`0x10162040`) asks the outermost
  package's linker for the export by name and class only
  (`ULinkerLoad::FindExportIndex`, `0x1014b9b0`), so groups never matter.
- The base `Component_5` `Default.ini` says `Language=int`, which has no
  dialogue package. Each language component (`Component_7` for `usa`,
  `Component_9` for `spa`, `Component_11` for `fre`) ships its own
  `default.ini` with that language plus the `HpDialog`, `HpMenu`,
  `BumpDialog`, `HPCredits`, and (for `spa`/`fre`) `Startup` text files. An
  installation without one of them shows subtitles but plays no dialogue.
  `Localize` (`0x10154b20`) falls back to `Package.int` for any key the
  selected language's file lacks, which is how the language-neutral
  `CUTSCENES/*.int` files load under `usa`.
- Music is shipped as loose Ogg Vorbis files, not `.umx` packages. The audio
  device is `ALAudio.ALAudioSubsystem`, backed by OpenAL and the Vorbis DLLs.
- Cutscenes are scripted in 214 per-cutscene `.int` text files under
  `System/CUTSCENES`. Each file is a `[Thread_N]` section of numbered
  `line_N` commands, such as camera moves, spline following, triggers, and
  sleeps. The cabinet installs them, with `System/Thumbnails`, from
  `Component_5`; an installation copied without those subdirectories still
  loads every map, but no cutscene can run.
- A cut-script line without `*` waits: `CutScript.ParseCommand` gives it a
  `GenerateUniqueCue` cue and `AddPendingCue`s it, and `Running.Tick` stops
  advancing while any cue is pending. A trailing `*` (or `*Name`, which names
  the cue for other threads' `WaitFor`) issues the command and continues.
  `AddPendingCue` ignores a cue that already arrived, so every unique cue
  number must differ.

## Package container

- 108 of the 128 packages are version 79 with licensee 0. The rest are older
  textures and one map (`Entry.unr`, version 76) that look carried over from
  HP1-era content.
- The summary, name, import, and export tables parse with the existing
  version-≥68 layout. With the limit raised to 79, `package_scan` reads every
  package without error.
- The script package `HGame.u` keeps its embedded `TextBuffer` script text,
  as HP1's packages do.

## Meshes and maps

- `mesh_scan` decodes and samples all 391 meshes and 368 skeletal animations
  without error.
- `LoadedScene::load` succeeds for all 42 map files. This covers the world model,
  BSP, surfaces, actors with class metadata and defaults, and actor meshes.
  `Adv12Chamber.unr`, the basilisk level, needs the `i32::MIN` compact index
  described in
  [`unreal-package-format.md`](unreal-package-format.md#compact-indices).

### Lumos surfaces

Secret walls that Lumos opens, and stones that Lumos makes appear, are world
BSP surfaces flagged `PF_Modulated | 0x800000`. A permanent invisible mover,
such as `Grounds_Night` `Mover13` (`Tag=Lumos01`) or `Adv1Willow` `Mover1`
(`Tag=LumosDoor01`), blocks the opening until a `LumosTrigger` event moves it.
`Render.dll` drives the visuals natively from the viewport player's
`bLumosOn` at offset `0x950` and `fLumosRadius` at `0x954`. `LumosLight.TurnOn`
sets the former, and the latter is a class default:

- Reveal (`0x10b2251c`-`0x10b2268b`): while `bLumosOn` is set, every node
  whose zones both equal the view zone, and that has a vertex nearer the
  player's `Location` than `fLumosRadius`, ORs `0x40000` into its surface's
  flags. Nothing clears that bit, so the reveal is permanent for the level.
  Some maps save it already set.
- Draw (`0x10b25dbd`-`0x10b260c7`, the non-span device path): an unrevealed
  surface draws with alpha 0 and depth writes (solid), or with alpha 255
  (invisible) when it also has `0x200000`. A revealed node takes `d`, the
  distance from the player to its nearest point, and computes
  `x = min(d / (0.8 * fLumosRadius), 1)`. A plain surface then uses
  `min(trunc(255 - 255x), 200)` and writes depth only at 0. A `0x200000`
  surface uses `max(trunc(255x), 100)`. The fade does not check `bLumosOn`.

The reveal and the opening use different tests, so a wall can look open and
still block. The reveal needs one vertex of the wall within `fLumosRadius` (512)
while Lumos is on, and it outlasts the spell. `LumosTrigger` needs its own
center within `fDistanceCheck` (512) while Lumos is on, and
`LumosLight` turns off after `fLumosTimeToTurnOff` (30 seconds). In
Adv11bSecrets, Lumos can run out on the climb to `Mover30` and `Mover31` after
the walls are revealed but before `LumosTrigger0` and `LumosTrigger1` fire.
Casting Lumos again at the gargoyle and returning in time opens them.

`ScriptRuntime::player_lumos` reads those fields, and
`LoadedScene::update_lumos_surfaces` reproduces the reveal and per-node alpha
each frame, using the camera's zone as the view zone. HP2 maps with Lumos
surfaces include `Grounds_Night`, `Grounds_hub`, `Adv1Willow`, `Ch6WizardCard`,
and `Adv3DungeonQuest`. The same `Render.dll` path also handles surfaces with
only `PF_Modulated`; for them it changes only depth writes, which OpenHP1
does not model.

### Lumos light

`LumosLight` extends `Actor`, so it is neither `bStatic` nor `bNoDelete` and
is `bMovable`. `baseWand.PostBeginPlay` spawns one per wand. While it is on,
`baseWand.Tick` moves it to the wand tip every tick.
`TurnDynamicLightOn` sets the following, which gives a 400-unit radius:

- `LightType` 1;
- `LightEffect` 13 (`LE_NonIncidence`);
- `LightBrightness` 144;
- `LightHue` 32;
- `LightSaturation` 72;
- `LightRadius` 15;
- `LightRadiusInner` 5.

`TurnDynamicLightOff` zeroes them again. Nothing in it is specific to Lumos:
`URender::SetupDynamics` picks it up as an ordinary dynamic light each frame
while those properties are nonzero, and OpenHP1's per-frame dynamic light
set does the same (see `docs/renderer.md`).

### Root motion

HP2's `AActor::PlayAnim` (`0x10416830`) compares `RootBone` with `Move`.
When they match, it clears the bone name and sets bit `0x20` of the actor's
flags at `+0x28`; any other root bone clears the bit. During the actor tick
(`0x103c1d39`-`0x103c1f39`), an actor with that bit, `Role == ROLE_Authority`,
and a mesh calls the mesh's `GetRootMovement` (`USkeletalMesh` `0x1042d830`).
That call returns the root translation accumulated by `ApplyAnim`,
transformed to world space, and then clears it. The tick moves the actor with
one `MoveActor`. If that move is blocked, it slides once along the hit normal
and passes any unmoved remainder to `AdjustRootMovement` (`0x1042d9e0`). That
remainder goes into a local accumulator at cache `+0x8c`. `ApplyAnim`
(`0x1042bc28`-`0x1042be53`) replays it on later frames of the same sequence,
limiting each axis to the distance between the root track's first and last
keys times the change in `AnimFrame`, and starting a new sequence clears it.
OpenHP1 still applies root motion through HP1's `moveSmooth` path and drops
the remainder.

The climb animations in `harry.Mounting` use this root motion.
`harry.MountFinish` halves Harry's collision radius and height while he
climbs, so his cylinder overlaps the ledge face by half a radius in retail too.

### Permanent turn controller during climbs

After the `15020DiaryStolen` cutscene in `Entryhall_hub`, Harry turns away from
the ledge while climbing to the secret mirror passage and falls back down. The
cause is a leftover `TurnToController`:

- `Harry TurnTo BaseCam FollowPermanent` spawns it through
  `Pawn.MakeTurnToPermanentController`. Its `Tick` points the owner's
  `DesiredRotation.Yaw` at `TurnTo_TargetActor` every frame. The cutscene's
  last `Harry TurnTo Ron` leaves Ron as the target.
- Only the `StopTurnToFollowing` cut command destroys it, and this cutscene
  never issues that. `Release` calls `DestroyControllers`, which clears the
  spline and fly-to controllers only.
- `PlayerWalking` overwrites `DesiredRotation` each tick, which hides the
  controller. `Mounting` sets it once and `MountFinish` never does, so Harry
  turns toward Ron and the climb's root motion turns with him.

Without the controller the same climb succeeds, both from the ground and when
Harry catches the ledge in mid-jump. Retail footage of this climb from before
the diary cutscene shows him facing the wall throughout, which matches OpenHP1
without the controller. No difference from retail has been found: `ULevel::Tick`
(`0x103c4480`) and `AActor::Tick` (`0x103c0e10`) tick the controller, and
`APawn::performPhysics` (`0x103f2b80`) always runs `physicsRotation` for a
`PlayerPawn` in `PHYS_Projectile`. The root-motion remainder above is not
involved, because Harry never touches the wall in the failing climb. The
shipped code therefore appears to have the same fault, but retail has not been
observed making this climb after the cutscene in the same map visit.

OpenHP1 removes the controller once the cutscene has released Harry. This is a
deliberate workaround, recorded as HP2-001 in
[`workarounds.md`](workarounds.md#hp2-001-leftover-turn-controller-is-removed).

## Script bytecode

HP2's `Core.dll` numbers part of the script token table differently from
HP1's. Each Core registers its `exec*` handlers by storing them into
`GNatives` slots, and reading those stores from both DLLs gives:

| Token                               | HP1 (61–76) | HP2 (79)    |
|-------------------------------------|------------:|------------:|
| `DebugInfo`                         |           — |        0x38 |
| `GlobalFunction`                    |        0x38 |        0x39 |
| `RotatorToVector` … `FloatToBool`   | 0x39–0x45   | 0x3A–0x46   |
| `ObjectToBool` … `StringToName`     | 0x47–0x5A   | 0x47–0x5A   |

The scan found no HP1 handler in slot 0x46. In both DLLs `ObjectToBool` is at
0x47, and in HP2 `FloatToBool` is at 0x46, so HP2's inserted `DebugInfo` token
moves the 14 tokens from 0x38 through 0x45 up by one without moving anything
after them. Every other token slot and every native from
0x60 up are the same in both DLLs. The registration pattern the scan matched
does not cover every slot (for example 0x30 and 0x31 were not found in
either DLL), so the exact-size decode of every shipped script is what shows
that nothing else changed.

HP2's `execDebugInfo` reads a 32-bit format version and accepts only 100,
then reads a line, a text position, and a NUL-terminated byte string. With no
script debugger attached it has no other effect. None of HP2's shipped script
exports contains the token.

`openhp1_script::token_code` applies this mapping from package version 79 on,
and both the decoder and the runtime VM use it. With it, `ScriptExport::decode`
decodes every `Struct`, `Function`, `State`, and `Class` export in HP2's
`System/*.u` packages (8,452, including 1,725 in `Engine.u` and 4,948 in
`HGame.u`), each to exactly its serialized execution size. HP2's maps contain
no script exports. Neither game's scripts use HP2's token 0x46, so that end of
the shift rests on the `Core.dll` table and a synthetic test. Decoding does
not show that HP2 scripts execute correctly. All 6,770 HP1 script exports still decode. Versions 77 and 78
were not observed, so the mapping's lower bound is only known to lie between
77 and 79.

## Native surface

Natives were compared in two ways. The first compared the mangled `exec*`
exports of `Core.dll` and `Engine.dll` by symbol name. The second compared the
declared native indices of `Function` exports in the shipped `.u` packages.

- All 259 HP1 native indices exist in HP2 with the same index and name.
- HP2 adds indexed natives 328 `BoneRot`, 329 `IsSoftwareRendering`, and
  330 `GetCurrentKeyState`. Shipped bytecode calls each of them; see
  [HP2 indexed natives](#hp2-indexed-natives).
- `Engine.dll` also adds `PlayMusic`, `StopMusic`, and `StopAllMusic` on
  `AActor`. They are implemented; see [`audio.md`](audio.md#hp2-music). `Core.dll` adds `execDebugInfo` on `UObject`, the script token described under
  [Script bytecode](#script-bytecode).
- No HP1 native is missing from HP2.

### HP2 indexed natives

| Native | Callers in shipped bytecode | `Engine.dll` behavior | OpenHP1 |
| --- | --- | --- | --- |
| 329 `IsSoftwareRendering()` | `Actor.PreBeginPlay`, `CreatureGenerator.GenerateCreature`, `FESoundVideoPage` (3) | true when GConfig's `[Engine.Engine] GameRenderDevice` equals `SoftDrv.SoftwareRenderDevice`, ignoring case | implemented |
| 330 `GetCurrentKeyState(Key)` | `harry.PlayerInput` (3), for `IK_LeftMouse`, `IK_RightMouse`, and `IK_MiddleMouse` | clamps `Key` to 0..254 and returns the first viewport's `UInput` key-down entry, or false without a viewport | implemented |
| 328 `BoneRot(Bone)` | `Basilisk.Tick` | for a skeletal mesh, finds the bone with `BoneIndex`, asks the mesh (virtual slot `0x9c`, `USkeletalMesh::GetBoneCoords`) for that bone's coordinates on this actor, and returns their `OrthoRotation`; otherwise it writes no result | implemented; see [`runtime.md`](runtime.md) |

The shell reports held mouse buttons to the runtime by their `EInputKey`
values from HP2's `Engine.u`. Keyboard keys are not reported yet: no shipped
script queries one, and how the original viewport fills the table for them
has not been traced.

Matching names and indices do not prove matching behavior. HP2's DLLs differ
in size from HP1's (for example, `Engine.dll` is 2,142,208 bytes against
2,121,728), so HP1 native findings must be checked against HP2's binaries
before they are relied on.

## Script classes

`Core.u` declares the same classes in both games. HP2's `Engine.u` adds
18 classes and removes none: `Ambient_light`, `BlockAllButProjectile`,
`Darklight`, `ElevatorTrigger`, `FogLight`, `I3DL2Listener`, `MessageTrigger`,
`MusicTrigger`, `Sound_FX`, `SpecialLit`, `SplineManager`, `TimedCue`,
`Torch_light`, `TurnToController`, `cEyeBlinkAnimChannel`,
`cFacialAnimChannel`, `cHeadLookAnimChannel`, and `candleflame`.

The cutscene interpreter is UnrealScript in `HGame.u` (`CutScene`,
`CutScript`, `CutSceneManager`, `CutScriptDisk`, and related classes). It does
not appear to be native code, so it runs on the existing VM.
`CutScene.CreateThreads` and `CutScriptDisk.load` read each script line with
`Localize("thread_N", "line_N", "Cutscenes\\" $ FileName)`, so the package
argument names a file in a subdirectory of `System`. `PackageStore::localize`
follows each backslash- or slash-separated directory case-insensitively.

`PrivetDr.unr`, the first story map (entry 0 of `FEMainPage.LevelList`), is a
cutscene stage rather than a free-roaming level: it holds Harry's bedroom,
Privet Drive at night, the flying-car set, and the Flourish and Blotts street.
Its `CutScene3` has `bLevelLoadStarts` and plays `00001PrivetIntro`, which in
turn triggers `PrivetIntroPart2`. With the scripts present, the headless probe
shows `BaseCam` leaving its start position and moving between those sets.
Without them, the view stays at the camera's start position on the street set,
whose unfinished brick shell is never seen in the original. Whether the
sequence's timing matches the original has not been checked: its `say` lines
wait on dialogue playback.

The map holds three cutscenes selected by HP2's GameState system.
`PrivetIntroPart2` ends with `Harry ChangeGameState gstate010` and a
`TriggerChangeLevel` that reloads `PrivetDr.unr`. `CutScene4` has
`Group=GState010`, so only on that reload does it pass the map loader's
`ScreenActorsByGameState` and play `PrivetIntroPart3`, which ends in
Diagon Alley under `GSTATE000`. Without the screening both parts start
together at load: Part 3 captures Harry and Ron, and Part 2 stalls on its
uncaptured Ron. Part 2's camera also flies a `FollowSpline` path, which needs
`SplineManager` to inherit `AInterpolationManager`'s native physics; see
[`runtime.md`](runtime.md).

## Dueling

Read from the compiled `HGame.u` bytecode; the package has no embedded source.

- **Facing:** `Duellist` defaults `bRotateToDesired` to false and restores that
  in `PostBeginPlay`, so an opponent keeps its placed yaw while `MoveTo` walks
  it sideways and backwards. `baseWand.ProjectileFire2` fires along
  `Pawn(Owner).Rotation` for anyone but Harry, so an opponent that turned would
  cast at the walls. See the pawn rotation rules in [`runtime.md`](runtime.md).
- **Aim:** `statePatrol` lines up with Harry in Y (within his collision radius)
  and then casts. Duel spells have `SeekSpeed` 0 and fly straight, so stepping
  aside avoids them.
- **Reflection:** both sides reflect while `bReboundingSpells` is set, which
  lasts for the `cast_Expelliarmus` animation: a 0.3 second tween plus 0.8
  seconds for Harry and 1.53 seconds for an opponent. `baseSpell.Reflect` aims
  at the previous owner's location at that moment. Each reflection adds a
  quarter of the gap to speed 1000 and a tenth of the gap to charge 5, so a
  rally speeds up until someone misses or steps aside.
- **Opponent skill:** `Intellect` (0 to 1, set per map) shortens the charge an
  opponent needs before it reflects and widens the distance at which it does.
  `StartChargingDefence` runs as soon as a spell of Harry's is on course.
- **Difficulty:** `baseWand.CastSpell` multiplies the speed of spells cast at
  Harry by 1.8 or 2.5 on the two higher difficulties.

`runtime_probe` runs of `Duel01`, `Duel05`, and `Duel10` confirm the facing and
aim, and `Duel05` one opponent reflection. No full duel was played.

## Not yet verified

- Texture decoding was not scanned directly. Several maps have fewer textured
  than total surfaces, which may simply be untextured surfaces.
- HP2 `Sound` exports decode; see
  [`audio.md`](audio.md#hp2-sound-exports). All 141 shipped Ogg files decode
  through Kira, and every song named by the shipped cutscenes and map
  `MusicTrigger`s resolves except one the game does not ship; see
  [`audio.md`](audio.md#hp2-music). Music has not been heard in a running
  game.
- HP2 maps run without a window through
  `cargo run -p openhp1-scene --example runtime_probe -- hp2 <map.unr> [seconds]`,
  which repeats the game shell's runtime setup, player possession, and
  per-frame updates with no player input. It lists each distinct error and the
  scene's capability diagnostics. With 10 seconds per map, no map reports a
  runtime error. In `Adv12Chamber.unr` the basilisk also tracks Harry and
  spits for 25 seconds after its encounter trigger fires. The fight has not
  been played through. The diagnostics that remain across all maps, most
  common first:
  - `Ch3Diffindo` holds 16 jelly beans whose stored properties are corrupt
    (`DrawType=5`, `Style=36`, `DrawScale=0`, mostly `bSinglePlayer=False`
    or a near-zero `OddsOfAppearing`); the bean classes themselves inherit
    `HPawn`'s `DrawType=2`. `Actor.PreBeginPlay` destroys them through
    `GameInfo.IsRelevant`, in retail and in OpenHP1. Retail draws neither
    `DT_VerticalSprite` nor `DT_Terraform`: the actor setup helper accepts
    only draw types 1, 2, 7 and 8 (HP2 `Render.dll` `0x10b31320`, rejecting
    at `0x10b317b0`), and `DrawActorSprite` has no branch for them
    (`0x10b33380`). The scene draws neither and no longer reports them.
    Retail draws `DT_SpriteAnimOnce` (7) as a sprite whose `AnimNext` frame
    follows the spent share of its class's default `LifeSpan`; OpenHP1 does
    not, because neither game uses it. The setup helpers of both games (HP1 `0x10b30c70`) reject
    `DT_RopeSprite` (4), which OpenHP1 therefore no longer draws. No shipped
    class default or placed map actor in either game uses 4 or 7, and
    compiled bytecode in both games only ever assigns `DrawType` 0, 1 or 2.
  - `BeanRewardRoom` jellybeans fly toward a HUD location computed from
    `StatusManager.nCanvasSizeX`/`Y`, which only the HP2 HUD's
    `RenderHudItemManager(Canvas)` sets. `runtime_scan` runs no overlay
    pass, so there the sizes stay zero and the flight target is not finite;
    the game shell now runs the pass each frame.
  - Shipped `Grounds_hub` and `Entryhall_hub` list a few `PatrolPoint`s and
    one `CutCameraPos` twice near the end of `Level.Actors`. The loader keeps
    the first slot, logs "level contains a duplicate actor reference", and
    the runtime registers the actor once. Whether retail sends such an actor
    its load-time events twice has not been traced in `Engine.dll`.
  - Actors of brush classes without a `Brush` are not reported, because
    retail's `AActor::IsMovingBrush` rejects a null `Brush`. Empty CSG
    brushes, such as `Grounds_hub` `Brush95` and `Brush299`, have nothing to
    draw and are no longer reported.
- Harry's wand and `WeaponRot` follow the native weapon frame.
  `baseWand.GetWandEndPoint` puts the wand tip, which places the lumos light
  and the spell origin, at `WeaponLoc - (vect(0,0,20) >> WeaponRot)`: native
  216 is vector subtraction, so `WeaponRot`'s Z axis points from the tip back
  toward the hand.
  - HP1 and HP2 build the weapon frame with the same instructions in
    `USkeletalMesh::GetFrame` (HP1 `Engine.dll` `0x1041e610`, HP2
    `0x1042d040`). The frame is the weapon adjustment composed onto the
    weapon bone, rebuilt as `X' = X̂`, `N = normalize(X' × Z)`, `Y' = -N`,
    `Z' = X' × N`, then cached on the mesh.
  - `Render.dll` copies the cached frame for skeletal meshes with a weapon
    bone (HP1 `0x10b1109f`, HP2 `0x10b10965`). It derives `WeaponLoc` and
    `WeaponRot` with `FCoords::OrthoRotation` (HP1 `0x10b32f3a`, HP2
    `0x10b335bc`). `OrthoRotation` (HP2 `Core.dll` `0x101504f0`) measures
    roll as `atan2(Z · S.Y, Y · S.Y)`, where
    `S = UnitCoords / (pitch, yaw, 0)`. It then draws `ThirdPersonMesh` with
    the cached frame, the weapon's `Rotation` zeroed, and its `Location`
    added to the origin.
  - OpenHP1 rebuilds the frame after the ActorX Y mirror. The mirror flips
    `X' × Z`, so the drawn frame is the native one with Y negated, and
    `WeaponRot` is measured from (X, -Y, Z). With that, the tip lands within
    a unit of the rendered wand's far end at idle and while casting.
- HP2's HUD is its own UnrealScript. The HP2 frontend opts into the shell's
  Canvas overlay pass (see the Canvas section of `docs/runtime.md`), which
  calls `PlayerPawn.PostRender(Canvas)` each frame; that spawns `myHUD` and
  runs `HPHud.PostRender`, which draws the cutscene borders and subtitles,
  `StatusManager`'s counters, the spell selector, and the other item
  managers. Known gaps:
  - `HPConsole` runs as a script object (see the console notes in
    `docs/runtime.md`): its `Tick` and `PostRender` build the UWindow root
    and the `FEBook` menus, and the console survives travel. Keys, typed
    characters, and the mouse reach `HPConsole.KeyEvent` first, so Esc opens
    the in-game book and the mouse drives it. `LaunchUWindow`'s `SetPause`
    pauses the level behind an open menu (see `docs/runtime.md`). The
    shipped `FEMainPage` creates no New Game or Load Game buttons: with
    `bE3DemoMode` off it lists levels from its `LevelList` defaults, and
    `ChangePageNamed("load")` names no page. `FEBook.SaveSelectedSlot` and
    `LoadSelectedSlot` are empty. Saving is automatic, to slot 0, and
    `harry.stateDead` reloads it with `LoadGame 0`. Retail keeps one game
    per save-slot folder instead of numbering saves:
    - The retail launcher's slots are 1 through 6. Its main-menu code loops
      `for (i = 1; i < 7; i++)` and builds `SavePath * "Slot" + "%d"`, then
      looks for `Save0.usa` and the `Save0.bmp` thumbnail in each folder.
      `SavePath` is `../Save` in the shipped `Default.ini`, so the folders
      are `Save\Slot1` to `Save\Slot6`. This was read from an unprotected
      `Game.exe`; the retail one's code is SafeDisc-encrypted.
    - The launcher starts the game with `-SAVESLOT=<n>`, plus
      ` -LOADGAME=0` for a saved game. A new game starts with `PrivetDr.unr`.
      `Default.ini` `[FrontEnd]` holds `UseSaveSlot=0`.
    - `Core.dll` `appSetSaveSlotDir(int)` (`0x101566e0`) stores
      `GSys->SavePath * ("Slot" + n)` at `GSys + 0x40`, and
      `appSaveSlotDir` (`0x101566c0`) returns it, or an empty string when
      no slot is set.
    - `Engine.dll` formats `%s\Save%i.usa` with that folder as `%s`, for
      example in `UGameEngine::SaveGame` (`0x103ab717`-`0x103ab729`).
      `SaveGame 0` and `LoadGame 0` therefore name `Save0.usa` inside the
      chosen slot's folder.

    OpenHP2 does the same. `openhp2-launcher` offers slots 1 through 6 and
    starts the game with `--save-slot <n>` and `--new-game 0` or `--save 0`.
    `--save-slot` makes `Saves/Slot<n>` the run's save folder, so the
    script's `SaveGame 0` and `LoadGame 0` use `Saves/Slot<n>/save0.usa`.
    Entering a level does not save by itself: only save points, arrival at a
    `SmartStart` with `bDoLevelSave`, and a cutscene's `SaveGame` do. The shell
    once applied HP1's entry save here too, so the end credits overwrote the
    slot. That save cannot be left: `Credits.unr` runs
    `FEBook.RunTheCredits`, which sets `bInEndGame`, and then Escape and
    `CloseBook` only switch between the credits and the in-game page. The flag
    lives in the console, so it survives travel and ends with the session. As
    in retail, quitting is the only way out, and the last real save loads.
    The folder also holds a `<map>_pa.cache` file for each map the player has
    left; see "Persistent actors" in [`runtime.md`](runtime.md).
    The retail `Save0.bmp` thumbnail and the `Save%i%i.usa` files that
    `UGameEngine::SaveGame` also formats are not written.

    What shows the main menu when the original first boots `Startup.unr` is
    not established.
- Changing level or loading a save shows HP2's own loading screen, drawn by
  its console script; see "Loading screen" in [`runtime.md`](runtime.md).
- Enter skips cutscenes through HP2's own script (see the console notes in
  `docs/runtime.md`). Each `CutScene` is skipped separately, so the Willow
  intro, whose last command starts a second cutscene, needs Enter again or
  held. `HandleFastForward` sends `MUTESOUNDS` and `UNMUTESOUNDS`, which no
  host command implements yet, so sound keeps playing during a skip.
  - In the `CreateNativeFont` languages (Chinese, Japanese, Korean, Thai,
    Greek, Russian, Czech, Polish), those fonts name Windows TrueType fonts
    and have no glyph pages, so HUD text cannot draw there yet.
  - `STY_Modulated` tiles are not drawn (egui cannot multiply into the
    framebuffer), wireframe `DrawActor` calls are not drawn, and
    `DrawClippedActor` and `DrawPortal` report an error. No HP2 script
    calls `UWindowWindow.DrawClippedActor`, and none calls `DrawPortal`.
  - Not yet checked in a game build. Jellybean pickups were not confirmed
    headless: the probe could not walk Harry onto a Willow bean.
- The executable shell is shared (`openhp1-shell`), and HP1's menus and HUD
  are a separate frontend. `openhp1-runtime` still contains HP1-specific code
  that HP2 will need its own versions of: HUD state readers in
  `world/actor/player.rs` (for example `Fluffy`, `Peeves`, and
  `baseQHudGame`), and the `FEBook`, `FEQuidMatchPage`, and `HPConsole` menu
  bridges in `world/execution`.
- `openhp1-shell` still has some HP1 specifics:
  - Optional instant wizard-card pickup checks HP1's `PickingUpWizardCard`
    player state.
  - The audio fallback is `Galaxy.GalaxyAudioSubsystem` when `Default.ini`
    names no `AudioDevice`. HP2's `Default.ini` names `ALAudio`, and the
    shell applies ALAudio's volume and music policy for it; see
    [`audio.md`](audio.md#audio-subsystems).
  - The console's `MusicVolume` and `SoundVolume` actions and the frontend's
    volume sliders carry Galaxy's byte volumes. ALAudio's volumes are floats
    from 0 to 1.
  - The gameplay options (`AutoLearnSpells`, `InstantPickupWizardCards`, and
    others) come from HP1. They are also written to `OpenHP2.ini`.
- The viewer, window editor, and scan examples use HP1 settings. Pointed at
  HP2 data, they read and write HP1's settings folder.

## Assessment

HP2 fits OpenHP1's architecture as a second supported game, not a separate
project. The shared package, mesh, map, scene, and most of the script layers
accept HP2 content with only the version limit raised. Three prerequisites
are done: the loader accepts package versions up to 79, version-79 script
bytecode decodes, and executables pass their
game identity and settings folder explicitly (`GameProfile` and
`GameSettings` in `openhp1-package`). The executable shell is also shared
(`openhp1-shell`), with HP1's menus and HUD as a separate frontend. The
remaining gaps are:

1. An HP2 frontend, and HP2 counterparts for the HP1-specific runtime code
   listed above.
2. Per-game engine evidence, because HP1's native findings cannot be assumed
   to carry over to HP2's binaries.
