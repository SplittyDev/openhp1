// Scratch probe (not committed): mover/brush-actor models whose polygons are all translucent.
use openhp1_map::{BrushPolys, Model};
use openhp1_package::{ObjectReference, Package, PropertyKind};
use std::{collections::BTreeMap, env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    for path in env::args_os().skip(1) {
        let path = PathBuf::from(path);
        let package = Package::open(&path)?;
        let s = package.summary();
        for e in 0..s.exports.len() {
            let class = s.class_name(&s.exports[e]).unwrap_or("");
            if class.eq_ignore_ascii_case("Brush")
                || class.eq_ignore_ascii_case("Polys")
                || class.eq_ignore_ascii_case("Model")
            {
                continue;
            }
            let mut r = package.export_reader(e)?;
            if r.read_object_stack(s.exports[e].object_flags).is_err() {
                continue;
            }
            let mut brush = None;
            loop {
                let t = match r.next_property() {
                    Ok(Some(t)) => t,
                    _ => break,
                };
                if s.name(t.name) == "Brush" && t.kind == PropertyKind::Object {
                    brush = r.property_reader(&t).read_object_reference().ok();
                }
            }
            let Some(ObjectReference::Export(m)) = brush else {
                continue;
            };
            let model = match Model::decode(&package, m) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("model err {err}");
                    continue;
                }
            };
            let ObjectReference::Export(p) = model.polys else {
                continue;
            };
            let polys = match BrushPolys::decode(&package, p) {
                Ok(v) => v,
                Err(err) => {
                    eprintln!("polys err {err}");
                    continue;
                }
            };
            if polys.polygons.is_empty()
                || !polys.polygons.iter().any(|q| q.poly_flags.bits() & 4 != 0)
            {
                continue;
            }
            let mut tex: BTreeMap<String, (usize, u32)> = BTreeMap::new();
            for q in &polys.polygons {
                let en = tex
                    .entry(s.object_name(q.texture).unwrap_or("-").to_owned())
                    .or_default();
                en.0 += 1;
                en.1 |= q.poly_flags.bits();
            }
            println!(
                "{} {} {}: {:?}",
                path.file_name().unwrap().to_string_lossy(),
                s.object_name(ObjectReference::Export(e)).unwrap_or("?"),
                class,
                tex
            );
        }
    }
    Ok(())
}
