//! Half-second FPS sampler and replay timing source
//! (`FpsCounterView::CalculateFps` / `DrawFpsCounter` in `Main.cpp`,
//! `ReplayTimingSource.hpp`).
//!
//! The same owner feeds `ReplayManager` frame-rate samples, the on-screen FPS
//! readout, replay `slowRate` and result/score-entry `slowdownRate`
//! (`100 - lagNumerator / lagDenominator * 100`).

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FpsCounter {
    pub last_fps_timestamp: f64,
    pub clock_anomaly_count: i32,
    pub fps_frame_count: u32,
    pub lag_numerator: f64,
    pub lag_denominator: f64,
    pub current_fps: f32,
}

/// Clock-anomaly side effect produced by `FpsCounterView::CalculateFps`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpsClockAction {
    None,
    /// Second anomaly: reset the window timestamp fields to `GetTimestamp()`.
    ResetWindowTimestamps,
    /// Fourth anomaly: zero the performance frequency before resetting the
    /// window timestamps and clearing the anomaly counter.
    DisablePerformanceFrequencyAndReset,
}

impl FpsClockAction {
    pub fn resets_clock(self) -> bool {
        !matches!(self, Self::None)
    }
}

impl FpsCounter {
    pub fn new() -> Self {
        Self::default()
    }

    /// `FpsCounterView::CalculateFps` (0x4134B0), returning the exact clock
    /// anomaly action (counts 2 and 4 differ in the target).
    pub fn calculate_fps_action(
        &mut self,
        now: f64,
        sample_gate_blocked: bool,
    ) -> FpsClockAction {
        if self.last_fps_timestamp > now {
            self.last_fps_timestamp = now;
        }
        let mut action = FpsClockAction::None;
        if now - self.last_fps_timestamp >= 0.5 {
            let elapsed = now - self.last_fps_timestamp;
            self.last_fps_timestamp += elapsed;
            self.current_fps = (f64::from(self.fps_frame_count) / elapsed) as f32;
            if self.current_fps > 65.0 {
                self.clock_anomaly_count += 1;
                match self.clock_anomaly_count {
                    2 => action = FpsClockAction::ResetWindowTimestamps,
                    4 => {
                        action = FpsClockAction::DisablePerformanceFrequencyAndReset;
                        self.clock_anomaly_count = 0;
                    }
                    _ => {}
                }
            } else {
                self.clock_anomaly_count = 0;
            }
            if !sample_gate_blocked {
                self.lag_denominator += 60.0;
                if self.current_fps > 57.0 {
                    self.lag_numerator += 60.0;
                } else {
                    self.lag_numerator += f64::from(self.current_fps);
                }
            }
            self.fps_frame_count = 0;
        }
        action
    }

    /// `FpsCounterView::CalculateFps` (0x4134B0). Returns true when the
    /// original would reset the game-window timestamp origin (clock anomaly
    /// counts 2 and 4).
    pub fn calculate_fps(&mut self, now: f64, sample_gate_blocked: bool) -> bool {
        self.calculate_fps_action(now, sample_gate_blocked)
            .resets_clock()
    }

    /// `FpsCounterView::DrawFpsCounter` (0x4135D0): `CalculateFps` followed by
    /// `fpsFrameCount += frameskip + 1`.
    pub fn draw_frame(&mut self, now: f64, frameskip: u32, sample_gate_blocked: bool) -> bool {
        let reset = self.calculate_fps(now, sample_gate_blocked);
        self.fps_frame_count = self
            .fps_frame_count
            .wrapping_add(frameskip.saturating_add(1));
        reset
    }

    /// `ReplayManager::ProcessFrame` record branch: `currentFps + 0.5`
    /// clamped to a single byte (`>= 256` becomes `0xff`).
    pub fn replay_fps_sample(&self) -> u8 {
        let fps = self.current_fps + 0.5;
        if fps >= 256.0 {
            0xff
        } else {
            fps as u8
        }
    }

    /// `FrontEndInsertScore` / `ReplayManager::SaveReplay` slowdown rate.
    pub fn slowdown_rate(&self) -> f32 {
        100.0_f32 - (self.lag_numerator / self.lag_denominator) as f32 * 100.0_f32
    }

