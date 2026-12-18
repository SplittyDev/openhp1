// Scratch probe (not committed): tagged properties of exports whose class matches a name.
use openhp1_package::{ObjectReference, Package, PropertyKind};
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let classes: Vec<String> = env::args()
        .skip(2)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let package = Package::open(&path)?;
    let s = package.summary();
    for e in 0..s.exports.len() {
        let class = s
            .class_name(&s.exports[e])
            .unwrap_or("")
            .to_ascii_lowercase();
        if !classes
            .iter()
            .any(|c| *c == class || (c.ends_with('*') && class.contains(c.trim_end_matches('*'))))
        {
            continue;
        }
        let mut line = format!(
            "{} {}:",
            s.object_name(ObjectReference::Export(e)).unwrap_or("?"),
            class
        );
        let mut r = package.export_reader(e)?;
        r.read_object_stack(s.exports[e].object_flags)?;
        while let Some(t) = r.next_property()? {
            let name = s.name(t.name);
            if matches!(
                name,
                "FootRegion"
                    | "HeadRegion"
                    | "ViewRotation"
                    | "Level"
                    | "Region"
                    | "OldLocation"
                    | "ColLocation"
            ) {
                continue;
            }
            let mut v = r.property_reader(&t);
            let text = match t.kind {
                PropertyKind::Float => format!("{}", v.read_f32()?),
                PropertyKind::Int => format!("{}", v.read_i32()?),
                PropertyKind::Byte => format!("{}", v.read_u8()?),
                PropertyKind::Bool => format!("{:?}", t.bool_value),
                PropertyKind::Name => s.name(v.read_name_index("n")?).to_owned(),
                PropertyKind::Object => {
                    let o = v.read_object_reference()?;
                    format!("{}", s.object_name(o).unwrap_or("None"))
                }
                PropertyKind::Struct => {
                    let sn = t.struct_name.map(|i| s.name(i)).unwrap_or("");
                    match sn {
                        "Vector" => format!(
                            "({:.1},{:.1},{:.1})",
                            v.read_f32()?,
                            v.read_f32()?,
                            v.read_f32()?
                        ),
                        "Rotator" => {
                            format!("(p{},y{},r{})", v.read_i32()?, v.read_i32()?, v.read_i32()?)
                        }
                        "Color" => format!(
                            "rgba({},{},{},{})",
                            v.read_u8()?,
                            v.read_u8()?,
                            v.read_u8()?,
                            v.read_u8()?
                        ),
                        _ => format!("struct {sn}"),
                    }
                }
                _ => format!("{:?}", t.kind),
            };
            let idx = t.array_index.map(|i| format!("[{i}]")).unwrap_or_default();
            line += &format!(" {name}{idx}={text}");
        }
        println!("{line}");
    }
    Ok(())
}
