// Scratch probe (not committed): report brush assembly diagnostics for every map in a folder.
use std::{env, path::PathBuf};
fn main() {
    let a = env::args().skip(1).collect::<Vec<_>>();
    let profile = if a[0] == "hp2" {
        openhp1_scene::GameProfile::HP2
    } else {
        openhp1_scene::GameProfile::HP1
    };
    let settings = profile.settings();
    let mut maps = std::fs::read_dir(&a[1])
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("unr")))
        .collect::<Vec<PathBuf>>();
    maps.sort();
    for map in maps {
        match openhp1_scene::LoadedScene::load(map.clone(), &settings) {
            Ok(scene) => {
                let lightmaps = scene.render.lightmaps.len();
                for actor in &scene.actors {
                    for d in actor.diagnostics.iter().filter(|d| d.contains("brush")) {
                        println!("{} {}: {d}", map.display(), actor.name);
                    }
                }
                println!(
                    "ok {} lightmaps={lightmaps}",
                    map.file_name().unwrap().to_string_lossy()
                );
            }
            Err(e) => println!("LOAD FAIL {}: {e:#}", map.display()),
        }
    }
}
