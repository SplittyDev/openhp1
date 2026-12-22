# HP2 frame performance: 2026-12-17

## Scope

This investigation profiled the game executable in HP2 `Grandstaircase_hub`
(2,790 actors, about 470k scene vertices, about 2,800 draw calls) from a
player save. It covers the shell frame, runtime tick, scene update, and
renderer. Gameplay semantics were not changed: every runtime change removes
repeated work or caches immutable data, and parallel work only touches
per-item state with results applied in the original order.

## Method

- CPU samples come from macOS `sample <pid> 8` on the running game. Compare
  each function's share of the main thread's samples. Raw sample counts
  differ between runs, so comparing them directly is misleading.
- Frame time is the average of the shell's `frame_time_ms` over 120 frames.
  It was logged temporarily and never committed.
- Measure with release-speed code. The `dev` profile (`opt-level = 2`) leaves
  wgpu and objc2 debug checks on. In this map those checks made a dev frame
  about 38.6 ms against 25-28 ms in release. They also inflated the GPU
  command-encoding share. Use `cargo build --profile profiling -p openhp2-game`
  for release speed with function names in profiles.
- Run the game under a memory cap whenever it reads the local corpus.

## Findings

The game is limited by one fully busy main thread. CPU and GPU totals look
low because the other cores are idle. In order of cost removed:

| Commit | Change |
| --- | --- |
| `12e7105` | `tick_dependency` cloned an actor's whole instance property map to read one property, five times per actor per frame (about 18% of the main thread) |
| `d91e58e`, `2cbf275`, `50c8a60` | Scene vertices were rebuilt and uploaded whole every frame. The renderer now compares in parallel, uploads only changed spans, and uploads only the 32-byte per-frame fields |
| `8daf083`, `a6e0d22`, `59158de` | Runtime lookups re-resolved base classes, re-derived package file stems, lowercased property keys, hashed full package paths, and re-walked class chains on every call |
| `e262394`, `84ad366` | Animated actor posing and water and fire textures now run in parallel with `rayon` |
| `3926c3f`, `ca445f4`, `c1ee549`, `f3f5219` | A runtime action rebuilt one actor's render every few seconds. Each rebuild appended a new mesh block and changed material bindings, forcing a full renderer reload of about 100 ms. Blocks are now reused, binding changes rebuild only material bind groups, and a geometry rebuild keeps textures and pipelines |

The dev-build frame went from about 67 ms to about 38.6 ms. After the
changes, the release build runs at 25-28 ms in the same save.

A second round measured the `profiling` build without a sampler attached
(sampling itself adds frame spikes). Three runtime cuts took the frame
from about 28.7 ms to 26.2 ms: `5b1fbd7` skips pawn `PointRegion` writes
that change nothing, `5f04a27` bounds-tests sweep candidates before
copying them, and `994abaa` caches default field values. `ab126b2`
refreshes scene vertices in 4k chunks so rayon workers finish together,
leaving the frame at about 24.9 ms (just over 40 fps). Row-parallel water
stepping and a 32-byte CPU copy of the per-frame vertex fields were tried
and measured no better, so both were dropped. About 8% of the main
thread still waits on the slowest rayon worker in vertex refresh, posing
and texture stepping.

Close other game instances while measuring; a second running game skews
frame times by several milliseconds. Other background load moved absolute
frame times by about 6 ms between runs in this round, so compare only
back-to-back runs.

`f8ebae3` and `c43aec3` add a bounded exact-spelling front cache to
`find_property`: back to back, 19.0 ms without it against 18.3 ms with
it. Names built at run time reach the cache at fresh addresses, so it
clears itself at 16k entries.

About 168k of the scene's 470k vertices change position or normal every
frame, nearly all from skeletal posing. Before `8088d8b` the renderer
drew every actor and BSP surface, about 2,800 draw calls. Posing could
also skip vertex skinning for culled actors; bones, root motion and
attachments would still update every tick.

Loading a save rewrites that save slot during play. Profile from a copy
in a spare slot so test runs never overwrite a player's save.

