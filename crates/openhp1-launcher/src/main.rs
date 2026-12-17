//! Launcher for OpenHP1: configures the original Harry Potter and the
//! Philosopher's/Sorcerer's Stone files and starts `openhp1-game`.

use anyhow::Result;
use openhp1_launcher_shell::{Launcher, LauncherStyle};
use openhp1_package::GameProfile;

fn main() -> Result<()> {
    openhp1_launcher_shell::run(Launcher {
        profile: GameProfile::HP1,
        game_executable: "openhp1-game",
        style: LauncherStyle::Splash {
            image: Some(include_bytes!("../../../splash.jpg")),
        },
    })
}
