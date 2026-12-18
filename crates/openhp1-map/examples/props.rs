// Scratch probe (not committed): tagged properties of named map exports.
use openhp1_package::{ObjectReference, Package, PropertyKind};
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
        println!("== {name}");
        let mut r = package.export_reader(e)?;
        r.read_object_stack(s.exports[e].object_flags)?;
        while let Some(t) = r.next_property()? {
            let mut v = r.property_reader(&t);
            let text = match t.kind {
                PropertyKind::Float => format!("{}", v.read_f32()?),
                PropertyKind::Int => format!("{}", v.read_i32()?),
                PropertyKind::Byte => format!("{}", v.read_u8()?),
                PropertyKind::Bool => format!("{:?}", t.bool_value),
                PropertyKind::Name => s.name(v.read_name_index("n")?).to_owned(),
                PropertyKind::Object => format!("{:?}", s.object_name(v.read_object_reference()?)),
                _ => format!("{:?} {:?}", t.kind, t.value),
            };
            println!("  {}[{:?}] = {text}", s.name(t.name), t.array_index);
        }
    }
    Ok(())
}
