# HP2 light shafts

This note records how the original Harry Potter and the Chamber of Secrets
(HP2) fakes volumetric light shafts, how OpenHP1 currently draws them, and a
proposal for driving the Modern renderer's volumetric shafts from that authored
data. All evidence comes from the shipped HP2 packages and binaries, read-only.
No texture pixels or per-actor dumps are kept in the repository.

## What HP2 authors

### LightRay actors (the main mechanism)

Designers place shafts as ordinary actors of the `LightRay` class family in
`HGame.u`:

| Class | Superclass chain | Mesh (package) | Class defaults |
| --- | --- | --- | --- |
| `LightRay` | `HProp` → `HPawn` → `Pawn` | `skLightRayMesh` (`HProps.u`) | `DrawScale=2`, `AmbientGlow=200`, `bRelevantInSoftwareRenderer=False`, zero collision radius and height, no actor/world collision or actor/player/camera blocking |
| `LightRayBig` | `LightRay` | `skLightRayBigMesh` (`HProps.u`) | inherits `LightRay` |
| `ChLightRay` | `LightRay` | `skChLightRayMesh` (`HProps.u`) | `DrawScale=1` |
| `SecretLightRays` | `LightRay` | `skSecretLightRaysMesh` (`HPModels.u`) | `DrawScale=0.64`, `AmbientGlow=0` |

The classes have no functions or states of their own, and their `ScriptText`
buffers are empty. `HProp` supplies `AmbientGlow=75`, `HPawn` supplies
`DrawType=DT_Mesh`, and `Actor` keeps `Style=STY_Normal` and `ScaleGlow=1`.
No class in the chain overrides `Style`, `bUnlit`, or `Skins`.

The meshes are tiny static skeletal meshes. Each has one animation sequence,
`All`, with one frame, and no bytecode in `HGame.u` names the
`sk*LightRay*Anims` sets, so the rays do not animate. Every triangle has
`PF_Translucent` (`0x4`) and nothing else: no `PF_Unlit` or `PF_TwoSided`.
Each face is instead authored twice with opposite winding.

Mesh-local shapes, before `DrawScale` and before the actor transform, in the
decoder's raw coordinates (that is, before OpenHP1 mirrors skeletal Y):

| Mesh | Triangles | Skins | Shape |
| --- | --- | --- | --- |
| `skLightRayMesh` | 8 | `skLightRayTex0` 128x256 | A vertical parallelogram and a 62-unit-wide tilted quad cross along local Y (168 units). Both descend 94 units from the -Y end to the +Y end (about 29°). V runs 0 to 1 from -Y to +Y. |
| `skLightRayBigMesh` | 16 | `skLightRayBigTex0` 128x256 on three stacked tilted quads, `skLightRayBigTex1` 256x256 on one vertical parallelogram | Everything spans local Y (168 units) and descends toward +Y: 93 units for the parallelogram and 105 to 125 for the quads (29° to 37°). On the quads, V runs from -Y to +Y. On the parallelogram, U runs along Y (U≈1 at -Y), and the skin's streaks run along U. |
| `skChLightRayMesh` | 8 | `skChLightRayTex0` 128x256 | A tapered frustum along local Z, narrow at +Z (117) and wide at -Z (-117). V runs 0 to 1 from top to bottom. |
| `skSecretLightRaysMesh` | 24 | `skSecretLightRaysTex0` 64x64 | Three angled ribbon pairs, 100 units in Y, stacked over about 248 units of Z. V runs along Y. There is no single shaft axis. |

The skins are grey streak textures. On each mesh, the bright, narrow end of
the streaks sits at the high end of the geometry, so the gradient runs from
the source toward the floor. There is no single UV rule for the axis: it is
V on most quads and U on the `LightRayBig` parallelogram.

Across all 201 placed rays in the 13 maps below, instance properties are
limited to `Location` (201), `Tag` (201), `Rotation` (174), `Group` (158),
`AmbientGlow` (76), `Base` (68), `DrawScale` (47), `bHiddenEd` (2), and
`attachedParticleClass` (2). `AmbientGlow` overrides are 0, 50, 100 (70
rays), or 125. No instance overrides style, skins, `ScaleGlow`, or `bUnlit`.
The designers aim each ray by rotating and scaling the actor. The two
`Adv11bSecrets` rays also carry `attachedParticleClass=secretdust` and
non-default tags; whether a script triggers them has not been traced.