## Culling and tick round

Timed per stage in the profiling build (release with line tables), from
a spare save slot of Grandstaircase_hub. Every pair was measured back to
back, because other processes on the machine shift absolute numbers.

- `8088d8b` culls main-pass actors whose vertex bounds lie outside the
  view frustum, with a one-unit margin. Classic and modern offscreen
  shots are byte-identical with and without it. The HP1 `Render.dll`
  decides actor visibility with `OccludeBsp`, which OpenHP1 does not
  model yet, so this conservative test only drops actors that cannot
  cover a pixel. Sky, portal, mirror and reflection passes stay
  unculled. CPU frame time does not change. Any saving is GPU work,
  which has not been measured yet.
- `3e62dab` caches each collision actor's world bounds in the collision
  index entry and borrows the query state in `single_line_check_actor`
  instead of copying it.
- `5112beb`, `caafcad` and `7d59864` reuse config values while their
  files' size and modification time are unchanged, share host-object
  package names, and resolve a context property's field once. A config
  file changed by another process within one timestamp tick, at the
  same size, would be missed; writes through the same `PackageStore`
  clear the cache.
- `43e3d69` looks up `TickParent`, `TickParent2` and `Owner` once per
  class, about 0.1 ms.
- `77aea42` hashes struct value members with Fx instead of SipHash,
  about 0.5 ms.

Together these take the script tick from 11.1 ms to 8.7 ms, back to back
over 12 samples each.
- `be1e223` fixes a leak: when the surface reports `Occluded`,
  `Timeout`, `Lost` or `Outdated`, the shell skipped the frame after
  queueing its vertex uploads, and wgpu kept them until the next
  submit. With the display asleep, the process grew about 350 MB/s. The
  shell now submits the queued writes on those paths.

Stage medians after this round: script tick 8.7 ms, animation 1.6 ms,
scene vertex update 3.1 ms. These runs had a sleeping display, so the
surface reported `Occluded` and render encoding and submit did not run.
Earlier visible runs measured them at about 1.6 ms and 0.5 ms, which
would make about 15.5 ms of CPU work per frame. End-to-end frame time
after this round has not been measured with a visible window.

The tick profile is now flat. Its largest self-time entries are
`instance_property` (6%), movement hits, point-region updates, tick
dependencies and `find_property` (3% each), and allocation (5%).
Further gains need structural changes, such as slot-indexed actor
properties instead of hash maps, or skipping skinning for culled actors.

## Pose, binding and sweep round

Measured the same way, back to back over 12 samples each.

- `03803ef` samples weapon attachment poses with rayon, keeping the
  animations' order. `runtime_weapon_poses` re-sampled every
  attachment-capable skeletal pose serially on the main thread each
  frame. It also keeps hidden actor positions in an Fx map. Animation
  stage: 1.70 to 1.28 ms.
- `436147b` reuses the material bindings while the surface materials,
  texture count and detail setting are unchanged, instead of sorting
  every surface's binding into a tree map each frame. Vertex update
  stage: 3.1 to about 2.8 ms.
- `ace2626` starts `actor_sweeps` past indexed actors that end left of
  the query. An upper bound on the widest indexed actor proves they
  would fail the x test. This skips about 70% of the candidates
  visited before. A run comparing every skipped actor with the x test
  found no difference. Script tick: 8.52 to 8.38 ms.
- `12d19a3` skips building the disabled-event key when no event is
  disabled.

Tried and dropped:

- Building the dynamic vertex upload with rayon. With one job per
  dirty span it made the stage five times slower. Limited to long
  spans, it was still slower than the serial copy.
- Caching each actor's `PointRegion` by location: no measurable change.

Stage medians after this round: script tick 8.4 ms, animation 1.3 ms,
vertex update 2.7 ms. These runs again had an occluded window, so
render encoding and submit were not measured.

Skipping unchanged vertices in the refresh did not pay off. Two versions
were tried:

- Marking the world BSP prefix as static. In Grandstaircase_hub that
  covers only 43.5k of the 469k vertices; most of the unchanged ones
  belong to static actor meshes, whose ranges share the scene's many
  actor writers.
