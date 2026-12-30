use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use openhp1_package::{
    GameProfile, GameSettings, open_game_installation, resolve_game_installation,
};
use openhp1_render::RendererSettings;
use openhp1_runtime::ScriptRuntime;
use openhp1_scene::LoadedScene;
use tracing::{info, warn};
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};
use winit::event_loop::EventLoop;

use crate::{
    Frontend,
    app::{GameApp, RunSetup, StartSlot},
    frontend::frontend_loader,
};

/// Gives the per-frame parallel work one thread per performance core. Each
/// parallel step ends when its slowest thread does, so threads that land on
/// efficiency cores make every step longer. Keeps rayon's own size when
/// `RAYON_NUM_THREADS` is set or the core kinds are unknown.
fn size_worker_pool() {
    if env::var_os("RAYON_NUM_THREADS").is_some() {
        return;
    }
    let Some(threads) = performance_cores() else {
        return;
    };
    match rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
    {
        Ok(()) => info!(threads, "sized the worker pool to the performance cores"),
        Err(error) => warn!(%error, "could not size the worker pool"),
    }
}

/// The performance cores of an Apple silicon Mac.
#[cfg(target_os = "macos")]
fn performance_cores() -> Option<usize> {
    let output = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.perflevel0.logicalcpu"])
        .output()
        .ok()?;
    parse_core_count(&output.stdout)
}

#[cfg(not(target_os = "macos"))]
fn performance_cores() -> Option<usize> {
    None
}

#[cfg(any(target_os = "macos", test))]
fn parse_core_count(output: &[u8]) -> Option<usize> {
    std::str::from_utf8(output)
        .ok()?
        .trim()
        .parse()
        .ok()
        .filter(|&count| count > 0)
}

/// Runs `game` with the frontend `F` until the player exits. Executables call
/// this from `main` with the profile of the original game they run.
pub fn run<F: Frontend>(game: GameProfile) -> Result<()> {
    let settings = game.settings();
    let log_path = init_logging(&settings)?;
    info!(path = %log_path.display(), "logging game diagnostics");
    size_worker_pool();

    let options = options()?;
    let installation = || match &options.game_dir {
        Some(root) => open_game_installation(&settings, root),
        None => resolve_game_installation(&settings),
    };
    let save_dir = save_dir(&settings, options.save_slot);
    let save = match options.save {
        Some(slot) => {
            let path = save_dir.join(format!("save{slot}.usa"));
            let bytes = fs::read(&path)
                .with_context(|| format!("could not read saved game {}", path.display()))?;
            let map = ScriptRuntime::saved_game_map(&bytes)
                .with_context(|| format!("could not read saved game {}", path.display()))?;
            Some((slot, map, bytes))
        }
        None => None,
    };
    let level = match (&options.level, &save, options.new_game) {
        (Some(level), _, _) => level.clone(),
        (None, Some((_, map, _)), _) => saved_map_path(installation()?.root(), map)?,
        // A new game opens its map from the startup map's directory, as the
        // in-game New Game does from the current map's.
        (None, None, Some(_)) => installation()?
            .startup_map()
            .parent()
            .context("the startup map has no directory")?
            .join(F::NEW_GAME_MAP),
        (None, None, None) => installation()?.startup_map().to_path_buf(),
    };
    let start = match (save, options.new_game) {
        (Some((slot, _, bytes)), _) => Some(StartSlot::Load { slot, bytes }),
        (None, Some(slot)) => Some(StartSlot::New { slot }),
        (None, None) => None,
    };
    let scene = LoadedScene::load(level, &settings)?;
    let diagnostics = scene
        .actors
        .iter()
        .flat_map(|actor| {
            actor
                .diagnostics
                .iter()
                .map(move |message| (actor, message))
        })
        .collect::<Vec<_>>();
    for (actor, message) in &diagnostics {
        warn!(
            actor = actor.name,
            class = actor.class_name,
            draw_type = actor.draw_type,
            diagnostic = message.as_str(),
            "scene actor capability diagnostic"
        );
    }
    info!(
        actors = scene.actors.len(),
        diagnostics = diagnostics.len(),
        "loaded scene capabilities"
    );
    let event_loop = EventLoop::new()?;
    event_loop.run_app(&mut GameApp::new(
        scene,
        options.renderer,
        start,
        RunSetup {
            load_frontend: frontend_loader::<F>(),
            light_ray_classes: F::LIGHT_RAY_CLASSES,
            save_dir,
        },
    ))?;
    Ok(())
}

