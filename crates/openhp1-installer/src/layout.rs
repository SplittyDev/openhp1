//! Where each file of a game cabinet is installed.

use std::{collections::HashMap, path::PathBuf};

use crate::{Cabinet, FileGroup};

/// The installer's variable for the folder the player chose.
const TARGET: &str = "<TARGETDIR>";
/// Windows language ID of the language installed as the default.
const ENGLISH: &str = "0009";

/// Relative install paths that are unique without regard to case, as they
/// are on Windows. Windows-era discs spell the same folder in several ways.
#[derive(Default)]
pub(crate) struct Layout {
    /// Install path and source by lowercase path.
    files: HashMap<String, (Vec<String>, Source)>,
    /// First spelling of each folder by its lowercase path.
    folders: HashMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Source {
    /// Index of a file in the cabinet.
    Cabinet(usize),
    /// A file next to the cabinet.
    Loose(PathBuf),
}

impl Layout {
    /// Maps every file that the cabinet installs in the game folder.
    ///
    /// The retail installer installs one language and lets its files replace
    /// the shared ones. All languages are installed here: the first does the
    /// same, and files of the others that would replace something go into a
    /// subfolder named after their language ID. That is how HP1's disc ships
    /// its own languages, which the package loader reads.
    pub(crate) fn new(cabinet: &Cabinet) -> Result<Self, String> {
        let mut groups = cabinet
            .groups()
            .iter()
            .filter_map(|group| Some((group, target_folder(&group.destination)?)))
            .collect::<Vec<_>>();
        groups.sort_by_key(|(group, _)| (language_order(group), group.files.start));
        let default_language = groups.iter().find_map(|(group, _)| group.language.clone());

        let mut layout = Self::default();
        for (group, folder) in groups {
            let overlay = group
                .language
                .as_ref()
                .filter(|language| Some(*language) != default_language.as_ref());
            for index in group.files.clone() {
                let file = &cabinet.files()[index];
                if !file.is_present() {
                    continue;
                }
                let mut path = components(folder)?;
                path.extend(components(&file.directory)?);
                let [name] = &components(&file.name)?[..] else {
                    return Err(format!("`{}` is not a file name", file.name));
                };
                path.push(name.clone());
                if let Some(language) = overlay
                    && layout.files.contains_key(&key(&path))
                {
                    let [language] = &components(language)?[..] else {
                        return Err(format!("`{language}` is not a language"));
                    };
                    path.insert(path.len() - 1, language.clone());
                }
                layout.insert(path, Source::Cabinet(index));
            }
        }
        Ok(layout)
    }

    /// Adds a file, replacing one at the same path.
    pub(crate) fn insert(&mut self, mut path: Vec<String>, source: Source) {
        for depth in 1..path.len() {
            let folder = key(&path[..depth]);
            path[depth - 1] = self
                .folders
                .entry(folder)
                .or_insert_with(|| path[depth - 1].clone())
                .clone();
        }
        self.files.insert(key(&path), (path, source));
    }

    pub(crate) fn contains(&self, path: &[&str]) -> bool {
        let path = path.iter().map(|part| (*part).to_owned());
        self.files.contains_key(&key(&path.collect::<Vec<_>>()))
    }

    /// Install paths and sources, in path order.
    pub(crate) fn files(&self) -> Vec<(PathBuf, &Source)> {
        let mut files = self
            .files
            .values()
            .map(|(path, source)| (path.iter().collect(), source))
            .collect::<Vec<(PathBuf, _)>>();
        files.sort_by(|left, right| left.0.cmp(&right.0));
        files
    }
}

/// Shared files first, then the default language, then the others.
fn language_order(group: &FileGroup) -> (u8, Option<&str>) {
    match group.language.as_deref() {
        None => (0, None),
        Some(ENGLISH) => (1, None),
        Some(language) => (2, Some(language)),
    }
}

/// The part of `destination` below the game folder, or none when the group
/// belongs to the installer itself.
fn target_folder(destination: &str) -> Option<&str> {
    let (variable, folder) = destination.split_at_checked(TARGET.len())?;
    (variable.eq_ignore_ascii_case(TARGET) && (folder.is_empty() || folder.starts_with('\\')))
        .then_some(folder)
}

/// Splits a relative Windows path, rejecting anything that could leave the
/// install folder or name something other than a plain file.
fn components(path: &str) -> Result<Vec<String>, String> {
    path.split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let invalid = part.ends_with(['.', ' '])
                || part.contains(|character: char| {
                    character.is_control() || r#"<>:"|?*"#.contains(character)
                });
            if invalid {
                Err(format!("`{path}` is not a valid install path"))
            } else {
                Ok(part.to_owned())
            }
        })
        .collect()
}

