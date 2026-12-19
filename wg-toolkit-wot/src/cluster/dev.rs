//! The development server's login app, in this process, and the development manager of
//! its base apps, see the `dev` module, which it ends with.

use std::path::Path;
use std::thread;

use wgtk::link::{LinkListener, LinkStream};

use crate::{init_tracing, CliResult, DevArgs};
use crate::login::LoginThread;
use crate::dev::DevManager;


pub fn run(args: DevArgs, game_dir: &Path) -> CliResult<()> {

    init_tracing("dev-trace.jsonl")?;

    let link_listener = LinkListener::local();
    let login_link = LinkStream::connect_local(&link_listener);
    let manager = DevManager::new(args.bind_base_app, args.base_args, login_link, game_dir)?;

    let encryption_key = args.login.encryption_key()?;
    let login = LoginThread::new(args.bind_login_app, encryption_key, link_listener, &args.name)?;

    // The login app's thread ends with the process, the manager's.
    let login_thread = format!("login-{}", args.bind_login_app.port());
    thread::Builder::new().name(login_thread).spawn(move || login.run())
        .map_err(|e| format!("Failed to start the login app: {e}"))?;
    manager.run()

}
