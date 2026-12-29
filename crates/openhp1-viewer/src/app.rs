use std::{path::PathBuf, time::Instant};

use anyhow::{Context, Result};
use eframe::{
    egui::{self, Key, Sense},
    wgpu,
};
use glam::{Vec2, Vec3};
use openhp1_render::{
    AmbientOcclusion, Antialiasing, Camera, DisplaySettings, RenderStats, Renderer, RendererMode,
    RendererSettings, SurfaceMode, ToneMapper, VolumetricDebugView, VolumetricTuning,
    unreal_to_render,
};
use openhp1_runtime::ScriptRuntime;
use openhp1_scene::{
    LoadedScene, Rotator, SceneActor, SceneObjectId, apply_runtime_actions, initialize_runtime,
    render_to_unreal,
};

use crate::target::ColorTarget;

const FRAME_TIMING_SAMPLE_SECONDS: f32 = 0.5;
const RESOLUTION_PRESETS: [[u32; 2]; 12] = [
    [512, 384],
    [640, 480],
    [800, 600],
    [1024, 768],
    [1280, 960],
    [1600, 1200],
    [1920, 1440],
    [2560, 1920],
    [1280, 720],
    [1920, 1080],
    [2560, 1440],
    [3840, 2160],
];

struct FrameTiming {
    accumulated_seconds: f32,
    sample_count: u32,
    average_seconds: f32,
}

impl Default for FrameTiming {
    fn default() -> Self {
        Self {
            accumulated_seconds: 0.0,
            sample_count: 0,
            average_seconds: 1.0 / 60.0,
        }
    }
}

impl FrameTiming {
    fn record(&mut self, frame_seconds: f32) {
        self.accumulated_seconds += frame_seconds;
        self.sample_count += 1;
        if self.accumulated_seconds >= FRAME_TIMING_SAMPLE_SECONDS {
            self.average_seconds = self.accumulated_seconds / self.sample_count as f32;
            self.accumulated_seconds = 0.0;
            self.sample_count = 0;
        }
    }
}

pub(crate) struct ViewerApp {
    state: eframe::egui_wgpu::RenderState,
    renderer: Renderer,
    target: ColorTarget,
    camera: Camera,
    movement_speed: f32,
    classic_brightness: f32,
    modern_agx_display: DisplaySettings,
    modern_reinhard_display: DisplaySettings,
    modern_aces_display: DisplaySettings,
    animations_playing: bool,
    animation_speed: f32,
    actor_filter: String,
    selected_actor: Option<usize>,
    selected_surface: Option<usize>,
    scene: LoadedScene,
    runtime: ScriptRuntime,
    player_touch_position: Option<Vec3>,
    last_frame: Instant,
    frame_timing: FrameTiming,
    render_stats: RenderStats,
    load_error: Option<String>,
    renderer_settings: RendererSettings,
    volumetric_tuning: VolumetricTuning,
    fixed_resolution: Option<[u32; 2]>,
    vertices_dirty: bool,
}

impl ViewerApp {
    pub(crate) fn new(
        context: &eframe::CreationContext<'_>,
        mut scene: LoadedScene,
        renderer_settings: RendererSettings,
    ) -> Result<Self> {
        let runtime = initialize_runtime(&mut scene)?;
        scene.light_actors(Vec3::ZERO, Rotator::default(), 0.0, None)?;
        let state = context
            .wgpu_render_state
            .clone()
            .context("the viewer requires eframe's wgpu renderer")?;
        let size = [800, 600];
        let target = ColorTarget::new(&state, size);
        let renderer = Renderer::new_with_settings(
            &state.device,
            &state.queue,
            wgpu::TextureFormat::Rgba8Unorm,
            &scene.render,
            size,
            renderer_settings,
        );
        let bounds = renderer.bounds();
        let radius = bounds.radius().max(100.0);
        let center = bounds.center();
        let classic_display = DisplaySettings::for_mode(RendererMode::Classic);
        // UE1 levels are commonly subtractive: the playable space is carved
        // inside solid BSP, so an exterior overview only sees the outer hull.
        let camera = Camera::looking_at(center, center - Vec3::Z, (radius * 10.0).max(10_000.0));
        Ok(Self {
            state,
            renderer,
            target,
            camera,
            movement_speed: (radius * 0.35).max(200.0),
            classic_brightness: classic_display.brightness,
            modern_agx_display: DisplaySettings::for_tone_mapper(ToneMapper::AgX),
            modern_reinhard_display: DisplaySettings::for_tone_mapper(ToneMapper::Reinhard),
            modern_aces_display: DisplaySettings::for_tone_mapper(ToneMapper::Aces),
            animations_playing: true,
            animation_speed: 1.0,
            actor_filter: String::new(),
            selected_actor: None,
            selected_surface: None,
            scene,
            runtime,
            player_touch_position: None,
            last_frame: Instant::now(),
            frame_timing: FrameTiming::default(),
            render_stats: RenderStats::default(),
            load_error: None,
            renderer_settings,
            volumetric_tuning: VolumetricTuning::default(),
            fixed_resolution: None,
            vertices_dirty: false,
        })
    }

