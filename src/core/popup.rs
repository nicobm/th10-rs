//! TH10 item value popup manager (`ScriptViewerPopupCreate.cpp`,
//! `ScriptViewerOwners.hpp`).
//!
//! The original owner holds 723 popup records (insertions wrap at 720) and
//! renders decimal values with sprite digits from `ascii.anm`. Active popups
//! drift upward at half the game-speed rate, fade their alpha based on the
//! distance to the player and expire after 60 ticks.

use crate::core::anm::{AnmManager, AnmVm, LoadedId};
use crate::core::chain::{Chain, ChainId, FLAG_ENABLED};
use crate::core::timer::{Timer, anm_game_speed};
use crate::core::types::{Color, Float3};
use crate::out::drawlist::Recorder;

pub const POPUP_RECORD_COUNT: usize = 723;
pub const POPUP_EMIT_COUNT: usize = 0x2d0;
pub const POPUP_LIFETIME: i32 = 60;
pub const POPUP_DIGIT_SPACING: f32 = 8.0;
pub const POPUP_WORLD_OFFSET_X: f32 = 224.0;
pub const POPUP_WORLD_OFFSET_Y: f32 = 16.0;

const POPUP_SPRITE_NORMAL: i32 = 196;
const POPUP_SPRITE_FLASH_A: i32 = 207;
const POPUP_SPRITE_FLASH_B: i32 = 217;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PopupRecord {
    pub digits: [u8; 12],
    pub position: Float3,
    pub color: u32,
    pub timer: Timer,
    pub active: bool,
    pub digit_count: u8,
}

impl PopupRecord {
    pub fn value_digits(&self) -> Vec<u8> {
        self.digits[..(self.digit_count as usize).min(self.digits.len())].to_vec()
    }
}

pub struct PopupManager {
    pub records: Vec<PopupRecord>,
    pub next_popup_index: i32,
    pub digit_anm: Option<LoadedId>,
    pub update_task: Option<ChainId>,
    pub draw_task: Option<ChainId>,
    pub popup_vm: AnmVm,
    pub initialized: bool,
}

impl PopupManager {
    pub fn new(digit_anm: Option<LoadedId>) -> Self {
        Self {
            records: vec![PopupRecord::default(); POPUP_RECORD_COUNT],
            next_popup_index: 0,
            digit_anm,
            update_task: None,
            draw_task: None,
            popup_vm: AnmVm::default(),
            initialized: false,
        }
    }

    /// `ScriptViewerPopupOwnerView::Initialize` (0x42B4D0): register calc
    /// priority 15 and draw priority 35 tasks (both disabled/pending bit 1
    /// cleared), then initialize the persistent popup VM with digit sprite
    /// 196 from `ascii.anm`.
    pub fn initialize(
        &mut self,
        chain: &mut Chain,
        digit_anm: Option<LoadedId>,
        anm: &mut AnmManager,
    ) -> i32 {
        self.digit_anm = digit_anm;
        let mut update = chain.alloc(0);
        update.flags &= !FLAG_ENABLED;
        chain.add_to_calc(update.clone(), 15);
        self.update_task = Some(update.id);

        let mut draw = chain.alloc(0);
        draw.flags &= !FLAG_ENABLED;
        chain.add_to_draw(draw.clone(), 35);
        self.draw_task = Some(draw.id);

        self.popup_vm = AnmVm::default();
        self.popup_vm.initialize();
        self.popup_vm.anm_file = digit_anm;
        if digit_anm.is_some() {
            let _ = anm.set_sprite(&mut self.popup_vm, POPUP_SPRITE_NORMAL);
        }
        self.initialized = true;
        0
    }

    pub fn reset(&mut self) {
        for record in &mut self.records {
            *record = PopupRecord::default();
        }
        self.next_popup_index = 0;
    }