/// The folder that holds a run's saves: `Saves` in the settings folder, or
/// its `Slot<n>` folder for save slot `n`. HP2's `Core.dll`
/// `appSetSaveSlotDir` (`0x101566e0`) builds the same `SavePath * "Slot<n>"`
/// for the retail launcher's `-SAVESLOT=<n>`, and the engine's numbered saves
/// are written inside it.
fn save_dir(settings: &GameSettings, save_slot: Option<u32>) -> PathBuf {
    let saves = settings.dir().join("Saves");
    match save_slot {
        Some(slot) => saves.join(format!("Slot{slot}")),
        None => saves,
    }
}

fn init_logging(settings: &GameSettings) -> Result<PathBuf> {
    let directory = settings.dir().join("Logs");
    fs::create_dir_all(&directory).context("could not create logs directory")?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before the Unix epoch")?
        .as_millis();
    let path = directory.join(format!(
        "{}-game-{timestamp}.log",
        settings.config_name().to_ascii_lowercase()
    ));
    let file = File::create(&path)
        .with_context(|| format!("could not create diagnostic log {}", path.display()))?;
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(EnvFilter::from_default_env()))
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(Mutex::new(file))
                .with_filter(EnvFilter::new(
                    "info,symphonia_bundle_mp3=off,symphonia_metadata=error",
                )),
        )
        .try_init()
        .context("could not initialize diagnostic logging")?;
    Ok(path)
}

/// The map a save names, which saves record relative to the game root, as the
/// in-game load does.
fn saved_map_path(root: &Path, map: &str) -> Result<PathBuf> {
    let relative = Path::new(map);
    if !relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
        || !relative
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("unr"))
    {
        bail!("saved map identifier `{map}` is invalid");
    }
    Ok(root.join(relative))
}

struct Options {
    level: Option<PathBuf>,
    game_dir: Option<PathBuf>,
    save: Option<u32>,
    new_game: Option<u32>,
    save_slot: Option<u32>,
    renderer: Option<RendererSettings>,
}

fn options() -> Result<Options> {
    options_from(env::args_os().skip(1))
}

