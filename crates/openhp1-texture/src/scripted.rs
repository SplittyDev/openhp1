//! `ScriptedTexture`: a texture that copies its source image every tick and
//! lets script draw over it (HP2 `Engine.dll`).

use openhp1_package::ObjectReference;

use crate::{Color, Error, MipLevel, Palette, Result};

/// Fixed-point scale `DrawTile` steps texels with (`0x10482e48`, 2^19).
const TILE_FIXED_ONE: f32 = 524_288.0;
const TILE_FIXED_SHIFT: u32 = 19;

/// The `ScriptedTexture` properties the engine reads. `NotifyActor` is set by
/// script at runtime and lives with the runtime's object state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptedTexture {
    pub source_texture: ObjectReference,
}

impl ScriptedTexture {
    /// The image `UScriptedTexture::PostLoad` (HP2 `0x10426570`) builds from
    /// `SourceTexture`'s first mip, which `Tick` (`0x10426780`) copies over the
    /// texture before every `RenderTexture` event. Each destination texel
    /// `(x, y)` reads source texel `(x >> dU, y >> dV)`, where `dU` and `dV`
    /// are the destination's `UBits`/`VBits` minus the source's. The shifts
    /// are x86 `sar` with a five-bit count, as in the original.
    pub fn source_pixels(destination: &MipLevel, source: &MipLevel) -> Result<Vec<u8>> {
        let shift_u = shift_count(destination.width_bits, source.width_bits);
        let shift_v = shift_count(destination.height_bits, source.height_bits);
        let row_shift = u32::from(source.width_bits) & 31;
        let width = usize::try_from(destination.width).map_err(|_| dimensions(destination))?;
        let height = usize::try_from(destination.height).map_err(|_| dimensions(destination))?;
        let mut pixels = Vec::with_capacity(
            width
                .checked_mul(height)
                .ok_or_else(|| dimensions(destination))?,
        );
        for y in 0..height {
            let row = i32::try_from(y).map_err(|_| dimensions(destination))?;
            let row = (row >> shift_v).wrapping_shl(row_shift);
            for x in 0..width {
                let column = i32::try_from(x).map_err(|_| dimensions(destination))?;
                let index = row.wrapping_add(column >> shift_u);
                let pixel = usize::try_from(index)
                    .ok()
                    .and_then(|index| source.indices.get(index))
                    .ok_or(Error::InvalidScriptedSource {
                        index,
                        actual: source.indices.len(),
                    })?;
                pixels.push(*pixel);
            }
        }
        Ok(pixels)
    }
}

fn shift_count(destination_bits: u8, source_bits: u8) -> u32 {
    (i32::from(destination_bits) - i32::from(source_bits)) as u32 & 31
}

fn dimensions(mip: &MipLevel) -> Error {
    Error::InvalidMipDimensions {
        width: mip.width,
        height: mip.height,
    }
}

impl Palette {
    /// `UPalette::BestMatch` (HP2 `0x10432730`): the index from `first`
    /// through 255 nearest `color` by `4*dR^2 + 8*dG^2 + dB^2`. A candidate
    /// whose `dG^2` alone reaches an eighth of the best distance so far
    /// (rounded up) is skipped, and ties keep the earlier index.
    pub fn best_match(&self, color: Color, first: usize) -> u8 {
        let square = |left: u8, right: u8| {
            let difference = i32::from(left) - i32::from(right);
            difference * difference
        };
        let mut best_index = first;
        let mut best_distance = i32::MAX;
        let mut bound = i32::MAX;
        for (index, candidate) in self.colors.iter().enumerate().take(256).skip(first) {
            let green = square(candidate.green, color.green);
            if green >= bound {
                continue;
            }
            let distance = 4 * (square(candidate.red, color.red) + 2 * green)
                + square(candidate.blue, color.blue);
            if distance < best_distance {
                best_index = index;
                best_distance = distance;
                bound = (distance + 7) >> 3;
            }
        }
        best_index as u8
    }
}

