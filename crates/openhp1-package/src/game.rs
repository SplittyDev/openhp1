use std::{
    env,
    path::{Path, PathBuf},
};

/// Identity of one supported original game. Each executable states which game
/// it runs; shared crates never infer it from installed files.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GameProfile {
    name: &'static str,
    unix_settings_dir: &'static str,
    settings_dir_variable: &'static str,
    local_roots: &'static [&'static str],
    windows_install_dirs: &'static [&'static [&'static str]],
    windows_registry_keys: &'static [&'static str],
    disc: Option<GameDiscFiles>,
    saves_on_level_entry: bool,
    pawns_always_turn: bool,
    revised_pawn_moves: bool,
}

/// What a game's disc holds outside its installer cabinet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GameDiscFiles {
    /// Files next to the cabinet that the setup script copies into `System`.
    pub system_files: &'static [&'static str],
}

impl GameProfile {
    /// Harry Potter and the Philosopher's/Sorcerer's Stone.
    pub const HP1: Self = Self {
        name: "OpenHP1",
        unix_settings_dir: "openhp1",
        settings_dir_variable: "OPENHP1_SETTINGS_DIR",
        local_roots: &["res"],
        windows_install_dirs: &[&["EA Games", "Harry Potter TM"]],
        windows_registry_keys: &[],
        disc: None,
        saves_on_level_entry: true,
        pawns_always_turn: true,
        revised_pawn_moves: false,
    };

    /// Harry Potter and the Chamber of Secrets. Its conventional install
    /// folder is not evidenced, but its setup script records the chosen one
    /// in the registry. See `docs/hp2-compatibility.md`.
    pub const HP2: Self = Self {
        name: "OpenHP2",
        unix_settings_dir: "openhp2",
        settings_dir_variable: "OPENHP2_SETTINGS_DIR",
        local_roots: &[],
        windows_install_dirs: &[],
        windows_registry_keys: &[
            r"EA Games\Harry Potter and the Chamber of Secrets",
            r"EA Games\Harry Potter II",
        ],
        disc: Some(GameDiscFiles {
            system_files: &["hgame.u"],
        }),
        saves_on_level_entry: false,
        pawns_always_turn: false,
        revised_pawn_moves: true,
    };

    /// Product name, used for the settings folder, INI file, and sections.
    pub fn name(self) -> &'static str {
        self.name
    }

    /// Whether every level the player travels to is saved to the active slot.
    /// HP1's console calls `SaveSelectedSlot` on a new level's first tick. HP2's
    /// `SaveSelectedSlot` is empty: its scripts save only at save points, at
    /// `SmartStart`s that set `bDoLevelSave`, and in cutscenes.
    pub fn saves_on_level_entry(self) -> bool {
        self.saves_on_level_entry
    }

    /// Whether pawn physics turns every pawn toward `DesiredRotation`. HP1's
    /// `APawn::physicsRotation` (`Engine.dll` `0x103e59a4`) sets
    /// `bRotateToDesired` and clears `bFixedRotationDir` first. HP2's
    /// (`0x103f2fe0`) leaves both flags as the scripts set them.
    pub fn pawns_always_turn(self) -> bool {
        self.pawns_always_turn
    }

    /// Whether latent pawn moves follow HP2's rewritten `APawn::moveToward`
    /// (`Engine.dll` `0x103e6ed0`): a move ends when the pawn passes its
    /// destination rather than within 16 units of it, `MoveTo` slows down on
    /// arrival, and hitting a wall no longer ends a move. HP1 keeps the
    /// original rules.
    pub fn revised_pawn_moves(self) -> bool {
        self.revised_pawn_moves
    }

    /// Environment variable that overrides the settings folder.
    pub fn settings_dir_variable(self) -> &'static str {
        self.settings_dir_variable
    }

    /// Settings in this game's platform-specific folder, or the folder named
    /// by its override variable.
    pub fn settings(self) -> GameSettings {
        GameSettings::new(self, self.default_settings_dir())
    }

    fn default_settings_dir(self) -> PathBuf {
        if let Some(path) = env::var_os(self.settings_dir_variable) {
            return PathBuf::from(path);
        }

        #[cfg(target_os = "windows")]
        if let Some(path) = env::var_os("APPDATA") {
            return PathBuf::from(path).join(self.name);
        }

        let Some(home) = env::var_os("HOME") else {
            return env::temp_dir().join(self.name);
        };

        #[cfg(target_os = "macos")]
        {
            PathBuf::from(home)
                .join("Library/Application Support")
                .join(self.name)
        }
        #[cfg(target_os = "windows")]
        {
            PathBuf::from(home).join("AppData/Roaming").join(self.name)
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        if let Some(path) = env::var_os("XDG_CONFIG_HOME") {
            PathBuf::from(path).join(self.unix_settings_dir)
        } else {
            PathBuf::from(home)
                .join(".config")
                .join(self.unix_settings_dir)
        }
    }

    /// Folder names, relative to the working directory and the executable,
    /// that are tried as a game root when none is configured.
    pub(crate) fn local_roots(self) -> &'static [&'static str] {
        self.local_roots
    }

    /// Install folders under the Windows program-files directories.
    pub(crate) fn windows_install_dirs(self) -> &'static [&'static [&'static str]] {
        self.windows_install_dirs
    }

    /// Keys below `HKEY_LOCAL_MACHINE\SOFTWARE` whose `Install Dir` value is
    /// the folder the original installer used.
    pub(crate) fn windows_registry_keys(self) -> &'static [&'static str] {
        self.windows_registry_keys
    }

    /// How to import the game from its disc, or none when the disc already
    /// holds the game's folders and can be used as it is.
    pub fn disc(self) -> Option<GameDiscFiles> {
        self.disc
    }
}

