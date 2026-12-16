//! Decodes every `Font` export in the given packages and prints its shape.
use std::{env, error::Error};

use openhp1_package::Package;
use openhp1_texture::Font;

fn main() -> Result<(), Box<dyn Error>> {
    let mut failures = 0;
    for path in env::args().skip(1) {
        let Ok(package) = Package::open(&path) else {
            continue;
        };
        let summary = package.summary();
        for (index, export) in summary.exports.iter().enumerate() {
            if summary.class_name(export) != Some("Font") {
                continue;
            }
            let name = summary.name(export.object_name);
            match Font::decode(&package, index) {
                Ok(font) => println!(
                    "{path}: {name}: {} pages, {} per page, {} glyphs, {}-byte tail",
                    font.pages.len(),
                    font.characters_per_page,
                    font.pages
                        .iter()
                        .map(|page| page.characters.len())
                        .sum::<usize>(),
                    font.unparsed_tail.len()
                ),
                Err(error) => {
                    failures += 1;
                    println!("{path}: {name}: {error}");
                }
            }
        }
    }
    if failures != 0 {
        return Err(format!("{failures} fonts failed to decode").into());
    }
    Ok(())
}
