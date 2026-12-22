//! The development manager, `app dev`: a manager of base apps, see [`wgtk::link`].
//! It links with a login app as a base app would, and has its own base apps, `app base`
//! in child processes linking with it, host the clients it is asked to, and those its
//! draining ones place. It starts one from this program's file as it starts, and again
//! when a client found none to host it, killed ones simply forgotten. Once
//! that file is replaced, by a new build say, a new base app starts from it and takes
//! the clients, the old one draining once the new one runs.

mod base;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use std::net::{SocketAddr, SocketAddrV4};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ffi::OsString;
use std::sync::Arc;
use std::{env, fs};
use std::thread;

use signal_hook::consts::SIGTERM;
use tracing::{debug, info, warn};

use wgtk::link::{LinkEvent, LinkListener, LinkStream, ManagerLinkEvent, ManagerLinkListener, Message, LINK_POLL};

use crate::{init_tracing, AppDevArgs, BindRange, CliResult};

use self::base::DevBase;


/// How often it looks at its program's file, and at its base apps' processes. Our
/// choice.
const WATCH_POLL: Duration = Duration::from_secs(1);



pub fn run(args: AppDevArgs, game_dir: &Path) -> CliResult<()> {

    init_tracing("dev-trace.jsonl", Some("dev"))?;

    let login_link = LinkStream::connect(args.login_link)
        .map_err(|e| format!("Failed to link with the login app: {e}"))?;
    DevManager::new(args.bind, args.base_args, login_link, game_dir)?.run()

}


/// The development manager, starting its base apps as clients come, from every new
/// build.
#[derive(Debug)]
pub struct DevManager {
    /// This program's file, which its base apps start from, its path as it was started:
    /// the system names the running file deleted once replaced.
    exe: PathBuf,
    /// The game's directory its base apps load the game from.
    game_dir: PathBuf,
    /// The arguments its base apps get after their address, as `app base` takes them.
    base_args: Vec<OsString>,
    /// Where its base apps are bound, one per port: as many base apps may run at once, the
    /// newest and those still draining.
    binds: BindRange,
    /// Its link with the login app, which it registers with as a base app.
    login_link: LinkStream,
    /// The number of players and the load last told to the login app, none when they
    /// should be told again: its base apps' players together, and the load of the least
    /// loaded, which hosts next.
    last_link_status: Option<(u32, f32)>,
    /// Where its base apps link with it.
    base_link: SocketAddr,
    /// Its links with its base apps, which host the clients it is asked to, and those its
    /// draining ones place.
    base_links: ManagerLinkListener,
    /// The ids of the login app's requests its base apps are asked, by their client's
    /// address.
    request_ids: HashMap<SocketAddr, u32>,
    /// Its base apps' processes, the newest last.
    bases: Vec<DevBase>,
    /// Whether a base app is to start.
    base_start: DevBaseStart,
    /// The program's file its newest base app started from.
    exe_stamp: Option<ExeStamp>,
    /// The program's file as seen at the last look, when it changed since.
    seen_stamp: Option<ExeStamp>,
    /// When it looks at its program's file and its base apps' processes next.
    next_watch: Instant,
    /// Set on SIGTERM, which has it drain its base apps and stop.
    stop_requested: Arc<AtomicBool>,
}

