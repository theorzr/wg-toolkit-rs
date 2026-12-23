//! The commands of the links between the apps of a cluster, see [`wgtk::link`].

#[cfg(feature = "gui")]
mod gui;
mod command;
mod hub;

use super::{CliResult, LinkArgs, LinkCommand};


pub fn cmd_link(args: LinkArgs) -> CliResult<()> {
    match args.cmd {
        LinkCommand::Hub(args) => hub::cmd_link_hub(args),
        #[cfg(feature = "gui")]
        LinkCommand::Gui(args) => gui::cmd_link_gui(args),
    }
}
