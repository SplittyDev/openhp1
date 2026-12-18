//! Time-varying light brightness and light map effects.
//!
//! `Render.dll` animates a light in two places. `URender::GlobalLighting`
//! (HP1 `0x10b06810`) scales `LightBrightness / 255` by a `LightType`
//! function of `Level.TimeSeconds` before the light's colour table is built,
//! and the light map merge (`0x10b03430`) scales each texel of a
//! `LE_TorchWaver`, `LE_FireWaver` or `LE_WateryShimmer` light by a random
//! factor. Both read two 256-entry random tables that the light manager
//! refreshes once a frame from `Level.TimeSeconds` (`0x10b1d020`, called from
//! `0x10b1ef2f`).

use std::f32::consts::TAU;

use super::LightActor;

const RANDOM_COUNT: usize = 256;

/// `GMath.SinTab(angle)`: `TrigFLOAT[(angle >> 2) & 0x3fff]`, 16384 samples
/// of a 65536-unit turn.
pub(crate) fn sin_table(angle: i32) -> f32 {
    let index = (angle >> 2) & 0x3fff;
    (index as f32 * (TAU / 16_384.0)).sin()
}

/// x87 `fistp` under the default rounding mode: round half to even, and the
/// integer indefinite for a value outside `i32`.
fn fistp(value: f64) -> i32 {
    let rounded = value.round_ties_even();
    if (-2_147_483_648.0..2_147_483_648.0).contains(&rounded) {
        rounded as i32
    } else {
        i32::MIN
    }
}

/// The CRT's `_ftol`: truncation toward zero, and the integer indefinite for
/// a value outside `i32`.
fn ftol(value: f64) -> i32 {
    let truncated = value.trunc();
    if (-2_147_483_648.0..2_147_483_648.0).contains(&truncated) {
        truncated as i32
    } else {
        i32::MIN
    }
}

/// The light manager's random tables.
#[derive(Clone, Debug)]
pub struct LightRandoms {
    /// Refilled with `appFrand` every frame (`0x10b6696c`).
    fresh: [f32; RANDOM_COUNT],
    /// Drifts toward `fresh` 16 entries per 1/35 s tick (`0x10b66d6c`).
    watery: [f32; RANDOM_COUNT],
    /// Each `watery` entry's drift per tick (`0x10b6656c`).
    slope: [f32; RANDOM_COUNT],
    /// `trunc(TimeSeconds * 35)` of the previous refresh (`0x10b67170`).
    last_tick: u32,
    /// The C runtime's `rand` state, which `appFrand` reads.
    seed: u32,
}

impl Default for LightRandoms {
    fn default() -> Self {
        Self {
            fresh: [0.0; RANDOM_COUNT],
            watery: [0.0; RANDOM_COUNT],
            slope: [0.0; RANDOM_COUNT],
            last_tick: 0,
            seed: 1,
        }
    }
}

impl LightRandoms {
    /// `appFrand`: the Microsoft C runtime's `rand() / RAND_MAX`.
    fn frand(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(214_013).wrapping_add(2_531_011);
        ((self.seed >> 16) & 0x7fff) as f32 / 32_767.0
    }

    /// The light manager's per-frame refresh (HP1 `0x10b1d020`).
    pub fn tick(&mut self, time_seconds: f32) {
        let tick = ftol(f64::from(time_seconds) * 35.0) as u32;
        for index in 0..RANDOM_COUNT {
            self.fresh[index] = self.frand();
        }
        let last = self.last_tick;
        if tick.wrapping_sub(last).wrapping_mul(16) < 0x100 && last != 0 {
            let now_block = (tick.wrapping_mul(16) & 0xff) as usize;
            let last_block = (last.wrapping_mul(16) & 0xff) as usize;
            let mut index = last_block;
            while index != now_block {
                self.slope[index] = (self.fresh[index] - self.watery[index]) * 0.0625;
                index = (index + 1) & 0xff;
            }
            let ticks = (tick.wrapping_sub(last) & 0xff) as f32;
            let mut index = now_block;
            loop {
                self.watery[index] += ticks * self.slope[index];
                index = (index + 1) & 0xff;
                if index == last_block {
                    break;
                }
            }
        } else {
            for index in 0..RANDOM_COUNT {
                self.watery[index] = self.frand();
                self.slope[index] = (self.fresh[index] - self.watery[index]) * 0.0625;
            }
        }
        for value in &mut self.watery {
            *value = value.clamp(0.0, 1.0);
        }
        self.last_tick = tick;
    }

