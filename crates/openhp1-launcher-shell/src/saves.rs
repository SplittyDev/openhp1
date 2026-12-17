//! What the game's save slots hold, read from `Saves/Slot<n>/save0.usa`.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use openhp1_runtime::ScriptRuntime;

/// Number of save slots a main-menu launcher offers. The retail HP2 launcher
/// offers slots 1 through 6, each a `Slot<n>` folder below the save path that
/// holds the game's own `Save0.usa`.
pub(crate) const SLOT_COUNT: u32 = 6;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Slot {
    Empty,
    Saved {
        /// The saved map's name, such as `PrivetDr`.
        map: String,
        modified: Option<SystemTime>,
    },
    /// A file the game could not load, with the reason.
    Unreadable(String),
}

impl Slot {
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    /// A short description, such as `PrivetDr, 2 hours ago`.
    pub(crate) fn summary(&self, now: SystemTime) -> String {
        match self {
            Self::Empty => "Empty".to_owned(),
            Self::Saved {
                map,
                modified: Some(modified),
            } => format!("{map}, {}", age(now, *modified)),
            Self::Saved {
                map,
                modified: None,
            } => map.clone(),
            Self::Unreadable(_) => "Unreadable save".to_owned(),
        }
    }
}

/// The save the game keeps in slot `slot`: the engine's save 0 inside the
/// slot's folder.
pub(crate) fn save_path(saves: &Path, slot: u32) -> PathBuf {
    saves.join(format!("Slot{slot}")).join("save0.usa")
}

/// Reads slots 1 through `count` from the `saves` folder.
pub(crate) fn scan_slots(saves: &Path, count: u32) -> Vec<Slot> {
    (1..=count)
        .map(|slot| read_slot(&save_path(saves, slot)))
        .collect()
}

fn read_slot(path: &Path) -> Slot {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Slot::Empty,
        Err(error) => return Slot::Unreadable(error.to_string()),
    };
    match ScriptRuntime::saved_game_map(&bytes) {
        Ok(map) => Slot::Saved {
            map: map_name(&map).to_owned(),
            modified: fs::metadata(path)
                .and_then(|metadata| metadata.modified())
                .ok(),
        },
        Err(error) => Slot::Unreadable(error.to_string()),
    }
}

/// The file stem of a map identifier such as `Maps/PrivetDr.unr`.
fn map_name(map: &str) -> &str {
    let file = map.rsplit(['/', '\\']).next().unwrap_or(map);
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// How long ago `then` was, such as `5 minutes ago`.
pub(crate) fn age(now: SystemTime, then: SystemTime) -> String {
    let seconds = now.duration_since(then).unwrap_or(Duration::ZERO).as_secs();
    let (count, unit) = match seconds {
        0..60 => return "just now".to_owned(),
        60..3_600 => (seconds / 60, "minute"),
        3_600..86_400 => (seconds / 3_600, "hour"),
        86_400..2_592_000 => (seconds / 86_400, "day"),
        2_592_000..31_536_000 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_damaged_slots_are_told_apart() {
        let saves = std::env::temp_dir().join(format!(
            "openhp-launcher-slots-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(saves.join("Slot2")).unwrap();
        fs::write(save_path(&saves, 2), b"not a save").unwrap();
        assert_eq!(save_path(&saves, 2), saves.join("Slot2/save0.usa"));
        let slots = scan_slots(&saves, 3);
        fs::remove_dir_all(&saves).unwrap();

        assert_eq!(slots.len(), 3);
        assert_eq!(slots[0], Slot::Empty);
        assert!(matches!(slots[1], Slot::Unreadable(_)));
        assert_eq!(slots[2], Slot::Empty);
    }

    #[test]
    fn map_names_drop_the_folder_and_extension() {
        assert_eq!(map_name("Maps/PrivetDr.unr"), "PrivetDr");
        assert_eq!(map_name("Maps\\Lev_Tut1.unr"), "Lev_Tut1");
        assert_eq!(map_name("Startup"), "Startup");
    }

    #[test]
    fn ages_round_down_to_one_unit() {
        let then = SystemTime::UNIX_EPOCH;
        let after = |seconds| then + Duration::from_secs(seconds);
        assert_eq!(age(after(5), then), "just now");
        assert_eq!(age(after(60), then), "1 minute ago");
        assert_eq!(age(after(7_300), then), "2 hours ago");
        assert_eq!(age(after(86_400 * 3), then), "3 days ago");
        assert_eq!(age(then, after(10)), "just now");

        let saved = Slot::Saved {
            map: "PrivetDr".to_owned(),
            modified: Some(then),
        };
        assert_eq!(saved.summary(after(120)), "PrivetDr, 2 minutes ago");
    }
}
