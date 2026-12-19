//! A World of Tanks server built on wg-toolkit.

mod login;
mod base;
mod proxy;
mod cluster;
mod child;
mod dev;
mod tool;
mod game;
#[cfg(feature = "gui")]
mod gui;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::ffi::OsString;
use std::str::FromStr;
use std::sync::Arc;
use std::fs::File;
use std::fmt;
use std::fs;

use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::fmt::format::{Format, Writer};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{EnvFilter, Layer};
use tracing::level_filters::LevelFilter;
use rsa::{RsaPrivateKey, RsaPublicKey};
use clap::{Args, Parser, Subcommand};
use tracing::{Event, Subscriber};

use wgtk::res::fs::ResFilesystem;
use wgtk::script::{self, Script};

use crate::base::{AdvertiseRule, DebugChannel};


/// World of Tanks server tools.
///
/// Each app runs on its own with `app`, base apps linking to a login app which hands
/// its clients over to them, `app dev` running base apps from every new build. `server`,
/// `proxy` and `dev` run the apps usually run together, from this process. `tool` works on
/// files offline, without running any app. `gui`, run without a command too, opens a
/// window to set the server and the client mod up, and run them.
///
/// The client should be modified to register the login app into
/// `res/scripts_config.xml`, with the login app's public key when given its private
/// key. Use the following Packed XML filter to register it into the file:
///
///   $ wgtk pxml -f D:\Games\WoT\res\scripts_config.xml.bak0000 --raw '$tmp=login/host;$n=str(WGTK);$u=str(localhost:20016);$tmp/name=$n;$tmp/short_name=$n;$tmp/url=$u;$tmp/url_token=$u;$tmp/public_key_path=str(loginapp_wgtk.pubkey);$tmp/periphery_id=int(205);login/host[^]=$tmp' > D:\Games\WoT\res\scripts_config.xml
///
#[derive(Debug, Parser)]
#[command(version, author, disable_help_subcommand = true, max_term_width = 100)]
pub struct Cli {
    /// Path to the game's directory, used to load its script model (entities,
    /// interfaces, aliases) dynamically at startup -- see `wgtk::script::load`.
    #[arg(long, global = true, env = "WOT_GAME_DIR")]
    pub game_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub cmd: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    App(AppArgs),
    Server(ServerArgs),
    Proxy(ProxyArgs),
    Dev(DevArgs),
    Tool(ToolArgs),
    #[cfg(feature = "gui")]
    Gui(GuiArgs),
}

/// Run a single app.
#[derive(Debug, Args)]
pub struct AppArgs {
    #[command(subcommand)]
    pub cmd: AppCommand,
}

#[derive(Debug, Subcommand)]
pub enum AppCommand {
    Login(AppLoginArgs),
    Base(AppBaseArgs),
    Proxy(AppProxyArgs),
    Dev(AppDevArgs),
}

/// Run a login app.
///
/// It logs clients in and hands them over to the base apps linked with it. With
/// `--real-login-app`, it forwards them to the real login app instead, and hands them
/// over to a base proxy (`app proxy`) linked with it.
#[derive(Debug, Args)]
pub struct AppLoginArgs {
    /// The address where the login app should be bound.
    #[arg(long, default_value = "127.0.0.1:20016")]
    pub bind: SocketAddrV4,
    #[command(flatten)]
    pub login: LoginArgs,
    /// The address where base apps (or base proxies) should link with the login app.
    #[arg(long, default_value = "127.0.0.1:20019")]
    pub bind_link: SocketAddr,
    /// Forward login requests to this real login app, instead of logging clients in.
    #[arg(long)]
    pub real_login_app: Option<SocketAddrV4>,
    #[command(flatten)]
    pub real: RealLoginArgs,
    /// The name of the players logging in without a username, by token, until
    /// accounts are stored. Not with `--real-login-app`.
    #[arg(long, default_value = "Player", conflicts_with = "real_login_app")]
    pub name: String,
}

