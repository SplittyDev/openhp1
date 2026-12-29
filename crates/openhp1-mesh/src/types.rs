use glam::{IVec3, Mat3, Mat4, Quat, Vec2, Vec3};
use openhp1_package::ObjectReference;

use crate::{
    Error, Result,
    decode::checked,
    geometry::{NormalRule, mirror_skeletal_position, sample_triangles, vertex_normals},
};

#[derive(Clone, Copy, Debug)]
pub struct MeshVertex {
    pub position: Vec3,
    pub normal: Vec3,
    /// Normalized texture coordinates.
    pub texture_coordinates: Vec2,
}

#[derive(Clone, Copy, Debug)]
pub struct MeshTriangle {
    pub vertices: [MeshVertex; 3],
    pub poly_flags: u32,
    pub texture_index: i32,
}

#[derive(Clone, Debug)]
pub struct MeshSample {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub root_motion: Vec3,
    bone_transforms: Vec<Mat4>,
}

impl MeshSample {
    pub fn bone_positions(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.bone_transforms
            .iter()
            .map(|bone| mirror_skeletal_position(bone.transform_point3(Vec3::ZERO)))
    }

    /// Each bone's X, Y and Z axes in the mirrored space `positions` use.
    pub fn bone_axes(&self) -> impl Iterator<Item = Mat3> + '_ {
        self.bone_transforms.iter().map(mirrored_bone_axes)
    }
}

fn mirrored_bone_axes(bone: &Mat4) -> Mat3 {
    Mat3::from_diagonal(Vec3::new(1.0, -1.0, 1.0)) * Mat3::from_mat4(*bone)
}

#[derive(Clone, Debug)]
pub struct MeshAnimationNotify {
    pub time: f32,
    pub function: String,
}

#[derive(Clone, Debug)]
pub struct MeshAnimationSequence {
    pub name: String,
    pub group: String,
    pub start_frame: usize,
    pub frame_count: usize,
    pub notifications: Vec<MeshAnimationNotify>,
    pub rate: f32,
}

#[derive(Clone, Debug)]
pub struct Mesh {
    pub triangles: Vec<MeshTriangle>,
    pub textures: Vec<ObjectReference>,
    pub animation_sequences: Vec<MeshAnimationSequence>,
    /// Serialized primitive bounds covering the mesh and its animation frames.
    pub bounds: Option<(Vec3, Vec3)>,
    pub frame_vertices: usize,
    pub animation_frames: usize,
    pub scale: Vec3,
    pub origin: Vec3,
    pub rotation_origin: IVec3,
    pub default_animation: ObjectReference,
    pub(crate) vertices: Vec<Vec3>,
    pub(crate) face_vertices: Vec<[usize; 3]>,
    pub(crate) normal_rule: NormalRule,
    pub(crate) attachment_vertices: Option<[usize; 3]>,
    pub(crate) skeletal: Option<SkeletalMesh>,
}

impl Mesh {
    pub fn has_attachment_pose(&self) -> bool {
        self.attachment_vertices.is_some()
            || self
                .skeletal
                .as_ref()
                .is_some_and(|mesh| mesh.weapon_bone.is_some())
    }

    pub fn bone_names(&self) -> impl Iterator<Item = &str> {
        self.skeletal
            .iter()
            .flat_map(|mesh| mesh.bones.iter().map(|bone| bone.name.as_str()))
    }

    pub fn animation_faces(&self) -> &[[usize; 3]] {
        &self.face_vertices
    }

    /// The vertex normals `Render.dll` lights `positions`, a pose of this
    /// mesh's frame vertices, with (see `NormalRule`).
    pub fn vertex_normals(&self, positions: &[Vec3]) -> Vec<Vec3> {
        vertex_normals(self.normal_rule, positions, &self.face_vertices)
    }

    /// Samples a looping animation sequence at a normalized phase.
    ///
    /// Phase zero is the first frame and phase one wraps back to it.
    pub fn sample_sequence(
        &self,
        sequence: &MeshAnimationSequence,
        phase: f32,
    ) -> Result<Vec<MeshTriangle>> {
        let sample = self.sample_sequence_vertices(sequence, phase)?;
        sample_triangles(
            &self.triangles,
            &self.face_vertices,
            &sample.positions,
            &sample.normals,
        )
    }

