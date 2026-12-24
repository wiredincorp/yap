//! Turns a wet sound down while the voice is there, so it blooms in the gaps
//! instead of covering the words.

/// The voice moves the ducking between these levels, in dB.
const FROM_DB: f32 = -48.0;
const TO_DB: f32 = -24.0;
const ATTACK_MS: f32 = 4.0;
const RELEASE_MS: f32 = 220.0;
/// Frames between two looks at the level.
const STEP: usize = 16;

#[derive(Clone, Copy)]
pub struct Ducker {
    depth_db: f32,
    attack: f32,
    release: f32,
    envelope: f32,
    gain: f32,
}

impl Ducker {
    pub fn new(depth_db: f32, rate: f32) -> Self {
        let coefficient = |ms: f32| (-1000.0 / (ms * rate)).exp();
        Self {
            depth_db,
            attack: coefficient(ATTACK_MS),
            release: coefficient(RELEASE_MS),
            envelope: 0.0,
            gain: 1.0,
        }
    }

    pub fn set(&mut self, depth_db: f32) {
        self.depth_db = depth_db;
    }

    /// Applies the ducking `key` asks for to `wet`, both interleaved.
    pub fn run(&mut self, wet: &mut [f32], key: &[f32]) {
        if self.depth_db <= 0.0 && self.gain >= 1.0 {
            self.envelope = 0.0;
            return;
        }
        for (wet, key) in wet.chunks_mut(STEP * 2).zip(key.chunks(STEP * 2)) {
            for frame in key.as_chunks::<2>().0 {
                let peak = frame[0].abs().max(frame[1].abs());
                // Not a number compares false and leaves the envelope alone.
                let coefficient = if peak > self.envelope {
                    self.attack
                } else {
                    self.release
                };
                let next = peak + coefficient * (self.envelope - peak);
                if next.is_finite() {
                    self.envelope = next;
                }
            }
            let db = 20.0 * self.envelope.max(1e-6).log10();
            let share = ((db - FROM_DB) / (TO_DB - FROM_DB)).clamp(0.0, 1.0);
            // Eased, so it neither starts nor stops with a corner.
            let share = share * share * (3.0 - 2.0 * share);
            let target = 10f32.powf(-self.depth_db * share / 20.0);
            let step = (target - self.gain) / (wet.len() / 2).max(1) as f32;
            for frame in wet.as_chunks_mut::<2>().0 {
                self.gain += step;
                *frame = [frame[0] * self.gain, frame[1] * self.gain];
            }
            self.gain = target;
        }
    }
}
