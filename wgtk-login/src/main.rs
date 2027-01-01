//! The login app, logging clients in, then handing them over to the least loaded base app. Players
//! log in with their account's password, in the database that the cluster shares, a login of a new
//! name creating its account with the password it gives, see [`login::App`]. It knows nothing of
//! the game that the base apps run.

use std::process::ExitCode;
use std::path::PathBuf;
use std::sync::Arc;

use tracing::{info, info_span, warn};
use clap::Parser;

use wgtk::app::login::{self, DEFAULT_PASSWORD_LEN_MIN};
use wgtk::program::{self, ProgramResult};
use wgtk::util::socket::RangeSocketAddr;
use wgtk::app::db::SqliteDatabase;


/// Run a login app.
///
/// It logs clients in and hands them over to the least loaded base app of its cluster, those that
/// share its database.
#[derive(Debug, Parser)]
#[command(version, author, max_term_width = 100)]
struct Cli {
    /// The address where the login app should be bound. Given a range of
    /// ports, as 127.0.0.1:20017-20020, it takes a free one at random.
    #[arg(long, default_value = "127.0.0.1:20016")]
    bind: RangeSocketAddr,
    /// The path to the private key that logins are encrypted for.
    /// Encryption is disabled if not provided.
    #[arg(long)]
    priv_key_path: Option<PathBuf>,
    /// The file of the database the accounts are in, made if missing, the same for every
    /// login and base app of the cluster, by which they know of each other. A player's first login
    /// creates its account, with the password it gives. Its permissions there, none until
    /// given some, say the chat commands it may use.
    #[arg(long, default_value = "wgtk.sqlite", env = "WGTK_DB", value_name = "FILE")]
    db: PathBuf,
    /// How many characters the password of a new account has at least. The accounts already
    /// there keep theirs.
    #[arg(long, default_value_t = DEFAULT_PASSWORD_LEN_MIN)]
    password_len_min: usize,
}


fn main() -> ExitCode {
    program::exit(run(Cli::parse()))
}

/// Run a login app with these arguments, which only stops if it fails.
fn run(args: Cli) -> ProgramResult<()> {

    let socket = program::bind_app(args.bind)?;
    let addr = program::app_addr(&socket)?;
    program::init_tracing("login-trace.jsonl", Some(&addr.port().to_string()))?;

    let encryption_key = args.priv_key_path.as_deref()
        .map(program::read_private_key)
        .transpose()?;

    let database = SqliteDatabase::open(&args.db, None)
        .map_err(|e| format!("Failed to open the database {}: {e}", args.db.display()))?;

    let mut app = login::App::start(socket, Arc::new(database))
        .map_err(|e| format!("Failed to create the login app: {e}"))?;
    app.set_password_len_min(args.password_len_min);

    let _span = info_span!("login").entered();
    info!("Running on: {addr}");

    if let Some(encryption_key) = encryption_key {
        app.set_encryption(Arc::new(encryption_key));
        info!("Enabled encryption");
    } else {
        warn!("Left encryption disabled: anyone on the clients' way here can read their passwords, see --priv-key-path");
    }

    app.run().map_err(|e| format!("Failed to wait for packets: {e}"))

}
