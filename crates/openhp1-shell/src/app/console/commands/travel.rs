use anyhow::{Context, Result};

use super::{Command, Graphics, load::resolve_level};

pub(super) const COMMAND: Command = Command::new(
    "travel",
    "travel <level>",
    "Travel to a level as the game does, keeping the player's travel state.",
    execute,
);

/// Calls `LevelInfo.ServerTravel(level, True)`, as HP2's shipped
/// `HPConsole.ChangeLevel` does. Unlike `load`, the level change carries the
/// player's travel properties (game state, collectibles, spells) into the
/// new level and runs its arrival events, so a level-start cutscene plays.
fn execute(graphics: &mut Graphics, arguments: &str) -> Result<String> {
    let path = resolve_level(&graphics.scene.path, &graphics.scene.levels, arguments)?;
    let level = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("resolved level has no valid file name")?
        .to_owned();
    let actions = graphics.runtime.server_travel(&level, true)?;
    graphics.apply_actions(actions);
    Ok(format!("Travelling to {level}."))
}