- Keeping a renderer-side copy of each vertex's position, normal, color
  and surface, and reconverting only 4k (or 1k) chunks whose inputs,
  surface materials or opacity overrides changed. It needs no scene
  contract. A real run that compared it with a full refresh every frame
  found no difference, and it skipped 44% of the chunks. The vertex
  update stage still measured 2.79 ms (1k chunks: 2.85 ms) against
  2.72 ms without it.

The stage's time is mostly the roughly 168k animated vertices that are
converted and copied into the upload every frame, not the comparison of
the static ones.

## Remaining profile before the culling round

Shares of the main thread in the dev build before the culling and tick
round:

- Actor tick, about 40%: physics about 17%, script events about 12%, pawn
  pain about 4%, tick dependencies about 4%. What remains is interpreter and
  collision work. Larger gains need structural changes, such as slot-indexed
  actor properties instead of hash maps.
- GPU command encoding of about 2,800 draws, about 14% (inflated in dev
  builds). Draw batching would reduce it.
- Draw planning, about 3.5%, and actor posing, about 4%.

Ticking actors in parallel is not an option: `AActor::Tick` order,
`TickParent` dependencies, and cross-actor script effects must match
`Engine.dll` exactly.

## Actor lighting round (2026-12-19)

Measured in the profiling build with a visible window, the Modern
renderer at 1600x1200 (XeGTAO, SMAA, detail textures), from a spare save
slot of Grandstaircase_hub. Stage medians come from temporary,
uncommitted timers over 240 frames.

`e0d3911` added `Render.dll`'s actor light manager. `light_actors`
relit every one of the 2,790 actors on the main thread each frame, which
cost 14.4 ms and took the frame from about 27 ms to 38.7 ms. About two
thirds of that was per-vertex shading in `ActorVertexLighting::color`.

- Lights are still gathered serially in actor order, because gathering
  advances each actor's light fades and caches. Vertex shading then runs
  with `rayon`: it reads only the scene and the actor's gathered
  lighting. Colours are compared and written back in actor order, so the
  result matches a serial pass even if two actor ranges overlapped.
  None overlapped in this map.
- Sprite membership is looked up once per frame. Before, each actor
  scanned the 1,031 sprites twice.
- The gather's candidate set and the light export lookup hash with Fx
  instead of SipHash.

`light_actors` went from 14.4 ms to about 4.1 ms, and the frame from
38.7 ms to about 27.5 ms. Of the rest, about 2 ms is the serial gather.

The frame is main-thread bound: the CPU stages add up to the whole
frame. Stage medians after this round:

| Stage | Time |
| --- | --- |
| Runtime tick (`update_runtime`) | 12.4 ms |
| Animation (`update_animations`) | 3.1 ms |
| Actor lighting | 4.1 ms |
| Scene vertex update | 4.3 ms |
| Render encoding | 2.3 ms |
| Everything else | about 1 ms |

The runtime tick has the same flat profile as before: script events
about 32%, physics about 30%, pawn pain about 10%. Built at `5508250`
and run on the same save, the tick measured 11.1 ms and animation
2.9 ms. About 1.2 ms of tick time has been added since. The 8.4 ms
recorded in the earlier rounds was measured with an occluded window, so
it is not directly comparable.

A timestamp from `Queue::on_submitted_work_done` does not measure GPU
time here. The callback only runs when wgpu is next polled, so it tracks
the frame interval. GPU time needs timestamp queries.

`Render.dll` gathers an actor's lights only when it draws that actor;
the next section acts on that.

### Runtime tick

Builds were compared back to back from a fresh copy of the same save,
twice each. The window was occluded in these runs (the display was
asleep), so render encoding and present did not run. The tick measured
about 10.1 ms there, against 12.4 ms with a visible window above, the
same gap the earlier rounds saw. Only the relative change is comparable.

- `FCollisionHash` cell indices are computed once when an actor is
  indexed or moved, and once per query. Before, each candidate in a
  sweep or line check converted twelve coordinates to cells. That test
  was the largest self-time entry under actor physics.
