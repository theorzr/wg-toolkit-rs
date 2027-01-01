//! What the command line tools of `wgtk-cli`, each a program of its own, share.
//!
//! They are made to be piped together: each reads its standard input if not given a file, and prints what other programs
//! read easily unless on a terminal, see [`HumanArgs`].

use std::io::{self, IsTerminal, Read};
use std::path::Path;
use std::fs;

use clap::Args;

use wgtk::program::ProgramResult;


/// For whom a tool prints.
#[derive(Debug, Args)]
pub struct HumanArgs {
    /// Optionally force human readable mode or not.
    ///
    /// This is automatically enabled if stdout is a terminal, so it's automatically
    /// disabled when piping in your shell to a file or another program. This makes
    /// interoperability with UNIX like programs easier. Human readable output cannot
    /// be easily parsed!
    #[arg(short = 'H', long)]
    pub human: Option<bool>,
}

impl HumanArgs {

    /// Whether the output is for someone to read, rather than another program.
    pub fn is_human(&self) -> bool {
        self.human.unwrap_or_else(|| io::stdout().is_terminal())
    }

}

/// Read a file, or the standard input without one.
pub fn read_input(file: Option<&Path>) -> ProgramResult<Vec<u8>> {
    match file {
        Some(path) => {
            fs::read(path).map_err(|e| format!("Failed to read file at {path:?}: {e}"))
        }
        None => {
            let mut content = Vec::new();
            io::stdin().read_to_end(&mut content).map_err(|e| format!("Failed to read content from stdin: {e}"))?;
            Ok(content)
        }
    }
}
