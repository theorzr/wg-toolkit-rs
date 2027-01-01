//! A proxy between a client and its real server, decoding and logging what they exchange, see [`proxy`]. It knows
//! nothing of the game by itself: the script model in its directory says what its entities are, and a file, if given,
//! what its requests are, see [`names::GameNames`].

mod names;
mod request;
mod proxy;
mod replay;

use std::process::ExitCode;
use std::net::SocketAddrV4;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use wgtk::program::{self, ProgramResult};
use wgtk::util::socket::RangeSocketAddr;

use crate::names::GameNames;


/// Proxy of a real server, decoding and logging what its clients exchange with it.
///
/// `run` runs it, `replay` decodes the captures it records, offline.
#[derive(Debug, Parser)]
#[command(version, author, disable_help_subcommand = true, max_term_width = 100)]
pub struct Cli {
    /// Path to the game's directory, used to load its script model (entities,
    /// interfaces, aliases) dynamically at startup.
    #[arg(long, global = true, env = "WGTK_GAME_DIR")]
    pub game_dir: Option<PathBuf>,
    /// A file naming what the game's clients ask, for the log to tell it: its requests, their
    /// codes and their answers. Without one, they are told by their numbers, as any call. That of
    /// World of Tanks is `data/proxy/names.csv` in `wgtk-wot`.
    #[arg(long, global = true, env = "WGTK_PROXY_NAMES", value_name = "FILE")]
    pub names: Option<PathBuf>,
    /// What to do.
    #[command(subcommand)]
    pub cmd: Command,
}

/// What the proxy does.
#[derive(Debug, Subcommand)]
pub enum Command {
    Run(RunArgs),
    Replay(ReplayArgs),
}

/// Run a proxy of the real server.
///
/// It takes the place of a login app and of a base app, on two addresses: a client logging in
/// is forwarded to the real login app, then to its real base app, everything it exchanges
/// with the latter being logged.
///
///   $ wgtk-proxy run --real-login-app 193.138.111.17:20015
#[derive(Debug, Args)]
pub struct RunArgs {
    /// The address where the clients log in. Given a range of
    /// ports, as 127.0.0.1:20017-20020, it takes a free one at random.
    #[arg(long, default_value = "127.0.0.1:20016")]
    pub login_bind: RangeSocketAddr,
    /// Same as `--login-bind`, where they are then told to go, as to a base app.
    #[arg(long, default_value = "127.0.0.1:20017")]
    pub bind: RangeSocketAddr,
    /// The path to the private key that logins are encrypted for.
    /// Encryption is disabled if not provided.
    #[arg(long)]
    pub priv_key_path: Option<PathBuf>,
    /// The real login app to forward login requests to. The base apps clients are switched to
    /// are also checked to be on its network.
    #[arg(long)]
    pub real_login_app: SocketAddrV4,
    /// The public key of the real login app, its requests are not encrypted without.
    #[arg(long)]
    pub real_pub_key_path: Option<PathBuf>,
    /// Record every base app packet to this file, as a gzip-compressed capture of the
    /// decrypted packets, for later analysis with `replay`.
    #[arg(long)]
    pub capture: Option<PathBuf>,
}

/// Decode a proxy capture, logging exactly what the proxy logged live.
///
/// The capture is the file `run --capture` records: every
/// base app packet, decrypted, then gzip-compressed.
///
/// Output:
///
/// - The console gets the proxy's protocol trace, one line per element, such as
///   `<- Nrl update: …`, filtered by WGTK_LOG (INFO and up without it).
///
/// - `replay-trace.jsonl`, in the current directory, gets the same events from DEBUG up,
///   as JSON Lines: one object per event, `timestamp`, `level`, `target`, and its
///   `fields`, the message and the event's structured fields (`addr`, `id`,
///   `request_id`, `entity_id`…).
///
/// - With `--round-trip`, the standard output gets a table at the end, one row per
///   element type, whitespace-aligned: `element`, its type's name, then how many of its
///   elements encoded back to the `same` bytes, to the same pickles laid out
///   differently (`pickle=`), to different bytes (`differ`), failed to encode
///   (`failed`), or have no encoder (`no enc`), then its element `ids` in hexadecimal.
///   A row with a difference is followed by an indented example of one.
#[derive(Debug, Args)]
#[command(verbatim_doc_comment)]
pub struct ReplayArgs {
    /// The capture to decode.
    pub capture: PathBuf,
    /// The real login app, give it if the capture's first packet does not come from the
    /// same network.
    #[arg(long)]
    pub real_login_app: Option<SocketAddrV4>,
    /// Also encode every decoded element again and compare it with the captured bytes,
    /// then print which element types round-trip, which differ and which have no
    /// encoder yet.
    #[arg(long)]
    pub round_trip: bool,
}


fn main() -> ExitCode {
    program::exit(run(Cli::parse()))
}

/// Do what these arguments ask.
fn run(args: Cli) -> ProgramResult<()> {

    let game_dir = args.game_dir
        .ok_or_else(|| format!("The game's directory is required, give --game-dir or set WGTK_GAME_DIR"))?;

    let names = match &args.names {
        Some(path) => GameNames::read(path)?,
        None => GameNames::default(),
    };

    match args.cmd {
        Command::Run(args) => proxy::run(args, &game_dir, names),
        Command::Replay(args) => replay::run(args, &game_dir, names),
    }

}
