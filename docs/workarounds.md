# Workarounds

This is the register of every known place where OpenHP1 knowingly replaces the
original games' behavior, or guesses at it with an asset-name rule or error
containment, without evidence that retail does the same.

[`AGENTS.md`](../AGENTS.md) forbids such code by default: if the correct behavior
can be found in retail, OpenHP1 models that. A workaround may be proposed only
for a game-breaking bug, once it is established as firmly as possible that
either retail has the same bug, or the bug comes from UE1 behavior that cannot
be reverse-engineered. The proposal states that evidence and any remaining
doubt.

A new workaround then needs the user's explicit approval, an entry here in the
same change, and a code comment that names its ID. Remove the entry together
with the code. Older entries predate this bar and may not meet it; replace them
with retail behavior where it can be traced.

These are not workarounds and are documented elsewhere:

- Missing or partial features:
  [`unimplemented-runtime-features.md`](unimplemented-runtime-features.md) and
  [`hp2-compatibility.md`](hp2-compatibility.md).
- Modern rendering effects and optional settings, such as
  `InstantPickupWizardCards`: [`renderer.md`](renderer.md) and
  [`SETTINGS.md`](../SETTINGS.md).
- Documented approximations of a known behavior, such as the
  "Implementation choice" entries in
  [`runtime-capability-provenance.md`](runtime-capability-provenance.md).
- Host replacements for original platform code: saves, menus, input, and audio
  output.

The register was compiled on 2026-12-28 by searching the code, docs, and commit
history for hardcoded class, map, and asset names, error containment, and
admitted deviations. A deviation that nobody labelled could still be missing;
add it when found.

IDs are never reused. Two entries were replaced with traced retail behavior:
HP1-001 (falling out of the world called `KillHarry`), now described in
[`death-respawn-and-level-travel.md`](death-respawn-and-level-travel.md#falling-out-of-the-world),
and BOTH-001 (editor icons were recognized by texture name), now described in
[`renderer.md`](renderer.md).

| ID | Game | Affects | Summary |
| --- | --- | --- | --- |
| [HP1-002](#hp1-002-packages-excluded-from-modern-window-light) | HP1 | Modern rendering | Two texture packages are excluded from window light |
| [HP2-001](#hp2-001-leftover-turn-controller-is-removed) | HP2 | Gameplay | A cutscene's leftover turn controller is removed |
| [BOTH-002](#both-002-window-textures-are-recognized-by-name) | Both | Modern rendering | Windows are recognized by texture name |
| [BOTH-003](#both-003-a-failing-tick-is-suspended) | Both | Error handling | An actor whose `Tick` fails stops ticking |

## HP1

### HP1-002: Packages excluded from Modern window light

- **Symptom addressed:** Modern's volumetric light shafts came from exterior
  castle windows and greenhouse surfaces.
- **Original:** has no volumetric window light, so there is no retail rule.
- **OpenHP1:** textures in `HP_Outside` are not classified as windows by name
  (see BOTH-002), and no texture in `Hub2_Greenhouse` emits volumetric light.
  The check runs for both games, but only HP1 ships these packages.
- **Code:** `is_window_texture` and `is_volumetric_source` in
  `crates/openhp1-scene/src/loader.rs`.
- **Remove when:** light sources can be chosen from authored map data.

## HP2

### HP2-001: Leftover turn controller is removed

- **Symptom addressed:** after the `15020DiaryStolen` cutscene in
  `Entryhall_hub`, Harry turns away from the secret mirror ledge while climbing
  and falls back down.
- **Original:** `Harry TurnTo <actor> FollowPermanent` spawns a
  `TurnToController` that sets Harry's `DesiredRotation.Yaw` every tick. Only
  `StopTurnToFollowing` destroys it; `Release` does not. No difference between
  OpenHP1 and the shipped code was found, so retail appears to have the same
  fault, but it has not been observed making this climb after the cutscene. The
  evidence is in
  [`hp2-compatibility.md`](hp2-compatibility.md#permanent-turn-controller-during-climbs).
- **OpenHP1:** when a `TurnToController` owned by the player is about to tick
  and the player's `bIsCaptured` is false, destroys it instead. Controllers on
  other pawns, and on Harry during a cutscene, are untouched. Checking at the
  tick rather than at `Release` also repairs saves made after the cutscene.
- **Other effects:** `14040Diary` also releases Harry without stopping the
  controller, so its controller is removed too. Of the other shipped cutscenes
  that use the command on Harry, `WoodToQuid_GState035` stops it itself and
  `04070FollowVoice` never releases him.
- **Code:** `ScriptRuntime::remove_stale_turn_controller` in
  `crates/openhp1-runtime/src/world/actor/tick.rs`; test
  `turn_controller_is_removed_once_no_cutscene_holds_the_player`.
- **Remove when:** retail is shown to clear or neutralize the controller, and
  that behavior is implemented.

## Both games

### BOTH-002: Window textures are recognized by name

- **Symptom addressed:** Modern's volumetric light needs to know which surfaces
  are windows, and the maps do not mark them.
- **Original:** has no volumetric window light, so there is no retail rule.
- **OpenHP1:** treats a surface as a window when its texture's group or name
  matches the window patterns in [`renderer.md`](renderer.md). The rule also
  catches frames, shutters and windows seen from outside; empty masks in
  `window_masks/` keep those dark.
- **Code:** `is_window_texture_name` in `crates/openhp1-texture`, used by
  `is_window_texture` in `crates/openhp1-scene/src/loader.rs`.
- **Remove when:** light sources can be chosen from authored map data.

### BOTH-003: A failing Tick is suspended

- **Symptom addressed:** a script `Tick` that hits an unsupported or invalid
  operation would fail again on every frame.
- **Original:** has no such suspension; the failure itself is an OpenHP1 defect
  or gap.
- **OpenHP1:** reports the error once and stops calling that actor's `Tick`
  until its state changes, the event is enabled again, or a save is loaded. The
  actor's state code, timers, and physics continue.
- **Code:** `failed_ticks` in
  `crates/openhp1-runtime/src/world/actor/tick.rs`.
- **Remove when:** no shipped script's `Tick` can fail.
