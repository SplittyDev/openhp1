// Scratch probe (not committed): actor Tag/Event names, optionally filtered.
use openhp1_package::{ObjectReference, Package};
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(env::args_os().nth(1).unwrap());
    let filter = env::args().nth(2).unwrap_or_default().to_ascii_lowercase();
    let package = Package::open(&path)?;
    let s = package.summary();
    for e in 0..s.exports.len() {
        let Ok(mut r) = package.export_reader(e) else {
            continue;
        };
        if r.read_object_stack(s.exports[e].object_flags).is_err() {
            continue;
        }
        let (mut tag, mut event) = (String::new(), String::new());
        while let Ok(Some(t)) = r.next_property() {
            let n = s.name(t.name).to_ascii_lowercase();
            if n == "location" {
                let mut v = r.property_reader(&t);
                if let (Ok(x), Ok(y), Ok(z)) = (v.read_f32(), v.read_f32(), v.read_f32()) {
                    event.push_str(&format!(" loc=({x},{y},{z})"));
                }
                continue;
            }
            if n == "tag" || n == "event" {
                let mut v = r.property_reader(&t);
                let Ok(value) = v.read_name_index("name") else {
                    continue;
                };
                let value = s.name(value).to_owned();
                if n == "tag" {
                    tag = value
                } else {
                    event = value
                }
            }
        }
        let line = format!(
            "{} ({}) tag={tag} event={event}",
            s.object_name(ObjectReference::Export(e)).unwrap_or("?"),
            s.class_name(&s.exports[e]).unwrap_or("?")
        );
        if !tag.is_empty() || !event.is_empty() {
            if filter.is_empty() || line.to_ascii_lowercase().contains(&filter) {
                println!("{line}");
            }
        }
    }
    Ok(())
}
