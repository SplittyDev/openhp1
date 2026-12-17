//! Launcher for OpenHP2: configures the original Harry Potter and the Chamber
//! of Secrets files and starts `openhp2-game` in a new or saved game.

use anyhow::Result;
use openhp1_launcher_shell::{Launcher, LauncherStyle, MainMenu};
use openhp1_package::GameProfile;

fn main() -> Result<()> {
    openhp1_launcher_shell::run(Launcher {
        profile: GameProfile::HP2,
        game_executable: "openhp2-game",
        style: LauncherStyle::MainMenu(MainMenu {
            background: Some(include_bytes!("../../../openhp2_background.png")),
            logo: Some(include_bytes!("../../../openhp2.png")),
            help: "To play OpenHP2 click on New Game or Load Game. Click on Options for the \
                   game files and graphics settings.",
        }),
    })
}