fn options_from(arguments: impl IntoIterator<Item = OsString>) -> Result<Options> {
    let mut options = Options {
        level: None,
        game_dir: None,
        save: None,
        new_game: None,
        save_slot: None,
        renderer: None,
    };
    let mut arguments = arguments.into_iter();
    while let Some(argument) = arguments.next() {
        if argument == "--level" {
            options.level = Some(
                arguments
                    .next()
                    .map(PathBuf::from)
                    .context("--level requires a map path")?,
            );
            continue;
        }
        if argument == "--game-dir" {
            let folder = arguments
                .next()
                .context("--game-dir requires the game folder")?;
            options.game_dir = Some(
                std::path::absolute(&folder)
                    .with_context(|| format!("could not resolve {}", folder.display()))?,
            );
            continue;
        }
        if argument == "--save" {
            let slot = arguments
                .next()
                .context("--save requires a save slot")?
                .to_str()
                .and_then(|slot| slot.parse().ok())
                .context("--save requires a numeric save slot")?;
            options.save = Some(slot);
            continue;
        }
        if argument == "--save-slot" {
            let slot = arguments
                .next()
                .context("--save-slot requires a save slot")?
                .to_str()
                .and_then(|slot| slot.parse().ok())
                .context("--save-slot requires a numeric save slot")?;
            options.save_slot = Some(slot);
            continue;
        }
        if argument == "--new-game" {
            let slot = arguments
                .next()
                .context("--new-game requires a save slot")?
                .to_str()
                .and_then(|slot| slot.parse().ok())
                .context("--new-game requires a numeric save slot")?;
            options.new_game = Some(slot);
            continue;
        }
        let argument = argument
            .to_str()
            .context("renderer arguments must be valid UTF-8")?;
        let renderer = options.renderer.get_or_insert_default();
        if let Some(value) = argument.strip_prefix("--renderer=") {
            renderer.mode = value.parse()?;
        } else if let Some(value) = argument.strip_prefix("--tone-mapper=") {
            renderer.tone_mapper = value.parse()?;
        } else if let Some(value) = argument.strip_prefix("--ambient-occlusion=") {
            renderer.ambient_occlusion = value.parse()?;
        } else if let Some(value) = argument.strip_prefix("--anti-aliasing=") {
            renderer.antialiasing = value.parse()?;
        } else {
            bail!(
                "usage: [--game-dir <game folder>] [--level <map path>] [--save <slot>] \
                 [--new-game <slot>] [--save-slot <slot>] \
                 [--renderer=classic|modern] \
                 [--tone-mapper=agx|reinhard|aces] [--ambient-occlusion=off|ssao|xegtao] \
                 [--anti-aliasing=off|fxaa|smaa]"
            );
        }
    }
    if options.new_game.is_some() && (options.save.is_some() || options.level.is_some()) {
        bail!("--new-game cannot be combined with --save or --level");
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openhp1_render::{AmbientOcclusion, Antialiasing, RendererMode, ToneMapper};

    #[test]
    fn parses_renderer_and_level_options() {
        let defaults = options_from([]).unwrap();
        assert_eq!(defaults.level, None);
        assert_eq!(defaults.renderer, None);

        let options = options_from([
            OsString::from("--renderer=modern"),
            OsString::from("--tone-mapper=aces"),
            OsString::from("--ambient-occlusion=xegtao"),
            OsString::from("--anti-aliasing=fxaa"),
            OsString::from("--level"),
            OsString::from("/game/Maps/Lev2_HogFront.unr"),
        ])
        .unwrap();
        assert_eq!(
            options.level,
            Some(PathBuf::from("/game/Maps/Lev2_HogFront.unr"))
        );
        let renderer = options.renderer.unwrap();
        assert_eq!(renderer.mode, RendererMode::Modern);
        assert_eq!(renderer.tone_mapper, ToneMapper::Aces);
        assert_eq!(renderer.ambient_occlusion, AmbientOcclusion::XeGtao);
        assert_eq!(renderer.antialiasing, Antialiasing::Fxaa);
    }

    #[test]
    fn parses_game_dir_and_save_options() {
        let options = options_from([
            OsString::from("--game-dir"),
            OsString::from("/games/HP2"),
            OsString::from("--save"),
            OsString::from("3"),
        ])
        .unwrap();
        assert_eq!(options.game_dir, Some(PathBuf::from("/games/HP2")));
        assert_eq!(options.save, Some(3));
        assert_eq!(options.renderer, None);
        assert!(options_from([OsString::from("--save"), OsString::from("x")]).is_err());
        assert!(options_from([OsString::from("--game-dir")]).is_err());

        let options = options_from([OsString::from("--new-game"), OsString::from("0")]).unwrap();
        assert_eq!(options.new_game, Some(0));
        assert_eq!(options.save, None);
        assert!(options_from([OsString::from("--new-game"), OsString::from("x")]).is_err());
        assert!(
            options_from([
                OsString::from("--new-game"),
                OsString::from("0"),
                OsString::from("--save"),
                OsString::from("0"),
            ])
            .is_err()
        );
    }

    #[test]
    fn save_slots_select_their_own_folder() {
        let options = options_from([
            OsString::from("--save-slot"),
            OsString::from("2"),
            OsString::from("--save"),
            OsString::from("0"),
        ])
        .unwrap();
        assert_eq!(options.save_slot, Some(2));
        assert_eq!(options.save, Some(0));
        assert!(options_from([OsString::from("--save-slot"), OsString::from("x")]).is_err());

        let settings = GameSettings::new(GameProfile::HP2, "/settings");
        assert_eq!(save_dir(&settings, None), Path::new("/settings/Saves"));
        assert_eq!(
            save_dir(&settings, Some(2)),
            Path::new("/settings/Saves/Slot2")
        );
    }

    #[test]
    fn saved_maps_resolve_below_the_game_root() {
        assert_eq!(
            saved_map_path(Path::new("/games/HP2"), "Maps/Grounds_Night.unr").unwrap(),
            PathBuf::from("/games/HP2/Maps/Grounds_Night.unr")
        );
        assert!(saved_map_path(Path::new("/games/HP2"), "../escape.unr").is_err());
        assert!(saved_map_path(Path::new("/games/HP2"), "Maps/readme.txt").is_err());
    }

    #[test]
    fn core_counts_parse_from_sysctl_output() {
        assert_eq!(super::parse_core_count(b"16\n"), Some(16));
        assert_eq!(super::parse_core_count(b"0\n"), None);
        assert_eq!(super::parse_core_count(b""), None);
    }
}
