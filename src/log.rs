//! Match log: one line per decision point, truncated at match start.

use std::{cell::RefCell, fs::File, io::Write};

/// The log file name: the package name with `.log`.
fn log_name() -> String {
    format!("{}.log", env!("CARGO_PKG_NAME"))
}

/// Append-only text log beside the game executable's working directory.
/// Decision points only (a build issued or failed, a race scouted), so the
/// file stays small even in long matches.
pub struct Logger {
    file: RefCell<Option<File>>,
}

impl Logger {
    /// Creates the file (under `bw_data/bwapi-data` beside the game root,
    /// the deploy layout, otherwise beside the current directory),
    /// discarding the previous match's log. Errors stay silent: logging
    /// must never break the bot.
    pub fn open() -> Logger {
        let name = log_name();
        let file = File::create(format!("bw_data/bwapi-data/{name}"))
            .or_else(|_| File::create(&name))
            .ok();
        Logger { file: RefCell::new(file) }
    }

    /// Writes one stamped line and flushes at once, so a crash keeps the
    /// log readable up to the last decision.
    pub fn line(&self, frame: i32, message: &str) {
        if let Some(file) = self.file.borrow_mut().as_mut() {
            let _ = writeln!(file, "[{frame}] {message}");
            let _ = file.flush();
        }
    }
}
