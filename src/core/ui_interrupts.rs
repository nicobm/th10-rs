//! Game UI VM transition helpers (`GameUiVmInterrupts.cpp`).
//!
//! `MainSupervisorView` is overlaid as `GameUiVmTransitionView`, carrying a
//! loaded transition ANM and a transition state plus three globally shared
//! VM ids and a reset indicator. The transition creates three layer-15 VMs
//! from scripts 0/1/2, positions them through `SetVmPosition`, and sends
//! interrupt 1 or 2 to the three roots and their children.

use crate::core::anm::{AnmManager, LoadedId};
use crate::core::types::Float3;

pub const GAME_UI_TRANSITION_VM_COUNT: usize = 3;
pub const GAME_UI_TRANSITION_LAYER: u32 = 15;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GameUiVmTransitionOwner {
    pub transition_anm: Option<LoadedId>,
    pub transition_state: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GameUiVmTransitionGlobals {
    pub vm_ids: [u32; GAME_UI_TRANSITION_VM_COUNT],
    pub reset_indicator: i32,
}

impl Default for GameUiVmTransitionGlobals {
    fn default() -> Self {
        Self {
            vm_ids: [0; GAME_UI_TRANSITION_VM_COUNT],
            reset_indicator: 0,
        }
    }
}

impl GameUiVmTransitionGlobals {
    /// `GameUiVmTransitionView::Initialize` (0x420F30).
    pub fn initialize(
        &mut self,
        owner: &mut GameUiVmTransitionOwner,
        anm: &mut AnmManager,
        position: Float3,
    ) {
        if owner.transition_state != 0 {
            return;
        }
        let Some(resource) = owner.transition_anm else {
            return;
        };
        for (script, slot) in self.vm_ids.iter_mut().enumerate() {
            let vm_slot = anm.allocate_vm();
            anm.vms[vm_slot].vm.flags |= 0x4000_0000;
            anm.vms[vm_slot].vm.render_layer = GAME_UI_TRANSITION_LAYER;
            anm.initialize_vm(vm_slot, resource, script as i32);
            *slot = anm.add_vm(vm_slot, 0);
        }
        owner.transition_state = 1;
        for id in self.vm_ids {
            anm.set_vm_position(id, position);
        }
    }

    /// `GameUiTransitionInitializeSecondary` (0x421180): create the same
    /// three VMs when not yet initialized, then restore the transition
    /// viewport defaults if the capture ANM index is negative.
    pub fn initialize_secondary(
        &mut self,
        owner: &mut GameUiVmTransitionOwner,
        anm: &mut AnmManager,
        position: Float3,
    ) {
        if owner.transition_state == 0 {
            self.initialize(owner, anm, position);
        }
        if anm.capture_anm_index < 0 {
            anm.capture_anm_index = 8;
            anm.transition_viewport_unknown_2c = 0;
            anm.transition_viewport_unknown_30 = 0;
            anm.transition_viewport_width = 0x280;
            anm.transition_viewport_height = 0x1e0;
            anm.transition_viewport_unknown_3c = 0;
            anm.transition_viewport_unknown_40 = 0;
            anm.transition_viewport_width2 = 0x280;
            anm.transition_viewport_height2 = 0x1e0;
        }
    }

    fn send_interrupt(
        &mut self,
        owner: &mut GameUiVmTransitionOwner,
        anm: &mut AnmManager,
        interrupt: i16,
        final_state: i32,
    ) {
        if owner.transition_state == 1 {
            for id in self.vm_ids {
                if id != 0 {
                    anm.set_pending_interrupt(id, interrupt);
                }
            }
            self.vm_ids = [0; GAME_UI_TRANSITION_VM_COUNT];
            owner.transition_state = final_state;
        }
        if self.reset_indicator != 0 {
            self.reset_indicator = 0;
        }
    }

    /// `GameUiSendVmInterrupt1` (0x421070).
    pub fn send_vm_interrupt_1(
        &mut self,
        owner: &mut GameUiVmTransitionOwner,
        anm: &mut AnmManager,
    ) {
        self.send_interrupt(owner, anm, 1, 0);
    }

    /// `GameUiSendVmInterrupt2` (0x421300).
    pub fn send_vm_interrupt_2(
        &mut self,
        owner: &mut GameUiVmTransitionOwner,
        anm: &mut AnmManager,
    ) {
        self.send_interrupt(owner, anm, 2, 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded_with_three_scripts() -> (AnmManager, LoadedId) {
        let mut anm = AnmManager::new();
        let id = anm.loadeds.len();
        anm.loadeds.push(crate::core::anm::AnmLoaded {
            file_index: 7,
            path: "transition.anm".to_owned(),
            chunks: Vec::new(),
            sprites: Vec::new(),
            scripts: vec![
                std::sync::Arc::new(Vec::new()),
                std::sync::Arc::new(Vec::new()),
                std::sync::Arc::new(Vec::new()),
            ],
            textures: Vec::new(),
        });
        anm.loaded_slots[7] = Some(id);
        (anm, id)
    }

    #[test]
    fn initialize_creates_three_layer15_vms_and_positions_them() {
        let (mut anm, resource) = loaded_with_three_scripts();
        let mut owner = GameUiVmTransitionOwner {
            transition_anm: Some(resource),
            transition_state: 0,
        };
        let mut globals = GameUiVmTransitionGlobals::default();
        let position = Float3::new(11.0, 22.0, 0.0);
        globals.initialize(&mut owner, &mut anm, position);
        assert_eq!(owner.transition_state, 1);
        for id in globals.vm_ids {
            assert_ne!(id, 0);
            let slot = anm.find_vm_slot(id).expect("unexpected unwrap");
            assert_eq!(anm.vms[slot].vm.render_layer, 15);
            assert_eq!(anm.vms[slot].vm.position_offset, position);
        }
        assert_eq!(
            globals
                .vm_ids
                .iter()
                .filter(|id| anm.vm_exists(**id))
                .count(),
            3
        );
    }

    #[test]
    fn initialize_secondary_restores_capture_viewport_defaults() {
        let (mut anm, resource) = loaded_with_three_scripts();
        let mut owner = GameUiVmTransitionOwner {
            transition_anm: Some(resource),
            transition_state: 1,
        };
        let mut globals = GameUiVmTransitionGlobals::default();
        globals.initialize_secondary(&mut owner, &mut anm, Float3::ZERO);
        assert_eq!(anm.capture_anm_index, 8);
        assert_eq!(anm.transition_viewport_width, 0x280);
        assert_eq!(anm.transition_viewport_height, 0x1e0);
        assert_eq!(anm.transition_viewport_width2, 0x280);
        assert_eq!(anm.transition_viewport_height2, 0x1e0);
    }

    #[test]
    fn interrupt_helpers_publish_to_vms_clear_ids_and_update_state() {
        let (mut anm, resource) = loaded_with_three_scripts();
        let mut owner = GameUiVmTransitionOwner {
            transition_anm: Some(resource),
            transition_state: 0,
        };
        let mut globals = GameUiVmTransitionGlobals::default();
        globals.initialize(&mut owner, &mut anm, Float3::ZERO);
        let ids = globals.vm_ids;
        globals.reset_indicator = 1;
        globals.send_vm_interrupt_1(&mut owner, &mut anm);
        assert_eq!(owner.transition_state, 0);
        assert_eq!(globals.vm_ids, [0; 3]);
        assert_eq!(globals.reset_indicator, 0);
        for id in ids {
            let slot = anm.find_vm_slot(id).expect("unexpected unwrap");
            assert_eq!(anm.vms[slot].vm.pending_interrupt, 1);
        }

        owner.transition_state = 1;
        globals.vm_ids = [0; 3];
        globals.send_vm_interrupt_2(&mut owner, &mut anm);
        assert_eq!(owner.transition_state, 2);
    }
}
