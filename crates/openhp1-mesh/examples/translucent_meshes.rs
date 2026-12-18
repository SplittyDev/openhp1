// Scratch probe (not committed): meshes whose triangles are all PF_Translucent.
use openhp1_mesh::Mesh;
use openhp1_package::Package;
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    for path in env::args_os().skip(1) {
        let path = PathBuf::from(path);
        let Ok(package) = Package::open(&path) else {
            continue;
        };
        let s = package.summary();
        for i in 0..s.exports.len() {
            if !matches!(
                s.class_name(&s.exports[i]),
                Some("Mesh" | "LodMesh" | "SkeletalMesh")
            ) {
                continue;
            }
            let Ok(m) = Mesh::decode(&package, i) else {
                continue;
            };
            if m.triangles.is_empty() {
                continue;
            }
            let all = m.triangles.iter().all(|t| t.poly_flags & 4 != 0);
            if all {
                let unlit = m.triangles.iter().all(|t| t.poly_flags & 0x40_0000 != 0);
                println!(
                    "{} {} tris={} frames={} unlit={unlit} flags={:#x}",
                    path.file_name().unwrap().to_string_lossy(),
                    s.name(s.exports[i].object_name),
                    m.triangles.len(),
                    m.animation_frames,
                    m.triangles.iter().fold(0, |a, t| a | t.poly_flags)
                );
            }
        }
    }
    Ok(())
}
