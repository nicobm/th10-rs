//! TH10 screen/stage transition effects (`TransitionEffect.cpp`,
//! `TransitionEffect.hpp`).
//!
//! Effects are spawned with a draw priority and one of nine update/draw
//! callback kinds: fades, shakes, pulse and dim overlays. Updates run at
//! calc priority 14; draw callbacks render colored rectangles (full screen or
//! playfield) at their recorded draw priority.

use crate::core::rng::Rng;
use crate::core::timer::Timer;
use crate::core::types::Color;
use crate::out::drawlist::{Blend, Rect, Recorder};

pub const TRANSITION_KIND_FADE_OUT_SCREEN: i32 = 0;
pub const TRANSITION_KIND_SHAKE_LINEAR: i32 = 1;
pub const TRANSITION_KIND_FADE_IN_PLAYFIELD: i32 = 2;
pub const TRANSITION_KIND_FADE_OUT_PLAYFIELD: i32 = 3;
pub const TRANSITION_KIND_PULSE: i32 = 4;
pub const TRANSITION_KIND_FADE_IN_SCREEN: i32 = 5;
pub const TRANSITION_KIND_DIM_SCREEN: i32 = 6;
pub const TRANSITION_KIND_DIM_PLAYFIELD: i32 = 7;
pub const TRANSITION_KIND_SHAKE_ENVELOPE: i32 = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct TransitionEffect {
    pub priority: i32,
    pub kind: i32,
    pub alpha: i32,
    pub frames: i32,
    pub value0: u32,
    pub value1: u32,
    pub value2: u32,
    pub released: bool,
    pub timer: Timer,
}

impl TransitionEffect {
    fn new(
        priority: i32,
        kind: i32,
        frames: i32,
        value0: u32,
        value1: u32,
        value2: u32,
    ) -> Self {
        let mut timer = Timer::new();
        timer.set_current(0);
        let mut effect = Self {
            priority,
            kind,
            alpha: 0,
            frames,
            value0,
            value1,
            value2,
            released: false,
            timer,
        };
        if kind == TRANSITION_KIND_FADE_OUT_PLAYFIELD {
            effect.alpha = 255;
        }
        effect
    }

    pub fn release(&mut self) {
        self.released = true;
        self.timer.set_current(0);
    }

    fn draw_rect(&self) -> Option<(Rect, u32)> {
        match self.kind {
            TRANSITION_KIND_FADE_OUT_SCREEN
            | TRANSITION_KIND_FADE_IN_SCREEN
            | TRANSITION_KIND_DIM_SCREEN => Some((
                Rect::FULL,
                ((self.alpha as u32) << 24) | (self.value0 & 0x00ff_ffff),
            )),
            TRANSITION_KIND_FADE_IN_PLAYFIELD
            | TRANSITION_KIND_FADE_OUT_PLAYFIELD
            | TRANSITION_KIND_DIM_PLAYFIELD => Some((
                Rect::PLAYFIELD,
                ((self.alpha as u32) << 24) | (self.value0 & 0x00ff_ffff),
            )),
            TRANSITION_KIND_PULSE => Some((
                Rect::PLAYFIELD,
                (self.value1 & 0x00ff_ffff) | ((self.alpha as u32) << 24),
            )),
            _ => None,
        }
    }

