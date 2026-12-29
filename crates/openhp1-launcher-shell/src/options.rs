//! The main-menu launcher's Options page: the original game files and
//! language, and the OpenHP graphics settings the game reads at startup.

use anyhow::{Result, anyhow};
use eframe::egui::{self, RichText};
use openhp1_installer::GameDisc;
use openhp1_package::{
    GameInstallation, GameSettings, configure_game_installation, resolve_game_installation,
};
use openhp1_render::{AmbientOcclusion, Antialiasing, RendererMode, ToneMapper};
use openhp1_runtime::ConsoleCommands;
use openhp1_shell::{ColorDepth, GraphicsSettings, HudScale, RESOLUTION_PRESETS};

use crate::{art, game::language_label, import::ImportJob};

/// The configured original game files.
pub(crate) struct GameFiles {
    pub(crate) settings: GameSettings,
    pub(crate) installation: Option<GameInstallation>,
    /// Why no installation is configured, or why the last change failed.
    pub(crate) problem: Option<String>,
    /// The game being unpacked from its disc.
    import: Option<ImportJob>,
}

impl GameFiles {
    pub(crate) fn resolve(settings: GameSettings) -> Self {
        match resolve_game_installation(&settings) {
            Ok(installation) => Self {
                settings,
                installation: Some(installation),
                problem: None,
                import: None,
            },
            Err(error) => Self {
                settings,
                installation: None,
                problem: Some(error.to_string()),
                import: None,
            },
        }
    }

    /// Asks for a game folder and remembers it when it is valid, or starts
    /// importing the game when the folder is its disc.
    fn choose_folder(&mut self, context: &egui::Context) -> bool {
        let Some(root) = rfd::FileDialog::new()
            .set_title(if self.imports_discs() {
                "Choose the installed game folder or the game disc"
            } else {
                "Choose the original game folder"
            })
            .pick_folder()
        else {
            return false;
        };
        self.use_folder(&root, context)
    }

    fn use_folder(&mut self, root: &std::path::Path, context: &egui::Context) -> bool {
        // An installation is used where it is, even if it holds a cabinet.
        if self.configure(root, None) {
            return true;
        }
        let Some(files) = self.settings.profile().disc() else {
            return false;
        };
        match GameDisc::find(root, files.system_files) {
            Ok(Some(disc)) => {
                let context = context.clone();
                self.problem = None;
                self.import = Some(ImportJob::start(disc, self.settings.clone(), move || {
                    context.request_repaint();
                }));
            }
            // Keep why the folder is not an installation.
            Ok(None) => {}
            Err(error) => self.problem = Some(error.to_string()),
        }
        false
    }

    /// Whether the game can be imported from its disc.
    pub(crate) fn imports_discs(&self) -> bool {
        self.settings.profile().disc().is_some()
    }

    /// Takes the result of a finished import. Returns whether the
    /// installation changed.
    pub(crate) fn poll_import(&mut self) -> bool {
        let Some(result) = self.import.as_mut().and_then(ImportJob::finished) else {
            return false;
        };
        self.import = None;
        match result {
            Ok(installation) => {
                self.installation = Some(installation);
                self.problem = None;
                true
            }
            Err(error) => {
                self.problem = Some(format!("{error:#}"));
                false
            }
        }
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

    /// Reloads the graphics settings for a new installation.
    pub(crate) fn reload(&mut self, files: &GameFiles) {
        self.graphics = Graphics::load(files);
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
            self.reload(files);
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
                // A wrapped row would report the height of one line, so that a
                // long path pushes the button onto the next row.
                ui.vertical(|ui| {
                    match &files.installation {
                        Some(installation) => {
                            ui.label(installation.root().display().to_string());
                        }
                        None => {
                            ui.label("Not chosen");
                        }
                    }
                    if ui
                        .add_enabled(files.import.is_none(), egui::Button::new("Choose…"))
                        .clicked()
                    {
                        changed |= files.choose_folder(ui.ctx());
                    }
                });
                ui.end_row();

                if let Some(import) = &files.import {
                    ui.label("Importing");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::ProgressBar::new(import.progress())
                                .desired_width(ui.available_width() * 0.6)
                                .show_percentage(),
                        );
                        if ui.button("Cancel").clicked() {
                            import.cancel();
                        }
                    });
                    ui.end_row();
                } else if let Some(installation) = &files.installation {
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
        if files.imports_discs() && files.installation.is_none() && files.import.is_none() {
            ui.label(
                "Choose the folder of an installed game, or the game disc: a disc drive, \
                 a mounted disc image, or a folder copied from either.",
            );
        }
        if let Some(problem) = &files.problem {
            ui.label(RichText::new(problem).color(art::ERROR_TEXT));
        }
        changed
    }
}