    /// `ScriptViewerPopupOwnerView::Update` (0x42B6F0).
    pub fn update(&mut self) {
        let speed = anm_game_speed();
        for record in &mut self.records {
            if !record.active {
                continue;
            }
            record.position.y -= speed * 0.5;
            record.timer.tick();
            if record.timer.current > POPUP_LIFETIME {
                record.active = false;
            }
        }
    }

    /// `ScriptViewerPopupOwnerView::EmitValuePopup` (0x42B9C0).
    pub fn emit_value_popup(&mut self, position: Float3, value: i32, color: u32) {
        if self.next_popup_index >= POPUP_EMIT_COUNT as i32 {
            self.next_popup_index = 0;
        }
        if self.records.is_empty() {
            return;
        }
        let index = self.next_popup_index as usize;
        let record = &mut self.records[index];
        record.active = true;
        let mut count = 0usize;
        if value >= 0 {
            let mut remaining = value;
            while remaining != 0 && count < record.digits.len() {
                record.digits[count] = (remaining % 10) as u8;
                count += 1;
                remaining /= 10;
            }
        } else {
            record.digits[0] = 10;
            count = 1;
        }
        if count == 0 {
            record.digits[0] = 0;
            count = 1;
        }
        record.digit_count = count as u8;
        record.color = color;
        record.timer.set_current(0);
        record.position = position;
        self.next_popup_index += 1;
    }

    /// `ScriptViewerPopupOwnerView::Draw` (0x42B780).
    pub fn draw(
        &mut self,
        anm: &mut AnmManager,
        rec: &mut Recorder,
        player_position: Float3,
    ) {
        let Some(digit_anm) = self.digit_anm else {
            return;
        };
        let mut vm = AnmVm::default();
        vm.anm_file = Some(digit_anm);
        for record in &self.records {
            if !record.active {
                continue;
            }
            let spacing = if record.timer.current < 8 {
                if record.timer.subframe > 0.0 {
                    POPUP_DIGIT_SPACING / record.timer.subframe
                } else {
                    POPUP_DIGIT_SPACING
                }
            } else {
                POPUP_DIGIT_SPACING
            };
            vm.position_offset.x = record.position.x
                - i32::from(record.digit_count) as f32 * spacing * 0.5
                + POPUP_WORLD_OFFSET_X;
            vm.position_offset.y = record.position.y + POPUP_WORLD_OFFSET_Y;
            let base_color = Color::from_argb(record.color);
            let dx = player_position.x - record.position.x;
            let dy = player_position.y - record.position.y;
            let distance = (dy * dy + dx * dx) as i32;
            let alpha = popup_alpha(distance);
            let count = (record.digit_count as usize).min(record.digits.len());
            for index in (0..count).rev() {
                let digit = record.digits[index];
                let sprite_index = popup_digit_sprite(record.timer.current, digit);
                if anm.set_sprite(&mut vm, sprite_index) != 0 {
                    continue;
                }
                let mut color = base_color;
                color.a = alpha as u8;
                vm.primary_color = color;
                vm.flags |= 8;
                anm.draw_external_vm(&mut vm, rec);
                vm.position_offset.x += spacing;
            }
        }
    }
}

/// `GameCreateOwner42B660`: construct the popup owner, initialize tasks and
/// digit VM, and clean it up on initialization failure.
pub fn create_popup_owner(
    chain: &mut Chain,
    digit_anm: Option<LoadedId>,
    anm: &mut AnmManager,
) -> Option<Box<PopupManager>> {
    let mut owner = Box::new(PopupManager::new(digit_anm));
    if owner.initialize(chain, digit_anm, anm) != 0 {
        return None;
    }
    Some(owner)
}

pub fn popup_alpha(distance: i32) -> i32 {
    if distance > 4096 {
        208
    } else if distance > 1024 {
        80 + ((distance - 1024) << 7) / 3072
    } else {
        80
    }
}

