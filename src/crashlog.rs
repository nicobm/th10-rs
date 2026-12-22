//! Failure reports for players: `th10.log` (warnings and up) and `last_error.txt`.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub const LAST_ERROR: &str = "last_error.txt";
pub const LOG_FILE: &str = "th10.log";
const LOG_MAX: u64 = 256 * 1024;
const TAIL: usize = 30;

#[derive(Default)]
struct State {
    dir: Option<std::path::PathBuf>,
    file: Option<std::fs::File>,
    written: u64,
    tail: VecDeque<String>,
}

static STATE: Mutex<State> = Mutex::new(State {
    dir: None,
    file: None,
    written: 0,
    tail: VecDeque::new(),
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Tee {
    inner: Box<dyn log::Log>,
}

impl Tee {
    pub fn install(inner: Box<dyn log::Log>, inner_max: log::LevelFilter) {
        if log::set_boxed_logger(Box::new(Tee { inner })).is_ok() {
            log::set_max_level(inner_max.max(log::LevelFilter::Warn));
        }
    }
}

// The `pulseaudio` crate's reactor logs its orderly socket close as an error (`ClientError::Disconnected`).
// The port drains/discards the stream before teardown and keeps the idle connection parked until process
// exit; real server loss during play is still reported by the audio thread's write error and stream-lost
// warnings, so only this expected shutdown record is filtered.
fn pulseaudio_shutdown_record(r: &log::Record<'_>) -> bool {
    r.level() == log::Level::Error
        && r.target() == "pulseaudio::client::reactor"
        && r.args().to_string() == "Reactor error: Client disconnected"
}

impl log::Log for Tee {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.level() <= log::Level::Warn || self.inner.enabled(m)
    }

    fn log(&self, r: &log::Record<'_>) {
        if pulseaudio_shutdown_record(r) {
            return;
        }
        if self.inner.enabled(r.metadata()) {
            self.inner.log(r);
        }
        if r.level() <= log::Level::Warn {
            record(&format!(
                "{} {} {}: {}",
                now(),
                r.level(),
                r.target(),
                r.args()
            ));
        }
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn record(line: &str) {
    let mut s = state();
    if s.tail.len() == TAIL {
        s.tail.pop_front();
    }
    s.tail.push_back(line.to_owned());
    if s.written < LOG_MAX {
        use std::io::Write;
        let n = line.len() as u64 + 1;
        if let Some(f) = s.file.as_mut()
            && writeln!(f, "{line}").is_ok()
        {
            s.written += n;
        }
    }
}

pub fn set_dir(dir: Option<&std::path::Path>) {
    let file = dir.and_then(|d| {
        std::fs::create_dir_all(d).ok()?;
        std::fs::File::create(d.join(LOG_FILE)).ok()
    });
    let mut s = state();
    s.dir = dir.map(std::path::Path::to_path_buf);
    s.file = file;
    s.written = 0;
}

pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        report("panic", &info.to_string(), Some(&bt.to_string()));
        prev(info);
    }));
}

pub fn report(kind: &str, msg: &str, detail: Option<&str>) {
    let s = state();
    let Some(dir) = &s.dir else {
        return;
    };
    use std::io::Write;
    if let Ok(mut f) = std::fs::File::create(dir.join(LAST_ERROR)) {
        let _ = writeln!(f, "th10 {kind}: {msg}");
        if let Some(d) = detail {
            let _ = writeln!(f, "\n{d}");
        }
        let _ = writeln!(f, "\nRecent warnings:");
        for line in &s.tail {
            let _ = writeln!(f, "  {line}");
        }
    }
}

pub fn log_path() -> Option<std::path::PathBuf> {
    let s = state();
    s.dir.as_ref().map(|d| d.join(LOG_FILE))
}

/// In-memory error accumulator corresponding to TH10's `GameErrorContext`
/// (`GameErrorContext.cpp`). The original uses an 0x2000-byte buffer with
/// an 0x1fff-byte append boundary and writes `log.txt` when flushed.
#[derive(Clone, Debug, Default)]
pub struct GameErrorContext {
    buffer: Vec<u8>,
    fatal: bool,
}

impl GameErrorContext {
    pub const BUFFER_LIMIT: usize = 0x1fff;
    pub const FATAL_TMP_LIMIT: usize = 0x200;
    const FLUSH_SEPARATOR: &'static str = "---------------------------------------------------------- \r\n";

    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_fatal(&self) -> bool {
        self.fatal
    }

    pub fn buffer_bytes(&self) -> &[u8] {
        &self.buffer
    }

    pub fn reset_buffer(&mut self) {
        self.buffer.clear();
    }

