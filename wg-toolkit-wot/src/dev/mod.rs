//! The development manager, `app dev`: base apps, `app base` in child processes, started
//! again from this program's file whenever that file is replaced, by a new build say.
//! The new base app takes the clients, the old one draining once the new one runs, see
//! the `link` module.
//!
//! It is no manager app of the `link` module: it links with nothing itself, its base apps
//! link with their login app on their own, the one their arguments give.

mod base;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use std::path::{Path, PathBuf};
use std::net::SocketAddrV4;
use std::ffi::OsString;
use std::sync::Arc;
use std::{env, fs};
use std::thread;

use signal_hook::consts::SIGTERM;
use tracing::{info, warn};

use crate::{init_tracing, AppDevArgs, CliResult};

use self::base::DevBase;


/// How often it looks at its program's file, and at its base apps. Our choice.
const WATCH_POLL: Duration = Duration::from_secs(1);


pub fn run(args: AppDevArgs, game_dir: &Path) -> CliResult<()> {
    init_tracing("dev-trace.jsonl")?;
    DevManager::new(args, game_dir)?.run()
}


/// The development manager, starting its base apps from every new build.
#[derive(Debug)]
pub struct DevManager {
    /// This program's file, which its base apps start from, its path as it was started:
    /// the system names the running file deleted once replaced.
    exe: PathBuf,
    /// The game's directory its base apps load the game from.
    game_dir: PathBuf,
    /// The arguments its base apps get after their address, as `app base` takes them.
    base_args: Vec<OsString>,
    /// The first of its base apps' addresses.
    first_base: SocketAddrV4,
    /// How many ports its base apps take, from the first one's on, one each: as many base
    /// apps may run at once, the newest and those still draining.
    base_ports: u16,
    /// Its base apps, the newest last.
    bases: Vec<DevBase>,
    /// The program's file its newest base app started from.
    exe_stamp: Option<ExeStamp>,
    /// The program's file as seen at the last look, when it changed since.
    seen_stamp: Option<ExeStamp>,
    /// Set on SIGTERM, which has it drain its base apps and stop.
    stop_requested: Arc<AtomicBool>,
}

/// A program's file, as far as telling it was replaced goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ExeStamp {
    /// When it was last modified.
    modified: SystemTime,
    /// Its length, in bytes.
    len: u64,
}

impl DevManager {

    /// A manager with no base app yet, stopping on SIGTERM, its base apps' arguments
    /// checked.
    pub fn new(args: AppDevArgs, game_dir: &Path) -> CliResult<Self> {

        let exe = env::current_exe()
            .map_err(|e| format!("Failed to find this program's file: {e}"))?;
        let stop_requested = Arc::new(AtomicBool::new(false));
        signal_hook::flag::register(SIGTERM, Arc::clone(&stop_requested))
            .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

        DevBase::check_args(game_dir, &args.base_args, args.bind)
            .map_err(|e| format!("Refused the base apps' arguments: {e}"))?;

        Ok(Self {
            exe,
            game_dir: game_dir.to_path_buf(),
            base_args: args.base_args,
            first_base: args.bind,
            base_ports: args.ports,
            bases: Vec::new(),
            exe_stamp: None,
            seen_stamp: None,
            stop_requested,
        })

    }

    /// Start a base app, then another whenever the program's file is replaced, draining
    /// the older ones once it runs, until stopped.
    pub fn run(mut self) -> CliResult<()> {

        info!(exe = %self.exe.display(), "Watching for new builds: {}", self.exe.display());
        self.exe_stamp = self.exe_stamp();
        self.start_base();

        loop {

            thread::sleep(WATCH_POLL);
            self.reap_bases();

            if self.stop_requested.load(Ordering::Relaxed) {
                return self.stop();
            }

            if self.exe_replaced() {
                info!("Found a new build, starting its base app");
                self.start_base();
            }

            self.drain_older_bases();

        }

    }

    /// The program's file as it is now, none while it isn't there.
    fn exe_stamp(&self) -> Option<ExeStamp> {
        let metadata = fs::metadata(&self.exe).ok()?;
        Some(ExeStamp {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
        })
    }

    /// Start a base app from the program's file, on the first port no other takes.
    fn start_base(&mut self) {

        let addr = (0..self.base_ports)
            .filter_map(|offset| self.first_base.port().checked_add(offset))
            .map(|port| SocketAddrV4::new(*self.first_base.ip(), port))
            .find(|addr| self.bases.iter().all(|base| base.addr() != *addr));

        let Some(addr) = addr else {
            warn!(bases = self.bases.len(), "Refused to start a base app: every port is taken");
            return;
        };

        match DevBase::start(&self.exe, &self.game_dir, &self.base_args, addr) {
            Ok(base) => self.bases.push(base),
            Err(e) => warn!(port = addr.port(), "Failed to start a base app: {e}"),
        }

    }

    /// Forget the base apps that exited.
    fn reap_bases(&mut self) {
        self.bases.retain_mut(|base| !base.exited());
    }

    /// Drain its base apps, then stop once they all exited.
    fn stop(mut self) -> CliResult<()> {

        info!(bases = self.bases.len(), "Stopping, on SIGTERM, once the base apps drained");
        for base in &mut self.bases {
            base.drain();
        }

        while !self.bases.is_empty() {
            thread::sleep(WATCH_POLL);
            self.reap_bases();
        }

        info!("Stopped once drained");
        Ok(())

    }

    /// Whether the program's file was replaced since its newest base app started, and
    /// stayed so since the last look, a build being written.
    fn exe_replaced(&mut self) -> bool {

        let stamp = self.exe_stamp();
        if stamp.is_none() || stamp == self.exe_stamp {
            self.seen_stamp = None;
            return false;
        }

        if stamp != self.seen_stamp {
            self.seen_stamp = stamp;
            return false;
        }

        self.exe_stamp = stamp;
        self.seen_stamp = None;
        true

    }

    /// Drain the base apps older than the newest, once it runs.
    fn drain_older_bases(&mut self) {

        let Some((newest, older)) = self.bases.split_last_mut() else { return };
        if !newest.running() {
            return;
        }

        for base in older.iter_mut().filter(|base| !base.draining()) {
            base.drain();
        }

    }

}