/// Run a base app.
///
/// It takes the clients the login app it links with hands over. On SIGTERM, it drains:
/// it takes no more clients, and stops once those it has left.
#[derive(Debug, Args)]
pub struct AppBaseArgs {
    /// The address where the base app should be bound.
    #[arg(long, default_value = "127.0.0.1:20017")]
    pub bind: SocketAddrV4,
    /// The login app to link with, its `--bind-link`.
    #[arg(long, default_value = "127.0.0.1:20019")]
    pub login_link: SocketAddr,
    #[command(flatten)]
    pub base: BaseArgs,
}

/// Run a base proxy.
///
/// It takes the clients the login proxy (`app login --real-login-app`) it links with
/// hands over, and forwards them to their real base app, logging everything they
/// exchange.
#[derive(Debug, Args)]
pub struct AppProxyArgs {
    /// The address where the base proxy should be bound.
    #[arg(long, default_value = "127.0.0.1:20017")]
    pub bind: SocketAddrV4,
    /// The login proxy to link with, its `--bind-link`.
    #[arg(long, default_value = "127.0.0.1:20019")]
    pub login_link: SocketAddr,
    /// The real login app the login proxies forward to, only to check the base apps
    /// clients are switched to are on its network.
    #[arg(long)]
    pub real_login_app: SocketAddrV4,
    #[command(flatten)]
    pub capture: CaptureArgs,
}

/// Run base apps for development, as clients come, from every new build.
///
/// Like a manager, it links with a login app (`app login`) as a base app would, and has
/// its own base apps host the clients it is asked to: `app base`, given the arguments
/// after `--`, each in a child process linking with it. It starts one from this
/// program's file when a client comes and none runs, or when every one drains, killed
/// ones simply forgotten. Once that file is replaced, by a new build say, it starts a new
/// base app from it if one runs, on the first free port of its `--bind` range, then has
/// the old one drain, see `app base`: its garage's players are kicked, to log in again on
/// the new one, the others switch to it as they leave their battle. Ctrl-C stops it all at
/// once; SIGTERM drains its base apps first.
#[derive(Debug, Args)]
pub struct AppDevArgs {
    /// The address where its base apps should be bound, with the range of their ports,
    /// one each: as many base apps may run at once, the newest and those still draining.
    #[arg(long, default_value = "127.0.0.1:20017-20020", value_name = "IP:FIRST-LAST")]
    pub bind: BindRange,
    /// The login app to link with, its `--bind-link`.
    #[arg(long, default_value = "127.0.0.1:20019")]
    pub login_link: SocketAddr,
    /// The arguments of its base apps after `--`, as `app base` takes them but its
    /// `--bind` and `--login-link`: `--give-vehicle`…
    #[arg(last = true)]
    pub base_args: Vec<OsString>,
}

/// Run a simple WoT server: a login app and a base app.
///
/// They run in child processes, `app login` and `app base`, given the arguments after
/// `--`, linked over the loopback. On SIGTERM, its base app drains, see `app base`, and
/// the server stops with it.
#[derive(Debug, Args)]
pub struct ServerArgs {
    #[command(flatten)]
    pub apps: AppsArgs,
    #[command(flatten)]
    pub login: LoginArgs,
    /// The name of the players logging in without a username, by token, until
    /// accounts are stored.
    #[arg(long, default_value = "Player")]
    pub name: String,
    /// The arguments of its base app after `--`, as `app base` takes them but its
    /// `--bind` and `--login-link`: `--give-vehicle`…
    #[arg(last = true)]
    pub base_args: Vec<OsString>,
}