    pub fn sample_sequence_vertices(
        &self,
        sequence: &MeshAnimationSequence,
        phase: f32,
    ) -> Result<MeshSample> {
        if !phase.is_finite() {
            return Err(Error::InvalidAnimationPhase(phase));
        }
        if sequence.frame_count == 0 {
            return Err(Error::EmptyAnimationSequence {
                name: sequence.name.clone(),
            });
        }
        if self.frame_vertices == 0 || self.vertices.is_empty() {
            return Err(Error::NoVertexAnimation);
        }

        let frame = phase.rem_euclid(1.0) * sequence.frame_count as f32;
        let local_first = frame.floor() as usize % sequence.frame_count;
        let local_second = (local_first + 1) % sequence.frame_count;
        let blend = frame.fract();
        let sequence_frame = |local| {
            sequence
                .start_frame
                .checked_add(local)
                .ok_or_else(|| Error::InvalidAnimationSequence {
                    name: sequence.name.clone(),
                    start_frame: sequence.start_frame,
                    end_frame: usize::MAX,
                    animation_frames: self.animation_frames,
                })
        };
        let first_frame = sequence_frame(local_first)?;
        let second_frame = sequence_frame(local_second)?;
        let first = self.frame_slice(&self.vertices, first_frame)?;
        let second = self.frame_slice(&self.vertices, second_frame)?;
        let vertices = first
            .iter()
            .zip(second)
            .map(|(first, second)| first.lerp(*second, blend))
            .collect::<Vec<_>>();
        // `DrawLodMesh` lights the frame `GetFrame` interpolated, not
        // interpolated frame normals.
        let normals = self.vertex_normals(&vertices);
        Ok(MeshSample {
            positions: vertices,
            normals,
            root_motion: Vec3::ZERO,
            bone_transforms: Vec::new(),
        })
    }

    pub fn sample_skeletal_sequence(
        &self,
        animation: &SkeletalAnimation,
        sequence: usize,
        phase: f32,
    ) -> Result<Vec<MeshTriangle>> {
        let sample = self.sample_skeletal_vertices(animation, sequence, phase, false)?;
        sample_triangles(
            &self.triangles,
            &self.face_vertices,
            &sample.positions,
            &sample.normals,
        )
    }

    pub fn sample_skeletal_pose(
        &self,
        animation: &SkeletalAnimation,
        sequence: usize,
        phase: f32,
        extract_root_motion: bool,
    ) -> Result<SkeletalPose> {
        if !phase.is_finite() {
            return Err(Error::InvalidAnimationPhase(phase));
        }
        let skeletal = self.skeletal.as_ref().ok_or(Error::NoSkeletalMesh)?;
        animation.local_pose(skeletal, sequence, phase, extract_root_motion)
    }

    /// Applies an animation channel's sequence over `pose`, the owner's
    /// composed pose, for the bones rooted at `root_bone`.
    pub fn apply_skeletal_channel(
        &self,
        animation: &SkeletalAnimation,
        sequence: usize,
        phase: f32,
        root_bone: usize,
        pose: &mut SkeletalPose,
    ) -> Result<()> {
        if !phase.is_finite() {
            return Err(Error::InvalidAnimationPhase(phase));
        }
        let skeletal = self.skeletal.as_ref().ok_or(Error::NoSkeletalMesh)?;
        if pose.bones.len() != skeletal.bones.len() {
            return Err(Error::InvalidIndex {
                field: "skeletal pose bone",
                index: pose.bones.len(),
                length: skeletal.bones.len(),
            });
        }
        animation.apply_sequence(skeletal, sequence, phase, false, Some(root_bone), pose)
    }

    pub fn skeletal_pose_vertices(&self, pose: &SkeletalPose) -> Result<MeshSample> {
        let mut sample = self.skeletal_pose_positions(pose)?;
        sample.normals = self.vertex_normals(&sample.positions);
        Ok(sample)
    }

    /// Like [`Self::skeletal_pose_vertices`], but leaves `normals` empty, for
    /// callers that compute them from the drawn positions.
    pub fn skeletal_pose_positions(&self, pose: &SkeletalPose) -> Result<MeshSample> {
        let skeletal = self.skeletal.as_ref().ok_or(Error::NoSkeletalMesh)?;
        if pose.bones.len() != skeletal.bones.len() {
            return Err(Error::InvalidIndex {
                field: "skeletal pose bone",
                index: pose.bones.len(),
                length: skeletal.bones.len(),
            });
        }
        let (positions, root_motion, bone_transforms) = skin_pose(skeletal, pose);
        Ok(MeshSample {
            positions,
            normals: Vec::new(),
            root_motion,
            bone_transforms,
        })
    }

    pub fn sample_skeletal_vertices(
        &self,
        animation: &SkeletalAnimation,
        sequence: usize,
        phase: f32,
        extract_root_motion: bool,
    ) -> Result<MeshSample> {
        if !phase.is_finite() {
            return Err(Error::InvalidAnimationPhase(phase));
        }
        let skeletal = self.skeletal.as_ref().ok_or(Error::NoSkeletalMesh)?;
        let (positions, root_motion, bone_transforms) =
            animation.sample_pose(skeletal, sequence, phase, extract_root_motion)?;
        let normals = self.vertex_normals(&positions);
        Ok(MeshSample {
            positions,
            normals,
            root_motion,
            bone_transforms,
        })
    }

