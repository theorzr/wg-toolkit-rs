//! The login app, logging clients in, then handing them over to a base app, which its hub
//! places them on. Players log in with their account's password, in the database, see the
//! `account` module.

mod account;
mod server;

use wgtk::hub::{ClientState, HubLink, Role};

use crate::{app_addr, bind_app, init_tracing, AppLoginArgs, CliResult};
use crate::database::WotDatabase;

pub use server::LoginThread;


/// A login app's link with the hub, which places each client logging in, attached to its
/// own placement. It places no global.
type LoginLink = HubLink<ClientState>;


pub fn run(args: AppLoginArgs) -> CliResult<()> {

    let socket = bind_app(args.bind)?;
    let addr = app_addr(&socket)?;
    init_tracing("login-trace.jsonl", Some(&addr.port().to_string()))?;

    let encryption_key = args.login.encryption_key()?;
    let link = HubLink::connect(args.hub, Role::Login, addr)
        .map_err(|e| format!("Failed to link with the hub: {e}"))?;
    let database = WotDatabase::open(&args.database)
        .map_err(|e| format!("Failed to open the database {}: {e}", args.database.display()))?;

    LoginThread::new(socket, encryption_key, link, database)?.run();

    Ok(())

}
