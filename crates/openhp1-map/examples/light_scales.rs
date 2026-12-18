// Scratch probe (not committed): lights in light map lists whose DrawScale is not 1.
use openhp1_map::{Model, world_model_export};
use openhp1_package::{ObjectReference, Package, PropertyKind};
use std::{collections::BTreeSet, env, error::Error};
fn main() -> Result<(), Box<dyn Error>> {
    let dir = env::args().nth(1).unwrap();
    let mut maps: Vec<_> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("unr")))
        .collect();
    maps.sort();
    for map in maps {
        let Ok(package) = Package::open(&map) else {
            continue;
        };
        let Ok(export) = world_model_export(&package) else {
            continue;
        };
        let Ok(model) = Model::decode(&package, export) else {
            continue;
        };
        let lights: BTreeSet<usize> = model
            .lights
            .iter()
            .filter_map(|r| match r {
                ObjectReference::Export(i) => Some(*i),
                _ => None,
            })
            .collect();
        let s = package.summary();
        let mut scaled = 0;
        let mut scales = BTreeSet::new();
        for &i in &lights {
            let mut r = package.export_reader(i)?;
            r.read_object_stack(s.exports[i].object_flags)?;
            while let Some(t) = r.next_property()? {
                if s.name(t.name) == "DrawScale" && t.kind == PropertyKind::Float {
                    let v = r.property_reader(&t).read_f32()?;
                    if v != 1.0 {
                        if env::var_os("SHOW").is_some() {
                            let a = openhp1_map::Actor::decode(&package, i)?;
                            println!(
                                "  {} scale={v} loc={:?}",
                                s.exports[i].object_name, a.properties.location
                            );
                        }
                        scaled += 1;
                        scales.insert((v * 100.0) as i32);
                    }
                }
            }
        }
        println!(
            "{} lights={} scaled={scaled} scales%={:?}",
            map.file_name().unwrap().to_string_lossy(),
            lights.len(),
            scales
        );
    }
    Ok(())
}
