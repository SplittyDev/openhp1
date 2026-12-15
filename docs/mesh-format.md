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
serialized weapon bone and adjustment; the classic weapon mesh's local `-Z`
length axis maps to the skeletal weapon bone's local `+X` axis. Weapon-bone
sampling must use the same root-motion extraction mode as the rendered pawn.
Animation transitions interpolate the previous and next local attachment
transforms for the same duration as the visible mesh tween.
The weapon's `ThirdPersonScale` and mesh-to-object transform are then applied.
The weapon actor's world location alone is not its render placement.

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

Tweens between sequences blend skeletal meshes per bone, not per vertex.
`USkeletalMesh::ApplyAnim` (HP1 body `0x1041ba60`, blend at
`0x1041d422..0x1041d520`; HP2 body `0x1042a520`, `SlerpQuat` at `0x1042be92`)
slerps each stored local bone rotation toward the new sequence and lerps its
translation by the tween alpha, then composes the hierarchy and skins the mesh.
OpenHP1 captures the displayed local pose when a tweened animation starts and
blends it the same way; vertex meshes keep their vertex-space tween. Lerping
skinned vertices instead collapses a bone that turns during the tween, such as
HP2 Harry's head between idle and run, so it reads as flat.
