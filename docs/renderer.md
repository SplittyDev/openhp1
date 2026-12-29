# Textured BSP renderer

The current renderer draws paletted base textures from the original packages
on world BSP geometry.

## Data flow

1. `openhp1-package` validates the package container and object tables.
2. `openhp1-map` follows the `Level` export's world-model reference.
3. `openhp1-package::PackageStore` discovers packages through the original
   `[Core.System] Paths` and resolves grouped imports case-insensitively.
4. `openhp1-texture` expands every authored P8 mip and its palette to RGBA8.
   `openhp1-scene` retains that exact chain for Classic and Modern; generated
   Wet, Fire, and Ice frames remain single-level. AnimNext frames may replace
   the GPU texture when their authored chain shape changes.
5. `Model::triangulate` emits node-local vertices with raw UE texture
   and lightmap coordinates.
6. `openhp1-map` reconstructs Classic lightmap images and separately preserves
   zone ambient, light actors, and blurred one-bit shadow masks for Modern.
   `openhp1-scene` first resolves every light actor named by a light list
   through its class chain, because a map stores only the properties that
   differ from class defaults: a `SpecialLit` inherits saturation 175 and
   `bSpecialLit`, and a `Spotlight` inherits `LightEffect` 12 and its cone.
   Lights are evaluated within `AActor::WorldLightRadius`, `25 *
   (LightRadius + 1)` scaled by `DrawScale` when it is at least one (HP2
   `Engine.dll` `0x1031c6a0`, HP1 `0x1031ba10`), which `Render.dll` stores
   as the light's radius when it sets up a light (HP2 `0x10b06516`, HP1
   `0x10b06956`). For the `LightEffect` values that `Render.dll`'s effect
   table routes to its default spatial function (0–3, 7, 11, 15, and 19), a
   point light adds `shadow * min(1, F(S) * cos * R / (R - inner))` to a
   light-mapped texel, where `S = d / R`, `F(S) = 1 + 2S^3 - 3S^2`, and
   `inner = LightRadiusInner * R / 256`. The DLL tabulates `F(S) / S` and
   scales it by the light's plane distance over `R - inner` (HP2
   `0x10b0266c`, `0x10b06999`, `0x10b0c4c0`; identical in HP1), so the clamp
   only matters with an inner radius. `LE_NonIncidence` (13) adds
   `shadow * min(1, F(S) * R / (R - inner))` with no incidence term, reading
   the plain `F(S)` table (HP1 `0x10b05dc0` and table `0x10b43320`, HP2
   `0x10b05a20`). Other effects keep their own functions, and `LightSource` directional and cylinder lights are not yet
   distinguished.
   Each frame `openhp1-scene` also gathers the dynamic lights that
   `URender::SetupDynamics` would (HP1 `Render.dll` `0x10b3051a`, HP2
   `0x10b30bd1`): every actor whose `LightType`, `LightBrightness` and
   `LightRadius` are nonzero, unless it is `bStatic` or `bNoDelete` without
   `bDynamicLight`, hidden or not. Placed `Light` actors therefore stay in
   the serialized lists, while a spawned light such as HP2's `LumosLight`
   is dynamic. A dynamic light has no shadow mask: `Render.dll` fills its
   shadow buffer with `0x7f` against 255 for a fully lit static texel
   (HP1 `0x10b02970`, HP2 `0x10b02990`), so it adds at visibility
   `127 / 127.5`. `FDynamicLight::Filter` (HP1 `0x10b31c70`) links it to
   every light-mapped surface of its own `bSpecialLit` class within its
   radius, on either side of the plane. Classic adds the dynamic lights to a
   copy of each reached static light map, saturating on top of it, and
   restores the static image once none reaches it; Modern evaluates them from
   a fixed-size slot buffer. Actor vertex lighting is described below.
   Both paths apply dynamic
   lights to mover brush light maps as to world ones; Classic composites
   them onto the mover polygon's light map at its current placement. Lights animate from `Level.TimeSeconds`.
   `URender::GlobalLighting` (HP1 `0x10b06810`) scales `LightBrightness / 255`
   through a ten-entry `LightType` table (`0x10b38288`) and clamps it:
   Pulse `0.6 + 0.39 sin`, SubtlePulse `0.9 + 0.09 sin`, and Flicker from a
   per-frame random entry (dark below 0.5); the phase is `TimeSeconds * 35 * 65536 / LightPeriod +
   LightPhase * 256` in 65536-unit turns, read from `GMath`'s 16384-sample
   sine table. Only the `LightType`s the games use are modelled: placed and
   default lights in both games use only Steady, Pulse, Flicker and
   SubtlePulse, and compiled bytecode only ever assigns `LightType` 0, 1 or
   4, so Blink, Strobe, BackdropLight and the palette types keep
   the steady brightness. `LE_SlowWave` and `LE_FastWave`
   (`0x10b04360`, `0x10b04700`) multiply the non-incidence falloff by `0.7 +
   0.3 sin(distance * 1024 or 512 - T)`, and `LE_Interference` (`0x10b05330`)
   by `(cos(atan2(|xy|, z) * 11 + T) + 1) / 2`, with `T = trunc(TimeSeconds *
   2^20 / LightPeriod) + LightPhase * 256`. The light map merge
   (`0x10b03430`) scales each texel of `LE_TorchWaver`, `LE_FireWaver` and
   `LE_WateryShimmer` by `0.95 + 0.05r`, `0.8 + 0.2r` and `0.6 + 0.4w`; the
   light manager (`0x10b1d020`, called once a frame with `TimeSeconds` from
   `0x10b1ef2f`) refills `r` with `appFrand` and lets `w` drift toward it
   sixteen entries per 1/35 s. `AddLight` relights a static light every frame
   when its type is not steady or its effect is one of these. Classic rebuilds
   the world and mover light maps whose light lists name an animated light;
   Modern evaluates the same functions per pixel from the uploaded tables.
   Rebuilt light maps are independent images, so they build in parallel.
   Modern uploads only the static light records that changed, and `T` is
   written only for the three wave effects that read it.
   Flicker's random entry uses the light's export or actor index where
   `Render.dll` uses the low byte of the actor's address. Light colour is `Render.dll`'s linear
   `FGetHSV(Hue, Saturation, 255) * LightBrightness / 255` (HP1
   `0x10b0685d`), using `Engine.dll`'s exact `FGetHSV`: a hue/saturation mix
   times `clamp(0.7 / (sqrt(x) + 0.01) * x, 0, 1)`, `x = V * 1.4 / 255`.
   One unit of light colour is light map byte 127.5, a fully lit shadow
   texel. Each light's colour table saturates at 127 (`0x10b07086`), and the
   light map starts from `FGetHSV(AmbientHue, AmbientSaturation,
   AmbientBrightness) * 64` (`0x10b08c11`), so zone ambient is that colour
   times `64 / 127.5`. Coronas use the hue/saturation mix alone, without the
   brightness term (`R:3062-3097`). `Level.Brightness` (`+0x44c`) further
   scales light colour natively; it is not decoded yet, and among shipped
   maps only HP2's `BeanRewardRoom` names a `Brightness` property.

   Actor vertex lighting follows `Render.dll`'s light manager, which gathers
   an actor's lights every time it draws it (HP1 `0x10b09930`, HP2
   `0x10b09500`; the games differ only in field offsets). The gather is
   reached only from the draw functions: `DrawMesh`, `DrawLodMesh` and the
   other mesh paths call `GLightManager->SetupForActor` (vtable `+8`). The
   scene runs it once a frame for each lit actor the renderer will draw
   (`Renderer::drawn_actors`, then `LoadedScene::light_actors`), and for
   each actor `Canvas.DrawActor` draws (`LoadedScene::light_canvas_actor`).
   Hidden actors are skipped, because `SetupDynamics` rejects `bHidden`
   actors. Load-time lighting still lights every actor.
   The game shell and the viewer pose without shading, since `light_actors`
   rewrites every drawn actor's colours before the frame is rendered. A
   caller that moves actors must run it every frame: without the fades, new
   lights never appear, and a light whose radius ends within the actor
   subtracts from its far vertices, whose negative totals clamp to full
   brightness as saturated colours.
   Candidates are the lights cached for the actor last frame, then the model
   lights from the actor leaf's `iPermeating` run, then the dynamic lights
   whose sphere reaches that leaf. A candidate must share the actor's
   `bSpecialLit` and hold the actor's location within `WorldLightRadius`.
   Each is ranked `round((1 - d / R) * LightBrightness * 1024)`, where `d`
   uses `Render.dll`'s ten-bit table square root, and sorted by its own
   quicksort (`0x10b0d030`). Going down the list, a light is rejected if it
   ranks below an eighth of the first kept light, or if three lights (three
   static ones, for a `bStatic` light) are already kept, or if its line
   check fails. A non-static `bMovable` light skips the check
   (`0x10b0a223`). Others re-trace only when `(object index ^ frame) & 15`
   is zero and otherwise reuse the cached result, so a light new to the cache
   waits for its frame. Each light's fade moves by
   `clamp(round(frame seconds * 768), 0, 255)`: up for a kept light, down
   for a rejected one, which still shades while above zero. A new cache
   snaps visible lights to 255, and dynamic lights enter at 255. The cache
   keeps up to 16 lights with a fade above one. A light never lights its own
   actor, and an unlit `LightType` or zero `LightBrightness` counts toward
   the cap without shading.

   `FLightManager::LightAndFog` (`0x10b02b10`) starts each vertex from
   `FGetHSV(AmbientHue, AmbientSaturation, AmbientBrightness) * 2 *
   ScaleGlow` of the actor's zone, plus `AmbientGlow / 255`, or `0.25 + 0.2
   sin(8 t)` of viewport seconds for 255. For each light, the incidence is
   `cos` for `LD_Point`, the normal's dot with the light's `Rotation`
   forward for `LD_Plane`, and one for `LD_Ambient`. With `ScaleGlow` 0.7
   it becomes `(i + 1)^2 - 1.5`. It is then scaled by `2 * ScaleGlow` and
   floored at zero. Specular adds `k * ((R . V)^2 / (d^2 |V|^2) - w)` when
   positive. Here `R` reflects the light vector about the normal, `V` runs
   from the eye to the vertex, `w = (1 - SpecularWidth / 170)^2` and `k = 2
   * SpecularGlow / (1 - w)^2`, or 6 with `ScaleGlow` 0.7. `Actor` defaults
   (`SpecularGlow` 1, `SpecularWidth` 170, both games) put specular on every
   lit actor, so actor colours follow the viewpoint. A positive result is
   multiplied by `min(1, (R - d) / max(1, R - LightRadiusInner * R / 256))`,
   with no lower bound, and by the light's colour. That colour is the
   animated `GlobalLighting` brightness scaled by fade / 255, and negated for
   `bDarkLight`, which then floors the sum at zero. Each channel ends as one
   when its float bits exceed one's, so a negative total also becomes one.
   Shading happens in frame coordinates, but an `LD_Plane` direction is not
   transformed into them when lighting an actor (`0x10b06920` with no
   surface frame). The scene reproduces this by expressing the light's
   forward in the view's right, down and forward axes. D3D modulates the
   texture by this colour once (stage 0 `MODULATE`, `0x1000adf0`). Unlit
   actors keep the earlier `(hsb_to_rgb ambient + glow + ScaleGlow / 2) *
   2`.

   An actor that is not drawn keeps its light cache, a `GCache` entry
   keyed by its object index (`index << 8 + 0x30`). The fade step comes from
   the viewport's frame time (`0x10b09930`), so when the actor is drawn
   again its fades resume with a single frame's step.

   Remaining differences: light keys stand in for object indices in the
   flicker entry and the line-check stagger. "Drawn" means inside the main
   or sky-zone frustum; the original also requires `SetupDynamics`'s
   distance and owner tests and `OccludeBsp`'s span test, so OpenHP1 still
   gathers for some actors the original would not draw. With a mirror or
   warp portal in the map, every actor is lit. `GCache` can evict an unused
   cache under memory pressure, which is not modelled. Some single-actor
   updates also relight an actor that is not drawn. A gather repeated in the
   same frame does not fade further.
7. `openhp1-map` decodes the BSP `SkyZoneInfo` actor's fixed location and
   Unreal rotator.
8. `openhp1-scene` resolves actor defaults and instance properties, retains
   first-class actor records, and appends visible vertex meshes, skeletal
   meshes, moving brushes, and authored `bCorona`/`Skin` records with their
   materials and render ranges. Actor-mesh faces whose selected material has no
   texture are retained but hidden, matching UE1's mesh rendering path.
9. `openhp1-scene` combines BSP, texture, mesh, and actor flags into
   backend-neutral surface materials, including independent MacroTexture and
   DetailTexture attachments and `ZoneInfo` texture-pan speeds.
10. `openhp1-render` packs Classic lightmaps or Modern visibility masks with
   replicated edge gutters, batches opaque triangles, sorts blended BSP
   surfaces, advances `PF_AutoUPan`/`PF_AutoVPan` texture coordinates, and draws
   them with repeat sampling and depth testing. A sky map first renders to a
   separate color/depth target; fake-backdrop polygons sample that target in
   screen space during the playable pass. A map carrying `PF_Mirrored` likewise
   renders the shared scene from a camera reflected across the authored BSP
   plane, then projects that target over the mirror polygons.
   Each frame the renderer rebuilds the scene's per-frame vertex fields in
   parallel `rayon` chunks, compares them with the uploaded copy, and writes
   only the changed spans to the GPU. Scene vertices live in two buffers:
   slot 0 holds fields fixed until a rebuild, and slot 1 holds the 32-byte
   per-frame fields (position, color, normal, environment-map flag), so only
   slot 1 is uploaded. Shader locations are the same as a single buffer. `openhp1-scene` poses
   animated actors in parallel and writes their vertices back in animation
   order, so results match a sequential pass.
   Destroyed or rebuilt runtime actors and particle systems return their
   scene block to a free list, and a later block of the same shape reuses
   it, so the scene mesh keeps its size. When the scene does grow, the
   renderer rebuilds its geometry but keeps its textures, scene pipelines
   and layouts. A changed actor material binding rebuilds only the
   material bind groups, unless the scene has mirrors.
11. `openhp1-viewer` presents an offscreen `Rgba8Unorm` target inside egui and
    exposes searchable actor state and diagnostics.
12. `openhp1-shell` renders the scene and its UI into the selected internal
    resolution, then presents that texture into the largest centered rectangle
    that fits the independently resizable window. Exact integer enlargement
    uses nearest sampling; other sizes use linear sampling and black
    letterbox/pillarbox bars.
13. Actors that `Canvas.DrawActor` draws (see the Canvas section of
    `docs/runtime.md`) are drawn after the frame, in layers, and composited
    among the Canvas tiles. The shell paints those tiles with egui after the
    renderer has finished. So each run of `DrawActor` calls with no tile
    between them renders into one full-frame layer (`Renderer::render_overlays`).
    The shell paints that layer at its place in the tile order.
    - A layer clears to transparent black. Each actor draws in its own pass
      against the frame's depth buffer, which it clears first for `ClearZ`
      and loads otherwise, as retail's single Z buffer does.
    - It uses the frame's camera, lighting, scene pipelines and the actor's
      ordinary-then-translucent submissions.
    - A second dynamic vertex buffer holds the drawn actors' real positions,
      because a hidden actor's copy in the scene buffer is collapsed
      (`LoadedScene::actor_render_positions` returns the saved positions).
    - The layer is resolved like the scene: Classic gamma, or Modern tone
      mapping and contrast without the whole-screen bloom, ambient
      occlusion, volumetrics and antialiasing. The scene's alpha is kept as
      coverage, and egui blends the layer as premultiplied color.
    - Opaque and masked surfaces composite exactly. A translucent or
      modulated actor surface is blended against transparent black rather
      than the frame, so it composites only approximately.
    - Wireframe draws are reported and skipped.

Actor `Fatness` pushes every mesh vertex `Fatness / 16 - 8` world units along
its normalized vertex normal, so the default 128 changes nothing. Retail
applies the push in `URender::DrawMesh` and `DrawLodMesh` to `GetFrame`'s
posed, tweened vertices after `Mesh.Scale * DrawScale`, before lighting and
projection, so the offset does not scale with `DrawScale` (HP1 `Render.dll`
decompile lines 10458-10566 and 15911-16025; HP2 `0x10b0eb10`/`0x10b0eec0`
and `0x10b10f72`/`0x10b113aa`). `DrawMesh` hands LOD meshes to
`DrawLodMesh`, so vertex, LOD and skeletal meshes all take it. OpenHP1 applies
it when it places static and posed actor vertices and lights the moved point;
a tween starts from the unfattened frame. Both the push and the lighting use
the normals each routine builds from the drawn positions: `DrawMesh` sums
padded unit face normals, and `DrawLodMesh` sums area-weighted ones with a
padded normalization (radial normals for `bMeshCurvy` are not modelled; see
[`mesh-format.md`](mesh-format.md#vertex-normals)). HP2's
`GNOME.PreBeginPlay` randomizes `Fatness` between 112 and 160, and runtime
changes rebuild the actor. `LODBias` only selects how many vertices retail's
LOD collapse keeps, which OpenHP1 does not model.

The renderer does not know package paths or export indices. It accepts decoded
CPU geometry and texture images plus a caller-provided wgpu device, queue,
encoder, texture view, format, and viewport size.

## Coordinates and camera

HP1/UE1 positions use left-handed X-forward, Y-right, Z-up coordinates. The
renderer converts these once to right-handed X-right, Y-up, negative-Z-forward
coordinates:

```text
(unreal.x, unreal.y, unreal.z) -> (unreal.y, unreal.z, -unreal.x)
```

This conversion changes handedness, so UE polygon winding is clockwise after
conversion. One-sided wgpu pipelines therefore use clockwise front faces.

The initial camera starts at the converted model-bounds center. UE1 maps are
commonly subtractive worlds carved inside solid BSP; placing an overview camera
outside the bounds only exposes an unhelpful outer hull.

Lit surfaces multiply their base texture by the reconstructed lightmap in
display space using UE1's 2x modulation. This deliberately matches UE1's
fixed-function rendering instead of applying modern linear-light sRGB math.
Authored `bDarkLight` actors subtract their masked contribution and clamp at
zero; the shipped `Render.dll` performs the same signed-light branch before
accumulation. Classic reconstruction and Modern per-fragment lighting preserve
that flag through their shared authored-light data.
Zone-zero surfaces inherit the active `LevelInfo` ambient color. Unlit and
lightmap-less surfaces bypass that multiply.

BSP texture attachments retain the native display-space order: base, macro,
light, then detail. Macro uses the fixed-function 2x modulated blend and is
always independent of the `DetailTextures` setting. Detail is disabled by
default, matching the shipped D3D configuration; when enabled it uses the
original three eye-distance bands and their quantized alpha fade. Portal
surfaces suppress detail, including `bPortal` authored on a non-null raw root
`FBspSurf.Texture`; `LevelInfo.DefaultTexture` substitution does not contribute
portal state, and that classification remains stable while `AnimCurrent`
selects attachment references. Detail-only surfaces retain the D3D base-plus-light combined
pass; only macro forces lighting into a later modulation draw. Auxiliary
textures always use smooth filtering independently of base `bNoSmooth`, and
their draws do not inherit the base texture's masked-alpha test while retaining
the base surface's one-sided or TwoSided culling. Blended surfaces finish every
auxiliary draw before the next surface, and mirrored surfaces issue them
immediately after the projected mirror base. Classic's
UNORM scene target supplies the original clamp and byte quantization after
every draw; Modern deliberately executes the same ordered draws in its
floating-point HDR target and treats macro texels as display-space modulation
coefficients rather than decoding them to linear. Surfaces without either
attachment retain the existing unclamped Modern lighting path. The FogMap
detail-suppression field is retained, but remains dormant until `BASE-003A`
produces the light-manager FogMap.

The attachment references are selected from the base texture's current
`AnimCurrent` frame on every generic-animation advance. The referenced macro
or detail object is locked directly: its own `AnimNext` chain is not followed.
A change to a field that forms a binding rebuilds the material bindings; an
opacity change alone does not. An identity or size change also derives
normalization from the newly bound texture dimensions. Macro coordinates add
the native half-texel center offset after `DrawScale`; detail coordinates do
not.

## Modern rendering

Classic rendering remains the default. `--renderer=modern` keeps the decoded
UE1 textures, materials, batching, sky, and animation path, but evaluates the
original light actors per fragment in the same display-space modulation domain
as Classic before decoding the combined overbright result into an `Rgba16Float`
target. Per-surface light lists and the original blurred one-bit masks retain
authored visibility without reusing the precomposited colored lightmaps. Zone
ambient and UE1 radius, spotlight, radial, shell, and cylinder falloff remain
authored inputs. Individual light contributions use Classic's bound, while the
accumulated 2x-modulated result remains unclamped for HDR post-processing. The
modern post pass provides:

- selectable AgX, default luminance-preserving Reinhard Equation 4 with a
  `1.25` white point that retains a short UE1 overbright shoulder, and ACES tone
  mapping;
- selectable SSAO or XeGTAO reconstructed from the scene depth buffer, with a
  full-resolution intermediate visibility texture and two edge-aware spatial
  denoise passes; AO modulates the opaque HDR scene before volumetric
  scattering, and fake-backdrop pixels are excluded so neither sky-box seams
  nor the air volume receive ambient occlusion: fake-backdrop fragments write
  zero alpha to the HDR scene, and the final denoise pass, which samples that
  scene, writes full visibility there. Blended surfaces and coronas leave
  that alpha alone, so a sprite in front of the sky does not bring the seams
  back; only `Canvas.DrawActor` layers, whose alpha is their coverage,
  blend it;
- selectable FXAA or three-pass SMAA 1x after tone mapping, with SMAA enabled
  by default;
- authored UE1 coronas drawn through the original persistent visibility cache;
- depth-clipped HDR volumetric scattering for authored UE1 fog volumes,
  visible `bCorona` sources, and textured light sprites such as candle flames;
- shadowed world-space sunlight shafts on maps that contain both a
  `SkyZoneInfo` and fake-backdrop portal surfaces;
- quarter-resolution HDR bright extraction with separable bloom blur that
  excludes ordinary sub-white texture detail; and
- sRGB output encoding followed by hue-preserving display-space contrast and
  the existing brightness adjustment after tone mapping.

Classic base textures and lightmaps remain `Rgba8Unorm`, preserving UE1's
display-space 2x modulation. Modern uses the authored masks only as visibility,
recreates that display-space response from the original lights, and then
decodes the potentially overbright result to linear HDR. Values above one
remain available to tone mapping and bloom.

The Modern lighting shader rejects lights that cannot contribute at the
current fragment before sampling their authored visibility mask. The final
composite similarly avoids AO and bloom texture reads when those effects are
disabled; enabled paths keep the same sampling and arithmetic order.

Modern-only HDR, sampleable-depth, post-processing, bloom, AO, and
volumetric resources are created only for `RendererMode::Modern`. Each unique
eligible light draws one projected sphere. Authored UE1 volumes use UE1's
analytic fog-sphere density integral; visible corona and textured light sources
use a compact, low-energy inverse-square profile concentrated near the source.
Textured sources use the sprite's chroma and a smaller profile so multi-flame
fixtures do not stack into a white fog volume.
Invisible fill lights used only to shape baked illumination do not become
visible fog orbs.
Legacy corona sprites remain enabled alongside optional Modern volumetrics,
matching the original renderer's independent sprite and volume paths.
When volumetric lighting is disabled, scene updates and frame preparation skip
the unused volumetric renderer entirely; changing the setting rebuilds the
renderer. When it is enabled, sprite-derived light colors are cached per unique
source texture and recomputed only when `update_textures` reports that texture
as changed. Animated geometry therefore does not repeatedly scan unchanged
sprite pixels.
Scene depth terminates the ray, and the result enters the HDR scene before bloom
and tone mapping. Unshadowed fallback volumes retain the analytic integral;
shadowed sources use a bounded march. The classic scene shader, uniform layout,
target format, depth usage, draw order, and display-gamma path remain unchanged.

Point-shadow cube faces persist across frames. A slot is redrawn only when its
selected source position or radius changes, or when an exactly changed opaque
shadow-caster triangle overlaps that light's cube. Camera motion can change the
selected slot but does not otherwise invalidate a point shadow. Changed caster
bounds include both the old and new triangle positions, so moving geometry
cannot leave stale depth behind.

After shadow generation and froxel compute complete, froxel composite,
directional shafts and local volumes draw in that order inside one additive HDR
render pass. None samples the updated HDR attachment, so the merge preserves
the previous draw order while avoiding intermediate attachment stores and
loads on tile-based GPUs.

Directional shafts use a renderer-owned four-layer shadow map over opaque scene
geometry and a camera-aligned `rgba16float` froxel volume. At the normal
1024x768 internal resolution the volume is 128x96x64, with exponential depth
slices from the camera near plane to the shaft distance. Each froxel evaluates
the visible window portals, their stained-glass transmission masks, and the
matching directional shadow layer. Because the original maps provide no sun,
the renderer uses a shallow synthetic indoor-sun direction and reflects it
inward for windows on opposing walls; its horizontal travel remains greater
than its downward travel so high windows illuminate across the room rather than
falling directly into the nearby floor. It samples a two-octave world-space
density field and integrates single scattering front-to-back with Beer-Lambert
transmittance, a moderate Henyey-Greenstein phase function, and fixed high
scattering albedo. The completed 3D volume is trilinearly sampled at scene depth
and added to the HDR scene.

The source triangles only bound light injection; Composite and Scattering modes
never render their extruded faces. Every triangle retains full source strength
so the complete authored window surface emits, while each froxel back-projects
to the source UV and samples the original stained-glass RGB beside the derived
transmission mask. The triangle's authored lightmap hue then tints that spatial
color, so neutral glass inherits the blue or red visible on the lit window
without reducing multicolor glass to one averaged color. This keeps multicolor windows spatially distinct, anchors
haze in the room as the camera moves, lets nearer air attenuate farther
scattering, and removes the camera-facing translucent-prism appearance. See
[`research/window-volumetric-lighting.md`](research/window-volumetric-lighting.md)
for the production-engine comparison and staged design.
A game frontend can turn these synthetic window and sky shafts off
(`Frontend::WINDOW_SHAFTS`, applied through `Renderer::set_window_shafts`).
HP2 does, because it authors its own shafts as translucent `LightRay` actors
that every renderer draws as retail's cards; see
[`hp2-light-shafts.md`](hp2-light-shafts.md).

In the composite view, each window's affine texture mapping is also projected
across the complete authored surface rather than clipped to its individual BSP
triangles, then adds a low-energy, one-sided, shadowed window-shaped footprint
to the HDR scene.
The aperture mask and transmitted RGB are prefiltered with a 13-tap separable
tent kernel, retaining fractional transmission while diffusing fine painted
detail into broader stained-glass color fields. A nine-tap mask filter then
grows from 1.5 to 8 texels with distance from the window. A nine-tap shadow
filter grows from 2 to 12 shadow texels, while the surface-cookie boundary fades
from 3 to 12 screen pixels. This approximates the softer transmission and
penumbra produced by stained glass without exposing BSP triangle edges.
Fake-backdrop surfaces are authored sky openings. The fixed shipped
maps do not mark indoor stained-glass windows, so the scene loader also marks
surface textures whose qualified name contains a `Window`, `Windows`,
`Window Frame`, or `Window Frames` group, or whose object name contains
`window` case-insensitively. Textures in the `HP_Outside` package are excluded
from automatic window classification, while every texture in the
`Hub2_Greenhouse` package is excluded from volumetric lighting; all remain
available to inspection tools.
Classified window textures feed a renderer-owned 128-pixel RGBA aperture array
built at runtime from the original RGB and derived transmission. When a matching
mask exists under `window_masks/`, the scene loader embeds and supplies that
authored grayscale transmission. Other windows
retain the luminance fallback, which flood-fills border-connected wall and keeps
mid-luminance glass inside the painted frame. The shaft march projects each
sample back through the opening's authored texture coordinates and samples its
color from the original texture, so painted mullions split and tint the light
without shipping the original pixels. Fake-backdrop sky openings use a fully
transmissive mask.
Only source triangles whose light volumes intersect the camera frustum are
injected, capped at the 128 nearest triangles. Opaque walls and props shadow the
resulting volume.
The accumulation is forward-weighted along the light-to-camera path and uses
additive HDR scattering with no scene-wide extinction, retaining values for
bloom and tone mapping without tinting the whole room.
When volumetric lighting is disabled, Modern does not construct or resize its
shadow, froxel, or scattering resources and skips all scene updates, frame
preparation, compute, and draw work for the effect.
Window shafts and local volumetric sources share a slowly drifting world-space
density field with configurable haze cells. Window shafts also carry
sparse world-space motes inside their authored prisms. Their soft, mostly tiny
elliptical profiles vary in size and brightness and drift locally rather than
streaming down the shaft. Scene depth and the sun shadow map clip them to the
lit volume. Both layers pause with the rest of the scene.

The map viewer exposes live window-shaft intensity, downward tilt, saturation,
anisotropy, and surface-projection strength plus dust size, density, opacity,
and drift controls,
plus haze field size, density, opacity, and speed. These are temporary tuning
controls and do not change `OpenHP1.ini`. Its volumetric view selector can show
the normal composite, scattering alone on black, the projected window mask,
directional shadow visibility, or local-light shadow visibility. Visibility
views use green for light-visible samples and red for blocked samples, while the
mask view uses white for transmission. Local visibility isolates the nearest
shadowed local light so overlapping authored ranges do not add into yellow;
moving the camera near another source selects it. Window shafts default to
intensity `1.0`, downward tilt `20 degrees`, saturation `1.5`, anisotropy `0.4`,
and surface projection `0.005`. The shared defaults are dust size `2 px`,
density `128`, opacity `0.5`, and drift `20.0`; haze size `30 units`, density
`2.0`, opacity `1.0`, and speed `25 units/s`.

Local volumetric sources outside the shadow budget retain their compact HDR
halos. Up to twenty nearest visible emitters or explicitly authored fog lights
use their authored UE1 lighting radius capped to a 300-unit fog extent, receive
renderer-owned cube shadow maps, and use a bounded 32-sample
world-space scattering march, forward-weighted along the light-to-camera path.
Visible fixture colors retain half their source saturation, and their radial
density uses a softened core with a smooth edge fade instead of a hard bright
sphere.
Near a local source, bright textured fixture triangles transmit while darker
triangles remain two-sided shadow casters, so a lamp's panes shape the volume
and its metal frame splits it into rays. Geometry farther from the source stays
fully opaque regardless of its texture.
Nearby emitters belonging to one physical fixture share at most three shadowed
samples. Three-emitter corona lanterns retain their authored output. Sprite-only
candles instead use a compact 50-unit fog extent and one-third emitter energy
per flame, with each fixture capped at one emitter's total energy. Dense
multi-candle chandeliers cannot consume the entire shadow budget or add the same
fixture's haze dozens of times; they use a 150-unit fog extent.
This budget keeps candles and chandeliers responsive without turning invisible
level-lighting helpers into disembodied fog or rendering a shadow cube for every
light in a room.

Each directional shadow projection is snapped to shadow-map texels so subtle
shafts do not crawl when the camera moves. Directional rays are bounded by
opening prisms. Local rays integrate only samples visible from their light;
lights selected for cube shadow maps are removed from the unshadowed fallback
pass so geometry leaves genuinely dark air behind it. Lights beyond the fixed
shadow budget retain the compact fallback. The cube-shadow allocator ranks
frustum-intersecting fixtures with a clear BSP line to the camera first, then
by projected screen influence, so nearby lights behind walls do not displace a
larger visible beam. Obstructed fixtures remain eligible when budget remains.
Directional opening prisms are tested against the opaque camera depth every
frame; two consecutive hidden results remove a prism from the portal and
direction budgets, while every hidden prism continues to be queried and a
camera inside the prism always keeps it visible. Local corpus inspection confirms
`Lev_Tut1`, `Lev_Tut2`, and `Lev_Tut3` contain classified window apertures,
while `Lev3_Dungeon` contains none; `Furnacewindow` in `Lev3_DungeonB` is
explicitly excluded.

SSAO uses a stable 16-sample screen-space kernel instead of rotating that
kernel independently at every pixel. XeGTAO uses a five-level positive
view-depth pyramid, depth-derived normals, three horizon slices with three
steps per side, fixed spatial noise, and the same denoiser. Temporal
reprojection is intentionally not part of either path. Both methods remain
screen-space effects: an occluder that has left the depth buffer cannot keep
contributing AO even when the receiving surface remains visible.

FXAA uses a single fullscreen pass. SMAA uses separate color-edge detection,
blend-weight, and neighborhood-blending shaders with the reference area and
search lookup textures. Both operate on the final display-encoded image; SMAA
uses its medium preset without temporal or multisample accumulation.

Shader sources live under `src/shaders`. The shared scene shader stays outside
the `modern` directory because Classic and Modern use the same scene/material
path. Focused Modern WGSL fragments are concatenated into complete shader
modules in Rust because WGSL has no source-include directive.

The viewer exposes these choices in its sidebar, keeps independent Classic and
per-tone-mapper Modern display values, and provides a Modern-only contrast
control. The game and viewer default to brightness/contrast `0.66/1.05` for
Reinhard, `0.64/0.75` for ACES, and `0.6/0.9` for AgX. Classic retains
brightness `0.5` and neutral contrast. Reinhard is the default tone mapper.
Renderer mode, tone mapper, ambient occlusion, and anti-aliasing are also
available on the command line:

```sh
cargo run --release -p openhp1-viewer -- \
  res/Maps/Lev5_Chess.unr \
  --renderer=modern \
  --tone-mapper=agx \
  --ambient-occlusion=ssao \
  --anti-aliasing=smaa
