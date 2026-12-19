//! The apps usually run together, each in a child process of this one, started from
//! this program's file and linked over the loopback: a login app, and the app below it,
//! a base app, a base proxy or a development manager.
//!
//! ```text
//! wot server  ─┬─ wot app login   --bind-link 127.0.0.1:<free port>
//!              └─ wot app base    --login-link 127.0.0.1:<that port>
//! wot proxy   ─┬─ wot app login   --real-login-app …
//!              └─ wot app proxy
//! wot dev     ─┬─ wot app login
//!              └─ wot app dev ─── wot app base, one per build
//! ```
//!
//! Each app prints its log to the same terminal, each line after its port. It runs until
//! the app below the login app exits, passing SIGTERM on to it, a base app then
//! draining, then stops the login app.

pub mod server;
pub mod proxy;
pub mod dev;

use std::sync::atomic::{AtomicBool, Ordering};
use std::net::{SocketAddr, SocketAddrV4, TcpListener};
use std::process::ExitStatus;
use std::{env, io, iter, thread};
use std::time::Duration;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use signal_hook::consts::SIGTERM;
use tracing::{info, warn};
use clap::Parser;

use crate::child::ChildApp;
use crate::{init_tracing, Cli, CliResult, LoginArgs};


/// How often it looks at its apps' processes. Our choice.
const WATCH_POLL: Duration = Duration::from_millis(100);


/// Run a login app, then the app below it linking with it, both from this program's
/// file, loading the game from this directory, until the app below exits.
///
/// `login_args` are those of `app login`, after `app login`, but its `--bind-link`, and
/// `below_args` those of the app below, its subcommand included, linking with the login
/// app at the address given. Each app is named after its port in the log.
pub fn run(
    game_dir: &Path,
    login_name: &str,
    login_args: Vec<OsString>,
    below_name: &str,
    below_args: impl FnOnce(SocketAddr) -> Vec<OsString>,
) -> CliResult<()> {

    init_tracing("cluster-trace.jsonl", Some("cluster"))?;

    let exe = env::current_exe()
        .map_err(|e| format!("Failed to find this program's file: {e}"))?;
    let stop_requested = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGTERM, Arc::clone(&stop_requested))
        .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

    let login_link = free_loopback_addr()
        .map_err(|e| format!("Failed to find a free port for the login app's link: {e}"))?;
    let login_args = app_args(game_dir, ["app", "login"], login_args)
        .chain([OsString::from("--bind-link"), OsString::from(login_link.to_string())])
        .collect::<Vec<_>>();
    let below_args = app_args(game_dir, [], below_args(login_link))
        .collect::<Vec<_>>();

    check_args(&login_args)
        .map_err(|e| format!("Refused the login app's arguments: {e}"))?;
    check_args(&below_args)
        .map_err(|e| format!("Refused the arguments of the app below the login app: {e}"))?;

    let mut login = ChildApp::start(&exe, login_args, login_name)
        .map_err(|e| format!("Failed to start the login app: {e}"))?;
    let mut below = ChildApp::start(&exe, below_args, below_name)
        .map_err(|e| format!("Failed to start the app below the login app: {e}"))?;

    let status = watch(&mut login, &mut below, &stop_requested);

    if let Err(e) = login.terminate() {
        warn!(name = login.name(), "Failed to stop the login app: {e}");
    }

    while login.exited().is_none() {
        thread::sleep(WATCH_POLL);
    }

    info!("Stopped with the app below the login app");
    if status.success() {
        Ok(())
    } else {
        Err(format!("The app below the login app exited: {status}"))
    }

}

/// The arguments of `app login` after it, bound at this address, given these login
/// arguments, but its `--bind-link`.
pub fn login_args(bind: SocketAddrV4, login: &LoginArgs) -> Vec<OsString> {

    let mut args = vec![OsString::from("--bind"), OsString::from(bind.to_string())];
    if let Some(priv_key_path) = &login.priv_key_path {
        args.extend([OsString::from("--priv-key-path"), priv_key_path.into()]);
    }

    args

}

/// An address of the loopback on a port free when asked, and so most likely when the
/// login app binds it right after.
fn free_loopback_addr() -> io::Result<SocketAddr> {
    TcpListener::bind("127.0.0.1:0")?.local_addr()
}

/// The arguments of an app after the program's name: the game's directory, then this
/// subcommand and these arguments.
fn app_args<'a, const N: usize>(
    game_dir: &Path,
    command: [&'a str; N],
    args: Vec<OsString>,
) -> impl Iterator<Item = OsString> + 'a {
    [OsString::from("--game-dir"), game_dir.as_os_str().to_os_string()]
        .into_iter()
        .chain(command.into_iter().map(OsString::from))
        .chain(args)
}

/// Check an app's arguments, after the program's name.
fn check_args(args: &[OsString]) -> Result<(), clap::Error> {
    Cli::try_parse_from(iter::once(OsString::from("wot")).chain(args.iter().cloned())).map(|_| ())
}

/// Watch the apps until the one below the login app exits, passing SIGTERM on to it,
/// and having it stop once the login app exits. How it exited.
fn watch(login: &mut ChildApp, below: &mut ChildApp, stop_requested: &AtomicBool) -> ExitStatus {

    let mut stopping = false;
    loop {

        let login_exited = login.exited().is_some();
        if !stopping && (login_exited || stop_requested.load(Ordering::Relaxed)) {

            stopping = true;
            if let Err(e) = below.terminate() {
                warn!(name = below.name(), "Failed to stop the app below the login app: {e}");
            }

            info!(login_exited, "Told the app below the login app to stop");

        }

        if let Some(status) = below.exited() {
            return status;
        }

        thread::sleep(WATCH_POLL);

    }

}
