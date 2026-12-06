//! Match log: one line per decision point, truncated at match start.

use std::{cell::RefCell, fs::File, io::Write};

/// The log file name: the package name with `.log`.
fn log_name() -> String {
    format!("{}.log", env!("CARGO_PKG_NAME"))
}

/// Append-only text log, opened in `bwapi-data` beside the current
/// directory. Decision points only (a build issued or failed, a race
/// scouted), so the file stays small even in long matches.
pub struct Logger {
    file: RefCell<Option<File>>,
}

impl Logger {
    /// Creates the file in `bwapi-data` under the current directory,
    /// falling back to the directory itself. Truncates the previous
    /// match's log. Errors stay silent: logging must never break the bot.
    pub fn open() -> Logger {
        Logger::open_named(&log_name())
    }

    /// Opens a log with the given file name, truncated. Same placement
    /// rules as `open`.
    pub fn open_named(name: &str) -> Logger {
        let file = File::create(format!("bwapi-data/{name}"))
            .or_else(|_| File::create(name))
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

    /// Writes one line as is and flushes. For logs with their own frame
    /// formatting.
    pub fn raw(&self, message: &str) {
        if let Some(file) = self.file.borrow_mut().as_mut() {
            let _ = writeln!(file, "{message}");
            let _ = file.flush();
        }
    }
}
