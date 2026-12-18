// Scratch probe (not committed): print a class's superclass chain inside one package.
use openhp1_package::{ObjectReference, Package};
use openhp1_script::ScriptExport;
use std::{env, error::Error, path::PathBuf};
fn main() -> Result<(), Box<dyn Error>> {
    let mut a = env::args().skip(1);
    let package = Package::open(PathBuf::from(a.next().unwrap()))?;
    let s = package.summary();
    for class in a {
        let mut idx = (0..s.exports.len()).find(|&i| {
            s.exports[i].class == ObjectReference::None
                && s.name(s.exports[i].object_name)
                    .eq_ignore_ascii_case(&class)
        });
        let mut chain = vec![];
        while let Some(i) = idx {
            chain.push(s.name(s.exports[i].object_name).to_owned());
            let f = ScriptExport::decode(&package, i)?;
            idx = match f.base_field {
                ObjectReference::Export(e) => Some(e),
                other => {
                    chain.push(format!(
                        "{}(import)",
                        s.object_name(other).unwrap_or("None")
                    ));
                    None
                }
            };
        }
        println!("{}", chain.join(" -> "));
    }
    Ok(())
}
