// Scratch probe (not committed): the light actor list of light maps.
use openhp1_map::{Model, world_model_export};
use openhp1_package::{ObjectReference, Package};
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let wanted: Vec<usize> = env::args().skip(2).map(|v| v.parse().unwrap()).collect();
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let s = package.summary();
    for &i in &wanted {
        let lm = &model.light_maps[i];
        let mut names = Vec::new();
        if lm.light_actors >= 0 {
            let mut k = lm.light_actors as usize;
            while let Some(&r) = model.lights.get(k) {
                if r == ObjectReference::None {
                    break;
                }
                names.push(s.object_name(r).unwrap_or("?").to_owned());
                k += 1;
            }
        }
        println!(
            "lm {i} clamp={:?} scale={:?} lights={names:?}",
            lm.clamp, lm.scale
        );
    }
    Ok(())
}
