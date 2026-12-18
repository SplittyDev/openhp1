// Scratch probe (not committed): world surfaces owned by a brush actor.
use openhp1_map::{Model, world_model_export};
use openhp1_package::Package;
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let s = package.summary();
    let names: Vec<String> = env::args().skip(2).collect();
    let mut referenced = vec![false; model.surfaces.len()];
    for n in &model.nodes {
        if let Some(r) = referenced.get_mut(n.surface as usize) {
            *r = true;
        }
    }
    for (i, surf) in model.surfaces.iter().enumerate() {
        let owner = s.object_name(surf.brush_actor).unwrap_or("-");
        if names.iter().any(|n| n == owner)
            || (names.iter().any(|n| n == "--orphans") && !referenced[i])
        {
            let lm = model.light_maps.get(surf.light_map as usize);
            println!(
                "surf {i} {owner} {} flags={:#x} lm={} has_node={} base={:?} n={:?} lmap={:?}",
                s.object_name(surf.texture).unwrap_or("-"),
                surf.poly_flags.bits(),
                surf.light_map,
                referenced[i],
                model.points[surf.base_point as usize],
                model.vectors[surf.normal as usize],
                lm
            );
        }
    }
    Ok(())
}