impl Graphics {
    fn load(files: &GameFiles) -> Result<Self, String> {
        let Some(installation) = &files.installation else {
            return Err("The graphics settings need the game files.".to_owned());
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

                    ui.label("Per-pixel character lighting");
                    ui.checkbox(&mut settings.renderer.actor_pixel_lighting, "");
                    ui.end_row();

                    ui.label("Character shadows");
                    ui.checkbox(&mut settings.renderer.actor_shadows, "");
                    ui.end_row();

                    ui.label("Bounced light");
                    ui.checkbox(&mut settings.renderer.global_illumination, "");
                    ui.end_row();

                    ui.label("Window light");
                    ui.checkbox(&mut settings.renderer.window_light, "");
                    ui.end_row();

                    ui.label("Godrays");
                    ui.checkbox(&mut settings.renderer.godrays, "");
                    ui.end_row();

                    ui.label("Dust");
                    ui.checkbox(&mut settings.renderer.dust, "");
                    ui.end_row();

                    ui.label("Lamp glow");
                    ui.checkbox(&mut settings.renderer.lamp_glow, "");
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

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, time::Duration};

    use openhp1_package::{GameProfile, PackageStore};

    use super::*;

    /// Imports the HP2 disc named by `OPENHP2_TEST_DISC` through the same
    /// path as the Choose button, into a new settings folder.
    #[test]
    #[ignore = "needs an original HP2 disc in OPENHP2_TEST_DISC"]
    fn imports_a_chosen_disc_and_then_reuses_it_as_an_installation() {
        let disc = PathBuf::from(std::env::var_os("OPENHP2_TEST_DISC").unwrap());
        let folder =
            std::env::temp_dir().join(format!("openhp2-launcher-import-{}", std::process::id()));
        let context = egui::Context::default();
        let mut files = GameFiles::resolve(GameSettings::new(GameProfile::HP2, &folder));
        files.installation = None;

        // Cancelling leaves no game behind.
        assert!(!files.use_folder(&disc, &context));
        files.import.as_ref().unwrap().cancel();
        while files.import.is_some() {
            assert!(!files.poll_import());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(files.problem.as_deref(), Some("the import was cancelled"));
        assert!(!folder.join("Game").exists() && !folder.join("Game.partial").exists());

        assert!(!files.use_folder(&disc, &context));
        while !files.poll_import() {
            assert!(files.import.is_some(), "{:?}", files.problem);
            std::thread::sleep(Duration::from_millis(10));
        }
        let installation = files.installation.take().unwrap();
        assert_eq!(installation.root(), folder.join("Game"));
        assert_eq!(installation.language(), "usa");
        assert_eq!(installation.available_languages(), ["usa", "spa", "fre"]);

        // The result is a regular installation: choosing it uses it in place.
        assert!(files.use_folder(&folder.join("Game"), &context));
        assert!(files.import.is_none());
        let dialogue = |files: &GameFiles| {
            let store = PackageStore::scan_game_root(folder.join("Game"), &files.settings).unwrap();
            let path = store.package_path("AllDialog").unwrap();
            path.extension().unwrap().to_str().unwrap().to_owned()
        };
        assert_eq!(dialogue(&files), "USA_uax");
        assert!(files.configure(&folder.join("Game"), Some("spa")));
        assert_eq!(dialogue(&files), "SPA_uax");
        assert!(files.configure(&folder.join("Game"), Some("fre")));
        assert_eq!(dialogue(&files), "FRE_uax");
        let files = GameFiles::resolve(files.settings.clone());
        assert_eq!(files.installation.unwrap().language(), "fre");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
