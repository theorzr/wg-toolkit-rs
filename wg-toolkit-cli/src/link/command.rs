//! The commands a hub runs beside it, `link hub`'s `--start`. Each is started again
//! whenever its program's file is replaced, by a new build say. A base app is replaced
//! without a cut: the new one runs beside the old one, and once it registered with the
//! hub, the old one is told to stop, then draining. Any other command is stopped, then
//! started again.

use std::process::{Child, Command};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use std::net::SocketAddr;
use std::{env, fs};

use tracing::{info, warn};

use wgtk::link::LinkHub;

use crate::CliResult;


/// The environment variable telling the commands where the hub is.
const HUB_LINK_ENV: &str = "WGTK_HUB_LINK";
/// How often the file of a program is looked at, and how long it must stay the same to be
/// taken as built. Our choice.
const WATCH_PERIOD: Duration = Duration::from_secs(1);


/// A command running, in a process of its own.
#[derive(Debug)]
pub struct RunningCommand {
    /// What it is named in the log: its program.
    name: String,
    /// Its process.
    process: Child,
    /// Whether it registered with the hub.
    registered: bool,
    /// Whether it registered then left the hub, draining or frozen.
    left: bool,
    /// Whether it was told to stop.
    stopping: bool,
}

impl RunningCommand {

    /// Start this command, told where the hub is, see [`HUB_LINK_ENV`].
    pub fn start(args: &[String], hub_link: SocketAddr) -> CliResult<Self> {

        let name = Path::new(&args[0]).file_name()
            .map_or_else(|| args[0].clone(), |name| name.to_string_lossy().into_owned());

        let process = Command::new(&args[0])
            .args(&args[1..])
            .env(HUB_LINK_ENV, hub_link.to_string())
            .spawn()
            .map_err(|e| format!("Failed to start {}: {e}", args[0]))?;

        info!(name, pid = process.id(), "Started a command: {}", args.join(" "));
        Ok(Self {
            name,
            process,
            registered: false,
            left: false,
            stopping: false,
        })

    }

    /// Whether its process exited, which it logs.
    pub fn exited(&mut self) -> bool {
        match self.process.try_wait() {
            Ok(Some(status)) => {
                info!(name = self.name, pid = self.process.id(), %status, "A command exited");
                true
            }
            Ok(None) => false,
            Err(e) => {
                warn!(name = self.name, "Failed to wait for a command: {e}");
                false
            }
        }
    }

    /// Tell its process to stop, by SIGTERM, which has a base app drain.
    #[cfg(unix)]
    pub fn stop(&mut self) {

        self.stopping = true;
        let pid = self.process.id() as libc::pid_t;
        // SAFETY: kill only sends a signal, to a process of ours not waited for yet.
        if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
            warn!(name = self.name, "Failed to stop a command: {}", std::io::Error::last_os_error());
        }

    }

    /// Stop its process, at once: it can't be asked to here.
    #[cfg(not(unix))]
    pub fn stop(&mut self) {
        self.stopping = true;
        if let Err(e) = self.process.kill() {
            warn!(name = self.name, "Failed to stop a command: {e}");
        }
    }

}


/// A command to run, started again from each new build of its program.
#[derive(Debug)]
pub struct StartedCommand {
    /// Its program, then its arguments.
    args: Vec<String>,
    /// Its program's file.
    program: PathBuf,
    /// The program's file the newest was started from, or will be.
    stamp: Option<ProgramStamp>,
    /// The program's file as last seen, if it changed since.
    seen_stamp: Option<ProgramStamp>,
    /// When its program's file is next looked at.
    next_watch: Instant,
    /// Those running, the newest last.
    running: Vec<RunningCommand>,
    /// Whether one is to start.
    wanted: bool,
    /// Whether the last started exited before it registered, no port being free say. It
    /// is started again once another exits.
    start_failed: bool,
    /// Whether it is a base app, one having registered with the hub.
    base_app: bool,
    /// Whether it was told to stop, none being started any more.
    stopping: bool,
}

/// A program's file, as far as telling it was replaced goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProgramStamp {
    /// When it was last modified.
    modified: SystemTime,
    /// Its length, in bytes.
    len: u64,
}

impl StartedCommand {