fn key(path: &[String]) -> String {
    path.join("/").to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_cabinet::{TestCabinet, TestDir};

    fn installed(cabinet: &TestCabinet) -> Result<Vec<(String, usize)>, String> {
        let directory = TestDir::new();
        cabinet.write(directory.path());
        let cabinet = Cabinet::open(directory.path()).unwrap().unwrap();
        let layout = Layout::new(&cabinet)?;
        Ok(layout
            .files()
            .into_iter()
            .map(|(path, source)| {
                let path = path
                    .iter()
                    .map(|part| part.to_str().unwrap())
                    .collect::<Vec<_>>();
                let Source::Cabinet(index) = source else {
                    panic!("only the cabinet was mapped");
                };
                (path.join("/"), *index)
            })
            .collect())
    }

    #[test]
    fn merges_folder_and_file_names_without_regard_to_case() {
        let mut cabinet = TestCabinet::default();
        cabinet.group("Base", r"<TARGETDIR>\system", "");
        cabinet.file("", "Default.ini", b"base");
        cabinet.file("CUTSCENES", "Intro.int", b"first");
        cabinet.group("Scenes", r"<TARGETDIR>\System\cutscenes", "");
        cabinet.file("", "intro.INT", b"second");
        cabinet.group("English", r"<TARGETDIR>\SYSTEM", "0009");
        cabinet.file("", "default.ini", b"english");
        assert_eq!(
            installed(&cabinet).unwrap(),
            [
                ("system/CUTSCENES/intro.INT".to_owned(), 2),
                ("system/default.ini".to_owned(), 3),
            ]
        );
    }

    #[test]
    fn puts_conflicting_files_of_other_languages_in_their_own_folder() {
        // French comes first on the disc, but English is the default.
        let mut cabinet = TestCabinet::default();
        cabinet.group("French", r"<TARGETDIR>\System", "040c");
        cabinet.file("", "default.ini", b"french");
        cabinet.file("", "Menu.fre", b"menu");
        cabinet.group("English", r"<TARGETDIR>\System", "0009");
        cabinet.file("", "default.ini", b"english");
        cabinet.group("Base", r"<TARGETDIR>\System", "");
        cabinet.file("", "Default.ini", b"base");
        assert_eq!(
            installed(&cabinet).unwrap(),
            [
                ("System/040c/default.ini".to_owned(), 0),
                ("System/Menu.fre".to_owned(), 1),
                ("System/default.ini".to_owned(), 2),
            ]
        );
    }

    #[test]
    fn ignores_the_installers_own_files() {
        let mut cabinet = TestCabinet::default();
        cabinet.group("Support", r"<SUPPORTDIR>\{0}", "0009");
        cabinet.file("", "value.shl", b"strings");
        cabinet.group("Root", r"<TARGETDIR>\", "");
        cabinet.file("", "readme.txt", b"text");
        assert_eq!(installed(&cabinet).unwrap(), [("readme.txt".to_owned(), 1)]);
    }

    #[test]
    fn rejects_paths_that_leave_the_install_folder() {
        for (folder, directory, name) in [
            (r"<TARGETDIR>\..", "", "a.txt"),
            (r"<TARGETDIR>\System", r"..\..", "a.txt"),
            (r"<TARGETDIR>\System", "", r"..\a.txt"),
            (r"<TARGETDIR>\System", "", r"sub\a.txt"),
            (r"<TARGETDIR>\C:\Windows", "", "a.txt"),
        ] {
            let mut cabinet = TestCabinet::default();
            cabinet.group("Bad", folder, "");
            cabinet.file(directory, name, b"data");
            assert!(installed(&cabinet).is_err(), "{folder} {directory} {name}");
        }
    }
}