/// Run a proxy of the real WoT server: a login proxy and a base proxy.
///
/// They run in child processes, `app login --real-login-app` and `app proxy`, linked
/// over the loopback.
///
/// The login proxy forwards login requests to the real login app by emulating a virtual
/// client from the point of view of the real login app. Once the login process has been
/// completed, it hands this virtual client and its blowfish key over to the base proxy,
/// so that it is able to keep spying on the communication without altering packets.
#[derive(Debug, Args)]
pub struct ProxyArgs {
    #[command(flatten)]
    pub apps: AppsArgs,
    #[command(flatten)]
    pub login: LoginArgs,
    /// The real login app to forward login requests to.
    #[arg(long)]
    pub real_login_app: SocketAddrV4,
    #[command(flatten)]
    pub real: RealLoginArgs,
    #[command(flatten)]
    pub capture: CaptureArgs,
}

/// Run a WoT server for development: a login app, and base apps from every new build.
///
/// It runs the login app, and the development manager of its base apps, see `app dev`,
/// in child processes linked over the loopback: its base apps are `app base`, given the
/// arguments after `--`, each in a child process of the manager, started as clients come.
/// Ctrl-C stops it all at once; SIGTERM drains its base apps first, and it stops with
/// them.
#[derive(Debug, Args)]
pub struct DevArgs {
    /// The address where the login app should be bound.
    #[arg(long, default_value = "127.0.0.1:20016")]
    pub bind_login_app: SocketAddrV4,
    /// The address where its base apps should be bound, with the range of their ports,
    /// one each: as many base apps may run at once, the newest and those still draining.
    #[arg(long, default_value = "127.0.0.1:20017-20020", value_name = "IP:FIRST-LAST")]
    pub bind_base_app: BindRange,
    #[command(flatten)]
    pub login: LoginArgs,
    /// The name of the players logging in without a username, by token, until
    /// accounts are stored.
    #[arg(long, default_value = "Player")]
    pub name: String,
    /// The arguments of its base apps after `--`, as `app base` takes them but its
    /// `--bind` and `--login-link`: `--give-vehicle`…
    #[arg(last = true)]
    pub base_args: Vec<OsString>,
}

/// Open a window to set the server up and run it, the command run without any.
///
/// It sets the game's directory, builds the client mod and installs it into the game,
/// then runs `server`, `dev` or `proxy` with the options it is given, their log shown
/// in it. It keeps its settings between runs.
#[cfg(feature = "gui")]
#[derive(Debug, Args)]
pub struct GuiArgs {}

/// Work on files offline, without running any app.
///
/// `replay` decodes the captures `proxy --capture` records, `drive` and `spawns` read the
/// game's own battle replays, its `.wotreplay` files.
#[derive(Debug, Args)]
pub struct ToolArgs {
    #[command(subcommand)]
    pub cmd: ToolCommand,
}

#[derive(Debug, Subcommand)]
pub enum ToolCommand {
    Replay(ToolReplayArgs),
    Drive(ToolDriveArgs),
    Spawns(ToolSpawnsArgs),
}

