use std::{env, error::Error, path::PathBuf};

use openhp1_package::{Package, PropertyKind};
use openhp1_script::class_defaults_reader;

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args().skip(1);
    let path = PathBuf::from(
        arguments
            .next()
            .ok_or("usage: defaults <package> <class>")?,
    );
    let class = arguments
        .next()
        .ok_or("usage: defaults <package> <class>")?;
    let package = Package::open(&path)?;
    let summary = package.summary();
    let index = summary
        .exports
        .iter()
        .position(|e| {
            summary.name(e.object_name).eq_ignore_ascii_case(&class)
                && e.class == openhp1_package::ObjectReference::None
        })
        .ok_or("class not found")?;
    let (_, mut reader) = class_defaults_reader(&package, index)?;
    while let Some(tag) = reader.next_property()? {
        let mut value = reader.property_reader(&tag);
        let text = match tag.kind {
            PropertyKind::Float => format!("{}", value.read_f32()?),
            PropertyKind::Int => format!("{}", value.read_i32()?),
            PropertyKind::Byte => format!("{}", value.read_u8()?),
            PropertyKind::Bool => format!("{:?}", tag.bool_value),
            PropertyKind::Name => summary.name(value.read_name_index("n")?).to_owned(),
            PropertyKind::Object => format!("{:?}", value.read_object_reference()?),
            _ => format!("{:?} {:?}", tag.kind, tag.value),
        };
        println!("{}[{:?}] = {text}", summary.name(tag.name), tag.array_index);
    }
    Ok(())
}
