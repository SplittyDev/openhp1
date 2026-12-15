use std::io;

use openhp1_runtime::ConsoleCommands;

use super::graphics_settings::parse_bool;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GameplaySettings {
    pub skip_intro: bool,
    pub jump_skips_cutscenes: bool,
    pub auto_learn_spells: bool,
    pub instant_pickup_wizard_cards: bool,
}

impl GameplaySettings {
    pub fn load(console: &ConsoleCommands) -> Self {
        let defaults = Self::default();
        Self {
            skip_intro: setting(console, "SkipIntro").unwrap_or(defaults.skip_intro),
            jump_skips_cutscenes: setting(console, "JumpSkipsCutscenes")
                .unwrap_or(defaults.jump_skips_cutscenes),
            auto_learn_spells: setting(console, "AutoLearnSpells")
                .unwrap_or(defaults.auto_learn_spells),
            instant_pickup_wizard_cards: setting(console, "InstantPickupWizardCards")
                .unwrap_or(defaults.instant_pickup_wizard_cards),
        }
    }

    pub fn save(self, console: &ConsoleCommands) -> io::Result<()> {
        let settings = console.settings();
        console.save_config_values(
            settings.config_name(),
            &section(console),
            &[
                ("SkipIntro", self.skip_intro.to_string()),
                ("JumpSkipsCutscenes", self.jump_skips_cutscenes.to_string()),
                ("AutoLearnSpells", self.auto_learn_spells.to_string()),
                (
                    "InstantPickupWizardCards",
                    self.instant_pickup_wizard_cards.to_string(),
                ),
            ],
        )
    }
}

/// `[<Game>.Gameplay]` in the game's own INI, such as `[OpenHP1.Gameplay]`.
fn section(console: &ConsoleCommands) -> String {
    format!("{}.Gameplay", console.settings().config_name())
}

fn setting(console: &ConsoleCommands, key: &str) -> Option<bool> {
    console
        .config_value(console.settings().config_name(), &section(console), key)
        .and_then(|value| parse_bool(&value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_preserve_the_authored_game_flow() {
        assert_eq!(
            GameplaySettings::default(),
            GameplaySettings {
                skip_intro: false,
                jump_skips_cutscenes: false,
                auto_learn_spells: false,
                instant_pickup_wizard_cards: false,
            }
        );
    }
}
