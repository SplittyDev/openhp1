// Scratch probe (not committed): world nodes whose surface texture name contains a string.
use openhp1_map::{Model, world_model_export};
use openhp1_package::Package;
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let needle = env::args().nth(2).unwrap().to_ascii_lowercase();
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let s = package.summary();
    for (i, n) in model.nodes.iter().enumerate() {
        let surf = &model.surfaces[n.surface as usize];
        let name = s.object_name(surf.texture).unwrap_or("-");
        if !name.to_ascii_lowercase().contains(&needle) {
            continue;
        }
        let start = n.vertex_pool as usize;
        let pts: Vec<_> = (0..n.vertex_count as usize)
            .map(|k| model.points[model.vertices[start + k].point as usize].round())
            .collect();
        println!(
            "node {i} surf {} {name} flags={:#x} lm={} zones={:?} normal={:?} pts={:?}",
            n.surface,
            surf.poly_flags.bits(),
            surf.light_map,
            n.zones,
            model.vectors[surf.normal as usize],
            pts
        );
    }
    Ok(())
}
