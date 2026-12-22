//! A base app of the development manager, in a child process.

use std::net::{SocketAddr, SocketAddrV4};
use std::ffi::OsString;
use std::path::Path;
use std::iter;
use std::io;

use tracing::{info, warn};
use clap::Parser;

use crate::child::ChildApp;
use crate::Cli;


/// A base app of the development manager.
#[derive(Debug)]
pub struct DevBase {
    /// Where it is bound.
    addr: SocketAddrV4,
    /// Its process.
    child: ChildApp,
    /// Whether it runs: it registered with the manager.
    running: bool,
    /// Whether it drains: it was told to, or unregistered from the manager.
    draining: bool,
}

impl DevBase {

    /// Check base apps' arguments, as `app base` reads them after its game's directory,
    /// an address and the manager's link.
    pub fn check_args(
        game_dir: &Path,
        base_args: &[OsString],
        addr: SocketAddrV4,
        manager_link: SocketAddr,
    ) -> Result<(), clap::Error> {
        let command_line = iter::once(OsString::from("wot"))
            .chain(command_args(game_dir, base_args, addr, manager_link));
        Cli::try_parse_from(command_line).map(|_| ())
    }

    /// Start a base app from this program's file, `app base` loading the game from this
    /// directory, bound at this address, linking with the manager there, given these
    /// other arguments.
    pub fn start(
        exe: &Path,
        game_dir: &Path,
        base_args: &[OsString],
        addr: SocketAddrV4,
        manager_link: SocketAddr,
    ) -> io::Result<Self> {

        let child = ChildApp::start(
            exe,
            command_args(game_dir, base_args, addr, manager_link),
            &addr.port().to_string(),
        )?;

        Ok(Self {
            addr,
            child,
            running: false,
            draining: false,
        })

    }

    /// Where it is bound.
    pub fn addr(&self) -> SocketAddrV4 {
        self.addr
    }

    /// Whether its process exited, which it logs.
    pub fn exited(&mut self) -> bool {
        self.child.exited().is_some()
    }

    /// Tell it whether it is registered with the manager now: it runs once it is, and
    /// drains once it no longer is, on SIGTERM from anyone.
    pub fn registered(&mut self, registered: bool) {
        self.draining |= self.running && !registered;
        self.running |= registered;
    }

    /// Whether it runs: it registered with the manager.
    pub fn running(&self) -> bool {
        self.running
    }

    /// Whether it drains: it was told to, or unregistered from the manager.
    pub fn draining(&self) -> bool {
        self.draining
    }

    /// Have it drain, on SIGTERM, see `BaseServer::drain`.
    pub fn drain(&mut self) {

        if let Err(e) = self.child.terminate() {
            warn!(port = self.addr.port(), "Failed to drain a base app: {e}");
            return;
        }

        self.draining = true;
        info!(port = self.addr.port(), "Told a base app to drain");

    }

}

/// The arguments of `app base`, after the program's name, loading the game from this
/// directory, bound at this address, linking with the manager there, given these other
/// arguments.
fn command_args<'a>(
    game_dir: &'a Path,
    base_args: &'a [OsString],
    addr: SocketAddrV4,
    manager_link: SocketAddr,
) -> impl Iterator<Item = OsString> + 'a {
    [
        OsString::from("--game-dir"),
        game_dir.as_os_str().to_os_string(),
        OsString::from("app"),
        OsString::from("base"),
        OsString::from("--bind"),
        OsString::from(addr.to_string()),
        OsString::from("--login-link"),
        OsString::from(manager_link.to_string()),
    ].into_iter().chain(base_args.iter().cloned())
}