    /// The special-face attachment triangle of a displayed skeletal pose.
    pub fn skeletal_pose_attachment(&self, pose: &SkeletalPose) -> Result<Option<[Vec3; 3]>> {
        if self.attachment_vertices.is_none() {
            return Ok(None);
        }
        let sample = self.skeletal_pose_vertices(pose)?;
        self.attachment_points(&sample.positions)
    }

    fn attachment_points(&self, vertices: &[Vec3]) -> Result<Option<[Vec3; 3]>> {
        let Some(indices) = self.attachment_vertices else {
            return Ok(None);
        };
        Ok(Some([
            checked(vertices, indices[0], "mesh attachment vertex")?,
            checked(vertices, indices[1], "mesh attachment vertex")?,
            checked(vertices, indices[2], "mesh attachment vertex")?,
        ]))
    }

    pub fn sample_skeletal_weapon_transform(
        &self,
        animation: &SkeletalAnimation,
        sequence: usize,
        phase: f32,
        extract_root_motion: bool,
    ) -> Result<Option<Mat4>> {
        if !phase.is_finite() {
            return Err(Error::InvalidAnimationPhase(phase));
        }
        let skeletal = self.skeletal.as_ref().ok_or(Error::NoSkeletalMesh)?;
        let pose = animation.local_pose(skeletal, sequence, phase, extract_root_motion)?;
        self.skeletal_pose_weapon_transform(&pose)
    }

    /// The weapon-bone frame of a displayed skeletal pose. `USkeletalMesh::GetFrame`
    /// takes it from the bones `ApplyAnim` produced, tween and channels included
    /// (HP1 `Engine.dll` `0x1041e610`, HP2 `0x1042d040`).
    pub fn skeletal_pose_weapon_transform(&self, pose: &SkeletalPose) -> Result<Option<Mat4>> {
        let skeletal = self.skeletal.as_ref().ok_or(Error::NoSkeletalMesh)?;
        let Some(weapon_bone) = skeletal.weapon_bone else {
            return Ok(None);
        };
        if pose.bones.len() != skeletal.bones.len() {
            return Err(Error::InvalidIndex {
                field: "skeletal pose bone",
                index: pose.bones.len(),
                length: skeletal.bones.len(),
            });
        }
        let bones = compose_bones(skeletal, pose);
        let bone = checked(&bones, weapon_bone, "weapon bone")?;
        // The weapon adjustment composed onto the bone in the mirrored mesh
        // space the skin is drawn in.
        let mirror = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
        Ok(Some(weapon_frame(mirror * bone * skeletal.weapon_adjust)))
    }

    /// Each bone's origin and axes, as [`MeshSample::bone_positions`] and
    /// [`MeshSample::bone_axes`] give them.
    pub fn sample_skeletal_bones(
        &self,
        animation: &SkeletalAnimation,
        sequence: usize,
        phase: f32,
        extract_root_motion: bool,
    ) -> Result<(Vec<Vec3>, Vec<Mat3>)> {
        if !phase.is_finite() {
            return Err(Error::InvalidAnimationPhase(phase));
        }
        let skeletal = self.skeletal.as_ref().ok_or(Error::NoSkeletalMesh)?;
        let (_, _, bones) =
            animation.sample_pose(skeletal, sequence, phase, extract_root_motion)?;
        Ok(bones
            .iter()
            .map(|bone| {
                (
                    mirror_skeletal_position(bone.transform_point3(Vec3::ZERO)),
                    mirrored_bone_axes(bone),
                )
            })
            .unzip())
    }

    pub fn sample_skeletal_sequence_with_root_motion(
        &self,
        animation: &SkeletalAnimation,
        sequence: usize,
        phase: f32,
    ) -> Result<(Vec<MeshTriangle>, Vec3)> {
        let sample = self.sample_skeletal_vertices(animation, sequence, phase, true)?;
        Ok((
            sample_triangles(
                &self.triangles,
                &self.face_vertices,
                &sample.positions,
                &sample.normals,
            )?,
            sample.root_motion,
        ))
    }

    fn frame_slice<'a>(&self, values: &'a [Vec3], frame: usize) -> Result<&'a [Vec3]> {
        let invalid_layout = || Error::InvalidAnimationLayout {
            frame_vertices: self.frame_vertices,
            animation_frames: self.animation_frames,
            vertex_count: values.len(),
        };
        let start = frame
            .checked_mul(self.frame_vertices)
            .ok_or_else(invalid_layout)?;
        let end = start
            .checked_add(self.frame_vertices)
            .ok_or_else(invalid_layout)?;
        values.get(start..end).ok_or(Error::InvalidAnimationFrame {
            frame,
            animation_frames: self.animation_frames,
        })
    }
}

