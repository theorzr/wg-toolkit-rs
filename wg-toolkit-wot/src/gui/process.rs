//! The processes the window runs, the server or the client mod's build, their output
//! going to its log.

use std::process::{Child, Command, ExitStatus, Stdio};
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::{io, thread};

use eframe::egui;

use super::log::GuiLog;


/// A process the window runs.
#[derive(Debug)]
pub struct GuiProcess {
    /// What it is named in the log.
    name: String,
    /// Its process.
    process: Child,
    /// Whether it was asked to stop.
    stop_requested: bool,
}

impl GuiProcess {

    /// Start this command, its output going to this log, the window repainted at each
    /// line. On Unix, it leads a process group of its own, its children's too, so that it
    /// is killed with them.
    pub fn start(
        mut command: Command,
        name: &str,
        log: &Arc<GuiLog>,
        ctx: &egui::Context,
    ) -> io::Result<Self> {

        command
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);

        let mut process = command.spawn()?;
        if let Some(stdout) = process.stdout.take() {
            forward_output(stdout, Arc::clone(log), ctx.clone());
        }
        if let Some(stderr) = process.stderr.take() {
            forward_output(stderr, Arc::clone(log), ctx.clone());
        }

        log.push(&format!("[gui] Started the {name}: pid {}", process.id()));
        Ok(Self { name: name.to_string(), process, stop_requested: false })

    }

    /// What it is named in the log.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether it was asked to stop.
    pub fn stop_requested(&self) -> bool {
        self.stop_requested
    }

    /// How it exited, if it did.
    pub fn exited(&mut self) -> Option<ExitStatus> {
        self.process.try_wait().ok().flatten()
    }

    /// Ask it to stop. On Unix it is sent SIGTERM, a server's base app then draining, see
    /// `app base`. Elsewhere it is killed with its children at once, having no SIGTERM to
    /// be sent.
    pub fn stop(&mut self) -> io::Result<()> {

        self.stop_requested = true;

        #[cfg(unix)]
        {
            let pid = libc::pid_t::try_from(self.process.id())
                .map_err(|_| io::Error::other("invalid pid"))?;
            // SAFETY: kill only sends a signal, to a process of ours.
            if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        }

        #[cfg(not(unix))]
        self.kill()

    }

    /// Kill it at once, with its children.
    pub fn kill(&mut self) -> io::Result<()> {

        self.stop_requested = true;
        if self.exited().is_some() {
            return Ok(());
        }

        #[cfg(unix)]
        {
            let pid = libc::pid_t::try_from(self.process.id())
                .map_err(|_| io::Error::other("invalid pid"))?;
            // SAFETY: kill only sends a signal, to the process group of ours it leads.
            if unsafe { libc::kill(-pid, libc::SIGKILL) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        }

        #[cfg(windows)]
        {
            let status = Command::new("taskkill")
                .args(["/PID", &self.process.id().to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;

            if status.success() { Ok(()) } else { self.process.kill() }
        }

        #[cfg(not(any(unix, windows)))]
        self.process.kill()

    }

}

/// Read this output of a process, line by line, into the log, on a thread of its own,
/// repainting the window at each line.
fn forward_output(output: impl Read + Send + 'static, log: Arc<GuiLog>, ctx: egui::Context) {
    thread::spawn(move || {

        let mut reader = BufReader::new(output);
        let mut line = Vec::new();
        loop {

            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }

            log.push(&String::from_utf8_lossy(&line));
            ctx.request_repaint();

        }

    });
}
