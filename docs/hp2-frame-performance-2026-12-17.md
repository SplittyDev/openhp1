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
