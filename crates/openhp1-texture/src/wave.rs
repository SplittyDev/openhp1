//! `UWaveTexture` (HP2 `Fire.dll`): the native `UWaterTexture` byte
//! simulation drawn through a lighting table.
//!
//! The water field is `USize * VSize / 2` bytes, which `UWaterTexture::PostLoad`
//! (`0x10508af0`) fills with `0x80`. Each of its `VSize / 2` rows holds two
//! `USize / 2` cell fields side by side, A then B. `CalculateWater`
//! (`0x105059f0`) increments a byte counter and runs the self-modifying kernel
//! at `0x10516dd0` when it is odd and `0x10516560` when it is even. The odd
//! kernel rewrites B from A, the even kernel A from B, and both write every
//! output texel as 2x2 blocks from the field they read. The kernel behavior
//! here was checked byte for byte against the shipped code run on synthetic
//! fields.

use crate::{
    Error, FireRng, Palette, Result, WaterDrop,
    fire::{fire_rng, texture_tick_due},
    texture::rgba,
};

/// `DROP_RandomMover`, the only drop type the shipped Wave texture uses.
const DROP_RANDOM_MOVER: u8 = 4;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaveTexture {
    pub drops: Vec<WaterDrop>,
    /// `UWaterTexture::WaveAmp` (`+0xd9`).
    pub wave_amp: u8,
    /// `UWaveTexture::BumpMapLight` (`+0x12f8`).
    pub bump_map_light: u8,
    /// `UWaveTexture::BumpMapAngle` (`+0x12f9`).
    pub bump_map_angle: u8,
    /// `UWaveTexture::PhongRange` (`+0x12fa`).
    pub phong_range: u8,
    /// `UWaveTexture::PhongSize` (`+0x12fb`).
    pub phong_size: u8,
}

#[derive(Clone, Debug)]
pub struct WaveAnimation {
    width: usize,
    height: usize,
    field: Vec<u8>,
    light: Box<[u8; 1024]>,
    indices: Vec<u8>,
    drops: Vec<WaterDrop>,
    counter: u8,
    prime_count: u8,
    prime_current: u8,
    accumulator: f32,
    min_frame_rate: f32,
    max_frame_rate: f32,
}

impl WaveTexture {
    /// Starts the simulation for a `width` x `height` texture whose first
    /// mip holds `indices`.
    pub fn animate(
        &self,
        width: u32,
        height: u32,
        indices: &[u8],
        prime_count: u8,
        min_frame_rate: f32,
        max_frame_rate: f32,
    ) -> Result<WaveAnimation> {
        // UFractalTexture::Init asserts power-of-two sizes.
        if width == 0 || height == 0 || !width.is_power_of_two() || !height.is_power_of_two() {
            return Err(Error::InvalidWaterDimensions { width, height });
        }
        let (width, height) = (width as usize, height as usize);
        if indices.len() != width * height {
            return Err(Error::InvalidWaterSourceLength {
                width: width as u32,
                height: height as u32,
                actual: indices.len(),
            });
        }
        let field_len = width * height / 2;
        for (index, drop) in self.drops.iter().enumerate() {
            if drop.kind != DROP_RANDOM_MOVER {
                return Err(Error::UnsupportedWaterDropType(drop.kind));
            }
            // The native drop writes at (Y << UBits) + X and USize / 2 past
            // it before masking the position, so an authored position
            // outside the field would write outside the native buffer.
            if drop_offset(width, drop) + width / 2 >= field_len {
                return Err(Error::InvalidWaveDropPosition {
                    index,
                    x: drop.x,
                    y: drop.y,
                    width: width as u32,
                    height: height as u32,
                });
            }
        }
        Ok(WaveAnimation {
            width,
            height,
            field: vec![0x80; field_len],
            light: Box::new(wave_light_table(self)),
            indices: indices.to_vec(),
            drops: self.drops.clone(),
            counter: 0,
            prime_count,
            prime_current: 0,
            accumulator: 0.0,
            min_frame_rate,
            max_frame_rate,
        })
    }
}

