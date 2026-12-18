// Scratch probe (not committed): BSP nodes whose polygon a ray crosses, sorted by distance.
use openhp1_map::{Model, world_model_export};
use openhp1_package::Package;
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let v: Vec<f32> = env::args().skip(2).map(|v| v.parse().unwrap()).collect();
    let (o, t) = (
        glam::Vec3::new(v[0], v[1], v[2]),
        glam::Vec3::new(v[3], v[4], v[5]),
    );
    let d = (t - o).normalize();
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let s = package.summary();
    let mut hits = Vec::new();
    for (i, n) in model.nodes.iter().enumerate() {
        let start = n.vertex_pool as usize;
        let pts: Vec<_> = (0..n.vertex_count as usize)
            .map(|k| model.points[model.vertices[start + k].point as usize])
            .collect();
        if pts.len() < 3 {
            continue;
        }
        let normal = model.vectors[model.surfaces[n.surface as usize].normal as usize];
        let denom = normal.dot(d);
        if denom.abs() < 1e-6 {
            continue;
        }
        let dist = normal.dot(pts[0] - o) / denom;
        if dist <= 0.0 {
            continue;
        }
        let p = o + d * dist;
        let mut inside = true;
        let mut sign = 0.0f32;
        for k in 0..pts.len() {
            let a = pts[k];
            let b = pts[(k + 1) % pts.len()];
            let c = (b - a).cross(p - a).dot(normal);
            if c.abs() < 1e-3 {
                continue;
            }
            if sign == 0.0 {
                sign = c.signum();
            } else if c.signum() != sign {
                inside = false;
                break;
            }
        }
        if inside {
            let surf = &model.surfaces[n.surface as usize];
            hits.push((
                dist,
                i,
                s.object_name(surf.texture).unwrap_or("-").to_owned(),
                surf.poly_flags.bits(),
                n.zones,
                denom,
            ));
        }
    }
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    for h in hits.iter().take(12) {
        println!(
            "{:8.2} node {} {} flags={:#x} zones={:?} facing={}",
            h.0,
            h.1,
            h.2,
            h.3,
            h.4,
            if h.5 < 0.0 { "front" } else { "back" }
        );
    }
    Ok(())
}