- `zone_physics` borrows the zone actor's instance instead of copying
  every property of it, often the `LevelInfo`, for each physics actor
  every tick. Its property readers go through `find_property`,
  `default_field_value`, `resolved_object` and `resolve_reference`, none
  of which read `self.instances` or `object_instances`. The instance is
  therefore taken out of the map and put back, as the tick already does
  for the ticking actor.

Together these take the occluded tick from about 10.2 ms to 9.5 ms. The
visible frame time for this round has not been measured.

Keying the tick dependency field cache by class alone, with no `Arc`
clone on a hit, measured under 0.1 ms and was dropped.
`particle_emitters` still copies each particle actor's instance once a
frame, about 0.3 ms, because it also reads its owner's properties.

The tick profile is flat again. The largest self-time entries are
`tick_dependency`, `instance_property` and `update_point_region` (about
5% each), then `find_property` and `default_field_value`. The next real
gain needs the structural change noted above: slot-indexed actor
properties instead of hash maps keyed by field `ObjectId`.

### Lighting only drawn actors

In HP1's `Render.dll`, the light manager's `SetupForActor` (vtable
`+8`) is called only from the actor draw functions (`DrawMesh`,
`DrawLodMesh`, and the mesh paths at `0x10b0e920`, `0x10b0ff00` and
`0x10b15090`). An actor that is not drawn is not gathered, and its
`GCache` light cache stays as it was. `docs/renderer.md` records the
details.

- `Renderer::drawn_actors` computes each actor submission's bounds from
  the scene's positions before lighting and tests them against the main
  frustum and the sky-zone frustum. `render()` reuses those bounds, so
  lighting and culling agree. With a mirror or warp portal in the map,
  it returns `None` and every actor is lit.
- The sky-zone pass now culls with its own frustum too. Before, it drew
  every actor.
- `light_actors` skips actors that are not drawn and `bHidden` actors.
  Actors `Canvas.DrawActor` draws are lit when the canvas draws them,
  and the overlay takes their colours from the scene.

Per frame in this save, the main pass keeps about 107 of 1,990 actor
submissions, about 26k of 331k actor vertices. About 50 actors are now
shaded, against 311 before.

Verification:

- Offscreen frames of three fixed views in Grandstaircase_hub, after
  eight lit frames each, in both renderers. They are byte-identical with
  and without the gate (85, 246 and 602 drawn actors), and with and
  without the sky-pass cull.
- In the game, a temporary check compared the drawn bounds and camera
  matrix with the ones `render()` used on every frame, through the
  opening cutscene's camera moves. It found no differences, and no
  canvas actor went unlit.

The lighting stage went from 3.7 ms to 1.2 ms, back to back with an
occluded window. The 1.2 ms includes the bounds pass, about 0.5 ms,
which `render()` used to run itself. A visible run of the gated build
measured about 24.1 ms per frame.

### Posing without shading

Posing used to shade every animated vertex with the actor's previous
lighting, and `light_actors` then overwrote those colours for every drawn
actor in the same frame. The game now poses without shading
(`tick_animations_with_completions(delta, false)`); the viewer, which does
not relight each frame, still shades while posing. Shading was about 16%
of the posing work across rayon workers.

Verification: a temporary check wrote NaN into every unshaded posed
colour and looked for NaN in each drawn animated actor after
`light_actors`. Over 1,544 visible frames with 8 to 10 drawn animated
actors each, it found none.

In back-to-back visible runs, the animation stage went from 3.05 ms to
2.78 ms, and the frame from about 23.2 ms to 22.4 ms.

## Runtime tick profile (2026-12-19)

A sample of the visible game, plus temporary per-class timers, split the
per-actor tick (about 8.3 ms of the runtime stage) as follows:

- UnrealScript `Tick` events: about 40%.
- Physics: about 30%.
- Pawn pain and zone checks: about 11%. Most of this is HP2's candles,
  which are Pawns.
- Property reads by name: about 18%, inside the parts above.

