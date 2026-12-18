// Scratch: compute native property offsets of a class from its field chain.
use std::{env, error::Error, path::PathBuf};

use openhp1_package::{ObjectReference, Package};
use openhp1_script::{PropertyMetadata, ScriptExport};

fn chain_next(package: &Package, index: usize) -> Result<ObjectReference, Box<dyn Error>> {
    let summary = package.summary();
    let export = &summary.exports[index];
    let mut reader = package.export_reader(index)?;
    reader.read_object_stack(export.object_flags)?;
    while reader.next_property()?.is_some() {}
    let _base = reader.read_object_reference()?;
    Ok(reader.read_object_reference()?)
}

fn struct_size(package: &Package, name: &str) -> usize {
    match name.to_ascii_lowercase().as_str() {
        "vector" | "rotator" => 12,
        "color" => 4,
        "plane" => 16,
        "coords" => 48,
        "scale" => 20,
        "boundingbox" => 28,
        "pointregion" => 12,
        "guid" => 16,
        _ => {
            let _ = package;
            0
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args().skip(1);
    let path = PathBuf::from(arguments.next().ok_or("usage: layout <package> <class>")?);
    let class = arguments.next().ok_or("usage")?;
    let package = Package::open(&path)?;
    let summary = package.summary();
    let index = summary
        .exports
        .iter()
        .position(|e| {
            summary.name(e.object_name).eq_ignore_ascii_case(&class)
                && e.class == ObjectReference::None
        })
        .ok_or("class not found")?;
    let decoded = ScriptExport::decode(&package, index)?;
    let mut next = decoded.children;
    let mut offset = 0usize;
    let mut bool_bit: Option<u32> = None;
    while let ObjectReference::Export(i) = next {
        let export = &summary.exports[i];
        let class_name = summary.class_name(export).unwrap_or("?").to_owned();
        let name = summary.name(export.object_name).to_owned();
        if class_name.ends_with("Property") {
            let meta = PropertyMetadata::decode(&package, i)?;
            let dim = meta.array_dimension.max(1) as usize;
            if class_name == "BoolProperty" {
                match bool_bit {
                    Some(bit) if bit < 31 => {
                        bool_bit = Some(bit + 1);
                        println!("{:#06x} bit{} {name}", offset - 4, bit + 1);
                    }
                    _ => {
                        offset = (offset + 3) & !3;
                        println!("{offset:#06x} bit0 {name}");
                        offset += 4;
                        bool_bit = Some(0);
                    }
                }
            } else {
                bool_bit = None;
                let size = match class_name.as_str() {
                    "ByteProperty" => 1,
                    "StrProperty" | "ArrayProperty" => 12,
                    "StructProperty" => {
                        let s = meta
                            .struct_type
                            .map(|r| summary_name(&package, r))
                            .unwrap_or_default();
                        struct_size(&package, &s).max(1)
                    }
                    "MapProperty" | "FixedArrayProperty" => 12,
                    _ => 4,
                };
                if size >= 4 {
                    offset = (offset + 3) & !3;
                }
                println!("{offset:#06x} {name} {class_name} size={size} dim={dim}");
                offset += size * dim;
            }
        }
        next = chain_next(&package, i)?;
    }
    println!("end {offset:#x}");
    Ok(())
}

fn summary_name(package: &Package, reference: ObjectReference) -> String {
    let summary = package.summary();
    match reference {
        ObjectReference::Export(i) => summary.name(summary.exports[i].object_name).to_owned(),
        ObjectReference::Import(i) => summary.name(summary.imports[i].object_name).to_owned(),
        ObjectReference::None => String::new(),
    }
}
