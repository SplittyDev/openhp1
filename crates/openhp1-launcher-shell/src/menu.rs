//! The main-menu launcher in the style of a retail launcher: New Game, Load
//! Game, Options, and Quit over a background, with save-slot pages.

use std::time::SystemTime;

use anyhow::Result;
use eframe::egui::{self, Align2, Color32, Rect, Stroke, StrokeKind, TextureHandle, pos2};

use crate::{
    Launcher, MainMenu,
    art::{self, Canvas},
    game::{SlotStart, launch_game, slot_arguments},
    options::{GameFiles, OptionsPage},
    saves::{self, SLOT_COUNT, Slot},
};

/// The reference screen at 60%, a little larger than the retail launcher.
pub(crate) const WINDOW_SIZE: [f32; 2] = [Canvas::SIZE.x * 0.6, Canvas::SIZE.y * 0.6];
pub(crate) const MIN_WINDOW_SIZE: [f32; 2] = [Canvas::SIZE.x * 0.4, Canvas::SIZE.y * 0.4];

pub(crate) struct MenuApp {
    launcher: Launcher,
    menu: MainMenu,
    background: Option<TextureHandle>,
    logo: Option<TextureHandle>,
    files: GameFiles,
    page: Page,
    /// The last error, shown in place of the help line.
    error: Option<String>,
}

enum Page {
    Main,
    Slots(SlotsPage),
    Options(OptionsPage),
}

struct SlotsPage {
    start: SlotStart,
    slots: Vec<Slot>,
    /// A slot whose save the player is asked to replace with a new game.
    confirm: Option<u32>,
}

/// What a page asks the app to do after drawing.
enum Action {
    Open(Page),
    Launch(SlotStart, u32),
    SaveOptions,
    Quit,
}

impl MenuApp {
    pub(crate) fn new(
        context: &eframe::CreationContext<'_>,
        launcher: Launcher,
        menu: MainMenu,
    ) -> Result<Self> {
        context.egui_ctx.set_theme(egui::Theme::Dark);
        let background = menu
            .background
            .map(|bytes| art::load_texture(&context.egui_ctx, "launcher background", bytes))
            .transpose()?;
        let logo = menu
            .logo
            .map(|bytes| art::load_texture(&context.egui_ctx, "launcher logo", bytes))
            .transpose()?;
        Ok(Self {
            launcher,
            menu,
            background,
            logo,
            files: GameFiles::resolve(launcher.profile.settings()),
            page: Page::Main,
            error: None,
        })
    }

    fn slots_page(&self, start: SlotStart) -> Page {
        Page::Slots(SlotsPage {
            start,
            slots: saves::scan_slots(&self.files.settings.dir().join("Saves"), SLOT_COUNT),
            confirm: None,
        })
    }

    fn launch(&mut self, context: &egui::Context, start: SlotStart, slot: u32) {
        let Some(installation) = &self.files.installation else {
            return;
        };
        let arguments = slot_arguments(installation.root(), start, slot);
        match launch_game(self.launcher.game_executable, &arguments) {
            Ok(()) => context.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(error) => self.error = Some(format!("{error:#}")),
        }
    }

