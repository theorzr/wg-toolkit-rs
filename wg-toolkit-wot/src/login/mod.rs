//! The login app, logging clients in or forwarding them to the real login app, then
//! handing them over to a base app, which its hub places them on.

mod account;
mod server;
mod proxy;

use wgtk::link::{AppLinkStream, ClientState, Role};

use crate::{app_addr, bind_app, init_tracing, AppLoginArgs, CliResult};

pub use server::LoginThread;
pub use proxy::LoginProxy;


/// A login app's links with the hubs, which place each client logging in, attached to its
/// own placement. It places no global.
type LoginLink = AppLinkStream<ClientState, ()>;


pub fn run(args: AppLoginArgs) -> CliResult<()> {

    let socket = bind_app(args.bind)?;
    let addr = app_addr(&socket)?;
    init_tracing("login-trace.jsonl", Some(&addr.port().to_string()))?;

    let encryption_key = args.login.encryption_key()?;
    let link = AppLinkStream::connect(&args.hub_link, Role::Login, addr)
        .map_err(|e| format!("Failed to link with the hubs: {e}"))?;

    if let Some(real_login_app) = args.real_login_app {
        let real_encryption_key = args.real.encryption_key()?;
        LoginProxy::new(socket, encryption_key, real_login_app, real_encryption_key, link)?.run();
    } else {
        LoginThread::new(socket, encryption_key, link, &args.name)?.run();
    }

    Ok(())

}
