//! The main-menu launcher's Options page: the original game files and
//! language, and the OpenHP graphics settings the game reads at startup.

use anyhow::{Result, anyhow};
use eframe::egui::{self, RichText};
use openhp1_package::{
    GameInstallation, GameSettings, configure_game_installation, resolve_game_installation,
};
use openhp1_render::{AmbientOcclusion, Antialiasing, RendererMode, ToneMapper};
use openhp1_runtime::ConsoleCommands;
use openhp1_shell::{ColorDepth, GraphicsSettings, HudScale, RESOLUTION_PRESETS};

use crate::{art, game::language_label};

/// The configured original game files.
pub(crate) struct GameFiles {
    pub(crate) settings: GameSettings,
    pub(crate) installation: Option<GameInstallation>,
    /// Why no installation is configured, or why the last change failed.
    pub(crate) problem: Option<String>,
}

impl GameFiles {
    pub(crate) fn resolve(settings: GameSettings) -> Self {
        match resolve_game_installation(&settings) {
            Ok(installation) => Self {
                settings,
                installation: Some(installation),
                problem: None,
            },
            Err(error) => Self {
                settings,
                installation: None,
                problem: Some(error.to_string()),
            },
        }
    }

    /// Asks for a game folder and remembers it when it is valid.
    fn choose_folder(&mut self) -> bool {
        let Some(root) = rfd::FileDialog::new()
            .set_title("Choose the original game folder")
            .pick_folder()
        else {
            return false;
        };
        self.configure(&root, None)
    }

    fn configure(&mut self, root: &std::path::Path, language: Option<&str>) -> bool {
        match configure_game_installation(&self.settings, root, language) {
            Ok(installation) => {
                self.installation = Some(installation);
                self.problem = None;
                true
            }
            Err(error) => {
                self.problem = Some(error.to_string());
                false
            }
        }
    }
}

pub(crate) struct OptionsPage {
    graphics: Result<Graphics, String>,
}

struct Graphics {
    console: ConsoleCommands,
    settings: GraphicsSettings,
}

impl OptionsPage {
    pub(crate) fn open(files: &GameFiles) -> Self {
        Self {
            graphics: Graphics::load(files),
        }
    }

    /// Writes the graphics settings to the game's INI.
    pub(crate) fn save(&self) -> Result<()> {
        match &self.graphics {
            Ok(graphics) => graphics
                .settings
                .save(&graphics.console)
                .map_err(|error| anyhow!("could not save the graphics settings: {error}")),
            Err(_) => Ok(()),
        }
    }

    pub(crate) fn ui(&mut self, ui: &mut egui::Ui, files: &mut GameFiles) {
        ui.label(RichText::new("Game files").heading().color(art::GOLD));
        ui.add_space(4.0);
        if self.game_files_ui(ui, files) {
            self.graphics = Graphics::load(files);
        }
        ui.add_space(12.0);
        ui.label(RichText::new("Graphics").heading().color(art::GOLD));
        ui.add_space(4.0);
        match &mut self.graphics {
            Ok(graphics) => graphics_ui(ui, &mut graphics.settings),
            Err(reason) => {
                ui.label(reason.as_str());
            }
        }
    }

    /// Shows the game folder and language. Returns whether they changed.
    fn game_files_ui(&mut self, ui: &mut egui::Ui, files: &mut GameFiles) -> bool {
        let mut changed = false;
        egui::Grid::new("game-files")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("Folder");
                ui.horizontal_wrapped(|ui| {
                    match &files.installation {
                        Some(installation) => {
                            ui.label(installation.root().display().to_string());
                        }
                        None => {
                            ui.label("Not chosen");
                        }
                    }
                    if ui.button("Choose…").clicked() {
                        changed |= files.choose_folder();
                    }
                });
                ui.end_row();

                if let Some(installation) = &files.installation {
                    let root = installation.root().to_path_buf();
                    let mut selected = installation.language().to_owned();
                    let languages = installation.available_languages().to_vec();
                    ui.label("Language");
                    let mut picked = false;
                    egui::ComboBox::from_id_salt("game-language")
                        .selected_text(language_label(&selected))
                        .show_ui(ui, |ui| {
                            for language in languages {
                                let label = language_label(&language);
                                picked |= ui
                                    .selectable_value(&mut selected, language, label)
                                    .changed();
                            }
                        });
                    ui.end_row();
                    if picked {
                        changed |= files.configure(&root, Some(&selected));
                    }
                }
            });
        if let Some(problem) = &files.problem {
            ui.label(RichText::new(problem).color(art::ERROR_TEXT));
        }
        changed
    }
}

impl Graphics {
    fn load(files: &GameFiles) -> Result<Self, String> {
        let Some(installation) = &files.installation else {
            return Err("Choose the game folder to change the graphics settings.".to_owned());
        };
        let console =
            ConsoleCommands::production(installation.root(), &files.settings, (1024, 768), vec![])
                .map_err(|error| format!("could not read the game settings: {error}"))?;
        let settings = GraphicsSettings::load(&console, None);
        Ok(Self { console, settings })
    }
}