    fn display_settings(&self) -> DisplaySettings {
        match self.renderer_settings.mode {
            RendererMode::Classic => DisplaySettings {
                brightness: self.classic_brightness,
                ..DisplaySettings::for_mode(RendererMode::Classic)
            },
            RendererMode::Modern => self.modern_display(),
        }
    }

    fn modern_display(&self) -> DisplaySettings {
        match self.renderer_settings.tone_mapper {
            ToneMapper::AgX => self.modern_agx_display,
            ToneMapper::Reinhard => self.modern_reinhard_display,
            ToneMapper::Aces => self.modern_aces_display,
        }
    }

    fn modern_display_mut(&mut self) -> &mut DisplaySettings {
        match self.renderer_settings.tone_mapper {
            ToneMapper::AgX => &mut self.modern_agx_display,
            ToneMapper::Reinhard => &mut self.modern_reinhard_display,
            ToneMapper::Aces => &mut self.modern_aces_display,
        }
    }

    fn load_level(&mut self, path: PathBuf, viewport_size: [u32; 2]) {
        let (scene, runtime) =
            match LoadedScene::load(path, &openhp1_scene::GameProfile::HP1.settings()).and_then(
                |mut scene| {
                    let runtime = initialize_runtime(&mut scene)?;
                    scene.light_actors(Vec3::ZERO, Rotator::default(), 0.0, None)?;
                    Ok((scene, runtime))
                },
            ) {
                Ok(scene) => scene,
                Err(error) => {
                    self.load_error = Some(format!("{error:#}"));
                    return;
                }
            };
        let renderer = Renderer::new_with_settings(
            &self.state.device,
            &self.state.queue,
            wgpu::TextureFormat::Rgba8Unorm,
            &scene.render,
            viewport_size,
            self.renderer_settings,
        );
        let bounds = renderer.bounds();
        let radius = bounds.radius().max(100.0);
        let center = bounds.center();
        self.camera = Camera::looking_at(center, center - Vec3::Z, (radius * 10.0).max(10_000.0));
        self.movement_speed = (radius * 0.35).max(200.0);
        self.renderer = renderer;
        self.scene = scene;
        self.runtime = runtime;
        self.player_touch_position = None;
        self.actor_filter.clear();
        self.selected_actor = None;
        self.selected_surface = None;
        self.render_stats = RenderStats::default();
        self.last_frame = Instant::now();
        self.frame_timing = FrameTiming::default();
        self.load_error = None;
    }

    fn rebuild_renderer(&mut self, viewport_size: [u32; 2]) {
        self.renderer.change_settings(
            &self.state.device,
            &self.state.queue,
            &self.scene.render,
            viewport_size,
            self.renderer_settings,
        );
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) -> (Option<PathBuf>, bool) {
        let previous_renderer_settings = self.renderer_settings;
        let current_level = self
            .scene
            .levels
            .iter()
            .position(|level| level == &self.scene.path)
            .unwrap_or(0);
        let mut selected_level = current_level;

        ui.heading("OpenHP1");
        egui::CollapsingHeader::new("Level")
            .default_open(true)
            .show(ui, |ui| {
                egui::ComboBox::from_id_salt("level selector")
                    .width(ui.available_width())
                    .selected_text(level_name(&self.scene.levels[current_level]))
                    .show_ui(ui, |ui| {
                        for (index, path) in self.scene.levels.iter().enumerate() {
                            ui.selectable_value(&mut selected_level, index, level_name(path));
                        }
                    });
                ui.small(self.scene.path.display().to_string());
                if let Some(error) = &self.load_error {
                    ui.colored_label(egui::Color32::RED, error);
                }
            });
        egui::CollapsingHeader::new("Renderer")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("renderer settings").show(ui, |ui| {
                    ui.label("Mode");
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut self.renderer_settings.mode,
                            RendererMode::Classic,
                            "Classic",
                        );
                        ui.selectable_value(
                            &mut self.renderer_settings.mode,
                            RendererMode::Modern,
                            "Modern",
                        );
                    });
                    ui.end_row();

