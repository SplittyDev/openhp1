// Scratch probe (not committed): floor polygons near a point, by height.
use openhp1_map::{Model, world_model_export};
use openhp1_package::Package;
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let a: Vec<f32> = env::args().skip(2).map(|v| v.parse().unwrap()).collect();
    let (cx, cy, radius) = (a[0], a[1], a[2]);
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let mut rows = Vec::new();
    for (i, node) in model.nodes.iter().enumerate() {
        if node.plane[2] < 0.7 || node.vertex_count == 0 {
            continue;
        }
        let start = node.vertex_pool as usize;
        let pts: Vec<_> = (start..start + node.vertex_count as usize)
            .map(|v| model.points[model.vertices[v].point as usize])
            .collect();
        let c = pts
            .iter()
            .fold(glam::Vec3::ZERO, |s, p| s + glam::Vec3::new(p.x, p.y, p.z))
            / pts.len() as f32;
        if ((c.x - cx).powi(2) + (c.y - cy).powi(2)).sqrt() > radius {
            continue;
        }
        let (mut lo, mut hi) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
        for p in &pts {
            lo = lo.min(glam::Vec2::new(p.x, p.y));
            hi = hi.max(glam::Vec2::new(p.x, p.y));
        }
        rows.push((c.z, i, lo, hi, node.plane));
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (z, i, lo, hi, plane) in rows {
        println!(
            "z={z:8.2} node={i:5} x=[{:.0},{:.0}] y=[{:.0},{:.0}] n=({:.2},{:.2},{:.2})",
            lo.x, hi.x, lo.y, hi.y, plane[0], plane[1], plane[2]
        );
    }
    Ok(())
}
