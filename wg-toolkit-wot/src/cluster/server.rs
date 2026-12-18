//! The server's login app and base app, in this process, which ends with its base app.

use std::path::Path;
use std::thread;

use crate::{init_tracing, load_script, CliResult, ServerArgs};
use crate::link::{LinkListener, LinkStream};
use crate::login::LoginThread;
use crate::base::BaseThread;


pub fn run(args: ServerArgs, game_dir: &Path) -> CliResult<()> {

    init_tracing("server-trace.jsonl")?;

    let script = load_script(game_dir)?;
    let encryption_key = args.login.encryption_key()?;

    let link_listener = LinkListener::local();
    let link = LinkStream::connect_local(&link_listener);
    let base = BaseThread::new(args.apps.bind_base_app, script, game_dir, &args.base, link)?;
    let login = LoginThread::new(args.apps.bind_login_app, encryption_key, link_listener, &args.name)?;

    // The login app's thread ends with the process, the base app's.
    let login_thread = format!("login-{}", args.apps.bind_login_app.port());
    let base_thread = format!("base-{}", args.apps.bind_base_app.port());
    thread::Builder::new().name(login_thread).spawn(move || login.run())
        .map_err(|e| format!("Failed to start the login app: {e}"))?;
    thread::Builder::new().name(base_thread).spawn(move || base.run())
        .map_err(|e| format!("Failed to start the base app: {e}"))?
        .join()
        .map_err(|_| "The base app panicked".to_string())?;

    Ok(())

}