About 270 classes take part, and none costs more than 0.9 ms per frame.
The 46 jellybeans are the largest single group. They stay in
`PHYS_Falling` and bounce in place every frame. That matches retail:
`HProp.BounceIntoPlace.HitWall` halves and mirrors `Velocity` and plays a
sound, and nothing in the state ever changes `Physics`.

Config reads `stat` their INI file on every call (`PackageStore::
config_values`); this is under 1% of the tick.

### Cached property fields

Native code reads the same few properties for every actor through
`required_actor_property`, and `AActor::Tick` follows `TickParent`,
`TickParent2` and `Owner` through `tick_dependency`. Both now cache each
class's field by address: the class's package, the export index, and the
fixed name's address and length. Every caller passes a literal name, and
the signatures take `&'static str` to keep it that way. Each entry keeps
its package alive, so its address cannot be reused. The field's zero value
is filled the first time an instance lacks the field, as before.

In four alternating visible runs, the runtime stage went from 11.54 ms to
10.87 ms on average, and the frame from about 22.9 ms to 22.2 ms.

`other_actor_property` still clones the other actor's whole property map
on each call; it is about 2% of the tick.

### Interpreter lookups

Script `Tick` events spend most of their time on lookups and allocation,
not on running opcodes:

- Hashing package paths in `resolve_reference` and `resolved_object`:
  about 9% of event time.
- `malloc` and `free`: about 10%, mostly struct values
  (`HashMap<String, Value>`) and call argument vectors.
- SipHash on the frame's `i32`-keyed maps: about 4%.
- The probe-event check on `Super.Tick`-style final calls: about 9%.

Changes:

- `Frame`'s local, instance, default and struct-member maps use Fx
  hashing. Saving sorts the locals, so map order does not reach save
  files.
- `resolve_reference` and `resolved_object` keep front caches keyed by
  the package path's address and length. Each entry holds its path, and
  both caches are bounded.
- `state_ignores_event` caches each class and state name's `ignores` mask
  by address and checks the name before use. It no longer clones the
  state name or builds a lowercase key on each call.

In alternating visible runs, these took the runtime stage from about
10.8 ms to 10.4 ms.

`PackageStore::config_values` still `stat`s its INI files on each call,
because it re-reads a file that changed on disk. It is about 2.5% of event
time.

The next section measures the structural changes suggested here.

## Interpreter cost breakdown (2026-12-22)

Options A to C below are implemented; see "Implemented: A to C". The rest
is not. The figures up to that section come from prototypes built outside
the repository.

### Method

A headless harness restored the Grandstaircase_hub save, stepped it at a
fixed 1/60 s with no player input, and timed only `ScriptRuntime::tick`.
It is deterministic: repeated runs emit the same actions and write
byte-identical saves, so it also checks behaviour. Timings are medians of
five alternating rounds of 400 frames. The harness tick is faster than the
game's (about 5.9 ms against 8.5 ms with an occluded window). Savings
carried over in milliseconds, not as a percentage: A to C below saved
1.32 ms in the harness and 1.24 ms in the game.

### Where script time goes

Script execution, including the natives it calls, is about 44% of the
tick in the game and 47% in the harness. Shares of script time in the
harness, by the innermost interpreter function:

| Part | Share |
| --- | --- |
| Expression evaluation in `Frame` | 38% |
| Call dispatch | 14% |
| Argument copying and output comparison | 10% |
| Binding locals and struct members | 8% |
| Field reads | 7% |
| Field writes | 7% |
| Native bodies | 7% |
| Probe-event check | 5% |
| Everything else | 5% |

About 17% of script time is allocation, spread over these parts.

Per tick there are about 4,200 function frames, but only about 21,000
expressions: five per frame. The cost is in starting functions, not in
running them.

- 2,713 of the 4,200 frames run `Actor.Tick`, whose body is empty
  (`Return Nothing`). 1,913 are the actor's own `Tick` event, and 800 are
  `Super.Tick` calls.