#[derive(Clone, Debug)]
pub struct SkeletalAnimation {
    pub sequences: Vec<MeshAnimationSequence>,
    pub(crate) bones: Vec<AnimationBone>,
    pub(crate) moves: Vec<AnimationMove>,
}

#[derive(Clone, Debug)]
pub(crate) struct AnimationBone {
    pub name: String,
}

#[derive(Clone, Debug)]
pub(crate) struct AnimationMove {
    pub track_time: f32,
    pub tracks: Vec<AnimationTrack>,
}

#[derive(Clone, Debug)]
pub(crate) struct AnimationTrack {
    pub rotations: Vec<Quat>,
    pub positions: Vec<Vec3>,
    pub times: Vec<f32>,
}

#[derive(Clone, Debug)]
pub(crate) struct SkeletalMesh {
    pub points: Vec<Vec3>,
    pub bones: Vec<SkeletalBone>,
    pub influences: Vec<Vec<SkeletalInfluence>>,
    pub weapon_bone: Option<usize>,
    pub weapon_adjust: Mat4,
}

#[derive(Clone, Debug)]
pub(crate) struct SkeletalBone {
    pub name: String,
    pub orientation: Quat,
    pub position: Vec3,
    pub parent: usize,
    /// Bones below this one in depth-first order, which an animation channel
    /// rooted here drives.
    pub descendants: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SkeletalInfluence {
    pub bone: usize,
    pub weight: f32,
    pub local_position: Vec3,
}

impl SkeletalAnimation {
    #[cfg(test)]
    pub(crate) fn sample(
        &self,
        mesh: &SkeletalMesh,
        sequence: usize,
        phase: f32,
    ) -> Result<Vec<Vec3>> {
        self.sample_pose(mesh, sequence, phase, false)
            .map(|(points, _, _)| points)
    }

    fn sample_pose(
        &self,
        mesh: &SkeletalMesh,
        sequence: usize,
        phase: f32,
        extract_root_motion: bool,
    ) -> Result<(Vec<Vec3>, Vec3, Vec<Mat4>)> {
        let pose = self.local_pose(mesh, sequence, phase, extract_root_motion)?;
        Ok(skin_pose(mesh, &pose))
    }

    fn local_pose(
        &self,
        mesh: &SkeletalMesh,
        sequence: usize,
        phase: f32,
        extract_root_motion: bool,
    ) -> Result<SkeletalPose> {
        let mut pose = SkeletalPose {
            bones: mesh
                .bones
                .iter()
                .map(|bone| (bone.orientation, bone.position))
                .collect(),
            root_motion: Vec3::ZERO,
        };
        self.apply_sequence(mesh, sequence, phase, extract_root_motion, None, &mut pose)?;
        Ok(pose)
    }