    /// `FpsCounterView::DrawFpsCounter` color thresholds (30/40 FPS).
    pub fn display_color(&self, fps: f32) -> u32 {
        if fps < 30.0 {
            0xff50_50ff
        } else if fps < 40.0 {
            0xffa0_a0ff
        } else {
            0xffff_ffff
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_second_sampler_sets_fps_and_lag() {
        let mut counter = FpsCounter::new();
        // 30 draws at 60 Hz for 0.5 s => 60 FPS.
        for i in 0..30 {
            assert!(!counter.draw_frame(i as f64 / 60.0, 0, false));
        }
        assert!(!counter.draw_frame(0.5, 0, false));
        assert!((counter.current_fps - 60.0).abs() < 0.001);
        assert_eq!(counter.lag_denominator, 60.0);
        assert_eq!(counter.lag_numerator, 60.0);
        assert!((counter.slowdown_rate() - 0.0).abs() < 1e-4);
        assert_eq!(counter.replay_fps_sample(), 60);

        // Slow period: 15 draws in 0.5 s = 30 FPS; numerator adds 30.
        for j in 1..=15 {
            counter.draw_frame(0.5 + j as f64 / 30.0, 0, false);
        }
        assert!((counter.current_fps - 30.0).abs() < 0.001);
        assert_eq!(counter.lag_denominator, 120.0);
        assert!((counter.lag_numerator - 90.0).abs() < 0.001);
        assert!((counter.slowdown_rate() - 25.0).abs() < 0.01);
        assert_eq!(counter.replay_fps_sample(), 30);
    }

    #[test]
    fn frameskip_and_sample_gate_and_clamp() {
        let mut counter = FpsCounter::new();
        // frameskip 1 counts two frames per draw.
        for _ in 0..8 {
            counter.draw_frame(0.0, 1, false);
        }
        // Clock anomaly path at 0.5: 16 frames / 0.5 = 32 FPS.
        counter.draw_frame(0.5, 1, false);
        assert_eq!(counter.current_fps, 32.0);
        assert_eq!(counter.replay_fps_sample(), 32);

        // Gate blocks lag accumulation and clears the counter anomaly state
        // after a normal period.
        for _ in 0..10 {
            counter.draw_frame(0.5, 0, true);
        }
        counter.draw_frame(1.0, 0, true);
        assert_eq!(counter.lag_denominator, 60.0);

        let mut high = FpsCounter::new();
        high.current_fps = 255.6;
        assert_eq!(high.replay_fps_sample(), 0xff);
        high.current_fps = 57.0;
        assert_eq!(high.display_color(high.current_fps), 0xffff_ffff);
        assert_eq!(high.display_color(39.9), 0xffa0_a0ff);
        assert_eq!(high.display_color(29.9), 0xff50_50ff);
    }

    #[test]
    fn clock_anomaly_actions_distinguish_second_and_fourth_reset() {
        let mut counter = FpsCounter::new();
        let mut actions = Vec::new();
        for period in 0..4 {
            counter.fps_frame_count = 40;
            actions.push(counter.calculate_fps_action(period as f64 * 0.5 + 0.5, true));
        }
        assert_eq!(actions[0], FpsClockAction::None);
        assert_eq!(actions[1], FpsClockAction::ResetWindowTimestamps);
        assert_eq!(actions[2], FpsClockAction::None);
        assert_eq!(
            actions[3],
            FpsClockAction::DisablePerformanceFrequencyAndReset
        );
        assert_eq!(counter.clock_anomaly_count, 0);
    }

    #[test]
    fn clock_reset_triggers_on_second_and_fourth_high_fps_period() {
        let mut counter = FpsCounter::new();
        let mut resets = 0;
        for period in 0..6 {
            // 40 draws in ~0.5 s produces >65 FPS.
            counter.fps_frame_count = 0;
            counter.last_fps_timestamp = period as f64 * 0.5;
            counter.fps_frame_count = 40;
            if counter.calculate_fps(period as f64 * 0.5 + 0.5, true) {
                resets += 1;
            }
        }
        assert_eq!(resets, 3);
        assert_eq!(counter.clock_anomaly_count, 2);
    }
}
