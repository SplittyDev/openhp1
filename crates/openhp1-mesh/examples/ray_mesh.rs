// Scratch probe (not committed): geometry, poly flags and textures of named meshes.
use openhp1_mesh::Mesh;
use openhp1_package::{ObjectReference, Package};
use std::{collections::BTreeMap, env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let mut a = env::args().skip(1);
    let package = Package::open(PathBuf::from(a.next().unwrap()))?;
    let s = package.summary();
    for name in a {
        let i = (0..s.exports.len())
            .find(|&i| s.name(s.exports[i].object_name).eq_ignore_ascii_case(&name))
            .ok_or("missing")?;
        if s.class_name(&s.exports[i]) == Some("Animation") {
            let a = openhp1_mesh::SkeletalAnimation::decode(&package, i)?;
            println!(
                "== {name}: {:?}",
                a.sequences
                    .iter()
                    .map(|q| (&q.name, q.frame_count, q.rate))
                    .collect::<Vec<_>>()
            );
            continue;
        }
        let m = Mesh::decode(&package, i)?;
        println!(
            "== {name}: {} tris, bounds {:?}, scale {:?} origin {:?} rotorigin {:?} frames {} anims {:?}",
            m.triangles.len(),
            m.bounds,
            m.scale,
            m.origin,
            m.rotation_origin,
            m.animation_frames,
            m.animation_sequences
                .iter()
                .map(|a| (&a.name, a.frame_count, a.rate))
                .collect::<Vec<_>>()
        );
        println!(
            "   textures: {:?}",
            m.textures
                .iter()
                .map(|t| s.object_name(*t).unwrap_or("None"))
                .collect::<Vec<_>>()
        );
        let mut by: BTreeMap<(u32, i32), usize> = BTreeMap::new();
        for t in &m.triangles {
            *by.entry((t.poly_flags, t.texture_index)).or_default() += 1;
        }
        for ((f, ti), n) in by {
            println!("   flags {f:#x} tex {ti}: {n} tris");
        }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for t in &m.triangles {
            for v in &t.vertices {
                for k in 0..3 {
                    lo[k] = lo[k].min(v.position[k]);
                    hi[k] = hi[k].max(v.position[k]);
                }
            }
        }
        println!("   ref-pose tri extent {lo:?} .. {hi:?}");
        if env::var("VERTS").is_ok() {
            for t in &m.triangles {
                println!(
                    "   tri tex{} {:?}",
                    t.texture_index,
                    t.vertices
                        .iter()
                        .map(|v| (
                            [
                                v.position.x.round(),
                                v.position.y.round(),
                                v.position.z.round()
                            ],
                            [
                                (v.texture_coordinates.x * 100.0).round() / 100.0,
                                (v.texture_coordinates.y * 100.0).round() / 100.0
                            ]
                        ))
                        .collect::<Vec<_>>()
                );
            }
        }
        let _ = ObjectReference::None;
    }
    Ok(())
}
