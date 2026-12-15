//! OpenHP1: runs Harry Potter and the Philosopher's/Sorcerer's Stone on the
//! shared OpenHP shell with HP1's menus and HUD.

mod ui;

use anyhow::Result;
use openhp1_package::GameProfile;

fn main() -> Result<()> {
    openhp1_shell::run::<ui::GameUi>(GameProfile::HP1)
}
