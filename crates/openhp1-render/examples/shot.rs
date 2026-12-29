// Scratch (not committed): render one frame of a map from a given Unreal-space eye to a PPM.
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
    let direction = (target - eye).normalize();
    scene.light_actors(
        eye,
        openhp1_scene::Rotator {
            pitch: (direction.z.asin() * 65536.0 / std::f32::consts::TAU) as i32,
            yaw: (direction.y.atan2(direction.x) * 65536.0 / std::f32::consts::TAU) as i32,
            ..Default::default()
        },
        1.0,
        None,
    )?;
    if a.iter().any(|v| v == "--actors") {
        for (actor, lighting) in scene.actors.iter().zip(&scene.render.actor_lighting) {
            if let Some(lighting) = lighting {
                eprintln!(
                    "{} {} unlit={} lights={}",
                    actor.name,
                    actor.location,
                    lighting.unlit,
                    lighting.lighting.slots.len()
                );
            }
        }
    }
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let mut settings = RendererSettings {
        mode,
        ..Default::default()
    };
    settings.actor_pixel_lighting = !a.iter().any(|v| v == "--vertexlit");
    settings.global_illumination = !a.iter().any(|v| v == "--nogi");
    settings.window_light = !a.iter().any(|v| v == "--nowindows");
    settings.godrays = !a.iter().any(|value| value == "--norays");
    settings.dust = !a.iter().any(|value| value == "--nodust");
    settings.volumetric_lighting |= a.iter().any(|value| value == "--haze");
    settings.lamp_glow = !a.iter().any(|value| value == "--noglow");
    settings.actor_shadows = !a.iter().any(|v| v == "--noshadows");
    if a.iter().any(|v| v == "--noao") {
        settings.ambient_occlusion = openhp1_render::AmbientOcclusion::Off;
    }
    // Starts without gathered lights and rebuilds, as a spawn does mid-game.
    let reload = a.iter().any(|v| v == "--reload");
    let gathered = reload.then(|| std::mem::take(&mut scene.render.actor_lighting));
    // Starts without the last actors and textures and adds them after some
    // frames, as spawns do. `--warm` draws the same frames of the whole scene.
    let grow = a.iter().any(|v| v == "--grow");
    let warm = grow || a.iter().any(|v| v == "--warm");
    let whole = grow.then(|| {
        let whole = scene.render.clone();
        truncate(&mut scene.render);
        whole
    });
    let start = std::time::Instant::now();
    let mut renderer = Renderer::new_with_settings(
        &device,
        &queue,
        wgpu::TextureFormat::Rgba8Unorm,
        &scene.render,
        SIZE,
        settings,
    );
    if a.iter().any(|v| v == "--time") {
        eprintln!("renderer built in {:.0?}", start.elapsed());
    }
    // Applies the same settings again, as a drag of a menu slider does.
    if a.iter().any(|v| v == "--resettle") {
        let start = std::time::Instant::now();
        renderer.change_settings(&device, &queue, &scene.render, SIZE, settings);
        eprintln!("settings changed in {:.0?}", start.elapsed());
    }
    if let Some(gathered) = gathered {
        scene.render.actor_lighting = gathered;
        if !renderer.update_scene(&queue, &scene.render) {
            eprintln!("update_scene asked for a rebuild");
        }
        renderer.reload_geometry(&device, &queue, &scene.render, &[]);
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
    if warm {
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
    }
    if let Some(whole) = whole {
        scene.render = whole;
        if !renderer.update_scene_with_device(&device, &queue, &scene.render) {
            eprintln!("update_scene asked for a rebuild");
        }
        let start = std::time::Instant::now();
        renderer.reload_geometry(&device, &queue, &scene.render, &[]);
        eprintln!("grown in {:.1?}", start.elapsed());
    }
    // Lets things that move by themselves, such as dust, go on for a while.
    if let Some(at) = a.iter().position(|v| v == "--after") {
        renderer.advance_time(a[at + 1].parse()?);
    }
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
    if a.iter().any(|v| v == "--time") {
        const FRAMES: u32 = 200;
        let start = std::time::Instant::now();
        for _ in 0..FRAMES {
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
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        }
        eprintln!(
            "{:.2} ms per frame",
            start.elapsed().as_secs_f64() * 1000.0 / f64::from(FRAMES)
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

/// Drops the second half of the actors' triangles, the vertices only they
/// use, and two textures.
fn truncate(scene: &mut openhp1_render::RenderScene) {
    let mesh = &mut scene.mesh;
    let world = mesh.triangle_nodes.len();
    let middle = world + (mesh.triangle_surfaces.len() - world) / 2;
    scene
        .actor_submissions
        .retain(|actor| actor.indices.end <= middle * 3);
    let triangles = scene
        .actor_submissions
        .iter()
        .map(|actor| actor.indices.end / 3)
        .max()
        .unwrap_or(world);
    let before = mesh.positions.len();
    mesh.indices.truncate(triangles * 3);
    mesh.triangle_surfaces.truncate(triangles);
    let vertices = mesh
        .indices
        .iter()
        .max()
        .map_or(0, |&last| last as usize + 1);
    mesh.positions.truncate(vertices);
    mesh.normals.truncate(vertices);
    mesh.node_plane_normals.truncate(vertices);
    mesh.texture_coordinates.truncate(vertices);
    mesh.lightmap_coordinates.truncate(vertices);
    mesh.vertex_lightmaps.truncate(vertices);
    mesh.vertex_colors.truncate(vertices);
    mesh.vertex_surfaces.truncate(vertices);
    mesh.texture_pan_speeds.truncate(vertices);
    scene.textures.truncate(scene.textures.len() - 2);
    eprintln!("{vertices} of {before} vertices kept");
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
