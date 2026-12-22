//! TH10 item manager (`ItemManager.cpp`, `ItemManagerUpdate.cpp`,
//! `ItemManager.hpp`).
//!
//! The pool follows the original layout: 150 normal item records followed by
//! a 2048-entry ring used only for kind-8 (point/faith particle) delayed
//! spawns. Normal items spawn with a short ballistic velocity, then switch to
//! attraction toward the player either when collected inside their box,
//! passed near the player's focused/unfocused item collection bounds, or when
//! the player is near the top of the playfield. Picking up an item updates
//! power/score/faith/lives and emits HUD value-popup / power-display events.

use crate::core::anm::{AnmManager, AnmVm, LoadedId};
use crate::core::fmath;
use crate::core::game_state::GameScoreState;
use crate::core::input::FOCUS;
use crate::core::player::Player;
use crate::core::timer::Timer;
use crate::core::types::{Color, Float3};
use crate::out::drawlist::Recorder;

pub const ITEM_NORMAL_COUNT: usize = 150;
pub const ITEM_DELAYED_COUNT: usize = 2048;
pub const ITEM_POOL_SIZE: usize = ITEM_NORMAL_COUNT + ITEM_DELAYED_COUNT; // 0x896

pub const ITEM_ACTIVE_NONE: i32 = 0;
pub const ITEM_ACTIVE_GRAVITY: i32 = 1;
pub const ITEM_ACTIVE_ATTRACT_AFTER_FALL: i32 = 2;
pub const ITEM_ACTIVE_ATTRACT: i32 = 3;
pub const ITEM_ACTIVE_COLLECT_BOX: i32 = 4;
pub const ITEM_ACTIVE_DELAYED: i32 = 5;

pub const ITEM_PLAYFIELD_OFFSET_X: f32 = 224.0;
pub const ITEM_PLAYFIELD_OFFSET_Y: f32 = 16.0;

#[derive(Clone, Debug, PartialEq)]
pub enum ItemEvent {
    /// `ScriptViewerPopupOwnerView::EmitValuePopup(position, value, color)`.
    ValuePopup {
        position: Float3,
        value: i32,
        color: u32,
    },
    /// `ItemPowerDisplayOwnerView::UpdatePowerDisplay(value, percent)`.
    PowerDisplay { value: i32, percent: i32 },
    /// `EnemySoundQueueView::QueueSoundCue(cue, positionX)`.
    SoundCue { cue: i32, position_x: f32 },
    /// `EnemySoundQueueView::QueueSoundSample(id, 0)`.
    SoundSample(i32),
    /// `ItemPowerDisplayOwnerView::powerNoticeVmId` / `GuiView::specialVmId9E18`
    /// creation side effect (scripts 0x49 power overflow, 0x4b extend).
    SpecialNotice(i32),
}

/// `ItemRecordView` fields used by update/draw/spawn.
pub struct Item {
    pub vm: AnmVm,
    pub world_position: Float3,
    pub velocity: Float3,
    pub unknown_3c4: i32,
    pub timer: Timer,
    pub active: i32,
    pub kind: i32,
    pub sprite_kind: i32,
    pub attraction_speed: f32,
    pub delay_frames: i32,
}

impl Default for Item {
    fn default() -> Self {
        Self {
            vm: AnmVm::default(),
            world_position: Float3::ZERO,
            velocity: Float3::ZERO,
            unknown_3c4: 0,
            timer: Timer::new(),
            active: 0,
            kind: 0,
            sprite_kind: 0,
            attraction_speed: 0.0,
            delay_frames: 0,
        }
    }
}

fn from_angle_magnitude(angle: f32, magnitude: f32) -> Float3 {
    Float3::new(
        fmath::cos_f(angle) * magnitude,
        fmath::sin_f(angle) * magnitude,
        0.0,
    )
}

fn gui_score_add(score: &mut GameScoreState, amount: i32) {
    score.score = score.score.wrapping_add(amount / 10);
    if score.score >= 1_000_000_000 {
        score.score = 999_999_999;
    }
}

fn item_outside_box(item: Float3, box_min: Float3, box_max: Float3) -> bool {
    box_min.x > item.x || box_min.y > item.y || box_max.x < item.x || box_max.y < item.y
}

