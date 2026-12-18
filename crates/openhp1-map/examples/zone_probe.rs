// Scratch probe (not committed).
use openhp1_map::{Model, world_model_export};
use openhp1_package::{ObjectReference, Package};
use std::{collections::BTreeMap, env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let p: Vec<f32> = env::args()
        .skip(2)
        .take(3)
        .map(|v| v.parse().unwrap())
        .collect();
    let package = Package::open(&path)?;
    let model = Model::decode(&package, world_model_export(&package)?)?;
    let s = package.summary();
    for (i, z) in model.zones.iter().enumerate() {
        let name = match z.actor {
            ObjectReference::Export(e) => format!(
                "{} ({})",
                s.object_name(z.actor).unwrap_or("?"),
                s.class_name(&s.exports[e]).unwrap_or("?")
            ),
            _ => "none".into(),
        };
        println!("zone {i}: {name}");
    }
    let mut node = 0usize;
    let mut zone = -1;
    loop {
        let n = &model.nodes[node];
        let d = n.plane[0] * p[0] + n.plane[1] * p[1] + n.plane[2] * p[2] - n.plane[3];
        let front = d >= 0.0;
        let next = if front { n.front } else { n.back };
        if next < 0 {
            zone = n.zones[front as usize];
            break;
        }
        node = next as usize;
    }
    println!("point zone {zone}");
    for name in env::args().skip(5) {
        let Some(e) = s.exports.iter().position(|x| {
            s.object_name(ObjectReference::Export(
                s.exports.iter().position(|y| std::ptr::eq(y, x)).unwrap(),
            )) == Some(name.as_str())
        }) else {
            continue;
        };
        let mut r = package.export_reader(e)?;
        r.read_object_stack(s.exports[e].object_flags)?;
        println!("== {name}");
        while let Some(t) = r.next_property()? {
            let mut v = r.property_reader(&t);
            let n = s.name(t.name);
            let bytes = t.value.len();
            let val = match (t.kind, bytes) {
                (_, 4) => {
                    let raw = v.read_i32()?;
                    format!("{raw} / {}", f32::from_bits(raw as u32))
                }
                (_, 1) => format!("{}", v.read_u8()?),
                _ => format!("{bytes} bytes"),
            };
            println!(
                "  {n}{:?} {:?} = {val} bool={:?}",
                t.array_index, t.kind, t.bool_value
            );
        }
    }
    let mut tex: BTreeMap<(String, u32), usize> = BTreeMap::new();
    for n in &model.nodes {
        if n.zones.contains(&zone) {
            let surf = &model.surfaces[n.surface as usize];
            *tex.entry((
                s.object_name(surf.texture).unwrap_or("-").to_owned(),
                surf.poly_flags.bits(),
            ))
            .or_default() += 1;
        }
    }
    for n in &model.nodes {
        let surf = &model.surfaces[n.surface as usize];
        if surf.poly_flags.bits() & 0x80 != 0 {
            let pt = model.points[model.vectors.len().min(0) + surf.base_point as usize];
            println!(
                "backdrop {} zones={:?} base={:?}",
                s.object_name(surf.texture).unwrap_or("-"),
                n.zones,
                pt
            );
        }
    }
    for surf in &model.surfaces {
        let t = s.object_name(surf.texture).unwrap_or("-");
        if !t.contains("Lightning") || surf.light_map < 0 {
            continue;
        }
        let lm = &model.light_maps[surf.light_map as usize];
        let mut names = vec![];
        let mut i = lm.light_actors as usize;
        while lm.light_actors >= 0 && model.lights[i] != ObjectReference::None {
            names.push(s.object_name(model.lights[i]).unwrap_or("?").to_owned());
            i += 1;
        }
        println!("LM {t} lightmap {} lights {:?}", surf.light_map, names);
    }
    for ((t, f), c) in tex {
        println!("  {t} flags={f:#x} nodes={c}");
    }
    Ok(())
}
