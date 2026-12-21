//! 60 Hz logic pacing (TH10 `GameWindowView::Render`, 0x439390).

use std::time::{Duration, Instant};

pub const FRAME: f64 = 1.0 / 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tick {
    Run(u32),
    Wait(f64),
}

#[derive(Clone, Debug)]
pub struct Pacer {
    epoch: Instant,
    deadline: f64,
    turbo: u32,
    stats: (f64, u64, u64),
}

impl Pacer {
    pub fn new(turbo: u32) -> Self {
        Self::with_epoch(Instant::now(), turbo)
    }

    pub fn with_epoch(epoch: Instant, turbo: u32) -> Self {
        Self {
            epoch,
            deadline: 0.0,
            turbo,
            stats: (0.0, 0, 0),
        }
    }

    pub fn start(&mut self, now: Instant) {
        self.epoch = now;
        self.deadline = 0.0;
        self.stats = (0.0, 0, 0);
    }

    fn secs(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.epoch).as_secs_f64()
    }

    pub fn poll(&mut self, now: Instant) -> Tick {
        let now = self.secs(now);
        if self.turbo == 0 && now <= self.deadline {
            return Tick::Wait(self.deadline - now);
        }
        while self.deadline < now {
            self.deadline += FRAME;
        }
        let frames = self.turbo.max(1);
        self.stats.1 += u64::from(frames);
        self.stats.2 += 1;
        Tick::Run(frames)
    }

    pub fn take_stats(&mut self, now: Instant, every: f64) -> Option<(f64, u64, u64)> {
        let now = self.secs(now);
        let secs = now - self.stats.0;
        if secs < every {
            return None;
        }
        let (_, frames, runs) = std::mem::replace(&mut self.stats, (now, 0, 0));
        Some((secs, frames, runs))
    }

    pub fn turbo(&self) -> u32 {
        self.turbo
    }

    /// Seconds elapsed since the pacer origin (`GameWindowView::GetTimestamp`).
    pub fn elapsed_secs(&self, now: Instant) -> f64 {
        self.secs(now)
    }

    pub fn next_deadline(&self) -> Instant {
        self.epoch + Duration::from_secs_f64(self.deadline.max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_turbo() {
        let mut p = Pacer::with_epoch(Instant::now(), 0);
        let at = |p: &Pacer, s: f64| p.epoch + Duration::from_secs_f64(s);
        assert_eq!(p.poll(at(&p, 0.001)), Tick::Run(1));
        assert!(matches!(p.poll(at(&p, 0.010)), Tick::Wait(_)));
        let mut t = Pacer::with_epoch(Instant::now(), 8);
        assert_eq!(t.poll(at(&t, 0.001)), Tick::Run(8));
    }
}