/// Decode a base proxy capture, logging exactly what the base proxy logged live.
///
/// The capture is the file `proxy --capture` or `app proxy --capture` records: every
/// base app packet, decrypted, then gzip-compressed.
///
/// Output:
///
/// - The console gets the proxy's protocol trace, one line per element, such as
///   `<- Nrl update: …`, filtered by RUST_LOG (DEBUG and up without it).
///
/// - `replay-trace.jsonl`, in the current directory, gets the same events from INFO up,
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
pub struct ToolReplayArgs {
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

/// Work on drives: how the real server moved one vehicle, the controls it drove it by
/// and the positions it gave it, which our physics replays.
#[derive(Debug, Args)]
pub struct ToolDriveArgs {
    #[command(subcommand)]
    pub cmd: ToolDriveCommand,
}

#[derive(Debug, Subcommand)]
pub enum ToolDriveCommand {
    Extract(ToolDriveExtractArgs),
    Harness(ToolDriveHarnessArgs),
    Render(ToolDriveRenderArgs),
}

/// Extract a vehicle's drive from a battle replay of the game's, for `tool drive
/// harness` and `tool drive render`.
///
/// A drive is how the real server moved one vehicle: the controls it drove it by and
/// the positions it gave it, which `base::physics::captured` replays through our hull.
/// Any vehicle the replay's client saw makes a drive, not only its player's.
///
/// The standard error first lists the replay's vehicles: their entity id, player name,
/// and how many controls, positions and booster states the replay has of each.
///
/// Output, a text file of comma-separated lines:
///
/// - A header, its lines starting with `#`, after a few saying where the drive is from
///   and what its lines are:
///   - `# controls,engine_mode`: its flags are the vehicle's `engineMode` the server
///     gave, not the controls its client sent;
///   - `# space,<map>`: the map, by its space's directory, `02_malinovka` say;
///   - `# descr,<byte>,<byte>…`: the vehicle's compact descriptor, in decimal bytes;
///   - `# other,<entity id>,<byte>,<byte>…`: a vehicle that came within 20 m of it, and
///     its compact descriptor, one line each.
///
/// - Then one line per change, sorted by replay time: the time in seconds, then
///   - `flags,<flags>`: the movement flags of its `engineMode` changed;
///   - `siege,<0|1>`: its siege mode turned off or on;
///   - `nitro,<state>`: its liquid fuel boosters' `RECHARGEABLE_NITRO_STATE` changed,
///     known only for the player's own vehicle;
///   - `pos,<x>,<y>,<z>,<roll>,<pitch>,<yaw>`: its position, in metres, and its
///     orientation, in radians;
///   - `other,<entity id>,<x>,<y>,<z>,<yaw>`: the position and yaw of a vehicle near
///     it, one of the header's `other`s.
///
/// Example:
///
///   # controls,engine_mode
///   # space,60_asia_miao
///   # descr,49,42,106,0,70,0,207,0,31,0,96,0,89,0,0
///   0,pos,345.52203,39.227154,-269.85992,0,0.0000010233672,-1.5178751
///   29.0049991607666,flags,0
///   29.104999542236328,flags,9
#[derive(Debug, Args)]
#[command(verbatim_doc_comment)]
pub struct ToolDriveExtractArgs {
    /// The battle replay, a `.wotreplay` file.
    pub replay: PathBuf,
    /// The entity id of the vehicle whose drive to extract, its player's without.
    #[arg(long)]
    pub vehicle: Option<u32>,
    /// Where to write the drive, the standard output without.
    #[arg(long, short)]
    pub output: Option<PathBuf>,
}

/// Replay drives through our physics and print how far from the real server it ends.
///
/// Each drive is replayed in windows, each starting from the real vehicle's state and
/// driven by its controls, over 1 s windows at several delays of its controls, over 1 s
/// and 3 s windows with and without the other vehicles near it, and over the windows of
/// its guard, its `# max_median_error,<1 s>,<3 s>` header line. Its vehicle is also left
/// to rest where the real one was, to compare how it tilts.
///
/// Output, on the standard output, each drive's report once it is done: how it tilts at
/// rest, then the median, 90th percentile and largest errors at the windows' ends, in
/// distance, height and yaw, and with a guard the windows ending furthest from the real
/// vehicle. Fails if a drive's median error is over its guard.
#[derive(Debug, Args)]
#[command(verbatim_doc_comment)]
pub struct ToolDriveHarnessArgs {
    /// The drives, `.csv` files as `tool drive extract` writes them, or directories of
    /// them.
    #[arg(required = true)]
    pub drives: Vec<PathBuf>,
    /// How many replays run at once, as many as the CPU runs at once without.
    #[arg(long)]
    pub threads: Option<usize>,
}

/// Draw a drive replayed through our physics on a web page, beside the real server's.
///
/// The drive is replayed in windows, each starting from the real vehicle's state and
/// driven by its controls, as `tool drive harness` does. The page shows them from
/// above, the real vehicle's path and ours in each window, the static models' steep
/// faces near it, and both vehicles at a time picked on a timeline of how far apart
/// they are. The standard output gets the errors at the windows' ends, as the harness
/// prints them.
#[derive(Debug, Args)]
#[command(verbatim_doc_comment)]
pub struct ToolDriveRenderArgs {
    /// The drive, a `.csv` file as `tool drive extract` writes it.
    pub drive: PathBuf,
    /// How long each window lasts, in seconds.
    #[arg(long, default_value_t = 3.0)]
    pub window: f64,
    /// Where to write the page, the drive's path with an `.html` extension without.
    #[arg(long, short)]
    pub output: Option<PathBuf>,
}

/// Extract each map's spawn slots from battle replays of the game's, as the server's
/// `data/spawn_slots.csv` holds them.
///
/// A spawn slot is where the real server starts a vehicle of a random standard battle.
/// Each team has about 30 slots per map, and each battle uses 15 of them, each vehicle
/// class preferring its own. The client's map definitions don't hold them, so they're
/// read from replays: a replay shows its player's team as the battle starts.
///
/// Only replays of real servers' random standard battles count, recorded from the
/// battle's start. The vehicles' classes are read from the game's vehicle lists. The
/// standard error lists how many battles and slots each map's teams got.
///
/// Output, a CSV file with a header row, then one row per slot, grouped by map and
/// team, most used first:
///
///   map,team,x,z,yaw,lightTank,mediumTank,heavyTank,SPG,AT-SPG
///   01_karelia,1,329.88,264.73,-2.841,0,3,0,0,0
///
/// - `map`: the map's name, as in the game's `scripts/arena_defs/_list_.xml`;
/// - `team`: the team, 1 or 2;
/// - `x`, `z`: where the slot is on the ground, in metres, in the map's coordinates;
/// - `yaw`: the way its vehicles face, in radians, 0 north (+z) and π/2 east (+x);
/// - `lightTank` to `AT-SPG`: how many battles started a vehicle of this class on it,
///   classes by their tag in the game's vehicle lists.
///
/// With `--map`, only those maps are read, and writing to a table that exists updates
/// it: their rows replace theirs, and the other maps' rows stay. A map no replay was
/// read of keeps its rows. To update Berlin in the server's table:
///
///   wot tool spawns --version 2.4 --map 105_germany <replays> -o data/spawn_slots.csv
#[derive(Debug, Args)]
#[command(verbatim_doc_comment)]
pub struct ToolSpawnsArgs {
    /// The battle replays, `.wotreplay` files, or directories searched for them,
    /// subdirectories included.
    #[arg(required = true)]
    pub replays: Vec<PathBuf>,
    /// Only read the replays of a client version starting with this, `2.4` say: maps
    /// change with versions.
    #[arg(long)]
    pub version: Option<String>,
    /// Only read the replays of this map, by its name in the game's
    /// `scripts/arena_defs/_list_.xml`, updating its rows in the `--output` table if it
    /// exists. Can be repeated.
    #[arg(long)]
    pub map: Vec<String>,
    /// Where to write the slots, the standard output without.
    #[arg(long, short)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct AppsArgs {
    /// The address where the login app should be bound.
    #[arg(long, default_value = "127.0.0.1:20016")]
    pub bind_login_app: SocketAddrV4,
    /// The address where the base app should be bound.
    #[arg(long, default_value = "127.0.0.1:20017")]
    pub bind_base_app: SocketAddrV4,
}

#[derive(Debug, Args)]
pub struct LoginArgs {
    /// The path to the private key, used for login app encryption.
    /// Encryption is disabled if not provided.
    #[arg(long)]
    pub priv_key_path: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct RealLoginArgs {
    /// The public key of the real login app, its requests are not encrypted without.
    #[arg(long, requires = "real_login_app")]
    pub real_pub_key_path: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct CaptureArgs {
    /// Record every base app packet to this file, as a gzip-compressed capture of the
    /// decrypted packets, for later analysis with `tool replay`.
    #[arg(long)]
    pub capture: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct BaseArgs {
    /// Give the account this vehicle, as `<nation>:<name>`
    /// (`uk:GB98_T95_FV4201_Chieftain`, names as in the game's
    /// `scripts/item_defs/vehicles/<nation>/list.xml`). Can be repeated.
    #[arg(long)]
    pub give_vehicle: Vec<String>,
    /// A map random battles are on, by its name in the game's
    /// `scripts/arena_defs/_list_.xml`. Can be repeated: each battle is on one of them,
    /// drawn at random. By default, every map with standard battles but the game's event
    /// maps. Training rooms' battles are on their own map, whichever this says.
    #[arg(long)]
    pub map: Vec<String>,
    /// How many vehicles each of the two teams has: the players split between them, one
    /// each in turn, and bots fill the rest.
    #[arg(long, default_value_t = 1)]
    pub team_size: u32,
    /// Put the players in the first team instead of splitting them, the second only
    /// once the first is full.
    #[arg(long)]
    pub same_team: bool,
    /// A vehicle bots drive, as `--give-vehicle` takes it: each bot drives the next,
    /// round, else the player's own. Can be repeated.
    #[arg(long)]
    pub bot_vehicle: Vec<String>,
    /// What battles draw to be debugged in their clients' world, as a list of channels,
    /// `spotting,points`: how each vehicle is spotted, under it, and its checkpoints
    /// and its enemies' best line of sight to them. Alone, `spotting`.
    #[arg(long, value_enum, value_delimiter = ',', num_args = 0..=1, default_missing_value = "spotting")]
    pub debug_draw: Vec<DebugChannel>,
    /// Start the second team this many metres in front of the first instead of at its
    /// spawn, facing it.
    #[arg(long)]
    pub enemy_distance: Option<f32>,
    /// Start the first team here instead of at its spawn, as `<x>,<z>,<yaw>` with the yaw
    /// in degrees (0 north, 90 east), on the ground: its vehicles line up beside and
    /// behind.
    #[arg(long, allow_hyphen_values = true, value_parser = parse_spawn)]
    pub spawn: Option<(f32, f32, f32)>,
    /// Start battles with every gun loaded, instead of reloading whole as the battle
    /// starts.
    #[arg(long)]
    pub start_loaded: bool,
    /// Tell the clients of a network to reach the base app at this address, as
    /// `<network>/<prefix>=<host>[:<port>]` (`192.168.1.0/24=192.168.1.10:20017`), the port
    /// the base app's if none, and a host name resolved as the server starts. The most
    /// specific rule matching a client's address wins, else it is told the base app's own
    /// address: the one its traffic comes in on, bound to `0.0.0.0`. Can be repeated.
    #[arg(long, value_name = "NETWORK/PREFIX=HOST[:PORT]")]
    pub advertise: Vec<AdvertiseRule>,
    /// How long the first client in the battle queue waits, in seconds, before everyone
    /// then queued goes into one battle.
    #[arg(long, default_value_t = 10)]
    pub queue_wait: u64,
}

/// Parse a `--spawn` value, `<x>,<z>,<yaw>`.
fn parse_spawn(value: &str) -> Result<(f32, f32, f32), String> {
    let parts = value.split(',').map(str::trim).map(str::parse::<f32>).collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Expected <x>,<z>,<yaw>: {e}"))?;
    match parts[..] {
        [x, z, yaw] => Ok((x, z, yaw)),
        _ => Err(format!("Expected <x>,<z>,<yaw>, got {value}")),
    }
}

/// Type alias for a result that simply returns a string on error, this will be output
/// on stderr and process returns a failed exit code.
pub type CliResult<T> = Result<T, String>;


/// Entrypoint.
fn main() -> ExitCode {

    let args = Cli::parse();

    let game_dir = args.game_dir.as_deref()
        .ok_or_else(|| format!("The game's directory is required, give --game-dir or set WOT_GAME_DIR"));

    let res = match args.cmd {
        Some(Command::App(app)) => match app.cmd {
            AppCommand::Login(args) => login::run(args),
            AppCommand::Base(args) => game_dir.and_then(|dir| base::run(args, dir)),
            AppCommand::Proxy(args) => game_dir.and_then(|dir| proxy::run(args, dir)),
            AppCommand::Dev(args) => game_dir.and_then(|dir| dev::run(args, dir)),
        },
        Some(Command::Server(args)) => game_dir.and_then(|dir| cluster::server::run(args, dir)),
        Some(Command::Proxy(args)) => game_dir.and_then(|dir| cluster::proxy::run(args, dir)),
        Some(Command::Dev(args)) => game_dir.and_then(|dir| cluster::dev::run(args, dir)),
        Some(Command::Tool(args)) => game_dir.and_then(|dir| tool::run(args, dir)),
        #[cfg(feature = "gui")]
        Some(Command::Gui(_)) | None => gui::run(args.game_dir.as_deref()),
        #[cfg(not(feature = "gui"))]
        None => Err(format!("A command is required, see --help")),
    };

    if let Err(message) = res {
        eprintln!("{message}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }

}

/// Log to the console, each line after the app's name if any, its port say, and to this
/// trace file.
///
/// The console gets the usual human-readable, env-filtered log. The trace file always
/// gets INFO-and-up (regardless of RUST_LOG) as JSON Lines, one line per event with its
/// structured fields (element id, request id, decoded/raw content, ...), so a full
/// session (login, hangar, a battle, ...) can be replayed and its message exchanges
/// reconstructed afterwards -- this is the same `tracing` call sites used for the
/// console, just fanned out to a second, always-on, structured sink instead of a
/// bespoke logging path. TRACE is deliberately excluded here: it's internal
/// packet/channel transport bookkeeping (sequence numbers, acks, fragment reassembly,
/// ...), not application-level protocol content -- it'd drown out the actually useful
/// element-level events in the trace file.
fn init_tracing(trace_path: &str, name: Option<&str>) -> CliResult<()> {

    let trace_file = File::create(trace_path)
        .map_err(|e| format!("Failed to create trace file at {trace_path}: {e}"))?;

    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer()
            .event_format(AppLogFormat {
                name: name.map(str::to_string),
                format: Format::default(),
            })
            .with_filter(EnvFilter::builder()
                .with_default_directive(LevelFilter::DEBUG.into())
                .from_env_lossy()))
        .with(tracing_subscriber::fmt::layer()
            .json()
            .with_writer(std::sync::Mutex::new(trace_file))
            .with_filter(LevelFilter::INFO))
        .init();

    Ok(())

}

/// The console's log format: each line after its app's name, if any, then as tracing's
/// default format writes it, so that the lines of the apps of one terminal tell apart.
struct AppLogFormat {
    /// The app's name, its port say.
    name: Option<String>,
    /// How the rest of the line is written.
    format: Format,
}

impl<S, N> FormatEvent<S, N> for AppLogFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        if let Some(name) = &self.name {
            write!(writer, "[{name}] ")?;
        }
        self.format.format_event(ctx, writer, event)
    }
}

/// Load the script model (entities, interfaces, aliases) for the game installed at
/// `dir`, the same way `wg-toolkit-cli`'s old `bootstrap` codegen command used to --
/// except this is loaded fresh at every startup instead of being turned into generated
/// Rust source, since `base::App` now resolves everything dynamically against it.
fn load_script(dir: &Path) -> CliResult<Script> {

    let fs = ResFilesystem::new(dir.join("res"))
        .map_err(|e| format!("Failed to open resource filesystem, reason: {e}"))?;

    script::load(&fs)
        .map_err(|e| format!("Failed to load script model, reason: {e}"))

}

impl LoginArgs {

    /// The private key the login app decrypts login requests with.
    pub fn encryption_key(&self) -> CliResult<Option<Arc<RsaPrivateKey>>> {

        let Some(priv_key_path) = self.priv_key_path.as_deref() else { return Ok(None) };

        let priv_key_content = fs::read_to_string(priv_key_path)
            .map_err(|e| format!("Failed to read private key at {}: {e}", priv_key_path.display()))?;

        Ok(Some(Arc::new(RsaPrivateKey::from_pkcs8_pem(&priv_key_content)
            .map_err(|e| format!("Failed to decode PKCS#8 private key: {e}"))?)))

    }

}

impl RealLoginArgs {

    /// The public key the login proxy encrypts login requests to the real login app
    /// with.
    pub fn encryption_key(&self) -> CliResult<Option<Arc<RsaPublicKey>>> {

        let Some(pub_key_path) = self.real_pub_key_path.as_deref() else { return Ok(None) };

        let pub_key_content = fs::read_to_string(pub_key_path)
            .map_err(|e| format!("Failed to read public key at {}: {e}", pub_key_path.display()))?;

        Ok(Some(Arc::new(RsaPublicKey::from_public_key_pem(&pub_key_content)
            .map_err(|e| format!("Failed to decode PEM public key: {e}"))?)))

    }

}

/// Addresses to bind base apps at, one per port of a range, as `<ip>:<first>-<last>`, of
/// two ports at least: a new build's base app starts beside the old one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BindRange {
    /// The address bound, on every port.
    ip: Ipv4Addr,
    /// The first port of the range.
    first_port: u16,
    /// The last port of the range, included.
    last_port: u16,
}

impl BindRange {

