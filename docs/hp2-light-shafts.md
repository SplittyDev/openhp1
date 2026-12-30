# HP2 light shafts

This note records how the original Harry Potter and the Chamber of Secrets
(HP2) fakes volumetric light shafts, how OpenHP1 draws them, and when the
Modern renderer shows its own window beams instead of retail's cards. All
evidence comes from the shipped HP2 packages and binaries, read-only. No texture
pixels or per-actor dumps are kept in the repository.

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
- **Modern replaces cards with window beams.** With `WindowLight` and
  `Godrays`, Modern draws its own beams in front of windows whose mask in
  `window_masks/` marks glass, as in HP1 (see
  [Godrays](renderer.md#godrays)), and leaves out the cards those beams cover.
  The HP2 frontend names the `LightRay` classes (`LIGHT_RAY_CLASSES`), and the
  renderer leaves a card out when at least 45 percent of it lies in beams
  (`RAY_COVER`). This is an enhancement; the actors themselves do not change.
  Of the 183 shipped rays in the nine levels with lit windows, 165 are left out.
  The other 18, 15 in `Ch6WizardCard` and three in `Grandstaircase_hub`, only
  graze a beam and stay cards, since no visible beam would replace them. Those in
  `Adv12Chamber`, `Adv9Aragog`, `Adv11bSecrets` and `Adv1Willow` stand by no lit
  window and stay too, as do all rays in Classic or with `Godrays` off. The deep
  blue beams in `Ch2Skurge` are much fainter than the cards they replace.
  Beams that stand in for a card break up into bright shafts, like the streaks
  on retail's cards.
  Cards are chosen when the renderer is built, so a ray that moves later keeps
  its choice.
  `VolumetricLighting` adds only HP2's authored fog volumes.

## Withdrawn: synthetic shafts

Modern once drew synthetic-sun shafts through windows and sky openings. They
were off for HP2 and have since been removed for both games. In HP2 they showed
shafts retail never drew:

- `Grounds_Night` has no `LightRay` actors. Its synthetic sources were 275
  triangles of the fake-backdrop night sky (`SkyBox.Night.night_03_DN`) and 32
  triangles of `GroundsHub.doors.HogWindow1_GH1`, which counts as a window by
  name; only `HP_Outside` textures are excluded from that rule. They put a
  hard-edged lit volume in the castle door arch and slabs of sky light over
  the towers, at night. Those 307 triangles compete for the 128 nearest
  froxel portals, so the lit set changed as the player moved; a 40-unit
  sidestep was enough to add a slab.
- In `Entryhall_hub` and `Grandstaircase_hub`, name-classified windows add
  synthetic shafts beside the authored `LightRay` cards.

Excluding the Grounds package or texture by name would be an asset-name
workaround. The shipped data instead says where HP2 wants shafts: only at its
`LightRay` actors.

## Tried and withdrawn: volumetric shafts from LightRay data

Commit `c459d1f` replaced each ray card with a froxel shaft when Modern
volumetrics were on. The HP2 frontend named the classes (`LightRay`,
`LightRayBig`, `ChLightRay`; `SecretLightRays` has no single axis). Each
shaft's direction came from the iso-lines of the skin's cross-streak texture
coordinate, its bright end from the skin's luminance centroid, and its colour
from the actor's vertex lighting times the skin's mean luminance. That
recovered the authored 29° to 37° descents, so the geometry is sound.

The result looked worse than retail. A shaft keeps only direction, extent and
mean colour, so it became an untextured grey prism with hard edges instead of
the skin's soft streaks. Where rays overlap, the volume integrates through
every prism and became much denser than the cards (in `Ch6WizardCard`, mean
region brightness 151 against Classic's 83). In playtesting the user
preferred retail's cards, so the conversion was reverted.

Mesh flags alone would not have identified rays: all-`PF_Translucent` meshes
in HP2 also include `skThunderCloudsMesh`, `skWindCloudMesh`, the Aragog webs,
and `skDiffindoWeb1Mesh` to `skDiffindoWeb3Mesh`. Adding zero collision and
`bRelevantInSoftwareRenderer=False`, which among `HGame.u`'s 827 classes only
`LightRay` and seven non-translucent forest plants set, selects exactly the
`LightRay` family, but as a heuristic rather than a retail rule.

## Still open

- Modern draws translucent cards, including the rays, fainter than Classic
  (see above). Whether this matches retail has not been checked.
- How Classic draws HP2's authored fog volumes compared with retail has not
  been checked.