    fn append(&mut self, bytes: &[u8]) {
        if self.buffer.len() + bytes.len() < Self::BUFFER_LIMIT {
            self.buffer.extend_from_slice(bytes);
        }
    }

    /// `GameErrorContext::Log` (0x?): append when the complete message still
    /// fits strictly below the 0x1fff-byte boundary; return the format text.
    pub fn log<'a>(&mut self, message: &'a str) -> &'a str {
        self.append(message.as_bytes());
        message
    }

    /// `GameErrorContext::Fatal`: truncate through the original 0x200-byte
    /// temporary, append under the shared boundary, and latch the fatal bit.
    pub fn fatal<'a>(&mut self, message: &'a str) -> &'a str {
        let bytes = message.as_bytes();
        let len = bytes.len().min(Self::FATAL_TMP_LIMIT - 1);
        self.append(&bytes[..len]);
        self.fatal = true;
        message
    }

    /// `GameErrorContext::Flush`: append the separator through `Log`, then
    /// return the complete accumulated byte stream when it is non-empty.
    pub fn flush(&mut self) -> Option<Vec<u8>> {
        if self.buffer.is_empty() {
            return None;
        }
        self.log(Self::FLUSH_SEPARATOR);
        Some(self.buffer.clone())
    }

    /// Writes the flushed buffer to `path` when non-empty.
    pub fn flush_to(&mut self, path: &std::path::Path) -> std::io::Result<bool> {
        let Some(bytes) = self.flush() else {
            return Ok(false);
        };
        std::fs::write(path, bytes)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only the PulseAudio reactor's orderly-close record is filtered; real errors pass.
    #[test]
    fn pulseaudio_shutdown_record_is_filtered() {
        fn filtered(level: log::Level, target: &str, msg: &str) -> bool {
            let args = format_args!("{msg}");
            let rec = log::Record::builder()
                .args(args)
                .level(level)
                .target(target)
                .build();
            pulseaudio_shutdown_record(&rec)
        }
        assert!(filtered(
            log::Level::Error,
            "pulseaudio::client::reactor",
            "Reactor error: Client disconnected"
        ));
        assert!(!filtered(
            log::Level::Error,
            "pulseaudio::client::reactor",
            "Reactor error: I/O error"
        ));
        assert!(!filtered(
            log::Level::Error,
            "th10::audio::audio",
            "Reactor error: Client disconnected"
        ));
    }

    #[test]
    fn game_error_context_appends_up_to_original_boundary() {
        let mut context = GameErrorContext::new();
        let first = "a".repeat(GameErrorContext::BUFFER_LIMIT - 1);
        assert_eq!(context.log(&first), first);
        assert_eq!(context.buffer_bytes().len(), GameErrorContext::BUFFER_LIMIT - 1);
        // One more byte would reach 0x1fff (the NUL slot), so it is dropped.
        context.log("b");
        assert_eq!(context.buffer_bytes().len(), GameErrorContext::BUFFER_LIMIT - 1);
        context.reset_buffer();
        assert!(context.buffer_bytes().is_empty());
    }

    #[test]
    fn game_error_fatal_truncates_temporary_and_flush_writes_separator() {
        let mut context = GameErrorContext::new();
        let long = "x".repeat(GameErrorContext::FATAL_TMP_LIMIT + 40);
        assert_eq!(context.fatal(&long), long);
        assert!(context.is_fatal());
        assert_eq!(context.buffer_bytes().len(), GameErrorContext::FATAL_TMP_LIMIT - 1);

        let mut flushed = context.flush().expect("unexpected unwrap");
        let separator = GameErrorContext::FLUSH_SEPARATOR.as_bytes();
        assert!(flushed.ends_with(separator));
        assert!(flushed.starts_with(&vec![b'x'; GameErrorContext::FATAL_TMP_LIMIT - 1]));
        // Flush does not clear the buffer, matching the original.
        flushed = context.flush().expect("unexpected unwrap");
        assert!(flushed.len() > GameErrorContext::FATAL_TMP_LIMIT - 1);

        let mut empty = GameErrorContext::new();
        assert!(empty.flush().is_none());
        let path = std::env::temp_dir().join(format!(
            "th10-game-error-context-{}.txt",
            std::process::id()
        ));
        assert!(!empty.flush_to(&path).expect("unexpected unwrap"));
        assert!(!path.exists());
        assert!(context.flush_to(&path).expect("unexpected unwrap"));
        let written = std::fs::read(&path).expect("unexpected unwrap");
        assert_eq!(written, context.buffer_bytes());
        let _ = std::fs::remove_file(path);
    }
}