impl WaveAnimation {
    /// `UTexture::Tick`, drawing random drops from Fire's process-wide
    /// random table.
    pub fn tick(&mut self, delta_time: f32) -> bool {
        self.tick_with_rng(delta_time, &mut fire_rng().lock().unwrap())
    }

    pub fn tick_with_rng(&mut self, delta_time: f32, rng: &mut FireRng) -> bool {
        // UTexture::Prime (HP2 Engine.dll 0x10430370), which
        // UFractalTexture::Prime defers to while UClient::NoFractalAnim is
        // false, runs one ConstantTimeTick per remaining PrimeCount before
        // the texture is first used.
        let mut primed = false;
        while self.prime_current < self.prime_count {
            self.prime_current += 1;
            primed |= self.step(rng);
        }
        let due = texture_tick_due(
            &mut self.accumulator,
            delta_time,
            self.min_frame_rate,
            self.max_frame_rate,
        );
        (due && self.step(rng)) || primed
    }

    pub fn indices(&self) -> &[u8] {
        &self.indices
    }

    pub fn rgba(&self, palette: &Palette, masked: bool) -> Result<Vec<u8>> {
        rgba(&self.indices, palette, masked)
    }

    /// `UWaveTexture::ConstantTimeTick` (`0x10509470`).
    fn step(&mut self, rng: &mut FireRng) -> bool {
        if self.width <= 7 || self.height <= 7 {
            return false;
        }
        self.redraw_drops(rng);
        self.calculate_water();
        true
    }

    /// `UWaterTexture::WaterRedrawDrops` (`0x10506440`), case 4 at
    /// `0x1050658a`: the drop writes 0xb9 into field A and 0x47 into field B
    /// at its current cell, then moves by two random steps of -3..3 within
    /// the field (`UMask >> 1`, `VMask >> 1`).
    fn redraw_drops(&mut self, rng: &mut FireRng) {
        let x_mask = ((self.width - 1) >> 1) as u8;
        let y_mask = ((self.height - 1) >> 1) as u8;
        let half = self.width / 2;
        for drop in &mut self.drops {
            let offset = drop_offset(self.width, drop);
            let first = rng.next_u32() as u8;
            let second = rng.next_u32() as u8;
            drop.x = (second & 3).wrapping_sub(first & 3).wrapping_add(drop.x) & x_mask;
            let first = rng.next_u32() as u8;
            let second = rng.next_u32() as u8;
            drop.y = (second & 3).wrapping_sub(first & 3).wrapping_add(drop.y) & y_mask;
            self.field[offset] = 0xb9;
            self.field[offset + half] = 0x47;
        }
    }