                    ui.label("Resolution");
                    let target_size = self.target.size();
                    egui::ComboBox::from_id_salt("viewer resolution selector")
                        .selected_text(match self.fixed_resolution {
                            Some([width, height]) => format!("{width} x {height}"),
                            None => format!("Auto ({} x {})", target_size[0], target_size[1]),
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.fixed_resolution,
                                None,
                                "Auto (viewport)",
                            );
                            for [width, height] in RESOLUTION_PRESETS {
                                ui.selectable_value(
                                    &mut self.fixed_resolution,
                                    Some([width, height]),
                                    format!("{width} x {height}"),
                                );
                            }
                        });
                    ui.end_row();

                    if self.renderer_settings.mode == RendererMode::Modern {
                        ui.label("Tone mapper");
                        egui::ComboBox::from_id_salt("tone mapper selector")
                            .selected_text(tone_mapper_name(self.renderer_settings.tone_mapper))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.renderer_settings.tone_mapper,
                                    ToneMapper::AgX,
                                    "AgX",
                                );
                                ui.selectable_value(
                                    &mut self.renderer_settings.tone_mapper,
                                    ToneMapper::Reinhard,
                                    "Reinhard",
                                );
                                ui.selectable_value(
                                    &mut self.renderer_settings.tone_mapper,
                                    ToneMapper::Aces,
                                    "ACES",
                                );
                            });
                        ui.end_row();
                    }

                    ui.label("Brightness");
                    let brightness = match self.renderer_settings.mode {
                        RendererMode::Classic => &mut self.classic_brightness,
                        RendererMode::Modern => &mut self.modern_display_mut().brightness,
                    };
                    ui.add(egui::Slider::new(brightness, 0.2..=1.0));
                    ui.end_row();

                    if self.renderer_settings.mode == RendererMode::Classic {
                        ui.label("CRT effect");
                        ui.checkbox(&mut self.renderer_settings.crt_effect, "Enabled");
                        ui.end_row();
                    }

                    if self.renderer_settings.mode == RendererMode::Modern {
                        ui.label("Contrast");
                        ui.add(egui::Slider::new(
                            &mut self.modern_display_mut().contrast,
                            0.5..=2.0,
                        ));
                        ui.end_row();

                        ui.label("Ambient occlusion");
                        egui::ComboBox::from_id_salt("ambient occlusion selector")
                            .selected_text(match self.renderer_settings.ambient_occlusion {
                                AmbientOcclusion::Off => "Off",
                                AmbientOcclusion::Ssao => "SSAO",
                                AmbientOcclusion::XeGtao => "XeGTAO",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.renderer_settings.ambient_occlusion,
                                    AmbientOcclusion::Off,
                                    "Off",
                                );
                                ui.selectable_value(
                                    &mut self.renderer_settings.ambient_occlusion,
                                    AmbientOcclusion::Ssao,
                                    "SSAO",
                                );
                                ui.selectable_value(
                                    &mut self.renderer_settings.ambient_occlusion,
                                    AmbientOcclusion::XeGtao,
                                    "XeGTAO",
                                );
                            });
                        ui.end_row();

                        ui.label("Anti-aliasing");
                        egui::ComboBox::from_id_salt("anti-aliasing selector")
                            .selected_text(self.renderer_settings.antialiasing.label())
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut self.renderer_settings.antialiasing,
                                    Antialiasing::Off,
                                    "Off",
                                );
                                ui.selectable_value(
                                    &mut self.renderer_settings.antialiasing,
                                    Antialiasing::Fxaa,
                                    "FXAA",
                                );
                                ui.selectable_value(
                                    &mut self.renderer_settings.antialiasing,
                                    Antialiasing::Smaa,
                                    "SMAA",
                                );
                            });
                        ui.end_row();

                        ui.label("Effects");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut self.renderer_settings.bloom, "Bloom");
                            ui.checkbox(
                                &mut self.renderer_settings.volumetric_lighting,
                                "Volumetrics",
                            );
                        });
                        ui.end_row();

                        ui.label("Lighting");
                        ui.vertical(|ui| {
                            ui.checkbox(
                                &mut self.renderer_settings.global_illumination,
                                "Bounced light",
                            );
                            ui.checkbox(&mut self.renderer_settings.window_light, "Window light");
                            ui.checkbox(&mut self.renderer_settings.godrays, "Godrays");
                            ui.checkbox(&mut self.renderer_settings.dust, "Dust");
                            ui.checkbox(&mut self.renderer_settings.lamp_glow, "Lamp glow");
                            ui.checkbox(
                                &mut self.renderer_settings.actor_pixel_lighting,
                                "Actor pixel lighting",
                            );
                            ui.checkbox(&mut self.renderer_settings.actor_shadows, "Actor shadows");
                        });
                        ui.end_row();
                    }
                });
            });
        if self.renderer_settings.mode == RendererMode::Modern
            && self.renderer_settings.volumetric_lighting
        {
            egui::CollapsingHeader::new("Volumetric tuning")
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("View");
                        egui::ComboBox::from_id_salt("volumetric debug view")
                            .selected_text(self.volumetric_tuning.debug_view.label())
                            .show_ui(ui, |ui| {
                                for view in VolumetricDebugView::ALL {
                                    ui.selectable_value(
                                        &mut self.volumetric_tuning.debug_view,
                                        view,
                                        view.label(),
                                    );
                                }
                            });
                    });
                    match self.volumetric_tuning.debug_view {
                        VolumetricDebugView::Composite => {}
                        VolumetricDebugView::Scattering => {
                            ui.small("Volumetric contribution on black");
                        }
                        VolumetricDebugView::ApertureMask => {
                            ui.small("White transmits; black blocks");
                        }
                        VolumetricDebugView::DirectionalVisibility => {
                            ui.small("Green is visible to the light; red is blocked");
                        }
                        VolumetricDebugView::LocalVisibility => {
                            ui.small("Nearest local light: green visible, red blocked");
                        }
                    }
                    ui.separator();
                    ui.strong("Window shafts");
                    egui::Grid::new("shaft tuning").show(ui, |ui| {
                        ui.label("Intensity");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.shaft_intensity,
                            0.0..=32.0,
                        ));
                        ui.end_row();
                        ui.label("Downward tilt");
                        ui.add(
                            egui::Slider::new(
                                &mut self.volumetric_tuning.shaft_tilt_degrees,
                                0.0..=60.0,
                            )
                            .suffix("°"),
                        );
                        ui.end_row();
                        ui.label("Saturation");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.shaft_saturation,
                            0.0..=3.0,
                        ));
                        ui.end_row();
                        ui.label("Anisotropy");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.shaft_anisotropy,
                            0.0..=1.0,
                        ));
                        ui.end_row();
                        ui.label("Projection");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.shaft_projection,
                            0.0..=0.08,
                        ));
                        ui.end_row();
                    });
                    ui.separator();
                    ui.strong("Dust");
                    egui::Grid::new("dust tuning").show(ui, |ui| {
                        ui.label("Size");
                        ui.add(
                            egui::Slider::new(&mut self.volumetric_tuning.dust_size, 0.5..=12.0)
                                .suffix(" px"),
                        );
                        ui.end_row();
                        ui.label("Density");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.dust_density,
                            0..=128,
                        ));
                        ui.end_row();
                        ui.label("Opacity");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.dust_opacity,
                            0.0..=4.0,
                        ));
                        ui.end_row();
                        ui.label("Drift");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.dust_speed,
                            0.0..=20.0,
                        ));
                        ui.end_row();
                    });
                    ui.separator();
                    ui.strong("Haze");
                    egui::Grid::new("haze tuning").show(ui, |ui| {
                        ui.label("Size");
                        ui.add(
                            egui::Slider::new(&mut self.volumetric_tuning.haze_size, 5.0..=500.0)
                                .logarithmic(true)
                                .suffix(" u"),
                        );
                        ui.end_row();
                        ui.label("Density");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.haze_density,
                            0.0..=4.0,
                        ));
                        ui.end_row();
                        ui.label("Opacity");
                        ui.add(egui::Slider::new(
                            &mut self.volumetric_tuning.haze_opacity,
                            0.0..=1.0,
                        ));
                        ui.end_row();
                        ui.label("Speed");
                        ui.add(
                            egui::Slider::new(&mut self.volumetric_tuning.haze_speed, 0.0..=50.0)
                                .suffix(" u/s"),
                        );
                        ui.end_row();
                    });
                });
        }
        egui::CollapsingHeader::new(format!("Actors ({})", self.scene.actors.len()))
            .default_open(false)
            .show(ui, |ui| self.actor_inspector(ui));
        egui::CollapsingHeader::new("Selected surface")
            .default_open(true)
            .show(ui, |ui| self.surface_inspector(ui));
        egui::CollapsingHeader::new("Performance")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("performance statistics").show(ui, |ui| {
                    ui.label("FPS");
                    ui.label(format!("{:.1}", self.frame_timing.average_seconds.recip()));
                    ui.end_row();
                    ui.label("Frame time");
                    ui.label(format!(
                        "{:.2} ms",
                        self.frame_timing.average_seconds * 1_000.0
                    ));
                    ui.end_row();
                });
            });
        egui::CollapsingHeader::new("Rendering")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("rendering statistics").show(ui, |ui| {
                    ui.label("Visible BSP surfaces");
                    ui.label(self.scene.visible_bsp_surfaces.to_string());
                    ui.end_row();
                    ui.label("Visible meshes");
                    ui.label(self.scene.actor_meshes.to_string());
                    ui.end_row();
                    ui.label("Animated meshes");
                    ui.label(self.scene.animated_actor_meshes.to_string());
                    ui.end_row();
                    ui.label("Draw calls");
                    ui.label(self.render_stats.draw_calls.to_string());
                    ui.end_row();
                    ui.label("Triangles");
                    ui.label((self.scene.render.mesh.indices.len() / 3).to_string());
                    ui.end_row();
                });
                if self.scene.render.mesh.indices.is_empty() {
                    ui.colored_label(egui::Color32::YELLOW, "This map contains no BSP geometry.");
                }
            });
        egui::CollapsingHeader::new("Memory")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("memory statistics").show(ui, |ui| {
                    ui.label("Textures");
                    ui.label(self.scene.render.textures.len().to_string());
                    ui.end_row();
                    ui.label("Texture memory");
                    ui.label(mebibytes(self.render_stats.texture_memory_bytes));
                    ui.end_row();
                    ui.label("Lightmaps");
                    ui.label(self.scene.render.lightmaps.len().to_string());
                    ui.end_row();
                    ui.label("Lightmap memory");
                    ui.label(mebibytes(self.render_stats.lightmap_memory_bytes));
                    ui.end_row();
                });
            });
        egui::CollapsingHeader::new("World / Level")
            .default_open(true)
            .show(ui, |ui| {
                egui::Grid::new("world statistics").show(ui, |ui| {
                    ui.label("Points");
                    ui.label(self.scene.points.to_string());
                    ui.end_row();
                    ui.label("BSP nodes");
                    ui.label(self.scene.nodes.to_string());
                    ui.end_row();
                    ui.label("Surfaces");
                    ui.label(self.scene.surfaces.to_string());
                    ui.end_row();
                    ui.label("Zone ID");
                    ui.label(self.scene.zone_at(self.camera.position).to_string());
                    ui.end_row();
                    ui.label("Sky zone");
                    ui.label(if self.scene.has_sky_zone { "yes" } else { "no" });
                    ui.end_row();
                });
            });
        egui::CollapsingHeader::new("Materials")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("material statistics").show(ui, |ui| {
                    ui.label("Textured");
                    ui.label(self.scene.textured_surfaces.to_string());
                    ui.end_row();
                    ui.label("Masked");
                    ui.label(self.scene.masked_surfaces.to_string());
                    ui.end_row();
                    ui.label("Translucent");
                    ui.label(self.scene.translucent_surfaces.to_string());
                    ui.end_row();
                    ui.label("Modulated");
                    ui.label(self.scene.modulated_surfaces.to_string());
                    ui.end_row();
                    ui.label("Fake backdrops");
                    ui.label(self.scene.fake_backdrop_surfaces.to_string());
                    ui.end_row();
                });
            });
        egui::CollapsingHeader::new("View")
            .default_open(true)
            .show(ui, |ui| {
                ui.checkbox(&mut self.animations_playing, "Play animations");
                ui.add(
                    egui::Slider::new(&mut self.animation_speed, 0.1..=2.0).text("Animation speed"),
                );
                ui.label("Drag to look");
                ui.label("Click to inspect a surface");
                ui.label("WASD move · Q/E down/up");
                ui.label("Hold Shift to move faster");
            });
        (
            (selected_level != current_level).then(|| self.scene.levels[selected_level].clone()),
            self.renderer_settings != previous_renderer_settings,
        )
    }

    fn actor_inspector(&mut self, ui: &mut egui::Ui) {
        ui.add(
            egui::TextEdit::singleline(&mut self.actor_filter)
                .hint_text("Filter name, class, or mesh"),
        );
        let query = self.actor_filter.trim().to_ascii_lowercase();
        let matching = self
            .scene
            .actors
            .iter()
            .enumerate()
            .filter_map(|(index, actor)| actor_matches(actor, &query).then_some(index))
            .collect::<Vec<_>>();
        let mut selected = self.selected_actor;
        egui::ScrollArea::vertical()
            .id_salt("actor list")
            .max_height(220.0)
            .show_rows(
                ui,
                ui.spacing().interact_size.y,
                matching.len(),
                |ui, rows| {
                    for &index in &matching[rows] {
                        let actor = &self.scene.actors[index];
                        ui.selectable_value(
                            &mut selected,
                            Some(index),
                            format!("{} — {}", actor.name, actor.class_name),
                        );
                    }
                },
            );
        self.selected_actor = selected.filter(|index| matching.binary_search(index).is_ok());
        ui.small(format!("{} matching", matching.len()));

        let Some(actor) = self
            .selected_actor
            .and_then(|index| self.scene.actors.get(index))
        else {
            return;
        };
        ui.separator();
        ui.strong(&actor.name);
        egui::Grid::new("actor details")
            .num_columns(2)
            .show(ui, |ui| {
                detail_row(ui, "Object", object_id_label(&actor.id));
                detail_row(
                    ui,
                    "Class",
                    actor.class.as_ref().map_or_else(
                        || actor.class_name.clone(),
                        |id| format!("{} ({})", actor.class_name, object_id_label(id)),
                    ),
                );
                detail_row(ui, "Location (UE)", format_vec3(actor.location));
                detail_row(
                    ui,
                    "Rotation",
                    format!(
                        "{}, {}, {}",
                        actor.rotation.pitch, actor.rotation.yaw, actor.rotation.roll
                    ),
                );
                detail_row(ui, "PrePivot", format_vec3(actor.pre_pivot));
                detail_row(ui, "Draw scale", format!("{:.3}", actor.draw_scale));
                detail_row(ui, "Draw type", actor.draw_type.to_string());
                detail_row(ui, "Hidden", yes_no(actor.hidden));
                detail_row(ui, "Unlit", yes_no(actor.unlit));
                detail_row(
                    ui,
                    "Mesh",
                    actor.mesh.as_ref().map_or_else(
                        || "none".to_owned(),
                        |id| {
                            format!(
                                "{} ({})",
                                actor.mesh_name.as_deref().unwrap_or("<unnamed>"),
                                object_id_label(id)
                            )
                        },
                    ),
                );
                detail_row(
                    ui,
                    "Animation",
                    actor.animation.as_ref().map_or_else(
                        || "none".to_owned(),
                        |animation| {
                            format!(
                                "{} · {:.3} · {:.3}/s · {} frames",
                                animation.sequence,
                                animation.phase,
                                animation.rate,
                                animation.frame_count
                            )
                        },
                    ),
                );
                detail_row(
                    ui,
                    "Geometry",
                    actor.render.as_ref().map_or_else(
                        || "none".to_owned(),
                        |render| {
                            format!(
                                "{} vertices · {} triangles",
                                render.vertices.len(),
                                render.indices.len() / 3
                            )
                        },
                    ),
                );
            });
        for diagnostic in &actor.diagnostics {
            ui.label(format!("Diagnostic: {diagnostic}"));
        }
    }

    fn surface_inspector(&self, ui: &mut egui::Ui) {
        let Some(surface) = self.selected_surface else {
            ui.small("Click a visible surface to inspect its material.");
            return;
        };
        let Some(material) = self.scene.render.surface_materials.get(surface) else {
            ui.small("The selected surface is no longer available.");
            return;
        };
        egui::Grid::new("selected surface details").show(ui, |ui| {
            detail_row(ui, "Surface", surface.to_string());
            detail_row(
                ui,
                "Texture",
                self.scene
                    .surface_texture_name(surface)
                    .unwrap_or("none")
                    .to_owned(),
            );
            detail_row(
                ui,
                "Texture image",
                material
                    .texture
                    .map_or_else(|| "none".to_owned(), |index| index.to_string()),
            );
            detail_row(ui, "Mode", format!("{:?}", material.mode));
            detail_row(ui, "Masked", yes_no(material.masked));
            detail_row(
                ui,
                "Transmission mask",
                yes_no(material.texture.is_some_and(|texture| {
                    self.scene.render.transmission_masks.contains_key(&texture)
                })),
            );
            detail_row(ui, "Volumetric source", yes_no(material.volumetric_source));
        });
    }

    fn update_camera(&mut self, ui: &egui::Ui, response: &egui::Response, delta_time: f32) {
        if response.dragged() {
            let drag = ui.input(|input| input.pointer.delta());
            self.camera.yaw += drag.x * 0.004;
            self.camera.pitch = (self.camera.pitch - drag.y * 0.004).clamp(-1.55, 1.55);
        }
        if !response.hovered() {
            return;
        }

        let (mut movement, fast) = ui.input(|input| {
            let mut movement = Vec3::ZERO;
            movement.z +=
                (input.key_down(Key::W) as u8 as f32) - (input.key_down(Key::S) as u8 as f32);
            movement.x +=
                (input.key_down(Key::D) as u8 as f32) - (input.key_down(Key::A) as u8 as f32);
            movement.y +=
                (input.key_down(Key::E) as u8 as f32) - (input.key_down(Key::Q) as u8 as f32);
            (movement, input.modifiers.shift)
        });
        movement = movement.normalize_or_zero();
        let speed = self.movement_speed * if fast { 4.0 } else { 1.0 };
        self.camera.position += (self.camera.forward() * movement.z
            + self.camera.right() * movement.x
            + Vec3::Y * movement.y)
            * speed
            * delta_time;
    }

    fn update_animations(&mut self, delta_time: f32) {
        let delta_time = delta_time * self.animation_speed;
        match self.scene.tick_textures(delta_time) {
            Ok((changed, materials_changed)) => {
                if materials_changed {
                    self.renderer.reload_scene(
                        &self.state.device,
                        &self.state.queue,
                        &self.scene.render,
                    );
                } else if !self.renderer.update_textures(
                    &self.state.device,
                    &self.state.queue,
                    &self.scene.render.textures,
                    &changed,
                ) {
                    self.animations_playing = false;
                    self.load_error = Some("animation changed the scene textures".to_owned());
                }
            }
            Err(error) => {
                self.animations_playing = false;
                self.load_error = Some(format!("texture animation failed: {error:#}"));
            }
        }
        if !self.animations_playing {
            return;
        }
        let completed = match self
            .scene
            .tick_animations_with_completions(delta_time, false)
        {
            Ok((true, completed)) => {
                self.vertices_dirty = true;
                completed
            }
            Ok((false, completed)) => completed,
            Err(error) => {
                self.animations_playing = false;
                self.load_error = Some(format!("animation failed: {error:#}"));
                Vec::new()
            }
        };
        for (actor, delta) in self.scene.take_root_motions() {
            let actions = match self.runtime.apply_root_motion(actor, delta.to_array()) {
                Ok(actions) => actions,
                Err(error) => {
                    self.load_error = Some(format!("root motion failed: {error}"));
                    break;
                }
            };
            match apply_runtime_actions(&mut self.scene, &mut self.runtime, actions) {
                Ok((_, _, true)) => self.vertices_dirty = true,
                Ok(_) => {}
                Err(error) => {
                    self.load_error = Some(format!("root motion failed: {error:#}"));
                    break;
                }
            }
        }
        for actor in completed {
            let actions = match self.runtime.animation_finished(actor) {
                Ok(actions) => actions,
                Err(error) => {
                    self.load_error = Some(format!("animation callback failed: {error}"));
                    break;
                }
            };
            match apply_runtime_actions(&mut self.scene, &mut self.runtime, actions) {
                Ok((_, _, true)) => self.vertices_dirty = true,
                Ok(_) => {}
                Err(error) => {
                    self.load_error = Some(format!("animation callback failed: {error:#}"));
                    break;
                }
            }
        }
        if !self.animations_playing {
            return;
        }
        if let Err(error) = openhp1_scene::sync_runtime_pose(&self.scene, &mut self.runtime) {
            self.animations_playing = false;
            self.load_error = Some(format!("animation pose sync failed: {error:#}"));
            return;
        }
    }

    fn update_runtime(&mut self, delta_time: f32) {
        let mut actions = match self.runtime.tick(delta_time) {
            Ok(actions) => actions,
            Err(error) => {
                self.load_error = Some(format!("runtime tick failed: {error}"));
                return;
            }
        };
        if self.player_touch_position != Some(self.camera.position) {
            self.player_touch_position = Some(self.camera.position);
            match self
                .runtime
                .update_player_touches(render_to_unreal(self.camera.position).to_array())
            {
                Ok(touch_actions) => actions.extend(touch_actions),
                Err(error) => {
                    self.load_error = Some(format!("player touch update failed: {error}"));
                }
            }
        }
        match apply_runtime_actions(&mut self.scene, &mut self.runtime, actions) {
            Ok((_, _, true)) => self.vertices_dirty = true,
            Ok(_) => {}
            Err(error) => {
                self.load_error = Some(format!("runtime action failed: {error:#}"));
            }
        }
    }

    /// Lights the drawn actors for this frame, as the game does. Lights fade
    /// in and out as actors walk, so they must be gathered every frame.
    fn light_actors(&mut self, delta_time: f32, viewport_size: [u32; 2]) {
        let drawn = self
            .renderer
            .drawn_actors(&self.scene.render, &self.camera, viewport_size);
        match self.scene.light_actors(
            render_to_unreal(self.camera.position),
            camera_rotation(&self.camera),
            delta_time,
            drawn.as_deref(),
        ) {
            Ok(changed) => self.vertices_dirty |= changed,
            Err(error) => {
                self.load_error = Some(format!("actor lighting failed: {error:#}"));
            }
        }
    }

    fn update_vertices(&mut self) {
        self.vertices_dirty = false;
        let changed_lightmaps = self.scene.take_changed_lightmaps();
        let scene_updated = self
            .renderer
            .update_scene(&self.state.queue, &self.scene.render);
        let lightmaps_updated = scene_updated
            && self.renderer.update_lightmaps(
                &self.state.queue,
                &self.scene.render.lightmaps,
                &changed_lightmaps,
            );
        if !scene_updated || !lightmaps_updated {
            self.renderer
                .reload_scene(&self.state.device, &self.state.queue, &self.scene.render);
        }
    }
}

