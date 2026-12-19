//! The processes the window runs, the server or a setup step, their output going to
//! their consoles.

use std::process::{Child, Command, ExitStatus, Stdio};
use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::{io, thread};

use eframe::egui;

use super::console::{ConsoleRoute, GuiConsoles};


/// A process the window runs.
#[derive(Debug)]
pub struct GuiProcess {
    /// Where its output goes.
    route: ConsoleRoute,
    /// Its process.
    process: Child,
    /// Whether it was asked to stop.
    stop_requested: bool,
}

impl GuiProcess {

    /// Start this command, its output going to the consoles of this route, the window
    /// repainted at each line. On Unix, it leads a process group of its own, its
    /// children's too, so that it is killed with them.
    pub fn start(
        mut command: Command,
        route: ConsoleRoute,
        consoles: &Arc<GuiConsoles>,
        ctx: &egui::Context,
    ) -> io::Result<Self> {

        let command_line = command_line(&command);
        command
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);

        let mut process = command.spawn()?;
        consoles.started(&route, &command_line, process.id());

        if let Some(stdout) = process.stdout.take() {
            forward_output(stdout, false, route.clone(), Arc::clone(consoles), ctx.clone());
        }
        if let Some(stderr) = process.stderr.take() {
            forward_output(stderr, true, route.clone(), Arc::clone(consoles), ctx.clone());
        }

        Ok(Self { route, process, stop_requested: false })

    }

    /// Where its output goes.
    pub fn route(&self) -> &ConsoleRoute {
        &self.route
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

/// A command as typed in a terminal, its arguments with spaces quoted.
fn command_line(command: &Command) -> String {
    std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|arg| arg.to_string_lossy().to_string())
        .map(|arg| if arg.is_empty() || arg.contains(' ') { format!("\"{arg}\"") } else { arg })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Read this output of a process, its standard error if this says so, line by line, into
/// its consoles, on a thread of its own, repainting the window at each line.
fn forward_output(
    output: impl Read + Send + 'static,
    from_stderr: bool,
    route: ConsoleRoute,
    consoles: Arc<GuiConsoles>,
    ctx: egui::Context,
) {
    thread::spawn(move || {

        let mut reader = BufReader::new(output);
        let mut line = Vec::new();
        loop {

            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }

            consoles.push(&route, &String::from_utf8_lossy(&line), from_stderr);
            ctx.request_repaint();

        }

    });
}
