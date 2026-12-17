//! Reuse of destroyed runtime actors' scene geometry.
//!
//! Spawned actors and particle systems append vertices, indices and surface
//! materials to the shared scene mesh. Destroying one only hides its block,
//! so without reuse the mesh grows for as long as the game spawns actors,
//! and every growth makes the renderer rebuild its geometry. Here a newly
//! appended block moves into a freed block of identical shape, and the
//! appended tail is dropped, so the scene keeps its size.
//!
//! This is an OpenHP1 storage detail; it changes nothing the game observes.

use std::ops::Range;

use openhp1_map::TriangleMesh;

use crate::SurfaceMaterial;

/// A hidden block whose owner was destroyed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FreeGeometry {
    pub vertices: Range<usize>,
    pub indices: Range<usize>,
    pub surfaces: Range<usize>,
}

/// Lengths of the growable scene arrays before a block is appended.
#[derive(Clone, Copy, Debug)]
pub(super) struct GeometryMark {
    vertex_arrays: [usize; 7],
    other_vertex_arrays: [usize; 2],
    indices: usize,
    triangle_surfaces: usize,
    triangle_nodes: usize,
    surfaces: usize,
}

impl GeometryMark {
    pub fn new(mesh: &TriangleMesh, surfaces: &[SurfaceMaterial]) -> Self {
        Self {
            vertex_arrays: vertex_array_lengths(mesh),
            other_vertex_arrays: [mesh.node_plane_normals.len(), mesh.texture_pan_speeds.len()],
            indices: mesh.indices.len(),
            triangle_surfaces: mesh.triangle_surfaces.len(),
            triangle_nodes: mesh.triangle_nodes.len(),
            surfaces: surfaces.len(),
        }
    }

    /// The block appended since this mark, if the arrays grew consistently.
    pub fn appended(
        &self,
        mesh: &TriangleMesh,
        surfaces: &[SurfaceMaterial],
    ) -> Option<FreeGeometry> {
        let start = self.vertex_arrays[0];
        let end = mesh.positions.len();
        let lengths = vertex_array_lengths(mesh);
        let consistent = self.vertex_arrays.iter().all(|&length| length == start)
            && lengths.iter().all(|&length| length == end)
            && self.other_vertex_arrays
                == [mesh.node_plane_normals.len(), mesh.texture_pan_speeds.len()]
            && self
                .other_vertex_arrays
                .iter()
                .all(|&length| length <= start)
            && mesh.triangle_nodes.len() == self.triangle_nodes
            && self.indices.is_multiple_of(3)
            && self.triangle_surfaces * 3 == self.indices
            && mesh.triangle_surfaces.len() * 3 == mesh.indices.len();
        (consistent && end > start).then(|| FreeGeometry {
            vertices: start..end,
            indices: self.indices..mesh.indices.len(),
            surfaces: self.surfaces..surfaces.len(),
        })
    }
}

fn vertex_array_lengths(mesh: &TriangleMesh) -> [usize; 7] {
    [
        mesh.positions.len(),
        mesh.normals.len(),
        mesh.texture_coordinates.len(),
        mesh.lightmap_coordinates.len(),
        mesh.vertex_lightmaps.len(),
        mesh.vertex_colors.len(),
        mesh.vertex_surfaces.len(),
    ]
}

