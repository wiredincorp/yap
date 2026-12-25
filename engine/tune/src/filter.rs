use std::f64::consts::PI;

#[derive(Clone, Copy)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn new(hz: f64, q: f64, rate: f64, side: fn(f64) -> f64, middle: f64) -> Self {
        let (sin, cos) = (2.0 * PI * hz / rate).sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        let edge = side(cos) / a0;
        Self {
            b: [edge, middle * edge, edge],
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    pub fn low_pass(hz: f64, q: f64, rate: f64) -> Self {
        Self::new(hz, q, rate, |cos| (1.0 - cos) / 2.0, 2.0)
    }

    pub fn high_pass(hz: f64, q: f64, rate: f64) -> Self {
        Self::new(hz, q, rate, |cos| (1.0 + cos) / 2.0, -2.0)
    }

    #[inline]
    pub fn run(&mut self, x: f64) -> f64 {
        // The tiny offset keeps the state out of the slow subnormal range.
        let y = self.b[0] * x + self.z[0] + 1e-24;
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}
