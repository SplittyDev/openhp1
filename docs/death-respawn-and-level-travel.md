# Death, respawn, and level travel in the original game

This note records the original-game paths relevant to void deaths, normal
fainting, save-point reloads, and end-of-level travel. The evidence order is:
active compiled exports from the shipped packages, their embedded
UnrealScript text, and then the locally installed SurrealEngine reference.
Embedded source is called out separately because comments and even whole
statements can differ from the compiled bytecode.

## Reproducing the package evidence

The export identities below can be checked without extracting or modifying
the original files:

```sh
env RUSTC_WRAPPER= cargo run --release -q -p openhp1-package \
  --example package_inspect -- res/System/HPBase.u
env RUSTC_WRAPPER= cargo run --release -q -p openhp1-script \
  --example script_inspect -- res/System/HPBase.u 2907
strings -a -n 1 res/System/HPBase.u
```

Use the corresponding package and export number for the other compiled
functions cited below. `strings` exposes the embedded `TextBuffer`; it is not
proof that a statement compiled, so every consequential path below is also
checked against its function or state export.

## Falling out of the world

`Engine.u` distinguishes an ordinary actor from a pawn:

- `Actor.FellOutOfWorld`, active function export 2258, calls
  `SetPhysics(PHYS_None)` and destroys the actor. The embedded source is in
  `Actor.ScriptText`, export 5401.
- `Pawn.FellOutOfWorld`, active function export 4525, has a role guard, sets
  `Health = -1`, calls `SetPhysics(PHYS_None)`, clears `Weapon`, and dispatches
  `Died(None, 'Fell', Location)`. The embedded source is in
  `Pawn.ScriptText`, export 4863. The compiled export contains the assignments,
  native physics call, and virtual `Died` call; this is active behavior rather
  than a source comment.
- `ZoneInfo.ScriptText` declares `bKillZone` with a comment that it kills
  entering actors instantly, but nothing implements it. No shipped script in
  either game reads the property, and neither `Engine.dll` tests its bit in the
  zone flags word (HP1 zone `+0x2cc`, HP2 `+0x31c`; the natives test only the
  water, fog, and pain bits). Every shipped kill zone is also a pain zone, with
  a `DamagePerSec` between 200 and 2000: 14 in HP1, for example `Lev_Tut3.unr`
  export 1029, and about 20 in HP2, for example in `Ch6WizardCard.unr`. Retail
  pits therefore kill through the pain-damage path described below, and
  OpenHP1 does not read `bKillZone`.

The native physics modes detect an actor outside the world by
`Region.ZoneNumber == 0`, and each reacts in its own way. HP1 and HP2 agree:

| Mode | HP2 `Engine.dll` | Outside the world |
| --- | --- | --- |
| `APawn::physWalking` | `0x103f4158` | sends `FellOutOfWorld` |
| `AActor::physFalling` | `0x103fb5b9` | sends `FellOutOfWorld` |
| `APawn::physFlying` | `0x103fdc10` | if `bCollideWorld`, destroys the actor unless `bIsPlayer`; the tick ends either way |
| `AActor::physProjectile` | `0x103ff1fa` | destroys the actor |

HP2 `physSwimming` and `physRolling` have no such entry test. OpenHP1 follows
this table through `ScriptRuntime::outside_world`. The `bCollideWorld` test is
why Peeves survives in `Lev_Tut1.unr`: `tut1peeves0` flies in zone zero, and
`tut1Peeves` defaults to `bCollideWorld=False`.

Zone zero still inherits the active `LevelInfo` for gravity and ambient
settings, through `world::zone_actor_at`.

A few map actors are outside the world from the start or fall there at once:
duplicates such as `H2Crabbe1` in `Lev2_HogFront_2.unr`, `Aragog1` in
`Adv9Aragog.unr` (the boss is `Aragog0`), and `rolllog5` in `Lev2_Fire2.unr`,
which has no floor below it. They take the ordinary `Died` path. The zone
lookup was checked against the `Region` the editor saved with each map actor;
apart from maps saved with every zone number zero, the two agree for all but a
small number of actors.

