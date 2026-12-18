//! The `tool drive` commands, on drives: how the real server moved one vehicle, see
//! `base::physics::captured`. Extracting them from battle replays, replaying them
//! through our physics to tell how far from the real server it ends, and drawing how.

mod extract;
mod harness;
mod render;

use std::path::Path;

use crate::{CliResult, ToolDriveArgs, ToolDriveCommand};


pub fn run(args: ToolDriveArgs, game_dir: &Path) -> CliResult<()> {
    match args.cmd {
        ToolDriveCommand::Extract(args) => extract::run(args, game_dir),
        ToolDriveCommand::Harness(args) => harness::run(args, game_dir),
        ToolDriveCommand::Render(args) => render::run(args, game_dir),
    }
}
