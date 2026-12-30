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

## Follow-up: single slow frames

The first round left single HP2 frames of 25-40 ms. Their causes:

1. **The first lookup of each function, state or property name** scanned the
   whole export table once per class in the chain. `HGame.u` has over 10,000
   exports. This was most of the cost when a cutscene captured or released the
   player, when a vendor started talking, and at the first `MakeNoise`.
   `Package::children` now indexes exports by their outer.
2. **`Localize` read and searched its file on every call**, about 0.35 ms each.
   Each file is now read once.
3. **The first spoken line read the 94 MB dialogue package**, about 20 ms, half
   of it a second copy. It is now read on another thread after the map loads,
   without the copy.
4. **Growing the geometry built every vertex and buffer in turn.** Vertices are
   now updated in place, in parallel with the draw data.

Time in ms of the slowest call of each kind, before and after:

| Hitch | Before | After |
| --- | --- | --- |
| Cutscene captures the player | 47.3 | 16.8 |
| Cutscene releases the player | 16.3 | 3.1 |
| First spoken line | 28 | 5.7 |
| Cutscene starts | 24.9 | 4.7 |
| First footstep | 53.4 | 5.8 |
| Vertex and buffer work when the geometry grows | 18 | 11.5-13 |

These calls were timed with extra logging, which adds to both columns.

Frame interval in ms, from builds of `52bdc07` and this change run in turn:

| Scene | Build | Median | 95% | 99% | Longest | Over 25 ms |
| --- | --- | --- | --- | --- | --- | --- |
| HP2 Entry Hall | old | 16.7 | 17.7 | 18.0 | 41.1 | 5 |
| | new | 16.7 | 17.6 | 17.9 | 25.2 | 1 |
| HP2 Grand Staircase | old | 16.7 | 17.4 | 17.8 | 36.9 | 2 |
| | new | 16.7 | 17.3 | 17.9 | 28.3 | 1 |

A second run of each old build and of the new Grand Staircase agreed: 41.0,
34.3 and 32.0 ms at the longest. The new build's two long Grand Staircase
frames were waits for a window frame, not game work. Later Entry Hall runs had
a hidden window and are left out.

HP1 save 4 was not compared side by side. One run had a longest frame of
19.6 ms, as before; two others had 14 frames over 25 ms, in unrelated stages,
while other programs loaded the machine. HP1 save 3 still has its cutscene skip.

The 43 old-against-new pictures and nine grown-against-fresh pictures are again
identical.

## Follow-up: waits for a window frame

The 10-25 ms waits in `get_current_texture` came from presenting without
vertical sync. Metal has at most three window frames. A frame holds one while
it is encoded (about 10 ms), drawn (about 10 ms) and kept by the display. The
macOS compositor then showed frames at uneven times, so a small delay left no
free one. Metal's presented handler, logged from a private wgpu-hal copy, also
showed what the frame intervals above cannot: many frames showed for two
refreshes or never. The game now presents with `Fifo`.

Shown frames, about 540-640 a run, by gap to the one before:

| Scene | Without: over 25 ms / longest | With: over 25 ms / longest |
| --- | --- | --- |
| HP2 Entry Hall | 10-34 / 58-75 ms | 0 / 16.7 ms |
| HP2 Entry Hall, Modern | 33 / 61 ms | 0 / 16.7 ms |
| HP2 Grand Staircase | 40 / 61 ms | 3 / 33.3 ms |
| HP1 save 4 | 41 / 60 ms | 0 / 16.7 ms |
| HP1 `Lev2_RemChase` | 33 / 60 ms | 0 / 16.7 ms |
| HP1 save 3 (cutscene skip) | 76 / 69 ms | 48 / 50 ms |

Fullscreen with vertical sync had 2 gaps, the longest 33.3 ms. Asking for the
window frame after encoding changed little once vertical sync was on. Waits of
2-10 ms on the drawing thread are now normal: the frame queue is full.

Most runs forced the layer's `displaySyncEnabled`, the only thing `Fifo`
changes on Metal. One valid run used `Fifo` itself: 395 frames, no gap over
16.7 ms, against 23 gaps without. The display then slept, which ended testing.

`Fifo` was dropped in August because `Lev2_RemChase` ran at 30 fps with it.
The main thread waited for the display then. Frames are now drawn on their own
thread and started by a 60 Hz timer, and that map holds 60 fps.

## What remains

- **Growing the geometry** in the Entry Hall still takes its frame to 23-25 ms.
- **A cutscene capturing the player** still costs about one frame, spread over
  many script calls.
- **The Grand Staircase has little headroom.** Its runtime tick is 8 ms with no
  dominant function.
- **Vertical sync adds input delay.** With the frame queue full, a frame shows
  about 48-54 ms after it asks for its buffer (HP1 59-70 ms). Without vertical
  sync it was often 12-18 ms, but varied up to 59 ms. Two window frames
  instead of three gave 37 ms, but 2-3 of 635 frames then showed twice.
- On a 75 Hz display the 60 Hz timer still shows every fourth frame twice.
- If the display turns off while the game runs, one frame waits about a second.
- Only one Mac was measured. Windows and Linux were not run.