    /// This command, its first to start, given as a shell would be: words separated by
    /// spaces, quotes keeping those within one.
    pub fn new(command: &str) -> CliResult<Self> {

        let args = shlex::split(command)
            .ok_or_else(|| format!("Expected a command with its quotes closed, got {command}"))?;
        let name = args.first()
            .ok_or("Expected a command, got none")?;
        let program = find_program(name)
            .ok_or_else(|| format!("Failed to find the program {name}"))?;

        Ok(Self {
            args,
            stamp: ProgramStamp::of(&program),
            program,
            seen_stamp: None,
            next_watch: Instant::now() + WATCH_PERIOD,
            running: Vec::new(),
            wanted: true,
            start_failed: false,
            base_app: false,
            stopping: false,
        })

    }

    /// Forget those that exited, start one if wanted, from a new build say, and stop the
    /// older ones once the newest registered with the hub.
    pub fn poll(&mut self, hub: &LinkHub, hub_link: SocketAddr) {

        self.forget_exited();

        for command in &mut self.running {
            let registered = hub.is_registered(command.process.id());
            command.left = command.registered && !registered;
            command.registered |= registered;
            self.base_app |= registered;
        }

        if self.stopping {
            return;
        }

        if self.next_watch <= Instant::now() {
            self.next_watch = Instant::now() + WATCH_PERIOD;
            self.watch_program();
        }

        // Only beside base apps handing over to it: others exit first.
        if self.wanted && self.running.iter().all(|command| command.registered) {
            self.start(hub_link);
        }

        let Some((newest, older)) = self.running.split_last_mut() else { return };
        if newest.registered {
            older.iter_mut()
                .filter(|command| !command.stopping)
                .for_each(RunningCommand::stop);
        }

    }

    /// Forget those that exited, wanting one started again if it failed to start while
    /// one of these ran.
    fn forget_exited(&mut self) {

        let exited = self.running.extract_if(.., |command| command.exited());
        for command in exited {
            if !command.registered && !command.stopping {
                self.start_failed = true;
            } else if self.start_failed {
                self.start_failed = false;
                self.wanted = true;
            }
        }

    }

    /// Look at its program's file, wanting one started once it was replaced, and stayed
    /// so since the last look, a build being written. Those that can't hand over to it,
    /// not registered with the hub, are told to stop.
    fn watch_program(&mut self) {

        let stamp = ProgramStamp::of(&self.program);
        if stamp.is_none() || stamp == self.stamp {
            self.seen_stamp = None;
        } else if stamp != self.seen_stamp {
            self.seen_stamp = stamp;
        } else {

            info!("Found a new build: {}", self.program.display());
            self.stamp = stamp;
            self.seen_stamp = None;
            self.wanted = true;

            self.running.iter_mut()
                .filter(|command| !command.registered && !command.stopping)
                .for_each(RunningCommand::stop);

        }

    }

    /// Start one.
    fn start(&mut self, hub_link: SocketAddr) {

        self.wanted = false;
        self.start_failed = false;

        match RunningCommand::start(&self.args, hub_link) {
            Ok(command) => self.running.push(command),
            Err(e) => warn!("{e}"),
        }

    }

    /// A client found no base app: if it is one, one is to start if all are stopping or
    /// left the hub.
    pub fn want_base_app(&mut self) {
        self.wanted |= self.base_app && self.running.iter().all(|command| command.stopping || command.left);
    }

    /// Tell those running to stop, none being started any more.
    pub fn stop(&mut self) {
        self.stopping = true;
        self.running.iter_mut()
            .filter(|command| !command.stopping)
            .for_each(RunningCommand::stop);
    }

    /// Whether none runs.
    pub fn is_stopped(&self) -> bool {
        self.running.is_empty()
    }

}

impl ProgramStamp {

    /// The program's file as it is now, none while it isn't there.
    fn of(program: &Path) -> Option<Self> {
        let metadata = fs::metadata(program).ok()?;
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }

}

/// The file of this program, as the system finds it: a path, or a name looked for in the
/// `PATH`.
fn find_program(program: &str) -> Option<PathBuf> {

    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.is_file().then(|| path.to_path_buf());
    }

    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(program).with_extension(env::consts::EXE_EXTENSION))
        .find(|path| path.is_file())

}


#[cfg(test)]
mod tests {

    use super::*;

    /// Quotes keep the spaces, and the backslashes when single, of an argument.
    #[test]
    fn splits_words() {

        let program = env::current_exe().unwrap().display().to_string();
        let command = StartedCommand::new(&format!(r#"'{program}' "a b"  'D:\c'"#)).unwrap();
        assert_eq!(command.args, [program.as_str(), "a b", r"D:\c"]);

        assert!(StartedCommand::new(&format!("'{program}' 'a")).is_err());
        assert!(StartedCommand::new(" ").is_err());

    }

}