`Engine.dll` has no reference to `baseHarry` or `KillHarry`, and `HPBase.u` and
`HarryPotter.u` override neither `FellOutOfWorld` nor `PlayerPawn`'s `Dying`
state. If Harry himself leaves the world he therefore enters `Dying`, hidden
and without an automatic reload. In retail, Fire then runs `ShowLoadMenu`,
which opens the console menu through `ShowMenu`. OpenHP1's shell does not react
to `ShowMenu`; Escape opens its pause menu from this state instead.

The PC manual says depleted stamina and a fall from a great height faint Harry
and restart from the last save point. That is the authored pit: pain damage
reaches `KillHarry`, whose `baseHarry.stateDead` plays `faint`, waits, and calls
`LoadSelectedSlot`.

The engine death path also calls static functions through class objects such
as `LocalMessage`. UE1 class exports have no object class reference; their
export class is `None`. Context dispatch must therefore use the class defaults
for such a receiver rather than trying to instantiate it as an ordinary
object. Otherwise `Pawn.Died` stops before its death state completes.

Harry also has a separate pain-damage path. `HarryPotter.u` active
`Harry.TakeDamage` export 298 tests damage types `ZonePain` and `pit`, enters
`hit_InstantPitDeath`, hides Harry, and then makes its compiled final call to
`baseHarry.TakeDamage`. Active state export 1043 performs the hide/drop logic.
That path should not be substituted for `FellOutOfWorld`; it is authored pain
damage rather than the engine's outside-world event.

`Engine.u` active `Pawn.PainTimer` export 1993 selects the pawn's foot, body,
and head pain zones, calculates immersion depth, defaults the damage type to
`ZonePain`, calls `TakeDamage`, and resets `PainTime` to one second. The shared
movement path updates those three point regions, dispatching the compiled
`FootZoneChange` and `HeadZoneChange` callbacks before storing their new
regions. Shipped `Pawn.FootZoneChange` starts pain at `0.01` seconds;
`Engine.dll` then subtracts `DeltaSeconds`, zeros the timer below approximately
`0.001`, and dispatches `PainTimer`. The direct binary and bytecode trace is in
[`pain-zone-engine-dll-evidence.md`](pain-zone-engine-dll-evidence.md). This
keeps the authored `Lev3_Lumos.unr` `DamagePerSec=200` pain region on the
general engine path rather than treating its coordinates as a special lethal
volume.

## Enemy damage, fainting, and save-point reload

The shipped normal-damage path is explicit:

1. `HPBase.u` `baseHarry.TakeDamage`, active export 2922, reduces
   `lifePotions`. Its compiled branch calls `KillHarry(True)` when the result is
   at or below zero.
2. `baseHarry.KillHarry`, active export 2909, stores the argument in
   `bAllowHarryToDie` and executes `GotoState('stateDead')`.
3. `stateDead.BeginState`, active export 2895, zeros horizontal movement and
   calls `PlayAnim('faint', rate)`.
4. The latent body of active `stateDead` export 2907 finishes the animation,
   moves to the current location, sleeps for 0.5 seconds (2 seconds for slow
   death), tests `bAllowHarryToDie`, and calls virtual function
   `LoadSelectedSlot` through `baseConsole(player.console)`. It then loops.
   Name index 388 in this package is `LoadSelectedSlot`.

The embedded source is `baseHarry.ScriptText`, export 3547, and agrees with
that compiled path. It also contains lines for `SaveGameExists`, direct
`ConsoleCommand("open save9.usa")`, and `Level.Game.RestartGame`, but those
lines do **not** appear in active state export 2907. They are inactive
commented-out alternatives and must not be implemented as the original path.

The selected-slot call continues through shipped menu code:

