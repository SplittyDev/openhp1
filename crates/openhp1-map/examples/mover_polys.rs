// Scratch probe (not committed): poly flags of a mover brush and its surfs.
use openhp1_map::{BrushPolys, Model};
use openhp1_package::{ObjectReference, Package};
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let package = Package::open(&path)?;
    let s = package.summary();
    for name in env::args().skip(2) {
        let Some(e) = (0..s.exports.len())
            .find(|&i| s.object_name(ObjectReference::Export(i)) == Some(name.as_str()))
        else {
            continue;
        };
        let mut r = package.export_reader(e)?;
        r.read_object_stack(s.exports[e].object_flags)?;
        let mut brush = None;
        while let Some(t) = r.next_property()? {
            if s.name(t.name).eq_ignore_ascii_case("Brush") {
                let mut v = r.property_reader(&t);
                brush = Some(v.read_object_reference()?);
            }
        }
        let Some(ObjectReference::Export(b)) = brush else {
            println!("{name}: no brush");
            continue;
        };
        let model = Model::decode(&package, b)?;
        let a = openhp1_map::Actor::decode(&package, e)?.properties;
        println!(
            "  loc={:?} rot={:?} prepivot={:?} scale={:?}",
            a.location, a.rotation, a.pre_pivot, a.main_scale
        );
        println!(
            "== {name} brush={} surfs={} nodes={} lightmaps={}",
            s.object_name(ObjectReference::Export(b)).unwrap_or("?"),
            model.surfaces.len(),
            model.nodes.len(),
            model.light_maps.len()
        );
        for lm in &model.light_maps {
            println!("  lightmap {:?}", lm);
        }
        println!(
            "  lightbits={} nodes: {:?}",
            model.light_bits.len(),
            model
                .nodes
                .iter()
                .map(|n| (n.surface, n.vertex_count))
                .collect::<Vec<_>>()
        );
        for surf in &model.surfaces {
            println!(
                "  surf {} flags={:#x} lightmap={} base={:?} n={:?} u={:?} v={:?} pan={},{} poly={}",
                s.object_name(surf.texture).unwrap_or("-"),
                surf.poly_flags.bits(),
                surf.light_map,
                model.points.get(surf.base_point as usize),
                model.vectors.get(surf.normal as usize),
                model.vectors.get(surf.texture_u as usize),
                model.vectors.get(surf.texture_v as usize),
                surf.pan_u,
                surf.pan_v,
                surf.brush_poly
            );
        }
        if let ObjectReference::Export(p) = model.polys {
            for poly in BrushPolys::decode(&package, p)?.polygons {
                println!(
                    "  poly {} flags={:#x} link={} bp={} base={:?} u={:?} v={:?} pan={},{} {:?}",
                    s.object_name(poly.texture).unwrap_or("-"),
                    poly.poly_flags.bits(),
                    poly.link,
                    poly.brush_poly,
                    poly.base,
                    poly.texture_u,
                    poly.texture_v,
                    poly.pan_u,
                    poly.pan_v,
                    poly.vertices
                );
            }
        }
    }
    Ok(())
}
