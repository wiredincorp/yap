//! Small filters for wet sounds.

use yap_eq_design::{EqShape, Section};

/// A second-order filter for both sides.
#[derive(Clone, Copy)]
pub struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl Filter {
    fn new(shape: EqShape, hz: f32, rate: f32) -> Self {
        let hz = hz.min(rate * 0.45);
        let section = Section::design(
            shape,
            hz,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            f64::from(rate),
        );
        Self {
            b: section.b,
            a: section.a,
            z: [[0.0; 2]; 2],
        }
    }

    pub fn low_cut(hz: f32, rate: f32) -> Self {
        Self::new(EqShape::LowCut, hz, rate)
    }

    pub fn high_cut(hz: f32, rate: f32) -> Self {
        Self::new(EqShape::HighCut, hz, rate)
    }

    /// Takes on another filter's shape and keeps ringing.
    pub fn retune(&mut self, other: &Self) {
        self.b = other.b;
        self.a = other.a;
    }

    #[inline(always)]
    pub fn run(&mut self, frame: [f32; 2]) -> [f32; 2] {
        let mut out = [0.0; 2];
        for ((x, z), out) in frame.iter().zip(&mut self.z).zip(&mut out) {
            let x = f64::from(*x);
            let y = self.b[0] * x + z[0];
            z[0] = self.b[1] * x - self.a[0] * y + z[1];
            z[1] = self.b[2] * x - self.a[1] * y;
            *out = y as f32;
        }
        out
    }

    /// Once per block, so silence doesn't end in subnormals.
    pub fn settle(&mut self) {
        for z in self.z.iter_mut().flatten() {
            if z.abs() < 1e-25 {
                *z = 0.0;
            }
        }
    }
}

/// Makes the lows of a stereo sound the same on both sides.
#[derive(Clone, Copy)]
pub struct MonoLows(Filter);

impl MonoLows {
    pub fn new(rate: f32) -> Self {
        Self(Filter::low_cut(super::MONO_BELOW_HZ, rate))
    }

    #[inline(always)]
    pub fn run(&mut self, [left, right]: [f32; 2]) -> [f32; 2] {
        let mid = 0.5 * (left + right);
        // Only one of the two sides of the filter is used.
        let [side, _] = self.0.run([0.5 * (left - right), 0.0]);
        [mid + side, mid - side]
    }

    pub fn settle(&mut self) {
        self.0.settle();
    }
}