    fn update(
        &mut self,
        rng: &mut Rng,
        startup_counter: i32,
        game_flags: Option<u32>,
        shake_x: &mut f32,
        shake_y: &mut f32,
    ) -> bool {
        match self.kind {
            TRANSITION_KIND_FADE_OUT_SCREEN => {
                if startup_counter != 0 {
                    return false;
                }
                if self.frames != 0 {
                    self.alpha =
                        (255.0 - self.timer.subframe * 255.0 / self.frames as f32) as i32;
                    if self.alpha < 0 {
                        self.alpha = 0;
                    }
                }
                if self.timer.current >= self.frames {
                    return false;
                }
                self.timer.tick();
                true
            }
            TRANSITION_KIND_FADE_IN_PLAYFIELD | TRANSITION_KIND_FADE_IN_SCREEN => {
                if startup_counter != 0 {
                    return false;
                }
                if self.frames != 0 {
                    if self.timer.current < self.frames {
                        self.alpha =
                            (self.timer.subframe * 255.0 / self.frames as f32) as i32;
                    } else {
                        self.alpha = 255;
                    }
                    if self.alpha < 0 {
                        self.alpha = 0;
                    }
                }
                let end = self.frames.wrapping_add(2);
                if self.timer.current >= end {
                    return false;
                }
                let paused = game_flags.is_some_and(|flags| {
                    (((flags >> 2) | flags) & 1) != 0
                });
                if !paused {
                    self.timer.tick();
                }
                true
            }
            TRANSITION_KIND_FADE_OUT_PLAYFIELD => {
                if startup_counter != 0 {
                    return false;
                }
                if self.frames != 0 {
                    self.alpha =
                        (255.0 - self.timer.subframe * 255.0 / self.frames as f32) as i32;
                    if self.alpha < 0 {
                        self.alpha = 0;
                    }
                }
                if self.timer.current >= self.frames {
                    return false;
                }
                self.timer.tick();
                true
            }
            TRANSITION_KIND_PULSE => {
                if startup_counter != 0 {
                    return false;
                }
                let initial_alpha = (self.value1 >> 24) as i32;
                if self.timer.current < self.frames {
                    self.alpha = initial_alpha
                        - (initial_alpha as f32 * self.timer.subframe / self.frames as f32)
                            as i32;
                    if self.alpha < 0 {
                        self.alpha = 0;
                    }
                } else {
                    self.alpha = 0;
                    self.value0 = self.value0.wrapping_sub(1);
                    if self.value0 as i32 <= 0 {
                        return false;
                    }
                    self.timer.set_current(0);
                }
                self.timer.tick();
                true
            }
            TRANSITION_KIND_DIM_SCREEN | TRANSITION_KIND_DIM_PLAYFIELD => {
                if !self.released {
                    if self.frames != 0 && self.timer.current <= self.frames {
                        self.alpha =
                            (self.timer.subframe * 128.0 / self.frames as f32) as i32;
                    }
                } else if self.timer.current <= 8 {
                    self.alpha = 128 - (self.timer.subframe * 16.0) as i32;
                } else {
                    return false;
                }
                self.timer.tick();
                true
            }
            TRANSITION_KIND_SHAKE_LINEAR => {
                if startup_counter != 0 {
                    return false;
                }
                self.timer.tick();
                let duration = self.frames;
                if self.timer.current >= duration {
                    return false;
                }
                let initial_offset = self.value0 as i32;
                let difference =
                    self.value1.wrapping_sub(self.value0) as i32;
                let scaled = (difference as f32) * self.timer.subframe;
                let amplitude = if duration != 0 {
                    scaled / duration as f32 + initial_offset as f32
                } else {
                    initial_offset as f32
                };
                advance_shake_rng(rng);
                let half = advance_shake_rng(rng);
                let choice = ((u32::from(half) << 16) | u32::from(half)) % 3;
                *shake_x = match choice {
                    0 => 0.0,
                    1 => amplitude,
                    _ => -amplitude,
                };
                advance_shake_rng(rng);
                let half = advance_shake_rng(rng);
                let choice = ((u32::from(half) << 16) | u32::from(half)) % 3;
                *shake_y = match choice {
                    0 => 0.0,
                    1 => amplitude,
                    _ => -amplitude,
                };
                true
            }
            TRANSITION_KIND_SHAKE_ENVELOPE => {
                if startup_counter != 0 {
                    return false;
                }
                let Some(flags) = game_flags else {
                    return true;
                };
                if (((flags >> 2) | flags) & 1) != 0 || flags & 0x72 != 0 {
                    return true;
                }
                self.timer.tick();
                let first = self.value0 as i32;
                let second = self.value1 as i32;
                let third = self.value2 as i32;
                let total = first.wrapping_add(second).wrapping_add(third);
                let envelope = if self.timer.current < first {
                    if first != 0 {
                        self.timer.subframe / first as f32
                    } else {
                        1.0
                    }
                } else if self.timer.current < first.wrapping_add(second) {
                    1.0
                } else if self.timer.current < total {
                    if third != 0 {
                        (total as f32 - self.timer.subframe) / third as f32
                    } else {
                        1.0
                    }
                } else {
                    return false;
                };
                let amplitude = self.frames as f32 * envelope;
                let x_choice = rng.anm_u32_in_range(3);
                *shake_x = match x_choice {
                    0 => 0.0,
                    1 => amplitude,
                    _ => -amplitude,
                };
                let y_choice = rng.anm_u32_in_range(3);
                *shake_y = match y_choice {
                    0 => 0.0,
                    1 => amplitude,
                    _ => -amplitude,
                };
                true
            }
            _ => true,
        }
    }
}

fn advance_shake_rng(rng: &mut Rng) -> u16 {
    let state = (rng.seed ^ 0x9630).wrapping_sub(0x6553);
    let result = (((state & 0xc000) >> 14) + (state << 2)) & 0xffff;
    rng.seed = result;
    rng.generation_count = rng.generation_count.wrapping_add(1);
    result
}

