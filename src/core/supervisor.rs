//! TH10 main supervisor mode graph (`SupervisorModes.cpp`,
//! `MainSupervisorView::SetNextGameMode`, `UpdateGameMode`).
//!
//! Modes are the original numeric supervisor states: 0 startup, 3 quit,
//! 4 front-end/title, 7 gameplay, 10 next stage, 11 next stage with the
//! current initialization mode, 12 replay launch, 13 restart stage, 14 ending,
//! 15 return from ending. `UpdateGameMode` returns 4 when the process should
//! terminate, otherwise 1.

pub const MODE_STARTUP: i32 = 0;
pub const MODE_STARTUP_RUNNING: i32 = 1;
pub const MODE_STARTUP_RETURNED: i32 = 2;
pub const MODE_QUIT: i32 = 3;
pub const MODE_FRONT_END: i32 = 4;
pub const MODE_GAME: i32 = 7;
pub const MODE_NEXT_STAGE: i32 = 10;
pub const MODE_CONTINUE_STAGE: i32 = 11;
pub const MODE_REPLAY: i32 = 12;
pub const MODE_RESTART_STAGE: i32 = 13;
pub const MODE_ENDING: i32 = 14;
pub const MODE_RETURN_FROM_ENDING: i32 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorAction {
    CreateStartupWorker,
    DeleteFrontEnd,
    CreateFrontEnd,
    DeleteGameManager,
    CreateGameManager(i32),
    DeleteEnding,
    CreateEnding,
    SelectNextStage,
    ReleaseModeOwners,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SupervisorStep {
    /// `UpdateGameMode` return value: 1 to keep running, 4 to exit.
    pub result: i32,
    pub actions: Vec<SupervisorAction>,
    pub transitioned: bool,
}

impl SupervisorStep {
    fn ok(transitioned: bool) -> Self {
        Self {
            result: 1,
            actions: Vec::new(),
            transitioned,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Supervisor {
    pub current_mode: i32,
    pub next_mode: i32,
    pub previous_mode: i32,
    pub new_game_session: bool,
    pub transition_counter: i32,
    pub clear_color: u32,
    pub flags: u32,
    pub update_gate: i32,
    pub unknown_398: i32,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    pub fn new() -> Self {
        Self {
            current_mode: -2,
            next_mode: 0,
            previous_mode: -2,
            new_game_session: false,
            transition_counter: 0,
            clear_color: 0,
            flags: 0,
            update_gate: 0,
            unknown_398: 0,
        }
    }

    /// `MainSupervisorView::SetNextGameMode`: when supervisor flag 0x1000
    /// is set every requested mode collapses to mode 2.
    pub fn set_next_game_mode(&mut self, mode: i32) {
        if self.flags & 0x1000 == 0 {
            self.next_mode = mode;
        } else {
            self.next_mode = MODE_STARTUP_RETURNED;
        }
    }

    /// `MainSupervisorView::UpdateGameMode`.
    ///
    /// `startup_worker_ok` is the result of creating the startup worker and
    /// `game_init_mode` is the active `GameManager::initializationMode` used
    /// by transition 11.
    pub fn update_game_mode(
        &mut self,
        startup_worker_ok: bool,
        game_init_mode: i32,
    ) -> SupervisorStep {
        if self.current_mode == self.next_mode {
            return SupervisorStep::ok(false);
        }
        let previous = self.current_mode;
        self.previous_mode = previous;
        self.clear_color = 0xff00_0000;
        let mut step = SupervisorStep::ok(true);
        match self.next_mode {
            MODE_STARTUP => {
                self.next_mode = MODE_STARTUP_RUNNING;
                if startup_worker_ok {
                    step.actions.push(SupervisorAction::CreateStartupWorker);
                } else {
                    self.next_mode = MODE_QUIT;
                    step.actions.push(SupervisorAction::ReleaseModeOwners);
                    step.result = 4;
                    return step;
                }
            }
            MODE_FRONT_END => match previous {
                7 => {
                    step.actions.push(SupervisorAction::DeleteGameManager);
                    step.actions.push(SupervisorAction::CreateFrontEnd);
                }
                1 | 2 => step.actions.push(SupervisorAction::CreateFrontEnd),
                14 => {
                    step.actions.push(SupervisorAction::DeleteEnding);
                    step.actions.push(SupervisorAction::CreateFrontEnd);
                }
                _ => {}
            },
            MODE_RETURN_FROM_ENDING => match previous {
                2 => {
                    self.next_mode = MODE_FRONT_END;
                    self.transition_counter = 3;
                    step.actions.push(SupervisorAction::CreateFrontEnd);
                }
                14 => {
                    step.actions.push(SupervisorAction::DeleteEnding);
                    self.next_mode = MODE_FRONT_END;
                    self.transition_counter = 3;
                    step.actions.push(SupervisorAction::CreateFrontEnd);
                }
                7 => {
                    step.actions.push(SupervisorAction::DeleteGameManager);
                    self.next_mode = MODE_FRONT_END;
                    self.transition_counter = 3;
                    step.actions.push(SupervisorAction::CreateFrontEnd);
                }
                _ => {
                    // Native `goto finish`: transition without owner changes.
                    self.current_mode = self.next_mode;
                    return step;
                }
            },
            MODE_GAME => {
                if previous == 4 {
                    step.actions.push(SupervisorAction::DeleteFrontEnd);
                }
                self.new_game_session = true;
                step.actions.push(SupervisorAction::CreateGameManager(0));
            }
            MODE_REPLAY => {
                if previous == 4 {
                    step.actions.push(SupervisorAction::DeleteFrontEnd);
                }
                self.next_mode = MODE_GAME;
                self.new_game_session = true;
                step.actions.push(SupervisorAction::CreateGameManager(1));
            }
            MODE_CONTINUE_STAGE => {
                let mode = game_init_mode;
                self.new_game_session = false;
                if previous == 7 {
                    step.actions.push(SupervisorAction::DeleteGameManager);
                }
                self.next_mode = MODE_GAME;
                step.actions.push(SupervisorAction::CreateGameManager(mode));
            }
            MODE_NEXT_STAGE => {
                step.actions.push(SupervisorAction::DeleteGameManager);
                self.new_game_session = true;
                self.next_mode = MODE_GAME;
                step.actions.push(SupervisorAction::SelectNextStage);
                step.actions.push(SupervisorAction::CreateGameManager(0));
            }
            MODE_RESTART_STAGE => {
                step.actions.push(SupervisorAction::DeleteGameManager);
                self.new_game_session = true;
                self.next_mode = MODE_GAME;
                step.actions.push(SupervisorAction::CreateGameManager(0));
            }
            MODE_ENDING => {
                if previous == 7 {
                    step.actions.push(SupervisorAction::DeleteGameManager);
                }
                step.actions.push(SupervisorAction::CreateEnding);
            }
            MODE_QUIT => {
                step.actions.push(SupervisorAction::ReleaseModeOwners);
                step.result = 4;
                return step;
            }
            _ => {}
        }
        self.current_mode = self.next_mode;
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_success_and_failure_paths() {
        let mut supervisor = Supervisor::new();
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(step.result, 1);
        assert_eq!(supervisor.current_mode, MODE_STARTUP_RUNNING);
        assert_eq!(step.actions, vec![SupervisorAction::CreateStartupWorker]);
        assert_eq!(supervisor.previous_mode, -2);
        assert_eq!(supervisor.clear_color, 0xff00_0000);

        let mut failed = Supervisor::new();
        let step = failed.update_game_mode(false, 0);
        assert_eq!(step.result, 4);
        assert_eq!(failed.next_mode, MODE_QUIT);
        assert_eq!(step.actions, vec![SupervisorAction::ReleaseModeOwners]);
        assert_eq!(failed.current_mode, -2);
    }

    #[test]
    fn front_end_and_game_mode_actions_follow_previous_mode() {
        let mut supervisor = Supervisor::new();
        supervisor.current_mode = 1;
        supervisor.next_mode = MODE_FRONT_END;
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(step.actions, vec![SupervisorAction::CreateFrontEnd]);
        assert_eq!(supervisor.current_mode, MODE_FRONT_END);

        supervisor.next_mode = MODE_GAME;
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(step.actions[0], SupervisorAction::DeleteFrontEnd);
        assert!(supervisor.new_game_session);
        assert_eq!(step.actions[1], SupervisorAction::CreateGameManager(0));
        assert_eq!(supervisor.current_mode, MODE_GAME);

        // Mode 12 transitions through mode 7 and creates an init-mode-1 game.
        supervisor.current_mode = MODE_FRONT_END;
        supervisor.next_mode = MODE_REPLAY;
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(step.actions[0], SupervisorAction::DeleteFrontEnd);
        assert_eq!(supervisor.next_mode, MODE_GAME);
        assert_eq!(supervisor.current_mode, MODE_GAME);
        assert_eq!(step.actions[1], SupervisorAction::CreateGameManager(1));
    }

    #[test]
    fn stage_transitions_and_ending_return_paths() {
        let mut supervisor = Supervisor::new();
        supervisor.current_mode = MODE_GAME;
        supervisor.next_mode = MODE_CONTINUE_STAGE;
        let step = supervisor.update_game_mode(true, 1);
        assert_eq!(
            step.actions,
            vec![
                SupervisorAction::DeleteGameManager,
                SupervisorAction::CreateGameManager(1)
            ]
        );
        assert!(!supervisor.new_game_session);
        assert_eq!(supervisor.current_mode, MODE_GAME);

        supervisor.next_mode = MODE_NEXT_STAGE;
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(
            step.actions,
            vec![
                SupervisorAction::DeleteGameManager,
                SupervisorAction::SelectNextStage,
                SupervisorAction::CreateGameManager(0)
            ]
        );
        assert!(supervisor.new_game_session);

        supervisor.next_mode = MODE_ENDING;
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(
            step.actions,
            vec![
                SupervisorAction::DeleteGameManager,
                SupervisorAction::CreateEnding
            ]
        );
        assert_eq!(supervisor.current_mode, MODE_ENDING);

        // Return from ending deletes the ending, returns to mode 4 and sets
        // the transition counter to 3.
        supervisor.next_mode = MODE_RETURN_FROM_ENDING;
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(
            step.actions,
            vec![
                SupervisorAction::DeleteEnding,
                SupervisorAction::CreateFrontEnd
            ]
        );
        assert_eq!(supervisor.current_mode, MODE_FRONT_END);
        assert_eq!(supervisor.transition_counter, 3);

        // Previous mode 4 hits the native goto-finish default: stays mode 15.
        supervisor.current_mode = MODE_FRONT_END;
        supervisor.next_mode = MODE_RETURN_FROM_ENDING;
        let step = supervisor.update_game_mode(true, 0);
        assert!(step.actions.is_empty());
        assert_eq!(supervisor.current_mode, MODE_RETURN_FROM_ENDING);
    }

    #[test]
    fn quit_and_flag_redirect() {
        let mut supervisor = Supervisor::new();
        supervisor.current_mode = MODE_GAME;
        supervisor.set_next_game_mode(MODE_QUIT);
        assert_eq!(supervisor.next_mode, MODE_QUIT);
        let step = supervisor.update_game_mode(true, 0);
        assert_eq!(step.result, 4);
        assert_eq!(step.actions, vec![SupervisorAction::ReleaseModeOwners]);

        supervisor.flags = 0x1000;
        supervisor.set_next_game_mode(MODE_GAME);
        assert_eq!(supervisor.next_mode, MODE_STARTUP_RETURNED);
    }
}
