// Scratch (not committed, volumetrics on): render one frame of a map from a given Unreal-space eye to a PPM.
use std::{env, error::Error, io::Write, sync::mpsc};

use glam::Vec3;
use openhp1_render::{
    Camera, DisplaySettings, Renderer, RendererMode, RendererSettings, unreal_to_render,
};
use openhp1_scene::LoadedScene;

const SIZE: [u32; 2] = [1024, 768];

fn main() -> Result<(), Box<dyn Error>> {
    let a = env::args().skip(1).collect::<Vec<_>>();
    let hp2 = a[0] == "hp2";
    let path = &a[1];
    let n = |i: usize| a[i].parse::<f32>().unwrap();
    let eye = Vec3::new(n(2), n(3), n(4));
    let target = Vec3::new(n(5), n(6), n(7));
    let out = &a[8];
    let mode = if a.iter().any(|v| v == "--classic") {
        RendererMode::Classic
    } else {
        RendererMode::Modern
    };
    let profile = if hp2 {
        openhp1_scene::GameProfile::HP2
    } else {
        openhp1_scene::GameProfile::HP1
    };
    let mut scene = LoadedScene::load(path.into(), &profile.settings())?;
    let camera0 = Camera::looking_at(unreal_to_render(eye), unreal_to_render(target), 30000.0);
    if a.iter().any(|v| v == "--lumos") {
        let zone = scene.zone_at(camera0.position);
        let changed = scene.update_lumos_surfaces(None, zone);
        for o in &scene.render.vertex_opacities {
            eprintln!(
                "op {:?} {} {:?}",
                o.vertices,
                o.opacity,
                &scene.render.mesh.positions[o.vertices.clone()]
            );
        }
        eprintln!(
            "lumos zone={zone} changed={changed} opacities={}",
            scene.render.vertex_opacities.len()
        );
    }
    for (i, v) in a.iter().enumerate() {
        if v == "--nolm" {
            for actor in scene
                .actors
                .iter()
                .filter(|actor| actor.name.eq_ignore_ascii_case(&a[i + 1]))
            {
                if let Some(render) = &actor.render {
                    for l in &mut scene.render.mesh.vertex_lightmaps[render.vertices.clone()] {
                        *l = None;
                    }
                }
            }
        }
        if v == "--hide" {
            for actor in scene
                .actors
                .iter()
                .filter(|actor| actor.name.eq_ignore_ascii_case(&a[i + 1]))
            {
                if let Some(render) = &actor.render {
                    eprintln!("hide {} {:?}", actor.name, render.vertices);
                    for p in &mut scene.render.mesh.positions[render.vertices.clone()] {
                        *p = Vec3::ZERO;
                    }
                }
            }
        }
        if v == "--lighttype" {
            let value: u8 = a[i + 2].parse().unwrap();
            let targets: Vec<usize> = scene
                .actors
                .iter()
                .enumerate()
                .filter(|(_, actor)| actor.name.eq_ignore_ascii_case(&a[i + 1]))
                .map(|(index, _)| index)
                .collect();
            for index in targets {
                eprintln!(
                    "lighttype {index} -> {}",
                    scene.set_light_type(index, value)?
                );
            }
            for index in scene.take_changed_lightmaps() {
                let _ = index;
            }
        }
        if v == "--collapse" {
            let (x, y) = a[i + 1].split_once("..").unwrap();
            for p in &mut scene.render.mesh.positions
                [x.parse::<usize>().unwrap()..y.parse::<usize>().unwrap()]
            {
                *p = Vec3::ZERO;
            }
        }
    }
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let settings = RendererSettings {
        mode,
        volumetric_lighting: !a.iter().any(|v| v == "--novol"),
        ..Default::default()
    };
    if a.iter().any(|v| v == "--sources") {
        let mut names = std::collections::BTreeMap::<String, (usize, String)>::new();
        for (surface, material) in scene.render.surface_materials.iter().enumerate() {
            if material.volumetric_source {
                let name = scene
                    .surface_texture_name(surface)
                    .unwrap_or("?")
                    .to_owned();
                let tris = scene
                    .render
                    .mesh
                    .triangle_surfaces
                    .iter()
                    .filter(|&&s| s == surface)
                    .count();
                let e = names
                    .entry(name)
                    .or_insert((0, format!("{:?}", material.mode)));
                e.0 += tris;
            }
        }
        for (name, (tris, mode)) in names {
            println!("SOURCE {name} {mode} tris={tris}");
        }
        println!(
            "has_sky_zone={} fake_backdrop_surfaces={}",
            scene.has_sky_zone, scene.fake_backdrop_surfaces
        );
    }
    let mut renderer = Renderer::new_with_settings(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        &scene.render,
        SIZE,
        settings,
    );
    if a.iter().any(|v| v == "--scatter") {
        renderer.set_volumetric_tuning(openhp1_render::VolumetricTuning {
            debug_view: openhp1_render::VolumetricDebugView::Scattering,
            ..Default::default()
        });
    }
    if a.iter().any(|v| v == "--nowin") {
        renderer.set_window_shafts(&scene.render, false);
    }
    let camera = Camera::looking_at(unreal_to_render(eye), unreal_to_render(target), 30000.0);
    let output = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = output.create_view(&Default::default());
    for _ in 0..3 {
        render_frame(
            &device,
            &queue,
            &mut renderer,
            &view,
            &camera,
            SIZE,
            mode,
            None,
        );
    }
    let size = (SIZE[0] * SIZE[1] * 4) as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE[0] * 4),
                rows_per_image: Some(SIZE[1]),
            },
        },
        output.size(),
    );
    queue.submit([encoder.finish()]);
    let (tx, rx) = mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely())?;
    rx.recv()??;
    let data = buffer.slice(..).get_mapped_range()?;
    let mut f = std::fs::File::create(out)?;
    write!(f, "P6\n{} {}\n255\n", SIZE[0], SIZE[1])?;
    for px in data.chunks_exact(4) {
        f.write_all(&px[..3])?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    output: &wgpu::TextureView,
    camera: &Camera,
    size: [u32; 2],
    mode: RendererMode,
    scene: Option<&openhp1_render::RenderScene>,
) -> openhp1_render::RenderStats {
    if let Some(scene) = scene {
        assert!(renderer.update_scene(queue, scene));
    }
    renderer.advance_time(1.0 / 60.0);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("OpenHP1 Modern benchmark frame"),
    });
    let stats = renderer.render(
        queue,
        &mut encoder,
        output,
        camera,
        openhp1_render::render_to_unreal(camera.position),
        size,
        DisplaySettings::for_mode(mode),
        [0.0, 0.0, 0.0, 1.0],
    );
    queue.submit([encoder.finish()]);
    stats
}
