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

static TRAVEL: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn capture_travel(action: openhp1_runtime::ActorAction) -> Result<()> {
    if std::env::var_os("PROBE_LOG").is_some()
        && let openhp1_runtime::ActorAction::Log { message, .. } = &action
    {
        println!("LOG {message}");
    }
    if let openhp1_runtime::ActorAction::ClientTravel { url, .. } = action {
        println!("TRAVEL {url}");
        *TRAVEL.lock().unwrap() = Some(url);
    }
    Ok(())
}

fn delta_time() -> f32 {
    1.0 / std::env::var("PROBE_HZ")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .unwrap_or(60.0)
}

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
    let map_id = scene
        .path
        .strip_prefix(&game_root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let load_bytes = std::env::var_os("PROBE_LOAD").map(|path| std::fs::read(path).unwrap());
    let mut runtime = if load_bytes.is_some() {
        openhp1_scene::initialize_runtime_with_console_unstarted(
            &mut scene,
            console,
            false,
            openhp1_runtime::PersistentObjects::new(
                std::env::var_os("PROBE_SCRIPT_CONSOLE").map(|_| openhp1_runtime::ScriptConsole),
            ),
        )?
    } else {
        initialize_runtime_with_console(
            &mut scene,
            console,
            false,
            openhp1_runtime::PersistentObjects::new(
                std::env::var_os("PROBE_SCRIPT_CONSOLE").map(|_| openhp1_runtime::ScriptConsole),
            ),
            capture_travel,
        )?
    };
    if let Some(bytes) = &load_bytes {
        println!(
            "LOAD keeps_spawned={}",
            openhp1_runtime::ScriptRuntime::saved_game_keeps_spawned_actors(bytes)?
        );
        let actions = runtime.restore_game(&map_id, bytes)?;
        apply_runtime_actions_with(&mut scene, &mut runtime, actions, capture_travel)?;
    }
    if std::env::var_os("PROBE_MOVER_TRACE").is_some() {
        runtime.set_mover_trace_enabled(true);
    }
    let player = runtime.player_actor();
    println!(
        "{}: {} actors, player {:?}",
        scene.path.display(),
        scene.actors.len(),
        player
    );

    if std::env::var_os("PROBE_ACTORS").is_some() {
        for (i, a) in scene.actors.iter().enumerate() {
            println!(
                "ACTOR {i} {} {} loc={:?} dt={} hidden={} mesh={:?} scale={}",
                a.name,
                a.class_name,
                a.location.to_array().map(|v| v.round()),
                a.draw_type,
                a.hidden,
                a.mesh_name,
                a.draw_scale
            );
        }
    }
    let mut errors = Errors::default();
    // The game shell possesses the player and creates its HUD after setup.
    if player.is_some() {
        match runtime.dispatch_player_event("Possess", &[]) {
            Ok(actions) => {
                if let Err(error) =
                    apply_runtime_actions_with(&mut scene, &mut runtime, actions, capture_travel)
                {
                    errors.record(0, "possess actions", error);
                }
            }
            Err(error) => errors.record(0, "possess", error),
        }
        if let Err(error) =
            openhp1_scene::resolve_player_game_state(&mut scene, &mut runtime, None, capture_travel)
        {
            errors.record(0, "game state", error);
        }
        match runtime.initialize_player_hud() {
            Ok(actions) => {
                if let Err(error) =
                    apply_runtime_actions_with(&mut scene, &mut runtime, actions, capture_travel)
                {
                    errors.record(0, "HUD actions", error);
                }
            }
            Err(error) => errors.record(0, "HUD", error),
        }
    }
    if load_bytes.is_some() {
        runtime.finish_server_travel()?;
        TRAVEL.lock().unwrap().take();
    }
    let report_wand =
        |scene: &LoadedScene, runtime: &mut openhp1_runtime::ScriptRuntime, label: &str| {
            let player = runtime.player_actor().unwrap();
            for (i, a) in scene.actors.iter().enumerate() {
                if a.class_name.to_ascii_lowercase().contains("wand") {
                    println!(
                        "WAND {label} {i} {} {} hidden={} dt={} mesh={:?} loc={:?} harry={:?}",
                        a.name,
                        a.class_name,
                        a.hidden,
                        a.draw_type,
                        a.mesh_name,
                        a.location.to_array().map(|v| v.round()),
                        scene.actors[player].location.to_array().map(|v| v.round())
                    );
                }
            }
            println!("ACTORS {label} {}", scene.actors.len());
        };
    report_wand(&scene, &mut runtime, "start");
    let save_at = std::env::var("PROBE_SAVE_AT").ok().and_then(|spec| {
        let (frame, path) = spec.split_once(':')?;
        Some((frame.parse::<usize>().ok()?, PathBuf::from(path)))
    });
    let reload_at = std::env::var("PROBE_RELOAD_AT")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    let mut player = player;
    for frame in 0..(seconds as f32 / delta_time()) as usize {
        if std::env::var("PROBE_ACTORS_AT")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            == Some(frame)
        {
            for (i, a) in scene.actors.iter().enumerate() {
                println!(
                    "ACTOR {i} {} {} loc={:?} rot={:?} dt={} hidden={} mesh={:?} scale={}",
                    a.name,
                    a.class_name,
                    a.location.to_array().map(|v| v.round()),
                    a.rotation,
                    a.draw_type,
                    a.hidden,
                    a.mesh_name,
                    a.draw_scale
                );
            }
        }
        if frame == 1
            && let Ok(state) = std::env::var("PROBE_GSTATE")
            && let Some(player) = player
            && let Some(class) = scene.actors[player].class.clone()
        {
            match runtime.dispatch_event_with_arguments(
                player,
                &class.package,
                class.export_index,
                "SetGameState",
                &[openhp1_runtime::Value::String(state)],
            ) {
                Ok(actions) => {
                    let _ = apply_runtime_actions_with(
                        &mut scene,
                        &mut runtime,
                        actions,
                        capture_travel,
                    );
                }
                Err(error) => errors.record(frame, "gstate", error),
            }
        }
        for call in std::env::var("PROBE_CALL")
            .unwrap_or_default()
            .split(';')
            .filter(|c| !c.is_empty())
        {
            let mut parts = call.split(':');
            let (at, name, function) = (
                parts.next().and_then(|v| v.parse::<usize>().ok()),
                parts.next().unwrap_or_default(),
                parts.next().unwrap_or_default(),
            );
            if at == Some(frame) {
                let target = scene
                    .actors
                    .iter()
                    .enumerate()
                    .find(|(_, a)| a.name.eq_ignore_ascii_case(name))
                    .and_then(|(i, a)| a.class.clone().map(|c| (i, c)));
                if let Some((index, class)) = target {
                    match runtime.dispatch_event(
                        index,
                        &class.package,
                        class.export_index,
                        function,
                    ) {
                        Ok(actions) => {
                            println!("CALL {name}.{function} actions={actions:?}");
                            if let Err(error) = apply_runtime_actions_with(
                                &mut scene,
                                &mut runtime,
                                actions,
                                capture_travel,
                            ) {
                                errors.record(frame, "call", error);
                            }
                        }
                        Err(error) => errors.record(frame, "call", error),
                    }
                }
            }
        }
        if let Some((at, path)) = &save_at
            && frame == *at
        {
            let bytes = runtime.save_game(&map_id)?;
            std::fs::write(path, &bytes)?;
            println!(
                "SAVED frame {frame} {} bytes to {}",
                bytes.len(),
                path.display()
            );
            report_wand(&scene, &mut runtime, "saved");
        }
        if frame + 1 == (seconds as f32 / delta_time()) as usize {
            report_wand(&scene, &mut runtime, "end");
        }
        let travel_url = TRAVEL.lock().unwrap().take();
        if reload_at.is_some_and(|at| frame == at * 60) || travel_url.is_some() {
            let travel = runtime.player_travel_state()?;
            println!("RELOAD at frame {frame}");
            let path = match &travel_url {
                Some(url) => {
                    let map = url.split('?').next().unwrap_or(url);
                    let map = if map.contains('.') {
                        map.to_owned()
                    } else {
                        format!("{map}.unr")
                    };
                    scene.path.with_file_name(map)
                }
                None => scene.path.clone(),
            };
            println!("TRAVELSTATE {travel:?}");
            scene = LoadedScene::load(path, &profile.settings())?;
            let console = ConsoleCommands::headless(&game_root, scene.settings())?;
            let persistent = runtime.take_persistent_objects();
            runtime = initialize_runtime_with_console(
                &mut scene,
                console,
                false,
                persistent,
                capture_travel,
            )?;
            player = runtime.player_actor();
            let actions = runtime.dispatch_player_event("Possess", &[])?;
            apply_runtime_actions_with(&mut scene, &mut runtime, actions, capture_travel)?;
            openhp1_scene::resolve_player_game_state(
                &mut scene,
                &mut runtime,
                Some(&travel),
                capture_travel,
            )?;
            let actions = runtime.initialize_player_hud()?;
            apply_runtime_actions_with(&mut scene, &mut runtime, actions, capture_travel)?;
            // Browse has returned, so a travel requested on arrival is dropped.
            runtime.finish_server_travel()?;
            TRAVEL.lock().unwrap().take();
        }
        if frame
            == std::env::var("PROBE_PLACE_AT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(60)
            && let Some(player) = player
            && let Ok(place) = std::env::var("PROBE_PLACE")
        {
            let p = place
                .split(',')
                .map(|c| c.parse::<f32>().unwrap())
                .collect::<Vec<_>>();
            match runtime.place_actor(player, [p[0], p[1], p[2]]) {
                Ok((placed, actions)) => {
                    println!("PLACE {placed}");
                    let _ = apply_runtime_actions_with(
                        &mut scene,
                        &mut runtime,
                        actions,
                        capture_travel,
                    );
                }
                Err(error) => errors.record(frame, "place", error),
            }
        }
        if let Ok(spec) = std::env::var("PROBE_PLACE_ACTOR") {
            // name:x,y,z@frame
            let (rest, at) = spec.split_once('@').unwrap();
            if at.parse::<usize>().ok() == Some(frame) {
                let (name, xyz) = rest.split_once(':').unwrap();
                let p = xyz
                    .split(',')
                    .map(|c| c.parse::<f32>().unwrap())
                    .collect::<Vec<_>>();
                if let Some(index) = scene
                    .actors
                    .iter()
                    .position(|a| a.name.eq_ignore_ascii_case(name))
                {
                    match runtime.place_actor(index, [p[0], p[1], p[2]]) {
                        Ok((placed, actions)) => {
                            println!("PLACEACTOR {name} {placed}");
                            let _ = apply_runtime_actions_with(
                                &mut scene,
                                &mut runtime,
                                actions,
                                capture_travel,
                            );
                        }
                        Err(error) => errors.record(frame, "place", error),
                    }
                }
            }
        }
        if let Ok(watch) = std::env::var("PROBE_LM") {
            let changed = scene.take_changed_lightmaps();
            for index in watch.split(',').filter_map(|v| v.parse::<usize>().ok()) {
                if changed.contains(&index) {
                    let image = &scene.render.lightmaps[index];
                    let sum: u64 = image.rgba.iter().map(|&v| u64::from(v)).sum();
                    println!("LM frame {frame} lightmap {index} sum {sum}");
                }
            }
        }
        if let Some(player) = player
            && let Some(target) = std::env::var("PROBE_WALK_TO").ok().map(|v| {
                let p = v
                    .split(',')
                    .map(|c| c.parse::<f32>().unwrap())
                    .collect::<Vec<_>>();
                glam::Vec3::new(p[0], p[1], scene.actors[player].location.z)
            })
        {
            let here = scene.actors[player].location;
            let delta = (target - here).clamp_length_max(400.0 / 60.0);
            if delta.length() > 0.5 {
                match runtime.apply_root_motion(player, delta.to_array()) {
                    Ok(actions) => {
                        let _ = apply_runtime_actions_with(
                            &mut scene,
                            &mut runtime,
                            actions,
                            capture_travel,
                        );
                    }
                    Err(error) => errors.record(frame, "walk", error),
                }
            }
            if frame % 60 == 0 {
                println!(
                    "WALK t={} at={:?}",
                    frame / 60,
                    scene.actors[player].location.round()
                );
            }
        }
        step(&mut scene, &mut runtime, player, frame, &mut errors);
        if let Ok(watch) = std::env::var("PROBE_WATCH") {
            // classes@frames, for example gnome,imp@15
            let (classes, every) = watch.split_once('@').unwrap_or((&watch, "60"));
            if frame % every.parse::<usize>().unwrap() == 0 {
                for (i, a) in scene.actors.iter().enumerate() {
                    if classes
                        .split(',')
                        .any(|class| a.class_name.eq_ignore_ascii_case(class))
                    {
                        println!(
                            "WATCH f={frame} {i} {} {:?} loc={:.1?} yaw={} anim={:?}",
                            a.name,
                            runtime.actor_state_name(i),
                            a.location.to_array(),
                            a.rotation.yaw & 0xffff,
                            a.animation.as_ref().map(|animation| &animation.sequence)
                        );
                    }
                }
            }
        }
        if let (Some(player), Some(start)) = (
            player,
            std::env::var("PROBE_FORWARD")
                .ok()
                .and_then(|v| v.parse::<usize>().ok()),
        ) && frame + 10 >= start
        {
            let actor = &scene.actors[player];
            let feet = actor.render.as_ref().map(|range| {
                scene.render.mesh.positions[range.vertices.clone()]
                    .iter()
                    .fold(f32::MAX, |m, v| m.min(v.z))
            });
            println!(
                "POS f={frame} feet={feet:?} loc={:.2?} pivot={:.2?} rot={:?} state={:?}",
                actor.location.to_array(),
                actor.pre_pivot.to_array(),
                actor.rotation,
                runtime.player_state_name()
            );
        }
    }

    if let Some(trace) = runtime.mover_trace() {
        for event in trace {
            println!("MOVERTRACE {event}");
        }
    }
    println!(
        "{} frames, {} distinct errors",
        seconds * 60,
        errors.seen.len()
    );
    let mut diagnostics = BTreeMap::<String, usize>::new();
    for actor in &scene.actors {
        for diagnostic in &actor.diagnostics {
            if diagnostic.starts_with("runtime") {
                println!(
                    "ACTOR {} {:?}: {diagnostic}",
                    actor.name,
                    actor.class.as_ref().map(|class| class.export_index)
                );
            }
            *diagnostics.entry(diagnostic.to_string()).or_default() += 1;
        }
    }
    if let Ok(index) = std::env::var("PROBE_ACTOR_NAME").map(|v| v.parse::<usize>().unwrap()) {
        let actor = &scene.actors[index];
        println!("ACTORNAME {index} {} {}", actor.name, actor.class_name);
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
    let apply = |scene: &mut LoadedScene,
                 runtime: &mut ScriptRuntime,
                 actions: Vec<openhp1_runtime::ActorAction>,
                 errors: &mut Errors| {
        if std::env::var_os("PROBE_SOUNDS").is_some() {
            for action in &actions {
                if let openhp1_runtime::ActorAction::PlaySound { actor, slot, .. } = action {
                    println!(
                        "SOUND t={:.1} {} slot={slot}",
                        frame as f32 / 60.0,
                        scene.actors.get(*actor).map_or("?", |a| a.name.as_str())
                    );
                }
            }
        }
        if std::env::var_os("PROBE_LOG").is_some() {
            for action in &actions {
                if let openhp1_runtime::ActorAction::Log { actor, message, .. } = action {
                    println!(
                        "LOG t={:.1} {} {message}",
                        frame as f32 / 60.0,
                        scene.actors.get(*actor).map_or("?", |a| a.name.as_str())
                    );
                }
            }
        }
        if let Err(error) = apply_runtime_actions_with(scene, runtime, actions, capture_travel) {
            errors.record(frame, "actions", error);
        }
    };

    match scene.tick_animations_with_completions(delta_time(), true) {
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
    if std::env::var_os("DBG_STATES").is_some() && frame % 60 == 0 {
        eprintln!("FRAME {frame}");
    }
    if let Err(error) = openhp1_scene::sync_runtime_pose(scene, runtime) {
        errors.record(frame, "pose sync", error);
    }
    // The game shell's per-frame lighting, seen from the origin.
    if let Err(error) = scene.refresh_moving_brushes() {
        errors.record(frame, "moving brushes", error);
    }
    if let Err(error) = scene.refresh_mover_lightmaps() {
        errors.record(frame, "mover lighting", error);
    }
    match runtime.level_time_seconds() {
        Ok(time) => {
            if let Err(error) = scene.animate_lights(time) {
                errors.record(frame, "light animation", error);
            }
        }
        Err(error) => errors.record(frame, "level time", error),
    }
    if let Err(error) = scene.refresh_dynamic_lights() {
        errors.record(frame, "dynamic lighting", error);
    }
    if let Err(error) = scene.refresh_corona_movers() {
        errors.record(frame, "corona movers", error);
    }
    if let Err(error) = scene.light_actors(glam::Vec3::ZERO, Default::default(), delta_time(), None)
    {
        errors.record(frame, "actor lighting", error);
    }
    if std::env::var_os("PROBE_AIM_MOUSE").is_some()
        && let Some((start, end)) = std::env::var("PROBE_AIM").ok().and_then(|v| {
            let (a, b) = v.split_once(',')?;
            Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
        })
    {
        runtime.set_key_down(1, (start..end).contains(&frame));
    }
    if let Ok(range) = std::env::var("PROBE_TRACE_FRAMES")
        && let Some((a, b)) = range.split_once(',')
    {
        let on = "/private/tmp/claude-501/s/981699480340/scratchpad/trace_on";
        if (a.parse::<usize>().unwrap()..b.parse::<usize>().unwrap()).contains(&frame) {
            let _ = std::fs::write(on, "");
            eprintln!("TRACE frame {frame}");
        } else {
            let _ = std::fs::remove_file(on);
        }
    }
    if std::env::var_os("PROBE_STATES").is_some() && frame % 60 == 0 {
        println!("STATE f={frame} {:?}", runtime.player_state_name());
    }
    if std::env::var_os("PROBE_SCRIPT_CONSOLE").is_some() {
        runtime.set_script_console(Some(openhp1_runtime::ScriptConsole));
    }
    if let Some((start, end)) = std::env::var("PROBE_SKIP").ok().and_then(|v| {
        let (a, b) = v.split_once(',')?;
        Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
    }) {
        let held = (start..end).contains(&frame);
        if frame == start || frame == end {
            println!(
                "SKIP f={frame} held={held} state={:?}",
                runtime.player_state_name()
            );
        }
        if let Err(error) = runtime.set_input_buttons(&[("bSkipCutScene".to_owned(), held)]) {
            errors.record(frame, "skip", error);
        }
    }
    match runtime
        .set_player_input(
            if let Some(start) = std::env::var("PROBE_FORWARD")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|start| frame >= *start)
            {
                let turn = std::env::var("PROBE_FORWARD_TURN")
                    .ok()
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(0.0);
                let back = std::env::var("PROBE_FORWARD_BACK")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .is_some_and(|back| frame >= back);
                PlayerInput {
                    base_y: if back { -6_000.0 } else { 6_000.0 },
                    mouse_x: if frame < start + 30 { turn } else { 0.0 },
                    jump: std::env::var("PROBE_JUMP_AT")
                        .ok()
                        .and_then(|v| v.parse::<usize>().ok())
                        == Some(frame),
                    ..PlayerInput::default()
                }
            } else if std::env::var_os("PROBE_WALK").is_some() && frame >= 60 {
                let phase = (frame / 120) % 4;
                PlayerInput {
                    base_y: 6_000.0,
                    mouse_x: if phase == 1 {
                        60.0
                    } else if phase == 3 {
                        -60.0
                    } else {
                        0.0
                    },
                    strafe: if phase == 2 { 6_000.0 } else { 0.0 },
                    ..PlayerInput::default()
                }
            } else if let Some((start, end)) = std::env::var("PROBE_AIM").ok().and_then(|v| {
                let (a, b) = v.split_once(',')?;
                Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
            }) {
                if frame == start || frame == end {
                    println!(
                        "AIM f={frame} {}",
                        if frame == start { "press" } else { "release" }
                    );
                }
                PlayerInput {
                    alt_fire: (start..end).contains(&frame),
                    alt_fire_pressed: frame == start,
                    alt_fire_released: frame == end,
                    jump: std::env::var("PROBE_AIM_JUMP")
                        .ok()
                        .and_then(|v| v.parse::<usize>().ok())
                        == Some(frame),
                    base_y: if std::env::var_os("PROBE_AIM_WALK").is_some() {
                        6_000.0
                    } else {
                        0.0
                    },
                    mouse_x: if std::env::var_os("PROBE_AIM_TURN").is_some() {
                        12.0
                    } else if std::env::var_os("PROBE_AIM_WALK").is_some() && frame % 40 < 20 {
                        30.0
                    } else {
                        0.0
                    },
                    ..PlayerInput::default()
                }
            } else {
                PlayerInput::default()
            },
        )
        .and_then(|_| runtime.tick(delta_time()))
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
    if std::env::var_os("PROBE_VERTS").is_some() && frame % 600 == 0 {
        println!(
            "VERTCOUNT f={frame} positions={}",
            scene.render.mesh.positions.len()
        );
    }
    if std::env::var_os("PROBE_LUMOS_SURF").is_some() {
        let lumos = runtime.player_lumos().ok().flatten();
        let zone = lumos
            .map(|l| {
                scene.zone_at(openhp1_scene::unreal_to_render(glam::Vec3::from_array(
                    l.location,
                )))
            })
            .unwrap_or(0);
        let changed = scene.update_lumos_surfaces(lumos, zone);
        if changed || frame % 60 == 0 {
            let alphas = scene
                .render
                .vertex_opacities
                .iter()
                .map(|o| (o.opacity * 255.0).round() as u8)
                .collect::<Vec<_>>();
            println!(
                "LUMOSSURF f={frame} changed={changed} zone={zone} player={lumos:?} alphas={alphas:?}"
            );
        }
    }
    if std::env::var("PROBE_LUMOS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        == Some(frame)
    {
        let wand = scene
            .actors
            .iter()
            .enumerate()
            .find(|(_, a)| a.class_name.eq_ignore_ascii_case("baseWand"))
            .and_then(|(i, a)| a.class.clone().map(|c| (i, c)));
        if let Some((index, class)) = wand {
            match runtime.dispatch_event(index, &class.package, class.export_index, "LumosTurnOn") {
                Ok(actions) => {
                    println!("LUMOS on f={frame} actions={}", actions.len());
                    if let Err(error) =
                        openhp1_scene::apply_runtime_actions_with(scene, runtime, actions, |_| {
                            Ok(())
                        })
                    {
                        println!("LUMOS apply error {error}");
                    }
                }
                Err(error) => println!("LUMOS error {error}"),
            }
        } else {
            println!("LUMOS no wand");
        }
    }
    if std::env::var_os("PROBE_LUMOS").is_some()
        && (frame % 30 == 0 || (2350..2358).contains(&frame))
    {
        let harry = scene
            .actors
            .iter()
            .find(|a| a.class_name.eq_ignore_ascii_case("harry"))
            .map(|a| a.location);
        if let Some(harry) = harry {
            for actor in &scene.actors {
                if actor.class_name.to_ascii_lowercase().contains("lumos")
                    || std::env::var("PROBE_WATCH").is_ok_and(|w| {
                        actor
                            .class_name
                            .to_ascii_lowercase()
                            .contains(&w.to_ascii_lowercase())
                    })
                {
                    println!(
                        "LUMOSACTOR f={frame} {} {} tex={} rel={:?} abs={:?} hidden={} dt={}",
                        actor.name,
                        actor.class_name,
                        "?",
                        (actor.location - harry).round(),
                        actor.location.round(),
                        actor.hidden,
                        actor.draw_type
                    );
                }
            }
        }
    }
    // PROBE_KEY=frame:key:action[;...] sends a console KeyEvent.
    if let Ok(keys) = std::env::var("PROBE_KEY") {
        if let Ok(spec) = std::env::var("PROBE_SERVER_TRAVEL")
            && let Some((at, url)) = spec.split_once(':')
            && at.parse::<usize>().ok() == Some(frame)
        {
            match runtime.server_travel(url, false) {
                Ok(actions) => {
                    for action in &actions {
                        println!("TRAVEL_ACTION {:.200}", format!("{action:?}"));
                    }
                }
                Err(error) => println!("SERVER_TRAVEL error {error}"),
            }
        }
        for entry in keys.split(';') {
            let parts: Vec<_> = entry.split(':').collect();
            if parts.len() >= 3 && parts[0].parse::<usize>().ok() == Some(frame) {
                let (key, action) = (parts[1].parse().unwrap(), parts[2].parse().unwrap());
                let delta = parts.get(3).map_or(0.0, |d| d.parse().unwrap());
                match runtime.console_key_event(key, action, delta) {
                    Ok((handled, actions)) => {
                        println!(
                            "KEY f={frame} {key}:{action} handled={handled} actions={}",
                            actions.len()
                        );
                        for action in &actions {
                            println!("KEY_ACTION {:.200}", format!("{action:?}"));
                        }
                        let _ = apply_runtime_actions_with(scene, runtime, actions, capture_travel);
                        println!("PAUSED f={frame} {:?}", runtime.level_paused());
                    }
                    Err(error) => println!("KEY f={frame} error {error}"),
                }
            }
        }
    }
    if let Ok(at) = std::env::var("PROBE_CANVAS")
        && at
            .split(',')
            .any(|f| f.parse::<usize>().ok() == Some(frame))
    {
        runtime.set_script_console(Some(openhp1_runtime::ScriptConsole));
        let (cw, ch) = std::env::var("PROBE_CANVAS_SIZE")
            .ok()
            .and_then(|v| {
                let (w, h) = v.split_once('x')?;
                Some((w.parse().ok()?, h.parse().ok()?))
            })
            .unwrap_or((1024, 768));
        // PROBE_LOADING draws the loading screen in those passes.
        let loading = std::env::var_os("PROBE_LOADING").is_some();
        if loading {
            println!("LOADING fade={:?}", runtime.begin_loading_screen().unwrap());
            runtime.show_loading_picture().unwrap();
        }
        match runtime.render_canvas(cw, ch) {
            Ok((canvas, actions)) => {
                println!(
                    "CANVAS f={frame} tiles={} actors={} actions={}",
                    canvas.tiles.len(),
                    canvas.actors.len(),
                    actions.len()
                );
                for tile in canvas.tiles.iter().take(40) {
                    println!("TILE {tile:?}");
                }
                for actor in &canvas.actors {
                    println!("CANVAS_ACTOR {actor:?}");
                }
                for action in &actions {
                    println!("CANVAS_ACTION {:.200}", format!("{action:?}"));
                }
                let _ = apply_runtime_actions_with(scene, runtime, actions, capture_travel);
            }
            Err(error) => println!("CANVAS f={frame} error {error}"),
        }
        if loading {
            runtime.cancel_loading_screen().unwrap();
        }
    }
    if std::env::var_os("PROBE_MOVERS").is_some() && frame == 1 {
        for a in &scene.actors {
            if a.draw_type != 3 || a.hidden {
                continue;
            }
            let Some(r) = &a.render else { continue };
            let pts = &scene.render.mesh.positions[r.vertices.clone()];
            let (mut lo, mut hi) = (pts[0], pts[0]);
            for p in pts {
                lo = lo.min(*p);
                hi = hi.max(*p);
            }
            let mut mats = std::collections::BTreeSet::new();
            for i in r.vertices.clone() {
                let m = &scene.render.surface_materials[scene.render.mesh.vertex_surfaces[i]];
                let tex = m.texture;
                mats.insert(format!("{tex:?}:{:?}:m{}", m.mode, m.masked));
            }
            let colors = &scene.render.mesh.vertex_colors[r.vertices.clone()];
            let cmax = colors.iter().fold(glam::Vec3::ZERO, |m, c| m.max(*c));
            let cmin = colors.iter().fold(glam::Vec3::splat(9.0), |m, c| m.min(*c));
            println!(
                "MATS {} {mats:?} color_min={cmin:?} color_max={cmax:?}",
                a.name
            );
            println!(
                "MOVER {} {} loc={:?} size={:?} lo={:?}",
                a.name,
                a.class_name,
                a.location.round(),
                (hi - lo).round(),
                lo.round()
            );
        }
    }
    if std::env::var_os("PROBE_SPRITES").is_some() && frame == 2450 {
        for (i, a) in scene.actors.iter().enumerate() {
            if a.draw_type == 1 && !a.hidden {
                let tex = format!("{i}");
                if !tex.starts_with("None") {
                    println!(
                        "SPRITE {} {} {tex} loc={:?}",
                        a.name,
                        a.class_name,
                        a.location.round()
                    );
                }
            }
        }
    }
    if std::env::var("PROBE_EMITTER").is_ok() && frame == 2450 {
        let want = std::env::var("PROBE_EMITTER").unwrap();
        if let Ok(emitters) = runtime.particle_emitters() {
            for e in emitters {
                if want == "*" || scene.actors[e.actor].class_name.eq_ignore_ascii_case(&want) {
                    println!("EMITTER {} {:?}", scene.actors[e.actor].name, e);
                }
            }
        }
    }
    if std::env::var_os("PROBE_WAND").is_some() {
        match runtime.weapon_attachments() {
            Ok(attachments) => {
                if let Err(error) = scene.sync_weapon_attachments(attachments) {
                    errors.record(frame, "weapon sync", error);
                }
            }
            Err(error) => errors.record(frame, "weapon attachments", error),
        }
    }
    if std::env::var_os("PROBE_WAND").is_some() && frame % 30 == 0 {
        let harry = scene
            .actors
            .iter()
            .find(|a| a.class_name.eq_ignore_ascii_case("harry"));
        let wand = scene
            .actors
            .iter()
            .find(|a| a.class_name.eq_ignore_ascii_case("baseWand"));
        if let (Some(harry), Some(wand)) = (harry, wand)
            && let Some(range) = &wand.render
        {
            let verts = &scene.render.mesh.positions[range.vertices.clone()];
            let center = verts.iter().copied().sum::<glam::Vec3>() / verts.len().max(1) as f32;
            let (min, max) = verts
                .iter()
                .fold((glam::Vec3::MAX, glam::Vec3::MIN), |(a, b), v| {
                    (a.min(*v), b.max(*v))
                });
            if let Ok(poses) = scene.runtime_weapon_poses() {
                for (_, loc, rot) in poses {
                    let r = |v: i32| v as f32 * std::f32::consts::PI / 32768.0;
                    let (sp, cp) = r(rot[0]).sin_cos();
                    let (sy, cy) = r(rot[1]).sin_cos();
                    let (sr, cr) = r(rot[2]).sin_cos();
                    let z = glam::Vec3::new(
                        -(cr * sp * cy + sr * sy),
                        -(cr * sp * sy - sr * cy),
                        cr * cp,
                    );
                    let loc = glam::Vec3::from_array(loc);
                    // `baseWand.GetWandEndPoint`: WeaponLoc - (vect(0,0,20) >> WeaponRot).
                    let tip = loc - z * 20.0;
                    let far = verts
                        .iter()
                        .copied()
                        .max_by(|a, b| a.distance(loc).total_cmp(&b.distance(loc)))
                        .unwrap_or_default();
                    println!(
                        "TIP f={frame} rot={rot:?} weaponloc_rel={:?} tip_rel={:?} far_rel={:?} tip_to_far={:.1}",
                        (loc - harry.location).round(),
                        (tip - harry.location).round(),
                        (far - harry.location).round(),
                        tip.distance(far)
                    );
                }
            }
            println!(
                "WAND f={frame} rel_center={:?} extent={:?} harry_rot={:?}",
                (center - harry.location).round(),
                (max - min).round(),
                harry.rotation
            );
        }
    }
    if let Ok(names) = std::env::var("PROBE_TRACK")
        && frame
            % std::env::var("PROBE_TRACK_EVERY")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(30)
            == 0
    {
        for actor in &scene.actors {
            if names
                .split(',')
                .any(|name| actor.name.eq_ignore_ascii_case(name))
            {
                if frame == 0 {
                    println!(
                        "TRACKINDEX {} {}",
                        actor.name,
                        scene
                            .actors
                            .iter()
                            .position(|a| std::ptr::eq(a, actor))
                            .unwrap()
                    );
                }
                if let Some(range) = &actor.render {
                    let verts = &scene.render.mesh.positions[range.vertices.clone()];
                    let max = verts.iter().fold(f32::MIN, |m, v| m.max(v.y));
                    let mean = verts.iter().map(|v| v.y).sum::<f32>() / verts.len().max(1) as f32;
                    thread_local! { static REST: std::cell::RefCell<Vec<glam::Vec3>> = const { std::cell::RefCell::new(Vec::new()) }; }
                    let moved = REST.with(|rest| {
                        let mut rest = rest.borrow_mut();
                        if rest.is_empty() {
                            *rest = verts.to_vec();
                        }
                        rest.iter()
                            .zip(verts)
                            .map(|(a, b)| (*b - *a, *a))
                            .max_by(|x, y| x.0.length().total_cmp(&y.0.length()))
                            .unwrap_or_default()
                    });
                    println!(
                        "VERTS t={:.1} {} maxy={max:.0} meany={mean:.1} most_moved_delta={:?} at_rest={:?}",
                        frame as f32 / 60.0,
                        actor.name,
                        moved.0.round(),
                        moved.1.round()
                    );
                }
                println!(
                    "TRACK t={:.1} {} loc={:?} rot={:?} pivot={:?} scale={} hidden={} anim={:?}",
                    frame as f32 / 60.0,
                    actor.name,
                    actor.location.to_array().map(|v| v.round()),
                    actor.rotation,
                    actor.pre_pivot,
                    actor.draw_scale,
                    actor.hidden,
                    actor
                        .animation
                        .as_ref()
                        .map(|a| (&a.sequence, (a.phase * 100.0).round()))
                );
            }
        }
    }
    match runtime.player_view(location, rotation) {
        Ok((view, actions)) => {
            if std::env::var_os("PROBE_VIEW").is_some()
                && frame
                    % std::env::var("PROBE_VIEW_EVERY")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(60)
                    == 0
            {
                println!(
                    "VIEW t={} f={frame} actor={} {} loc={:?} rot={:?} fov={} flash={:?}",
                    frame / 60,
                    view.actor,
                    scene
                        .actors
                        .get(view.actor)
                        .map_or("?", |a| a.name.as_str()),
                    view.location.map(|v| v.round()),
                    view.rotation,
                    view.fov_degrees,
                    view.flash_fog
                );
            }
            apply(scene, runtime, actions, errors)
        }
        Err(error) => errors.record(frame, "player view", error),
    }
    match runtime.update_player_hud_game() {
        Ok(actions) => apply(scene, runtime, actions, errors),
        Err(error) => errors.record(frame, "HUD update", error),
    }
    for texture in scene.scripted_textures() {
        match runtime.render_scripted_texture(&texture) {
            Ok((draws, actions)) => {
                if std::env::var_os("PROBE_SCRIPTED").is_some() && frame % 60 == 0 {
                    println!(
                        "SCRIPTED f={frame} {}#{} draws={} {:?}",
                        texture.package,
                        texture.export_index,
                        draws.len(),
                        draws.first()
                    );
                }
                apply(scene, runtime, actions, errors);
                match scene.draw_scripted_texture(&texture, &draws) {
                    Ok(changed) => {
                        if let (Ok(path), Some(&index)) =
                            (std::env::var("PROBE_SCRIPTED_PPM"), changed.first())
                        {
                            let image = &scene.render.textures[index];
                            let mut bytes =
                                format!("P6 {} {} 255\n", image.width, image.height).into_bytes();
                            for pixel in image.rgba.chunks_exact(4) {
                                bytes.extend(&pixel[..3]);
                            }
                            std::fs::write(format!("{path}{}.ppm", texture.export_index), bytes)
                                .unwrap();
                        }
                    }
                    Err(error) => errors.record(frame, "scripted draw", error),
                }
            }
            Err(error) => errors.record(frame, "RenderTexture", error),
        }
    }
}
