//! OpenHP2: runs Harry Potter and the Chamber of Secrets on the shared OpenHP
//! shell. HP2's menus and HUD are not implemented yet; see
//! `docs/hp2-compatibility.md` for the state of HP2 support.

mod ui;

use anyhow::Result;
use openhp1_package::GameProfile;

fn main() -> Result<()> {
    openhp1_shell::run::<ui::GameUi>(GameProfile::HP2)
}
