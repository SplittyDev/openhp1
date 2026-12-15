//! HP2 `PlayMusic` streams and ALAudio's fade state machine.
//!
//! `ALAudio.dll`'s `Update` measures the wall-clock time since its previous
//! update and clamps it to `[0.0001, 1.0]` seconds. A fading source only
//! advances its elapsed time while that delta is below one second. Fading in
//! scales the music gain by `elapsed / time` and ends at full gain. Fading out
//! scales it by `1 - elapsed / time` and stops the source when `elapsed`
//! reaches `time`.

use std::path::Path;

use kira::sound::{
    FromFileError,
    streaming::{StreamingSoundData, StreamingSoundHandle},
};

use crate::{Error, Result};

const MIN_UPDATE_DELTA: f32 = 0.0001;
const MAX_UPDATE_DELTA: f32 = 1.0;

/// Clamp a wall-clock update interval as `ALAudio`'s `Update` does.
pub(super) fn update_delta(seconds: f32) -> f32 {
    if seconds < MIN_UPDATE_DELTA {
        MIN_UPDATE_DELTA
    } else if seconds >= MAX_UPDATE_DELTA {
        MAX_UPDATE_DELTA
    } else {
        seconds
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Fade {
    None,
    In { elapsed: f32, time: f32 },
    Out { elapsed: f32, time: f32 },
}

impl Fade {
    /// Fade in only for a positive time, as `PlaySound` does.
    pub(super) fn fade_in(time: f32) -> Self {
        if time > 0.0 {
            Self::In { elapsed: 0.0, time }
        } else {
            Self::None
        }
    }

    /// The gain factor a newly started source plays with.
    pub(super) fn initial_gain(self) -> f32 {
        match self {
            Self::In { .. } => 0.0,
            Self::None | Self::Out { .. } => 1.0,
        }
    }

    /// Advance by a clamped update delta. Returns the gain factor, or `None`
    /// once a fade-out has finished and the source must stop.
    pub(super) fn advance(&mut self, delta: f32) -> Option<f32> {
        match self {
            Self::None => Some(1.0),
            Self::In { elapsed, time } => {
                if delta < MAX_UPDATE_DELTA {
                    *elapsed += delta;
                }
                if *elapsed >= *time {
                    *self = Self::None;
                    Some(1.0)
                } else {
                    Some(*elapsed / *time)
                }
            }
            Self::Out { elapsed, time } => {
                if delta < MAX_UPDATE_DELTA {
                    *elapsed += delta;
                }
                if *elapsed >= *time {
                    None
                } else {
                    Some(1.0 - *elapsed / *time)
                }
            }
        }
    }
}

pub(super) struct MusicStream {
    pub handle: i32,
    pub sound: StreamingSoundHandle<FromFileError>,
    pub fade: Fade,
}

/// Open a looping Ogg Vorbis stream. ALAudio creates music streams with
/// `FFileStream` type 2, which seeks back to the start at end of file.
pub(super) fn open(path: &Path) -> Result<StreamingSoundData<FromFileError>> {
    StreamingSoundData::from_file(path)
        .map(|data| data.loop_region(..))
        .map_err(|error| Error::Playback(format!("{}: {error}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_update_deltas_like_alaudio() {
        assert_eq!(update_delta(0.0), MIN_UPDATE_DELTA);
        assert_eq!(update_delta(0.25), 0.25);
        assert_eq!(update_delta(4.0), MAX_UPDATE_DELTA);
    }

    #[test]
    fn fades_in_linearly_then_holds_full_gain() {
        let mut fade = Fade::fade_in(2.0);
        assert_eq!(fade.initial_gain(), 0.0);
        assert_eq!(fade.advance(0.5), Some(0.25));
        assert_eq!(fade.advance(1.0), Some(0.25));
        assert_eq!(fade.advance(0.5), Some(0.5));
        assert_eq!(fade.advance(0.75), Some(0.875));
        assert_eq!(fade.advance(0.25), Some(1.0));
        assert_eq!(fade, Fade::None);
        assert_eq!(Fade::fade_in(0.0), Fade::None);
        assert_eq!(Fade::fade_in(0.0).initial_gain(), 1.0);
    }

    #[test]
    fn fades_out_linearly_then_stops() {
        let mut fade = Fade::Out {
            elapsed: 0.0,
            time: 1.0,
        };
        assert_eq!(fade.advance(0.25), Some(0.75));
        assert_eq!(fade.advance(0.5), Some(0.25));
        assert_eq!(fade.advance(0.25), None);
    }
}
