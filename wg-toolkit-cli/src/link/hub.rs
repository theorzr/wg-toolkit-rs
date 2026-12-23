//! The hub of a cluster, `link hub`, and the commands it runs beside it, see the `command`
//! module.

use std::sync::atomic::{AtomicBool, Ordering};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::io;

use tracing::info;

use wgtk::link::{LinkHub, LinkHubEvent, LinkListener, LINK_POLL};

use crate::{CliResult, LinkHubArgs};

use super::command::StartedCommand;


pub fn cmd_link_hub(args: LinkHubArgs) -> CliResult<()> {

    let commands = args.start.iter()
        .map(|command| StartedCommand::new(command))
        .collect::<CliResult<Vec<_>>>()?;

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::builder()
            .with_default_directive(tracing::level_filters::LevelFilter::INFO.into())
            .from_env_lossy())
        .with_writer(io::stderr)
        .init();

    let link_listener = LinkListener::bind(args.bind)
        .map_err(|e| format!("Failed to bind the hub at {}: {e}", args.bind))?;

    // Without commands, SIGTERM stops it at once.
    if commands.is_empty() {
        LinkHub::new(link_listener).run();
        return Ok(());
    }

    let stop_requested = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop_requested))
        .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

    CommandHub {
        hub_link: local_addr(link_listener.addr()),
        hub: LinkHub::new(link_listener),
        commands,
    }.run(&stop_requested);

    Ok(())

}

/// Where a hub listening there is reached from this machine: through the loopback if it
/// listens on every address.
fn local_addr(mut addr: SocketAddr) -> SocketAddr {
    if addr.ip().is_unspecified() {
        addr.set_ip(Ipv4Addr::LOCALHOST.into());
    }
    addr
}


/// A hub, and the commands it runs.
#[derive(Debug)]
struct CommandHub {
    /// Where the commands reach the hub.
    hub_link: SocketAddr,
    /// The hub.
    hub: LinkHub,
    /// The commands.
    commands: Vec<StartedCommand>,
}

impl CommandHub {

    /// Run the hub and its commands until told to stop, then until they all exited: it
    /// still serves those taking their time, a base app draining say.
    fn run(mut self, stop_requested: &AtomicBool) {

        let mut stopping = false;
        loop {

            for command in &mut self.commands {
                command.poll(&self.hub, self.hub_link);
            }

            if stop_requested.load(Ordering::Relaxed) && !stopping {
                info!("Stopping every command");
                stopping = true;
                self.commands.iter_mut().for_each(StartedCommand::stop);
            }

            if stopping && self.commands.iter().all(StartedCommand::is_stopped) {
                info!("Stopped with every command");
                return;
            }

            self.hub.wait(LINK_POLL);
            while let Some(event) = self.hub.poll() {
                if event == (LinkHubEvent::ClientPlaced { base_app: None }) {
                    self.commands.iter_mut().for_each(StartedCommand::want_base_app);
                }
            }

        }

    }

}
