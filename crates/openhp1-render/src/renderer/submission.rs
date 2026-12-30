use std::ops::Range;

use glam::{Mat4, Vec3, Vec4};

use crate::{
    ActorSubmission, BspNode, RenderScene, SurfaceMaterial, SurfaceMode, render_to_unreal,
    unreal_to_render,
};

use super::Vertex;
use super::batch::{DrawBatch, MaterialBinding, material_binding, pipeline_index};

/// World units an actor's bounds may lie outside a frustum plane and still
/// be submitted, so culling never removes a sliver the GPU would draw.
const CULL_MARGIN: f32 = 1.0;

/// The six clip planes of a view-projection matrix, in render space, with
/// unit-length normals pointing into the view.
pub(super) struct ViewFrustum {
    planes: [Vec4; 6],
}

impl ViewFrustum {
    /// Planes for wgpu's 0..1 clip depth.
    pub(super) fn from_view_projection(view_projection: Mat4) -> Self {
        let [x, y, z, w] = [0, 1, 2, 3].map(|row| view_projection.row(row));
        let planes = [w + x, w - x, w + y, w - y, z, w - z].map(|plane| {
            let length = plane.truncate().length();
            if length > 0.0 {
                plane / length
            } else {
                Vec4::ZERO
            }
        });
        Self { planes }
    }