    /// The first address of the range.
    pub fn first(&self) -> SocketAddrV4 {
        SocketAddrV4::new(self.ip, self.first_port)
    }

    /// Every address of the range, the first port first.
    pub fn addrs(&self) -> impl Iterator<Item = SocketAddrV4> + '_ {
        (self.first_port..=self.last_port).map(|port| SocketAddrV4::new(self.ip, port))
    }

}

impl FromStr for BindRange {

    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {

        let Some(ip_ports) = value.rsplit_once(':') else {
            return Err(format!("Expected <ip>:<first>-<last>, got {value}"));
        };

        let Some(port_range) = ip_ports.1.split_once('-') else {
            return Err(format!("Expected a range of ports, <first>-<last>, got {}", ip_ports.1));
        };

        let ip = ip_ports.0.parse::<Ipv4Addr>()
            .map_err(|e| format!("Expected an IPv4 address, got {}: {e}", ip_ports.0))?;
        let range = Self {
            ip,
            first_port: parse_port(port_range.0)?,
            last_port: parse_port(port_range.1)?,
        };

        if range.last_port <= range.first_port {
            return Err(format!("Expected two ports at least, the last after the first, got {}", ip_ports.1));
        }

        Ok(range)

    }

}

impl fmt::Display for BindRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}-{}", self.ip, self.first_port, self.last_port)
    }
}

/// Parse a port of a range.
fn parse_port(port: &str) -> Result<u16, String> {
    port.parse::<u16>().map_err(|e| format!("Expected a port, got {port}: {e}"))
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn bind_range_parse() {

        let range = "0.0.0.0:20017-20020".parse::<BindRange>().unwrap();
        assert_eq!(range.first(), SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 20017));
        assert_eq!(range.addrs().count(), 4);
        assert_eq!(range.to_string(), "0.0.0.0:20017-20020");

        assert!("127.0.0.1:20017".parse::<BindRange>().is_err());
        assert!("127.0.0.1:20017-20017".parse::<BindRange>().is_err());
        assert!("127.0.0.1:20020-20017".parse::<BindRange>().is_err());
        assert!("127.0.0.1:20017-".parse::<BindRange>().is_err());
        assert!("20017-20020".parse::<BindRange>().is_err());

    }

}