- `HPawn.Tick`, mostly on the candles, runs 682 times. It is the most
  expensive function, at about 1.1 ms with timers on. Most calls only call
  `Super.Tick`, add to `fCurrTime` and return.
- Functions average 1.2 zero-filled locals. Only two calls per tick have
  `out` parameters, but every call copies its arguments and compares them.
- About 143 struct values are read per tick.

### Measured options

A to C were stacked in this order, and D on top of them.

| Option | Harness tick | Change |
| --- | --- | --- |
| Current code | 5.95 ms | |
| A: leaner calls | 5.06 ms | -0.89 ms |
| B: cached field access | 4.84 ms | -0.22 ms |
| C: shared frame templates, compact locals | 4.63 ms | -0.21 ms |
| D: cheaper `ObjectId` hash | 4.42 ms | -0.21 ms |

- A skips functions with an empty body, copies arguments only when one
  needs converting, compares outputs only for functions with `out`
  parameters, and caches which functions are probe events.
- B caches each field reference's target and whether its name needs special
  handling. Before, every write copied the field's name and compared it with
  the scene property names.
- C keeps one template per function with its zeroed locals, struct members
  and parameter bindings, and stores locals in a small vector.
- D hashes the export index and path length instead of 24 path bytes.

In the game with an occluded window, A to C took the runtime stage from
8.52 ms to 7.28 ms (two alternating pairs). The visible frame time was not
measured. On a Grounds_Night save the harness tick went from 1.52 ms to
1.23 ms.

The table timed B and C with a zero value read eagerly, which fails six
tests. Reading it only when the instance lacks the field fixes those and
costs the same (4.34 ms against 4.33 ms over three pairs). The game,
Grounds_Night and scripted-input figures use the fixed version.

D is one line, but it is blocked by the restore order below.

### Implemented: A to C

In five alternating harness rounds on the stairwell save, the tick went from
5.53 ms to 4.31 ms, and from 64.5 to 51.2 million instructions. In the game
itself, with its window occluded, the runtime stage went from 8.5 to 7.3 ms.

- `is_empty_function` recognises a body that is only `return;`, decoded
  through `Opcode::decode`. Such functions are not run, and an actor whose
  `Tick` is empty is not registered for ticking.
- `ScriptRuntime::function_infos` holds each function's script, flags,
  `FrameTemplate` and parameter bindings. It assumes that a function's script
  never changes once it has run, which holds because `ScriptRuntime::script`
  only adds missing entries. A test that replaces a script must clear it.
- `ScriptRuntime::field_infos` holds each field reference's target.
  `is_scene_property` must list every name that `set_context_field` and
  `scene_property_action` handle. A debug assertion on the write path catches
  names that `scene_property_action` handles and the list lacks.

The old and new code emitted the same actions and wrote byte-identical saves
in seven runs: Grandstaircase_hub idle, and 900 frames of scripted walking,
turning and jumping in Grandstaircase_hub, Grounds_Night and HP1's Lev_Tut1,
Lev_Tut1b, Lev_Tut2 and Lev_Tut3. Four of the walking runs were repeated with
debug assertions on. Combat and level travel were not covered.

After A to C, script execution is about 1.5 ms of the harness tick. That is
the most any further interpreter work could save.

### Ideas that measured small

- Struct values: copying every struct and array value read four extra times
  added about 0.19 ms, so removing today's copy would save about 0.05 ms.
- Slot-indexed locals: functions have so few locals that C's small vector
  already covers them.
- `other_actor_property`'s map clone is 0.6% of the tick in this scene.

### Larger rewrites, not prototyped

- Slot-indexed actor properties: doing the main property lookups twice added
  0.30 ms. That is a lower bound, because the repeated lookups hit a warm
  cache. The functions containing them are about 20% of the tick that is
  left after C, which bounds the gain at about 0.9 ms. `InstanceState` is
  named about 300 times in the runtime crate.
- Compiling bytecode to a decoded form: expression evaluation is about
  0.86 ms after C, which bounds the gain. Saved state frames store bytecode
  offsets, so a compiled form must map back to them.

### Restore order depends on hashing

