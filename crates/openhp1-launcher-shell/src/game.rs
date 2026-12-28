//! Finding and starting the sibling game executable, and naming languages.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};

/// How the game starts in a save slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotStart {
    /// `--new-game 0`: the frontend's new-game map, saved in the slot.
    New,
    /// `--save 0`: the game saved in the slot.
    Load,
}

/// Arguments that start the game from `root` in save slot `slot`. As the
/// retail launcher passes `-SAVESLOT=<n>` and `-LOADGAME=0`, the slot selects
/// the save folder and the game uses its save 0 there.
pub(crate) fn slot_arguments(root: &Path, start: SlotStart, slot: u32) -> Vec<OsString> {
    let flag = match start {
        SlotStart::New => "--new-game",
        SlotStart::Load => "--save",
    };
    vec![
        OsString::from("--game-dir"),
        root.as_os_str().to_owned(),
        OsString::from("--save-slot"),
        OsString::from(slot.to_string()),
        OsString::from(flag),
        OsString::from("0"),
    ]
}

/// Starts the game executable `name` next to the launcher with `arguments`.
pub(crate) fn launch_game(name: &str, arguments: &[OsString]) -> Result<()> {
    let executable = game_executable(name)?;
    Command::new(&executable)
        .args(arguments)
        .spawn()
        .with_context(|| format!("failed to launch {}", executable.display()))?;
    Ok(())
}

fn game_executable(name: &str) -> Result<PathBuf> {
    let launcher = std::env::current_exe().context("failed to locate the launcher")?;
    let directory = launcher
        .parent()
        .context("the launcher has no parent directory")?;
    let executable = directory.join(if cfg!(target_os = "windows") {
        format!("{name}.exe")
    } else {
        name.to_owned()
    });
    if !executable.is_file() {
        bail!("could not find {}", executable.display());
    }
    Ok(executable)
}

pub(crate) fn language_label(language: &str) -> String {
    let name = match language.to_ascii_lowercase().as_str() {
        "int" | "eng" | "usa" => Some("English"),
        "fre" => Some("French"),
        "ger" => Some("German"),
        "spa" => Some("Spanish"),
        "ita" => Some("Italian"),
        "dut" => Some("Dutch"),
        "por" => Some("Portuguese"),
        "pol" => Some("Polish"),
        "rus" => Some("Russian"),
        "hun" => Some("Hungarian"),
        "cze" => Some("Czech"),
        _ => None,
    };
    name.map_or_else(
        || language.to_ascii_uppercase(),
        |name| format!("{name} ({language})"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_known_and_unknown_game_languages() {
        assert_eq!(language_label("fre"), "French (fre)");
        assert_eq!(language_label("xyz"), "XYZ");
    }

    #[test]
    fn slot_arguments_name_the_game_folder_and_slot() {
        let root = Path::new("/games/HP2");
        assert_eq!(
            slot_arguments(root, SlotStart::New, 3),
            [
                "--game-dir",
                "/games/HP2",
                "--save-slot",
                "3",
                "--new-game",
                "0"
            ]
            .map(OsString::from)
        );
        assert_eq!(
            slot_arguments(root, SlotStart::Load, 1),
            [
                "--game-dir",
                "/games/HP2",
                "--save-slot",
                "1",
                "--save",
                "0"
            ]
            .map(OsString::from)
        );
    }
}
