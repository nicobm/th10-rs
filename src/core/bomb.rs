//! TH10 bomb / power-transition controller
//! (`ScriptViewerBombCreate.cpp`, `ScriptViewerBombEmit.cpp`,
//! `Player.cpp::ScriptViewerBombOwnerView::StartPowerTransition`).

use crate::core::anm::{AnmManager, LoadedId};
use crate::core::bullet::BulletManager;
use crate::core::enemy::EnemyGlobals;
use crate::core::game_state::GameScoreState;
use crate::core::laser::LaserManager;
use crate::core::player::{Player, PlayerEvent};
use crate::core::timer::Timer;
use crate::core::types::Float3;

pub const BOMB_MODE_IDLE: i32 = 0;
pub const BOMB_MODE_ACTIVE: i32 = 1;

pub const BOMB_VM_VARIANT: u32 = 0;

pub struct BombController {
    pub timer: Timer,
    pub mode: i32,
    pub vm_id: u32,
    pub position: Float3,
    pub collision_radius: f32,
    pub value_40: f32,
    pub damage_mode: i32,
    pub bullet_anm: Option<LoadedId>,
}

impl Default for BombController {
    fn default() -> Self {
        Self::new(None)
    }
}

impl BombController {
    pub fn new(bullet_anm: Option<LoadedId>) -> Self {
        Self {
            timer: Timer::new(),
            mode: BOMB_MODE_IDLE,
            vm_id: 0,
            position: Float3::ZERO,
            collision_radius: 0.0,
            value_40: 0.0,
            damage_mode: 0,
            bullet_anm,
        }
    }

    pub fn reset(&mut self, anm: &mut AnmManager) {
        if self.vm_id != 0 {
            anm.mark_for_deletion(self.vm_id);
        }
        self.mode = BOMB_MODE_IDLE;
        self.vm_id = 0;
        self.position = Float3::ZERO;
        self.collision_radius = 0.0;
        self.value_40 = 0.0;
        self.damage_mode = 0;
    }

    fn special_spell_invulnerability(globals: Option<&EnemyGlobals>) -> bool {
        let Some(globals) = globals else {
            return false;
        };
        (globals.flags_378c & 1 != 0
            && (93..=96).contains(&globals.spell_id))
            || globals.spell_id == 109
    }

    /// `ScriptViewerBombOwnerView::StartPowerTransition` (0x405860).
    pub fn start_power_transition(
        &mut self,
        anm: &mut AnmManager,
        position: Float3,
        score: &mut GameScoreState,
        globals: Option<&EnemyGlobals>,
        events: &mut Vec<PlayerEvent>,
    ) -> bool {
        if self.mode != 0 {
            return false;
        }
        self.mode = BOMB_MODE_ACTIVE;
        self.timer.set_current(0);
        self.collision_radius = 32.0;
        self.value_40 = 4.0;
        self.position = position;

        let special = Self::special_spell_invulnerability(globals);
        let script = if !special {
            if score.character != 0 { 407 } else { 400 }
        } else {
            441
        };
        self.vm_id = self.bullet_anm.map_or(0, |loaded| {
            anm.create_vm_at_world(loaded, script, position, BOMB_VM_VARIANT)
        });
        events.push(PlayerEvent::SoundCue {
            cue: 38,
            position_x: position.x,
        });
        let power = i32::from(score.power);
        events.push(PlayerEvent::PowerDisplay {
            value: power / 20,
            percent: ((power % 20) * 100) / 20,
        });
        events.push(PlayerEvent::InvalidateSpellBonus);
        score.add_rank(-128);
        let spell_active = globals.is_some_and(|g| g.flags_378c & 1 != 0);
        let spell_timer = globals.map_or(0, |g| g.spell_timer.current);
        self.damage_mode = if spell_active && spell_timer >= 60 { 1 } else { 0 };
        true
    }