    /// Whether the box lies wholly outside one plane, so no pixel of it can
    /// be drawn.
    pub(super) fn excludes(&self, minimum: Vec3, maximum: Vec3) -> bool {
        self.planes.iter().any(|plane| {
            let normal = plane.truncate();
            let farthest = Vec3::select(normal.cmpge(Vec3::ZERO), maximum, minimum);
            normal.dot(farthest) + plane.w < -CULL_MARGIN
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum SubmissionCommand {
    Geometry {
        batch: DrawBatch,
        source: GeometrySource,
    },
    Portal {
        surface: usize,
        indices: Range<u32>,
    },
    Mirror {
        surface: usize,
        indices: Range<u32>,
    },
    Backdrop {
        surface: usize,
        indices: Range<u32>,
        pipeline: usize,
        no_smooth: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum GeometrySource {
    BspList1,
    BspList2 { node: usize },
    Actor { actor_index: usize },
}

pub(super) struct SubmissionPlan {
    pub(super) indices: Vec<u32>,
    pub(super) commands: Vec<SubmissionCommand>,
}

pub(super) struct SubmissionGeometry {
    indices: Vec<u32>,
    triangle_surfaces: Vec<usize>,
    triangle_nodes: Vec<usize>,
    bsp_nodes: Vec<BspNode>,
    node_geometry: Vec<NodeGeometry>,
    actor_submissions: Vec<ActorSubmission>,
    /// Vertex range each actor submission's indices reference.
    actor_vertices: Vec<Range<usize>>,
    /// Render-space bounds of each actor's current vertices.
    actor_bounds: Vec<Option<(Vec3, Vec3)>>,
    materials: Vec<SurfaceMaterial>,
    surface_bindings: Vec<usize>,
    resolved_portals: Vec<usize>,
    has_sky_zone: bool,
    /// Scene actors that the actor passes leave out.
    left_out: Vec<usize>,
}

/// Triangles of a shadow caster that share a texture.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ShadowBatch {
    pub(super) indices: Range<u32>,
    pub(super) binding: usize,
    pub(super) masked: bool,
}

/// An actor that blocks light, with its render-space bounds.
#[derive(Clone, Debug)]
pub(super) struct ShadowCaster {
    pub(super) actor_index: usize,
    pub(super) bounds: (Vec3, Vec3),
    pub(super) batches: Vec<ShadowBatch>,
}

struct NodeGeometry {
    indices: Vec<u32>,
    surface: Option<usize>,
}

impl SubmissionGeometry {
    pub(super) fn new(scene: &RenderScene, surface_bindings: Vec<usize>) -> Self {
        let node_geometry = node_geometry(scene);
        Self {
            indices: scene.mesh.indices.clone(),
            triangle_surfaces: scene.mesh.triangle_surfaces.clone(),
            triangle_nodes: scene.mesh.triangle_nodes.clone(),
            bsp_nodes: scene.mesh.bsp_nodes.clone(),
            node_geometry,
            actor_submissions: scene.actor_submissions.clone(),
            actor_vertices: actor_vertex_ranges(&scene.mesh.indices, &scene.actor_submissions),
            actor_bounds: Vec::new(),
            materials: scene.surface_materials.clone(),
            surface_bindings,
            resolved_portals: scene
                .warp_portals
                .iter()
                .filter(|portal| portal.destination.is_some())
                .map(|portal| portal.surface)
                .collect(),
            has_sky_zone: scene.sky_zone.is_some(),
            left_out: Vec::new(),
        }
    }

    /// Leaves `actors` out of the actor passes.
    pub(super) fn leave_out(&mut self, actors: Vec<usize>) {
        self.left_out = actors;
    }

    pub(super) fn take_left_out(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.left_out)
    }

    /// Recomputes each actor's bounds from the current vertices.
    pub(super) fn update_actor_bounds(&mut self, vertices: &[Vertex]) {
        use rayon::prelude::*;
        self.actor_vertices
            .par_iter()
            .map(|range| {
                let positions = vertices.get(range.clone())?;
                let first = Vec3::from_array(positions.first()?.position);
                Some(
                    positions
                        .iter()
                        .fold((first, first), |(minimum, maximum), vertex| {
                            let position = Vec3::from_array(vertex.position);
                            (minimum.min(position), maximum.max(position))
                        }),
                )
            })
            .collect_into_vec(&mut self.actor_bounds);
    }

    /// Recomputes each actor's bounds from the scene's positions, the same
    /// bounds `update_actor_bounds` finds in the vertices built from them.
    pub(super) fn update_actor_bounds_from_scene(&mut self, positions: &[Vec3]) {
        use rayon::prelude::*;
        self.actor_vertices
            .par_iter()
            .map(|range| {
                let positions = positions.get(range.clone())?;
                let first = unreal_to_render(*positions.first()?);
                Some(
                    positions
                        .iter()
                        .fold((first, first), |(minimum, maximum), &position| {
                            let position = unreal_to_render(position);
                            (minimum.min(position), maximum.max(position))
                        }),
                )
            })
            .collect_into_vec(&mut self.actor_bounds);
    }

    /// Marks every scene actor that has a submission `plan` keeps for at
    /// least one of `frusta`.
    pub(super) fn mark_drawn_actors(&self, frusta: &[ViewFrustum], drawn: &mut Vec<bool>) {
        for (index, actor) in self.actor_submissions.iter().enumerate() {
            let kept = match self.actor_bounds.get(index) {
                Some(Some((minimum, maximum))) => frusta
                    .iter()
                    .any(|frustum| !frustum.excludes(*minimum, *maximum)),
                _ => true,
            };
            if kept {
                if drawn.len() <= actor.actor_index {
                    drawn.resize(actor.actor_index + 1, false);
                }
                drawn[actor.actor_index] = true;
            }
        }
    }

    /// The current bounds of every actor that is not hidden.
    pub(super) fn actor_bounds(&self) -> impl Iterator<Item = (usize, (Vec3, Vec3))> + '_ {
        self.actor_submissions
            .iter()
            .zip(&self.actor_bounds)
            .filter_map(|(actor, bounds)| Some((actor.actor_index, (*bounds)?)))
            .filter(|(_, (minimum, maximum))| minimum != maximum)
    }

    /// The centre of each scene actor's current bounds, by actor index.
    pub(super) fn actor_centers(&self) -> Vec<Option<Vec3>> {
        let mut centers = Vec::new();
        for (actor, bounds) in self.actor_submissions.iter().zip(&self.actor_bounds) {
            if centers.len() <= actor.actor_index {
                centers.resize(actor.actor_index + 1, None);
            }
            centers[actor.actor_index] = bounds
                .filter(|(minimum, maximum)| minimum != maximum)
                .map(|(minimum, maximum)| (minimum + maximum) * 0.5);
        }
        centers
    }

    /// The opaque, lit triangles of every actor marked in `casters`, whose
    /// indices are appended to `indices`. A hidden actor's collapsed copy has
    /// no extent and is left out.
    pub(super) fn shadow_casters(
        &self,
        casters: &[bool],
        indices: &mut Vec<u32>,
    ) -> Vec<ShadowCaster> {
        let mut result = Vec::new();
        for (actor, bounds) in self.actor_submissions.iter().zip(&self.actor_bounds) {
            let Some(bounds) = bounds.filter(|(minimum, maximum)| minimum != maximum) else {
                continue;
            };
            if !casters.get(actor.actor_index).copied().unwrap_or(false) {
                continue;
            }
            let mut batches: Vec<ShadowBatch> = Vec::new();
            let triangles = self
                .indices
                .get(actor.indices.clone())
                .unwrap_or_default()
                .chunks_exact(3);
            let surfaces = self
                .triangle_surfaces
                .get(actor.indices.start / 3..)
                .unwrap_or_default();
            for (triangle, &surface) in triangles.zip(surfaces) {
                let (Some(material), Some(&binding)) = (
                    self.materials.get(surface).filter(|material| {
                        material.mode == SurfaceMode::Opaque && !material.unlit && !material.mirror
                    }),
                    self.surface_bindings.get(surface),
                ) else {
                    continue;
                };
                let start = indices.len() as u32;
                indices.extend_from_slice(triangle);
                let end = indices.len() as u32;
                match batches.last_mut() {
                    Some(batch) if batch.binding == binding && batch.indices.end == start => {
                        batch.indices.end = end;
                    }
                    _ => batches.push(ShadowBatch {
                        indices: start..end,
                        binding,
                        masked: material.masked,
                    }),
                }
            }
            if !batches.is_empty() {
                result.push(ShadowCaster {
                    actor_index: actor.actor_index,
                    bounds,
                    batches,
                });
            }
        }
        result
    }

    /// Plans one pass. With a frustum, actors whose current bounds lie wholly
    /// outside it are left out; that changes no pixels.
    pub(super) fn plan(
        &self,
        camera_position: Vec3,
        frustum: Option<&ViewFrustum>,
        bindings: &[MaterialBinding],
    ) -> SubmissionPlan {
        let fallback = uses_fallback(&self.bsp_nodes, &self.triangle_nodes);
        let traversal = if fallback {
            (0..self.node_geometry.len()).collect()
        } else {
            traversal_order(&self.bsp_nodes, render_to_unreal(camera_position))
        };

        let mut children = Vec::new();
        let mut list0 = Vec::new();
        let mut list1 = Vec::new();
        let mut list2 = Vec::new();
        for node in traversal {
            let Some(geometry) = self
                .node_geometry
                .get(node)
                .filter(|geometry| !geometry.indices.is_empty())
            else {
                continue;
            };
            let Some(surface) = geometry.surface else {
                continue;
            };
            let Some(material) = self.materials.get(surface) else {
                continue;
            };
            let record = (node, surface, geometry.indices.as_slice());
            if material.mode == SurfaceMode::Backdrop && self.has_sky_zone {
                children.push(SpecialRecord::Backdrop(record));
            } else if material.portal && self.resolved_portals.contains(&surface) {
                children.push(SpecialRecord::Portal(record));
            } else if material.mirror {
                list0.push(record);
            } else if matches!(material.mode, SurfaceMode::Hidden | SurfaceMode::DepthOnly) {
                continue;
            } else if material.masked
                || matches!(
                    material.mode,
                    SurfaceMode::Translucent
                        | SurfaceMode::Modulated
                        | SurfaceMode::InverseAlpha
                        | SurfaceMode::InverseAlphaOccluding
                )
            {
                list2.push(record);
            } else {
                list1.push(record);
            }
        }

        // Retail uses a composite UObject key. OpenHP1 does not retain those
        // runtime object indices, so keep the existing deterministic binding
        // grouping for this pixel-neutral opaque list.
        list1.sort_by_key(|(_, surface, _)| self.surface_bindings.get(*surface).copied());

        let mut plan = SubmissionPlan {
            indices: Vec::with_capacity(self.indices.len()),
            commands: Vec::new(),
        };
        for child in children {
            match child {
                SpecialRecord::Portal((_, surface, indices)) => {
                    plan.push_special(surface, indices, SpecialKind::Portal, &self.materials)
                }
                SpecialRecord::Backdrop((_, surface, indices)) => {
                    plan.push_special(surface, indices, SpecialKind::Backdrop, &self.materials)
                }
            }
        }
        for (_, surface, indices) in list0 {
            plan.push_special(surface, indices, SpecialKind::Mirror, &self.materials);
        }
        for (_, surface, indices) in list1 {
            plan.push_geometry(
                surface,
                indices,
                GeometrySource::BspList1,
                &self.materials,
                &self.surface_bindings,
                bindings,
            );
        }
        self.push_actors(false, &mut plan, bindings, frustum);
        for (node, surface, indices) in list2.into_iter().rev() {
            plan.push_geometry(
                surface,
                indices,
                GeometrySource::BspList2 { node },
                &self.materials,
                &self.surface_bindings,
                bindings,
            );
        }
        self.push_actors(true, &mut plan, bindings, frustum);
        plan
    }

    /// The surface bindings of the last refresh, when `materials` bind the
    /// same way. Fields that do not reach a binding, such as the opacity of
    /// a fading actor, may differ.
    pub(super) fn surface_bindings_for(
        &self,
        materials: &[SurfaceMaterial],
        fallback_texture: usize,
        detail_textures: bool,
    ) -> Option<&[usize]> {
        let binding = |material: &SurfaceMaterial| {
            material_binding(*material, fallback_texture, detail_textures)
        };
        (self.materials.len() == materials.len()
            && self
                .materials
                .iter()
                .zip(materials)
                .all(|(old, new)| old == new || binding(old) == binding(new)))
        .then_some(&self.surface_bindings)
    }

    pub(super) fn refresh(&mut self, scene: &RenderScene, surface_bindings: Vec<usize>) -> bool {
        if scene.mesh.indices.len() != self.indices.len()
            || scene.mesh.triangle_surfaces.len() != self.triangle_surfaces.len()
            || scene.mesh.triangle_nodes.len() != self.triangle_nodes.len()
            || scene.mesh.bsp_nodes.len() != self.bsp_nodes.len()
            || scene.surface_materials.len() != self.materials.len()
            || surface_bindings.len() != self.surface_bindings.len()
        {
            return false;
        }
        let geometry_changed = self.indices != scene.mesh.indices
            || self.triangle_surfaces != scene.mesh.triangle_surfaces
            || self.triangle_nodes != scene.mesh.triangle_nodes
            || (uses_fallback(&self.bsp_nodes, &self.triangle_nodes)
                && fallback_triangle_count(&self.actor_submissions, self.triangle_surfaces.len())
                    != fallback_triangle_count(
                        &scene.actor_submissions,
                        scene.mesh.triangle_surfaces.len(),
                    ));
        if geometry_changed {
            self.node_geometry = node_geometry(scene);
            self.indices.clone_from(&scene.mesh.indices);
            self.triangle_surfaces
                .clone_from(&scene.mesh.triangle_surfaces);
            self.triangle_nodes.clone_from(&scene.mesh.triangle_nodes);
        }
        self.bsp_nodes.clone_from(&scene.mesh.bsp_nodes);
        if self.actor_submissions != scene.actor_submissions || geometry_changed {
            self.actor_submissions.clone_from(&scene.actor_submissions);
            self.actor_vertices =
                actor_vertex_ranges(&scene.mesh.indices, &scene.actor_submissions);
            self.actor_bounds.clear();
        }
        self.materials.clone_from(&scene.surface_materials);
        self.surface_bindings = surface_bindings;
        self.resolved_portals = scene
            .warp_portals
            .iter()
            .filter(|portal| portal.destination.is_some())
            .map(|portal| portal.surface)
            .collect();
        self.has_sky_zone = scene.sky_zone.is_some();
        true
    }

    fn push_actors(
        &self,
        translucent_pass: bool,
        plan: &mut SubmissionPlan,
        bindings: &[MaterialBinding],
        frustum: Option<&ViewFrustum>,
    ) {
        for (index, actor) in self
            .actor_submissions
            .iter()
            .enumerate()
            .filter(|(_, actor)| {
                actor.translucent_pass == translucent_pass
                    && !self.left_out.contains(&actor.actor_index)
            })
        {
            if let Some(frustum) = frustum
                && let Some(Some((minimum, maximum))) = self.actor_bounds.get(index)
                && frustum.excludes(*minimum, *maximum)
            {
                continue;
            }
            self.push_actor(actor, plan, bindings);
        }
    }

    /// Appends one actor's triangles to `plan` the way the actor passes do,
    /// for `Canvas.DrawActor`: its ordinary submissions, then its deferred
    /// translucent ones. Returns the range of commands it added.
    pub(super) fn plan_single_actor(
        &self,
        actor_index: usize,
        plan: &mut SubmissionPlan,
        bindings: &[MaterialBinding],
    ) -> Range<usize> {
        let start = plan.commands.len();
        for translucent_pass in [false, true] {
            for actor in self.actor_submissions.iter().filter(|actor| {
                actor.actor_index == actor_index && actor.translucent_pass == translucent_pass
            }) {
                self.push_actor(actor, plan, bindings);
            }
        }
        start..plan.commands.len()
    }

    fn push_actor(
        &self,
        actor: &ActorSubmission,
        plan: &mut SubmissionPlan,
        bindings: &[MaterialBinding],
    ) {
        let start_triangle = actor.indices.start / 3;
        let indices = self.indices.get(actor.indices.clone()).unwrap_or_default();
        let surfaces = self
            .triangle_surfaces
            .get(start_triangle..)
            .unwrap_or_default();
        let surfaces = &surfaces[..surfaces.len().min(indices.len() / 3)];
        let mut start = 0;
        for run in surfaces.chunk_by(|left, right| left == right) {
            let triangles = &indices[start * 3..(start + run.len()) * 3];
            start += run.len();
            let surface = run[0];
            let Some(material) = self
                .materials
                .get(surface)
                .filter(|material| material.mode != SurfaceMode::Hidden)
            else {
                continue;
            };
            if material.mirror {
                for triangle in triangles.chunks_exact(3) {
                    plan.push_special(surface, triangle, SpecialKind::Mirror, &self.materials);
                }
                continue;
            }
            plan.push_geometry(
                surface,
                triangles,
                GeometrySource::Actor {
                    actor_index: actor.actor_index,
                },
                &self.materials,
                &self.surface_bindings,
                bindings,
            );
        }
    }
}

fn actor_vertex_ranges(indices: &[u32], submissions: &[ActorSubmission]) -> Vec<Range<usize>> {
    submissions
        .iter()
        .map(|actor| {
            let indices = indices.get(actor.indices.clone()).unwrap_or_default();
            let minimum = indices.iter().min().map_or(0, |&index| index as usize);
            let maximum = indices.iter().max().map_or(0, |&index| index as usize + 1);
            minimum..maximum
        })
        .collect()
}

fn node_geometry(scene: &RenderScene) -> Vec<NodeGeometry> {
    let fallback = uses_fallback(&scene.mesh.bsp_nodes, &scene.mesh.triangle_nodes);
    let count = if fallback {
        fallback_triangle_count(&scene.actor_submissions, scene.mesh.triangle_surfaces.len())
    } else {
        scene.mesh.bsp_nodes.len()
    };
    let mut geometry = (0..count)
        .map(|_| NodeGeometry {
            indices: Vec::new(),
            surface: None,
        })
        .collect::<Vec<_>>();
    if fallback {
        for ((triangle, &surface), record) in scene
            .mesh
            .indices
            .chunks_exact(3)
            .zip(&scene.mesh.triangle_surfaces)
            .zip(&mut geometry)
        {
            record.indices.extend_from_slice(triangle);
            record.surface = Some(surface);
        }
    } else {
        for ((triangle, &surface), &node) in scene
            .mesh
            .indices
            .chunks_exact(3)
            .zip(&scene.mesh.triangle_surfaces)
            .zip(&scene.mesh.triangle_nodes)
        {
            if let Some(record) = geometry.get_mut(node) {
                record.indices.extend_from_slice(triangle);
                record.surface.get_or_insert(surface);
            }
        }
    }
    geometry
}

fn uses_fallback(bsp_nodes: &[BspNode], triangle_nodes: &[usize]) -> bool {
    bsp_nodes.is_empty() || triangle_nodes.is_empty()
}

fn fallback_triangle_count(actors: &[ActorSubmission], default: usize) -> usize {
    actors
        .iter()
        .map(|actor| actor.indices.start / 3)
        .min()
        .unwrap_or(default)
}

enum SpecialRecord<'a> {
    Portal((usize, usize, &'a [u32])),
    Backdrop((usize, usize, &'a [u32])),
}

enum SpecialKind {
    Portal,
    Mirror,
    Backdrop,
}

impl SubmissionPlan {
    fn push_geometry(
        &mut self,
        surface: usize,
        source: &[u32],
        owner: GeometrySource,
        materials: &[SurfaceMaterial],
        surface_bindings: &[usize],
        bindings: &[MaterialBinding],
    ) {
        let Some(&binding) = surface_bindings.get(surface) else {
            return;
        };
        let Some(material) = materials.get(surface).copied() else {
            return;
        };
        if bindings.get(binding).is_none() {
            return;
        }
        let start = self.indices.len() as u32;
        self.indices.extend_from_slice(source);
        let end = self.indices.len() as u32;
        if let Some(SubmissionCommand::Geometry {
            batch,
            source: previous,
        }) = self.commands.last_mut()
            && *previous == owner
            && batch.binding == binding
            && batch.pipeline == pipeline_index(material)
            && batch.no_smooth == material.no_smooth
        {
            batch.indices.end = end;
            return;
        }
        self.commands.push(SubmissionCommand::Geometry {
            batch: DrawBatch {
                indices: start..end,
                binding,
                pipeline: pipeline_index(material),
                no_smooth: material.no_smooth,
            },
            source: owner,
        });
    }

    fn push_special(
        &mut self,
        surface: usize,
        source: &[u32],
        kind: SpecialKind,
        materials: &[SurfaceMaterial],
    ) {
        let indices = self.append_indices(source);
        self.commands.push(match kind {
            SpecialKind::Portal => SubmissionCommand::Portal { surface, indices },
            SpecialKind::Mirror => SubmissionCommand::Mirror { surface, indices },
            SpecialKind::Backdrop => {
                let material = materials.get(surface).copied().unwrap_or_default();
                SubmissionCommand::Backdrop {
                    surface,
                    indices,
                    pipeline: usize::from(material.two_sided),
                    no_smooth: material.no_smooth,
                }
            }
        });
    }

    fn append_indices(&mut self, source: &[u32]) -> Range<u32> {
        let start = self.indices.len() as u32;
        self.indices.extend_from_slice(source);
        start..self.indices.len() as u32
    }
}

fn traversal_order(nodes: &[BspNode], camera: Vec3) -> Vec<usize> {
    fn visit(
        index: usize,
        nodes: &[BspNode],
        camera: Vec3,
        visited: &mut [bool],
        order: &mut Vec<usize>,
    ) {
        let Some(node) = nodes.get(index) else {
            return;
        };
        if std::mem::replace(&mut visited[index], true) {
            return;
        }
        let positive =
            Vec3::from_array(node.plane[..3].try_into().unwrap()).dot(camera) >= node.plane[3];
        let (near, far) = if positive {
            (node.front, node.back)
        } else {
            (node.back, node.front)
        };
        if let Ok(near) = usize::try_from(near) {
            visit(near, nodes, camera, visited, order);
        }
        let mut coplanar = Some(index);
        while let Some(current) = coplanar {
            if current != index && std::mem::replace(&mut visited[current], true) {
                break;
            }
            order.push(current);
            coplanar = nodes
                .get(current)
                .and_then(|node| usize::try_from(node.coplanar).ok());
        }
        if let Ok(far) = usize::try_from(far) {
            visit(far, nodes, camera, visited, order);
        }
    }

    let mut visited = vec![false; nodes.len()];
    let mut order = Vec::with_capacity(nodes.len());
    if !nodes.is_empty() {
        visit(0, nodes, camera, &mut visited, &mut order);
    }
    for index in 0..nodes.len() {
        visit(index, nodes, camera, &mut visited, &mut order);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(front: i32, back: i32, coplanar: i32) -> BspNode {
        BspNode {
            plane: [1.0, 0.0, 0.0, 0.0],
            zone_mask: 0,
            flags: 0,
            vertex_pool: 0,
            surface: 0,
            back,
            front,
            coplanar,
            collision_bound: -1,
            render_bound: -1,
            zones: [0; 2],
            vertex_count: 3,
            leaves: [-1; 2],
        }
    }

    fn binding(texture: usize) -> MaterialBinding {
        MaterialBinding {
            texture,
            macro_texture: texture,
            detail_texture: texture,
            no_smooth: false,
            pipeline: 0,
            macro_enabled: false,
            detail_enabled: false,
            lit: true,
        }
    }

    fn scene(
        indices: Range<u32>,
        triangle_surfaces: Vec<usize>,
        triangle_nodes: Vec<usize>,
        bsp_nodes: Vec<BspNode>,
        actor_submissions: Vec<ActorSubmission>,
        materials: Vec<SurfaceMaterial>,
    ) -> RenderScene {
        RenderScene {
            dynamic_lights: Vec::new(),
            light_animation: Default::default(),
            mesh: openhp1_scene::TriangleMesh {
                indices: indices.collect(),
                triangle_surfaces,
                triangle_nodes,
                bsp_nodes,
                ..Default::default()
            },
            textures: Vec::new(),
            lightmaps: Vec::new(),
            realtime_lightmaps: Vec::new(),
            coronas: Vec::new(),
            corona_visibility: Default::default(),
            actor_submissions,
            surface_materials: materials,
            transmission_masks: Default::default(),
            warp_portals: Vec::new(),
            sky_zone: None,
            light_rays: Vec::new(),
            vertex_opacities: Vec::new(),
            actor_lighting: Vec::new(),
        }
    }

    fn geometry(scene: RenderScene, surface_bindings: Vec<usize>) -> SubmissionGeometry {
        SubmissionGeometry::new(&scene, surface_bindings)
    }

    #[test]
    fn trace_keeps_coplanar_node_records_and_retail_device_actor_gates() {
        let materials = vec![
            SurfaceMaterial {
                masked: true,
                ..Default::default()
            },
            SurfaceMaterial {
                mode: SurfaceMode::Translucent,
                ..Default::default()
            },
            SurfaceMaterial::default(),
            SurfaceMaterial::default(),
            SurfaceMaterial {
                mode: SurfaceMode::AlphaBlended,
                ..Default::default()
            },
        ];
        let geometry = geometry(
            scene(
                0..18,
                vec![1, 0, 0, 2, 3, 4],
                vec![1, 0, 3, 2],
                vec![
                    node(1, 2, 3),
                    node(-1, -1, -1),
                    node(-1, -1, -1),
                    node(-1, -1, -1),
                ],
                vec![
                    ActorSubmission {
                        actor_index: 7,
                        indices: 12..15,
                        translucent_pass: false,
                    },
                    ActorSubmission {
                        actor_index: 8,
                        indices: 15..18,
                        translucent_pass: true,
                    },
                ],
                materials,
            ),
            vec![0, 1, 2, 3, 4],
        );
        let bindings = (0..5).map(binding).collect::<Vec<_>>();
        let plan = geometry.plan(-Vec3::Z, None, &bindings);
        let trace = plan
            .commands
            .iter()
            .filter_map(|command| match command {
                SubmissionCommand::Geometry { source, .. } => Some(*source),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            trace,
            [
                GeometrySource::BspList1,
                GeometrySource::Actor { actor_index: 7 },
                GeometrySource::BspList2 { node: 3 },
                GeometrySource::BspList2 { node: 0 },
                GeometrySource::BspList2 { node: 1 },
                GeometrySource::Actor { actor_index: 8 },
            ]
        );
        assert_eq!(
            plan.indices,
            [9, 10, 11, 12, 13, 14, 6, 7, 8, 3, 4, 5, 0, 1, 2, 15, 16, 17]
        );
    }

    #[test]
    fn all_traversal_children_precede_list_zero_mirror_overlays() {
        let mut geometry = geometry(
            scene(
                0..9,
                vec![0, 1, 2],
                vec![0, 1, 2],
                vec![node(-1, -1, 1), node(-1, -1, 2), node(-1, -1, -1)],
                Vec::new(),
                vec![
                    SurfaceMaterial {
                        mode: SurfaceMode::Backdrop,
                        ..Default::default()
                    },
                    SurfaceMaterial {
                        portal: true,
                        ..Default::default()
                    },
                    SurfaceMaterial {
                        mirror: true,
                        ..Default::default()
                    },
                ],
            ),
            vec![0, 1, 2],
        );
        geometry.resolved_portals = vec![1];
        geometry.has_sky_zone = true;
        let plan = geometry.plan(Vec3::ZERO, None, &[binding(0), binding(1), binding(2)]);

        assert!(matches!(
            plan.commands.as_slice(),
            [
                SubmissionCommand::Backdrop { surface: 0, .. },
                SubmissionCommand::Portal { surface: 1, .. },
                SubmissionCommand::Mirror { surface: 2, .. }
            ]
        ));
    }

    #[test]
    fn single_actor_plan_holds_only_that_actor_ordinary_then_translucent() {
        let geometry = geometry(
            scene(
                0..12,
                vec![0, 0, 0, 0],
                Vec::new(),
                Vec::new(),
                vec![
                    ActorSubmission {
                        actor_index: 7,
                        indices: 0..3,
                        translucent_pass: true,
                    },
                    ActorSubmission {
                        actor_index: 8,
                        indices: 3..6,
                        translucent_pass: false,
                    },
                    ActorSubmission {
                        actor_index: 7,
                        indices: 6..9,
                        translucent_pass: false,
                    },
                    ActorSubmission {
                        actor_index: 7,
                        indices: 9..12,
                        translucent_pass: true,
                    },
                ],
                vec![SurfaceMaterial::default()],
            ),
            vec![0],
        );
        let mut plan = SubmissionPlan {
            indices: Vec::new(),
            commands: Vec::new(),
        };

        let commands = geometry.plan_single_actor(7, &mut plan, &[binding(0)]);

        assert_eq!(commands, 0..plan.commands.len());
        assert_eq!(plan.indices, [6, 7, 8, 0, 1, 2, 9, 10, 11]);
    }

    #[test]
    fn actor_mirror_is_submitted_as_a_mirror() {
        let geometry = geometry(
            scene(
                0..3,
                vec![0],
                Vec::new(),
                Vec::new(),
                vec![ActorSubmission {
                    actor_index: 7,
                    indices: 0..3,
                    translucent_pass: false,
                }],
                vec![SurfaceMaterial {
                    mirror: true,
                    ..Default::default()
                }],
            ),
            vec![0],
        );
        let plan = geometry.plan(Vec3::ZERO, None, &[binding(0)]);

        assert!(matches!(
            plan.commands.as_slice(),
            [SubmissionCommand::Mirror { surface: 0, .. }]
        ));
        assert_eq!(plan.indices, [0, 1, 2]);
    }

    #[test]
    fn unresolved_portal_and_backdrop_fall_back_to_list_one() {
        let geometry = geometry(
            scene(
                0..6,
                vec![0, 1],
                vec![0, 1],
                vec![node(-1, -1, 1), node(-1, -1, -1)],
                Vec::new(),
                vec![
                    SurfaceMaterial {
                        mode: SurfaceMode::Backdrop,
                        ..Default::default()
                    },
                    SurfaceMaterial {
                        portal: true,
                        ..Default::default()
                    },
                ],
            ),
            vec![0, 1],
        );
        let plan = geometry.plan(Vec3::ZERO, None, &[binding(0), binding(1)]);

        assert!(plan.commands.iter().all(|command| matches!(
            command,
            SubmissionCommand::Geometry {
                source: GeometrySource::BspList1,
                ..
            }
        )));
        assert_eq!(plan.indices.len(), 6);
    }

    #[test]
    fn frustum_excludes_only_boxes_wholly_outside_the_view() {
        let view = glam::camera::rh::view::look_to_mat4(Vec3::ZERO, -Vec3::Z, Vec3::Y);
        let projection = glam::camera::rh::proj::directx::perspective(
            std::f32::consts::FRAC_PI_2,
            1.0,
            1.0,
            1000.0,
        );
        let frustum = ViewFrustum::from_view_projection(projection * view);
        let unit = Vec3::splat(1.0);
        assert!(!frustum.excludes(
            Vec3::new(0.0, 0.0, -10.0) - unit,
            Vec3::new(0.0, 0.0, -10.0) + unit
        ));
        assert!(frustum.excludes(
            Vec3::new(0.0, 0.0, 10.0) - unit,
            Vec3::new(0.0, 0.0, 10.0) + unit
        ));
        assert!(frustum.excludes(
            Vec3::new(50.0, 0.0, -10.0) - unit,
            Vec3::new(50.0, 0.0, -10.0) + unit
        ));
        assert!(frustum.excludes(
            Vec3::new(0.0, 0.0, -2000.0) - unit,
            Vec3::new(0.0, 0.0, -2000.0) + unit
        ));
        // A box straddling the left plane and the camera stays.
        assert!(!frustum.excludes(Vec3::new(-20.0, -1.0, -11.0), Vec3::new(-9.5, 1.0, 5.0)));
    }

    #[test]
    fn defers_invisible_depth_until_bsp_visibility_is_available() {
        let geometry = geometry(
            scene(
                0..9,
                vec![0, 1, 2],
                vec![0],
                vec![node(-1, -1, -1)],
                vec![
                    ActorSubmission {
                        actor_index: 7,
                        indices: 3..6,
                        translucent_pass: false,
                    },
                    ActorSubmission {
                        actor_index: 8,
                        indices: 6..9,
                        translucent_pass: true,
                    },
                ],
                vec![
                    SurfaceMaterial {
                        mode: SurfaceMode::DepthOnly,
                        ..Default::default()
                    },
                    SurfaceMaterial::default(),
                    SurfaceMaterial {
                        mode: SurfaceMode::Translucent,
                        ..Default::default()
                    },
                ],
            ),
            vec![0, 1, 2],
        );
        let plan = geometry.plan(Vec3::ZERO, None, &[binding(0), binding(1), binding(2)]);

        assert_eq!(plan.indices, [3, 4, 5, 6, 7, 8]);
        assert_eq!(
            plan.commands
                .iter()
                .filter_map(|command| match command {
                    SubmissionCommand::Geometry { source, .. } => Some(*source),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            [
                GeometrySource::Actor { actor_index: 7 },
                GeometrySource::Actor { actor_index: 8 }
            ]
        );
    }

    #[test]
    fn refresh_reuses_node_geometry_while_replacing_runtime_actor_records() {
        let mut geometry = geometry(
            scene(
                0..6,
                vec![0, 1],
                Vec::new(),
                Vec::new(),
                vec![ActorSubmission {
                    actor_index: 3,
                    indices: 3..6,
                    translucent_pass: false,
                }],
                vec![SurfaceMaterial::default(), SurfaceMaterial::default()],
            ),
            vec![0, 0],
        );
        let scene = scene(
            0..6,
            vec![0, 1],
            Vec::new(),
            Vec::new(),
            vec![ActorSubmission {
                actor_index: 3,
                indices: 3..6,
                translucent_pass: true,
            }],
            vec![SurfaceMaterial::default(), SurfaceMaterial::default()],
        );

        let node_geometry = geometry.node_geometry.as_ptr();
        let node_indices = geometry.node_geometry[0].indices.as_ptr();
        assert!(geometry.refresh(&scene, vec![0, 0]));
        assert_eq!(geometry.node_geometry.as_ptr(), node_geometry);
        assert_eq!(geometry.node_geometry[0].indices.as_ptr(), node_indices);
        let plan = geometry.plan(Vec3::ZERO, None, &[binding(0)]);
        assert!(matches!(
            plan.commands.last(),
            Some(SubmissionCommand::Geometry {
                source: GeometrySource::Actor { actor_index: 3 },
                ..
            })
        ));
    }

    #[test]
    fn refresh_rebuilds_fallback_geometry_when_actor_boundary_moves() {
        let materials = vec![SurfaceMaterial::default(); 3];
        let bsp_nodes = vec![node(-1, -1, -1)];
        let mut geometry = geometry(
            scene(
                0..9,
                vec![0, 1, 2],
                Vec::new(),
                bsp_nodes.clone(),
                vec![ActorSubmission {
                    actor_index: 7,
                    indices: 3..9,
                    translucent_pass: false,
                }],
                materials.clone(),
            ),
            vec![0; 3],
        );
        let scene = scene(
            0..9,
            vec![0, 1, 2],
            Vec::new(),
            bsp_nodes,
            vec![ActorSubmission {
                actor_index: 7,
                indices: 6..9,
                translucent_pass: false,
            }],
            materials,
        );

        assert!(geometry.refresh(&scene, vec![0; 3]));
        let plan = geometry.plan(Vec3::ZERO, None, &[binding(0)]);
        assert_eq!(plan.indices, (0..9).collect::<Vec<_>>());
        assert!(matches!(
            plan.commands.as_slice(),
            [
                SubmissionCommand::Geometry {
                    batch: DrawBatch { indices, .. },
                    source: GeometrySource::BspList1,
                },
                SubmissionCommand::Geometry {
                    source: GeometrySource::Actor { actor_index: 7 },
                    ..
                }
            ] if indices == &(0..6)
        ));
    }

    #[test]
    fn surface_bindings_survive_a_fade_but_not_a_binding_change() {
        let materials = vec![SurfaceMaterial::default(); 2];
        let geometry = geometry(
            scene(
                0..6,
                vec![0, 1],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                materials.clone(),
            ),
            vec![0, 0],
        );
        let mut faded = materials.clone();
        faded[1].opacity = 0.5;
        assert_eq!(
            geometry.surface_bindings_for(&faded, 1, true),
            Some(&[0, 0][..])
        );
        let changes: [fn(&mut SurfaceMaterial); 5] = [
            |material| material.texture = Some(0),
            |material| material.mode = SurfaceMode::Translucent,
            |material| material.two_sided = !material.two_sided,
            |material| material.no_smooth = !material.no_smooth,
            |material| material.unlit = !material.unlit,
        ];
        for change in changes {
            let mut changed = materials.clone();
            change(&mut changed[1]);
            assert_eq!(geometry.surface_bindings_for(&changed, 1, true), None);
        }
        assert_eq!(
            geometry.surface_bindings_for(&materials[..1], 1, true),
            None
        );
    }

    #[test]
    fn actor_triangles_batch_by_surface_run_and_skip_hidden_ones() {
        let materials = vec![
            SurfaceMaterial::default(),
            SurfaceMaterial {
                mode: SurfaceMode::Hidden,
                ..Default::default()
            },
            SurfaceMaterial {
                mirror: true,
                ..Default::default()
            },
        ];
        // The last surface has no material.
        let geometry = geometry(
            scene(
                0..24,
                vec![0, 0, 1, 0, 2, 2, 9, 0],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                materials.clone(),
            ),
            vec![0, 0, 0],
        );
        let mut plan = SubmissionPlan {
            indices: Vec::new(),
            commands: Vec::new(),
        };
        geometry.push_actor(
            &ActorSubmission {
                actor_index: 4,
                indices: 0..24,
                translucent_pass: false,
            },
            &mut plan,
            &[material_binding(materials[0], 0, false)],
        );
        assert_eq!(
            plan.indices,
            (0..6).chain(9..18).chain(21..24).collect::<Vec<u32>>()
        );
        let commands = plan
            .commands
            .iter()
            .map(|command| match command {
                SubmissionCommand::Geometry { batch, .. } => ("geometry", batch.indices.clone()),
                SubmissionCommand::Mirror { indices, .. } => ("mirror", indices.clone()),
                _ => panic!("unexpected command"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            commands,
            [
                ("geometry", 0..9),
                ("mirror", 9..12),
                ("mirror", 12..15),
                ("geometry", 15..18),
            ]
        );
    }
}
