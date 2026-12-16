//! Runs one map through the game shell's runtime setup and per-frame updates
//! without a window, and reports every distinct error with the frame it first
//! appeared in.
//!
//! usage: runtime_probe <hp1|hp2> <map.unr> [seconds]

use std::{collections::BTreeMap, env, path::PathBuf};

use anyhow::{Context, Result, bail};
use openhp1_package::GameProfile;
use openhp1_runtime::{ConsoleCommands, PlayerInput, ScriptRuntime};
use openhp1_scene::{LoadedScene, apply_runtime_actions_with, initialize_runtime_with_console};

const DELTA_TIME: f32 = 1.0 / 60.0;

#[derive(Default)]
struct Errors {
    seen: BTreeMap<String, (usize, usize)>,
}

impl Errors {
    fn record(&mut self, frame: usize, stage: &str, error: impl std::fmt::Display) {
        let entry = self
            .seen
            .entry(format!("{stage}: {error:#}"))
            .or_insert((frame, 0));
        entry.1 += 1;
    }
}

fn main() -> Result<()> {
    let mut arguments = env::args().skip(1);
    let profile = match arguments.next().as_deref() {
        Some(game) if game.eq_ignore_ascii_case("hp1") => GameProfile::HP1,
        Some(game) if game.eq_ignore_ascii_case("hp2") => GameProfile::HP2,
        _ => bail!("usage: runtime_probe <hp1|hp2> <map.unr> [seconds]"),
    };
    let map = arguments
        .next()
        .map(PathBuf::from)
        .context("usage: runtime_probe <hp1|hp2> <map.unr> [seconds]")?;
    let seconds = arguments
        .next()
        .map(|value| value.parse::<usize>())
        .transpose()
        .context("duration must be a whole number of seconds")?
        .unwrap_or(5);

    let mut scene = LoadedScene::load(map, &profile.settings())?;
    let game_root = scene
        .path
        .parent()
        .and_then(|directory| directory.parent())
        .context("map must be inside the game's Maps directory")?
        .to_path_buf();
    let console = ConsoleCommands::headless(&game_root, scene.settings())?;
    let mut runtime = initialize_runtime_with_console(&mut scene, console, false, |_| Ok(()))?;
    let player = runtime.player_actor();
    println!(
        "{}: {} actors, player {:?}",
        scene.path.display(),
        scene.actors.len(),
        player
    );

    let mut errors = Errors::default();
    // The game shell possesses the player and creates its HUD after setup.
    if player.is_some() {
        match runtime.dispatch_player_event("Possess", &[]) {
            Ok(actions) => {
                if let Err(error) =
                    apply_runtime_actions_with(&mut scene, &mut runtime, actions, |_| Ok(()))
                {
                    errors.record(0, "possess actions", error);
                }
            }
            Err(error) => errors.record(0, "possess", error),
        }
        if let Err(error) =
            openhp1_scene::resolve_player_game_state(&mut scene, &mut runtime, None, |_| Ok(()))
        {
            errors.record(0, "game state", error);
        }
        match runtime.initialize_player_hud() {
            Ok(actions) => {
                if let Err(error) =
                    apply_runtime_actions_with(&mut scene, &mut runtime, actions, |_| Ok(()))
                {
                    errors.record(0, "HUD actions", error);
                }
            }
            Err(error) => errors.record(0, "HUD", error),
        }
    }
    for frame in 0..seconds * 60 {
        step(&mut scene, &mut runtime, player, frame, &mut errors);
    }

    println!(
        "{} frames, {} distinct errors",
        seconds * 60,
        errors.seen.len()
    );
    let mut diagnostics = BTreeMap::<String, usize>::new();
    for actor in &scene.actors {
        for diagnostic in &actor.diagnostics {
            *diagnostics.entry(diagnostic.to_string()).or_default() += 1;
        }
    }
    println!(
        "{} capability diagnostics",
        diagnostics.values().sum::<usize>()
    );
    let mut diagnostics = diagnostics.into_iter().collect::<Vec<_>>();
    diagnostics.sort_by(|left, right| right.1.cmp(&left.1));
    for (message, count) in diagnostics {
        println!("{count:5}  {message}");
    }
    let mut seen = errors.seen.into_iter().collect::<Vec<_>>();
    seen.sort_by_key(|(_, (frame, _))| *frame);
    for (message, (frame, count)) in seen {
        println!("frame {frame:5} x{count:5}  {message}");
    }
    Ok(())
}

fn step(
    scene: &mut LoadedScene,
    runtime: &mut ScriptRuntime,
    player: Option<usize>,
    frame: usize,
    errors: &mut Errors,
) {
    let apply =
        |scene: &mut LoadedScene, runtime: &mut ScriptRuntime, actions, errors: &mut Errors| {
            if let Err(error) = apply_runtime_actions_with(scene, runtime, actions, |_| Ok(())) {
                errors.record(frame, "actions", error);
            }
        };

    match scene.tick_animations_with_completions(DELTA_TIME) {
        Ok((_, completed)) => {
            for (actor, delta) in scene.take_root_motions() {
                match runtime.apply_root_motion(actor, delta.to_array()) {
                    Ok(actions) => apply(scene, runtime, actions, errors),
                    Err(error) => errors.record(frame, "root motion", error),
                }
            }
            for actor in completed {
                match runtime.animation_finished(actor) {
                    Ok(actions) => apply(scene, runtime, actions, errors),
                    Err(error) => errors.record(frame, "animation callback", error),
                }
            }
        }
        Err(error) => errors.record(frame, "animation", error),
    }
    if let Err(error) = openhp1_scene::sync_runtime_pose(scene, runtime) {
        errors.record(frame, "pose sync", error);
    }
    match runtime
        .set_player_input(PlayerInput::default())
        .and_then(|_| runtime.tick(DELTA_TIME))
    {
        Ok(actions) => apply(scene, runtime, actions, errors),
        Err(error) => errors.record(frame, "runtime tick", error),
    }
    let Some(player) = player.and_then(|player| scene.actors.get(player)) else {
        return;
    };
    let location = player.location.to_array();
    let rotation = [
        player.rotation.pitch,
        player.rotation.yaw,
        player.rotation.roll,
    ];
    match runtime.update_player_touches(location) {
        Ok(actions) => apply(scene, runtime, actions, errors),
        Err(error) => errors.record(frame, "trigger update", error),
    }
    match runtime.player_view(location, rotation) {
        Ok((_, actions)) => apply(scene, runtime, actions, errors),
        Err(error) => errors.record(frame, "player view", error),
    }
    match runtime.update_player_hud_game() {
        Ok(actions) => apply(scene, runtime, actions, errors),
        Err(error) => errors.record(frame, "HUD update", error),
    }
}