/// The camera's view as an Unreal rotation.
fn camera_rotation(camera: &Camera) -> Rotator {
    let units = |radians: f32| (radians * 65536.0 / std::f32::consts::TAU) as i32;
    Rotator {
        pitch: units(camera.pitch),
        yaw: units(camera.yaw),
        roll: units(camera.roll),
    }
}

impl eframe::App for ViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let frame_time = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.frame_timing.record(frame_time);
        let delta_time = frame_time.min(0.1);
        self.renderer.advance_time(delta_time);

        let full_height = ui.available_height();
        ui.horizontal(|ui| {
            ui.set_min_height(full_height);
            let (requested_level, renderer_settings_changed) = ui
                .vertical(|ui| {
                    ui.set_width(300.0);
                    egui::ScrollArea::vertical()
                        .show(ui, |ui| self.sidebar(ui))
                        .inner
                })
                .inner;
            ui.separator();

            let available = ui.available_size().max(egui::vec2(1.0, 1.0));
            let pixels_per_point = ui.ctx().pixels_per_point();
            let size = [
                (available.x * pixels_per_point).round().max(1.0) as u32,
                (available.y * pixels_per_point).round().max(1.0) as u32,
            ];
            let render_size = self.fixed_resolution.unwrap_or(size);
            self.target.resize(&self.state, render_size);
            if let Some(path) = requested_level {
                self.load_level(path, render_size);
            } else if renderer_settings_changed {
                self.rebuild_renderer(render_size);
            }
            self.renderer.set_volumetric_tuning(self.volumetric_tuning);
            self.renderer.resize(&self.state.device, render_size);
            let source_size = egui::vec2(render_size[0] as f32, render_size[1] as f32);
            let response = ui
                .centered_and_justified(|ui| {
                    ui.add(
                        egui::Image::new((self.target.id, source_size))
                            .fit_to_exact_size(available)
                            .sense(Sense::click_and_drag()),
                    )
                })
                .inner;
            self.update_camera(ui, &response, delta_time);
            if response.clicked_by(egui::PointerButton::Primary)
                && let Some(position) = response.interact_pointer_pos()
            {
                let uv = (position - response.rect.min) / response.rect.size();
                let ndc = Vec2::new(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
                let direction = camera_ray(
                    &self.camera,
                    ndc,
                    render_size[0] as f32 / render_size[1].max(1) as f32,
                );
                self.selected_surface = pick_surface(
                    &self.scene.render,
                    self.camera.position,
                    direction,
                    self.camera.far,
                );
            }
            self.update_animations(delta_time);
            self.update_runtime(delta_time);
            self.light_actors(delta_time, render_size);
            if self.vertices_dirty {
                self.update_vertices();
            }

            let mut encoder =
                self.state
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("OpenHP1 frame"),
                    });
            self.render_stats = self.renderer.render(
                &self.state.queue,
                &mut encoder,
                &self.target.view,
                &self.camera,
                openhp1_render::render_to_unreal(self.camera.position),
                render_size,
                self.display_settings(),
                [0.0, 0.0, 0.0, 1.0],
            );
            self.state.queue.submit([encoder.finish()]);
        });
        ui.ctx().request_repaint();
    }
}

