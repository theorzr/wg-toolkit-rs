//! The development server's login app, in this process, and the development manager of
//! its base apps, see the `dev` module, which it ends with.

use std::net::SocketAddr;
use std::ffi::OsString;
use std::path::Path;
use std::thread;

use crate::{init_tracing, AppDevArgs, CliResult, DevArgs};
use crate::link::LinkListener;
use crate::login::LoginThread;
use crate::dev::DevManager;


pub fn run(args: DevArgs, game_dir: &Path) -> CliResult<()> {

    init_tracing("dev-trace.jsonl")?;

    let link_listener = LinkListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .map_err(|e| format!("Failed to listen for the base apps: {e}"))?;
    let login_link = link_listener.addr().ok_or("The login app listens nowhere")?;

    let base_args = [
        OsString::from("--login-link"),
        OsString::from(login_link.to_string()),
    ];
    let dev_args = AppDevArgs {
        bind: args.apps.bind_base_app,
        ports: args.ports,
        base_args: base_args.into_iter().chain(args.base_args).collect(),
    };
    let manager = DevManager::new(dev_args, game_dir)?;

    let encryption_key = args.login.encryption_key()?;
    let login = LoginThread::new(args.apps.bind_login_app, encryption_key, link_listener, &args.name)?;

    // The login app's thread ends with the process, the manager's.
    thread::Builder::new().name("login".to_string()).spawn(move || login.run())
        .map_err(|e| format!("Failed to start the login app: {e}"))?;
    manager.run()

}