    pub fn fresh(&self) -> &[f32; RANDOM_COUNT] {
        &self.fresh
    }

    pub fn watery(&self) -> &[f32; RANDOM_COUNT] {
        &self.watery
    }
}

/// `LightEffect`s whose light map changes over time. `Render.dll`'s effect
/// table (HP1 `0x10b38110`) flags the spatial functions that read the time
/// (Searchlight, SlowWave, FastWave, CloudCast, Shock, Disco, Interference,
/// Rotor) and the per-texel wavers (TorchWaver, FireWaver, WateryShimmer).
pub fn effect_is_animated(effect: u8) -> bool {
    matches!(effect, 1..=7 | 9 | 10 | 16 | 18)
}

/// Whether a lit light changes over time: `Render.dll`'s `AddLight` (HP1
/// `R:22114-22128`) rebuilds a static light every frame unless its
/// `LightType` is `LT_Steady` and its effect is not animated.
pub fn light_is_animated(light: &LightActor) -> bool {
    light.light_type != 0 && (light.light_type != 1 || effect_is_animated(light.effect))
}

/// The time and random state lights are animated with this frame.
#[derive(Clone, Debug, Default)]
pub struct LightAnimation {
    /// `Level.TimeSeconds`.
    pub time_seconds: f32,
    pub randoms: LightRandoms,
    /// `LT_Strobe`'s shared state: the time it last toggled at and whether
    /// it is dark (`0x10b5f724`, `0x10b5f728`).
    strobe_time: f32,
    strobe_dark: bool,
}

impl LightAnimation {
    /// Advances to `time_seconds` and refreshes the random tables, as the
    /// light manager does before each frame's lighting. `LT_Strobe`'s shared
    /// state toggles here: `Render.dll` toggles it on the first strobe light
    /// it lights at a new `TimeSeconds`.
    pub fn tick(&mut self, time_seconds: f32) {
        if self.strobe_time != time_seconds {
            self.strobe_time = time_seconds;
            self.strobe_dark = !self.strobe_dark;
        }
        self.time_seconds = time_seconds;
        self.randoms.tick(time_seconds);
    }

    /// `URender::GlobalLighting`'s brightness: `LightBrightness / 255`
    /// scaled by the `LightType` function (jump table HP1 `0x10b38288`) and
    /// clamped to 0..1. `flicker_index` selects `LT_Flicker`'s random entry;
    /// `Render.dll` takes the low byte of the actor's address.
    ///
    /// `LT_TexturePaletteOnce` and `LT_TexturePaletteLoop` read the `Skin`
    /// texture's palette and are not modelled; no shipped map places one.
    pub fn brightness(&self, light: &LightActor, flicker_index: usize) -> f32 {
        let mut brightness = f32::from(light.brightness) * (1.0 / 255.0);
        let time = f64::from(self.time_seconds) * 2_293_760.0;
        let phase = f64::from(u32::from(light.phase) << 8);
        match light.light_type {
            0 => brightness = 0.0,
            // LT_Pulse (`0x10b06390`): rounded through a float.
            2 => {
                let period = f64::from(light.period.max(1));
                let angle = fistp(f64::from((time / period + phase) as f32));
                brightness *= sin_table(angle) * 0.39 + 0.6;
            }
            // LT_Blink (`0x10b06410`).
            3 => {
                let period = f64::from(light.period) + 1.0;
                if fistp(f64::from((time / period + phase) as f32)) & 1 != 0 {
                    brightness = 0.0;
                }
            }
            // LT_Flicker (`0x10b06470`).
            4 => {
                let random = self.randoms.fresh[flicker_index & 0xff];
                if random < 0.5 {
                    brightness = 0.0;
                } else {
                    brightness *= random;
                }
            }
            // LT_Strobe (`0x10b064b0`): one toggle per new TimeSeconds,
            // shared by every strobe light.
            5 => {
                if self.strobe_dark {
                    brightness = 0.0;
                }
            }
            // LT_SubtlePulse (`0x10b06510`): truncated without a float
            // round trip.
            7 => {
                let period = f64::from(light.period.max(1));
                let angle = ftol(time / period + phase);
                brightness *= sin_table(angle) * 0.09 + 0.9;
            }
            _ => {}
        }
        brightness.clamp(0.0, 1.0)
    }