fn level_name(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn mebibytes(bytes: usize) -> String {
    format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
}

fn tone_mapper_name(tone_mapper: ToneMapper) -> &'static str {
    match tone_mapper {
        ToneMapper::AgX => "AgX",
        ToneMapper::Reinhard => "Reinhard",
        ToneMapper::Aces => "ACES",
    }
}

fn actor_matches(actor: &SceneActor, query: &str) -> bool {
    query.is_empty()
        || actor.name.to_ascii_lowercase().contains(query)
        || actor.class_name.to_ascii_lowercase().contains(query)
        || actor
            .mesh_name
            .as_deref()
            .is_some_and(|mesh| mesh.to_ascii_lowercase().contains(query))
        || actor.id.export_index.to_string().contains(query)
}

fn detail_row(ui: &mut egui::Ui, label: &str, value: impl Into<egui::WidgetText>) {
    ui.label(label);
    ui.label(value);
    ui.end_row();
}

fn object_id_label(id: &SceneObjectId) -> String {
    let package = std::path::Path::new(&id.package)
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_else(|| id.package.as_str().into());
    format!("{package}#{}", id.export_index)
}

fn format_vec3(value: Vec3) -> String {
    format!("{:.2}, {:.2}, {:.2}", value.x, value.y, value.z)
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn camera_ray(camera: &Camera, ndc: Vec2, aspect: f32) -> Vec3 {
    let forward = camera.forward();
    let right = camera.right();
    let up = right.cross(forward).normalize_or_zero();
    let vertical = (camera.vertical_fov * 0.5).tan();
    (forward + right * ndc.x * vertical * aspect + up * ndc.y * vertical).normalize_or_zero()
}

// ponytail: Viewer picking is click-only; replace this linear scan if large scenes measure poorly.
fn pick_surface(
    scene: &openhp1_render::RenderScene,
    origin: Vec3,
    direction: Vec3,
    maximum_distance: f32,
) -> Option<usize> {
    scene
        .mesh
        .indices
        .chunks_exact(3)
        .zip(&scene.mesh.triangle_surfaces)
        .filter_map(|(triangle, &surface)| {
            let material = scene.surface_materials.get(surface)?;
            if matches!(material.mode, SurfaceMode::Hidden | SurfaceMode::DepthOnly) {
                return None;
            }
            let &[a, b, c] = triangle else {
                return None;
            };
            let [Some(a), Some(b), Some(c)] = [a, b, c].map(|index| {
                scene
                    .mesh
                    .positions
                    .get(index as usize)
                    .copied()
                    .map(unreal_to_render)
            }) else {
                return None;
            };
            let distance = ray_triangle_distance(origin, direction, a, b, c)?;
            (distance <= maximum_distance).then_some((distance, surface))
        })
        .min_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, surface)| surface)
}