    fn paint_backdrop(&self, painter: &egui::Painter, window: Rect, canvas: Canvas) {
        painter.rect_filled(window, 0.0, Color32::from_rgb(10, 10, 10));
        match &self.background {
            Some(background) => art::paint_cover(painter, background, window),
            None => art::paint_night_sky(painter, window),
        }
        let area = canvas.rect(70.0, 40.0, 814.0, 290.0);
        match &self.logo {
            Some(logo) => {
                let size = logo.size_vec2();
                painter.image(
                    logo.id(),
                    art::contain_rect(size.x / size.y, area),
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
                painter.text(
                    area.center(),
                    Align2::CENTER_CENTER,
                    self.launcher.profile.name(),
                    canvas.font(110.0),
                    art::GOLD,
                );
            }
        }
    }

    fn help(&self, painter: &egui::Painter, canvas: Canvas, text: &str) {
        let (text, color) = match &self.error {
            Some(error) => (error.as_str(), art::ERROR_TEXT),
            None => (text, art::HELP_TEXT),
        };
        let area = canvas.rect(68.0, 962.0, 820.0, 110.0);
        let galley = painter.layout(text.to_owned(), canvas.font(21.0), color, area.width());
        painter.galley(area.min, galley, color);
    }

    fn main_ui(&self, ui: &mut egui::Ui, canvas: Canvas) -> Option<Action> {
        let playable = self.files.installation.is_some();
        let mut action = None;
        if art::button(
            ui,
            canvas,
            canvas.rect(118.0, 398.0, 252.0, 122.0),
            "New Game",
            None,
            playable,
        )
        .clicked()
        {
            action = Some(Action::Open(self.slots_page(SlotStart::New)));
        }
        if art::button(
            ui,
            canvas,
            canvas.rect(118.0, 534.0, 252.0, 122.0),
            "Load Game",
            None,
            playable,
        )
        .clicked()
        {
            action = Some(Action::Open(self.slots_page(SlotStart::Load)));
        }
        if art::button(
            ui,
            canvas,
            canvas.rect(118.0, 670.0, 252.0, 122.0),
            "Options",
            None,
            true,
        )
        .clicked()
        {
            action = Some(Action::Open(Page::Options(OptionsPage::open(&self.files))));
        }
        if art::button(
            ui,
            canvas,
            canvas.rect(512.0, 814.0, 246.0, 122.0),
            "Quit",
            None,
            true,
        )
        .clicked()
        {
            action = Some(Action::Quit);
        }
        let help = if playable {
            self.menu.help
        } else if self.files.imports_discs() {
            "Choose the installed game or the game disc in Options to play."
        } else {
            "Choose the original game folder in Options to play."
        };
        self.help(ui.painter(), canvas, help);
        action
    }

    fn options_ui(&mut self, ui: &mut egui::Ui, canvas: Canvas) -> Option<Action> {
        let Page::Options(options) = &mut self.page else {
            return None;
        };
        let panel = canvas.rect(60.0, 340.0, 834.0, 452.0);
        panel_frame(ui.painter(), canvas, panel);
        let inner = panel.shrink(canvas.size(24.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            scale_text(ui, canvas);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| options.ui(ui, &mut self.files));
        });
        let mut action = None;
        if art::button(
            ui,
            canvas,
            canvas.rect(118.0, 814.0, 246.0, 122.0),
            "OK",
            None,
            true,
        )
        .clicked()
        {
            action = Some(Action::SaveOptions);
        }
        if art::button(
            ui,
            canvas,
            canvas.rect(512.0, 814.0, 246.0, 122.0),
            "Cancel",
            None,
            true,
        )
        .clicked()
            || ui.input(|input| input.key_pressed(egui::Key::Escape))
        {
            action = Some(Action::Open(Page::Main));
        }
        self.help(
            ui.painter(),
            canvas,
            "The game folder and language change at once. OK saves the graphics settings for the next game.",
        );
        action
    }