    /// Samples `sequence` into `pose` for each mesh bone linked to a track.
    /// With `channel_root`, only bones from that root through its
    /// descendants link, as `USkeletalMesh::ApplyAnim` does for an
    /// animation channel (HP2 `Engine.dll` `0x1042a815`); every other bone
    /// keeps the pose already composed.
    fn apply_sequence(
        &self,
        mesh: &SkeletalMesh,
        sequence: usize,
        phase: f32,
        extract_root_motion: bool,
        channel_root: Option<usize>,
        pose: &mut SkeletalPose,
    ) -> Result<()> {
        let sequence_index = sequence;
        let sequence = self
            .sequences
            .get(sequence_index)
            .ok_or(Error::InvalidIndex {
                field: "skeletal animation sequence",
                index: sequence_index,
                length: self.sequences.len(),
            })?;
        if sequence.frame_count == 0 {
            return Err(Error::EmptyAnimationSequence {
                name: sequence.name.clone(),
            });
        }
        let movement =
            self.moves
                .get(sequence_index)
                .ok_or(Error::InvalidSkeletalSequenceLayout {
                    sequence_count: self.sequences.len(),
                    move_count: self.moves.len(),
                })?;
        let time = phase.rem_euclid(1.0) * movement.track_time;
        let channel_bones = channel_root
            .map(|root| {
                mesh.bones
                    .get(root)
                    .map(|bone| root..=root.saturating_add(bone.descendants))
                    .ok_or(Error::InvalidIndex {
                        field: "animation channel root bone",
                        index: root,
                        length: mesh.bones.len(),
                    })
            })
            .transpose()?;
        let local = &mut pose.bones;
        // USkeletalMesh::ApplyAnim links each mesh bone to the first
        // animation reference bone below AnimTracks.Num with the same name
        // and samples AnimTracks at that index. Meshes that repeat a bone
        // name, such as a Biped end bone named after its parent, therefore
        // drive every copy from the first matching track.
        for (mesh_bone, bone) in mesh.bones.iter().enumerate() {
            if channel_bones
                .as_ref()
                .is_some_and(|bones| !bones.contains(&mesh_bone))
            {
                continue;
            }
            let mut link = None;
            for (track_index, track) in movement.tracks.iter().enumerate() {
                let Some(animation_bone) = self.bones.get(track_index) else {
                    return Err(Error::InvalidIndex {
                        field: "animation bone",
                        index: track_index,
                        length: self.bones.len(),
                    });
                };
                if animation_bone.name.eq_ignore_ascii_case(&bone.name) {
                    link = Some(track);
                    break;
                }
            }
            let Some(track) = link else {
                continue;
            };
            let fallback = local[mesh_bone];
            local[mesh_bone] = track.sample(time, movement.track_time, fallback);
            if extract_root_motion && mesh_bone == 0 {
                pose.root_motion = local[mesh_bone].1 - fallback.1;
                local[mesh_bone].1 = fallback.1;
            }
        }
        Ok(())
    }
}

/// Composes a local bone pose through the hierarchy and skins the mesh points.
/// `USkeletalMesh::GetFrame` rebuilds the weapon frame from its X and Z axes:
/// `X' = X̂`, `N = normalize(X' × Z)`, `Y' = -N`, `Z' = X' × N` (HP1
/// `Engine.dll` `0x1041e610`, HP2 `0x1042d040`). The renderer draws the
/// weapon with this frame and derives `WeaponRot` from it.
fn weapon_frame(frame: Mat4) -> Mat4 {
    let x = frame.x_axis.truncate().normalize_or_zero();
    let n = x.cross(frame.z_axis.truncate()).normalize_or_zero();
    Mat4::from_cols(
        x.extend(0.0),
        (-n).extend(0.0),
        x.cross(n).extend(0.0),
        frame.w_axis,
    )
}

fn compose_bones(mesh: &SkeletalMesh, pose: &SkeletalPose) -> Vec<Mat4> {
    let mut global = Vec::with_capacity(mesh.bones.len());
    for (index, bone) in mesh.bones.iter().enumerate() {
        let (orientation, position) = pose.bones[index];
        let orientation = orientation.conjugate();
        let transform = Mat4::from_rotation_translation(orientation, position);
        global.push(if bone.parent == index {
            transform
        } else {
            global[bone.parent] * transform
        });
    }
    global
}

fn skin_pose(mesh: &SkeletalMesh, pose: &SkeletalPose) -> (Vec<Vec3>, Vec3, Vec<Mat4>) {
    let root_motion = pose.root_motion;
    let global = compose_bones(mesh, pose);

    let mut points = mesh.points.clone();
    for (point, influences) in points.iter_mut().zip(&mesh.influences) {
        if influences.is_empty() {
            continue;
        }
        *point = influences.iter().fold(Vec3::ZERO, |position, influence| {
            position
                + global[influence.bone].transform_point3(influence.local_position)
                    * influence.weight
        });
    }
    points
        .iter_mut()
        .for_each(|point| *point = mirror_skeletal_position(*point));
    (points, mirror_skeletal_position(root_motion), global)
}

/// A skeletal mesh's local bone rotations and translations before hierarchy
/// composition, plus the root motion extracted while sampling it.
#[derive(Clone, Debug)]
pub struct SkeletalPose {
    bones: Vec<(Quat, Vec3)>,
    root_motion: Vec3,
}

impl SkeletalPose {
    /// Blends from this pose toward `target` bone by bone, as
    /// `USkeletalMesh::ApplyAnim` tweens: rotations slerp and translations
    /// lerp by `alpha`. The target's root motion is kept.
    pub fn tween(&self, target: &Self, alpha: f32) -> Self {
        Self {
            bones: self
                .bones
                .iter()
                .zip(&target.bones)
                .map(|(from, to)| {
                    (
                        from.0.slerp(to.0, alpha).normalize(),
                        from.1.lerp(to.1, alpha),
                    )
                })
                .collect(),
            root_motion: target.root_motion,
        }
    }
}

impl AnimationTrack {
    fn sample(&self, time: f32, duration: f32, fallback: (Quat, Vec3)) -> (Quat, Vec3) {
        let (first, second, blend) = self.key_interval(time, duration);
        let orientation = match self.rotations.as_slice() {
            [] => fallback.0,
            [orientation] => *orientation,
            orientations => orientations[first]
                .slerp(orientations[second], blend)
                .normalize(),
        };
        let position = match self.positions.as_slice() {
            [] => fallback.1,
            [position] => *position,
            positions => positions[first].lerp(positions[second], blend),
        };
        (orientation, position)
    }

