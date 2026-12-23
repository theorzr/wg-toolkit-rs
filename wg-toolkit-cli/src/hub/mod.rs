//! The commands of the hub of a cluster, `hub`, see [`wgtk::hub`].

#[cfg(feature = "gui")]
mod gui;
mod command;
mod hub;

use super::{CliResult, HubArgs, HubCommand};


pub fn cmd_hub(args: HubArgs) -> CliResult<()> {
    match args.cmd {
        HubCommand::Run(args) => hub::cmd_hub_run(args),
        #[cfg(feature = "gui")]
        HubCommand::Gui(args) => gui::cmd_hub_gui(args),
    }
}
