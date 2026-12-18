// Scratch probe (not committed): BSP surfaces with all vertices inside a box.
use openhp1_map::{Model, world_model_export};
use openhp1_package::{ObjectReference, Package};
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let v: Vec<f32> = env::args().skip(2).map(|v| v.parse().unwrap()).collect();
    let (lo, hi) = (
        glam::Vec3::new(v[0], v[1], v[2]),
        glam::Vec3::new(v[3], v[4], v[5]),
    );
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let s = package.summary();
    for (i, n) in model.nodes.iter().enumerate() {
        let start = n.vertex_pool as usize;
        let pts: Vec<_> = (0..n.vertex_count as usize)
            .map(|k| model.points[model.vertices[start + k].point as usize])
            .collect();
        if pts.is_empty() || !pts.iter().all(|p| p.cmpge(lo).all() && p.cmple(hi).all()) {
            continue;
        }
        let surf = &model.surfaces[n.surface as usize];
        println!(
            "node {i} {} flags={:#x} lm={} zones={:?} normal={:?} brush={} base={:?} u={:?} v={:?} pan={},{} pts={:?}",
            s.object_name(surf.texture).unwrap_or("-"),
            surf.poly_flags.bits(),
            surf.light_map,
            n.zones,
            model.vectors[surf.normal as usize],
            s.object_name(surf.brush_actor).unwrap_or("-"),
            model.points[surf.base_point as usize],
            model.vectors[surf.texture_u as usize],
            model.vectors[surf.texture_v as usize],
            surf.pan_u,
            surf.pan_v,
            pts.iter().map(|p| p.round()).collect::<Vec<_>>()
        );
    }
    let _ = ObjectReference::None;
    Ok(())
}