`saved_scene_actions` in `world/save.rs` walks an actor's property map in
hash order and emits scene actions in that order. Changing the `ObjectId`
hash therefore moved two actors after a restore. With the loop sorted, the
harness gave identical results with either hash. Which order matches retail
is not established. D must not land before this is fixed.

## Whole-frame round (2026-12-22)

### Method

The display was asleep, so the game window was occluded and the shell could
not time `verts`, `encode` or whole visible frames. A temporary headless
benchmark (not in the repository) ran the shell's frame stages in the shell's
order into a 1600x1200 offscreen target, with detail textures, XeGTAO and SMAA
on. It hashes the runtime actions and the rendered pictures, and writes a save
at the end. Times are median milliseconds over 160 frames on a Mac with 16
performance and 8 efficiency cores. "CPU" is the whole frame without the wait for the GPU.

| Map | CPU before | CPU after |
| --- | ---: | ---: |
| HP2 Grandstaircase_hub | 18.3 | 14.9 |
| HP2 Grounds_Night | 9.7 | 5.9 |
| HP1 Lev_Tut3 | 9.8 | 7.8 |

The game itself, with its window occluded, agrees on the stages it can still
time in Grandstaircase_hub: animations 2.4 to 1.7, runtime 7.2 to 6.7, actor
lighting 1.9 to 1.3. That game build lacked the parallel light maps, which
Grandstaircase_hub hardly uses.

### What changed

- **Animated light maps build in parallel.** `animate_lights` rebuilds every
  world light map that an animated light reaches, each frame. Grounds_Night
  spent 2.8 ms there on one thread, now 0.7. Each image reads only shared
  state, and the images keep their order.
- **The worker pool has one thread per performance core.** Every parallel step
  waits for its slowest thread. From 8 to 16 threads the stairwell frame cost
  the same; beyond 16 it grew steadily, by 1.3 ms at 24. `openhp1-shell` reads
  `hw.perflevel0.logicalcpu` on macOS. Other systems, and runs with
  `RAYON_NUM_THREADS` set, keep rayon's default. Map loading takes equally
  long either way. Only this one core layout was measured.
- **Weapon attachments reuse the posed skeleton.** `runtime_weapon_poses`
  sampled every skeleton again after posing. The attachment frame found while
  posing is now kept with the pose's inputs (mesh, animation, sequence, phase,
  root motion, channels) and reused while they are equal. A tweening pose is
  never kept. Debug builds assert that the kept frame equals a fresh one.
- **Posing skips mesh-space normals.** The drawn normals come from
  `drawn_corner_normals`, so the ones `sample` computed were thrown away.
- **Material bindings survive fades.** One fading actor's opacity changed one
  of 8,816 surface materials and rebuilt every binding each frame. Only the
  fields that form a binding are compared now.
- **Static light records upload only when they change.** The time term of
  `LE_SlowWave`, `LE_FastWave` and `LE_Interference` was written into every
  light, so all 28,117 records (2.7 MB) differed every frame, although the
  shader reads it only for those effects.
- **Submissions copy indices in runs** of one surface instead of triangle by
  triangle, and unchanged index lists are no longer copied each frame.

### Checks

Old and new builds gave identical action hashes, picture hashes and saves on
Grandstaircase_hub, Grounds_Night, Lev_Tut1, Lev_Tut1b, Lev_Tut2 and Lev_Tut3,
across Modern and Classic, mostly with scripted walking. Not every map ran
every combination. Combat, cutscenes and level travel were not covered.

### Measured, not implemented

Leaving the vertices of culled actors stale until they are drawn again saves
another 0.7 ms in the stairwell. It needs care: a camera move alone must then
trigger a vertex update, and `Canvas.DrawActor` reads normals, environment
mapping and opacity from the same vertex copy.

### What remains in the stairwell

The runtime tick is the largest part at 5.9 ms: about a third is actor
physics, a third script events and a seventh pawn zone checks, without one
dominant function. Vertex updates take 2.8, actor lighting and culling 1.4,
encoding 1.0 and animation 0.8.
