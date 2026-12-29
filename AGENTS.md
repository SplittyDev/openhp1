# OpenHP1 Agent Guide

## Purpose and upkeep

OpenHP1 is an open-source Rust reimplementation of the original Harry Potter
and the Philosopher's/Sorcerer's Stone PC game. It must load and run files from
a legally obtained original installation rather than replacing them with
committed copies.

- Treat the workspace manifests and current code as authoritative for the
  crate list and implemented features.
- Keep this file updated in the same logical change set whenever its
  architecture, workflow, or durable constraints change.
- Keep focused documentation under `docs/` up to date with the implementation.
  Record important discoveries about formats, runtime behavior, coordinates,
  compatibility, or validation there instead of leaving them only in chat,
  commit messages, or temporary notes.
- Keep the top-level [`SETTINGS.md`](SETTINGS.md) user reference aligned with
  `OpenHP1.ini`. Update it in the same logical change whenever a section, key,
  default, accepted value, validation rule, or settings-file location changes.
- Keep progress reports, completed milestones, corpus counts, and dependency
  version snapshots out of this file.

## Repository and copyright rules

- `res/` contains the local original game installation and is gitignored.
- Never commit original files, extracted assets, embedded script source,
  generated asset dumps, or binary fixtures copied from the game.
- Public tests must construct small synthetic packages or data.
- Local integration tests may read `res/`, but must never modify it or be
  required by public CI.
- Do not use leaked proprietary source code. Reverse engineering must be based
  on behavior, documented formats, legally obtained binaries/packages, and
  properly licensed reference projects.
- Keep a clear non-affiliation/trademark notice for public releases.
- Use the local SurrealEngine clone at
  `/Users/splitty/Developer/SurrealEngine` rather than downloading temporary
  copies. UE Viewer is also an acceptable licensed reference.

## Architecture

- Reuse existing crates, modules, helpers, and data flow before adding another
  abstraction. Add a crate only for a real independent responsibility or
  dependency boundary.
- Keep the dependency graph acyclic. Package decoding is the foundation; typed
  map, mesh, texture, and script decoding sits above it; scene/runtime assembly
  sits above those; renderers and executables consume decoded data.
- The renderer must not know package paths, byte offsets, imports, exports, or
  filesystem resolution. Keep decoded CPU assets separate from GPU resources.
- Keep Unreal-to-render coordinate conversion in one module. Do not scatter
  axis swaps, handedness changes, winding fixes, or rotator sign changes across
  loaders and shaders.
- Keep crate roots as small module indexes or executable entry points. Preserve
  public re-exports when reorganizing internals.
- Package-specific mesh decoding and pose sampling belong in `openhp1-mesh`.
  Keep playback orchestration with its current consumer until another consumer
  creates a genuinely reusable animation responsibility.
- Package-specific audio decoding and platform playback belong in
  `openhp1-audio`; keep game/runtime audio policy out of the renderer.
- `openhp1-viewer` uses eframe for its UI and displays the renderer's offscreen
  target. `openhp1-render` must remain independent of eframe.
- `openhp1-window-editor` uses eframe and the read-only package/texture decoders
  to author derived window masks without storing original texture pixels.
  `openhp1-scene` embeds those masks and associates them with decoded texture
  indices so `openhp1-render` remains independent of package names and paths.
- `openhp1-launcher-shell` is the shared eframe launcher for game-data
  configuration. `openhp1-launcher` and `openhp2-launcher` are thin binaries
  that call it with their `GameProfile` and start the sibling `openhp1-game`
  or `openhp2-game` executable. Launchers and games resolve the original game
  root through `openhp1-package` and their game's settings INI. A launcher's
  `LauncherStyle` chooses its look: HP1 keeps the fixed splash window, and
  HP2 uses a retail-style main menu whose artwork the binary supplies. The
  main menu starts the game in a save-slot folder (`--save-slot`) with
  `--new-game 0` or `--save 0`, as retail HP2 does, and
  edits graphics settings through `openhp1-shell`'s `GraphicsSettings`, so
  INI keys and validation stay in one place.
- `openhp1-installer` imports a game from its original InstallShield disc into
  a new folder below the settings folder. It only reads the disc, never writes
  to the chosen folder, and knows no game by name: files outside the cabinet and
  registry keys are `GameProfile` data. It stays independent of package
  decoding; the launcher shell validates and configures the result.
