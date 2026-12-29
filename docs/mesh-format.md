# HP1 mesh and animation conventions

This document records coordinate and sampling behavior needed to decode the
game's classic, LOD, and skeletal meshes.

## Ownership

Package-specific geometry, animation-sequence decoding, and pose sampling live
in `openhp1-mesh`. Playback orchestration remains with its consumer until more
than one consumer needs a reusable animation controller.

## Actor transform

Mesh placement applies the actor transform, mesh origin, scale, and
`RotationOrigin` in the established scene transform chain. UE1 object rotation
uses positive yaw, negative pitch, and negative roll in yaw/pitch/roll
composition order. It must not be replaced with the inverse camera rotation.
Skeletal pawns align their mesh origin to the bottom of the collision cylinder
regardless of the current physics mode; physics changes movement, not rendering.
The serialized primitive box covers the mesh's animation frames and supplies
visual world bounds; skeletal boxes mirror and reorder their Y limits with the
rest of the ActorX geometry.

## Skeletal coordinates

HP1 skeletal data uses a mirrored ActorX local Y axis relative to the rest of
OpenHP1's coordinate path. Skeletal geometry and sampled poses therefore:

- negate local Y positions;
- reverse triangle winding;
- negate `RotationOrigin.Yaw`; and
- conjugate bind and animated bone orientations before composing the bone
  hierarchy.

These corrections belong in the shared mesh decoding/sampling path, not as
per-actor or renderer fixes.

## Weapon attachments

UE1 pawn weapons use the pawn LOD mesh's first serialized special face when
present. Its three sampled vertices define the weapon coordinate axes and
midpoint for the current pose. Skeletal meshes without that face use their
serialized weapon bone and adjustment. `USkeletalMesh::GetFrame` composes the
adjustment onto the bone and rebuilds the frame as `X' = X̂`,
`N = normalize(X' × Z)`, `Y' = -N`, `Z' = X' × N` (HP1 `Engine.dll`
`0x1041e610`, HP2 `0x1042d040`); `Render.dll` draws `ThirdPersonMesh` with that
frame and derives `WeaponLoc` and `WeaponRot` from it with
`FCoords::OrthoRotation`, which measures roll as `atan2(Z · S.Y, Y · S.Y)` with
`S = UnitCoords / (pitch, yaw, 0)` (HP2 `Core.dll` `0x101504f0`). OpenHP1
rebuilds the frame in the mirrored mesh space the skin is drawn in. The mirror
flips `X' × Z`, so that frame is the native one with Y negated; `WeaponRot` is
measured from (X, -Y, Z), which puts `baseWand.GetWandEndPoint`'s
`WeaponLoc - (vect(0,0,20) >> WeaponRot)` on the wand's tip.
`GetFrame` takes the weapon bone from the same bones
`ApplyAnim` produced for skinning (HP1 `Engine.dll` `0x1041e610`, HP2
`0x1042d040`), so the attachment is read from the displayed pose: the
bone-by-bone tween, the root-motion extraction mode, and every layered
animation channel. HP2's upper-body cast channel therefore raises the wand
and `WeaponLoc` with Harry's arm.
The weapon's `ThirdPersonScale` and mesh-to-object transform are then applied.
The weapon actor's world location alone is not its render placement.

## Vertex normals

`Render.dll` lights a mesh with normals it computes each draw from the
positions `GetFrame` produced, not from stored or interpolated normals.
`URender::DrawMesh` draws `Mesh` objects: it scales each face's cross product
by `1 / sqrt(|N|^2 + 0.001)`, sums those at each vertex and normalizes the sum
to unit length (HP1 decompile lines 10412-10424 and 10548-10558, HP2
`0x10b0e97c`). It hands `LodMesh` and `SkeletalMesh` objects to
`URender::DrawLodMesh`, which works differently. Every face adds its unnormalized edge cross product,
twice its area, to each of its three vertices (HP1 `0x10b11419..0x10b114e9`,
HP2 `0x10b10cd4..0x10b10db0`). Each vertex sum is then scaled by
`1 / sqrt(|N|^2 + 0.001)` (HP1 `0x10b11aa0`, HP2 `0x10b11373`; retail reads
the inverse square root from a table). Actor flag bit `0x10` (`bMeshCurvy`, HP1 offset
`0x198`, HP2 `0x1bc`) replaces the sums with radial normals; OpenHP1 does not
model that branch.

