# Frame performance, HP1 and HP2: 2026-12-30

Follows [`hp2-frame-performance-2026-12-17.md`](hp2-frame-performance-2026-12-17.md).
That work lowered the average frame. This round looked for what makes frames
uneven, in both games.

## Method

The `profiling` build of each game ran from copies of four saves with scripted
walking, turning, jumping and casting, on an M2 Ultra with the Modern renderer.
Each frame's interval and the time of each of its parts were logged; that code
is not committed. The first 60 frames after loading are left out. The old build
is commit `b2f5eb8`.

## What made frames slow or uneven

1. **Drawing ran on the game thread.** Encoding, wgpu's translation of the
   commands (which happens in `CommandEncoder::finish`) and presenting took
   5-12 ms in HP2, during which no game logic ran.
2. **Late timer wake-ups added up.** Each frame's deadline counted from when
   the last one really started, so a 60 Hz cap ran at about 58 Hz.
3. **New geometry rebuilt every buffer.** Spawning an actor or particle system
   that did not fit took 45-135 ms, repeatedly while casting.
4. **Line-of-sight checks walked too much of the BSP**, about 55 us each, with
   dozens in one frame when many pawns look for the player.
5. **`MakeNoise` copied each pawn's whole property map** several times, so
   every footstep, jump and landing in HP2 cost about 5 ms.
6. **Mirrors were drawn while out of view**, with every actor in the map. The
   HP2 Entry Hall has two. Skipping them, together with the parallel draw plans
   below, cut its encoding and translation from 11.6 to 7.1 ms.

## Changes

- Frames are drawn on another thread (`openhp1-shell`, `app/drawing.rs`).
  Vertex and shadow-caster uploads moved there too. The game thread waits only
  if the last frame is unfinished when it next needs the renderer. This can
  show a frame slightly later relative to its input; that was not measured.
- Deadlines count from the previous deadline. An overrun is still never
  followed by a burst of catch-up frames.
- `reload_geometry` grows buffers in place, with a quarter to spare.
- Line traces skip BSP subtrees whose bounds the line misses, and visibility
  checks stop at the first blocker: about 2-3 us.
- `InstanceState` is copy-on-write, and `MakeNoise` changes a pawn without
  copying it.
- Mirrors and warp portals out of view are skipped. A mirror image submits only
  the actors in its own frustum.
- Actor lights are gathered in parallel and applied in actor order. Draw plans
  for the sky and the main view are made side by side.

## Results

Frame interval in ms:

| Scene | Build | Median | 95% | 99% | Longest |
| --- | --- | --- | --- | --- | --- |
| HP2 Entry Hall | old | 36.3 | 39.3 | 44.6 | 94.8 |
| | new | 16.7 | 17.1 | 17.3 | 39.9 |
| HP2 Grand Staircase | old | 29.8 | 36.5 | 53.5 | 96.3 |
| | new | 16.7 | 17.0 | 17.3 | 33.0 |
| HP1 save 4 | old | 17.1 | 32.4 | 33.6 | 129.7 |
| | new | 16.7 | 17.5 | 17.7 | 19.6 |
| HP1 save 3 | old | 17.2 | 30.6 | 55.1 | 206 |
| | new | 16.7 | 31.8 | 52.1 | 83.7 |

The game thread's own time is now 12.1 ms (Entry Hall), 14.0 (Grand Staircase),
5.6 and 4.7 at the median. HP1 save 3 starts in a cutscene that the script
skips; its slow frames are the skip, which runs up to 16 ticks per frame.

## Checks

- 82 maps, 4.9 million lines, old trace against new: 92 differ, all aimed
  exactly at a vertex or polygon centre, where the old hit lay outside the
  polygon it named. `line_blocked` always agreed with the trace.
- Pictures from the old and new renderer are identical in 43 views of six maps
  with mirrors or warp portals, 14 of them aimed at one, in Classic and Modern.
- Pictures of a scene that grew in place are identical to a freshly built one
  in seven maps, two of them also in Classic.

## What remains

- **Single frames of 25-40 ms in HP2** when a cutscene captures or releases the
  player (`SendPlayerCaptureMessages` calls every `HPawn`), when dialogue loads
  an object (`DynamicLoadObject`), and when a vendor starts talking
  (`InterruptOtherVendorPopup`).
- **The first `MakeNoise` after loading** the Grand Staircase save takes about
  55 ms once.
- **Growing the geometry** still adds 7-15 ms to its frame.
- **An occasional 10-25 ms wait for a window frame** (`get_current_texture`).
  It is absorbed unless the next tick is also long. The cause is not known.
- **The Grand Staircase has little headroom.** Its runtime tick is 8 ms with no
  dominant function.
- Presenting without vertical sync at a timer's 60 Hz can drift against the
  display. This was not examined.
- Only one Mac was measured. Windows and Linux were not run.