- `HPMenu.u` active `HPConsole.LoadSelectedSlot` export 1378 calls
  `MenuBook.LoadSelectedSlot` and `StopFastforward`.
- Active `FEBook.LoadSelectedSlot` export 1152 forwards to its selected slot
  page.
- Active `FESlotPage.LoadSelectedSlot` export 1808 builds `open save99.usa`
  for the fallback or `open saveN.usa` for the selected slot and sends it
  through `ConsoleCommand`. Its embedded source is `FESlotPage.ScriptText`,
  export 1901.

OpenHP1 already has the final host operation: `ConsoleCommands` recognizes
`open saveN.usa`, emits `ConsoleCommandAction::OpenSave`, and the game host
reloads the saved snapshot. The missing bridge is earlier. The local host
dispatches `Possess`, but does not construct or assign the UE1 viewport
`Player` and `Player.Console` UObject chain; searches of runtime initialization
show no assignment to either property. A context call through a null
`player.console` therefore cannot reach the active `HPConsole.LoadSelectedSlot`
body. This matches the observed state: the authored faint completes, input is
still ignored by `stateDead`, and its reload call has no effective receiver.

OpenHP1 now supplies narrow host-backed `Player`, `Console`, and `MenuBook`
identities for the player pawn. They survive the authored casts and route
`SaveSelectedSlot` and `LoadSelectedSlot` from either the console or its menu
book into the existing console-command host. Until the frontend supplies an
explicit selected slot, this uses the shipped `FESlotPage` fallback slot 99.
Building the entire legacy UWindow object graph, adding a death timer, or
resetting the map would bypass the authored selected-slot behavior.

## Storybook interludes

The final `Lev5_Final.unr` cutscene does not travel immediately after Harry
faints. Its serialized cast script fades out for two seconds, sleeps for five,
releases the cutscene, and triggers `ReallyGotoStoryBook`. Map export 1235 is a
`TriggerGotoStoryBook` with `StoryBookIdx=6` and
`TriggerToSendWhenDone=ChangeLevel`; export 1668 is the matching
`TriggerChangeLevel` tagged `ChangeLevel`.

The active shipped call chain is also explicit:

- `HarryPotter.u` `TriggerGotoStoryBook.ProcessTrigger`, export 1602, finds
  `baseHarry` and calls `hpconsole(p.player.console).menuBook.DoStoryBookInterlude`
  with the two serialized actor properties.
- `HPMenu.u` `FEBook.DoStoryBookInterlude`, export 1068, calls
  `FEStoryBookPage.SetStory` and opens `STORYBOOKPAGE`. `SetStory`, export 1965,
  retains the completion event.
- `FEStoryBookPage.SetStoryAndPage`, export 1971, closes the book at the end and
  calls the viewport actor's `TriggerEvent` with that event. `Engine.u`
  `Actor.TriggerEvent`, export 5171, iterates matching actor tags and dispatches
  `Trigger`; the authored `ChangeLevel` actor then uses the existing travel
  path.

The compiled `FEStoryBookPage` defaults are the page catalog for all 17 story
indices. Indices 7, 8, 10, 11, and 12 have zero shipped pages; authored maps
use indices 2, 5, 6, 9, 15, and 16. Story 6 has 13 pages, from
`("6_1_", "StoryBook29")` through `("6_8_", "StoryBook41")`. Active
`GotoNextPage`, export 1970, skips pages 3 through 5 unless Harry has at least
250 beans and 24 cards; otherwise it awards card 100 before continuing. Story
16 is the credits case: its sole default page uses the unshipped
`TempCredits0_` placeholder and has no dialogue. Active `Created` accepts the
null textures returned by `DynamicLoadObject`; `SetCreditsLines` and
`PaintCredits` render the credits over the standard background with the
six-second default page timer.