fn graphics_ui(ui: &mut egui::Ui, settings: &mut GraphicsSettings) {
    egui::Grid::new("graphics")
        .num_columns(2)
        .spacing([16.0, 8.0])
        .show(ui, |ui| {
            ui.label("Renderer");
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut settings.renderer.mode,
                    RendererMode::Classic,
                    "Classic",
                );
                ui.selectable_value(&mut settings.renderer.mode, RendererMode::Modern, "Modern");
            });
            ui.end_row();

            ui.label("Resolution");
            choice(
                ui,
                "resolution",
                &mut settings.resolution,
                &RESOLUTION_PRESETS,
                |resolution| {
                    RESOLUTION_PRESETS
                        .iter()
                        .find(|(preset, _)| preset == resolution)
                        .map_or_else(
                            || format!("{}x{} (Custom)", resolution[0], resolution[1]),
                            |(_, label)| (*label).to_owned(),
                        )
                },
            );
            ui.end_row();

            ui.label("HUD scale").on_hover_text(
                "Enlarges the in-game HUD, such as subtitles and the cutscene \
                 hourglass, which the original draws at a fixed pixel size. \
                 Auto draws it as at the original's default 640x480.",
            );
            choice(
                ui,
                "hud scale",
                &mut settings.hud_scale,
                &[
                    (HudScale::RETAIL, "Retail"),
                    (HudScale::Auto, "Auto"),
                    (HudScale::Factor(1.5), "1.5x"),
                    (HudScale::Factor(2.0), "2x"),
                    (HudScale::Factor(3.0), "3x"),
                ],
                |scale| scale.label(),
            );
            ui.end_row();

            ui.label("Detail textures");
            ui.checkbox(&mut settings.renderer.detail_textures, "");
            ui.end_row();

            ui.label("Screen flashes");
            ui.checkbox(&mut settings.screen_flashes, "");
            ui.end_row();

            match settings.renderer.mode {
                RendererMode::Classic => {
                    ui.label("Brightness");
                    ui.add(egui::Slider::new(
                        &mut settings.classic_display.brightness,
                        0.2..=1.0,
                    ));
                    ui.end_row();

                    ui.label("Colour");
                    choice(
                        ui,
                        "colour",
                        &mut settings.color_depth,
                        &[
                            (ColorDepth::TrueColor, ColorDepth::TrueColor.label()),
                            (ColorDepth::Rgb565, ColorDepth::Rgb565.label()),
                        ],
                        |depth| depth.label().to_owned(),
                    );
                    ui.end_row();

                    ui.label("CRT effect");
                    ui.checkbox(&mut settings.renderer.crt_effect, "");
                    ui.end_row();
                }
                RendererMode::Modern => {
                    ui.label("Tone mapper");
                    choice(
                        ui,
                        "tone mapper",
                        &mut settings.renderer.tone_mapper,
                        &[
                            (ToneMapper::AgX, "AgX"),
                            (ToneMapper::Reinhard, "Reinhard"),
                            (ToneMapper::Aces, "ACES"),
                        ],
                        |tone_mapper| {
                            match tone_mapper {
                                ToneMapper::AgX => "AgX",
                                ToneMapper::Reinhard => "Reinhard",
                                ToneMapper::Aces => "ACES",
                            }
                            .to_owned()
                        },
                    );
                    ui.end_row();

                    let display = settings.modern_display_mut();
                    ui.label("Brightness");
                    ui.add(egui::Slider::new(&mut display.brightness, 0.2..=1.0));
                    ui.end_row();
                    ui.label("Contrast");
                    ui.add(egui::Slider::new(&mut display.contrast, 0.5..=2.0));
                    ui.end_row();

                    ui.label("Ambient occlusion");
                    choice(
                        ui,
                        "ambient occlusion",
                        &mut settings.renderer.ambient_occlusion,
                        &[
                            (AmbientOcclusion::Off, "Off"),
                            (AmbientOcclusion::Ssao, "SSAO"),
                            (AmbientOcclusion::XeGtao, "XeGTAO"),
                        ],
                        |ambient_occlusion| {
                            match ambient_occlusion {
                                AmbientOcclusion::Off => "Off",
                                AmbientOcclusion::Ssao => "SSAO",
                                AmbientOcclusion::XeGtao => "XeGTAO",
                            }
                            .to_owned()
                        },
                    );
                    ui.end_row();

                    ui.label("Anti-aliasing");
                    choice(
                        ui,
                        "anti-aliasing",
                        &mut settings.renderer.antialiasing,
                        &[
                            (Antialiasing::Off, Antialiasing::Off.label()),
                            (Antialiasing::Fxaa, Antialiasing::Fxaa.label()),
                            (Antialiasing::Smaa, Antialiasing::Smaa.label()),
                        ],
                        |antialiasing| antialiasing.label().to_owned(),
                    );
                    ui.end_row();

                    ui.label("Bloom");
                    ui.checkbox(&mut settings.renderer.bloom, "");
                    ui.end_row();

                    ui.label("Volumetric lighting");
                    ui.checkbox(&mut settings.renderer.volumetric_lighting, "");
                    ui.end_row();
                }
            }
        });
}

/// A drop-down of `options` for `value`, labelled by `label`.
fn choice<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
    label: impl Fn(&T) -> String,
) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(label(value))
        .show_ui(ui, |ui| {
            for (option, name) in options {
                ui.selectable_value(value, *option, *name);
            }
        });
}