    fn slots_ui(&mut self, ui: &mut egui::Ui, canvas: Canvas) -> Option<Action> {
        let Page::Slots(page) = &mut self.page else {
            return None;
        };
        let now = SystemTime::now();
        let title = match page.start {
            SlotStart::New => "New Game",
            SlotStart::Load => "Load Game",
        };
        ui.painter().text(
            canvas.rect(0.0, 340.0, Canvas::SIZE.x, 50.0).center(),
            Align2::CENTER_CENTER,
            title,
            canvas.font(34.0),
            art::GOLD,
        );
        let mut action = None;
        if let Some(slot) = page.confirm {
            let panel = canvas.rect(100.0, 410.0, 754.0, 360.0);
            panel_frame(ui.painter(), canvas, panel);
            let summary = page.slots[slot as usize - 1].summary(now);
            let galley = ui.painter().layout(
                format!(
                    "Slot {} already holds a saved game ({summary}).\n\nStart a new game and replace it?",
                    slot
                ),
                canvas.font(24.0),
                art::HELP_TEXT,
                panel.width() - canvas.size(80.0),
            );
            let text_pos = pos2(
                panel.center().x - galley.size().x / 2.0,
                panel.top() + canvas.size(40.0),
            );
            ui.painter().galley(text_pos, galley, art::HELP_TEXT);
            if art::button(
                ui,
                canvas,
                canvas.rect(170.0, 630.0, 270.0, 110.0),
                "Replace",
                None,
                true,
            )
            .clicked()
            {
                action = Some(Action::Launch(SlotStart::New, slot));
            }
            if art::button(
                ui,
                canvas,
                canvas.rect(514.0, 630.0, 270.0, 110.0),
                "Cancel",
                None,
                true,
            )
            .clicked()
                || ui.input(|input| input.key_pressed(egui::Key::Escape))
            {
                page.confirm = None;
            }
        } else {
            for (slot, state) in page.slots.iter().enumerate() {
                let column = (slot % 2) as f32;
                let row = (slot / 2) as f32;
                let rect = canvas.rect(100.0 + column * 394.0, 410.0 + row * 128.0, 360.0, 112.0);
                let enabled = match page.start {
                    SlotStart::New => true,
                    SlotStart::Load => matches!(state, Slot::Saved { .. }),
                };
                let label = format!("Slot {}", slot + 1);
                let response =
                    art::button(ui, canvas, rect, &label, Some(&state.summary(now)), enabled);
                let response = match state {
                    Slot::Unreadable(reason) => response.on_hover_text(reason),
                    _ => response,
                };
                if response.clicked() {
                    let slot = slot as u32 + 1;
                    action = match page.start {
                        SlotStart::New if !state.is_empty() => {
                            page.confirm = Some(slot);
                            None
                        }
                        start => Some(Action::Launch(start, slot)),
                    };
                }
            }
            if art::button(
                ui,
                canvas,
                canvas.rect(512.0, 814.0, 246.0, 122.0),
                "Back",
                None,
                true,
            )
            .clicked()
                || ui.input(|input| input.key_pressed(egui::Key::Escape))
            {
                action = Some(Action::Open(Page::Main));
            }
        }
        let help = match page.start {
            SlotStart::New => {
                "Choose a slot for the new game. It starts at the beginning and saves to that slot."
            }
            SlotStart::Load => "Choose a saved game to continue.",
        };
        self.help(ui.painter(), canvas, help);
        action
    }
}

impl eframe::App for MenuApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        if self.files.poll_import()
            && let Page::Options(options) = &mut self.page
        {
            options.reload(&self.files);
        }
        let window = ui.max_rect();
        let canvas = Canvas::fit(window);
        self.paint_backdrop(ui.painter(), window, canvas);
        let action = match self.page {
            Page::Main => self.main_ui(ui, canvas),
            Page::Slots(_) => self.slots_ui(ui, canvas),
            Page::Options(_) => self.options_ui(ui, canvas),
        };
        match action {
            Some(Action::Open(page)) => {
                self.error = None;
                self.page = page;
            }
            Some(Action::Launch(start, slot)) => self.launch(&context, start, slot),
            Some(Action::SaveOptions) => {
                if let Page::Options(options) = &self.page {
                    match options.save() {
                        Ok(()) => {
                            self.error = None;
                            self.page = Page::Main;
                        }
                        Err(error) => self.error = Some(format!("{error:#}")),
                    }
                }
            }
            Some(Action::Quit) => context.send_viewport_cmd(egui::ViewportCommand::Close),
            None => {}
        }
    }
}

/// A dark translucent panel with a lavender edge.
fn panel_frame(painter: &egui::Painter, canvas: Canvas, rect: Rect) {
    painter.rect_filled(
        rect,
        canvas.size(6.0),
        Color32::from_rgba_unmultiplied(6, 6, 22, 228),
    );
    painter.rect_stroke(
        rect,
        canvas.size(6.0),
        Stroke::new(canvas.size(2.0).max(1.0), Color32::from_rgb(110, 96, 190)),
        StrokeKind::Inside,
    );
}

/// Scales the widget text with the window.
fn scale_text(ui: &mut egui::Ui, canvas: Canvas) {
    let style = ui.style_mut();
    for (text_style, font) in &mut style.text_styles {
        let reference = match text_style {
            egui::TextStyle::Heading => 30.0,
            egui::TextStyle::Small => 16.0,
            _ => 22.0,
        };
        font.size = canvas.size(reference).clamp(10.0, reference);
    }
}
