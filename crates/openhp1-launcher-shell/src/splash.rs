//! The fixed-size splash launcher: a splash image above Play, Configure, and
//! Exit, with a language selector.

use std::path::PathBuf;

use anyhow::Result;
use eframe::egui::{self, Color32, RichText, TextureHandle, Vec2};
use openhp1_package::{
    GameInstallation, GameSettings, configure_game_installation, resolve_game_installation,
};

use crate::{
    Launcher, art,
    game::{language_label, launch_game},
};

const SPLASH_SIZE: [f32; 2] = [724.0, 543.0];
pub(crate) const WINDOW_SIZE: [f32; 2] = [SPLASH_SIZE[0], 690.0];

pub(crate) struct SplashApp {
    launcher: Launcher,
    settings: GameSettings,
    splash: Option<TextureHandle>,
    installation: Option<GameInstallation>,
    status: String,
    status_color: Color32,
}

impl SplashApp {
    pub(crate) fn new(
        context: &eframe::CreationContext<'_>,
        launcher: Launcher,
        image: Option<&'static [u8]>,
    ) -> Result<Self> {
        let splash = image
            .map(|bytes| art::load_texture(&context.egui_ctx, "launcher splash", bytes))
            .transpose()?;
        let settings = launcher.profile.settings();
        let (installation, status, status_color) = match resolve_game_installation(&settings) {
            Ok(installation) => {
                let status = format!("Game files: {}", installation.root().display());
                (Some(installation), status, Color32::from_rgb(150, 210, 150))
            }
            Err(error) => (None, error.to_string(), Color32::from_rgb(235, 185, 110)),
        };
        Ok(Self {
            launcher,
            settings,
            splash,
            installation,
            status,
            status_color,
        })
    }

    fn configure(&mut self) {
        let Some(root) = rfd::FileDialog::new()
            .set_title("Choose the Harry Potter game folder")
            .pick_folder()
        else {
            return;
        };
        match configure_game_installation(&self.settings, &root, None) {
            Ok(installation) => self.set_installation(installation),
            Err(error) => self.set_error(error),
        }
    }

    fn select_language(&mut self, root: &PathBuf, language: &str) {
        match configure_game_installation(&self.settings, root, Some(language)) {
            Ok(installation) => self.set_installation(installation),
            Err(error) => self.set_error(error),
        }
    }

    fn set_installation(&mut self, installation: GameInstallation) {
        self.status = format!("Game files: {}", installation.root().display());
        self.status_color = Color32::from_rgb(150, 210, 150);
        self.installation = Some(installation);
    }

    fn set_error(&mut self, error: impl std::fmt::Display) {
        self.status = error.to_string();
        self.status_color = Color32::from_rgb(240, 135, 120);
    }

    fn language_selector(&mut self, ui: &mut egui::Ui) {
        let Some(installation) = &self.installation else {
            return;
        };
        let root = installation.root().to_path_buf();
        let mut selected = installation.language().to_owned();
        let languages = installation.available_languages().to_vec();
        let mut changed = false;

        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - 270.0) / 2.0).max(0.0));
            ui.label("Language");
            egui::ComboBox::from_id_salt("game-language")
                .width(190.0)
                .selected_text(language_label(&selected))
                .show_ui(ui, |ui| {
                    for language in languages {
                        changed |= ui
                            .selectable_value(
                                &mut selected,
                                language.clone(),
                                language_label(&language),
                            )
                            .changed();
                    }
                });
        });
        if changed {
            self.select_language(&root, &selected);
        }
    }

    fn play(&mut self, context: &egui::Context) {
        match launch_game(self.launcher.game_executable, &[]) {
            Ok(()) => context.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(error) => self.set_error(error),
        }
    }
}

impl eframe::App for SplashApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, Color32::from_rgb(3, 3, 12));
        egui::Frame::NONE.show(ui, |ui| {
            let width = ui.available_width();
            let splash_size = Vec2::new(width, width * SPLASH_SIZE[1] / SPLASH_SIZE[0]);
            if let Some(splash) = &self.splash {
                ui.add(egui::Image::new(splash).fit_to_exact_size(splash_size));
            } else {
                ui.allocate_ui_with_layout(
                    splash_size,
                    egui::Layout::centered_and_justified(egui::Direction::TopDown),
                    |ui| {
                        ui.label(
                            RichText::new(self.launcher.profile.name())
                                .size(64.0)
                                .color(Color32::from_rgb(220, 180, 70)),
                        );
                    },
                );
            }
            ui.add_space(14.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(&self.status).color(self.status_color));
                ui.add_space(8.0);
                self.language_selector(ui);
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 456.0) / 2.0);
                    let button_size = Vec2::new(144.0, 42.0);
                    if ui
                        .add_enabled(
                            self.installation.is_some(),
                            egui::Button::new("Play").min_size(button_size),
                        )
                        .clicked()
                    {
                        self.play(&context);
                    }
                    if ui
                        .add(egui::Button::new("Configure").min_size(button_size))
                        .clicked()
                    {
                        self.configure();
                    }
                    if ui
                        .add(egui::Button::new("Exit").min_size(button_size))
                        .clicked()
                    {
                        context.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        });
    }
}