    /// `UWaterTexture::CalculateWater` and its two kernels.
    fn calculate_water(&mut self) {
        self.counter = self.counter.wrapping_add(1);
        let odd = self.counter & 1 == 1;
        let (width, half_width, half_height) = (self.width, self.width / 2, self.height / 2);
        let (source, target) = if odd {
            (0, half_width)
        } else {
            (half_width, 0)
        };
        let field = &self.field;
        let cell = |row: usize, column: usize, base: usize| -> i32 {
            i32::from(field[(row % half_height) * width + base + column % half_width])
        };
        // G is the source field's horizontal gradient at a cell and V the
        // arithmetic half of two vertically adjacent gradients.
        let gradient = |row: usize, column: usize| -> i32 {
            cell(row, column + 1, source) - cell(row, column + half_width - 1, source)
        };
        let vertical = |row: usize, column: usize| -> i32 {
            (gradient(row, column) + gradient(row + 1, column)) >> 1
        };
        let light = |index: i32| self.light[(0x200 + index) as usize];
        let mut put = |y: usize, x: usize, pair: [u8; 2]| {
            self.indices[y * width + x..y * width + x + 2].copy_from_slice(&pair);
        };
        for row in 0..half_height {
            for column in 0..half_width {
                let left = column + half_width - 1;
                let x = column * 2;
                if odd {
                    // B sits half a cell below and right of A.
                    let below = (row + 1) % half_height;
                    let (g_left, g) = (gradient(below, left), gradient(below, column));
                    let (v_left, v) = (vertical(row, left), vertical(row, column));
                    put(
                        (row * 2 + 1) % self.height,
                        x,
                        [light(g_left + g), light(2 * g)],
                    );
                    put(row * 2, x, [light(v_left + v), light(2 * v)]);
                } else {
                    let (g_left, g) = (gradient(row, left), gradient(row, column));
                    let (v_left, v) = (vertical(row, left), vertical(row, column));
                    put(row * 2, x, [light(2 * g_left), light(g_left + g)]);
                    put(row * 2 + 1, x, [light(2 * v_left), light(v_left + v)]);
                }
            }
        }
        let mut updated = self.field.clone();
        for row in 0..half_height {
            for column in 0..half_width {
                let sum = if odd {
                    cell(row, column, 0)
                        + cell(row, column + 1, 0)
                        + cell(row + 1, column, 0)
                        + cell(row + 1, column + 1, 0)
                } else {
                    cell(row, column, half_width)
                        + cell(row, column + half_width - 1, half_width)
                        + cell(row + half_height - 1, column, half_width)
                        + cell(row + half_height - 1, column + half_width - 1, half_width)
                };
                let index = 0x200 + sum - 2 * cell(row, column, target);
                updated[row * width + target + column] = water_table(index as usize);
            }
        }
        self.field = updated;
    }
}

fn drop_offset(width: usize, drop: &WaterDrop) -> usize {
    usize::from(drop.y) * width + usize::from(drop.x)
}

/// The 1,536-byte table `UWaterTexture::UWaterTexture` (`0x105088a0`) builds
/// at `+0xcf0`; the kernels index it 0x200 past its start.
fn water_table(index: usize) -> u8 {
    let value = i32::from(index < 0x300) + index as i32 / 2 - 0x100;
    value.clamp(0, 0xff) as u8
}

/// `UWaveTexture::SetWaveLight` (`0x10509510`), which `PostLoad` runs. The x87
/// code keeps intermediates in extended precision; `f64` is used for them, and
/// the shipped `Detail.WaterDE2` table is the same in single precision.
fn wave_light_table(wave: &WaveTexture) -> [u8; 1024] {
    const ANGLE_SCALE: f32 = 0.012_319_972;
    const AMPLITUDE_SCALE: f32 = 0.003_921_569;
    const SLOPE_SCALE: f32 = 0.005_102_041;
    const QUARTER: f32 = 1.570_75;
    const HALF_PI: f32 = std::f32::consts::FRAC_PI_2;
    let light = (f64::from(wave.bump_map_light) * f64::from(ANGLE_SCALE)) as f32;
    let angle = (f64::from(wave.bump_map_angle) * f64::from(ANGLE_SCALE)) as f32;
    let amplitude = f64::from(wave.wave_amp) * f64::from(AMPLITUDE_SCALE);
    let phong_size = f64::from(wave.phong_size) * 0.001_953_125;
    let phong_range = i32::from(wave.phong_range);
    let mut table = [0; 1024];
    for (index, entry) in table.iter_mut().enumerate() {
        let slope = (512.0 - index as f64) * amplitude * f64::from(SLOPE_SCALE);
        let surface = slope * f64::from(QUARTER) / (slope.abs() + 1.0) + f64::from(HALF_PI);
        let stored = surface as f32;
        let mut value = (f64::from(256 - (phong_range >> 1)) * (surface - f64::from(light)).cos())
            .trunc() as i32;
        let distance = f64::from(stored) * 2.0 - f64::from(light) - f64::from(angle);
        if distance * distance < phong_size * phong_size {
            value += ((phong_size - distance.abs()) * f64::from(2 * phong_range) / phong_size)
                .trunc() as i32;
        }
        *entry = value.clamp(0, 0xff) as u8;
    }
    table
}

