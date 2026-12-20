//! TH10 gameplay RNG (`RngView`, `RandomMath.cpp` 0x44B9B0-0x44BC02).
//!
//! 16-bit state, 16-bit saved seed and a 32-bit generation counter. Each
//! advance computes `temp = (seed ^ 0x9630) - 0x6553`, then rotates the low
//! 16 bits left by two.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rng {
    pub seed: u16,
    pub saved_seed: u16,
    pub generation_count: u32,
}

impl Rng {
    pub const fn seeded(seed: u16) -> Self {
        Self {
            seed,
            saved_seed: 0,
            generation_count: 0,
        }
    }

    /// `RngView::GetRandomU16` 0x44B9B0.
    pub fn next_u16(&mut self) -> u16 {
        let temp = (self.seed ^ 0x9630).wrapping_sub(0x6553);
        self.seed = (((temp & 0xc000) >> 14) + (temp << 2)) & 0xffff;
        self.generation_count = self.generation_count.wrapping_add(1);
        self.seed
    }

    /// `RngView::GetRandomU32` 0x44B9E0: first draw is the high half.
    pub fn next_u32(&mut self) -> u32 {
        let hi = u32::from(self.next_u16());
        let lo = u32::from(self.next_u16());
        (hi << 16) | lo
    }

    /// `RngView::GetRandomU32SkipNextPair` 0x44BA80: draws four 16-bit
    /// values and returns the first two as one little-endian dword.
    pub fn next_u32_skip_next_pair(&mut self) -> u32 {
        let a = self.next_u16();
        let b = self.next_u16();
        let _ = self.next_u16();
        let _ = self.next_u16();
        (u32::from(b) << 16) | u32::from(a)
    }

    /// `RngView::GetRandomF32` 0x44BB20: maps to `[0, 1]`.
    pub fn next_f32(&mut self) -> f32 {
        self.next_u32() as f32 / u32::MAX as f32
    }

    /// `RngView::GetRandomF32Signed` 0x44BB90: maps to `[-1, 1]`.
    pub fn next_f32_signed(&mut self) -> f32 {
        let roll = self.next_u32() as f32;
        roll / i32::MAX as f32 - 1.0
    }

    pub fn next_u32_in_range(&mut self, range: u32) -> u32 {
        if range != 0 {
            self.next_u32() % range
        } else {
            0
        }
    }

    pub fn next_f32_in_range(&mut self, range: f32) -> f32 {
        self.next_f32() * range
    }

    pub fn save_seed(&mut self) {
        self.saved_seed = self.seed;
    }

    pub fn restore_seed(&mut self) {
        self.seed = self.saved_seed;
    }

    /// `AnmRandomU32InRange` (0x44B5? ANM helper): draws upper then lower.
    pub fn anm_u32_in_range(&mut self, range: u32) -> u32 {
        if range == 0 {
            return 0;
        }
        let upper = self.next_u16();
        let lower = self.next_u16();
        ((u32::from(upper) << 16) | u32::from(lower)) % range
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_target_formula() {
        let mut r = Rng::seeded(0);
        for _ in 0..10 {
            let before = r.seed;
            let temp = (before ^ 0x9630u16).wrapping_sub(0x6553);
            let expected = (((temp & 0xc000) >> 14) + (temp << 2)) & 0xffff;
            assert_eq!(r.next_u16(), expected);
        }
        assert_eq!(r.generation_count, 10);
    }

    #[test]
    fn wider_draws_consume_in_order() {
        let mut a = Rng::seeded(0x1234);
        let mut b = Rng::seeded(0x1234);
        let hi = b.next_u16();
        let lo = b.next_u16();
        assert_eq!(a.next_u32(), (u32::from(hi) << 16) | u32::from(lo));

        let mut c = Rng::seeded(0x1234);
        let w = c.next_u16();
        let x = c.next_u16();
        let _ = c.next_u16();
        let _ = c.next_u16();
        let mut d = Rng::seeded(0x1234);
        assert_eq!(d.next_u32_skip_next_pair(), (u32::from(x) << 16) | u32::from(w));
        assert_eq!(d.generation_count, 4);
    }

    #[test]
    fn ranges() {
        let mut r = Rng::seeded(42);
        for _ in 0..100 {
            let f = r.next_f32();
            assert!((0.0..=1.0).contains(&f));
            let s = r.next_f32_signed();
            assert!((-1.0..=1.0).contains(&s));
            assert!(r.next_u32_in_range(0) == 0);
        }
        assert!(r.next_u32_in_range(7) < 7);
    }
}
