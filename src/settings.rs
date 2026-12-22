//! Developer/test switches read from `TH10_*` environment variables.
//!
//! Player settings live in the original `th10.cfg`, edited in-game under
//! Options; there is no port-specific settings file.

use std::path::PathBuf;

#[derive(Clone, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per independent developer switch"
)]
pub struct Settings {
    pub save_dir: Option<PathBuf>,
    pub game_dir: Option<PathBuf>,
    pub font: Option<String>,
    pub seed: Option<u16>,
    pub stage: Option<usize>,
    pub stage_frame: u32,
    pub character: Option<u8>,
    pub shot: Option<u8>,
    pub difficulty: Option<i32>,
    pub replay: Option<String>,
    pub replay_speed: u8,
    pub replay_save: Option<u32>,
    pub input: Option<String>,
    pub invuln: bool,
    pub unlock: bool,
    pub turbo: u32,
    pub se_log: bool,
    pub drawlog: Option<String>,
    pub no_audio: bool,
    pub audio_started: bool,
    pub shot_frame: Option<u64>,
    pub shot_size: Option<(u32, u32)>,
    pub session_rng: Option<i64>,
    pub session_dump: Option<(i64, i64)>,
    pub session_pb: bool,
    /// Automated verification harness hooks (`tools/verify_gameplay.rs`).
    pub headless: bool,
    pub fast_frames: bool,
    pub fast_boot: bool,
    pub dump_frame: Option<PathBuf>,
    pub dump_at_frame: Option<u64>,
    pub exit_after_frames: Option<u64>,
    pub script_keys: Option<String>,
}

pub(crate) fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn bool_env_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

pub(crate) fn env_bool(name: &str) -> bool {
    env(name).is_some_and(|v| bool_env_value(&v))
}

pub(crate) fn env_parse<T: std::str::FromStr>(name: &str) -> Option<T> {
    let v = env(name)?;
    match v.parse() {
        Ok(x) => Some(x),
        Err(_) => {
            log::warn!("{name}={v}: invalid value; ignored");
            None
        }
    }
}

impl Settings {
    pub fn from_env() -> Self {
        let mut s = Self {
            no_audio: std::env::var_os("TH10_NO_AUDIO").is_some(),
            audio_started: true,
            ..Self::default()
        };
        s.game_dir = env("TH10_DIR").map(PathBuf::from);
        s.font = env("TH10_FONT");
        s.seed = env_parse("TH10_SEED");
        s.stage = env_parse("TH10_STAGE");
        s.stage_frame = env_parse("TH10_STAGE_FRAME").unwrap_or(0);
        s.character = env_parse("TH10_CHARACTER");
        s.shot = env_parse("TH10_SHOT_TYPE");
        s.difficulty = env_parse("TH10_DIFFICULTY");
        s.replay = env("TH10_REPLAY");
        s.replay_speed = env_parse("TH10_REPLAY_SPEED").unwrap_or(0);
        s.replay_save = env_parse("TH10_REPLAY_SAVE");
        s.input = env("TH10_INPUT");
        s.invuln = env_bool("TH10_INVULN");
        s.unlock = env_bool("TH10_UNLOCK");
        s.turbo = env_parse("TH10_TURBO").unwrap_or(0);
        s.se_log = env_bool("TH10_SE_LOG");
        s.drawlog = env("TH10_DRAWLOG");
        s.shot_frame = env_parse("TH10_SHOT");
        if let Some(v) = env("TH10_SHOT_SIZE") {
            let size = v.split_once('x').and_then(|(a, b)| {
                Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?))
            });
            match size {
                Some(sz) => s.shot_size = Some(sz),
                None => log::warn!("TH10_SHOT_SIZE={v}: expected WxH; ignored"),
            }
        }
        s.session_rng = env_parse("TH10_SESSION_RNG");
        if let Some(v) = env("TH10_SESSION_DUMP") {
            let pair = v.split_once('-').and_then(|(a, b)| {
                Some((a.trim().parse::<i64>().ok()?, b.trim().parse::<i64>().ok()?))
            });
            match pair {
                Some(p) => s.session_dump = Some(p),
                None => log::warn!("TH10_SESSION_DUMP={v}: expected A-B; ignored"),
            }
        }
        s.session_pb = env_bool("TH10_SESSION_PB");
        s.headless = env_bool("TH10_HEADLESS");
        s.fast_frames = env_bool("TH10_FAST_FRAMES");
        s.fast_boot = env_bool("TH10_FAST_BOOT");
        s.dump_frame = env("TH10_DUMP_FRAME").map(PathBuf::from);
        s.dump_at_frame = env_parse("TH10_DUMP_AT_FRAME");
        s.exit_after_frames = env_parse("TH10_EXIT_AFTER_FRAMES");
        s.script_keys = env("TH10_SCRIPT_KEYS");
        s
    }

    pub fn for_game(dir: PathBuf) -> Self {
        let mut s = Self::from_env();
        s.game_dir = Some(dir.clone());
        s.save_dir = Some(dir);
        s
    }

    pub fn is_tool_run(&self) -> bool {
        self.shot_frame.is_some()
    }
}

pub fn test_game_dir() -> Option<PathBuf> {
    let dir = crate::settings::env("TH10_DIR")?;
    let path = PathBuf::from(dir);
    crate::startup::is_game_dir(&path).then_some(path)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boolean_env_values_accept_truthy_spellings_only() {
        for text in ["1", "true", "TRUE", "on", "yes", " Yes "] {
            assert!(bool_env_value(text), "{text} should be true");
        }
        for text in ["0", "false", "off", "no", "", "2"] {
            assert!(!bool_env_value(text), "{text} should be false");
        }
    }
}