/// One `UScriptedTexture::DrawTile` rectangle: destination `x, y, xl, yl` and
/// source `u, v, ul, vl`, all in texels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScriptedTile {
    pub x: f32,
    pub y: f32,
    pub xl: f32,
    pub yl: f32,
    pub u: f32,
    pub v: f32,
    pub ul: f32,
    pub vl: f32,
}

/// `UScriptedTexture::DrawTile` (HP2 `0x10426950`) with `bMasked` and
/// `bUseColor`, the form `DrawColoredText` draws glyphs with: every non-zero
/// source texel writes palette index `color`. The destination span runs from
/// the rounded tile start, clamped to `[0, size - 1]`, up to but excluding
/// the rounded tile end clamped to `size - 1`, so the last row and column of
/// the texture are never written. Source texels step in 2^19 fixed point and
/// wrap by the source's power-of-two size.
pub fn draw_masked_color_tile(
    destination: &mut MipLevel,
    source: &MipLevel,
    tile: ScriptedTile,
    color: u8,
) {
    let ScriptedTile {
        x,
        y,
        xl,
        yl,
        mut u,
        mut v,
        ul,
        vl,
    } = tile;
    let right = x + xl;
    let bottom = y + yl;
    let width = destination.width as f32;
    let height = destination.height as f32;
    // Each `fcomp` rejects when the left side is below the right or the
    // comparison is unordered.
    if !(right >= 0.0 && bottom >= 0.0 && width >= x && height >= y) {
        return;
    }
    let last_column = destination.width as i32 - 1;
    let last_row = destination.height as i32 - 1;
    let x0 = fistp(x).max(0).min(last_column);
    let step_u = ul / xl;
    u += (x0 as f32 - x) * step_u;
    let x1 = fistp(right).min(last_column);
    let y0 = fistp(y).max(0).min(last_row);
    let step_v = vl / yl;
    v += (y0 as f32 - y) * step_v;
    let y1 = fistp(bottom).min(last_row);
    if y0 >= y1 {
        return;
    }
    let source_mask_u = source.width as i32 - 1;
    let source_mask_v = source.height as i32 - 1;
    let fixed_du = fistp(step_u * TILE_FIXED_ONE);
    let start_u = fistp(u * TILE_FIXED_ONE).wrapping_sub(fixed_du);
    let fixed_dv = fistp(step_v * TILE_FIXED_ONE);
    let mut fixed_v = fistp(v * TILE_FIXED_ONE).wrapping_sub(fixed_dv);
    let destination_width = destination.width as i32;
    let source_width = source.width as i32;
    for row in y0..y1 {
        fixed_v = fixed_v.wrapping_add(fixed_dv);
        let source_row = ((fixed_v >> TILE_FIXED_SHIFT) & source_mask_v).wrapping_mul(source_width);
        let destination_row = row.wrapping_mul(destination_width);
        let mut fixed_u = start_u;
        for column in x0..x1 {
            fixed_u = fixed_u.wrapping_add(fixed_du);
            let texel = source_row.wrapping_add((fixed_u >> TILE_FIXED_SHIFT) & source_mask_u);
            let opaque = usize::try_from(texel)
                .ok()
                .and_then(|texel| source.indices.get(texel))
                .is_some_and(|&index| index != 0);
            if opaque
                && let Some(pixel) = usize::try_from(destination_row + column)
                    .ok()
                    .and_then(|pixel| destination.indices.get_mut(pixel))
            {
                *pixel = color;
            }
        }
    }
}

/// x87 `fistp` under the default round-to-nearest-even mode; NaN and values
/// outside `i32` give the integer indefinite `0x80000000`.
fn fistp(value: f32) -> i32 {
    let rounded = value.round_ties_even();
    if rounded.is_finite() && rounded >= i32::MIN as f32 && rounded < 2_147_483_648.0 {
        rounded as i32
    } else {
        i32::MIN
    }
}

#[cfg(test)]
mod tests {
    use super::{ScriptedTexture, ScriptedTile, draw_masked_color_tile};
    use crate::{Color, MipLevel, Palette};