- Each executable states which original game it runs with a
  `GameProfile` (HP1 or HP2) and passes the resulting `GameSettings`
  explicitly to package, runtime, and scene construction. Each game has its own
  settings folder, INI, override variable, and inferred install roots. Shared
  crates never hardcode a game's identity or infer it from installed files.
- Classic and modern rendering share one scene, batching, material, sky, and
  animation path. Keep HDR post-processing, GI, and reflection resources
  internal to `openhp1-render` rather than duplicating the renderer or exposing
  package data.
- `openhp1-shell` is the shared game executable shell: it owns the winit/wgpu
  event loop, presentation, input, runtime and audio wiring, saves, settings,
  and the developer console. Do not make eframe own the game loop, raw input,
  cursor grabbing, fullscreen behavior, or frame scheduling.
- The shell draws and presents each frame on its own thread while the next game
  tick runs. The renderer, queue, surface, and egui renderer live in
  `app/drawing.rs`'s `Painter` and are reachable only through `Drawing::wait`.
  Keep waits out of the tick, and hand a frame owned data rather than
  references into the scene.
- Each game executable, `openhp1-game` and `openhp2-game`, is a thin binary
  that supplies its menus and HUD as an `openhp1_shell::Frontend` and calls
  `openhp1_shell::run` with its `GameProfile`. Put game-specific UI, script
  function names, and map names in the frontend, not the shell. The shell's
  remaining HP1 specifics are listed in `docs/hp2-compatibility.md`.
- Use `kira` for PCM playback, mixing, spatial sound, and streaming. Keep
  package decoding and platform playback in `openhp1-audio`, and keep the
  original game's playback policy in the runtime and game.
- Preserve UE1 BSP collision and movement semantics rather than substituting a
  generic physics engine.
- Prefer the standard library and existing dependencies. Do not add an ECS,
  Tokio, a general asset database, dependency injection, or other
  infrastructure without a current demonstrated need.
- Use `rayon` for data-parallel per-frame work whose items read shared state
  but write only their own output, such as scene vertex refresh and actor
  posing. Apply results in a fixed order. Never run UnrealScript, actor ticks,
  or other order-dependent runtime logic in parallel. `openhp1-shell`
  sizes the global pool to the performance cores at startup; do not size it
  elsewhere.

## Package and object invariants

Detailed package and map notes live in
[`docs/unreal-package-format.md`](docs/unreal-package-format.md) and
[`docs/map-format.md`](docs/map-format.md).

- `.unr`, `.utx`, `.uax`, `.umx`, and `.u` share the Unreal package container
  with little-endian magic `0x9E2A83C1`. Support package versions 61 through
  79: HP1 ships 61 through 76, and HP2 ships 79.
- Discover packages from configured `[Core.System] Paths`, confirm package
  magic, and resolve package names and Windows-era filenames
  case-insensitively. Do not trust only the final extension; localized files
  use suffixes such as `.int_uax`, `.spa_uax`, and `.hun_utx`.
- Discover installed languages from shipped `Default.ini` variants and select
  their matching localization and package-overlay directories without writing
  to the original game installation.
- Use a small bounds-checked archive over `Read + Seek` or an in-memory buffer.
  Validate table counts and offsets, export ranges, integer conversions, and
  allocation sizes before use.
- Malformed or unsupported input must return an error with package path and byte
  offset, not panic or allocate an attacker-controlled amount of memory.
- Implement signed compact indices once and test all byte counts, signs, and
  boundary cases.
- Model object references explicitly: zero is none, positive values select
  exports, and negative values select imports.
- Use stable `(package_id, object_index)` identities for cyclic UObject graphs.
  Resolve outer chains and qualified names centrally.
- Preserve unknown properties and unsupported exports for inspection. Never
  guess a serialized layout silently.
- Actor properties depend on class metadata and defaults; do not decode map
  actors as isolated tagged-property bags.
- Follow the `Level` export's exact world-model reference. Do not replace it
  with a largest-export heuristic.
- Keep the loader read-only. Do not build a package writer until explicitly
  required.

## Rendering, mesh, and runtime invariants

Keep the focused notes in
[`docs/renderer.md`](docs/renderer.md),
[`docs/texture-format.md`](docs/texture-format.md),
[`docs/mesh-format.md`](docs/mesh-format.md), and
[`docs/runtime.md`](docs/runtime.md) aligned with behavior.

- Serialized palette colors are RGBA; do not swap red and blue.
- Base textures and UE1 lightmaps modulate directly in display space using
  UE1's 2x modulation. Do not insert an sRGB-to-linear conversion.