OpenHP1 keeps that boundary narrow: the host-backed menu book emits a
storybook action, the existing game UI presents the catalogued shipped page
art/dialogue (or the credits page), and completion re-enters the compiled
`Actor.TriggerEvent` path. Empty shipped indices complete immediately. It does
not special-case a map, force travel, or skip an authored populated interlude.
After the resulting level replacement, cursor capture is synchronized from the
destination UI state; the startup main menu therefore owns the mouse after the
credits path returns there.

## End-of-level travel

The active authored route is server travel, not local `ClientTravel`:

1. `HPBase.u` `TriggerChangeLevel.ProcessTrigger`, active export 2824, finds
   `baseHarry` and calls virtual `ChangeLevel(NewMapName, True)`. The embedded
   `TriggerChangeLevel.ScriptText`, export 3236, also contains a direct
   `a.Level.ServerTravel` line, but active export 2824 contains only the
   `ChangeLevel` call; the extra source line is stale/inactive.
2. `HPMenu.u` active `HPConsole.ChangeLevel` export 1373 calls
   `viewport.Actor.Level.ServerTravel(lev, flag)` and then sets
   `bLoadNewLevel = true`. Its virtual name index 413 is `ServerTravel`.
3. `Engine.u` active `LevelInfo.ServerTravel` export 3666 checks `NextURL`,
   stores `bNextItems` and `NextURL`, and calls
   `Game.ProcessServerTravel(URL, bItems)` (or zeroes the countdown if there is
   no game). Its embedded source is `LevelInfo.ScriptText`, export 5261.
4. Active `GameInfo.ProcessServerTravel` export 5085 notifies network clients
   with `ClientTravel`, but calls `PreClientTravel` for the local player. In a
   standalone game it sets `Level.NextSwitchCountdown = 0`. Its embedded source
   is `GameInfo.ScriptText`, export 4458.
5. The native host watches `LevelInfo.NextURL`, advances
   `NextSwitchCountdown`, and opens the new map when the countdown reaches
   zero. SurrealEngine models this host responsibility in
   `SurrealEngine/Engine.cpp` lines 210-244, including relative travel and
   `bNextItems` handling.

Serialized map instances prove that this is used for real progression. The
destination string sits 22 bytes into each cited `TriggerChangeLevel` actor
payload:

| Map | Actor export | Serialized destination |
| --- | ---: | --- |
| `Lev_Tut2.unr` | 443 | `lev_tut3.unr` |
| `Lev2_Inc_B.unr` | 2598 | `Lev2_HogFront_2.unr` |
| `Lev3_Lumos.unr` | 5916 | `Lev3_PreDungeon.unr` |
| `Lev4_Sneak.unr` | 1634 | `lev4_Sneak2.unr` |

Before the fix, OpenHP1 missed two consecutive boundaries in this route. First,
`TriggerChangeLevel` reaches `HPConsole.ChangeLevel` through the same null
`player.console` object chain described above, so the authored call may be
skipped before `LevelInfo.ServerTravel` runs. Second, even after that call is
bridged, the game host does not observe
`LevelInfo.NextURL`/`NextSwitchCountdown` and therefore never loads the
destination. The existing `ActorAction::ClientTravel` does not cover this
local route: standalone `ProcessServerTravel` does not invoke `ClientTravel`,
and the game currently forwards external actions only to its audio handler
anyway.

OpenHP1 now bridges the active `HPConsole.ChangeLevel` operation and carries
its URL plus `bItems` through the existing external travel action. The game
host consumes that action, preserves URL options while resolving the map
component case-insensitively inside the installed Maps directory, and queues
the existing fresh-level loader. No filename sorting or hard-coded next-level
table is involved; each authored trigger remains the source of its
destination. Like the standalone `ProcessServerTravel`, the bridge first sends
the local player `PreClientTravel`, which HP2 uses to pick the arrival
`SmartStart`; see [`runtime.md`](runtime.md). After arrival the shell empties
the new level's `NextURL`, as `UGameEngine::Tick` does, which drops a travel
requested while that level loaded.
