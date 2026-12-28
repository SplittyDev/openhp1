//! Finding a game disc and unpacking it into a new game folder.

use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
};

use crate::{
    Cabinet, Error, Result,
    cabinet::{HEADER_NAME, find_child},
    layout::{Layout, Source},
};

/// Marks a folder that an import created and may therefore replace.
const MARKER: &str = "OpenHP-import.txt";

/// An original game disc, or a copy of its files.
pub struct GameDisc {
    cabinet: Cabinet,
    layout: Layout,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Progress {
    pub bytes: u64,
    pub total: u64,
}

/// A complete unpacked game that is not in its final place yet. Dropping it
/// deletes it.
#[derive(Debug)]
pub struct UnpackedGame {
    staging: PathBuf,
    destination: PathBuf,
}

impl GameDisc {
    /// Looks for the installer in `root` or its `setup` folder. Returns none
    /// when there is no installer at all.
    ///
    /// `loose_system_files` are files next to the cabinet that this game's
    /// setup script copies into `System`.
    pub fn find(root: &Path, loose_system_files: &[&str]) -> Result<Option<Self>> {
        let cabinet = match Cabinet::open(root)? {
            Some(cabinet) => cabinet,
            None => {
                let Some(setup) = find_child(root, "setup")?.filter(|path| path.is_dir()) else {
                    return Ok(None);
                };
                let Some(cabinet) = Cabinet::open(&setup)? else {
                    return Ok(None);
                };
                cabinet
            }
        };
        let directory = cabinet.directory();
        let mut layout = Layout::new(&cabinet).map_err(|reason| Error::Malformed {
            path: directory.join(HEADER_NAME),
            offset: 0,
            reason,
        })?;
        if !layout.contains(&["System", "Default.ini"]) {
            return Err(Error::NoGame {
                directory: directory.to_path_buf(),
            });
        }
        for name in loose_system_files {
            let path = find_child(directory, name)?.ok_or_else(|| Error::MissingFile {
                directory: directory.to_path_buf(),
                name: (*name).to_owned(),
            })?;
            layout.insert(
                vec!["System".to_owned(), (*name).to_owned()],
                Source::Loose(path),
            );
        }
        Ok(Some(Self { cabinet, layout }))
    }

    /// Unpacks the game next to `destination`, which is only replaced by
    /// [`UnpackedGame::commit`], and only if an earlier import created it. An
    /// error from `progress` stops the import.
    pub fn unpack(
        &self,
        destination: &Path,
        mut progress: impl FnMut(Progress) -> Result<()>,
    ) -> Result<UnpackedGame> {
        check_replaceable(destination)?;
        let files = self.layout.files();
        let mut state = Progress::default();
        for (_, source) in &files {
            state.total += match source {
                Source::Cabinet(index) => self.cabinet.files()[*index].size,
                Source::Loose(path) => fs::metadata(path).map_err(Error::io(path))?.len(),
            };
        }
        progress(state)?;

        let game = UnpackedGame {
            staging: sibling(destination, "partial"),
            destination: destination.to_path_buf(),
        };
        // An import that was killed can leave this folder behind.
        remove_folder(&game.staging)?;
        let mut written = |bytes| {
            state.bytes += bytes;
            progress(state)
        };
        for (path, source) in files {
            let path = game.staging.join(path);
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder).map_err(Error::io(folder))?;
            }
            let mut output = BufWriter::new(File::create(&path).map_err(Error::io(&path))?);
            match source {
                Source::Cabinet(index) => {
                    self.cabinet
                        .extract(*index, &mut output, &path, &mut written)?;
                }
                Source::Loose(source) => copy(source, &mut output, &path, &mut written)?,
            }
            output.flush().map_err(Error::io(&path))?;
        }
        let marker = game.staging.join(MARKER);
        fs::write(
            &marker,
            "OpenHP unpacked this folder from the game disc. Importing the disc again replaces it.\n",
        )
        .map_err(Error::io(&marker))?;
        Ok(game)
    }
}

impl UnpackedGame {
    /// The unpacked game, for checking it before [`Self::commit`].
    pub fn path(&self) -> &Path {
        &self.staging
    }

    /// Moves the game to its destination, replacing an earlier import.
    pub fn commit(self) -> Result<PathBuf> {
        check_replaceable(&self.destination)?;
        let previous = sibling(&self.destination, "previous");
        remove_folder(&previous)?;
        match fs::rename(&self.destination, &previous) {
            Err(source) if source.kind() != io::ErrorKind::NotFound => {
                return Err(Error::io(&self.destination)(source));
            }
            _ => {}
        }
        if let Err(source) = fs::rename(&self.staging, &self.destination) {
            let _ = fs::rename(&previous, &self.destination);
            return Err(Error::io(&self.destination)(source));
        }
        remove_folder(&previous)?;
        Ok(self.destination.clone())
    }
}

impl Drop for UnpackedGame {
    fn drop(&mut self) {
        let _ = remove_folder(&self.staging);
    }
}

fn copy(
    source: &Path,
    output: &mut impl Write,
    output_path: &Path,
    mut written: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let mut input = File::open(source).map_err(Error::io(source))?;
    let mut block = vec![0; 64 * 1024];
    loop {
        let length = input.read(&mut block).map_err(Error::io(source))?;
        if length == 0 {
            return Ok(());
        }
        output
            .write_all(&block[..length])
            .map_err(Error::io(output_path))?;
        written(length as u64)?;
    }
}

