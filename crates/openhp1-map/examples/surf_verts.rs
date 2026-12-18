// Scratch probe (not committed): vertices and normal of the given world surfaces.
use openhp1_map::{Model, world_model_export};
use openhp1_package::Package;
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let wanted: Vec<usize> = env::args().skip(2).map(|v| v.parse().unwrap()).collect();
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let s = package.summary();
    for (i, n) in model.nodes.iter().enumerate() {
        if !wanted.contains(&(n.surface as usize)) {
            continue;
        }
        let surf = &model.surfaces[n.surface as usize];
        let start = n.vertex_pool as usize;
        let pts: Vec<_> = (0..n.vertex_count as usize)
            .map(|k| model.points[model.vertices[start + k].point as usize].round())
            .collect();
        println!(
            "surf {} node {i} {} normal={:?} pts={:?}",
            n.surface,
            s.object_name(surf.texture).unwrap_or("-"),
            model.vectors[surf.normal as usize],
            pts
        );
    }
    Ok(())
}