Placement counts across the 42 shipped maps:

| Map | Rays |
| --- | --- |
| `Ch6WizardCard` | 115 `LightRay` |
| `Ch4Spongify` | 17 `LightRay`, 4 `LightRayBig` |
| `Grandstaircase_hub` | 5 `LightRay`, 12 `LightRayBig` |
| `Adv12Chamber` | 12 `ChLightRay` |
| `Entryhall_hub` | 8 `LightRayBig` |
| `Ch7Gryffindor` | 7 `LightRayBig` |
| `Adv6Goyle` | 6 `LightRay` |
| `Ch2Skurge` | 4 `LightRayBig` |
| `Adv9Aragog` | 3 `LightRayBig` |
| `Ch3Diffindo` | 3 `LightRay` |
| `Adv11bSecrets` | 2 `LightRay` |
| `Adv3DungeonQuest` | 2 `LightRayBig` |
| `Adv1Willow` | 1 `SecretLightRays` |

The other 29 maps place no rays, including `GreatHall_G`, `Grounds_hub`, and
`Grounds_Night`. Those three also have no translucent world BSP surfaces;
their only special surfaces are two modulated grass-trim faces in each
`Grounds` map.

In `Entryhall_hub`, the `LightRayBig` actors sit horizontally centred on the
`EntWindows_GS` openings, roughly a ray half-length in front of the window
plane. In OpenHP1's render, the rays visibly leave those windows and slope
down into the hall. The exact world-space ends have not been computed through
the loader's transform, and other maps have not been back-traced.

### Translucent mover sheets (one map)

`Adv4Greenhouse` draws two more shafts as BSP brush sheets. The static movers
`Mover3` and `Mover5` each combine two `clearwindows_GH4` panes with four
sloped slab polygons using `HP2_Master.Details.god1`, a diagonal streak
texture. The slabs' flags are `0x40000004`: `PF_Translucent` plus bit 30,
whose HP2 meaning has not been identified. These polygons belong only to the
movers' brushes; no world BSP node uses `god1`. The textures `god1_GH4`,
`god1_Ptn`, `god1_trns`, and `lightstreaks_GS` ship in texture packages, but
no map imports them. The only other movers with translucent polygons draw
liquid, fountains, webs, or untextured faces.

### What is not a shaft mechanism

- **Stock UE1 volumetric fog.** `Default.ini` enables
  `VolumetricLighting=True` for the hardware drivers. `Render.dll` keeps
  `URender::LeafVolumetricLighting`, `SetupVolumetrics`, and
  `MergeVolumetrics`. `Ch6WizardCard` has six lights with `VolumeRadius` and
  twelve zones with `bFogZone`. That is the ordinary UE1 fog-volume path
  OpenHP1's Modern renderer already models, separate from `LightRay`. The hub
  maps checked (`Entryhall_hub`, `Grandstaircase_hub`, `GreatHall_G`,
  `Grounds_hub`) use none of it.
- **Native code.** An ASCII and UTF-16 string scan of `Render.dll`,
  `Engine.dll`, `D3DDrv.dll`, `Core.dll`, and `Game.exe` finds no `LightRay`,
  shaft, beam, or `bRelevantInSoftwareRenderer` reference. The only
  volumetric strings are the stock fog ones above. Nothing suggests a native
  special case, although code paths without symbol strings were not
  disassembled.
- **Window textures.** `sunnywind_*` and `MBSkylight_GS` are opaque or
  ordinary window surfaces, not shaft sheets.

## How retail draws them

`Actor.PreBeginPlay` in HP2 `Engine.u` begins with:

```
if (IsSoftwareRendering() && !bRelevantInSoftwareRenderer)
    Destroy();
```

The calls are native 329, then native 279. `LightRay` sets
`bRelevantInSoftwareRenderer=False`, so the software renderer never shows
rays, while hardware renderers keep them. `HPawn.CutCommand` also references
the flag.

The rest of this section is inferred from stock UE1 semantics and the absence
of overrides, not traced through `Render.dll`. On hardware, a ray is a lit,
translucent skeletal mesh. Its colour and intensity are ordinary UE1 actor
lighting at the actor: zone ambient, nearby lights, and `AmbientGlow` (usually
100 or 200), times `ScaleGlow`. The device blends that over the scene as
`PF_Translucent` (`ONE, INV_SRC_COLOR`). Nothing is shadowed, and nothing is
depth-aware beyond the normal depth test. Coloured shafts come only from
coloured lights near the actor.