    fn mip(width: u32, height: u32, indices: Vec<u8>) -> MipLevel {
        MipLevel {
            width,
            height,
            width_bits: width.ilog2() as u8,
            height_bits: height.ilog2() as u8,
            indices,
        }
    }

    fn color(red: u8, green: u8, blue: u8) -> Color {
        Color {
            red,
            green,
            blue,
            alpha: 0,
        }
    }

    #[test]
    fn source_pixels_copy_same_size_sources() {
        let source = mip(4, 2, (0..8).collect());
        let destination = mip(4, 2, vec![0; 8]);
        assert_eq!(
            ScriptedTexture::source_pixels(&destination, &source).unwrap(),
            (0..8).collect::<Vec<u8>>()
        );
    }

    #[test]
    fn source_pixels_repeat_texels_of_smaller_sources() {
        let source = mip(2, 2, vec![1, 2, 3, 4]);
        let destination = mip(4, 2, vec![0; 8]);
        assert_eq!(
            ScriptedTexture::source_pixels(&destination, &source).unwrap(),
            vec![1, 1, 2, 2, 3, 3, 4, 4]
        );
    }

    #[test]
    fn best_match_weights_green_over_red_over_blue() {
        let palette = Palette {
            colors: vec![
                color(0, 0, 0),
                color(10, 0, 0),
                color(0, 10, 0),
                color(0, 0, 10),
            ],
        };
        // A pure blue offset of 10 costs 100, red 400, green 800.
        assert_eq!(palette.best_match(color(10, 10, 10), 0), 2);
        assert_eq!(palette.best_match(color(0, 0, 9), 0), 3);
        assert_eq!(palette.best_match(color(0, 0, 0), 1), 3);
    }

    #[test]
    fn best_match_keeps_the_earlier_of_equal_candidates() {
        let palette = Palette {
            colors: vec![color(5, 5, 5), color(5, 5, 5)],
        };
        assert_eq!(palette.best_match(color(5, 5, 5), 0), 0);
    }

    #[test]
    fn masked_color_tile_writes_opaque_texels_and_skips_the_last_row_and_column() {
        let glyph = mip(2, 2, vec![1, 0, 0, 1]);
        let mut destination = mip(4, 4, vec![9; 16]);
        draw_masked_color_tile(
            &mut destination,
            &glyph,
            ScriptedTile {
                x: 1.0,
                y: 1.0,
                xl: 2.0,
                yl: 2.0,
                u: 0.0,
                v: 0.0,
                ul: 2.0,
                vl: 2.0,
            },
            7,
        );
        #[rustfmt::skip]
        let expected = vec![
            9, 9, 9, 9,
            9, 7, 9, 9,
            9, 9, 7, 9,
            9, 9, 9, 9,
        ];
        assert_eq!(destination.indices, expected);

        let mut edge = mip(4, 4, vec![9; 16]);
        draw_masked_color_tile(
            &mut edge,
            &mip(2, 2, vec![1; 4]),
            ScriptedTile {
                x: 2.0,
                y: 2.0,
                xl: 2.0,
                yl: 2.0,
                u: 0.0,
                v: 0.0,
                ul: 2.0,
                vl: 2.0,
            },
            7,
        );
        assert_eq!(edge.indices[10], 7);
        assert!(edge.indices[11] == 9 && edge.indices[14] == 9 && edge.indices[15] == 9);
    }

    #[test]
    fn masked_color_tile_rejects_tiles_outside_the_texture() {
        let mut destination = mip(4, 4, vec![9; 16]);
        let tile = ScriptedTile {
            x: -3.0,
            y: 0.0,
            xl: 2.0,
            yl: 2.0,
            u: 0.0,
            v: 0.0,
            ul: 2.0,
            vl: 2.0,
        };
        draw_masked_color_tile(&mut destination, &mip(2, 2, vec![1; 4]), tile, 7);
        draw_masked_color_tile(
            &mut destination,
            &mip(2, 2, vec![1; 4]),
            ScriptedTile { x: 5.0, ..tile },
            7,
        );
        assert_eq!(destination.indices, vec![9; 16]);
    }
}