```

`--tone-mapper` accepts `agx`, `reinhard` (or `classic`), and `aces`.
`--ambient-occlusion` accepts `off`, `ssao`, and `xegtao` (or `gtao`). These
settings have no effect on the classic renderer. `--anti-aliasing` accepts
`off`, `fxaa`, and `smaa`. `--crt` enables the Classic-only PC CRT effect.

The in-game Graphics Settings page edits the same `RendererSettings` used by
the viewer and command line. Its Classic-only 16-bit option keeps the actual
wgpu targets at 32-bit and quantizes the final composed frame to RGB565 in the
presentation shader; it is an output emulation rather than a claim that every
texture and blend operation ran through a historical 16-bit framebuffer.

Classic also offers an off-by-default PC CRT presentation effect. It keeps the
original framebuffer sharp, adds a resolution-scaled bright-light halation
blur, and applies fine one-pixel raster modulation, a weak three-column
aperture grille, slight barrel curvature, and a mild edge vignette. It models a
late-1990s/early-2000s VGA monitor rather than a 240p television: there is no
interlacing, composite noise, chroma offset, or NTSC color bleed. The effect is
an original OpenHP1 implementation of those physical display characteristics,
not a source port of a RetroArch shader.

Modern BSP lighting follows runtime light brightness, position, and spotlight
rotation changes through `RenderScene`; the volumetric instances follow those
same runtime changes. Mesh actors are lit as described in
[Actor lighting and shadows](#actor-lighting-and-shadows).
The volumetric pass is camera-depth-aware and sunlight shafts use
direction-specific shadow maps. A bounded set of nearby local lights uses cube
shadow maps over the same opaque scene geometry, including BSP and actor meshes.
Diffuse GI, DDGI volumes, specular materials, and reflection probes are not yet
implemented. Future GI and
reflection captures should remain
renderer-owned resources built from `RenderScene`; package references and BSP
serialization details must not cross into the renderer.

### Actor lighting and shadows

These are Modern enhancements, not original behavior. Each has its own setting,
and Classic uses neither.

With `ActorPixelLighting`, Modern evaluates `FLightManager::LightAndFog` for
every pixel of a lit mesh actor instead of every vertex. The inputs are the
ones the vertex path uses: the scene keeps each actor's last gathered lights,
fades, ambient, specular terms and eye in `RenderScene::actor_lighting`, and
the lighting bind group carries them in fixed slots of eight lights per actor.
Pixel-lit vertices keep their mesh normal's own length, which the shader restores
after interpolation. Two-sided meshes such as HP2's robes leave near-zero
normals where opposite faces cancel (see [mesh-format.md](mesh-format.md)), and
normalizing those lights the cloth in blotches.
Unlit and environment-mapped materials, sprites, particles and
`Canvas.DrawActor` actors keep their vertex colours. So does any actor the scene
has not gathered yet, which includes everything in a viewer that never calls
`LoadedScene::light_actors`.

With `ActorShadows`, up to eight lights cast shadows of actors onto BSP and
mover surfaces:

- The authored visibility masks already hold the static world's shadows, so the
  cube maps contain only lit mesh actors. Moving brushes, unlit actors, and
  translucent, faded or hidden ones do not cast.
- Candidate lights are those the light manager kept for each actor, which have
  already passed its line check. They are ranked by their strength at the actor
  and its distance from the camera. A light fades over a quarter second as it
  gains or loses its slot, and slots survive geometry rebuilds.
- A light within 16 units of an actor's bounds is treated as part of it, so a
  torch does not block its own light. An actor also never blocks a light it
  emits.
- A light's shadow scales only that light's contribution. Actors do not yet
  receive these shadows.

wgpu's first texture row is the top of the view. The cube-face up vectors
commonly listed for OpenGL therefore need a vertical flip, which
`actor_shadow.rs` applies and tests with off-axis directions.

### Global illumination

`GlobalIllumination` is a Modern enhancement without original counterpart. It
adds the diffuse light the static world reflects to BSP, movers and lit mesh
actors. Classic does not use it.

- **Probes.** A grid covers the world's bounds, at least 96 units apart and
  wider where a level would need more than 16,384 probes. Only points inside an
  open BSP leaf hold a probe.
- **Bake.** Once per level each probe traces 144 rays through the opaque world
  triangles, which precede actor triangles in the mesh. A hit resolves to a
  patch: two by two light-map texels of one surface, with its average texture
  colour. The rays also fill an octahedral map of the mean and deviation of
  distances. Movers, translucent surfaces and actors do not block rays, and
  backdrops reflect nothing.
- **Light.** `RenderScene::lightmaps` stays current while Modern draws, with
  light animation and dynamic lights included, so a patch reads its light there
  and follows `take_changed_lightmaps`. A patch also reflects its nearest
  probe's light, which gives further bounces.
- **Refresh.** An eighth of the probes is gathered on the CPU per frame and
  eases over about 0.15 seconds. Once a full round changes nothing, no work
  happens until a light map changes.
- **Shading.** The scene shader blends the eight surrounding probes, weighted
  by distance, by whether they lie in front of the surface, and by a Chebyshev
  test on their distance maps, which keeps light from leaking through walls.
  The result scales the linear surface colour and is added after the
  display-space UE1 lighting is made linear. The macro and detail light pass
  adds it in its own modulating form.

The bake is kept across scene and geometry reloads and settings changes,
recognised by a fingerprint of the static world. Only another level or turning
the setting on bakes again.

### Window light

`WindowLight` is a Modern enhancement without original counterpart. Windows glow
and cast their picture into the room. It is independent of
`VolumetricLighting`, which draws beams in the air.

- **Windows.** Any static surface whose material is a `volumetric_source`, except
  backdrops, is a window. Pieces the BSP cut from one window are joined again
  where they continue the same texture. A scene without transmission masks has no
  window light, which leaves HP2 to its authored `LightRay` cards.
- **Masks.** Only what a mask marks as glass glows. Every window texture of the
  shipped HP1 levels has a mask in `window_masks/`; textures without glass have
  an empty one. The brightness fallback for textures without a mask can take
  sunlit stone for glass, which shows as a bright rectangle around the window.
  Pictures repeat, so samples stay half a texel inside the window; otherwise
  glass at one edge would show as a thin line at the opposite one.
  A mask needs only the outline of each opening. Light is multiplied by the
  window's picture, so dark lead lines block it without being masked. Colour
  rules lose panes whose glass resembles the stone; outline those instead.
- **Colour.** The average of a window's light map sets its light, because the
  level designers lit each window with the colour it should shine in. Clear glass
  casts that colour. Painted glass casts its paint's colours in white light.
- **Direction.** The original gives none. All windows cast straight ahead and 40
  degrees down, an artistic choice that puts the entrance hall's crest on the
  lower stairs.
- **Bake.** Once per level the CPU traces 64 by 64 rays from each window through
  the static world and stores where they stop. It also lists the windows that
  reach each cell of a world grid, up to four, preferring those that fill most of
  the cell. Movers and actors receive window light but do not block it yet.
- **Shading.** The scene shader looks up its cell, projects the pixel back onto
  those windows, and samples the picture blurred in proportion to distance. The
  result is linear light added beside the bounced light, so it scales the surface
  colour. The glass itself adds light by its mask.
- **Bounce.** Probe patches add the same light, computed on the CPU from coarse
  pictures. Changing `WindowLight` relights the probes without tracing again.

### Godrays

`Godrays` is a Modern enhancement without original counterpart. It shows the
light of `WindowLight` in the air and needs that setting. While it is on, the
window shafts of `VolumetricLighting` stay off.

- **Boxes.** A window's light fills a box slanted along the light, as long as the
  longest of its traced distances. Boxes outside the view are skipped.
- **March.** The boxes draw additively at half resolution, far sides only, so
  they also show from inside. Window coordinates are linear along a view ray, so
  the part inside the box is exact and ten samples cover only that part. Each
  sample reads the blurred window picture and the traced distances, which stop
  the beam at walls. Light between bright panes is reduced so that shafts stand
  out instead of filling the room with haze.
- **Resolve.** A full-size pass averages four by four samples, which removes the
  dither, and leaves out samples at other depths, which keeps outlines sharp. It
  caps overlapping beams and adds the result after ambient occlusion and before
  bloom.

Actors and movers do not block beams, and mirrors do not show them.

### Dust

`Dust` is a Modern enhancement without original counterpart. Fine motes drift
through the air of levels with windows. It needs `WindowLight`, but not
`Godrays`.

- **Motes.** The vertex shader computes 8,192 motes from their number and the
  renderer's time, so nothing is simulated or stored. They fill a box of 900
  units around the camera and wrap around its sides, but keep their place in the
  world as the camera moves. They fade out before the sides and close to the
  camera. A mote smaller than a pixel keeps a steady size and gets dimmer, which
  avoids flicker.
- **Windows.** A mote reads the same window pictures and traced distances as the
  beams, so it takes the colour of the pane that lights it.
- **Lamps.** Up to 32 lights within reach also light the motes, with their
  current colour and brightness, mostly close to the light. `lamp_reach.rs`
  traces 256 directions around each static light once per level, which stops
  lamps from lighting dust through walls. Moving lights have no such map.
  `bSpecialLit` and dark lights are left out.
- **Drawing.** Motes draw additively after the beams and before bloom, hidden by
  the depth buffer. Unlit motes draw nothing.

Actors and movers do not shade dust, and mirrors do not show it.

### Lamp glow

`LampGlow` is a Modern enhancement without original counterpart. It shows a soft
halo around flames and lamps. While it is on, `VolumetricLighting` keeps its
authored fog volumes but shows no haze around flames and lamps.

- **Lamps.** Only static lights that the level shows glow: those with a visible
  sprite or a textured corona. HP1 marks its candles and torches this way, often
  with a `LightBrightness` of zero because separate invisible lights do the
  lighting, so brightness cannot decide what glows. HP2 marks almost none.
  Flames within 90 units share one glow, so a chandelier does not turn into a
  bright cloud.
- **Colour.** The average colour of the sprite's picture, or the corona's colour,
  moved slightly towards red. A light with brightness also passes on half of its
  flicker or pulse.
- **Drawing.** Each glow is a ball whose light thins out as (1 - r²)², with a
  smaller, brighter ball inside. Its sum along a view ray, up to the surface
  behind it, has an exact formula, so the glow needs no samples or noise and
  never cuts surfaces with a hard line. `lamp_reach.rs` keeps it from showing
  through walls. Glows draw additively after the beams and before the dust.

Movers do not block glows, and mirrors do not show them.

## Verified maps

`Quid_RavenA.unr` was visually verified on macOS through eframe's Metal-backed
wgpu renderer. It decodes to 1,120 points, 756 BSP nodes, 463 surfaces, and
1,955 triangles.

The base-texture path was visually verified with `Lev5_Chess.unr`: all 961 BSP
surfaces resolved to 15 unique decoded textures and rendered with their UE1
coordinates.

The translucent and modulated paths were visually verified on
`Lev2_HogFront.unr`, including overlapping fountain sheets and basins using
`WetWater`.

Run a map from the repository root:

```sh
cargo run -p openhp1-viewer -- res/Maps/Lev5_Chess.unr
```

The viewer accepts one map path followed by renderer options. Without a map
path, it uses the Quidditch map above.

## Known omissions

The renderer supports opaque, masked, translucent, modulated, and HP1
actor-opacity base textures. Translucent and modulated BSP surfaces use the original blend
equations, depth-test without writing depth, and are sorted by surface center
for each frame. UE1 precedence makes translucent win when both blend flags are
present and clears the alpha test only for translucent surfaces.

Actors with `Opacity < 1` use HP1's native `SrcAlpha` / `OneMinusSrcAlpha`
blend, clear masking, and join the same depth-tested, non-writing sorted pass.

A BSP surface whose raw texture reference is null draws with the active
`LevelInfo.DefaultTexture` (HP1 `Level+0x454`, HP2 `Level+0x4b0` at
`Render.dll` `0x10b25328`). Mover polygons follow the same rule, because the
moving-brush tracker copies each polygon's texture pointer into the world
surface it adds (HP2 `Engine.dll` `0x10395fc7`). Adv11aCorridor's pipe lid
`Mover9` relies on it: its center polygons have no texture.

HP2 Lumos surfaces are world BSP surfaces with both `PF_Modulated` (`0x40`)
and HP2's Lumos bit (`0x800000`, UE1's `PF_HighShadowDetail`). HP2's
`D3DDrv` `SetBlending` (`0x10009315`) tests both bits before any other blend
flag and selects `INVSRCALPHA`/`SRCALPHA`, so the source alpha is the
fraction of the destination that stays visible. Stage-0 alpha is texture
alpha times the diffuse alpha that `Render.dll` passes to
`DrawComplexSurface`. The scene supplies that alpha per BSP node through
`RenderScene::vertex_opacities`; [`hp2-compatibility.md`](hp2-compatibility.md)
describes how it is chosen. Surfaces that start visible use the depth-writing
`InverseAlphaOccluding` mode. Surfaces with `0x200000` (UE1's `PF_Gouraud`),
which start invisible, use `InverseAlpha` without depth writes. Retail writes
depth for a visible-start surface only while its alpha is 0, so once a revealed
surface fades open, OpenHP1 still writes its depth. Only translucent geometry
drawn behind it later is affected. Retail fades each node by the nearest
vertex of its clipped facet; OpenHP1 uses the node's unclipped vertices. HP1's
`Render.dll` has no such path, and no HP1 map has both bits on a surface.

Masked P8 textures discard palette index zero. A masked surface that is also
translucent has no alpha test, but its index-zero texels still vanish:
`D3DDrv` converts the palette with the flags the surface was submitted with,
before `SetBlending` drops `PF_Masked`, and sets entry zero to zero when the bit
is set (HP2 `0x100024d4`, HP1 `FUN_10002490`), so the additive blend adds
nothing there. `clears_palette_index_zero` in `openhp1-scene` makes that
choice separately from the material's `masked` flag. The webs in HP2's
`Adv9Aragog` need it: their colour key is pure red. Invisible surfaces are omitted,
and only surfaces or textures marked two-sided disable backface culling.
When a map has fake backdrops, the renderer first draws the same BSP from the
map's fixed `SkyZoneInfo` viewpoint into a separate target. The playable pass
then composites that image only over depth-tested fake-backdrop polygons.
Backdrop depth prevents geometry outside the visible zone from leaking through
until full BSP visibility traversal exists.

`PF_Mirrored` (`0x08000000`) marks a planar reflection rather than an ordinary
opaque wall. As in UE1, the effective surface flags combine the BSP surface's
flags with its texture flags; a texture whose serialized `bMirrored` property
is set therefore creates a mirror even when the BSP surface itself does not
carry `PF_Mirrored`.
Original maps contain both world-BSP and mover-brush mirrors, and a single map
can contain multiple reflection planes. Surface ownership and each reflection
plane come from the authored triangle surface index and triangle geometry;
shared vertex metadata can describe an adjacent plane. OpenHP1 gives every
authored mirror surface its own reflected camera and render target in both
renderer modes. The reflected pass clips world and actor fragments to the
viewer's side of the authored plane, matching the half-space retained by UE1's
mirror-portal BSP traversal. Geometry physically behind a mirror therefore
cannot cover or leak into its reflection.

`PF_Portal` (`0x04000000`) surfaces whose BSP zone is owned by a
`WarpZoneInfo` use that actor's serialized `WarpCoords` and live
`OtherSideActor` connection. The renderer applies UE1's source-unwarp then
destination-warp camera transform, clips the destination scene at the warped
portal plane, and projects the result behind the authored portal polygons
before opaque overlays. Portal recursion preserves the authored BSP side: a
warp is active only when the opposite zone is owned by its `WarpZoneInfo`.
`PF_Mirrored` and `PF_Portal` surfaces may interleave, so the Erised path renders
warp, reflection, then warp rather than following `OtherSideActor` links as an
unconditional chain. The three-traversal limit matches HP1's shipped
`Render.dll`. Until OpenHP1 implements UE1's scanline portal-span traversal,
the nearest nested surface intersecting the portal view's center ray selects
that single recursive branch.

Surfaces carrying UE1's `PF_Unlit` flag bypass lightmap multiplication. This
matters for sky-box cube faces.

Base textures use every authored mip with linear min/mag filtering, point mip
selection, and the shipped D3D `-0.5` LOD bias; `bNoSmooth` changes only
min/mag to point. The renderer does not cull by zones. The main pass
skips actors whose current vertex bounds lie wholly outside the view
frustum, with a one-unit margin, so it never drops a covered pixel. The
original decides actor visibility through `OccludeBsp`, which is not
modelled yet. The sky-zone pass culls the same way with its own camera.
Portal, mirror and reflection passes draw every actor. Visible
vertex- and skeletal-mesh actors are decoded, lit, rendered, and can play
serialized or runtime-selected animation sequences. Their transforms use
HP1's upward-positive pitch, so their visual forward axis matches runtime
`GetAxes` movement. Mesh placement follows UE1's
`(Location + PrePivot + MeshAdjust) * Rotation * DrawScale * meshToObject`
transform. `meshToObject` retains the mesh's authored origin, scale, and
rotation. HP1's skeletal `MeshAdjust` aligns the visual and collision bottoms
when `bAlignBottom` and `bCollideWorld` are enabled, `Physics` is not
`PHYS_None`, and `CollideType` is not `CT_Shape`; other actors keep their
authored placement. The shipped `Engine.dll` reads the actor byte at offset
`0x30` for this condition, and `AActor::setPhysics` writes that same byte. Its
vertical adjustment is
`(Mesh.Origin.Z - Mesh.BoundingBox.Min.Z) * Mesh.Scale.Z * DrawScale -
CollisionHeight - 2.5`, matching the shipped `Engine.dll`. The engine reads the
live `CollisionHeight` each frame: HP2's `USkeletalMesh::GetMeshCoords`
(`0x10429acb`) loads it from actor `+0x1f8`, the field
`AActor::SetCollisionSize` writes (`0x10380912`). The runtime therefore reports
every `CollisionHeight` change, and the scene rebuilds the alignment.
HP2's `harry.MountFinish` halves the collision size and lowers `PrePivot.Z` by
the new height. The live alignment then raises the mesh by the same amount,
so Harry stays drawn at his feet instead of sinking into the ledge. Mover geometry comes
from the brush model's `Polys` export and follows UE1's
`Location * Rotation * MainScale * -PrePivot` transform; runtime mover rotation
therefore pivots around `Location`. A `MainScale` transform with negative
determinant also reverses the generated triangle winding so mirrored brushes
retain their authored front faces and normals. Mover polygons are lit from the
brush model's own baked light maps, not from actor vertex lighting. The
`Engine.dll` moving-brush tracker (HP2 `0x10395c50`, HP1 `0x1038d86e`) adds
each brush polygon to the level BSP as a dynamic surface. That surface's
`iLightMap` is the polygon's `iBrushPoly`. `FPoly::Transform` (HP2
`0x1039f190`) moves `Base` with the point transform and `TextureU`, `TextureV`,
and `Normal` with the vector transform, so texture and light map coordinates
keep their brush-local values under any `MainScale`. `Render.dll` (HP2
`0x10b07526`, HP1 `0x10b07996`) asks `SurfIsDynamic` and then reads that light
map from `Actor->Brush` (HP2 `+0x188`, HP1 `+0x168`) instead of the level
model. The scene relights each polygon's
`Brush.LightMaps[iBrushPoly]` through the same reconstruction as BSP light maps,
using its world-space frame. `Render.dll` takes the ambient from the zone of the
surface being drawn; the scene approximates that zone with the one in front of
the polygon's centre. It then
appends the images after the level model's light maps. A mover that exactly
covers a BSP face, such as Adv1Willow's Lumos wall `Mover38`, therefore matches
its lighting. Movers with `bDynamicLightMover` (`Mover+0x38` bit 5, actor
`+0x340`, set in HP2's Adv7SlythComRoom and Grandstaircase_hub) take another
`Render.dll` branch (HP2 `0x10b075e2`, HP1 decompile lines 20985-21004). It
still lights `Brush.LightMaps[iBrushPoly]`, but takes its lights from the
world lights permeating the actor's leaf (`Region.iLeaf`, HP2 `+0xb8`, HP1
`+0xa4`; none when it is -1) instead of the baked list. It keeps a light only
when its `Location` lies in front of the surface, `(Location - Base) .
Normal > 0` against the surface coordinates, and its `bSpecialLit` matches
the mover's (HP2 `+0x214`, HP1 `+0x1f0` bit 0). These lights have no shadow
bits, so their visibility map is filled with `0x7f` (HP1 `0x10b02970`), as
for dynamic lights. The scene finds the leaf at the mover's `Location`, which
matches the `Region` the shipped movers serialize. Faces with no permeating
light in front of them keep only the zone ambient; Adv7SlythComRoom's
puzzle-wall faces towards Harry's start get none, because its zone uses the
level's zero ambient. Classic lights such a mover again from its new leaf and
frame whenever it moves or turns. Modern keeps the list built at load, and
dynamic lights still reach a mover outside every leaf, which retail skips.
`Render.dll` caches an ordinary mover's light map by model, light map and
zone only: the baked-list path clears the actor before the cache lookup
(HP1 `R:20966`), so the `Location`/`Rotation`/leaf comparison at
`0x10b08a9b` applies only to `bDynamicLightMover`. A moving mover therefore
keeps its cached static image, and Classic does too. The dynamic lights
merged on top each frame use the polygon's current world frame, so Classic
moves each mover light map's frame with its mover and re-adds the dynamic
lights there (`LoadedScene::refresh_mover_lightmaps`). A rebuild for another
reason, such as an animated or changed light, lights the static image at the
current frame. Modern lights mover texels at their current world positions
every frame, which differs from the cached static image once a mover has
moved.

`Engine.dll`'s moving-brush tracker (HP1 `UnDynBsp.cpp`) inserts the polygons
of every non-static brush actor into the level BSP and does so again whenever
the brush's `Location` or `Rotation` differs from the placement it saved
(`0x1038c260`). `FilterPoly` (`0x1038dd10`) walks each polygon from node 0
with `FPoly::SplitWithPlaneFast`'s 0.25-unit tolerance, drops the parts that
end in solid space, and remembers the last same-facing coplanar node it
passed. `AddPolyFragment` (`0x1038d750`) appends such a fragment to the end of
that node's `iPlane` chain. `Render.dll` draws a chain in order through its
span buffer (`LAB_10b24d1b`), so a fully covered fragment is marked
`NF_PolyOccluded` and skipped, and the world surface shows. The scene runs the
same filter (`openhp1_map::filter_brush_polygon`) at load and whenever a
tracked brush moves, and marks such a polygon's surface
`behind_coplanar_world`. The scene shader pushes those polygons back by eight
steps of normalized depth, so they lose every depth tie to the world surface
on their plane. This removes the depth fighting of, for example, the floor
patch of `Adv7SlythComRoom`'s turning room on the doorway floor, whose baked
light map is black. Polygon parts in solid space are still drawn, but world
surfaces hide them. Nodes added by other movers and the tracker's
`PrecomputeSphereFilter` pruning are not modelled, and a fragment drawn
before later coplanar world nodes in BSP order would show in retail where
only those nodes cover it.
Mesh actors instead pivot around
their `Location + PrePivot` origin. Sprite actors use texture-sized quads
aligned to the active UE1 view axes. `DT_Sprite` (1) draws as a sprite;
`DT_RopeSprite` (4), like 5 and 6, draws nothing, because both games' setup
helper accepts only draw types 1, 2, 7 and 8 (HP1 `0x10b30c70`, HP2
`0x10b31320`). Retail also draws `DT_SpriteAnimOnce` (7) as a sprite with a
`LifeSpan`-chosen frame (HP1 `0x10b32a33`, HP2 `0x10b330c1`), but no shipped
class or map actor uses it, so it is not implemented and is diagnosed. Both games' `Render.dll` sprite setup
(HP1 `0x10b30ec4`, HP2 `0x10b3155f`) projects a sprite from its real location
but depth-tests it at its view distance minus `SpriteProjForward`. That is actor
`+0x190` in HP1 and `+0x1b4` in HP2, and it defaults to 32 in both games' `Actor`.
The scene scales each quad toward the eye by that amount. Its screen footprint
stays the same, and sprites such as HP2's spell gesture glyphs draw in front
of the target mesh they overlap. Retail has no rule for editor
viewport icons such as `S_Trigger`: `SetupDynamics` skips `bHidden` actors, and
every other `DT_Sprite` with a texture is drawn, lights included. Icons stay out
of the game because their actors are `bHidden`, or because a script clears
`DrawType`, as `TriggerLight.BeginPlay` does. A static viewer that runs no
scripts therefore shows `TriggerLight` icons. The scene builds a hidden sprite's
quad when the actor is first shown, and only a shown light sprite gives its
light a source texture. Particle actors use their live `ParticleFX` emitter state. In modern
Both modes use one 32-entry corona cache populated from the camera leaf's
serialized static chain and eligible dynamic light links. Actor-to-camera BSP
line traces admit the center point; visible entries ramp up and occluded entries
fade out at three visibility units per second. Coronas use their authored
`Skin`, `DrawScale`, hue, and saturation. Modern converts that color to linear
like every other translucent and adds no gain. An earlier fixed 4x gain
lifted the faint outer plateau of skins such as HP2's `CandleF` until the halo
looked much larger than Classic's. Corona size is UE1's fixed
`0.8 * DrawScale` viewport-width fraction (HP2 `Render.dll`
`0x10b26508`-`0x10b26bb6`, factor at `0x10b39fdc`), so a halo does not shrink
with distance. The post-world quad does not depth-test after the center trace
succeeds: retail calls `UCanvas::DrawIcon` with `Z = 1.0`, which HP2's
`D3DDrv.dll` `DrawTile` (`0x100060c0`) maps to depth zero, the near plane. A
visible lantern's halo therefore overlaps nearer walls in retail too. The
center trace uses `ULevel::SingleLineCheck` flags 6 in retail
(HP1 `Render.dll` `0x10b26f10`): flag 4 is the level BSP and flag 2 selects
`AMover` (HP1 `Engine.dll` `0x103ac0cc`). The scene therefore also traces the
brush of every `bCollideActors` mover at its current placement, so a moving
staircase hides the coronas behind it. The check has no extent, so a
mover's brush is walked through its BSP nodes in the mover's own coordinates,
as `UModel::LineCheck` does (HP2 `Engine.dll` `0x10438392`), not through its
collision hulls. Runtime `SetCollision` changes are not
yet reflected in that mover set.
Water-backed `WetTexture` exports animate independently of actor scripts.
Automatically panned BSP surfaces select `Node.Zone0` or `Node.Zone1` from the
render-pass camera side of the node plane and use that actor's `TexUPanSpeed`
and `TexVPanSpeed`. Positive node-plane space selects `Zone1`; non-positive
space selects `Zone0`.
A missing zone actor falls back to `Level.Actors(0)`, the active `LevelInfo`.
See [the original-engine evidence](texture-panning-engine-evidence.md).
`FireTexture` previews and time-varying light effects remain static.
`WaveTexture` is also missing; its exact shared Water kernel is tracked under
`BASE-009C`, with no shipped gameplay representative.
Unsupported texture classes use a magenta checkerboard.

Sky rendering clips at the fake-backdrop polygons rather than reproducing
UE1's scanline BSP portal-span clipper. Full BSP zone/visibility traversal can
replace that rasterized equivalent when it is needed for broader engine
compatibility.