## How OpenHP1 draws them today

The scene loader decodes these actors like any other mesh actor. The
`openhp1-map` vertex lighting applies `AmbientGlow` and `ScaleGlow`, and the
renderer draws the triangles with `SurfaceMode::Translucent` (`One`,
`OneMinusSrc`).

- **Classic** draws them through the generic translucent-mesh path. In
  `Entryhall_hub` they appear as streaked translucent cards fanning out from
  the windows. This has not been compared with a retail capture.
- **Modern** draws the same cards much more faintly and with a bluer cast. A
  likely cause, not yet tested: the Modern scene shader converts the
  display-space lit colour to linear (`srgb_to_linear` in
  `apply_modern_vertex_light` and `apply_realtime_light`) before the additive
  blend, then tone maps. A layer that adds about 0.25 in display space over a
  0.6 wall would contribute only a few hundredths after that conversion. If
  so, every translucent surface in Modern is affected, not only rays. It is
  recorded here without a fix.
- **Modern froxel window shafts** do not use this data. They follow
  name-classified window textures (`is_window_texture_name`) and the synthetic
  indoor-sun direction. In `Entryhall_hub` and `Grandstaircase_hub`, texture
  names such as `EntWindows_GS` and `window13_GS` contain `window`. A plain
  name search finds none in `GreatHall_G` or `Ch4Spongify`. With volumetric
  lighting on, at an `Entryhall_hub` test camera, the window shafts add only
  faint haze near the windows, and the ray cards stay faint.

## Proposal: drive Modern shafts from LightRay data

This is the design as proposed; the implementation section below records
where it differs (direction from the skin's streak coordinate rather than a
principal axis, no shadowing or motes, and windows suppressed per map).

What the authored data provides:

- **Volume.** The ray mesh, transformed by the actor's existing location,
  rotation, and `DrawScale` transform. The transformed triangles bound an
  oriented prism. This reuses the scene loader's skeletal-mesh transform, so
  the mirrored-Y and rotator rules stay in their single existing place.
- **Direction.** Retail encodes it in the geometry: for `LightRay` and
  `LightRayBig`, the shared descending local-Y axis; for `ChLightRay`, the
  frustum's Z axis from the narrow end to the wide end. A single generic rule
  is the principal long axis of the transformed triangles, oriented toward the
  skin's bright, narrow end. `SecretLightRays` has no single axis and would
  stay a card. This replaces the synthetic indoor sun for these shafts.
- **Colour and intensity.** The actor's existing vertex-lighting result (zone
  ambient, nearby lights, `AmbientGlow`, `ScaleGlow`), times the skin's mean
  brightness along the axis. This is the same quantity retail adds to the
  frame.
- **Aperture.** If a back-trace confirms that a window surface sits at the
  bright end, that surface could provide cross-section shape and stained-glass
  colour. Otherwise the prism alone defines the volume.

How Classic and Modern would differ:

- **Classic** stays as it is: retail's translucent cards, unchanged.
- **Modern with volumetrics off** must keep drawing the cards, ideally after
  checking and fixing the translucency issue above so they match Classic.
- **Modern with volumetrics on** injects each ray's prism into the existing
  froxel volume as a directional source with its own direction, and stops
  drawing that actor's card so the ray is not counted twice. Directional
  shadowing, density noise, and motes apply as they do for window shafts. A
  name-classified window that also has a ray at its bright end should emit
  once. Shaft energy should be calibrated against Classic's cards, not
  today's faint Modern cards.

### How rays are identified

Mesh flags alone do not isolate rays. In HP2, meshes whose triangles are all
`PF_Translucent` include not only the four ray meshes but also
`skThunderCloudsMesh`, `skWindCloudMesh`, `skAragogStickyWebMesh`,
`skAragogAttackMesh`, and `skDiffindoWeb1Mesh` to `skDiffindoWeb3Mesh`. In
HP1 they include `spellProj`, `Tele2`, `PotionBeakerMesh`, and
`RememberAllMesh`.

