// Scratch: print the first bones of a skeletal mesh.
use openhp1_package::Package;
use std::env;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut a = env::args().skip(1);
    let package = Package::open(a.next().unwrap())?;
    let mesh_index: usize = a.next().unwrap().parse()?;
    let mesh = openhp1_mesh::Mesh::decode(&package, mesh_index)?;
    for (i, b) in mesh.bone_names().take(4).enumerate() {
        println!("mesh bone {i} {b}");
    }
    Ok(())
}
