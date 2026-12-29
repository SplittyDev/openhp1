//! Soft beams of window light in the air, for the Modern renderer.
//!
//! Each window's light fills a slanted box. The boxes in view are drawn at half
//! resolution, and every pixel samples only the part of its ray inside one,
//! using the pictures and traced distances of [`WindowLight`]. A depth-aware
//! pass then adds the beams to the scene.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use super::{
    modern::HDR_FORMAT,
    window_light::{BeamBox, WindowLight},
};
use crate::Camera;

pub(super) const SHADER: &str = concat!(
    include_str!("../shaders/windows.wgsl"),
    include_str!("../shaders/window_beams.wgsl"),
);
/// Room around a box for its soft edges when culling.
const MARGIN: f32 = 80.0;
const BOX_ATTRIBUTES: [wgpu::VertexAttribute; 4] =
    wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BeamCamera {
    view_projection: [[f32; 4]; 4],
    inverse_view_projection: [[f32; 4]; 4],
    position: [f32; 4],
    forward: [f32; 4],
}

/// The half-size beams and the bindings that follow the viewport's size.
struct Target {
    view: wgpu::TextureView,
    march: wgpu::BindGroup,
    resolve: wgpu::BindGroup,
}

pub(super) struct WindowBeams {
    boxes: Vec<BeamBox>,
    box_buffer: wgpu::Buffer,
    camera: wgpu::Buffer,
    windows: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    march: wgpu::RenderPipeline,
    resolve: wgpu::RenderPipeline,
    target: Target,
    placeholder: wgpu::TextureView,
}

impl WindowBeams {
    /// `None` without windows to shine.
    pub(super) fn new(
        device: &wgpu::Device,
        size: [u32; 2],
        depth: &wgpu::TextureView,
        light: &WindowLight,
    ) -> Option<Self> {
        let boxes = light.beams();
        if boxes.is_empty() {
            return None;
        }
        let texture_entry = |binding, sample_type, view_dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let uniform_entry = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let unfiltered = wgpu::TextureSampleType::Float { filterable: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("OpenHP1 window beam layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                texture_entry(
                    1,
                    wgpu::TextureSampleType::Depth,
                    wgpu::TextureViewDimension::D2,
                ),
                texture_entry(2, unfiltered, wgpu::TextureViewDimension::D2),
            ],
        });
        let window_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("OpenHP1 window beam source layout"),
            entries: &[
                uniform_entry(15, wgpu::ShaderStages::FRAGMENT),
                texture_entry(
                    17,
                    wgpu::TextureSampleType::Float { filterable: true },
                    wgpu::TextureViewDimension::D2Array,
                ),
                texture_entry(18, unfiltered, wgpu::TextureViewDimension::D2Array),
                wgpu::BindGroupLayoutEntry {
                    binding: 19,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let windows = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("OpenHP1 window beam sources"),
            layout: &window_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 15,
                    resource: light.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: wgpu::BindingResource::TextureView(&light.picture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(&light.depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 19,
                    resource: wgpu::BindingResource::Sampler(&light.sampler),
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("OpenHP1 window beam shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("OpenHP1 window beam pipeline layout"),
            bind_group_layouts: &[Some(&layout), None, Some(&window_layout)],
            immediate_size: 0,
        });
        let pipeline = |label, vertex, fragment, buffers: &[_], cull_mode| {
            let add = wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    cull_mode,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend: Some(wgpu::BlendState {
                            color: add,
                            alpha: add,
                        }),
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // Only a box's far sides are drawn, so that it also shows from inside.
        let march = pipeline(
            "OpenHP1 window beam pipeline",
            "vertex_beam",
            "fragment_beam",
            &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<BeamBox>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &BOX_ATTRIBUTES,
            })],
            Some(wgpu::Face::Front),
        );
        let resolve = pipeline(
            "OpenHP1 window beam resolve pipeline",
            "vertex_screen",
            "fragment_resolve",
            &[],
            None,
        );
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("OpenHP1 window beam camera"),
            size: size_of::<BeamCamera>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let box_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("OpenHP1 window beam boxes"),
            contents: bytemuck::cast_slice(&boxes),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let placeholder = beam_texture(device, [1, 1]);
        let target = Target::new(device, &layout, size, depth, &camera, &placeholder);
        Some(Self {
            boxes,
            box_buffer,
            camera,
            windows,
            layout,
            march,
            resolve,
            target,
            placeholder,
        })
    }

    pub(super) fn resize(
        &mut self,
        device: &wgpu::Device,
        size: [u32; 2],
        depth: &wgpu::TextureView,
    ) {
        self.target = Target::new(
            device,
            &self.layout,
            size,
            depth,
            &self.camera,
            &self.placeholder,
        );
    }

    /// Adds the beams in view to `scene` and returns the draws it took.
    pub(super) fn render(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        camera: &Camera,
        size: [u32; 2],
    ) -> usize {
        let aspect = size[0] as f32 / size[1].max(1) as f32;
        let view_projection = camera.view_projection(aspect);
        let visible = self
            .boxes
            .iter()
            .enumerate()
            .filter(|(_, beam)| in_view(beam, &view_projection))
            .map(|(index, _)| index as u32)
            .collect::<Vec<_>>();
        if visible.is_empty() {
            return 0;
        }
        queue.write_buffer(
            &self.camera,
            0,
            bytemuck::bytes_of(&BeamCamera {
                view_projection: view_projection.to_cols_array_2d(),
                inverse_view_projection: view_projection.inverse().to_cols_array_2d(),
                position: camera.position.extend(1.0).to_array(),
                forward: camera.forward().extend(0.0).to_array(),
            }),
        );
        let mut pass = begin_pass(
            encoder,
            "OpenHP1 window beam pass",
            &self.target.view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        pass.set_pipeline(&self.march);
        pass.set_bind_group(0, &self.target.march, &[]);
        pass.set_bind_group(2, &self.windows, &[]);
        pass.set_vertex_buffer(0, self.box_buffer.slice(..));
        for &index in &visible {
            pass.draw(0..36, index..index + 1);
        }
        drop(pass);
        let mut pass = begin_pass(
            encoder,
            "OpenHP1 window beam resolve pass",
            scene,
            wgpu::LoadOp::Load,
        );
        pass.set_pipeline(&self.resolve);
        pass.set_bind_group(0, &self.target.resolve, &[]);
        pass.set_bind_group(2, &self.windows, &[]);
        pass.draw(0..3, 0..1);
        visible.len() + 1
    }
}