    /// `PlayerUpdateGate28::GetDamageAtPosition` (0x4059F0): bomb
    /// auxiliary damage layout shared with the bomb owner record.
    pub fn get_damage_at_position(
        &self,
        target_position: Float3,
        globals: &EnemyGlobals,
        character: i32,
        gate_value10_active: bool,
    ) -> i32 {
        if self.mode == 0 {
            return 0;
        }
        let spell_active = globals.flags_378c & 1 != 0;
        let dx = target_position.x - self.position.x;
        let dy = target_position.y - self.position.y;
        if dx * dx + dy * dy < self.collision_radius * self.collision_radius {
            if self.damage_mode == 0 && spell_active {
                3
            } else if spell_active || gate_value10_active {
                38
            } else {
                5
            }
        } else if spell_active {
            if self.damage_mode == 1 {
                if character != 0 { 23 } else { 26 }
            } else {
                0
            }
        } else if gate_value10_active && self.damage_mode == 0 {
            if character == 0 { 20 } else { 16 }
        } else {
            0
        }
    }

    /// `ScriptViewerBombOwnerView::EmitAuxiliary` (0x405AC0).
    pub fn emit_auxiliary(
        &mut self,
        anm: &mut AnmManager,
        bullets: &mut BulletManager,
        mut lasers: Option<&mut LaserManager>,
        player: &mut Player,
        globals: &EnemyGlobals,
    ) {
        if self.mode == 0 {
            return;
        }
        let special = Self::special_spell_invulnerability(Some(globals));
        let mode = ((!globals.flags_378c) & 1) as i32;
        let flags = if special { 0 } else { 1 };
        bullets.cancel_bullet_pattern(
            anm,
            player,
            self.position,
            self.collision_radius,
            mode,
            flags,
        );
        if let Some(lasers) = lasers.as_mut() {
            lasers.apply_pattern_cancel(
                anm,
                self.position,
                self.collision_radius,
                mode,
            );
        }
    }

