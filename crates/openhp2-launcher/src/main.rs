//! Launcher for OpenHP2: configures the original Harry Potter and the Chamber
//! of Secrets files and starts `openhp2-game`.

use anyhow::Result;
use openhp1_launcher_shell::Launcher;
use openhp1_package::GameProfile;

fn main() -> Result<()> {
    openhp1_launcher_shell::run(Launcher {
        profile: GameProfile::HP2,
        game_executable: "openhp2-game",
        splash: None,
    })
}