impl Target {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        size: [u32; 2],
        depth: &wgpu::TextureView,
        camera: &wgpu::Buffer,
        placeholder: &wgpu::TextureView,
    ) -> Self {
        let view = beam_texture(device, size.map(|size| size.div_ceil(2).max(1)));
        let bind = |beams| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("OpenHP1 window beam bind group"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: camera.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(depth),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(beams),
                    },
                ],
            })
        };
        Self {
            // The beams cannot be read while they are drawn.
            march: bind(placeholder),
            resolve: bind(&view),
            view,
        }
    }
}

fn beam_texture(device: &wgpu::Device, size: [u32; 2]) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("OpenHP1 window beams"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    label: &str,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Whether any of a box may be on screen.
fn in_view(beam: &BeamBox, view_projection: &Mat4) -> bool {
    let vector = |value: [f32; 4]| Vec3::new(value[0], value[1], value[2]);
    let (across, along) = (vector(beam.across), vector(beam.along));
    let light = vector(beam.direction) * beam.corner[3];
    let center = vector(beam.corner) + (across + along + light) * 0.5;
    let rows = view_projection.transpose();
    let (x, y, w) = (rows.x_axis, rows.y_axis, rows.w_axis);
    [w + x, w - x, w + y, w - y, w].into_iter().all(|plane| {
        let normal = plane.truncate();
        let extent = [across, along, light]
            .into_iter()
            .map(|side| normal.dot(side).abs() * 0.5)
            .sum::<f32>()
            + normal.length() * MARGIN;
        plane.dot(center.extend(1.0)) + extent >= 0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_boxes_touching_the_view_are_drawn() {
        let view = Camera::looking_at(Vec3::ZERO, Vec3::X, 30000.0).view_projection(1.5);
        let beam = |x: f32, z: f32| BeamBox {
            corner: [x, 100.0, z, 400.0],
            across: [0.0, 0.0, 100.0, 0.0],
            along: [0.0, 100.0, 0.0, 0.0],
            direction: [0.0, -1.0, 0.0, 0.0],
        };
        assert!(in_view(&beam(600.0, 0.0), &view));
        assert!(!in_view(&beam(-600.0, 0.0), &view));
        assert!(!in_view(&beam(600.0, 3000.0), &view));
        // Around the camera.
        assert!(in_view(&beam(0.0, -50.0), &view));
    }
}