/// A game's identity together with the writable folder that holds its
/// OpenHP settings, user INIs, saves, and other derived data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GameSettings {
    profile: GameProfile,
    dir: PathBuf,
}

impl GameSettings {
    pub fn new(profile: GameProfile, dir: impl Into<PathBuf>) -> Self {
        Self {
            profile,
            dir: dir.into(),
        }
    }

    pub fn profile(&self) -> GameProfile {
        self.profile
    }

    /// Directory owned by OpenHP for derived user data. Installed packages and
    /// INI templates are never written through this path.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The same game with a different settings folder, such as a save slot.
    pub fn with_dir(&self, dir: impl Into<PathBuf>) -> Self {
        Self::new(self.profile, dir)
    }

    /// Config name of the game's own INI, such as `OpenHP1`.
    pub fn config_name(&self) -> &'static str {
        self.profile.name
    }

    /// Path of the game's own INI, such as `OpenHP1.ini`.
    pub fn config_path(&self) -> PathBuf {
        self.dir.join(format!("{}.ini", self.profile.name))
    }

    /// Section that records the configured game root and language.
    pub fn game_data_section(&self) -> String {
        format!("{}.GameData", self.profile.name)
    }
}

#[cfg(test)]
mod tests {
    use super::{GameProfile, GameSettings};

    #[test]
    fn only_hp1_saves_on_level_entry() {
        assert!(GameProfile::HP1.saves_on_level_entry());
        assert!(!GameProfile::HP2.saves_on_level_entry());
    }

    #[test]
    fn only_hp1_pawns_always_turn() {
        assert!(GameProfile::HP1.pawns_always_turn());
        assert!(!GameProfile::HP2.pawns_always_turn());
    }

    #[test]
    fn only_hp2_revised_pawn_moves() {
        assert!(!GameProfile::HP1.revised_pawn_moves());
        assert!(GameProfile::HP2.revised_pawn_moves());
    }

    #[test]
    fn hp1_names_are_unchanged() {
        let settings = GameSettings::new(GameProfile::HP1, "/settings");
        assert_eq!(settings.config_name(), "OpenHP1");
        assert_eq!(
            settings.config_path(),
            std::path::Path::new("/settings/OpenHP1.ini")
        );
        assert_eq!(settings.game_data_section(), "OpenHP1.GameData");
        assert_eq!(
            GameProfile::HP1.settings_dir_variable(),
            "OPENHP1_SETTINGS_DIR"
        );
    }

    #[test]
    fn games_use_separate_names() {
        let settings = GameSettings::new(GameProfile::HP2, "/settings");
        assert_eq!(
            settings.config_path(),
            std::path::Path::new("/settings/OpenHP2.ini")
        );
        assert_eq!(settings.game_data_section(), "OpenHP2.GameData");
        assert_ne!(
            GameProfile::HP1.settings_dir_variable(),
            GameProfile::HP2.settings_dir_variable()
        );
        assert!(GameProfile::HP2.local_roots().is_empty());
    }
}
