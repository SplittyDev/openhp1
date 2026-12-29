//! What stands in the light of the windows, for the Modern renderer.
//!
//! [`WindowLight`] traces the static world once per level. Actors and moving
//! brushes change, so the ones in the light of the windows in view are drawn
//! into a depth map per window every frame. A window's light is parallel, so
//! its map lies flat across the window and needs no perspective.

use std::ops::Range;

use glam::{Mat4, Vec3};

use crate::{Camera, RenderScene};

use super::{
    actor_shadow::{Face, caster, face, face_layout, index_buffer, pipelines},
    submission::{ShadowBatch, SubmissionGeometry},
    window_beams::in_view,
    window_light::{BeamBox, SHADOW_SLOTS, WindowLight},
};

pub(super) struct WindowShadows {
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::RenderPipeline; 2],
    /// One per layer of the light's shadow texture.
    layers: Vec<Face>,
    boxes: Vec<BeamBox>,
    indices: wgpu::Buffer,
    index_capacity: usize,
    /// Whether each scene actor blocks window light, by actor index.
    casters: Vec<bool>,
}

impl WindowShadows {
    /// `None` without windows to shine.
    pub(super) fn new(
        device: &wgpu::Device,
        texture_layout: &wgpu::BindGroupLayout,
        scene: &RenderScene,
        light: &WindowLight,
    ) -> Option<Self> {
        if !light.shines() {
            return None;
        }
        let layout = face_layout(device);
        let index_capacity = scene.mesh.indices.len().max(1);
        let shadows = Self {
            pipelines: pipelines(device, &layout, texture_layout),
            layout,
            layers: Vec::new(),
            boxes: Vec::new(),
            indices: index_buffer(device, index_capacity),
            index_capacity,
            casters: Vec::new(),
        };
        Some(shadows.rebuilt(device, scene, light))
    }

    /// Follows a rebuild of the scene's geometry or the windows.
    pub(super) fn rebuilt(
        mut self,
        device: &wgpu::Device,
        scene: &RenderScene,
        light: &WindowLight,
    ) -> Self {
        self.layers = (0..light.shadow_texture.depth_or_array_layers())
            .map(|layer| face(device, &self.layout, &light.shadow_texture, layer))
            .collect();
        self.boxes = light.beams();
        self.grow(device, scene);
        self
    }

    /// Follows a scene with more triangles.
    pub(super) fn grow(&mut self, device: &wgpu::Device, scene: &RenderScene) {
        if scene.mesh.indices.len() > self.index_capacity {
            self.index_capacity = scene.mesh.indices.len();
            self.indices = index_buffer(device, self.index_capacity);
        }
        self.update_scene(scene);
    }

    pub(super) fn update_scene(&mut self, scene: &RenderScene) {
        self.casters.clear();
        self.casters
            .extend((0..scene.actor_lighting.len()).map(|actor| caster(scene, actor).is_some()));
        for actor in &scene.actor_submissions {
            if moving_brush(scene, &actor.indices) {
                if self.casters.len() <= actor.actor_index {
                    self.casters.resize(actor.actor_index + 1, false);
                }
                self.casters[actor.actor_index] = true;
            }
        }
    }