fn angle_to_player(player: &Player, position: Float3) -> f32 {
    let dx = player.draw_position.x - position.x;
    let dy = player.draw_position.y - position.y;
    if dy == 0.0 && dx == 0.0 {
        fmath::PI * 0.5
    } else {
        fmath::atan2_f(dy, dx)
    }
}

/// `ItemManagerView` (0x21CEC0 bytes in the original).
pub struct ItemManager {
    pub items: Vec<Item>,
    pub animated_item_count: i32,
    pub delayed_item_cursor: i32,
    pub delayed_spawn_requests: i32,
    pub primary_resource: Option<LoadedId>,
    pub events: Vec<ItemEvent>,
}

impl Default for ItemManager {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ItemManager {
    pub fn new(primary_resource: Option<LoadedId>) -> Self {
        Self {
            items: (0..ITEM_POOL_SIZE).map(|_| Item::default()).collect(),
            animated_item_count: 0,
            delayed_item_cursor: 0,
            delayed_spawn_requests: 0,
            primary_resource,
            events: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        for item in &mut self.items {
            *item = Item::default();
        }
        self.animated_item_count = 0;
        self.delayed_item_cursor = 0;
        self.delayed_spawn_requests = 0;
        self.events.clear();
    }

    pub fn active_count(&self) -> i32 {
        self.items.iter().filter(|item| item.active != 0).count() as i32
    }

    fn start_item_vm(&self, anm: &mut AnmManager, item: &mut Item, script: i32) {
        let mut fresh = AnmVm::default();
        fresh.position = Float3::ZERO;
        fresh.position_offset = Float3::ZERO;
        fresh.alternate_position = Float3::ZERO;
        fresh.glyph_width = 0x10;
        fresh.glyph_height = 0x10;
        item.vm = fresh;
        if let Some(loaded) = self.primary_resource {
            anm.start_loaded_script_ref(&mut item.vm, loaded, script);
        }
    }

    /// `ItemManagerView::Spawn` (0x41BB00).
    #[allow(clippy::too_many_arguments, clippy::manual_clamp)]
    pub fn spawn(
        &mut self,
        anm: &mut AnmManager,
        player_power: i16,
        position: Float3,
        mut kind: i32,
        color: u32,
        angle: f32,
        magnitude: f32,
    ) {
        if kind != 8 {
            let Some(slot) = (0..ITEM_NORMAL_COUNT).find(|&i| self.items[i].active == 0) else {
                return;
            };
            let previous_kind = self.items[slot].kind;
            {
                let item = &mut self.items[slot];
                item.active = ITEM_ACTIVE_GRAVITY;
                item.world_position = position;
                if item.world_position.x <= -192.0 {
                    item.world_position.x = -192.0;
                } else if item.world_position.x >= 192.0 {
                    item.world_position.x = 192.0;
                }
                let mut velocity = from_angle_magnitude(angle, magnitude);
                velocity.z = 0.0;
                item.velocity = velocity;
                item.timer.set_current(0);
                item.unknown_3c4 = 0;
            }
            if player_power >= 100 {
                match kind {
                    10 | 11 => kind = 5,
                    1 | 4 => kind = 9,
                    _ => {}
                }
            }
            let clamped_position = self.items[slot].world_position;
            if previous_kind == 3
                && let Some(loaded) = self.primary_resource
            {
                anm.create_vm_at_world(loaded, 0x189, clamped_position, 0);
            }
            let script = if kind == 10 {
                0x177
            } else if kind == 11 {
                0x17a
            } else {
                kind.wrapping_add(0x176)
            };
            let sprite_kind = if kind == 10 {
                1
            } else if kind == 11 {
                4
            } else {
                kind
            };
            {
                let item = &mut self.items[slot];
                item.kind = kind;
                item.sprite_kind = sprite_kind;
                let mut vm = AnmVm::default();
                vm.position = Float3::ZERO;
                vm.position_offset = Float3::ZERO;
                vm.alternate_position = Float3::ZERO;
                vm.glyph_width = 0x10;
                vm.glyph_height = 0x10;
                if let Some(loaded) = self.primary_resource {
                    anm.start_loaded_script_ref(&mut vm, loaded, script);
                }
                vm.primary_color = Color::from_bgra_bytes(color.to_le_bytes());
                item.vm = vm;
            }
            return;
        }
        let cursor = self.delayed_item_cursor as usize;
        let slot = ITEM_NORMAL_COUNT + cursor;
        self.delayed_spawn_requests = self.delayed_spawn_requests.wrapping_add(1);
        let requests = self.delayed_spawn_requests;
        if self.items[slot].active == 0 {
            let delay_frames = if requests >= 1024 {
                (cursor as i32 % 32) + 16
            } else if requests >= 512 {
                (cursor as i32 % 16) + 8
            } else if requests >= 256 {
                (cursor as i32 % 8) + 4
            } else {
                cursor as i32 % 4
            };
            let item = &mut self.items[slot];
            item.delay_frames = delay_frames;
            item.kind = 8;
            item.sprite_kind = 8;
            item.active = ITEM_ACTIVE_DELAYED;
            item.world_position = position;
            let mut velocity = from_angle_magnitude(angle, magnitude);
            velocity.z = 0.0;
            item.velocity = velocity;
            item.timer.set_current(0);
            item.unknown_3c4 = 0;
        }
        self.delayed_item_cursor = (self.delayed_item_cursor + 1) % ITEM_DELAYED_COUNT as i32;
    }

    /// `ItemManagerView::ConvertPowerItems` (0x41B980).
    pub fn convert_power_items(&mut self, anm: &mut AnmManager) {
        for index in 0..ITEM_NORMAL_COUNT {
            let active = self.items[index].active;
            let kind = self.items[index].kind;
            if active == 0 || (kind != 1 && kind != 4) {
                continue;
            }
            let position = self.items[index].world_position;
            self.items[index].active = 0;
            self.spawn(
                anm,
                0,
                position,
                9,
                0xffff_ffff,
                -fmath::PI * 0.5,
                2.2,
            );
            if let Some(loaded) = self.primary_resource {
                anm.create_vm_at_world(loaded, 0x189, position, 0);
            }
        }
    }

    /// `ItemManagerUpdateBody` (0x41AFD0).
    pub fn update(
        &mut self,
        anm: &mut AnmManager,
        player: &mut Player,
        score: &mut GameScoreState,
        input_word: u16,
        difficulty: i32,
        auto_collect: bool,
    ) {
        self.delayed_spawn_requests = 0;
        self.animated_item_count = 0;
        let mut convert_power_items = false;
        let timer_scale = 1.0f32; // g_PlayerTimerScale initialized to 1.0
        let value_08 = player.option_data.value_08;

        for index in 0..ITEM_POOL_SIZE {
            let active = self.items[index].active;
            if active == 0 {
                continue;
            }
            if active == ITEM_ACTIVE_DELAYED {
                self.items[index].delay_frames -= 1;
                if self.items[index].delay_frames < 0 {
                    self.items[index].active = ITEM_ACTIVE_ATTRACT_AFTER_FALL;
                    let kind = self.items[index].kind;
                    let mut item = std::mem::take(&mut self.items[index]);
                    self.start_item_vm(anm, &mut item, kind.wrapping_add(0x176));
                    self.items[index] = item;
                }
                continue;
            }

            let mut go_to_attract = false;
            let player_near_top = player.runtime_state != 2
                && player.runtime_state != 4
                && player.draw_position.y < 128.0;
            if active == ITEM_ACTIVE_GRAVITY {
                if player_near_top || auto_collect {
                    self.items[index].attraction_speed = value_08;
                    self.items[index].active = ITEM_ACTIVE_ATTRACT;
                    go_to_attract = true;
                } else {
                    let item = &mut self.items[index];
                    item.world_position.x += item.velocity.x * timer_scale;
                    item.world_position.y += item.velocity.y * timer_scale;
                    item.world_position.z += item.velocity.z * timer_scale;
                    item.velocity.y += timer_scale * 0.03;
                    if item.velocity.y >= 0.0 {
                        item.velocity.x = 0.0;
                    }
                    if item.velocity.y > 2.0 {
                        item.velocity.y = 2.0;
                    }
                    if item.world_position.y > 472.0 {
                        item.active = 0;
                        continue;
                    }
                }
            } else if active == ITEM_ACTIVE_ATTRACT_AFTER_FALL {
                let item = &mut self.items[index];
                item.world_position.x += item.velocity.x * timer_scale;
                item.world_position.y += item.velocity.y * timer_scale;
                item.world_position.z += item.velocity.z * timer_scale;
                item.velocity.y += timer_scale * 0.03;
                if item.velocity.y >= 0.0 {
                    item.attraction_speed = value_08;
                    item.active = ITEM_ACTIVE_ATTRACT;
                    go_to_attract = true;
                }
                if !go_to_attract && item.world_position.y > 472.0 {
                    item.active = 0;
                    score.add_rank(-4);
                    continue;
                }
            } else if active == ITEM_ACTIVE_ATTRACT {
                go_to_attract = true;
            }

            if go_to_attract {
                let item = &mut self.items[index];
                let dx = player.draw_position.x - item.world_position.x;
                let dy = player.draw_position.y - item.world_position.y;
                let angle = if dy == 0.0 && dx == 0.0 {
                    fmath::PI * 0.5
                } else {
                    fmath::atan2_f(dy, dx)
                };
                let mut velocity = from_angle_magnitude(angle, item.attraction_speed);
                velocity.z = item.velocity.z;
                item.velocity = velocity;
                item.world_position.x += item.velocity.x * timer_scale;
                item.world_position.y += item.velocity.y * timer_scale;
                item.world_position.z += item.velocity.z * timer_scale;
                if item.attraction_speed < 12.0 {
                    item.attraction_speed += 0.2;
                }
                if player.runtime_state == 4 {
                    item.active = ITEM_ACTIVE_GRAVITY;
                    item.velocity.x = 0.0;
                    item.velocity.y = 0.0;
                }
            } else if active == ITEM_ACTIVE_COLLECT_BOX {
                let item = &mut self.items[index];
                let speed = item.attraction_speed;
                let angle = angle_to_player(player, item.world_position);
                let mut velocity = from_angle_magnitude(angle, speed);
                velocity.z = item.velocity.z;
                item.velocity = velocity;
                item.world_position.x += item.velocity.x * timer_scale;
                item.world_position.y += item.velocity.y * timer_scale;
                item.world_position.z += item.velocity.z * timer_scale;
                if item.attraction_speed < 12.0 {
                    item.attraction_speed += 0.2;
                }
                if player.runtime_state == 4 {
                    item.active = ITEM_ACTIVE_GRAVITY;
                    item.velocity.x = 0.0;
                    item.velocity.y = 0.0;
                }
            }

            if player.runtime_state == 2 {
                self.animate_item(anm, index);
                continue;
            }

            let item_position = self.items[index].world_position;
            let pickup_min = Float3::new(
                player.draw_position.x - player.extent1.x * 0.5,
                player.draw_position.y - player.extent1.y * 0.5,
                0.0,
            );
            let pickup_max = Float3::new(
                player.draw_position.x + player.extent1.x * 0.5,
                player.draw_position.y + player.extent1.y * 0.5,
                0.0,
            );
            if !item_outside_box(item_position, pickup_min, pickup_max) {
                let kind = self.items[index].kind;
                let position = item_position;
                let request_convert =
                    self.apply_pickup(anm, player, score, kind, position, difficulty);
                self.items[index].active = 0;
                self.events.push(ItemEvent::SoundCue {
                    cue: 20,
                    position_x: position.x,
                });
                convert_power_items |= request_convert;
                continue;
            }

            if self.items[index].active != ITEM_ACTIVE_COLLECT_BOX
                && self.items[index].active != ITEM_ACTIVE_ATTRACT
            {
                let focused = input_word & FOCUS != 0;
                let (box_min, box_max) = if focused {
                    (
                        Float3::new(
                            player.draw_position.x - player.extent2.x,
                            player.draw_position.y - player.extent2.y,
                            0.0,
                        ),
                        Float3::new(
                            player.draw_position.x + player.extent2.x,
                            player.draw_position.y + player.extent2.y,
                            0.0,
                        ),
                    )
                } else {
                    (
                        Float3::new(
                            player.draw_position.x - player.extent1.x,
                            player.draw_position.y - player.extent1.y,
                            0.0,
                        ),
                        Float3::new(
                            player.draw_position.x + player.extent1.x,
                            player.draw_position.y + player.extent1.y,
                            0.0,
                        ),
                    )
                };
                if !item_outside_box(item_position, box_min, box_max) {
                    let speed = player.option_data.value_08;
                    let item = &mut self.items[index];
                    item.active = ITEM_ACTIVE_COLLECT_BOX;
                    item.attraction_speed = speed * 0.333_333_34;
                }
            }

            self.animate_item(anm, index);
        }

        if convert_power_items {
            self.convert_power_items(anm);
        }
    }

    fn animate_item(&mut self, anm: &mut AnmManager, index: usize) {
        let item = &mut self.items[index];
        anm.execute_standalone_vm(&mut item.vm);
        item.timer.previous = item.timer.current;
        let scale = crate::core::timer::anm_game_speed();
        if scale > 0.99 && scale < 1.01 {
            item.timer.current = item.timer.current.wrapping_add(1);
            item.timer.subframe += 1.0;
        } else {
            item.timer.subframe += scale;
            item.timer.current = item.timer.subframe as i32;
        }
        self.animated_item_count += 1;
    }

    fn apply_pickup(
        &mut self,
        anm: &mut AnmManager,
        player: &mut Player,
        score: &mut GameScoreState,
        kind: i32,
        position: Float3,
        difficulty: i32,
    ) -> bool {
        let mut convert_power_items = false;
        match kind {
            1 | 10 => {
                let result = score.add_power(1);
                let power = i32::from(score.power);
                self.events.push(ItemEvent::PowerDisplay {
                    value: power / 20,
                    percent: ((power % 20) * 100) / 20,
                });
                if result.overshot {
                    self.events.push(ItemEvent::SpecialNotice(0x49));
                }
                if result.threshold_crossed {
                    player.rebuild_options(anm, score.power);
                    self.events.push(ItemEvent::ValuePopup {
                        position,
                        value: -1,
                        color: 0xffff_ff40,
                    });
                    self.events.push(ItemEvent::SoundCue {
                        cue: 29,
                        position_x: position.x,
                    });
                    score.add_rank(12);
                    score.extend_faith_timer(60);
                    if score.power >= 100 {
                        convert_power_items = true;
                    }
                } else {
                    self.events.push(ItemEvent::ValuePopup {
                        position,
                        value: power / 2,
                        color: 0xffff_4040,
                    });
                    score.extend_faith_timer(60);
                }
            }
            2 => {
                let (pickup_score, rank_delta) = if player.draw_position.y < 144.0 {
                    let scaled_faith = score.faith.wrapping_mul(10);
                    let score_value = scaled_faith - scaled_faith % 10;
                    self.events.push(ItemEvent::ValuePopup {
                        position,
                        value: score_value,
                        color: 0xffff_ff00,
                    });
                    (score_value, 8)
                } else {
                    let distance_scale =
                        (player.draw_position.y - 144.0) / (448.0 - 144.0);
                    let reduction = (distance_scale
                        * (score.faith as f32 * 0.5 - 5000.0)) as i32;
                    let mut value = score.faith.wrapping_mul(10) / 2 - reduction;
                    value -= value % 10;
                    self.events.push(ItemEvent::ValuePopup {
                        position,
                        value,
                        color: 0xffff_ffff,
                    });
                    (value, 1)
                };
                score.add_rank(rank_delta);
                gui_score_add(score, pickup_score);
                score.extend_faith_timer(100);
            }
            5 => {
                let pickup_score = score.faith.wrapping_mul(10);
                self.events.push(ItemEvent::ValuePopup {
                    position,
                    value: pickup_score,
                    color: 0xffff_ff00,
                });
                score.add_rank(8);
                gui_score_add(score, pickup_score);
                score.extend_faith_timer(100);
            }
            3 => {
                let amount = match difficulty {
                    0 | 1 => 5000,
                    2 => 8000,
                    _ => 10000,
                };
                self.events.push(ItemEvent::ValuePopup {
                    position,
                    value: amount,
                    color: 0xff00_ff00,
                });
                score.add_faith(amount);
                score.extend_faith_timer(120);
            }
            8 => {
                score.add_faith(10);
                score.extend_faith_timer(3);
                gui_score_add(score, 10);
            }
            9 => {
                self.events.push(ItemEvent::ValuePopup {
                    position,
                    value: 100,
                    color: 0xff00_ff00,
                });
                score.add_faith(100);
                score.extend_faith_timer(60);
            }
            4 | 11 => {
                let result = score.add_power(20);
                let power = i32::from(score.power);
                self.events.push(ItemEvent::PowerDisplay {
                    value: power / 20,
                    percent: ((power % 20) * 100) / 20,
                });
                if result.overshot {
                    self.events.push(ItemEvent::SpecialNotice(0x49));
                }
                if result.threshold_crossed {
                    player.rebuild_options(anm, score.power);
                    self.events.push(ItemEvent::ValuePopup {
                        position,
                        value: -1,
                        color: 0xffff_ff40,
                    });
                    self.events.push(ItemEvent::SoundCue {
                        cue: 29,
                        position_x: position.x,
                    });
                    score.add_rank(24);
                    if score.power >= 100 {
                        convert_power_items = true;
                    }
                    score.extend_faith_timer(20);
                } else {
                    self.events.push(ItemEvent::ValuePopup {
                        position,
                        value: power / 2,
                        color: 0xffff_4040,
                    });
                    score.extend_faith_timer(20);
                }
            }
            7 => {
                let extended = score.add_lives(1);
                score.add_rank(256);
                if extended {
                    self.events.push(ItemEvent::SoundSample(0x2c));
                    self.events.push(ItemEvent::SpecialNotice(0x4b));
                }
            }
            _ => {}
        }
        convert_power_items
    }

    /// `ItemManagerView::Draw` (0x41B8E0).
    pub fn draw(&mut self, anm: &mut AnmManager, rec: &mut Recorder) {
        for item in &mut self.items {
            if item.active == 0 {
                continue;
            }
            item.vm.position.x = item.world_position.x + ITEM_PLAYFIELD_OFFSET_X;
            item.vm.position.y = item.world_position.y + ITEM_PLAYFIELD_OFFSET_Y;
            item.vm.position.z = item.world_position.z;
            if item.vm.position.y < 8.0 {
                let distance = item.vm.position.y - 8.0;
                item.vm.position.y = 24.0;
                if distance >= 32.0 {
                    item.vm.primary_color.a = 0xff;
                } else {
                    let value = (255.0f32 * (distance / 32.0)) as i32;
                    item.vm.primary_color.a = value as u8;
                }
                if i32::from(item.vm.active_sprite_index) != item.sprite_kind + 0x161 {
                    let sprite = item.sprite_kind + 0x160;
                    let _ = anm.set_sprite(&mut item.vm, sprite);
                }
            } else if i32::from(item.vm.active_sprite_index) != item.sprite_kind + 0x158 {
                let sprite = item.sprite_kind + 0x157;
                let _ = anm.set_sprite(&mut item.vm, sprite);
                item.vm.primary_color.a = 0xff;
            }
            anm.draw_external_vm(&mut item.vm, rec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::player::Player;
    use crate::formats::sht::PlayerOptionData;

    fn test_player() -> Player {
        let mut raw = vec![0u8; 0x120];
        raw[4..8].copy_from_slice(&2.0f32.to_le_bytes());
        raw[8..12].copy_from_slice(&6.0f32.to_le_bytes());
        raw[12..16].copy_from_slice(&28.0f32.to_le_bytes());
        raw[16..20].copy_from_slice(&4.5f32.to_le_bytes());
        raw[20..24].copy_from_slice(&2.0f32.to_le_bytes());
        raw[24..28].copy_from_slice(&3.181_98f32.to_le_bytes());
        raw[28..32].copy_from_slice(&1.414_21f32.to_le_bytes());
        let data = PlayerOptionData::parse(raw).expect("unexpected unwrap");
        Player::new(data, 0, 0, 0)
    }

    #[test]
    fn spawn_clamps_x_and_sets_kind_scripts() {
        let mut items = ItemManager::new(None);
        let mut anm = AnmManager::new();
        items.spawn(
            &mut anm,
            0,
            Float3::new(-500.0, 100.0, 0.0),
            1,
            0xffff_ffff,
            0.0,
            2.2,
        );
        assert_eq!(items.items[0].active, ITEM_ACTIVE_GRAVITY);
        assert_eq!(items.items[0].world_position.x, -192.0);
        assert_eq!(items.items[0].kind, 1);
        assert_eq!(items.items[0].sprite_kind, 1);
        assert!((items.items[0].velocity.x - 2.2).abs() < 1e-4);
    }

    #[test]
    fn high_power_converts_power_and_faith_items() {
        let mut items = ItemManager::new(None);
        let mut anm = AnmManager::new();
        items.spawn(&mut anm, 100, Float3::new(0.0, 100.0, 0.0), 1, u32::MAX, 0.0, 2.2);
        items.spawn(&mut anm, 100, Float3::new(0.0, 110.0, 0.0), 10, u32::MAX, 0.0, 2.2);
        assert_eq!(items.items[0].kind, 9);
        assert_eq!(items.items[1].kind, 5);
    }

    #[test]
    fn delayed_kind8_ring_spawns_and_releases() {
        let mut items = ItemManager::new(None);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        let mut score = GameScoreState::default();
        for i in 0..6 {
            items.spawn(
                &mut anm,
                0,
                Float3::new(i as f32, 100.0, 0.0),
                8,
                u32::MAX,
                -fmath::PI * 0.5,
                0.6,
            );
        }
        assert_eq!(items.delayed_item_cursor, 6);
        assert_eq!(items.items[ITEM_NORMAL_COUNT].active, ITEM_ACTIVE_DELAYED);
        assert_eq!(items.delayed_spawn_requests, 6);
        assert_eq!(items.items[ITEM_NORMAL_COUNT].delay_frames, 0);
        items.update(&mut anm, &mut player, &mut score, 0, 1, false);
        // delayFrames 0 decrements to -1 and enters the falling state.
        assert_eq!(
            items.items[ITEM_NORMAL_COUNT].active,
            ITEM_ACTIVE_ATTRACT_AFTER_FALL
        );
    }

    #[test]
    fn gravity_and_attract_move_toward_player_and_pickup_scores() {
        let mut items = ItemManager::new(None);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        player.draw_position = Float3::new(0.0, 100.0, 0.0);
        let mut score = GameScoreState::default();
        score.faith = 10000;
        items.spawn(
            &mut anm,
            0,
            Float3::new(0.0, 100.0, 0.0),
            2,
            u32::MAX,
            0.0,
            0.0,
        );
        items.update(&mut anm, &mut player, &mut score, 0, 1, false);
        assert_eq!(items.items[0].active, 0);
        // At y<144: scaled faith 100000, minus mod10 = 100000; score +10000.
        assert_eq!(score.score, 10000);
        assert_eq!(score.rank, 8);
        assert!(items.events.iter().any(|e| matches!(e, ItemEvent::SoundCue { cue: 20, .. })));
    }

    #[test]
    fn power_pickup_updates_power_and_threshold_event() {
        let mut items = ItemManager::new(None);
        let mut anm = AnmManager::new();
        let mut player = test_player();
        player.draw_position = Float3::new(0.0, 200.0, 0.0);
        let mut score = GameScoreState::default();
        score.power = 19;
        items.spawn(&mut anm, 0, Float3::new(0.0, 200.0, 0.0), 1, u32::MAX, 0.0, 0.0);
        items.update(&mut anm, &mut player, &mut score, 0, 1, false);
        assert_eq!(score.power, 20);
        assert_eq!(items.items[0].active, 0);
        assert!(items.events.iter().any(|e| matches!(e, ItemEvent::SoundCue { cue: 29, .. })));
        assert!(items.events.iter().any(|e| matches!(e, ItemEvent::PowerDisplay { value: 1, percent: 0 })));
    }
}
