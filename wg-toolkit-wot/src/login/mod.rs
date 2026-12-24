//! The login app, logging clients in or forwarding them to the real login app, then
//! handing them over to a base app, which its hub places them on. Players log in with their
//! account's password, in the database, see the `account` module.

mod account;
mod server;
mod proxy;

use wgtk::hub::{ClientState, HubLink, Role};

use crate::{app_addr, bind_app, init_tracing, AppLoginArgs, CliResult};
use crate::database::Database;

use account::AccountChecker;

pub use server::LoginThread;
pub use proxy::LoginProxy;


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

    if let Some(real_login_app) = args.real_login_app {
        let real_encryption_key = args.real.encryption_key()?;
        LoginProxy::new(socket, encryption_key, real_login_app, real_encryption_key, link)?.run();
    } else {
        let database = Database::open(&args.database)
            .map_err(|e| format!("Failed to open the database {}: {e}", args.database.display()))?;

        let account_checker = AccountChecker::start(database, args.role)?;
        LoginThread::new(socket, encryption_key, link, account_checker)?.run();
    }

    Ok(())

}