#[derive(Default)]
pub struct TransitionManager {
    pub effects: Vec<TransitionEffect>,
    pub shake_x: f32,
    pub shake_y: f32,
}

impl TransitionManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// `StageCreateTransitionEffect` (0x43C8B0). Invalid kinds are ignored
    /// rather than installed with a null callback.
    pub fn spawn(
        &mut self,
        priority: i32,
        kind: i32,
        frames: i32,
        value0: u32,
        value1: u32,
        value2: u32,
    ) {
        if !(0..=8).contains(&kind) {
            return;
        }
        self.effects.push(TransitionEffect::new(
            priority, kind, frames, value0, value1, value2,
        ));
    }

    pub fn release_all(&mut self) {
        for effect in &mut self.effects {
            effect.release();
        }
    }

    pub fn clear(&mut self) {
        self.effects.clear();
        self.shake_x = 0.0;
        self.shake_y = 0.0;
    }

    /// Update-chain pass (priority 14). Returns when finished.
    pub fn update(
        &mut self,
        rng: &mut Rng,
        startup_counter: i32,
        game_flags: Option<u32>,
    ) {
        let mut index = 0usize;
        while index < self.effects.len() {
            let keep = self.effects[index].update(
                rng,
                startup_counter,
                game_flags,
                &mut self.shake_x,
                &mut self.shake_y,
            );
            if keep {
                index += 1;
            } else {
                self.effects.remove(index);
            }
        }
    }

    pub fn draw_below(&self, rec: &mut Recorder, priority_limit: i32) {
        self.draw_where(rec, |priority| priority < priority_limit);
    }

    pub fn draw_at_least(&self, rec: &mut Recorder, priority_limit: i32) {
        self.draw_where(rec, |priority| priority >= priority_limit);
    }

    fn draw_where(&self, rec: &mut Recorder, filter: impl Fn(i32) -> bool) {
        let mut order: Vec<usize> = (0..self.effects.len())
            .filter(|&i| filter(self.effects[i].priority))
            .collect();
        order.sort_by_key(|&i| (self.effects[i].priority, i));
        for index in order {
            let effect = &self.effects[index];
            if let Some((rect, color)) = effect.draw_rect() {
                let bgra = Color::from_argb(color).to_bgra_bytes();
                rec.draw_rect(rect, bgra, Blend::Alpha);
            }
        }
    }

    pub fn draw(&self, rec: &mut Recorder) {
        self.draw_where(rec, |_| true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_out_screen_updates_alpha_and_expires_on_terminal_frame() {
        let mut rng = Rng::default();
        let mut manager = TransitionManager::new();
        manager.spawn(43, TRANSITION_KIND_FADE_OUT_SCREEN, 10, 0x00112233, 0, 0);
        manager.update(&mut rng, 0, None);
        {
            let effect = &manager.effects[0];
            assert_eq!(effect.alpha, 255);
            assert_eq!(effect.timer.current, 1);
        }
        manager.update(&mut rng, 0, None);
        assert_eq!(manager.effects[0].alpha, 229);
        // Advance to timer.current == frames: terminal without extra tick.
        for _ in 0..8 {
            manager.update(&mut rng, 0, None);
        }
        assert_eq!(manager.effects[0].timer.current, 10);
        manager.update(&mut rng, 0, None);
        assert!(manager.effects.is_empty());
        // Startup abort removes immediately before ticking.
        manager.spawn(43, TRANSITION_KIND_FADE_OUT_SCREEN, 10, 0, 0, 0);
        manager.update(&mut rng, 1, None);
        assert!(manager.effects.is_empty());
    }

    #[test]
    fn fade_in_playfield_pauses_on_game_manager_busy_flags() {
        let mut rng = Rng::default();
        let mut manager = TransitionManager::new();
        manager.spawn(15, TRANSITION_KIND_FADE_IN_PLAYFIELD, 4, 0, 0, 0);
        // GameManager flags bit0 set -> update stays without ticking.
        manager.update(&mut rng, 0, Some(1));
        assert_eq!(manager.effects[0].timer.current, 0);
        manager.update(&mut rng, 0, Some(0));
        assert_eq!(manager.effects[0].timer.current, 1);
        assert_eq!(manager.effects[0].alpha, 0);
        manager.update(&mut rng, 0, Some(0));
        assert_eq!(manager.effects[0].timer.current, 2);
        assert_eq!(manager.effects[0].alpha, 63);
        // Terminal duration is frames + 2 (6): survives through current 5.
        for _ in 0..4 {
            manager.update(&mut rng, 0, None);
        }
        assert_eq!(manager.effects[0].timer.current, 6);
        manager.update(&mut rng, 0, None);
        assert!(manager.effects.is_empty());
    }

    #[test]
    fn pulse_repeats_and_shrinks_to_zero() {
        let mut rng = Rng::default();
        let mut manager = TransitionManager::new();
        manager.spawn(49, TRANSITION_KIND_PULSE, 2, 2, 0x80ff0000, 0);
        manager.update(&mut rng, 0, None);
        assert_eq!(manager.effects[0].alpha, 128);
        manager.update(&mut rng, 0, None);
        assert_eq!(manager.effects[0].alpha, 64);
        manager.update(&mut rng, 0, None);
        // At current==frames: alpha=0, count decrements 2->1, timer reset/tick.
        assert_eq!(manager.effects[0].alpha, 0);
        assert_eq!(manager.effects[0].value0, 1);
        assert_eq!(manager.effects[0].timer.current, 1);
    }

    #[test]
    fn dim_release_fades_out_over_nine_frames() {
        let mut rng = Rng::default();
        let mut manager = TransitionManager::new();
        manager.spawn(43, TRANSITION_KIND_DIM_SCREEN, 8, 0, 0, 0);
        for _ in 0..4 {
            manager.update(&mut rng, 0, None);
        }
        assert_eq!(manager.effects[0].timer.current, 4);
        assert_eq!(manager.effects[0].alpha, 48);
        manager.release_all();
        assert_eq!(manager.effects[0].timer.current, 0);
        manager.update(&mut rng, 0, None);
        assert_eq!(manager.effects[0].alpha, 128);
        for _ in 0..8 {
            manager.update(&mut rng, 0, None);
        }
        assert_eq!(manager.effects[0].alpha, 0);
        manager.update(&mut rng, 0, None);
        assert!(manager.effects.is_empty());
    }

    #[test]
    fn shake_linear_consumes_four_rng_draws_and_sets_offsets() {
        let mut rng = Rng::seeded(0x1234);
        let mut manager = TransitionManager::new();
        manager.spawn(15, TRANSITION_KIND_SHAKE_LINEAR, 4, 16, 0, 0);
        manager.update(&mut rng, 0, None);
        assert_eq!(rng.generation_count, 4);
        assert_eq!(manager.effects[0].timer.current, 1);
        // amplitude = 16*(1-1/4)=12; signs ±12 or0.
        assert!(manager.shake_x == 0.0 || manager.shake_x.abs() == 12.0);
        assert!(manager.shake_y == 0.0 || manager.shake_y.abs() == 12.0);
        for _ in 0..4 {
            manager.update(&mut rng, 0, None);
        }
        assert!(manager.effects.is_empty());
    }

    #[test]
    fn shake_envelope_respects_flags_and_runs_three_phases() {
        let mut rng = Rng::seeded(7);
        let mut manager = TransitionManager::new();
        manager.spawn(0, TRANSITION_KIND_SHAKE_ENVELOPE, 8, 2, 2, 2);
        // No game manager -> no tick.
        manager.update(&mut rng, 0, None);
        assert_eq!(manager.effects[0].timer.current, 0);
        // Busy flags (`&0x72`) -> no tick.
        manager.update(&mut rng, 0, Some(0x40));
        assert_eq!(manager.effects[0].timer.current, 0);
        let before = rng.generation_count;
        manager.update(&mut rng, 0, Some(0));
        assert_eq!(manager.effects[0].timer.current, 1);
        assert_eq!(rng.generation_count - before, 4);
        // Run through the remaining phases; timer expiry at total 6.
        for _ in 0..4 {
            manager.update(&mut rng, 0, Some(0));
        }
        assert_eq!(manager.effects[0].timer.current, 5);
        manager.update(&mut rng, 0, Some(0));
        assert!(manager.effects.is_empty());
    }

    #[test]
    fn draw_emits_playfield_and_fullscreen_rectangles_by_priority() {
        let mut manager = TransitionManager::new();
        manager.spawn(43, TRANSITION_KIND_FADE_IN_SCREEN, 10, 0, 0, 0);
        manager.effects[0].alpha = 128;
        manager.spawn(15, TRANSITION_KIND_FADE_OUT_PLAYFIELD, 10, 0, 0, 0);
        manager.effects[1].alpha = 64;
        let mut rec = Recorder::new();
        manager.draw_below(&mut rec, 40);
        assert_eq!(rec.cmds.len(), 1);
        let mut rec = Recorder::new();
        manager.draw_at_least(&mut rec, 40);
        assert_eq!(rec.cmds.len(), 1);
        let mut rec = Recorder::new();
        manager.draw(&mut rec);
        assert_eq!(rec.cmds.len(), 2);
    }
}
