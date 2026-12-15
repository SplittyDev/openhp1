use openhp1_package::{PackageStore, ResolvedObject};

use crate::{Mesh, MeshAnimationSequence, Result, SkeletalAnimation};

/// The skeletal animation an actor with `mesh` plays from: its own
/// `SkelAnim` when set, otherwise the mesh's default animation. `None` means
/// the actor plays the mesh's own vertex-animation sequences.
pub fn actor_animation(
    packages: &mut PackageStore,
    mesh_object: &ResolvedObject,
    mesh: &Mesh,
    skel_anim: Option<ResolvedObject>,
) -> Result<Option<ResolvedObject>> {
    match skel_anim {
        Some(animation) => Ok(Some(animation)),
        None => Ok(packages.resolve(&mesh_object.package, mesh.default_animation)?),
    }
}

/// The animation sequences an actor with `mesh` and `skel_anim` can play.
pub fn actor_animation_sequences(
    packages: &mut PackageStore,
    mesh_object: &ResolvedObject,
    skel_anim: Option<ResolvedObject>,
) -> Result<Vec<MeshAnimationSequence>> {
    let mesh = Mesh::decode(&mesh_object.package, mesh_object.export_index)?;
    match actor_animation(packages, mesh_object, &mesh, skel_anim)? {
        Some(animation) => {
            Ok(SkeletalAnimation::decode(&animation.package, animation.export_index)?.sequences)
        }
        None => Ok(mesh.animation_sequences),
    }
}
