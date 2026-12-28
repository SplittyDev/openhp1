//! Unpacks a game disc: `unpack_disc <disc> <new folder> [loose system files]`.

use std::path::PathBuf;

use openhp1_installer::GameDisc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let (Some(disc), Some(destination)) = (arguments.next(), arguments.next()) else {
        return Err("usage: unpack_disc <disc> <new folder> [loose system files]".into());
    };
    let destination = PathBuf::from(destination);
    if destination.exists() {
        return Err(format!("`{}` already exists", destination.display()).into());
    }
    let loose = arguments.collect::<Vec<_>>();
    let loose = loose.iter().map(String::as_str).collect::<Vec<_>>();
    let disc = GameDisc::find(disc.as_ref(), &loose)?.ok_or("no installer found")?;
    let mut total = 0;
    let game = disc.unpack(&destination, |progress| {
        total = progress.total;
        Ok(())
    })?;
    println!("{total} bytes in {}", game.commit()?.display());
    Ok(())
}
