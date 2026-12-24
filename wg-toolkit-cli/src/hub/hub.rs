//! The hub of a cluster, `hub run`, and the commands it runs beside it, see the `command`
//! module.

use std::sync::atomic::{AtomicBool, Ordering};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::io;

use mio::{Events, Interest, Poll, Token};
use tracing::info;

use wgtk::hub::{Hub, HubListener, HUB_POLL};

use crate::{CliResult, HubRunArgs};

use super::command::StartedCommand;


pub fn cmd_hub_run(args: HubRunArgs) -> CliResult<()> {

    let commands = args.start.iter()
        .map(|command| StartedCommand::new(command))
        .collect::<CliResult<Vec<_>>>()?;

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::builder()
            .with_default_directive(tracing::level_filters::LevelFilter::INFO.into())
            .from_env_lossy())
        .with_writer(io::stderr)
        .init();

    let hub_listener = HubListener::bind(args.bind)
        .map_err(|e| format!("Failed to bind the hub at {}: {e}", args.bind))?;

    // Without commands, SIGTERM stops it at once.
    if commands.is_empty() {
        return Hub::new(hub_listener).run()
            .map_err(|e| format!("Failed to run the hub: {e}"));
    }

    let stop_requested = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop_requested))
        .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

    CommandHub {
        hub_bind: local_addr(hub_listener.addr()),
        hub: Hub::new(hub_listener),
        commands,
    }.run(&stop_requested).map_err(|e| format!("Failed to run the hub: {e}"))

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
    hub_bind: SocketAddr,
    /// The hub.
    hub: Hub,
    /// The commands.
    commands: Vec<StartedCommand>,
}

impl CommandHub {

    /// Run the hub and its commands until told to stop, then until they all exited: it
    /// still serves those taking their time, a base app draining say.
    fn run(mut self, stop_requested: &AtomicBool) -> io::Result<()> {

        let mut poll = Poll::new()?;
        let mut poll_events = Events::with_capacity(64);
        poll.registry().register(&mut self.hub, Token(0), Interest::READABLE)?;

        let mut stopping = false;
        loop {

            for command in &mut self.commands {
                command.poll(&self.hub, self.hub_bind);
            }

            if stop_requested.load(Ordering::Relaxed) && !stopping {
                info!("Stopping every command");
                stopping = true;
                self.commands.iter_mut().for_each(StartedCommand::stop);
            }

            if stopping && self.commands.iter().all(StartedCommand::is_stopped) {
                info!("Stopped with every command");
                return Ok(());
            }

            while self.hub.next_event().is_some() {}

            match poll.poll(&mut poll_events, Some(HUB_POLL)) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => {}
            }

        }

    }

}
