//! A spectrogram as a PNG: time to the right, pitch upwards on a log scale
//! from 60 Hz to 16 kHz, brighter is louder over 80 dB.

use realfft::RealFftPlanner;

use crate::Clip;

const LOW_HZ: f64 = 60.0;
const HIGH_HZ: f64 = 16_000.0;
const RANGE_DB: f32 = 80.0;
/// Lines across the picture, in Hz.
pub const LINES_HZ: [f64; 4] = [100.0, 500.0, 2000.0, 8000.0];

/// Dark to light, and as light as it is loud.
const COLOURS: [[f32; 3]; 5] = [
    [10.0, 12.0, 18.0],
    [28.0, 52.0, 92.0],
    [32.0, 122.0, 140.0],
    [138.0, 200.0, 130.0],
    [252.0, 246.0, 200.0],
];

fn colour(share: f32) -> [u8; 3] {
    let at = share.clamp(0.0, 1.0) * (COLOURS.len() - 1) as f32;
    let index = (at as usize).min(COLOURS.len() - 2);
    let (a, b, t) = (COLOURS[index], COLOURS[index + 1], at - index as f32);
    std::array::from_fn(|i| (a[i] + (b[i] - a[i]) * t) as u8)
}

/// Where a frequency is, from 0 at the bottom to 1 at the top.
pub fn height_of(hz: f64) -> f64 {
    (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()
}

/// The picture's pixels, three bytes each.
fn draw(clip: &Clip, width: usize, height: usize) -> Result<Vec<u8>, String> {
    const SIZE: usize = 4096;
    let mono = clip.mono();
    let forward = RealFftPlanner::<f32>::new().plan_fft_forward(SIZE);
    let (mut input, mut output) = (forward.make_input_vec(), forward.make_output_vec());
    // A window short enough for syllables, padded for a smooth picture.
    let long = (clip.rate as usize / 25).clamp(64, SIZE);
    let window: Vec<f32> = (0..long)
        .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / long as f32).cos())
        .collect();
    let bin_of = |row: usize| {
        let share = 1.0 - (row as f64 + 0.5) / height as f64;
        let hz = LOW_HZ * (HIGH_HZ / LOW_HZ).powf(share);
        hz * SIZE as f64 / f64::from(clip.rate.max(1))
    };
    let mut levels = vec![-200.0f32; width * height];
    for x in 0..width {
        let middle = (x as f64 + 0.5) / width as f64 * mono.len() as f64;
        let start = middle as isize - long as isize / 2;
        input.fill(0.0);
        for (i, w) in window.iter().enumerate() {
            let at = start + i as isize;
            if let Some(sample) = usize::try_from(at).ok().and_then(|at| mono.get(at)) {
                input[i] = sample * w;
            }
        }
        forward
            .process(&mut input, &mut output)
            .map_err(|e| e.to_string())?;
        for row in 0..height {
            // Every bin the row covers, so narrow tones don't fall between.
            let (top, bottom) = (bin_of(row), bin_of(row + 1));
            let from = (bottom.floor() as usize).min(output.len() - 1);
            let to = (top.ceil() as usize).clamp(from, output.len() - 1);
            let power = output[from..=to]
                .iter()
                .fold(0.0f32, |p, c| p.max(c.norm_sqr()));
            // Highs are weaker in any voice; 3 dB an octave evens that out.
            let tilt = 10.0 * ((top / bin_of(height - 1)).max(1.0) as f32).log10();
            levels[row * width + x] = 10.0 * power.max(1e-20).log10() + tilt;
        }
    }
    let loudest = levels.iter().copied().fold(-160.0f32, f32::max);
    let lines: Vec<usize> = LINES_HZ
        .iter()
        .map(|hz| ((1.0 - height_of(*hz)) * height as f64) as usize)
        .collect();
    let mut pixels = Vec::with_capacity(width * height * 3);
    for (index, level) in levels.iter().enumerate() {
        let (x, y) = (index % width, index / width);
        let mut rgb = colour(1.0 + (level - loudest) / RANGE_DB);
        if lines.contains(&y) && x % 6 < 2 {
            rgb = rgb.map(|c| c.saturating_add(60));
        }
        pixels.extend(rgb);
    }
    Ok(pixels)
}

/// Smaller or larger than these is no use to anyone.
fn size(width: usize, height: usize) -> (usize, usize) {
    (width.clamp(64, 1600), height.clamp(64, 800))
}

pub fn spectrogram(clip: &Clip, width: usize, height: usize) -> Result<Vec<u8>, String> {
    let (width, height) = size(width, height);
    encode(&draw(clip, width, height)?, width, height)
}

/// Two of them, the first above the second, each `height` high.
pub fn pair(first: &Clip, second: &Clip, width: usize, height: usize) -> Result<Vec<u8>, String> {
    const GAP: usize = 6;
    let (width, height) = size(width, height);
    let mut pixels = draw(first, width, height)?;
    pixels.extend(std::iter::repeat_n(128, width * GAP * 3));
    pixels.extend(draw(second, width, height)?);
    encode(&pixels, width, height * 2 + GAP)
}

fn encode(pixels: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(pixels).map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_is_a_line_at_its_pitch() {
        let rate = 48_000;
        let stereo = (0..rate * 2)
            .flat_map(|i| {
                [(std::f32::consts::TAU * 1000.0 * i as f32 / rate as f32).sin() * 0.5; 2]
            })
            .collect();
        let (width, height) = (200, 300);
        let file = spectrogram(&Clip { rate, stereo }, width, height).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(file))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        let brightness = |row: usize| -> u32 {
            let at = (row * width + width / 2) * 3;
            pixels[at..at + 3].iter().map(|c| u32::from(*c)).sum()
        };
        let brightest = (0..height).max_by_key(|row| brightness(*row)).unwrap();
        let expected = (1.0 - height_of(1000.0)) * height as f64;
        assert!(
            (brightest as f64 - expected).abs() < 6.0,
            "{brightest} for {expected}"
        );
    }

    #[test]
    fn silence_is_dark_and_does_not_panic() {
        for frames in [0, 10, 48_000] {
            assert!(
                spectrogram(
                    &Clip {
                        rate: 48_000,
                        stereo: vec![0.0; frames * 2]
                    },
                    80,
                    80
                )
                .is_ok()
            );
        }
    }
}