Class defaults narrow this. Among the 827 classes in `HGame.u`, only
`LightRay` and seven forest plant classes (`ForestFlower`, `ForestFern*`,
`ForestBush`) set `bRelevantInSoftwareRenderer=False`. None of the plants
uses an all-translucent mesh. The web and cloud classes keep collision
(`DiffindoWeb*` 50 units; `WindCloud` and `ThunderClouds` inherit actor
collision), while `LightRay` zeroes it. In shipped HP2, all three properties
together (all-translucent static mesh, zero collision, not relevant to the
software renderer) select exactly the `LightRay` family, but that is a
heuristic rather than a retail rule, and HP1 has no such property.

The project owner chose an explicit class list. The HP2 frontend names
`LightRay`, `LightRayBig`, and `ChLightRay` in
`Frontend::LIGHT_SHAFT_CLASSES`; shared crates never name them. HP1 names
none. `SecretLightRays` is left out because its ribbons share no single axis:
the derivation below finds a horizontal 64-unit axis for it.

## Implementation (Modern volumetrics)

The shell resolves the frontend's classes to actor indices
(`LoadedScene::actors_with_classes`) and hands them to
`Renderer::set_light_shaft_actors`, again whenever the renderer is rebuilt.
The renderer never sees class names. Classic and Modern with volumetrics off
ignore the list, and their output was byte-identical before and after this
change in an `Entryhall_hub` test frame.

`openhp1_scene::light_shaft` recovers one shaft per actor from its drawn
triangles, with no per-class rules:

- **Skin profile.** The skin's luminance anisotropy gives the streak axis in
  texture space (one image axis must vary at least 1.2 times as much as the
  other), and its luminance centroid gives the bright end.
- **Direction.** Per triangle, the streak direction is the iso-line of the
  across-streak texture coordinate (`normal × grad(across)`), oriented by the
  streak gradient toward the dim end. Directions are area-weighted, and an
  actor whose directions do not agree (coherence below 0.8) gets no shaft.
  This recovers 29° to 37° descents for the Entryhall and Grandstaircase rays,
  matching the mesh slopes above.
- **Volume.** Vertices projected on the axis give the bright-end origin, the
  length, and the cross-section half-extents.
- **Colour.** The area-weighted vertex colour (the actor's existing lighting,
  including `AmbientGlow`) times the skin's mean luminance.

Each shaft becomes two froxel portal triangles at its bright-end cross-section,
facing against the shaft. They carry their own extrusion length in `uv_b.w` and
an authored mark in `uv_c.w`, which makes the froxel shader skip the
synthetic-sun shadow; retail's cards are unshadowed. Colour alpha is zero, so
they add no surface projection. They fill the 128-triangle froxel budget after
windows, nearest first, whole actor or nothing, and are not used for the
sky-shaft slices, occlusion queries, or motes.

On frames where an actor's shaft made the froxel list, the scene pass leaves
out that actor's translucent card, so the ray is not counted twice. Elsewhere
the card still draws. On maps with recovered authored shafts,
name-classified windows no longer emit their synthetic-sun shafts (in
`Entryhall_hub` 123 window triangles otherwise filled the budget), while
fake-backdrop sky openings keep theirs.

Shaft energy (`AUTHORED_SHAFT_ENERGY`) is calibrated by eye and by the mean
8-bit brightness of a screen region around the rays, compared with Classic's
cards at three test cameras: `Entryhall_hub` 113 against Classic's 122 (94
with volumetrics and no authored shafts), `Grandstaircase_hub` 136 against
114, and `Ch6WizardCard` 151 against 83. A volume integrates over the view
path through each prism, while a card adds once, so where several rays
overlap, as in Ch6WizardCard's clustered rays, the result is much denser than
Classic. Retail captures have not been compared.

A shaft also needs both of its portal triangles to fit the froxel budget and
part of its prism inside the froxel range
(`froxel_far`); otherwise its card draws. In Ch6WizardCard, 115 rays exceed
the budget, so the farther ones stay faint cards and switch as the camera
moves.

Still open:

- Modern's faint translucent cards (above) are unchanged, so a ray outside
  the froxel range or budget still draws faintly.
- `Adv4Greenhouse`'s `god1` mover sheets are not rays and are not converted.
- `Adv12Chamber` does not load yet (a world-model decode error unrelated to
  rays), so its rays are untested.
