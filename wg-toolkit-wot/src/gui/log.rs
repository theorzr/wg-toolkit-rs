//! The window's log: the output of the processes it runs, and what it did itself.

use std::collections::VecDeque;
use std::sync::Mutex;


/// How many lines the log keeps, the oldest going first. Our choice.
const LOG_LINES: usize = 5000;


/// The window's log, shared with the threads reading its processes' output.
#[derive(Debug, Default)]
pub struct GuiLog {
    /// Its lines, the oldest first.
    lines: Mutex<VecDeque<String>>,
}

impl GuiLog {

    /// Add a line, without its terminal's colors, and only its last state when it was
    /// redrawn in place, as progress bars are, after carriage returns.
    pub fn push(&self, line: &str) {

        let last_state = line.trim_end_matches(['\r', '\n']).rsplit('\r').next().unwrap_or_default();
        let line = strip_ansi(last_state);
        let mut lines = self.lines.lock().unwrap();
        if lines.len() == LOG_LINES {
            lines.pop_front();
        }

        lines.push_back(line);

    }

    /// Give its lines to this function.
    pub fn with_lines<R>(&self, f: impl FnOnce(&VecDeque<String>) -> R) -> R {
        f(&self.lines.lock().unwrap())
    }

    /// Its lines in one text, one per line.
    pub fn text(&self) -> String {
        self.with_lines(|lines| lines.iter().map(String::as_str).collect::<Vec<_>>().join("\n"))
    }

    /// Remove every line.
    pub fn clear(&self) {
        self.lines.lock().unwrap().clear();
    }

}

/// A line without its ANSI escape sequences, the colors a terminal would show.
fn strip_ansi(line: &str) -> String {

    let mut stripped = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            stripped.push(c);
        } else if chars.next() == Some('[') {
            // A control sequence ends with its first byte in `@`..=`~`.
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }

    stripped

}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn push_strips_colors() {

        let log = GuiLog::default();
        log.push("\x1b[2m2026-12-19\x1b[0m \x1b[32m INFO\x1b[0m Running on: 127.0.0.1:20016\r\n");
        assert_eq!(log.text(), "2026-12-19  INFO Running on: 127.0.0.1:20016");

    }

}