/// Rejects a destination that holds anything but an earlier import.
fn check_replaceable(destination: &Path) -> Result<()> {
    let exists = destination.try_exists().map_err(Error::io(destination))?;
    if exists && !destination.join(MARKER).is_file() {
        return Err(Error::Occupied {
            path: destination.to_path_buf(),
        });
    }
    Ok(())
}

/// `<destination>.<suffix>`, in the same folder so that renaming is atomic.
fn sibling(destination: &Path, suffix: &str) -> PathBuf {
    let mut name = destination.file_name().unwrap_or_default().to_owned();
    name.push(".");
    name.push(suffix);
    destination.with_file_name(name)
}

fn remove_folder(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Err(source) if source.kind() != io::ErrorKind::NotFound => Err(Error::io(path)(source)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_cabinet::{TestCabinet, TestDir};

    fn disc() -> TestDir {
        let mut cabinet = TestCabinet::default();
        cabinet.group("Base", r"<TARGETDIR>\System", "");
        cabinet.file("", "Default.ini", b"[Core.System]");
        cabinet.compressed("Sub", "Engine.u", &[&[7; 65536], b"tail"]);
        cabinet.file("", "Dummy.txt", b"");
        let directory = TestDir::new();
        let setup = directory.path().join("SETUP");
        fs::create_dir(&setup).unwrap();
        cabinet.write(&setup);
        fs::write(setup.join("Game.U"), b"loose").unwrap();
        directory
    }

    #[test]
    fn unpacks_a_disc_and_replaces_an_earlier_import() {
        let disc_folder = disc();
        let output = TestDir::new();
        let destination = output.path().join("Game");
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("stale"), b"old").unwrap();
        fs::write(destination.join(MARKER), b"").unwrap();

        let disc = GameDisc::find(disc_folder.path(), &["game.u"])
            .unwrap()
            .unwrap();
        let mut last = Progress::default();
        let game = disc
            .unpack(&destination, |progress| {
                last = progress;
                Ok(())
            })
            .unwrap();
        assert_eq!(last.bytes, 13 + 65540 + 5);
        assert_eq!(last.bytes, last.total);
        assert!(destination.join("stale").exists());

        assert_eq!(game.commit().unwrap(), destination);
        let read = |path: &str| fs::read(destination.join(path)).unwrap();
        assert_eq!(read("System/Default.ini"), b"[Core.System]");
        assert_eq!(read("System/game.u"), b"loose");
        assert_eq!(read("System/Dummy.txt"), b"");
        let engine = read("System/Sub/Engine.u");
        assert_eq!(engine.len(), 65540);
        assert!(engine.ends_with(b"\x07tail"));
        assert_eq!(fs::read_dir(output.path()).unwrap().count(), 1);
        // Only `System` and the marker.
        assert_eq!(fs::read_dir(&destination).unwrap().count(), 2);
    }

    #[test]
    fn never_replaces_a_folder_that_no_import_created() {
        // The disc copy itself is where the import would go.
        let disc_folder = disc();
        let disc = GameDisc::find(disc_folder.path(), &[]).unwrap().unwrap();
        assert!(matches!(
            disc.unpack(disc_folder.path(), |_| Ok(())),
            Err(Error::Occupied { .. })
        ));

        // The folder appears while the game is being unpacked.
        let output = TestDir::new();
        let destination = output.path().join("Game");
        let game = disc.unpack(&destination, |_| Ok(())).unwrap();
        fs::create_dir(&destination).unwrap();
        fs::write(destination.join("mine"), b"data").unwrap();
        assert!(matches!(game.commit(), Err(Error::Occupied { .. })));

        assert!(disc_folder.path().join("SETUP/data1.hdr").exists());
        assert_eq!(fs::read(destination.join("mine")).unwrap(), b"data");
        assert_eq!(fs::read_dir(output.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_cancelled_import_leaves_nothing_behind() {
        let disc_folder = disc();
        let output = TestDir::new();
        let disc = GameDisc::find(disc_folder.path(), &[]).unwrap().unwrap();
        let error = disc
            .unpack(&output.path().join("Game"), |progress| {
                if progress.bytes > 0 {
                    Err(Error::Cancelled)
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert!(matches!(error, Error::Cancelled));
        assert_eq!(fs::read_dir(output.path()).unwrap().count(), 0);
    }

    #[test]
    fn tells_other_folders_apart_from_incomplete_discs() {
        let empty = TestDir::new();
        assert!(GameDisc::find(empty.path(), &[]).unwrap().is_none());

        let disc_folder = disc();
        assert!(matches!(
            GameDisc::find(disc_folder.path(), &["absent.u"]),
            Err(Error::MissingFile { .. })
        ));

        // A setup folder that is not this game's installer.
        let other = TestDir::new();
        let mut cabinet = TestCabinet::default();
        cabinet.group("Files", r"<TARGETDIR>\Bin", "");
        cabinet.file("", "app.exe", b"app");
        cabinet.write(other.path());
        assert!(matches!(
            GameDisc::find(other.path(), &[]),
            Err(Error::NoGame { .. })
        ));
    }
}
