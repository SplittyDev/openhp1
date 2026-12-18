// Scratch: print an enum export's values.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: enum_names <package> <export>")?;
    let export: usize = args.next().ok_or("export")?.parse()?;
    let package = openhp1_package::Package::open(&path)?;
    for (index, name) in openhp1_script::enum_names(&package, export)?
        .iter()
        .enumerate()
    {
        println!("{index:#04x} {name}");
    }
    Ok(())
}
