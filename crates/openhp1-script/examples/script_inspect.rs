use std::{env, error::Error, path::PathBuf};

use openhp1_package::Package;
use openhp1_script::{ScriptExport, token_name};

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = env::args_os().skip(1);
    let path = arguments
        .next()
        .map(PathBuf::from)
        .ok_or("usage: script_inspect <package> <export-index>")?;
    let export_index = arguments
        .next()
        .ok_or("usage: script_inspect <package> <export-index>")?
        .to_string_lossy()
        .parse::<usize>()?;
    let package = Package::open(&path)?;
    let script = ScriptExport::decode(&package, export_index)?;
    let name = package
        .summary()
        .name(package.summary().exports[export_index].object_name);
    println!(
        "{}:{name} ({}, {} raw bytes, {} execution bytes)",
        path.display(),
        script.class_name,
        script.bytecode.raw_len,
        script.bytecode.bytes.len()
    );
    let bytes = &script.bytecode.bytes;
    let summary = package.summary();
    let object_name = |reference: i32| -> String {
        if reference > 0 {
            summary.exports.get(reference as usize - 1).map_or_else(
                || format!("export {reference}"),
                |export| summary.name(export.object_name).to_owned(),
            )
        } else if reference < 0 {
            summary.imports.get((-reference) as usize - 1).map_or_else(
                || format!("import {reference}"),
                |import| summary.name(import.object_name).to_owned(),
            )
        } else {
            "None".to_owned()
        }
    };
    for token in &script.bytecode.tokens {
        let name = token_name(token.opcode, script.bytecode.version);
        let operand = bytes.get(token.offset + 1..);
        let i32_at = |start: usize| {
            operand
                .and_then(|operand| operand.get(start..start + 4))
                .map(|value| i32::from_le_bytes(value.try_into().unwrap()))
        };
        let detail = match name {
            "LocalVariable" | "InstanceVariable" | "DefaultVariable" | "StructMember"
            | "ObjectConst" => i32_at(0).map(|reference| format!(" {}", object_name(reference))),
            "Jump" | "JumpIfNot" => operand
                .and_then(|operand| operand.get(..2))
                .map(|value| format!(" -> {:#06x}", u16::from_le_bytes([value[0], value[1]]))),
            "NameConst" => i32_at(0)
                .and_then(|index| usize::try_from(index).ok())
                .map(|index| format!(" '{}'", package.summary().name(index))),
            "FloatConst" => i32_at(0).map(|value| format!(" {}", f32::from_bits(value as u32))),
            "IntConst" => i32_at(0).map(|value| format!(" {value}")),
            "StringConst" => operand.map(|operand| {
                let text = operand.split(|byte| *byte == 0).next().unwrap_or_default();
                format!(" {:?}", String::from_utf8_lossy(text))
            }),
            "IntConstByte" | "ByteConst" => operand
                .and_then(|operand| operand.first())
                .map(|value| format!(" {value}")),
            _ => None,
        }
        .unwrap_or_default();
        println!(
            "  {:#06x} {:indent$}{name}{detail}{call}",
            token.offset,
            "",
            indent = usize::from(token.depth) * 2,
            call = token
                .call
                .as_ref()
                .map(|call| match call {
                    openhp1_script::CallTarget::Virtual(name)
                    | openhp1_script::CallTarget::Global(name) => {
                        format!(" {call:?} '{}'", package.summary().name(*name))
                    }
                    _ => format!(" {call:?}"),
                })
                .unwrap_or_default()
        );
    }
    Ok(())
}