fn ray_triangle_distance(origin: Vec3, direction: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let edge_ab = b - a;
    let edge_ac = c - a;
    let perpendicular = direction.cross(edge_ac);
    let determinant = edge_ab.dot(perpendicular);
    if determinant.abs() <= 0.000_001 {
        return None;
    }
    let inverse_determinant = determinant.recip();
    let origin_to_a = origin - a;
    let u = origin_to_a.dot(perpendicular) * inverse_determinant;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let crossed = origin_to_a.cross(edge_ab);
    let v = direction.dot(crossed) * inverse_determinant;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = edge_ac.dot(crossed) * inverse_determinant;
    (distance >= 0.0).then_some(distance)
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use openhp1_render::{Camera, unreal_to_render};

    use super::{FrameTiming, camera_rotation, ray_triangle_distance};

    #[test]
    fn camera_rotation_looks_along_the_camera() {
        let toward = Vec3::new(3.0, -2.0, 1.5).normalize();
        let camera = Camera::looking_at(Vec3::ZERO, unreal_to_render(toward), 100.0);
        let [forward, ..] = camera_rotation(&camera).axes();
        assert!((forward - toward).length() < 0.001, "{forward} {toward}");
    }

    #[test]
    fn frame_timing_updates_only_after_half_a_second() {
        let mut timing = FrameTiming::default();

        timing.record(0.25);
        assert_eq!(timing.average_seconds, 1.0 / 60.0);

        timing.record(0.25);
        assert_eq!(timing.average_seconds, 0.25);
    }

    #[test]
    fn ray_triangle_distance_hits_only_the_triangle_area() {
        let origin = Vec3::ZERO;
        let direction = -Vec3::Z;
        let a = Vec3::new(-1.0, -1.0, -2.0);
        let b = Vec3::new(1.0, -1.0, -2.0);
        let c = Vec3::new(0.0, 1.0, -2.0);

        assert_eq!(ray_triangle_distance(origin, direction, a, b, c), Some(2.0));
        assert_eq!(
            ray_triangle_distance(origin + Vec3::X * 2.0, direction, a, b, c),
            None
        );
    }
}
