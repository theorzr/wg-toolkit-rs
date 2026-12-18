//! The `tool` commands, working on files offline without running any app: decoding
//! base proxy captures, and reading the game's own battle replays.

mod replay;
mod drive;
mod spawns;

use std::path::Path;

use crate::{CliResult, ToolArgs, ToolCommand};


pub fn run(args: ToolArgs, game_dir: &Path) -> CliResult<()> {
    match args.cmd {
        ToolCommand::Replay(args) => replay::run(args, game_dir),
        ToolCommand::Drive(args) => drive::run(args, game_dir),
        ToolCommand::Spawns(args) => spawns::run(args, game_dir),
    }
}
