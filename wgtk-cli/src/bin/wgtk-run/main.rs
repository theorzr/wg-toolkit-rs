//! Programs run together, the apps of a server say, each again from its new builds, see the `command` module.

mod command;

use std::sync::atomic::{AtomicBool, Ordering};
use std::process::ExitCode;
use std::time::Duration;
use std::{io, thread};
use std::sync::Arc;

use tracing::info;
use clap::Parser;

use wgtk::program::{self, ProgramResult};

use command::StartedCommand;


/// How often the commands are looked at. Our choice.
const POLL_PERIOD: Duration = Duration::from_millis(100);


/// Run programs together, the apps of a server say, and again from their new builds.
///
/// Each command is quoted as a whole, quotes within keeping an argument's spaces. It is started
/// again from each new build of its program. The new one runs for 10 seconds before the old one
/// is told to stop: a base app then drains while the new one takes the clients, so give it a
/// range of ports. A command that can't run twice at once, its only port being taken, is stopped,
/// then started again. On SIGTERM, it tells them all to stop, and runs until they did:
///
///   $ wgtk-run wgtk-login 'wgtk-wot base --bind 127.0.0.1:20017-20020'
///
/// Start a command with a number, such as 2*, to run that many of it, each with a port of
/// its own from the range. It needs twice as many ports to replace them all at once:
/// those finding none wait for one to be free. One that exits by itself is only started
/// again from the next build.
///
///   $ wgtk-run wgtk-login '2* wgtk-wot base --bind 127.0.0.1:20017-20020'
#[derive(Debug, Parser)]
#[command(version, author, disable_help_subcommand = true, max_term_width = 100)]
#[command(verbatim_doc_comment)]
pub struct Cli {
    /// The commands to run, as many times each as its prefix says, such as 2*, or once.
    #[arg(required = true, value_name = "COMMAND")]
    pub commands: Vec<String>,
}


fn main() -> ExitCode {
    program::exit(run(Cli::parse()))
}

/// Run the commands until told to stop, then until they all exited, a base app draining taking its
/// time.
fn run(args: Cli) -> ProgramResult<()> {

    let mut commands = args.commands.iter()
        .map(|command| StartedCommand::new(command))
        .collect::<ProgramResult<Vec<_>>>()?;

    tracing_subscriber::fmt()
        .with_env_filter(program::log_filter())
        .with_writer(io::stderr)
        .init();

    let stop_requested = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop_requested))
        .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

    let mut stopping = false;
    loop {

        for command in &mut commands {
            command.poll();
        }

        if stop_requested.load(Ordering::Relaxed) && !stopping {
            info!("Stopping every command");
            stopping = true;
            commands.iter_mut().for_each(StartedCommand::stop);
        }

        if stopping && commands.iter().all(StartedCommand::is_stopped) {
            info!("Stopped with every command");
            return Ok(());
        }

        thread::sleep(POLL_PERIOD);

    }

}