    /// The per-texel factor the light map merge applies for a waver effect
    /// (HP1 `0x10b03430`). `texel` counts the light's texels.
    pub fn waver(&self, effect: u8, texel: usize) -> f32 {
        let index = texel & 0xff;
        match effect {
            1 => self.randoms.fresh[index] * 0.05 + 0.95,
            2 => self.randoms.fresh[index] * 0.2 + 0.8,
            3 => self.randoms.watery[index] * 0.4 + 0.6,
            _ => 1.0,
        }
    }

    /// The time term of `LE_SlowWave`, `LE_FastWave` and `LE_Interference`
    /// (HP1 `0x10b04393..0x10b043d8`): `trunc(TimeSeconds * 2^20 /
    /// LightPeriod)`, zero for a zero period, plus `LightPhase * 256`.
    pub fn wave_offset(&self, light: &LightActor) -> i32 {
        let base = if light.period == 0 {
            0
        } else {
            ftol(f64::from(self.time_seconds) * 1_048_576.0 / f64::from(light.period))
        };
        base.wrapping_add(i32::from(light.phase) << 8)
    }
}

/// `LE_SlowWave` (`0x10b04360`, scale 1024) and `LE_FastWave` (`0x10b04700`,
/// scale 512): `0.7 + 0.3 * sin(distance * scale - offset)` in 65536-unit
/// turns.
pub(crate) fn wave_factor(distance: f32, scale: f32, offset: i32) -> f32 {
    let angle = fistp(f64::from(distance * scale)).wrapping_sub(offset);
    sin_table(angle) * 0.3 + 0.7
}