    /// Draws what stands in the light of the windows in view and returns the
    /// draws it took.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light: &mut WindowLight,
        camera: &Camera,
        view_projection: &Mat4,
        geometry: &SubmissionGeometry,
        vertex_buffers: [&wgpu::Buffer; 2],
        material_bind_groups: &[wgpu::BindGroup],
    ) -> usize {
        let actors = geometry
            .actor_bounds()
            .filter(|(actor, _)| self.casters.get(*actor).copied().unwrap_or(false))
            .collect::<Vec<_>>();
        let mut lit = self
            .boxes
            .iter()
            .filter(|beam| in_view(beam, view_projection))
            .filter_map(|beam| {
                let window = beam.across[3] as usize;
                let projection = light.shadow_projection(window);
                let mut filled = [Vec3::INFINITY, Vec3::NEG_INFINITY];
                let blocking = actors
                    .iter()
                    .filter(|(_, bounds)| {
                        let blocked = blocks(&projection, beam.corner[3], *bounds);
                        if let Some([minimum, maximum]) = blocked {
                            filled = [filled[0].min(minimum), filled[1].max(maximum)];
                        }
                        blocked.is_some()
                    })
                    .copied()
                    .collect::<Vec<_>>();
                let nearest = blocking
                    .iter()
                    .map(|(_, (minimum, maximum))| {
                        camera
                            .position
                            .distance(camera.position.clamp(*minimum, *maximum))
                    })
                    .min_by(f32::total_cmp)?;
                Some((nearest, window, filled, projection, blocking))
            })
            .collect::<Vec<_>>();
        lit.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        lit.truncate(SHADOW_SLOTS.min(self.layers.len()));

        let mut wanted = vec![false; self.casters.len()];
        for (actor, _) in lit.iter().flat_map(|(.., blocking)| blocking) {
            wanted[*actor] = true;
        }
        let mut indices = Vec::new();
        let casters = geometry.shadow_casters(&wanted, &mut indices);
        if indices.len() > self.index_capacity {
            lit.clear();
        }
        light.set_shadows(
            queue,
            lit.iter().map(|(_, window, filled, ..)| (*window, *filled)),
        );
        if lit.is_empty() {
            return 0;
        }
        queue.write_buffer(&self.indices, 0, bytemuck::cast_slice(&indices));

        let mut draw_calls = 0;
        for ((.., projection, blocking), layer) in lit.iter().zip(&self.layers) {
            queue.write_buffer(
                &layer.uniform,
                0,
                bytemuck::bytes_of(&projection.to_cols_array_2d()),
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("OpenHP1 window shadow pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &layer.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &layer.bind_group, &[]);
            pass.set_vertex_buffer(0, vertex_buffers[0].slice(..));
            pass.set_vertex_buffer(1, vertex_buffers[1].slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            let batches = casters
                .iter()
                .filter(|caster| {
                    blocking
                        .iter()
                        .any(|(actor, _)| *actor == caster.actor_index)
                })
                .flat_map(|caster| &caster.batches);
            for ShadowBatch {
                indices,
                binding,
                masked,
            } in batches
            {
                pass.set_pipeline(&self.pipelines[usize::from(*masked)]);
                pass.set_bind_group(1, &material_bind_groups[*binding], &[]);
                pass.draw_indexed(Range::clone(indices), 0, 0..1);
                draw_calls += 1;
            }
        }
        draw_calls
    }
}

/// Whether an actor is a moving brush, which has light maps like the world.
fn moving_brush(scene: &RenderScene, indices: &Range<usize>) -> bool {
    scene
        .mesh
        .indices
        .get(indices.clone())
        .and_then(|indices| indices.first())
        .and_then(|&vertex| scene.mesh.vertex_lightmaps.get(vertex as usize))
        .is_some_and(Option::is_some)
}

/// The part of clip space that `bounds` fills, if anything there may stand in
/// the light that `projection` maps to it and that reaches `reach` units.
fn blocks(projection: &Mat4, reach: f32, (minimum, maximum): (Vec3, Vec3)) -> Option<[Vec3; 2]> {
    let center = projection.transform_point3((minimum + maximum) * 0.5);
    let half = (maximum - minimum) * 0.5;
    let extent = projection.x_axis.truncate().abs() * half.x
        + projection.y_axis.truncate().abs() * half.y
        + projection.z_axis.truncate().abs() * half.z;
    let (low, high) = (center - extent, center + extent);
    let far = reach / super::window_light::RANGE;
    (low.cmple(Vec3::new(1.0, 1.0, far)).all() && high.cmpge(Vec3::new(-1.0, -1.0, 0.0)).all())
        .then_some([low, high])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_actors_in_the_light_block_it() {
        // Light along -Z through a window two units wide at the origin.
        let range = super::super::window_light::RANGE;
        let projection = Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0 / range));
        let at = |x: f32, z: f32| {
            (
                Vec3::new(x - 0.5, -0.5, z - 0.5),
                Vec3::new(x + 0.5, 0.5, z),
            )
        };
        assert!(blocks(&projection, 100.0, at(0.0, -50.0)).is_some());
        assert!(blocks(&projection, 100.0, at(1.4, -50.0)).is_some());
        assert!(blocks(&projection, 100.0, at(1.6, -50.0)).is_none());
        // Behind the window, and past where the light ends.
        assert!(blocks(&projection, 100.0, at(0.0, 10.0)).is_none());
        assert!(blocks(&projection, 100.0, at(0.0, -120.0)).is_none());
    }
}
