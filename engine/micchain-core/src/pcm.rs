//! Conversion between 32-bit float and the sample formats audio hardware takes
//! directly. Exclusive-mode streams have no Windows mixer to convert for them.
//! Nothing here allocates.

/// How one sample is stored in an endpoint buffer (little-endian).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleFormat {
    Float32,
    Int32,
    /// Signed 24-bit PCM in the upper three bytes of a 32-bit container.
    Int24In32,
    /// Three packed bytes.
    Int24,
    Int16,
}

impl SampleFormat {
    pub const fn bytes(self) -> usize {
        match self {
            Self::Float32 | Self::Int32 | Self::Int24In32 => 4,
            Self::Int24 => 3,
            Self::Int16 => 2,
        }
    }

    /// Reads samples until `bytes` or `out` ends.
    pub fn read(self, bytes: &[u8], out: &mut [f32]) {
        const INT32: f32 = 1.0 / 2_147_483_648.0;
        match self {
            Self::Float32 => {
                let count = out.len().min(bytes.len() / 4);
                #[cfg(target_endian = "little")]
                // SAFETY: copying raw bytes into initialized `f32` slice on little-endian.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr(),
                        out.as_mut_ptr().cast::<u8>(),
                        count * 4,
                    );
                }
                #[cfg(not(target_endian = "little"))]
                for (out, b) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
                    *out = f32::from_le_bytes(*b);
                }
            }
            Self::Int32 => {
                for (out, b) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
                    *out = i32::from_le_bytes(*b) as f32 * INT32;
                }
            }
            Self::Int24In32 => {
                for (out, b) in out.iter_mut().zip(bytes.as_chunks::<4>().0) {
                    *out = i32::from_le_bytes([0, b[1], b[2], b[3]]) as f32 * INT32;
                }
            }
            Self::Int24 => {
                for (out, b) in out.iter_mut().zip(bytes.as_chunks::<3>().0) {
                    *out = i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 * INT32;
                }
            }
            Self::Int16 => {
                const INT16: f32 = 1.0 / 32_768.0;
                for (out, b) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
                    *out = f32::from(i16::from_le_bytes(*b)) * INT16;
                }
            }
        }
    }

    /// Writes samples until either slice ends. Integer formats clip at full scale.
    pub fn write(self, samples: &[f32], out: &mut [u8]) {
        match self {
            Self::Float32 => {
                let count = samples.len().min(out.len() / 4);
                #[cfg(target_endian = "little")]
                // SAFETY: copying initialized `f32` bytes into `out` on little-endian.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        samples.as_ptr().cast::<u8>(),
                        out.as_mut_ptr(),
                        count * 4,
                    );
                }
                #[cfg(not(target_endian = "little"))]
                for (sample, b) in samples.iter().zip(out.as_chunks_mut::<4>().0) {
                    *b = sample.to_le_bytes();
                }
            }
            Self::Int32 => {
                for (sample, b) in samples.iter().zip(out.as_chunks_mut::<4>().0) {
                    *b = quantize(*sample, 2_147_483_648.0).to_le_bytes();
                }
            }
            Self::Int24In32 => {
                for (sample, b) in samples.iter().zip(out.as_chunks_mut::<4>().0) {
                    *b = (quantize(*sample, 8_388_608.0) << 8).to_le_bytes();
                }
            }
            Self::Int24 => {
                for (sample, b) in samples.iter().zip(out.as_chunks_mut::<3>().0) {
                    let [low, middle, high, _] = quantize(*sample, 8_388_608.0).to_le_bytes();
                    *b = [low, middle, high];
                }
            }
            Self::Int16 => {
                for (sample, b) in samples.iter().zip(out.as_chunks_mut::<2>().0) {
                    *b = (quantize(*sample, 32_768.0) as i16).to_le_bytes();
                }
            }
        }
    }
}

/// `full` is one more than the largest value, as in two's complement.
/// Branchless/libm-free rounding avoids `libm::round` calls per sample.
#[inline(always)]
fn quantize(sample: f32, full: f64) -> i32 {
    let scaled = (f64::from(sample) * full).clamp(-full, full - 1.0);
    // Round half away from zero without calling libm `round()`.
    (scaled + 0.5f64.copysign(scaled)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_round_trips_within_its_own_resolution_and_clips() {
        let input = [0.0f32, 0.5, -0.5, 0.123_456, -0.999, 1.0, -1.0, 1.5, -1.5];
        for (format, step) in [
            (SampleFormat::Int32, 1.2e-7),
            (SampleFormat::Int24In32, 2.4e-7),
            (SampleFormat::Int24, 2.4e-7),
            (SampleFormat::Int16, 3.1e-5),
        ] {
            let mut bytes = vec![0u8; input.len() * format.bytes()];
            format.write(&input, &mut bytes);
            let mut back = [9.0f32; 9];
            format.read(&bytes, &mut back);
            for (sample, back) in input.iter().zip(back) {
                let expected = sample.clamp(-1.0, 1.0);
                assert!(
                    (back - expected).abs() <= step,
                    "{format:?}: {sample} -> {back}"
                );
            }
        }
        let mut bytes = [0u8; 36];
        SampleFormat::Float32.write(&input, &mut bytes);
        let mut back = [0.0f32; 9];
        SampleFormat::Float32.read(&bytes, &mut back);
        assert_eq!(back, input, "float is exact and is not clipped");
    }

    #[test]
    fn packed_24_bit_samples_keep_their_sign_and_byte_order() {
        let mut bytes = [0u8; 6];
        SampleFormat::Int24.write(&[-1.0, 0.5], &mut bytes);
        assert_eq!(bytes, [0x00, 0x00, 0x80, 0x00, 0x00, 0x40]);
    }
}