/// Moves the block appended at the end of the scene arrays into a free block
/// of the same shape and truncates the arrays back to `appended`'s start.
/// Returns the block's new location, or `None` when no free block fits, in
/// which case nothing changes.
pub(super) fn reuse_free_geometry(
    free: &mut Vec<FreeGeometry>,
    appended: &FreeGeometry,
    mesh: &mut TriangleMesh,
    surfaces: &mut Vec<SurfaceMaterial>,
) -> Option<FreeGeometry> {
    let fits = |block: &FreeGeometry| {
        block.vertices.len() == appended.vertices.len()
            && block.indices.len() == appended.indices.len()
            && block.surfaces.len() == appended.surfaces.len()
            && block.vertices.end <= appended.vertices.start
            && block.indices.end <= appended.indices.start
            && block.surfaces.end <= appended.surfaces.start
    };
    let in_block = mesh.indices[appended.indices.clone()]
        .iter()
        .all(|&index| appended.vertices.contains(&(index as usize)));
    if !in_block {
        return None;
    }
    let target = free.swap_remove(free.iter().position(fits)?);
    let remap_surface = |surface: usize| {
        if appended.surfaces.contains(&surface) {
            surface - appended.surfaces.start + target.surfaces.start
        } else {
            surface
        }
    };
    let from = appended.vertices.clone();
    let to = target.vertices.start;
    mesh.positions.copy_within(from.clone(), to);
    mesh.normals.copy_within(from.clone(), to);
    mesh.texture_coordinates.copy_within(from.clone(), to);
    mesh.lightmap_coordinates.copy_within(from.clone(), to);
    mesh.vertex_lightmaps.copy_within(from.clone(), to);
    mesh.vertex_colors.copy_within(from.clone(), to);
    mesh.vertex_surfaces.copy_within(from.clone(), to);
    for surface in &mut mesh.vertex_surfaces[target.vertices.clone()] {
        *surface = remap_surface(*surface);
    }
    for (offset, source) in appended.indices.clone().enumerate() {
        let index = mesh.indices[source] as usize - from.start + to;
        mesh.indices[target.indices.start + offset] =
            u32::try_from(index).expect("reused vertex index fits the original block");
    }
    let triangles = |indices: &Range<usize>| indices.start / 3..indices.end / 3;
    let (from_triangles, to_triangles) = (triangles(&appended.indices), triangles(&target.indices));
    for (offset, source) in from_triangles.clone().enumerate() {
        mesh.triangle_surfaces[to_triangles.start + offset] =
            remap_surface(mesh.triangle_surfaces[source]);
    }
    surfaces.copy_within(appended.surfaces.clone(), target.surfaces.start);
    let vertex_end = from.start;
    mesh.positions.truncate(vertex_end);
    mesh.normals.truncate(vertex_end);
    mesh.texture_coordinates.truncate(vertex_end);
    mesh.lightmap_coordinates.truncate(vertex_end);
    mesh.vertex_lightmaps.truncate(vertex_end);
    mesh.vertex_colors.truncate(vertex_end);
    mesh.vertex_surfaces.truncate(vertex_end);
    mesh.indices.truncate(appended.indices.start);
    mesh.triangle_surfaces.truncate(from_triangles.start);
    surfaces.truncate(appended.surfaces.start);
    Some(target)
}

#[cfg(test)]
mod tests {
    use glam::{Vec2, Vec3};

    use super::*;

    fn append_quad(mesh: &mut TriangleMesh, surfaces: &mut Vec<SurfaceMaterial>, x: f32) {
        let surface = surfaces.len();
        surfaces.push(SurfaceMaterial::default());
        let base = mesh.positions.len() as u32;
        for corner in 0..4 {
            mesh.positions.push(Vec3::new(x, corner as f32, 0.0));
            mesh.normals.push(Vec3::Z);
            mesh.texture_coordinates.push(Vec2::ZERO);
            mesh.lightmap_coordinates.push(Vec2::ZERO);
            mesh.vertex_lightmaps.push(None);
            mesh.vertex_colors.push(Vec3::ONE);
            mesh.vertex_surfaces.push(surface);
        }
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        mesh.triangle_surfaces.extend([surface; 2]);
    }

    #[test]
    fn appended_block_moves_into_a_freed_block_of_the_same_shape() {
        let mut mesh = TriangleMesh::default();
        let mut surfaces = Vec::new();
        append_quad(&mut mesh, &mut surfaces, 1.0);
        append_quad(&mut mesh, &mut surfaces, 2.0);
        let mut free = vec![FreeGeometry {
            vertices: 0..4,
            indices: 0..6,
            surfaces: 0..1,
        }];
        let mark = GeometryMark::new(&mesh, &surfaces);
        append_quad(&mut mesh, &mut surfaces, 3.0);
        let appended = mark.appended(&mesh, &surfaces).unwrap();
        assert_eq!(appended.vertices, 8..12);

        let target = reuse_free_geometry(&mut free, &appended, &mut mesh, &mut surfaces).unwrap();

        assert_eq!(target.vertices, 0..4);
        assert!(free.is_empty());
        assert_eq!(mesh.positions.len(), 8);
        assert_eq!(surfaces.len(), 2);
        assert_eq!(mesh.positions[0], Vec3::new(3.0, 0.0, 0.0));
        assert_eq!(&mesh.indices[..6], &[0, 1, 2, 0, 2, 3]);
        assert_eq!(mesh.indices.len(), 12);
        assert_eq!(&mesh.vertex_surfaces[..4], &[0; 4]);
        assert_eq!(&mesh.triangle_surfaces, &[0, 0, 1, 1]);
    }

    #[test]
    fn block_without_a_fitting_free_block_stays_appended() {
        let mut mesh = TriangleMesh::default();
        let mut surfaces = Vec::new();
        let mut free = vec![FreeGeometry {
            vertices: 0..8,
            indices: 0..12,
            surfaces: 0..1,
        }];
        let mark = GeometryMark::new(&mesh, &surfaces);
        append_quad(&mut mesh, &mut surfaces, 1.0);
        let appended = mark.appended(&mesh, &surfaces).unwrap();

        assert!(reuse_free_geometry(&mut free, &appended, &mut mesh, &mut surfaces).is_none());
        assert_eq!(free.len(), 1);
        assert_eq!(mesh.positions.len(), 4);
    }
}
