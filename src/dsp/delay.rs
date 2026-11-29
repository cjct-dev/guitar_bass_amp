//! Power-of-two ring buffer delay line with fractional reads.

#[derive(Clone, Debug)]
pub struct DelayLine {
    buf: Vec<f32>,
    mask: usize,
    w: usize,
}

impl DelayLine {
    /// Allocates a line that can delay by at least `max_samples`.
    pub fn new(max_samples: usize) -> Self {
        let size = (max_samples + 4).next_power_of_two();
        Self { buf: vec![0.0; size], mask: size - 1, w: 0 }
    }

    /// Longest usable delay in samples.
    pub fn max_delay(&self) -> f32 {
        (self.buf.len() - 4) as f32
    }

    #[inline]
    pub fn write(&mut self, x: f32) {
        self.buf[self.w] = x;
        self.w = (self.w + 1) & self.mask;
    }

    /// Sample written `d` samples ago (`d >= 1`; 1 = most recent).
    #[inline]
    pub fn read_int(&self, d: usize) -> f32 {
        self.buf[self.w.wrapping_sub(d) & self.mask]
    }

    /// Linearly interpolated read, `d >= 1`.
    #[inline]
    pub fn read_linear(&self, d: f32) -> f32 {
        let d = d.clamp(1.0, self.max_delay());
        let i = d as usize;
        let f = d - i as f32;
        let a = self.read_int(i);
        let b = self.read_int(i + 1);
        a + (b - a) * f
    }

    /// 4-point Hermite interpolated read, `d >= 2`. Better high-frequency
    /// response for modulated delays (chorus / flanger).
    #[inline]
    pub fn read_cubic(&self, d: f32) -> f32 {
        let d = d.clamp(2.0, self.max_delay() - 2.0);
        let i = d as usize;
        let f = d - i as f32;
        let xm1 = self.read_int(i - 1);
        let x0 = self.read_int(i);
        let x1 = self.read_int(i + 1);
        let x2 = self.read_int(i + 2);
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * f + c2) * f + c1) * f + x0
    }

    pub fn reset(&mut self) {
        self.buf.iter_mut().for_each(|x| *x = 0.0);
    }
}
