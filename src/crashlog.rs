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

impl log::Log for Tee {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.level() <= log::Level::Warn || self.inner.enabled(m)
    }

    fn log(&self, r: &log::Record<'_>) {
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