    /// `ScriptViewerBombOwnerView::Update` (0x405750).
    pub fn update(
        &mut self,
        anm: &mut AnmManager,
        bullets: &mut BulletManager,
        lasers: Option<&mut LaserManager>,
        player: &mut Player,
        score: &GameScoreState,
        globals: &EnemyGlobals,
    ) {
        if self.mode == 0 {
            return;
        }
        if self.mode == 1 {
            let Some(slot) = anm.find_vm_slot(self.vm_id) else {
                self.mode = 0;
                self.vm_id = 0;
                return;
            };
            if Self::special_spell_invulnerability(Some(globals)) {
                self.position.y -= 0.5;
            } else if score.character == 0 {
                self.position.y -= 1.0;
            } else {
                self.position.y -= 1.3;
            }
            let screen = Float3::new(
                self.position.x + 224.0,
                self.position.y + 16.0,
                self.position.z,
            );
            anm.set_vm_position(self.vm_id, screen);
            self.collision_radius = anm.vms[slot].vm.scale_y;
            self.emit_auxiliary(anm, bullets, lasers, player, globals);
        }
        self.timer.tick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::game_state::GameScoreState;
    use crate::formats::sht::PlayerOptionData;

    fn test_player() -> Player {
        let data = PlayerOptionData::parse(vec![0u8; 0x120]).expect("unexpected unwrap");
        Player::new(data, 0, 0, 0)
    }

    #[test]
    fn start_transition_sets_state_events_and_rank_penalty() {
        let mut anm = AnmManager::new();
        let mut score = GameScoreState {
            character: 0,
            power: 100,
            rank: 200,
            faith: 10000,
            ..GameScoreState::default()
        };
        let mut bomb = BombController::new(None);
        let mut events = Vec::new();
        let globals = EnemyGlobals::default();
        assert!(bomb.start_power_transition(
            &mut anm,
            Float3::new(10.0, 20.0, 0.0),
            &mut score,
            Some(&globals),
            &mut events,
        ));
        assert_eq!(bomb.mode, BOMB_MODE_ACTIVE);
        assert_eq!(bomb.position, Float3::new(10.0, 20.0, 0.0));
        assert_eq!(bomb.collision_radius, 32.0);
        assert_eq!(bomb.value_40, 4.0);
        assert_eq!(bomb.damage_mode, 0);
        assert_eq!(score.rank, 200 - 128);
        assert!(events
            .iter()
            .any(|e| matches!(e, PlayerEvent::SoundCue { cue: 38, .. })));
        assert!(events.iter().any(|e| matches!(
            e,
            PlayerEvent::PowerDisplay {
                value: 5,
                percent: 0
            }
        )));
        // A second transition is rejected while active.
        assert!(!bomb.start_power_transition(
            &mut anm,
            Float3::ZERO,
            &mut score,
            Some(&globals),
            &mut events,
        ));
    }

    #[test]
    fn update_moves_vm_and_cancels_bullets() {
        let mut anm = AnmManager::new();
        let slot = anm.allocate_vm();
        let vm_id = anm.add_vm(slot, 0);
        anm.vms[slot].vm.scale_y = 24.0;
        let mut bomb = BombController::new(None);
        bomb.mode = BOMB_MODE_ACTIVE;
        bomb.vm_id = vm_id;
        bomb.position = Float3::new(0.0, 100.0, 0.0);
        bomb.collision_radius = 32.0;
        let mut bullets = BulletManager::new(None);
        bullets.bullets[0].state = 1;
        bullets.bullets[0].position = Float3::new(0.0, 100.0, 0.1);
        bullets.bullets[0].collision_width = 4.0;
        let mut player = test_player();
        let score = GameScoreState {
            character: 0,
            ..GameScoreState::default()
        };
        let globals = EnemyGlobals::default();
        bomb.update(&mut anm, &mut bullets, None, &mut player, &score, &globals);
        assert_eq!(bomb.position.y, 99.0);
        assert_eq!(bomb.collision_radius, 24.0);
        assert_eq!(bomb.timer.current, 1);
        assert_eq!(bullets.bullets[0].state, 3);
        assert_eq!(
            anm.vms[slot].vm.position_offset,
            Float3::new(224.0, 115.0, 0.0)
        );
    }

    #[test]
    fn missing_vm_clears_bomb_mode() {
        let mut anm = AnmManager::new();
        let mut bomb = BombController::new(None);
        bomb.mode = BOMB_MODE_ACTIVE;
        bomb.vm_id = 12345;
        let mut bullets = BulletManager::new(None);
        let mut player = test_player();
        let score = GameScoreState::default();
        let globals = EnemyGlobals::default();
        bomb.update(&mut anm, &mut bullets, None, &mut player, &score, &globals);
        assert_eq!(bomb.mode, 0);
        assert_eq!(bomb.vm_id, 0);
    }
    #[test]
    fn special_spell_drift_and_cancel_flags() {
        let mut anm = AnmManager::new();
        let slot = anm.allocate_vm();
        let vm_id = anm.add_vm(slot, 0);
        anm.vms[slot].vm.scale_y = 20.0;
        let mut bomb = BombController::new(None);
        bomb.mode = BOMB_MODE_ACTIVE;
        bomb.vm_id = vm_id;
        bomb.position = Float3::new(0.0, 100.0, 0.0);
        let mut bullets = BulletManager::new(None);
        // Normal cancel uses flags=1 and skips `cancelBehavior != 0`.
        bullets.bullets[0].state = 1;
        bullets.bullets[0].position = Float3::new(0.0, 100.0, 0.1);
        bullets.bullets[0].cancel_behavior = 1;
        let mut player = test_player();
        let mut globals = EnemyGlobals::default();
        let score = GameScoreState {
            character: 0,
            ..GameScoreState::default()
        };
        bomb.emit_auxiliary(&mut anm, &mut bullets, None, &mut player, &globals);
        assert_eq!(bullets.bullets[0].state, 1);

        // Special spell IDs use flags=0 (cancel everything), drift by 0.5 and
        // set damageMode when spellTimer >= 60.
        globals.flags_378c = 1;
        globals.spell_id = 93;
        globals.spell_timer.set_current(60);
        bomb.damage_mode = 1;
        bomb.emit_auxiliary(&mut anm, &mut bullets, None, &mut player, &globals);
        assert_eq!(bullets.bullets[0].state, 3);
        let mut second = BombController::new(None);
        second.mode = BOMB_MODE_ACTIVE;
        second.vm_id = vm_id;
        second.position = Float3::new(0.0, 100.0, 0.0);
        second.update(&mut anm, &mut bullets, None, &mut player, &score, &globals);
        assert_eq!(second.position.y, 100.0 - 0.5);

        // Spell id 109 is also special even when its spell flag is clear.
        let globals_109 = EnemyGlobals {
            flags_378c: 0,
            spell_id: 109,
            ..EnemyGlobals::default()
        };
        let mut third = BombController::new(None);
        third.mode = BOMB_MODE_ACTIVE;
        third.vm_id = vm_id;
        third.position = Float3::new(0.0, 100.0, 0.0);
        third.update(&mut anm, &mut bullets, None, &mut player, &score, &globals_109);
        assert_eq!(third.position.y, 100.0 - 0.5);
    }

    #[test]
    fn auxiliary_bomb_damage_follows_gate_and_spell_modes() {
        let mut bomb = BombController::new(None);
        let globals = EnemyGlobals::default();
        let target = Float3::new(0.0, 10.0, 0.0);
        bomb.position = Float3::ZERO;
        bomb.collision_radius = 32.0;
        // Idle bomb deals no damage.
        assert_eq!(
            bomb.get_damage_at_position(target, &globals, 0, true),
            0
        );
        bomb.mode = BOMB_MODE_ACTIVE;
        bomb.damage_mode = 0;
        assert_eq!(
            bomb.get_damage_at_position(target, &globals, 0, true),
            38
        );
        assert_eq!(
            bomb.get_damage_at_position(target, &globals, 0, false),
            5
        );
        // Outside circle, non-spell, damageMode 0, gate active: character-based.
        let far = Float3::new(100.0, 0.0, 0.0);
        assert_eq!(
            bomb.get_damage_at_position(far, &globals, 0, true),
            20
        );
        assert_eq!(
            bomb.get_damage_at_position(far, &globals, 1, true),
            16
        );
        assert_eq!(
            bomb.get_damage_at_position(far, &globals, 0, false),
            0
        );
        // Spell active, damageMode 0: inside 3, outside 0.
        let spell_globals = EnemyGlobals {
            flags_378c: 1,
            ..EnemyGlobals::default()
        };
        assert_eq!(
            bomb.get_damage_at_position(target, &spell_globals, 0, true),
            3
        );
        assert_eq!(
            bomb.get_damage_at_position(far, &spell_globals, 0, true),
            0
        );
        // Spell active, damageMode 1: inside 38, outside 26/23.
        bomb.damage_mode = 1;
        assert_eq!(
            bomb.get_damage_at_position(target, &spell_globals, 0, false),
            38
        );
        assert_eq!(
            bomb.get_damage_at_position(far, &spell_globals, 0, false),
            26
        );
        assert_eq!(
            bomb.get_damage_at_position(far, &spell_globals, 1, false),
            23
        );
        // damageMode 1 outside non-spell deals nothing.
        assert_eq!(
            bomb.get_damage_at_position(far, &globals, 0, true),
            0
        );
    }

    #[test]
    fn bomb_auxiliary_cancels_lasers_and_emits_items() {
        let mut anm = AnmManager::new();
        let mut bullets = BulletManager::new(None);
        let mut lasers = LaserManager::new(None);
        let mut player = test_player();
        let globals = EnemyGlobals::default();
        let request = crate::core::laser::StraightLaserRequest {
            position: Float3::new(0.0, 20.0, 0.0),
            angle: 0.0,
            maximum_length: 40.0,
            initial_length: 40.0,
            terminal_distance: 0.0,
            width: 8.0,
            speed: 0.0,
            sprite_type: 0,
            color: 0,
            flags: 0,
            commands: [crate::core::enemy::BulletTransform::default(); 18],
        };
        lasers.spawn_line(1, request, &mut anm);
        let mut bomb = BombController::new(None);
        bomb.mode = BOMB_MODE_ACTIVE;
        bomb.collision_radius = 32.0;
        bomb.position = Float3::new(0.0, 20.0, 0.0);
        bomb.damage_mode = 0;
        bomb.emit_auxiliary(&mut anm, &mut bullets, Some(&mut lasers), &mut player, &globals);
        let laser = lasers.find(1).expect("unexpected unwrap");
        assert_eq!(laser.removal_phase, 1);
        assert!(lasers
            .events
            .iter()
            .any(|event| matches!(event, crate::core::laser::LaserEvent::ItemSpawn { .. })));
    }

}