#[cfg(test)]
mod tests {
    use super::{WaveTexture, water_table};
    use crate::{FireRng, WaterDrop};

    fn wave(drops: Vec<WaterDrop>) -> WaveTexture {
        WaveTexture {
            drops,
            wave_amp: 35,
            bump_map_light: 46,
            bump_map_angle: 13,
            phong_range: 158,
            phong_size: 2,
        }
    }

    fn lcg(seed: u32, count: usize) -> Vec<u8> {
        let mut state = seed;
        (0..count)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (state >> 16) as u8
            })
            .collect()
    }

    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// Hashes of the field and output after each of four `CalculateWater`
    /// calls, taken by running HP2 `Fire.dll`'s kernel code on the same
    /// synthetic field and lighting table.
    #[test]
    fn calculate_water_matches_the_shipped_kernels() {
        const VECTORS: [(u32, u32, u32, [(u64, u64); 4]); 3] = [
            (
                16,
                16,
                1,
                [
                    (0x272f_a862_ba7e_71d6, 0x8175_1f30_f358_dea1),
                    (0x355c_49e1_2b25_9532, 0x89e9_f71e_c24e_5c5e),
                    (0x70f2_d9b0_0c73_5386, 0xb619_0c44_f4f9_d223),
                    (0x7014_c032_0f60_388e, 0x7de7_6898_acae_b4a8),
                ],
            ),
            (
                32,
                16,
                2,
                [
                    (0xdd24_4346_95be_b877, 0x864e_cb74_d1fb_fa7d),
                    (0xeacd_47a3_708f_6977, 0xee0a_0b36_a7da_cd7c),
                    (0x4794_6c26_180b_b263, 0xd77e_9c47_f189_811d),
                    (0x84a6_3644_dfeb_5225, 0xc70e_ed75_2dce_910e),
                ],
            ),
            (
                8,
                32,
                3,
                [
                    (0xff22_7bcc_a6ff_47f0, 0x5009_ac72_a361_469e),
                    (0x0044_5322_6bd9_b431, 0xcdd9_385a_0535_2ea6),
                    (0x9e6e_7e43_6ae2_6cd1, 0xba65_bc8c_04cb_3c30),
                    (0x10e3_efd4_33c9_038d, 0xe262_df84_9ff6_123a),
                ],
            ),
        ];
        for (width, height, seed, steps) in VECTORS {
            let size = (width * height) as usize;
            let mut animation = wave(Vec::new())
                .animate(width, height, &vec![0; size], 0, 0.0, 0.0)
                .unwrap();
            animation.field = lcg(seed, size / 2);
            animation.light.copy_from_slice(&lcg(seed + 100, 1024));
            for (step, expected) in steps.into_iter().enumerate() {
                animation.calculate_water();
                assert_eq!(
                    (fnv(&animation.field), fnv(&animation.indices)),
                    expected,
                    "{width}x{height} step {}",
                    step + 1
                );
            }
        }
    }

    /// Every 64th entry of `Detail.WaterDE2`'s table, from an independent
    /// single-precision transcription of `SetWaveLight`.
    #[test]
    fn wave_light_table_matches_the_transcribed_set_wave_light() {
        let table = super::wave_light_table(&wave(Vec::new()));
        let samples: Vec<u8> = table.iter().step_by(64).copied().collect();
        assert_eq!(
            samples,
            [
                26, 33, 41, 48, 57, 65, 74, 84, 95, 104, 113, 121, 127, 133, 138, 143
            ]
        );
    }

    #[test]
    fn first_tick_primes_prime_count_steps_before_the_cadence_step() {
        let mut animation = wave(Vec::new())
            .animate(16, 16, &[0; 256], 3, 0.0, 0.0)
            .unwrap();
        let mut rng = FireRng::new([0; 512], 0);
        assert!(animation.tick_with_rng(1.0, &mut rng));
        assert_eq!((animation.prime_current, animation.counter), (3, 4));
        assert!(animation.tick_with_rng(1.0, &mut rng));
        assert_eq!(animation.counter, 5);
    }

    #[test]
    fn water_table_matches_the_native_constructor() {
        assert_eq!(water_table(0), 0);
        assert_eq!(water_table(0x200), 1);
        assert_eq!(water_table(0x2ff), 0x80);
        assert_eq!(water_table(0x300), 0x80);
        assert_eq!(water_table(0x5ff), 0xff);
    }

    #[test]
    fn random_mover_writes_its_cell_then_moves_within_the_field() {
        let drop = WaterDrop {
            kind: 4,
            depth: 0xff,
            x: 3,
            y: 2,
            bytes: [0; 4],
        };
        let mut animation = wave(vec![drop])
            .animate(16, 16, &[0; 256], 0, 0.0, 0.0)
            .unwrap();
        let mut table = [0; 512];
        // Draws come from table[(index + 0x80) & 0xfc] for index 0, 4, 8, 12.
        table[0x80] = 3;
        table[0x84] = 0;
        table[0x88] = 0;
        table[0x8c] = 2;
        animation.redraw_drops(&mut FireRng::new(table, 0));

        assert_eq!(animation.field[2 * 16 + 3], 0xb9);
        assert_eq!(animation.field[2 * 16 + 8 + 3], 0x47);
        // x: (0 & 3) - (3 & 3) + 3 = 0; y: (2 & 3) - 0 + 2 = 4, masked by 7.
        assert_eq!((animation.drops[0].x, animation.drops[0].y), (0, 4));
    }

    /// The field, drops and random index after three calls of HP2
    /// `Fire.dll`'s `WaterRedrawDrops` on a 16x16 texture whose random table
    /// is `lcg(7, 512)`.
    #[test]
    fn random_movers_match_the_shipped_drop_routine() {
        let drops = [(3, 2), (7, 7), (0, 0)]
            .map(|(x, y)| WaterDrop {
                kind: 4,
                depth: 0xff,
                x,
                y,
                bytes: [0; 4],
            })
            .to_vec();
        let mut animation = wave(drops).animate(16, 16, &[0; 256], 0, 0.0, 0.0).unwrap();
        let mut rng = FireRng::new(lcg(7, 512).try_into().unwrap(), 0);
        for _ in 0..3 {
            animation.redraw_drops(&mut rng);
        }
        let mut expected = [0x80; 128];
        for (index, value) in [
            (0, 0xb9),
            (6, 0xb9),
            (7, 0xb9),
            (8, 0x47),
            (14, 0x47),
            (15, 0x47),
            (16, 0xb9),
            (24, 0x47),
            (35, 0xb9),
            (43, 0x47),
            (119, 0xb9),
            (127, 0x47),
        ] {
            expected[index] = value;
        }

        assert_eq!(animation.field, expected);
        assert_eq!(
            animation
                .drops
                .iter()
                .map(|drop| (drop.x, drop.y))
                .collect::<Vec<_>>(),
            [(1, 2), (0, 1), (6, 7)]
        );
        assert_eq!(rng.index, 144);
    }

    #[test]
    fn rejects_drop_types_the_wave_port_does_not_model() {
        let drop = WaterDrop {
            kind: 0,
            depth: 0,
            x: 0,
            y: 0,
            bytes: [0; 4],
        };
        assert!(
            wave(vec![drop])
                .animate(16, 16, &[0; 256], 0, 0.0, 0.0)
                .is_err()
        );
    }
}
