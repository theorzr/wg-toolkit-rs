//! The `drive` commands, on drives: how the real server moved one vehicle, see
//! `base::battle::physics::captured`. Extracting them from battle replays, replaying them
//! through our physics to tell how far from the real server it ends, and drawing how.

mod extract;
mod harness;
mod render;

use std::path::Path;

use wgtk::program::ProgramResult;

use crate::{DriveArgs, DriveCommand};


pub fn run(args: DriveArgs, game_dir: &Path) -> ProgramResult<()> {
    match args.cmd {
        DriveCommand::Extract(args) => extract::run(args, game_dir),
        DriveCommand::Harness(args) => harness::run(args, game_dir),
        DriveCommand::Render(args) => render::run(args, game_dir),
    }
}
