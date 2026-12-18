// Scratch: list functions whose bytecode references a property, object or call by name.
use std::{env, error::Error, path::PathBuf};

use openhp1_package::Package;
use openhp1_script::{CallTarget, ScriptExport, token_name};

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args().skip(1);
    let path = PathBuf::from(arguments.next().ok_or("usage: xref <package> <name>...")?);
    let wanted = arguments
        .map(|name| name.to_ascii_lowercase())
        .collect::<Vec<_>>();
    let package = Package::open(&path)?;
    let summary = package.summary();
    let export_path = |mut index: usize| {
        let mut parts = Vec::new();
        loop {
            let export = &summary.exports[index];
            parts.push(summary.name(export.object_name).to_owned());
            match export.outer {
                openhp1_package::ObjectReference::Export(outer) => index = outer,
                _ => break,
            }
        }
        parts.reverse();
        parts.join(".")
    };
    let object_name = |reference: i32| -> String {
        if reference > 0 {
            summary
                .exports
                .get(reference as usize - 1)
                .map_or_else(String::new, |export| {
                    summary.name(export.object_name).to_owned()
                })
        } else if reference < 0 {
            summary
                .imports
                .get((-reference) as usize - 1)
                .map_or_else(String::new, |import| {
                    summary.name(import.object_name).to_owned()
                })
        } else {
            String::new()
        }
    };
    for export_index in 0..summary.exports.len() {
        let Ok(script) = ScriptExport::decode(&package, export_index) else {
            continue;
        };
        let bytes = &script.bytecode.bytes;
        for token in &script.bytecode.tokens {
            let name = token_name(token.opcode, script.bytecode.version);
            let operand = bytes.get(token.offset + 1..);
            let i32_at = || {
                operand
                    .and_then(|operand| operand.get(..4))
                    .map(|value| i32::from_le_bytes(value.try_into().unwrap()))
            };
            let referenced = match (&token.call, name) {
                (Some(CallTarget::Virtual(index) | CallTarget::Global(index)), _) => {
                    Some(summary.name(*index).to_owned())
                }
                (
                    _,
                    "LocalVariable" | "InstanceVariable" | "DefaultVariable" | "StructMember"
                    | "ObjectConst",
                ) => i32_at().map(object_name),
                (_, "NameConst") => i32_at()
                    .and_then(|index| usize::try_from(index).ok())
                    .map(|index| summary.name(index).to_owned()),
                _ => None,
            };
            if let Some(referenced) = referenced
                && wanted.contains(&referenced.to_ascii_lowercase())
            {
                println!(
                    "{} {export_index} {:#06x} {name} {referenced}",
                    export_path(export_index),
                    token.offset
                );
            }
        }
    }
    Ok(())
}