    fn key_interval(&self, time: f32, duration: f32) -> (usize, usize, f32) {
        if self.times.len() <= 1 {
            return (0, 0, 0.0);
        }
        let first = self
            .times
            .partition_point(|key| *key <= time)
            .saturating_sub(1)
            .min(self.times.len() - 1);
        let second = (first + 1) % self.times.len();
        let end = if second == 0 {
            duration
        } else {
            self.times[second]
        };
        let blend = if end > self.times[first] {
            (time - self.times[first]) / (end - self.times[first])
        } else {
            0.0
        };
        (first, second, blend.clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tweens_skeletal_poses_per_bone_without_collapsing_rotations() {
        let from = SkeletalPose {
            bones: vec![(Quat::IDENTITY, Vec3::ZERO)],
            root_motion: Vec3::ZERO,
        };
        let to = SkeletalPose {
            bones: vec![(
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                Vec3::new(2.0, 0.0, 0.0),
            )],
            root_motion: Vec3::new(0.0, 1.0, 0.0),
        };
        let halfway = from.tween(&to, 0.5);
        let (rotation, translation) = halfway.bones[0];
        assert!((rotation.length() - 1.0).abs() < 1e-5);
        assert!(rotation.angle_between(Quat::from_rotation_z(std::f32::consts::FRAC_PI_4)) < 1e-4);
        assert_eq!(translation, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(halfway.root_motion, to.root_motion);
        let rotated = rotation * Vec3::X;
        assert!((rotated.length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn extracts_skeletal_root_translation_from_the_pose() {
        let mesh = SkeletalMesh {
            points: vec![Vec3::ZERO],
            bones: vec![SkeletalBone {
                name: "Root".to_owned(),
                orientation: Quat::IDENTITY,
                position: Vec3::ZERO,
                parent: 0,
                descendants: 0,
            }],
            influences: vec![vec![SkeletalInfluence {
                bone: 0,
                weight: 1.0,
                local_position: Vec3::ZERO,
            }]],
            weapon_bone: Some(0),
            weapon_adjust: Mat4::IDENTITY,
        };
        let animation = SkeletalAnimation {
            sequences: vec![
                MeshAnimationSequence {
                    name: "Move".to_owned(),
                    group: "None".to_owned(),
                    start_frame: 0,
                    frame_count: 2,
                    notifications: Vec::new(),
                    rate: 1.0,
                },
                MeshAnimationSequence {
                    name: "Moved".to_owned(),
                    group: "None".to_owned(),
                    start_frame: 2,
                    frame_count: 1,
                    notifications: Vec::new(),
                    rate: 1.0,
                },
            ],
            bones: vec![AnimationBone {
                name: "Root".to_owned(),
            }],
            moves: vec![
                AnimationMove {
                    track_time: 1.0,
                    tracks: vec![AnimationTrack {
                        rotations: Vec::new(),
                        positions: vec![Vec3::ZERO, Vec3::new(4.0, 2.0, 6.0)],
                        times: vec![0.0, 1.0],
                    }],
                },
                AnimationMove {
                    track_time: 1.0,
                    tracks: vec![AnimationTrack {
                        rotations: Vec::new(),
                        positions: vec![Vec3::new(4.0, 2.0, 6.0)],
                        times: vec![0.0],
                    }],
                },
            ],
        };

        let (points, motion, _) = animation.sample_pose(&mesh, 0, 0.5, true).unwrap();
        let mut attached_mesh = Mesh {
            triangles: Vec::new(),
            textures: Vec::new(),
            animation_sequences: Vec::new(),
            bounds: None,
            frame_vertices: 0,
            animation_frames: 0,
            scale: Vec3::ONE,
            origin: Vec3::ZERO,
            rotation_origin: IVec3::ZERO,
            default_animation: ObjectReference::None,
            vertices: Vec::new(),
            face_vertices: Vec::new(),
            normal_rule: NormalRule::DrawLodMesh { mirrored: true },
            attachment_vertices: None,
            skeletal: Some(mesh.clone()),
        };
        assert!(attached_mesh.has_attachment_pose());
        attached_mesh.skeletal.as_mut().unwrap().weapon_bone = None;
        assert!(!attached_mesh.has_attachment_pose());
        attached_mesh.attachment_vertices = Some([0; 3]);
        assert!(attached_mesh.has_attachment_pose());
        attached_mesh.attachment_vertices = None;
        attached_mesh.skeletal.as_mut().unwrap().weapon_bone = Some(0);
        let attached = attached_mesh
            .sample_skeletal_weapon_transform(&animation, 0, 0.5, true)
            .unwrap()
            .unwrap();

        assert_eq!(points, vec![Vec3::ZERO]);
        assert_eq!(motion, Vec3::new(2.0, -1.0, 3.0));
        let (moved_points, moved_motion, _) = animation.sample_pose(&mesh, 1, 0.0, true).unwrap();
        assert_eq!(moved_points, vec![Vec3::ZERO]);
        assert_eq!(moved_motion, Vec3::new(4.0, -2.0, 6.0));
        assert!(
            attached
                .transform_point3(Vec3::ZERO)
                .abs_diff_eq(Vec3::ZERO, 0.0001)
        );
        // GetFrame keeps the bone's X, rebuilds Y from Z x X, and negates Z.
        assert!(
            attached
                .transform_vector3(Vec3::X)
                .abs_diff_eq(Vec3::X, 0.0001)
        );
        assert!(
            attached
                .transform_vector3(Vec3::Y)
                .abs_diff_eq(Vec3::Y, 0.0001)
        );
        assert!(
            attached
                .transform_vector3(Vec3::Z)
                .abs_diff_eq(-Vec3::Z, 0.0001)
        );
        let positions = attached_mesh
            .sample_skeletal_bones(&animation, 0, 0.5, false)
            .unwrap();
        assert_eq!(positions.0, vec![Vec3::new(2.0, -1.0, 3.0)]);
        let sample = attached_mesh
            .sample_skeletal_vertices(&animation, 0, 0.5, false)
            .unwrap();
        assert_eq!(sample.bone_positions().collect::<Vec<_>>(), positions.0);
        assert_eq!(sample.bone_axes().collect::<Vec<_>>(), positions.1);
    }

    #[test]
    fn ignores_animation_tracks_without_matching_mesh_bones() {
        let mesh = SkeletalMesh {
            points: vec![Vec3::ZERO],
            bones: vec![
                SkeletalBone {
                    name: "Root".to_owned(),
                    orientation: Quat::IDENTITY,
                    position: Vec3::ZERO,
                    parent: 0,
                    descendants: 0,
                },
                SkeletalBone {
                    name: "MeshOnly".to_owned(),
                    orientation: Quat::IDENTITY,
                    position: Vec3::new(1.0, 2.0, 3.0),
                    parent: 0,
                    descendants: 0,
                },
            ],
            influences: vec![vec![SkeletalInfluence {
                bone: 1,
                weight: 1.0,
                local_position: Vec3::ZERO,
            }]],
            weapon_bone: None,
            weapon_adjust: Mat4::IDENTITY,
        };
        let animation = SkeletalAnimation {
            sequences: vec![MeshAnimationSequence {
                name: "Breathe".to_owned(),
                group: "None".to_owned(),
                start_frame: 0,
                frame_count: 1,
                notifications: Vec::new(),
                rate: 1.0,
            }],
            bones: vec![
                AnimationBone {
                    name: "Root".to_owned(),
                },
                AnimationBone {
                    name: "AnimationOnly".to_owned(),
                },
            ],
            moves: vec![AnimationMove {
                track_time: 1.0,
                tracks: vec![
                    AnimationTrack {
                        rotations: Vec::new(),
                        positions: vec![Vec3::ZERO],
                        times: vec![0.0],
                    },
                    AnimationTrack {
                        rotations: Vec::new(),
                        positions: vec![Vec3::splat(100.0)],
                        times: vec![0.0],
                    },
                ],
            }],
        };

        let positions = animation.sample(&mesh, 0, 0.0).unwrap();

        assert_eq!(positions, vec![Vec3::new(1.0, -2.0, 3.0)]);
    }

    #[test]
    fn drives_repeated_mesh_bone_names_from_the_first_matching_track() {
        let bone = |name: &str, position: Vec3, parent: usize| SkeletalBone {
            name: name.to_owned(),
            orientation: Quat::IDENTITY,
            position,
            parent,
            descendants: 0,
        };
        let point_on = |bone: usize| SkeletalInfluence {
            bone,
            weight: 1.0,
            local_position: Vec3::ZERO,
        };
        // A Biped head followed by its end bone, which repeats the head's name.
        let mesh = SkeletalMesh {
            points: vec![Vec3::ZERO; 2],
            bones: vec![
                bone("Root", Vec3::ZERO, 0),
                bone("Head", Vec3::new(0.0, 0.0, 10.0), 0),
                bone("head", Vec3::new(0.0, 0.0, 2.0), 1),
            ],
            influences: vec![vec![point_on(1)], vec![point_on(2)]],
            weapon_bone: None,
            weapon_adjust: Mat4::IDENTITY,
        };
        let track = |position: Vec3| AnimationTrack {
            rotations: Vec::new(),
            positions: vec![position],
            times: vec![0.0],
        };
        let animation = SkeletalAnimation {
            sequences: vec![MeshAnimationSequence {
                name: "Talk".to_owned(),
                group: "None".to_owned(),
                start_frame: 0,
                frame_count: 1,
                notifications: Vec::new(),
                rate: 1.0,
            }],
            bones: ["Root", "Head", "Head"]
                .map(|name| AnimationBone {
                    name: name.to_owned(),
                })
                .into(),
            moves: vec![AnimationMove {
                track_time: 1.0,
                tracks: vec![
                    track(Vec3::ZERO),
                    track(Vec3::new(0.0, 0.0, 20.0)),
                    track(Vec3::new(0.0, 0.0, 1.0)),
                ],
            }],
        };

        let positions = animation.sample(&mesh, 0, 0.0).unwrap();

        // Both head bones take the first Head track; the end bone's own track
        // never replaces the head's.
        assert_eq!(
            positions,
            vec![Vec3::new(0.0, 0.0, 20.0), Vec3::new(0.0, 0.0, 40.0)]
        );
    }

    #[test]
    fn animation_channel_drives_only_its_root_subtree() {
        let bone = |name: &str, parent: usize, descendants: usize| SkeletalBone {
            name: name.to_owned(),
            orientation: Quat::IDENTITY,
            position: Vec3::ZERO,
            parent,
            descendants,
        };
        // Root holds a two-bone branch and a sibling after it.
        let mesh = SkeletalMesh {
            points: Vec::new(),
            bones: vec![
                bone("Root", 0, 3),
                bone("Branch", 0, 1),
                bone("Tip", 1, 0),
                bone("Sibling", 0, 0),
            ],
            influences: Vec::new(),
            weapon_bone: None,
            weapon_adjust: Mat4::IDENTITY,
        };
        let track = |position: Vec3| AnimationTrack {
            rotations: Vec::new(),
            positions: vec![position],
            times: vec![0.0],
        };
        let animation = SkeletalAnimation {
            sequences: vec![MeshAnimationSequence {
                name: "Lift".to_owned(),
                group: "None".to_owned(),
                start_frame: 0,
                frame_count: 1,
                notifications: Vec::new(),
                rate: 1.0,
            }],
            bones: ["Root", "Branch", "Tip", "Sibling"]
                .map(|name| AnimationBone {
                    name: name.to_owned(),
                })
                .into(),
            moves: vec![AnimationMove {
                track_time: 1.0,
                tracks: (1..=4)
                    .map(|index| track(Vec3::splat(index as f32)))
                    .collect(),
            }],
        };
        let owner = Vec3::splat(-1.0);
        let mut pose = SkeletalPose {
            bones: vec![(Quat::IDENTITY, owner); 4],
            root_motion: Vec3::ZERO,
        };

        animation
            .apply_sequence(&mesh, 0, 0.0, false, Some(1), &mut pose)
            .unwrap();

        let positions = pose.bones.iter().map(|bone| bone.1).collect::<Vec<_>>();
        assert_eq!(
            positions,
            [owner, Vec3::splat(2.0), Vec3::splat(3.0), owner]
        );
    }

    #[test]
    fn weapon_frame_follows_the_channel_layered_pose() {
        let bone = |name: &str, parent: usize, descendants: usize| SkeletalBone {
            name: name.to_owned(),
            orientation: Quat::IDENTITY,
            position: Vec3::ZERO,
            parent,
            descendants,
        };
        let skeletal = SkeletalMesh {
            points: Vec::new(),
            bones: vec![bone("Root", 0, 2), bone("Arm", 0, 1), bone("Hand", 1, 0)],
            influences: Vec::new(),
            weapon_bone: Some(2),
            weapon_adjust: Mat4::IDENTITY,
        };
        let mesh = Mesh {
            triangles: Vec::new(),
            textures: Vec::new(),
            animation_sequences: Vec::new(),
            bounds: None,
            frame_vertices: 0,
            animation_frames: 0,
            scale: Vec3::ONE,
            origin: Vec3::ZERO,
            rotation_origin: IVec3::ZERO,
            default_animation: ObjectReference::None,
            vertices: Vec::new(),
            face_vertices: Vec::new(),
            normal_rule: NormalRule::DrawLodMesh { mirrored: true },
            attachment_vertices: None,
            skeletal: Some(skeletal),
        };
        let rest = SkeletalPose {
            bones: vec![(Quat::IDENTITY, Vec3::ZERO); 3],
            root_motion: Vec3::ZERO,
        };
        let mut raised = rest.clone();
        // An upper-body channel moves the arm; the hand inherits it.
        raised.bones[1].1 = Vec3::new(0.0, 0.0, 10.0);

        let at_rest = mesh.skeletal_pose_weapon_transform(&rest).unwrap().unwrap();
        let lifted = mesh
            .skeletal_pose_weapon_transform(&raised)
            .unwrap()
            .unwrap();

        assert!(
            (lifted.transform_point3(Vec3::ZERO) - at_rest.transform_point3(Vec3::ZERO))
                .abs_diff_eq(Vec3::new(0.0, 0.0, 10.0), 0.0001)
        );
    }
}
