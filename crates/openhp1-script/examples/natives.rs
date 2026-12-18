// Scratch: print native index and flags for functions whose outer matches.
use std::{env, error::Error};

use openhp1_package::{ObjectReference, Package};
use openhp1_script::{ScriptExport, ScriptMetadata};

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args().skip(1);
    let package = Package::open(arguments.next().ok_or("usage: natives <package> <outer>")?)?;
    let outer = arguments.next().ok_or("missing outer")?;
    let summary = package.summary();
    for (index, export) in summary.exports.iter().enumerate() {
        let ObjectReference::Export(parent) = export.outer else {
            continue;
        };
        if !summary
            .name(summary.exports[parent].object_name)
            .eq_ignore_ascii_case(&outer)
        {
            continue;
        }
        let Ok(script) = ScriptExport::decode(&package, index) else {
            continue;
        };
        if let ScriptMetadata::Function(metadata) = &script.metadata {
            println!(
                "{index} {} native={} flags={:#x} params={:?}",
                summary.name(export.object_name),
                metadata.native_index,
                metadata.flags,
                metadata.parameter_count
            );
        }
    }
    Ok(())
}
