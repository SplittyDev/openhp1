//! Installs a game from its original disc without running the Windows
//! installer.
//!
//! The disc's InstallShield 6 cabinet is only ever read. Files are unpacked
//! into a new folder with the layout the retail installer produces, which the
//! package loader then uses like any other installation.

mod cabinet;
mod disc;
mod error;
mod layout;
#[cfg(test)]
mod test_cabinet;

pub use cabinet::{Cabinet, CabinetFile, FileGroup};
pub use disc::{GameDisc, Progress, UnpackedGame};
pub use error::{Error, Result};