/// `LE_Interference` (`0x10b05330`): `(cos(atan2(|xy|, z) * 11 + offset) +
/// 1) / 2` of the light-to-texel offset.
pub(crate) fn interference_factor(offset: glam::Vec3, wave_offset: i32) -> f32 {
    let planar = (offset.x * offset.x + offset.y * offset.y).sqrt();
    let angle = f64::from(planar.atan2(offset.z)) * 11.0 + f64::from(wave_offset) * 9.587_38e-5;
    let units = fistp(f64::from((angle * 65_536.0 * 0.159_154_94) as f32));
    (sin_table(units.wrapping_add(0x4000)) + 1.0) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(light_type: u8, period: u8, phase: u8) -> LightActor {
        LightActor {
            light_type,
            brightness: 255,
            period,
            phase,
            ..LightActor::default()
        }
    }

    #[test]
    fn pulse_swings_between_its_native_bounds() {
        let mut animation = LightAnimation::default();
        let pulse = light(2, 32, 0);
        let mut seen = Vec::new();
        for step in 0..200 {
            animation.tick(step as f32 * 0.01);
            seen.push(animation.brightness(&pulse, 0));
        }
        let minimum = seen.iter().copied().fold(f32::MAX, f32::min);
        let maximum = seen.iter().copied().fold(f32::MIN, f32::max);
        assert!(minimum >= 0.21 - 0.001 && minimum < 0.3, "{minimum}");
        assert!(maximum <= 0.99 + 0.001 && maximum > 0.9, "{maximum}");
        // At time zero and phase zero the sine is zero.
        animation.tick(0.0);
        assert!((animation.brightness(&pulse, 0) - 0.6).abs() < 0.000_001);
    }

    #[test]
    fn subtle_pulse_stays_near_full_brightness() {
        let mut animation = LightAnimation::default();
        let subtle = light(7, 16, 64);
        for step in 0..100 {
            animation.tick(step as f32 * 0.013);
            let brightness = animation.brightness(&subtle, 0);
            assert!((0.81 - 0.001..=0.99 + 0.001).contains(&brightness));
        }
    }

    #[test]
    fn flicker_is_dark_below_one_half_and_scaled_above() {
        let mut animation = LightAnimation::default();
        animation.tick(1.0);
        let flicker = light(4, 0, 0);
        for index in 0..256 {
            let random = animation.randoms.fresh()[index];
            let brightness = animation.brightness(&flicker, index);
            if random < 0.5 {
                assert_eq!(brightness, 0.0);
            } else {
                assert_eq!(brightness, random);
            }
        }
    }

    #[test]
    fn strobe_toggles_once_per_new_time() {
        let mut animation = LightAnimation::default();
        let strobe = light(5, 0, 0);
        animation.tick(0.5);
        let first = animation.brightness(&strobe, 0);
        assert_eq!(animation.brightness(&strobe, 0), first);
        animation.tick(0.6);
        assert_ne!(animation.brightness(&strobe, 0), first);
    }

    #[test]
    fn steady_lights_keep_their_brightness_and_off_lights_are_dark() {
        let mut animation = LightAnimation::default();
        animation.tick(3.0);
        let mut steady = light(1, 0, 0);
        steady.brightness = 51;
        assert!((animation.brightness(&steady, 0) - 0.2).abs() < 0.000_001);
        assert_eq!(animation.brightness(&light(0, 0, 0), 0), 0.0);
    }

    #[test]
    fn watery_table_drifts_without_jumping() {
        let mut randoms = LightRandoms::default();
        randoms.tick(1.0);
        let before = *randoms.watery();
        randoms.tick(1.0 + 1.0 / 35.0);
        let after = *randoms.watery();
        // One tick moves each drifting entry by a sixteenth of its gap.
        for (before, after) in before.iter().zip(after) {
            assert!((after - before).abs() <= 1.0 / 16.0 + 0.000_001);
            assert!((0.0..=1.0).contains(&after));
        }
    }

    #[test]
    fn wave_offset_is_zero_for_a_zero_period() {
        let mut animation = LightAnimation::default();
        animation.tick(12.0);
        assert_eq!(animation.wave_offset(&light(1, 0, 2)), 512);
        assert_eq!(animation.wave_offset(&light(1, 64, 0)), 12 * 16_384);
    }

    #[test]
    fn waves_stay_within_their_native_range() {
        for distance in [0.0, 13.5, 100.0, 250.0] {
            for offset in [0, 1000, -7000] {
                let factor = wave_factor(distance, 1024.0, offset);
                assert!((0.4 - 0.000_1..=1.0 + 0.000_1).contains(&factor));
            }
        }
        let factor = interference_factor(glam::Vec3::new(10.0, 0.0, 10.0), 0);
        assert!((0.0..=1.0).contains(&factor));
    }

    #[test]
    fn animated_lights_follow_render_dll_flags() {
        assert!(!light_is_animated(&light(1, 0, 0)));
        assert!(light_is_animated(&light(7, 0, 0)));
        assert!(!light_is_animated(&light(0, 0, 0)));
        let mut wave = light(1, 0, 0);
        wave.effect = 5;
        assert!(light_is_animated(&wave));
        wave.effect = 13;
        assert!(!light_is_animated(&wave));
    }
}