- Zone zero is valid and inherits ambient settings from the active `LevelInfo`.
- Actor transforms use positive yaw, upward-positive pitch, and negative roll
  in yaw/pitch/roll composition order; this is not the inverse view rotation.
- UE1 skeletal meshes use a mirrored ActorX local Y axis. Mirror Y, reverse
  triangle winding, negate `RotationOrigin.Yaw`, and conjugate ActorX bone
  orientations before hierarchy composition.
- Script opcode bytes depend on the package version: version 79 inserts a
  token at 0x38 and shifts 0x38 through 0x45 up by one. Interpret opcodes
  through `openhp1_script::token_code` rather than matching raw bytes there.
- State frames retain their instruction pointer and locals across latent
  actions. Runtime actions must update persistent actor state and the
  corresponding scene state without later animation ticks undoing them.

## Testing and implementation style

- Keep parsing deterministic, read-only, and independently testable without a
  GPU or window.
- Leave one focused runnable check for each non-trivial parser or conversion.
- Use synthetic unit fixtures for package headers, compact indices, object
  references, and malformed offsets.
- Local corpus scans may exercise `res/`, but keep paths and expected output out
  of the repository.
- Use UE Viewer and SurrealEngine for differential inspection where useful,
  while keeping OpenHP1 independent of them.
- For original-game behavior, inspect the shipped packages first: embedded
  UnrealScript, compiled bytecode and class defaults, configuration, and native
  binaries. Use reference engines only after that evidence is exhausted.
- Not a single line of engine code may be written without concrete evidence
  from the original game engine, shipped UnrealScript, or `Engine.dll`,
  whichever applies. Engine logic must behave identically to the original;
  workarounds without concrete original-game evidence are explicitly forbidden.
- Treat embedded source comments and property dumps as leads, not active
  behavior; verify them against compiled defaults or bytecode before changing
  compatibility behavior. Do not tune guessed heuristics before tracing the
  authored and native path end to end.
- Optional Modern-renderer visuals are deliberate enhancements and need no
  original-game evidence. Each needs its own setting, must leave Classic
  unchanged, and must not affect gameplay or runtime state.
- Never add map-, actor-, asset-, coordinate-, or property-pattern workarounds
  for gameplay behavior. Model the shared engine or UnrealScript semantics that
  make the original game behave correctly; if that behavior cannot yet be
  established from original-game evidence or a licensed reference engine,
  leave the issue unresolved rather than guessing.
- The only exception to the two workaround rules above is a workaround the user
  explicitly approves. Model retail behavior whenever it can be found. Propose a
  workaround only for a game-breaking bug, and only after establishing as firmly
  as possible that retail has the same bug or that it comes from UE1 behavior
  that cannot be reverse-engineered. State that evidence and any remaining doubt
  in the proposal. Keep the workaround as narrow as possible, name its ID in a code
  comment, and record it in [`docs/workarounds.md`](docs/workarounds.md) in the
  same change. That file lists every known workaround for HP1, HP2, and both;
  keep it complete, and delete an entry when its code is removed.
- Prefer Semble's `search` tool for code searches. Query by symbol or behavior,
  follow the returned file and line, and fall back to `rg` or another
  alternative only when Semble does not find the intended code.
- Prefer explicit data structures and boring control flow over macros or
  generic parser frameworks.
- Fix defects at the shared archive/object/runtime seam rather than adding
  guards to individual callers.
- Preserve unsupported data and diagnostics instead of hiding incomplete
  support.
- Preserve the configured `sccache` wrapper for fast iteration. In sandboxed
  agent environments, run Cargo compilation and test commands outside the
  sandbox with the narrow reusable Cargo approval; never clear or override
  `RUSTC_WRAPPER` to work around sandbox permissions.
- Run test binaries with `cargo nextest run`; use `cargo test --doc`
  only when doctests are relevant because nextest does not execute them.
- Use `cargo check` for compilation verification. Run `cargo build` only when
  the task actually needs a runnable binary or another build artifact.
- Do not pass `--release` to agent-run tests or verification builds. The user
  owns optimized release builds for live testing unless they explicitly ask
  the agent to run one.
- Run focused formatting, compilation, and tests for touched crates. State
  exactly what ran and whether tests used the local copyrighted corpus.
- Run `cargo fmt --all` before each commit; format rather than using `--check`.
- Use Conventional Commits format: `type(scope): imperative summary`.
- Commit each logical change set separately instead of packing unrelated work
  into one large commit.