/// Whether a base app is to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DevBaseStart {
    /// None is.
    Done,
    /// One is, as the manager starts, for the next clients or for a new build.
    Wanted,
    /// One is, waiting for a free port, every one taken.
    Delayed,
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

    /// A manager linked with the login app there, its base apps bound in this range,
    /// given these arguments, checked, as `app base` takes them but its `--bind` and
    /// `--login-link`, its first base app to start, stopping on SIGTERM.
    pub fn new(
        binds: BindRange,
        base_args: Vec<OsString>,
        login_link: LinkStream,
        game_dir: &Path,
    ) -> CliResult<Self> {

        let exe = env::current_exe()
            .map_err(|e| format!("Failed to find this program's file: {e}"))?;
        let stop_requested = Arc::new(AtomicBool::new(false));
        signal_hook::flag::register(SIGTERM, Arc::clone(&stop_requested))
            .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

        let link_listener = LinkListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .map_err(|e| format!("Failed to listen for the base apps: {e}"))?;
        let base_link = link_listener.addr();

        DevBase::check_args(game_dir, &base_args, binds.first(), base_link)
            .map_err(|e| format!("Refused the base apps' arguments: {e}"))?;

        Ok(Self {
            exe,
            game_dir: game_dir.to_path_buf(),
            base_args,
            binds,
            login_link,
            last_link_status: None,
            base_link,
            base_links: ManagerLinkListener::new(link_listener),
            request_ids: HashMap::new(),
            bases: Vec::new(),
            base_start: DevBaseStart::Wanted,
            exe_stamp: None,
            seen_stamp: None,
            next_watch: Instant::now(),
            stop_requested,
        })

    }

    /// Have its base apps host the clients it is asked to, starting one now and when a
    /// client found none to host it, and another whenever the program's file is replaced while
    /// one runs, draining the older ones once it runs, until stopped.
    pub fn run(mut self) -> CliResult<()> {

        info!(exe = %self.exe.display(), "Watching for new builds: {}", self.exe.display());
        self.exe_stamp = self.exe_stamp();

        loop {

            thread::sleep(LINK_POLL);
            self.link_events();
            self.link_status();

            if self.base_start != DevBaseStart::Done {
                self.start_base();
            }

            if self.next_watch <= Instant::now() {

                self.next_watch += WATCH_POLL;
                self.reap_bases();

                if self.stop_requested.load(Ordering::Relaxed) {
                    return self.stop();
                }

                self.watch_exe();
                self.drain_older_bases();

            }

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

    /// Handle what came on its links: the login app's requests and calls, its base apps'
    /// answers, starting a base app when a client found none to host it, the calls and
    /// departures of clients none of its base apps hosts sent up, and tell its base apps
    /// whether they are registered.
    fn link_events(&mut self) {

        while let Some(event) = self.login_link.try_event() {
            match event {
                // Linked again, it tells its status again, see `link_status`.
                LinkEvent::Linked(()) => {
                    self.last_link_status = None;
                }
                LinkEvent::Message((), Message::ClientHost { request_id, client }) => {
                    self.request_ids.insert(client.addr, request_id);
                    self.base_links.host_client(client);
                }
                LinkEvent::Message((), Message::ClientCall { account_id, data }) => {
                    self.base_links.call_client(account_id, data);
                }
                LinkEvent::Message((), Message::Bye) => {
                    info!("Received a bye from the login app");
                    self.stop_requested.store(true, Ordering::Relaxed);
                }
                LinkEvent::Message((), message) => {
                    warn!("Received an unexpected message from the login app: {message:?}");
                }
                LinkEvent::Unlinked(()) => {}
            }
        }

        while let Some(event) = self.base_links.poll() {
            match event {
                ManagerLinkEvent::ClientHosted { client, base_app } => {

                    if let Some(request_id) = self.request_ids.remove(&client.addr) {
                        self.answer_host(request_id, base_app);
                    }

                    if base_app.is_none() {
                        self.start_base_for_unhosted();
                    }

                }
                ManagerLinkEvent::ClientPlaced { base_app: None } => {
                    self.start_base_for_unhosted();
                }
                ManagerLinkEvent::ClientPlaced { base_app: Some(_) } => {}
                ManagerLinkEvent::ClientCall { account_id, data } => {
                    self.send_up(&Message::ClientCall { account_id, data });
                }
                ManagerLinkEvent::ClientGone { account_id } => {
                    self.send_up(&Message::ClientGone { account_id });
                }
            }
        }

        for base in &mut self.bases {
            base.registered(self.base_links.registered(base.addr()));
        }

    }

    /// Tell the login app its status if it changed since it was last told, or if the link
    /// came back since: its base apps' players together, and the load of the least
    /// loaded.
    fn link_status(&mut self) {

        let players = self.base_links.players();
        let load = self.base_links.lowest_load().unwrap_or(0.0);
        let status = Message::Status { players, load, bind: None };

        if self.last_link_status != Some((players, load)) && self.login_link.send(&status).is_ok() {
            self.last_link_status = Some((players, load));
        }

    }

    /// Send a call or a client's departure up to the login app, for a client none of its
    /// base apps hosts.
    fn send_up(&self, message: &Message) {
        if let Err(e) = self.login_link.send(message) {
            debug!("Failed to send to the login app: {e}");
        }
    }

    /// Answer the login app's request to host a client: hosted by the base app at this
    /// address, as the client is told it, or by none.
    fn answer_host(&self, request_id: u32, base_app: Option<SocketAddrV4>) {
        if let Err(e) = self.login_link.send(&Message::ClientHosted { request_id, base_app }) {
            debug!("Failed to answer the login app hosting a client: {e}");
        }
    }

    /// Start a base app for the next clients, one found none to host it: when none is
    /// starting, every one left draining, unless stopping.
    fn start_base_for_unhosted(&mut self) {

        let stopping = self.stop_requested.load(Ordering::Relaxed);
        let idle = self.base_start == DevBaseStart::Done && self.bases.iter().all(DevBase::draining);
        if idle && !stopping {
            info!(bases = self.bases.len(), "Starting a base app: a client found none to host it");
            self.base_start = DevBaseStart::Wanted;
        }

    }

    /// Start a base app from the program's file, on the first port no other takes, once
    /// one is free.
    fn start_base(&mut self) {

        let Some(addr) = self.free_base_addr() else {
            if self.base_start == DevBaseStart::Wanted {
                warn!(bases = self.bases.len(), "Delayed a base app: every port is taken");
                self.base_start = DevBaseStart::Delayed;
            }
            return;
        };

        self.base_start = DevBaseStart::Done;

        match DevBase::start(&self.exe, &self.game_dir, &self.base_args, addr, self.base_link) {
            Ok(base) => self.bases.push(base),
            Err(e) => warn!(port = addr.port(), "Failed to start a base app: {e}"),
        }

    }

    /// The first address of the range no base app takes, if any.
    fn free_base_addr(&self) -> Option<SocketAddrV4> {
        self.binds.addrs().find(|addr| self.bases.iter().all(|base| base.addr() != *addr))
    }

    /// Forget the base apps that exited.
    fn reap_bases(&mut self) {
        self.bases.retain_mut(|base| !base.exited());
    }

    /// Leave the login app and drain its base apps, then stop once they all exited.
    fn stop(mut self) -> CliResult<()> {

        info!(bases = self.bases.len(), "Stopping, on SIGTERM, once the base apps drained");
        if let Err(e) = self.login_link.send(&Message::Bye) {
            debug!("Failed to leave the login app: {e}");
        }

        for base in &mut self.bases {
            base.drain();
        }

        while !self.bases.is_empty() {
            thread::sleep(LINK_POLL);
            self.link_events();
            self.reap_bases();
        }

        info!("Stopped once drained");
        Ok(())

    }

    /// Look at the program's file, starting a base app from a new build while one runs:
    /// with none running, the next one starts from it anyway.
    fn watch_exe(&mut self) {

        if !self.exe_replaced() {
            return;
        }

        if self.bases.iter().all(DevBase::draining) {
            info!("Found a new build, for the next base app");
        } else {
            info!("Found a new build, starting its base app");
            self.base_start = DevBaseStart::Wanted;
        }

    }

    /// Whether the program's file was replaced since the last new build, and stayed so
    /// since the last look, a build being written.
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

        if !self.bases.last().is_some_and(DevBase::running) {
            return;
        }

        let older = self.bases.len() - 1;
        for base in self.bases[..older].iter_mut().filter(|base| !base.draining()) {
            base.drain();
        }

    }

}
