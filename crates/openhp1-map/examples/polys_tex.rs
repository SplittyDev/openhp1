// Scratch probe (not committed): Polys exports whose polygons use a texture name.
use openhp1_map::BrushPolys as Polys;
use openhp1_package::{ObjectReference, Package};
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let package = Package::open(PathBuf::from(env::args_os().nth(1).unwrap()))?;
    let needle = env::args().nth(2).unwrap().to_ascii_lowercase();
    let s = package.summary();
    for i in 0..s.exports.len() {
        if s.class_name(&s.exports[i]) == Some("Model") {
            if let Ok(m) = openhp1_map::Model::decode(&package, i) {
                if let Some(pn) = s.object_name(m.polys) {
                    if env::var("OWNER").map(|o| o == pn).unwrap_or(false) {
                        println!(
                            "owner model {}",
                            s.object_name(ObjectReference::Export(i)).unwrap_or("?")
                        );
                    }
                }
            }
            continue;
        }
        if s.class_name(&s.exports[i]) != Some("Polys") {
            continue;
        }
        let p = Polys::decode(&package, i)?;
        for poly in &p.polygons {
            let name = s.object_name(poly.texture).unwrap_or("-");
            if name.to_ascii_lowercase().contains(&needle) {
                println!(
                    "{} (outer {}): flags={:#x} verts={:?}",
                    s.object_name(ObjectReference::Export(i)).unwrap_or("?"),
                    s.object_name(s.exports[i].outer).unwrap_or("-"),
                    poly.poly_flags.bits(),
                    poly.vertices.iter().map(|v| v.round()).collect::<Vec<_>>()
                );
            }
        }
    }
    Ok(())
}
