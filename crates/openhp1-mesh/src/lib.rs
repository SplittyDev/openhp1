//! Decoding and pose sampling for the mesh assets used by Harry Potter 1.

mod actor;
mod animation;
mod decode;
mod error;
mod geometry;
#[cfg(test)]
mod test_support;
mod types;

pub use actor::{actor_animation, actor_animation_sequences};
pub use error::{Error, Result};
pub use geometry::vertex_normals;
pub use types::{
    Mesh, MeshAnimationNotify, MeshAnimationSequence, MeshSample, MeshTriangle, MeshVertex,
    SkeletalAnimation, SkeletalPose,
};