Both routines draw a one-sided face only when this same normal points at the
viewer (HP1 `0x10b11507..0x10b11530`), and `FLightManager::LightAndFog`
brightens a vertex whose normal points at the light, so retail lights the side
of a mesh that it shows. It keeps a skeletal mesh's serialized corner order.
OpenHP1 reverses that order on decoding (see
[Skeletal coordinates](#skeletal-coordinates)), so it negates a skeletal
mesh's cross products to get the same outward normals.

Retail draws in view space, so the padding applies at world scale. OpenHP1
computes the normals from the drawn world-space positions, as a rigid view
transform leaves the sums unchanged, and keeps the mesh-space orientation
under a mirroring actor transform. Turning an actor turns its stored normals
without changing their length, and a `DrawScale` change recomputes them.

The padding matters for HP2's robes, which are modelled as back-to-back faces
sharing their vertices rather than as `PF_TwoSided` faces: their sums cancel
to rounding noise, and the padded normalization leaves a near-zero normal.
Normalizing that noise to unit length instead points it in a different
direction each frame and makes the lighting flicker.

## Packed rotations

Each signed packed quaternion component maps to:

```text
sin(value * pi / (2 * 32767))
```

Do not replace this with linear signed normalization.

## Sampling

Vertex and skeletal sequences interpolate between adjacent samples and wrap at
the sequence boundary. Runtime playback treats `AnimLast` as completion rather
than waiting for the sampler to wrap toward frame zero.

`ApplyAnim` links tracks to mesh bones from the mesh side (HP1
`0x1041bd2a..0x1041bda7`, HP2 `0x1042a7f0..0x1042a909`). For each mesh
reference bone it stores the index of the first animation reference bone below
the motion chunk's `AnimTracks.Num` with the same name, or -1. It then samples
`AnimTracks` at that index; `StartBone` and `BoneIndices` take no part.
Every shipped HP1 and HP2 motion chunk has `StartBone` 0, identity or empty
`BoneIndices`, and one track per animation bone. A mesh can repeat a bone name,
usually when a Biped end bone carries its parent's name. Then every copy takes
the first matching track. Linking from the track side instead lets the end
bone's track overwrite its parent. That shrinks HP2 Dobby's head onto a
stretched neck and collapses his ears. 25 of HP2's 390 skeletal meshes repeat
a name, as does HP1's `skHagridNorbertMesh`.

Tweens between sequences blend skeletal meshes per bone, not per vertex.
`USkeletalMesh::ApplyAnim` (HP1 body `0x1041ba60`, blend at
`0x1041d422..0x1041d520`; HP2 body `0x1042a520`, `SlerpQuat` at `0x1042be92`)
slerps each stored local bone rotation toward the new sequence and lerps its
translation by the tween alpha, then composes the hierarchy and skins the mesh.
OpenHP1 captures the displayed local pose when a tweened animation starts and
blends it the same way; vertex meshes keep their vertex-space tween. Lerping
skinned vertices instead collapses a bone that turns during the tween, such as
HP2 Harry's head between idle and run, so it reads as flat.

Animation channels layer over the owner's pose in the same `ApplyAnim`. After
posing the owner, it applies each actor in the owner's channel array, in array
order, to the same skeleton (HP2 `0x1042bffb..0x1042c00a`). A channel links
only the bones from its root bone through `root + descendants`; the others
keep their link of -1 and so the pose already composed (HP2
`0x1042a815..0x1042a83b`). The reference skeleton's serialized child count is
that descendant count: the number of bones below it in depth-first order, read
at bone offset `0x38`. A channel with no sequence contributes nothing. OpenHP1
does not yet tween a channel's subtree into a new sequence, and HP1's
replacement of channels rooted inside a new channel's subtree is not modeled;
channels are appended in creation order. HP2's Whomping Willow lifts its three
roots this way through `WhompWRController` channels, as do eye blinks on HP2
characters.
