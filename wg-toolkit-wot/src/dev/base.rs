//! A base app of the development manager, in a child process.

use std::io::{self, BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::process::{Child, Command, Stdio};
use std::net::{SocketAddr, SocketAddrV4};
use std::{iter, thread};
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use tracing::{info, warn};
use clap::Parser;

use crate::Cli;


/// What a base app logs once it runs, see `BaseThread::run`.
const BASE_RUNNING_LOG: &str = "Running on: ";

/// What a base app logs once it drains, see `BaseThread::drain`.
const BASE_DRAINING_LOG: &str = "Started draining";


/// A base app of the development manager.
#[derive(Debug)]
pub struct DevBase {
    /// Where it is bound.
    addr: SocketAddrV4,
    /// Its process.
    process: Child,
    /// What its log told, shared with the thread printing it.
    state: Arc<DevBaseState>,
}

/// What a base app's log told.
#[derive(Debug, Default)]
struct DevBaseState {
    /// Whether it runs, see [`BASE_RUNNING_LOG`].
    running: AtomicBool,
    /// Whether it drains, see [`BASE_DRAINING_LOG`], or was told to.
    draining: AtomicBool,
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
    /// other arguments, its log printed after its port.
    pub fn start(
        exe: &Path,
        game_dir: &Path,
        base_args: &[OsString],
        addr: SocketAddrV4,
        manager_link: SocketAddr,
    ) -> io::Result<Self> {

        let mut process = Command::new(exe)
            .args(command_args(game_dir, base_args, addr, manager_link))
            .stdout(Stdio::piped())
            .spawn()?;

        let state = Arc::new(DevBaseState::default());
        if let Some(stdout) = process.stdout.take() {
            let thread_state = Arc::clone(&state);
            let res = thread::Builder::new()
                .name(format!("base-{}", addr.port()))
                .spawn(move || forward_log(stdout, addr.port(), &thread_state));
            if let Err(e) = res {
                warn!(port = addr.port(), "Failed to forward a base app's log: {e}");
            }
        }

        info!(port = addr.port(), pid = process.id(), "Started a base app");
        Ok(Self { addr, process, state })

    }

    /// Where it is bound.
    pub fn addr(&self) -> SocketAddrV4 {
        self.addr
    }

    /// Whether its process exited, which it logs.
    pub fn exited(&mut self) -> bool {
        match self.process.try_wait() {
            Ok(Some(status)) => {
                info!(port = self.addr.port(), %status, "A base app exited");
                true
            }
            Ok(None) => false,
            Err(e) => {
                warn!(port = self.addr.port(), "Failed to wait for a base app: {e}");
                false
            }
        }
    }

    /// Whether it runs, see [`BASE_RUNNING_LOG`].
    pub fn running(&self) -> bool {
        self.state.running.load(Ordering::Relaxed)
    }

    /// Whether it drains, see [`BASE_DRAINING_LOG`], or was told to.
    pub fn draining(&self) -> bool {
        self.state.draining.load(Ordering::Relaxed)
    }

    /// Have it drain, on SIGTERM, see `BaseThread::drain`.
    pub fn drain(&mut self) {

        if let Err(e) = terminate(&self.process) {
            warn!(port = self.addr.port(), "Failed to drain a base app: {e}");
            return;
        }

        self.state.draining.store(true, Ordering::Relaxed);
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

/// Print a base app's log, each line after its port, and tell once it runs or drains.
fn forward_log(stdout: impl io::Read, port: u16, state: &DevBaseState) {
    for line in BufReader::new(stdout).lines() {

        let Ok(line) = line else { return };
        if line.contains(BASE_RUNNING_LOG) {
            state.running.store(true, Ordering::Relaxed);
        }

        if line.contains(BASE_DRAINING_LOG) {
            state.draining.store(true, Ordering::Relaxed);
        }

        let mut out = io::stdout().lock();
        let _ = writeln!(out, "[{port}] {line}");

    }
}

/// Send SIGTERM to a process.
#[cfg(unix)]
fn terminate(process: &Child) -> io::Result<()> {
    let pid = libc::pid_t::try_from(process.id()).map_err(|_| io::Error::other("invalid pid"))?;
    // SAFETY: kill only sends a signal, to a process of ours.
    if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Stop a process, which can't be sent SIGTERM here.
#[cfg(not(unix))]
fn terminate(process: &Child) -> io::Result<()> {
    Err(io::Error::other(format!("no SIGTERM to send process {}", process.id())))
}
