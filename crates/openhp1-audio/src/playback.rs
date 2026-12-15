use std::{
    io::Cursor,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use kira::{
    AudioManager, AudioManagerSettings, Decibels, DefaultBackend, Frame, Tween,
    sound::{
        PlaybackState,
        static_sound::{StaticSoundData, StaticSoundHandle, StaticSoundSettings},
    },
};

use self::music::{Fade, MusicStream};
use crate::{AudioClip, Error, Result};

mod music;

struct ActiveSound {
    actor: usize,
    clip: AudioClip,
    slot: u8,
    volume: f32,
    radius: f32,
    disable_3d: bool,
    sound: StaticSoundHandle,
}

/// Playback flags `APawn::ClientHearSound` passes to the audio subsystem.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundFlags {
    /// `AL_LOOPING`: the sound's own loop flag or HP2's `Loop` argument.
    pub looping: bool,
    /// HP2's `Disable3D`: ALAudio places the source listener-relative at the
    /// origin, so it plays without attenuation or panning.
    pub disable_3d: bool,
}

pub struct AudioPlayer {
    manager: AudioManager,
    listener_position: [f32; 3],
    listener_orientation: [f32; 4],
    music_volume: f32,
    sound_volume: f32,
    sound_latency: Duration,
    sounds: Vec<ActiveSound>,
    music: Option<StaticSoundHandle>,
    streams: Vec<MusicStream>,
    last_update: Instant,
}

