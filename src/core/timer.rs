//! TH10 timer views (`AnmVmTimerView` / `PlayerTimerView`).

use std::sync::atomic::{AtomicU32, Ordering};

/// Global `g_AnmGameSpeed` (written by startup, read by timers). Kept as a
/// process-wide atomic only because the original stores a raw pointer to it
/// inside every timer; the core simulation overwrites it deterministically.
static GLOBAL_ANM_SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000);

pub fn anm_game_speed() -> f32 {
    f32::from_bits(GLOBAL_ANM_SPEED.load(Ordering::Relaxed))
}

pub fn set_anm_game_speed(v: f32) {
    GLOBAL_ANM_SPEED.store(v.to_bits(), Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timer {
    pub previous: i32,
    pub current: i32,
    pub subframe: f32,
    pub scale: f32,
    pub flags: u32,
}

impl Default for Timer {
    fn default() -> Self {
        Self::new()
    }
}

impl Timer {
    pub const fn new() -> Self {
        Self {
            previous: 0,
            current: 0,
            subframe: 0.0,
            scale: 1.0,
            flags: 0,
        }
    }

    /// `AnmVmTimerView::Initialize`.
    pub fn initialize(&mut self) {
        self.current = 0;
        self.previous = -999_999;
        self.subframe = 0.0;
    }

    pub fn activate(&mut self) {
        if self.flags & 1 == 0 {
            self.current = 0;
            self.previous = -999_999;
            self.subframe = 0.0;
            self.scale = anm_game_speed();
            self.flags |= 1;
        }
    }

    /// `AnmVmTimerView::SetCurrent`.
    pub fn set_current(&mut self, value: i32) {
        if self.flags & 1 == 0 {
            self.current = 0;
            self.previous = -999_999;
            self.subframe = 0.0;
            self.scale = anm_game_speed();
            self.flags |= 1;
        }
        self.current = value;
        self.subframe = value as f32;
        self.previous = value - 1;
    }

    /// `AnmVmTimerView::Add(float)`.
    pub fn add(&mut self, value: f32) {
        self.previous = self.current;
        let scale = anm_game_speed();
        if scale > 0.99 && scale < 1.01 {
            self.subframe += value;
        } else {
            self.subframe += value * scale;
        }
        self.current = self.subframe as i32;
    }

    pub fn decrement(&mut self, value: i32) {
        self.add(-(value as f32));
    }

    /// `AnmVmTimerView::Tick`.
    pub fn tick(&mut self) {
        self.previous = self.current;
        let scale = anm_game_speed();
        if scale > 0.99 && scale < 1.01 {
            self.current = self.current.wrapping_add(1);
            self.subframe += 1.0;
        } else {
            self.subframe = scale + self.subframe;
            self.current = self.subframe as i32;
        }
    }

    pub fn has_changed(&self) -> bool {
        self.current != self.previous
    }

    /// `PlayerTimerView::HasIntervalTick(int)` (TH10 player effect timers).
    pub fn has_interval_tick(&self, interval: i32) -> bool {
        interval != 0 && self.current != self.previous && self.current % interval == 0
    }
}
