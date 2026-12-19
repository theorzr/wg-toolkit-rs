//! The apps an app starts from this program's file, each in a child process: the
//! development manager's base apps, and those of the cluster commands.

use std::process::{Child, Command, ExitStatus};
use std::ffi::OsString;
use std::path::Path;
use std::io;

use tracing::{info, warn};


/// An app in a child process.
#[derive(Debug)]
pub struct ChildApp {
    /// What it is named in the log, its port say.
    name: String,
    /// Its process.
    process: Child,
    /// How its process exited, once it did.
    status: Option<ExitStatus>,
}

impl ChildApp {

    /// Start an app from this program's file with these arguments, after the program's
    /// name, its log printed to the same terminal, each line after its own name.
    pub fn start(
        exe: &Path,
        args: impl IntoIterator<Item = OsString>,
        name: &str,
    ) -> io::Result<Self> {

        let process = Command::new(exe)
            .args(args)
            .spawn()?;

        info!(name, pid = process.id(), "Started an app");
        Ok(Self { name: name.to_string(), process, status: None })

    }

    /// What it is named in the log.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How its process exited, if it did, which it logs once.
    pub fn exited(&mut self) -> Option<ExitStatus> {

        if self.status.is_some() {
            return self.status;
        }

        match self.process.try_wait() {
            Ok(Some(status)) => {
                info!(name = %self.name, %status, "An app exited");
                self.status = Some(status);
                self.status
            }
            Ok(None) => None,
            Err(e) => {
                warn!(name = %self.name, "Failed to wait for an app: {e}");
                None
            }
        }

    }

    /// Send its process SIGTERM, which has a base app drain, and the others stop, unless
    /// it exited.
    #[cfg(unix)]
    pub fn terminate(&self) -> io::Result<()> {

        if self.status.is_some() {
            return Ok(());
        }

        let pid = libc::pid_t::try_from(self.process.id())
            .map_err(|_| io::Error::other("invalid pid"))?;
        // SAFETY: kill only sends a signal, to a process of ours.
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }

    }

    /// Stop its process, which can't be sent SIGTERM here.
    #[cfg(not(unix))]
    pub fn terminate(&self) -> io::Result<()> {
        Err(io::Error::other(format!("no SIGTERM to send process {}", self.process.id())))
    }

}