impl AudioPlayer {
    pub fn new(music_volume: f32, sound_volume: f32, sound_latency: Duration) -> Result<Self> {
        let manager = AudioManager::<DefaultBackend>::new(AudioManagerSettings::default())
            .map_err(|error| Error::Playback(error.to_string()))?;
        Ok(Self {
            manager,
            listener_position: [0.0; 3],
            listener_orientation: [0.0, 0.0, 0.0, 1.0],
            music_volume,
            sound_volume,
            sound_latency,
            sounds: Vec::new(),
            music: None,
            streams: Vec::new(),
            last_update: Instant::now(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn play_sound(
        &mut self,
        actor: usize,
        clip: &AudioClip,
        position: [f32; 3],
        slot: u8,
        volume: f32,
        no_override: bool,
        radius: f32,
        pitch: f32,
        flags: SoundFlags,
    ) -> Result<()> {
        self.sounds
            .retain(|sound| sound.sound.state() != PlaybackState::Stopped);
        if slot != 0
            && let Some(index) = self
                .sounds
                .iter()
                .position(|sound| sound.actor == actor && sound.slot == slot)
        {
            if no_override {
                return Ok(());
            }
            let mut sound = self.sounds.swap_remove(index);
            sound.sound.stop(immediate_tween());
        }

        let radius = if radius > 0.0 { radius } else { 1500.0 };
        let position = if flags.disable_3d {
            self.listener_position
        } else {
            position
        };
        let mut data = decoder(clip)?
            .start_time(self.sound_latency)
            .playback_rate(f64::from(pitch))
            .volume(linear_volume(sound_gain(
                self.listener_position,
                position,
                radius,
                volume,
                self.sound_volume,
            )))
            .panning(source_panning(
                self.listener_position,
                self.listener_orientation,
                position,
            ));
        if flags.looping {
            data = data.loop_region(..);
        }
        let sound = self
            .manager
            .play(data)
            .map_err(|error| Error::Playback(error.to_string()))?;
        self.sounds.push(ActiveSound {
            actor,
            clip: clip.clone(),
            slot,
            volume,
            radius,
            disable_3d: flags.disable_3d,
            sound,
        });
        Ok(())
    }

    pub fn stop_sound(&mut self, actor: usize, clip: Option<&AudioClip>, slot: Option<u8>) {
        for sound in self.sounds.iter_mut().filter(|sound| {
            sound.actor == actor
                && clip.is_none_or(|clip| sound.clip == *clip)
                && slot.is_none_or(|slot| sound.slot == slot)
        }) {
            sound.sound.stop(immediate_tween());
        }
        self.sounds
            .retain(|sound| sound.sound.state() != PlaybackState::Stopped);
    }

    pub fn modify_sound(&mut self, actor: usize, slot: u8, parameter: u8, value: f32) -> bool {
        if slot == 0 {
            return false;
        }
        self.sounds
            .retain(|sound| sound.sound.state() != PlaybackState::Stopped);
        let Some(sound) = self
            .sounds
            .iter_mut()
            .find(|sound| sound.actor == actor && sound.slot == slot)
        else {
            return false;
        };
        match parameter {
            0 => sound.volume = value,
            1 => sound.radius = value,
            2 => {
                sound
                    .sound
                    .set_playback_rate(f64::from(value), Tween::default());
            }
            _ => {}
        }
        true
    }

    pub fn update(
        &mut self,
        listener_position: [f32; 3],
        listener_orientation: [f32; 4],
        actor_positions: &[[f32; 3]],
    ) {
        self.listener_position = listener_position;
        self.listener_orientation = listener_orientation;
        let now = Instant::now();
        let delta = music::update_delta((now - self.last_update).as_secs_f32());
        self.last_update = now;
        self.update_streams(delta);
        self.sounds
            .retain(|sound| sound.sound.state() != PlaybackState::Stopped);
        for sound in self.sounds.iter_mut().filter(|sound| !sound.disable_3d) {
            if let Some(position) = actor_positions.get(sound.actor).copied() {
                sound.sound.set_volume(
                    linear_volume(sound_gain(
                        listener_position,
                        position,
                        sound.radius,
                        sound.volume,
                        self.sound_volume,
                    )),
                    Tween::default(),
                );
                sound.sound.set_panning(
                    source_panning(listener_position, listener_orientation, position),
                    Tween::default(),
                );
            }
        }
    }

    pub fn play_music(&mut self, clip: &AudioClip, volume: f32) -> Result<()> {
        self.stop_music();
        self.music = Some(
            self.manager
                .play(
                    decoder(clip)?
                        .volume(linear_volume(volume * self.music_volume))
                        .loop_region(..),
                )
                .map_err(|error| Error::Playback(error.to_string()))?,
        );
        Ok(())
    }

    pub fn stop_music(&mut self) {
        if let Some(mut music) = self.music.take() {
            music.stop(Tween::default());
        }
    }

    /// Start HP2 `PlayMusic` stream `handle` from a looping Ogg Vorbis file.
    pub fn play_music_stream(&mut self, handle: i32, path: &Path, fade_in: f32) -> Result<()> {
        let fade = Fade::fade_in(fade_in);
        let data =
            music::open(path)?.volume(linear_volume(self.music_volume * fade.initial_gain()));
        let sound = self
            .manager
            .play(data)
            .map_err(|error| Error::Playback(error.to_string()))?;
        self.streams.push(MusicStream {
            handle,
            sound,
            fade,
        });
        Ok(())
    }

    /// HP2 `StopMusic`: fade the stream out over a positive time, otherwise
    /// stop it at once. Unknown handles are ignored.
    pub fn stop_music_stream(&mut self, handle: i32, fade_out: f32) {
        if let Some(index) = self
            .streams
            .iter()
            .position(|stream| stream.handle == handle)
        {
            self.stop_stream_at(index, fade_out);
        }
    }

    /// HP2 `StopAllMusic`: apply `StopMusic` to every stream.
    pub fn stop_all_music_streams(&mut self, fade_out: f32) {
        for index in (0..self.streams.len()).rev() {
            self.stop_stream_at(index, fade_out);
        }
    }

    fn stop_stream_at(&mut self, index: usize, fade_out: f32) {
        if fade_out > 0.0 {
            self.streams[index].fade = Fade::Out {
                elapsed: 0.0,
                time: fade_out,
            };
        } else {
            let mut stream = self.streams.swap_remove(index);
            stream.sound.stop(immediate_tween());
        }
    }

    fn update_streams(&mut self, delta: f32) {
        let music_volume = self.music_volume;
        self.streams.retain_mut(|stream| {
            if stream.sound.state() == PlaybackState::Stopped {
                return false;
            }
            match stream.fade.advance(delta) {
                Some(gain) => {
                    stream
                        .sound
                        .set_volume(linear_volume(music_volume * gain), immediate_tween());
                    true
                }
                None => {
                    stream.sound.stop(immediate_tween());
                    false
                }
            }
        });
    }

    pub fn set_music_volume(&mut self, volume: f32) {
        self.music_volume = volume.clamp(0.0, 1.0);
        if let Some(music) = &mut self.music {
            music.set_volume(linear_volume(self.music_volume), Tween::default());
        }
        self.update_streams(0.0);
    }

    pub fn set_sound_volume(&mut self, volume: f32) {
        self.sound_volume = volume.clamp(0.0, 1.0);
    }
}

fn decoder(clip: &AudioClip) -> Result<StaticSoundData> {
    if clip.format.eq_ignore_ascii_case("XA") {
        return xa_decoder(clip);
    }
    StaticSoundData::from_cursor(Cursor::new(Arc::clone(&clip.data)))
        .map_err(|error| Error::Playback(error.to_string()))
}

/// XA data is mono 16-bit ADPCM whose sample count and rate come from the
/// `Sound` header.
fn xa_decoder(clip: &AudioClip) -> Result<StaticSoundData> {
    let header = clip
        .header
        .as_ref()
        .ok_or_else(|| Error::Playback("XA sound has no sample header".to_owned()))?;
    let (Some(samples), Some(rate), Some(1), Some(16)) =
        (header.samples, header.rate, header.channels, header.bits)
    else {
        return Err(Error::Playback(format!(
            "unsupported XA sample layout {header:?}"
        )));
    };
    let samples = usize::try_from(samples)
        .map_err(|_| Error::Playback(format!("XA sample count {samples} is too large")))?;
    let frames = crate::decode_xa(&clip.data, samples)
        .into_iter()
        .map(|sample| Frame::from_mono(f32::from(sample) / 32_768.0))
        .collect();
    Ok(StaticSoundData {
        sample_rate: rate,
        frames,
        settings: StaticSoundSettings::default(),
        slice: None,
    })
}

pub(crate) fn duration(clip: &AudioClip) -> Result<Duration> {
    Ok(decoder(clip)?.duration())
}

fn immediate_tween() -> Tween {
    Tween {
        duration: Duration::ZERO,
        ..Tween::default()
    }
}

fn linear_volume(volume: f32) -> Decibels {
    if volume <= 0.001 {
        Decibels::SILENCE
    } else {
        Decibels(20.0 * volume.log10())
    }
}

fn sound_gain(
    listener: [f32; 3],
    source: [f32; 3],
    radius: f32,
    volume: f32,
    master_volume: f32,
) -> f32 {
    (attenuated_volume(listener, source, radius) * volume).clamp(0.0, 1.0) * master_volume
}

fn source_panning(listener: [f32; 3], orientation: [f32; 4], source: [f32; 3]) -> f32 {
    let direction = [
        source[0] - listener[0],
        source[1] - listener[1],
        source[2] - listener[2],
    ];
    let length = direction
        .iter()
        .map(|value| value * value)
        .sum::<f32>()
        .sqrt();
    if length <= f32::EPSILON {
        return 0.0;
    }
    let [x, y, z, w] = orientation;
    let right = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
    ];
    direction
        .into_iter()
        .zip(right)
        .map(|(direction, right)| direction / length * right)
        .sum::<f32>()
        .clamp(-1.0, 1.0)
}

fn attenuated_volume(listener: [f32; 3], source: [f32; 3], radius: f32) -> f32 {
    let distance = listener
        .into_iter()
        .zip(source)
        .map(|(listener, source)| (listener - source).powi(2))
        .sum::<f32>()
        .sqrt();
    (1.0 - distance / radius).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_wav_for_playback() {
        let clip = AudioClip {
            format: Arc::from("wav"),
            data: Arc::from(
                &b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\x04\0\0\0\x80\x80\x80\x80"[..],
            ),
            looping: false,
            header: None,
            secondary_data: None,
        };

        assert_eq!(decoder(&clip).unwrap().num_frames(), 4);
        assert_eq!(
            clip.duration().unwrap(),
            Duration::from_secs_f64(4.0 / 8_000.0)
        );
    }

    #[test]
    fn decodes_xa_with_the_header_sample_count_and_rate() {
        let mut data = vec![0_u8; 30];
        data[0] = 0x0c;
        data[1] = 0x70;
        let clip = AudioClip {
            format: Arc::from("XA"),
            data: Arc::from(data),
            looping: false,
            header: Some(crate::SoundHeader {
                flags: 0x104,
                duration: 30.0 / 22_050.0,
                samples: Some(30),
                bits: Some(16),
                channels: Some(1),
                rate: Some(22_050),
            }),
            secondary_data: None,
        };

        let decoded = decoder(&clip).unwrap();
        assert_eq!(decoded.sample_rate, 22_050);
        assert_eq!(decoded.num_frames(), 30);
        assert_eq!(decoded.frames[0], Frame::from_mono(7.0 / 32_768.0));
    }

    #[test]
    fn decodes_mpeg_layer_one_for_playback() {
        // MPEG-1 Layer I, 64 kbps, 44.1 kHz, mono, as in localized dialogue.
        // Zeroed frame bodies allocate no subband bits and decode to silence.
        const FRAME_SIZE: usize = (12 * 64_000 / 44_100) * 4;
        const FRAMES: usize = 8;
        let mut data = vec![0; FRAME_SIZE * FRAMES];
        for frame in data.chunks_exact_mut(FRAME_SIZE) {
            frame[..4].copy_from_slice(&0xffff_20c0_u32.to_be_bytes());
        }
        let clip = AudioClip {
            format: Arc::from("mp2"),
            data: Arc::from(data),
            looping: false,
            header: None,
            secondary_data: None,
        };

        let decoded = decoder(&clip).unwrap();
        assert_eq!(decoded.sample_rate, 44_100);
        assert!(decoded.num_frames() > 0);
    }

    #[test]
    fn converts_linear_volume_to_decibels() {
        assert_eq!(linear_volume(0.0), Decibels::SILENCE);
        assert_eq!(linear_volume(1.0), Decibels::IDENTITY);
        assert!((linear_volume(0.5).0 - -6.0206).abs() < 0.0001);
    }

    #[test]
    fn galaxy_clamps_each_attenuated_voice_before_master_volume() {
        assert_eq!(sound_gain([0.0; 3], [0.0; 3], 1_500.0, 3.2, 0.5), 0.5);
        assert_eq!(
            sound_gain([0.0; 3], [0.0, 0.0, 20.0], 1_500.0, 1.0, 0.5),
            0.49333334
        );
    }

    #[test]
    fn rear_sources_stay_centered_instead_of_losing_both_channels() {
        let orientation = [0.0, 0.0, 0.0, 1.0];
        assert_eq!(source_panning([0.0; 3], orientation, [0.0, 0.0, 20.0]), 0.0);
        assert_eq!(source_panning([0.0; 3], orientation, [20.0, 0.0, 0.0]), 1.0);
        assert_eq!(
            source_panning([0.0; 3], orientation, [-20.0, 0.0, 0.0]),
            -1.0
        );
    }

    #[test]
    fn attenuation_matches_unreal_radius() {
        assert_eq!(attenuated_volume([0.0; 3], [0.0, 0.0, 50.0], 100.0), 0.5);
        assert_eq!(attenuated_volume([0.0; 3], [0.0, 0.0, 100.0], 100.0), 0.0);
    }
}
