//! The shared launcher window: it configures a game's original files and
//! language, then starts the sibling game executable. Each game's launcher
//! binary calls [`run`] with its own [`Launcher`] description.

mod art;
mod game;
mod import;
mod menu;
mod options;
mod saves;
mod splash;

use anyhow::{Result, anyhow};
use eframe::egui;
use openhp1_package::GameProfile;

/// Describes one game's launcher.
#[derive(Clone, Copy, Debug)]
pub struct Launcher {
    pub profile: GameProfile,
    /// Name of the game executable next to the launcher, without extension.
    pub game_executable: &'static str,
    pub style: LauncherStyle,
}

/// How a launcher looks and what it offers.
#[derive(Clone, Copy, Debug)]
pub enum LauncherStyle {
    /// A fixed-size window with a splash above Play, Configure, and Exit.
    /// Play starts the game without arguments.
    Splash {
        /// A 724x543 JPEG. Without one, the product name is shown instead.
        image: Option<&'static [u8]>,
    },
    /// A resizable main menu in the style of a retail launcher: New Game,
    /// Load Game, Options, and Quit, with pages of save slots that start the
    /// game with `--new-game` or `--save`.
    MainMenu(MainMenu),
}

/// Artwork and text of a [`LauncherStyle::MainMenu`] launcher.
#[derive(Clone, Copy, Debug)]
pub struct MainMenu {
    /// A PNG or JPEG that covers the window, cropped rather than stretched.
    /// Without one, a night-sky gradient is painted.
    pub background: Option<&'static [u8]>,
    /// A PNG or JPEG title, fitted at its own aspect ratio. Without one, the
    /// product name is shown instead.
    pub logo: Option<&'static [u8]>,
    /// The help line under the menu.
    pub help: &'static str,
}

/// Shows the launcher window until the player starts the game or exits.
pub fn run(launcher: Launcher) -> Result<()> {
    match launcher.style {
        LauncherStyle::Splash { image } => {
            let options = eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default()
                    .with_inner_size(splash::WINDOW_SIZE)
                    .with_resizable(false),
                renderer: eframe::Renderer::Wgpu,
                ..Default::default()
            };
            eframe::run_native(
                launcher.profile.name(),
                options,
                Box::new(move |context| {
                    Ok(Box::new(splash::SplashApp::new(context, launcher, image)?))
                }),
            )
        }
        LauncherStyle::MainMenu(menu) => {
            let options = eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default()
                    .with_inner_size(menu::WINDOW_SIZE)
                    .with_min_inner_size(menu::MIN_WINDOW_SIZE)
                    .with_resizable(true),
                renderer: eframe::Renderer::Wgpu,
                ..Default::default()
            };
            eframe::run_native(
                launcher.profile.name(),
                options,
                Box::new(move |context| Ok(Box::new(menu::MenuApp::new(context, launcher, menu)?))),
            )
        }
    }
    .map_err(|error| anyhow!(error.to_string()))
}
