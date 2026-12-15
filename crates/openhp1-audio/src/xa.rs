//! The "XA" ADPCM codec HP2 uses for most `Sound` exports.
//!
//! Traced from HP2's `Core.dll`: each 15-byte frame holds 28 mono 16-bit
//! samples. The frame's first byte selects a predictor pair with its high
//! nibble and a shift of its low nibble plus 8. Each of the remaining 14 bytes
//! yields two samples, high nibble first. The decoder keeps its two-sample
//! history across frames, starting from zero, and the caller keeps only the
//! sample count the `Sound` header states.

const FRAME_BYTES: usize = 15;
pub(crate) const FRAME_SAMPLES: usize = 28;

/// `Core.dll`'s predictor pairs, applied to the most recent and the previous
/// sample respectively.
const PREDICTORS: [(i32, i32); 4] = [(0, 0), (240, 0), (460, -208), (392, -220)];

/// Decodes `samples` mono samples from XA `data`, stopping early if the data
/// runs out.
pub fn decode_xa(data: &[u8], samples: usize) -> Vec<i16> {
    let mut output = Vec::with_capacity(samples.min(data.len() / FRAME_BYTES * FRAME_SAMPLES));
    let (mut latest, mut previous) = (0_i32, 0_i32);
    for frame in data.chunks_exact(FRAME_BYTES) {
        if output.len() >= samples {
            break;
        }
        let header = frame[0];
        // A predictor index above 3 reads past Core.dll's four-entry table;
        // no shipped HP2 sound uses one.
        let (latest_weight, previous_weight) = PREDICTORS
            .get(usize::from(header >> 4))
            .copied()
            .unwrap_or_default();
        let shift = u32::from(header & 0x0f) + 8;
        for &byte in &frame[1..] {
            for nibble in [byte >> 4, byte & 0x0f] {
                let delta = ((u32::from(nibble) << 28) as i32) >> shift;
                let sample = ((delta + latest_weight * latest + previous_weight * previous) >> 8)
                    .clamp(i32::from(i16::MIN), i32::from(i16::MAX));
                previous = latest;
                latest = sample;
                output.push(sample as i16);
            }
        }
    }
    output.truncate(samples);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_nibbles_with_shift_and_no_prediction() {
        // Predictor 0, shift 8 + 12 = 20: a nibble n gives (n << 28 >> 20) >> 8,
        // which is n as a signed 4-bit value.
        let mut frame = [0_u8; FRAME_BYTES];
        frame[0] = 0x0c;
        frame[1] = 0x17; // 1, 7
        frame[2] = 0x8f; // -8, -1
        let decoded = decode_xa(&frame, FRAME_SAMPLES);
        assert_eq!(decoded.len(), FRAME_SAMPLES);
        assert_eq!(&decoded[..4], &[1, 7, -8, -1]);
        assert!(decoded[4..].iter().all(|&sample| sample == 0));
    }

    #[test]
    fn predicts_from_history_carried_across_frames() {
        // Frame 1: predictor 0, shift 8 + 0 = 8, so a nibble n gives n << 12.
        let mut data = vec![0_u8; FRAME_BYTES * 2];
        data[0] = 0x00;
        data[FRAME_BYTES - 1] = 0x01; // last two samples: 0, 4096
        // Frame 2: predictor 1 (240, 0) with zero nibbles decays the history.
        data[FRAME_BYTES] = 0x10;
        let decoded = decode_xa(&data, FRAME_SAMPLES * 2);
        assert_eq!(decoded[FRAME_SAMPLES - 1], 4096);
        // (4096 * 240) >> 8, then (3840 * 240) >> 8.
        assert_eq!(decoded[FRAME_SAMPLES], 3840);
        assert_eq!(decoded[FRAME_SAMPLES + 1], 3600);
    }

    #[test]
    fn clamps_to_sixteen_bits_and_truncates_to_the_sample_count() {
        // Predictor 2 (460, -208) on a large positive step overflows upward.
        let mut data = vec![0_u8; FRAME_BYTES];
        data[0] = 0x20;
        data[1] = 0x77;
        data[2] = 0x77;
        let decoded = decode_xa(&data, 5);
        assert_eq!(decoded.len(), 5);
        assert_eq!(decoded[0], 7 << 12);
        assert_eq!(decoded[1], i16::MAX);
    }
}
