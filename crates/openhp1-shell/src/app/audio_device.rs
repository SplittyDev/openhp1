//! Behaviour of the audio subsystem named by `[Engine.Engine] AudioDevice`.
//!
//! HP1 ships `Galaxy.GalaxyAudioSubsystem` and HP2 ships
//! `ALAudio.ALAudioSubsystem`. They store their volumes differently and only
//! Galaxy follows `PlayerPawn.Song`; see `docs/audio.md`.

use std::time::Duration;

use openhp1_scene::LoadedScene;

const GALAXY: &str = "Galaxy.GalaxyAudioSubsystem";
const ALAUDIO: &str = "ALAudio.ALAudioSubsystem";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AudioDevice {
    Galaxy,
    OpenAl,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AudioSettings {
    pub music_volume: f32,
    pub sound_volume: f32,
    pub sound_latency: Duration,
}

impl AudioDevice {
    pub(super) fn configured(scene: &LoadedScene) -> (Self, String) {
        let subsystem = scene
            .config_value("Engine.Engine", "AudioDevice")
            .unwrap_or_else(|| GALAXY.to_owned());
        (Self::from_class(&subsystem), subsystem)
    }

    fn from_class(class: &str) -> Self {
        if class.eq_ignore_ascii_case(ALAUDIO) {
            Self::OpenAl
        } else {
            Self::Galaxy
        }
    }

    /// Galaxy plays `PlayerPawn.Song` when `Transition` changes. ALAudio's
    /// `Update` never reads the player's song; HP2 scripts call the `PlayMusic`
    /// natives instead.
    pub(super) fn follows_player_song(self) -> bool {
        self == Self::Galaxy
    }

    pub(super) fn settings(self, config: impl Fn(&str) -> Option<String>) -> AudioSettings {
        match self {
            Self::Galaxy => {
                let volume = |key, fallback| {
                    config(key)
                        .and_then(|value| value.parse::<f32>().ok())
                        .unwrap_or(fallback)
                        / 255.0
                };
                let latency = config("Latency")
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(40);
                AudioSettings {
                    music_volume: volume("MusicVolume", 160.0),
                    sound_volume: volume("SoundVolume", 200.0),
                    sound_latency: Duration::from_millis(latency),
                }
            }
            // ALAudio registers both volumes as float config properties and
            // clamps them to 0..1 in `PostEditChange`. It has no output
            // latency setting. HP2's `Default.ini` sets both volumes; the
            // 0.0 fallback for a missing key is not taken from ALAudio.
            Self::OpenAl => {
                let volume = |key| {
                    config(key)
                        .and_then(|value| value.parse::<f32>().ok())
                        .unwrap_or(0.0)
                        .clamp(0.0, 1.0)
                };
                AudioSettings {
                    music_volume: volume("MusicVolume"),
                    sound_volume: volume("SoundVolume"),
                    sound_latency: Duration::ZERO,
                }
            }
        }
    }
}

pub(super) fn audio_settings(scene: &LoadedScene) -> (AudioDevice, AudioSettings) {
    let (device, subsystem) = AudioDevice::configured(scene);
    let settings = device.settings(|key| scene.config_value(&subsystem, key));
    (device, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config<'a>(entries: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            entries
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn selects_the_device_from_its_class_name() {
        assert_eq!(AudioDevice::from_class(GALAXY), AudioDevice::Galaxy);
        assert_eq!(
            AudioDevice::from_class("alaudio.alaudiosubsystem"),
            AudioDevice::OpenAl
        );
        assert!(AudioDevice::Galaxy.follows_player_song());
        assert!(!AudioDevice::OpenAl.follows_player_song());
    }

    #[test]
    fn galaxy_volumes_are_bytes_with_an_output_latency() {
        let settings = AudioDevice::Galaxy.settings(config(&[
            ("MusicVolume", "255"),
            ("SoundVolume", "51"),
            ("Latency", "60"),
        ]));
        assert_eq!(settings.music_volume, 1.0);
        assert_eq!(settings.sound_volume, 0.2);
        assert_eq!(settings.sound_latency, Duration::from_millis(60));
    }

    #[test]
    fn alaudio_volumes_are_clamped_floats_without_latency() {
        let settings = AudioDevice::OpenAl.settings(config(&[
            ("MusicVolume", "0.53"),
            ("SoundVolume", "1.5"),
            ("Latency", "60"),
        ]));
        assert_eq!(settings.music_volume, 0.53);
        assert_eq!(settings.sound_volume, 1.0);
        assert_eq!(settings.sound_latency, Duration::ZERO);
    }
}