pub fn popup_digit_sprite(timer_current: i32, digit: u8) -> i32 {
    if timer_current >= 52 && digit != 10 {
        if timer_current < 56 {
            i32::from(digit) + POPUP_SPRITE_FLASH_A
        } else {
            i32::from(digit) + POPUP_SPRITE_FLASH_B
        }
    } else {
        i32::from(digit) + POPUP_SPRITE_NORMAL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_digits_colors_and_wrap_index() {
        let mut popups = PopupManager::new(None);
        popups.emit_value_popup(Float3::new(12.0, 34.0, 0.0), 12340, 0xffff_ff00);
        let record = popups.records[0];
        assert!(record.active);
        assert_eq!(record.value_digits(), vec![0, 4, 3, 2, 1]);
        assert_eq!(record.digit_count, 5);
        assert_eq!(record.color, 0xffff_ff00);
        assert_eq!(record.position, Float3::new(12.0, 34.0, 0.0));
        assert_eq!(record.timer.current, 0);

        popups.emit_value_popup(Float3::ZERO, 0, 0xffff_ffff);
        assert_eq!(popups.records[1].value_digits(), vec![0]);
        popups.emit_value_popup(Float3::ZERO, -1, 0xffff_ff40);
        assert_eq!(popups.records[2].value_digits(), vec![10]);

        // Insertions wrap at 720 while the record array has 723 entries.
        popups.next_popup_index = 0x2cf;
        popups.emit_value_popup(Float3::ZERO, 7, 0xffff_ffff);
        assert_eq!(popups.records[0x2cf].value_digits(), vec![7]);
        popups.emit_value_popup(Float3::ZERO, 8, 0xffff_ffff);
        assert_eq!(popups.next_popup_index, 1);
        assert_eq!(popups.records[0].value_digits(), vec![8]);
        assert!(popups.records[0x2d0].value_digits().is_empty());
    }

    #[test]
    fn update_drifts_upward_and_expires_after_sixty_ticks() {
        let mut popups = PopupManager::new(None);
        popups.emit_value_popup(Float3::new(0.0, 100.0, 0.0), 50, 0xffff_ffff);
        for _ in 0..60 {
            popups.update();
        }
        assert!(popups.records[0].active);
        assert_eq!(popups.records[0].timer.current, 60);
        assert!((popups.records[0].position.y - 70.0).abs() < 1e-4);
        popups.update();
        assert!(!popups.records[0].active);
        assert_eq!(popups.records[0].timer.current, 61);
    }

    #[test]
    fn alpha_and_sprite_selection_follow_timer_phases() {
        assert_eq!(popup_alpha(0), 80);
        assert_eq!(popup_alpha(1024), 80);
        assert_eq!(popup_alpha(1025), 80);
        assert_eq!(popup_alpha(4096), 80 + ((3072) << 7) / 3072);
        assert_eq!(popup_alpha(4097), 208);
        assert_eq!(popup_digit_sprite(0, 3), 199);
        assert_eq!(popup_digit_sprite(51, 3), 199);
        assert_eq!(popup_digit_sprite(52, 3), 210);
        assert_eq!(popup_digit_sprite(55, 10), 206);
        assert_eq!(popup_digit_sprite(56, 3), 220);
    }

    #[test]
    fn popup_owner_initialize_registers_disabled_tasks_and_vm() {
        let mut chain = Chain::new();
        let mut anm = AnmManager::new();
        let owner = create_popup_owner(&mut chain, None, &mut anm).expect("unexpected unwrap");
        assert!(owner.initialized);
        assert_eq!(owner.update_task, Some(chain.calc_list()[0].id));
        assert_eq!(owner.draw_task, Some(chain.draw_list()[0].id));
        assert_eq!(chain.calc_list()[0].prio, 15);
        assert_eq!(chain.draw_list()[0].prio, 35);
        assert_eq!(chain.calc_list()[0].flags & FLAG_ENABLED, 0);
        assert_eq!(chain.draw_list()[0].flags & FLAG_ENABLED, 0);
        assert_eq!(owner.popup_vm.flags & 7, 7);
        assert_eq!(owner.popup_vm.anm_file, None);
        assert_eq!(owner.popup_vm.active_sprite_index, -1);
    }
}
