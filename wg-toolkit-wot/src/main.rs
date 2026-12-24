//! A World of Tanks server built on wg-toolkit.

mod database;
mod login;
mod base;
mod proxy;
mod tool;
mod game;

use std::net::{SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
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

use wgtk::util::socket::RangeSocketAddr;
use wgtk::net::socket::PacketSocket;
use wgtk::res::fs::ResFilesystem;
use wgtk::script::{self, Script};
use wgtk::db::PublishAddr;

use crate::base::DebugChannel;


/// World of Tanks server tools.
///
/// `app` runs an app of a server, or of a proxy of the real one, which links with a hub:
/// `wgtk hub run` runs one, and the apps with it. `tool` works on files offline, without
/// running any app. A server:
///
///   $ wgtk hub run -s 'wot app login' -s 'wot app base --bind 127.0.0.1:20017-20020'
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
    pub cmd: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    App(AppArgs),
    Tool(ToolArgs),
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
}

/// Run a login app.
///
/// It logs clients in and hands them over to the base apps its hub places them on. With
/// `--real-login-app`, it forwards them to the real login app instead, and hands them
/// over to a base proxy (`app proxy`).
#[derive(Debug, Args)]
pub struct AppLoginArgs {
    /// The address where the login app should be bound. Given a range of
    /// ports, as 127.0.0.1:20017-20020, it takes a free one at random.
    #[arg(long, default_value = "127.0.0.1:20016")]
    pub bind: RangeSocketAddr,
    #[command(flatten)]
    pub login: LoginArgs,
    /// The hub to link with, `wgtk hub run`'s `--bind`.
    #[arg(long, default_value = "127.0.0.1:20019", env = "WGTK_HUB")]
    pub hub: SocketAddr,
    /// Forward login requests to this real login app, instead of logging clients in.
    #[arg(long)]
    pub real_login_app: Option<SocketAddrV4>,
    #[command(flatten)]
    pub real: RealLoginArgs,
    /// The file of the database the accounts are in, made if missing, the same for every
    /// login and base app of the cluster. A player's first login creates its account, with the
    /// password it gives. Its role there, `player` until changed to `dev`, says the chat
    /// commands it may use. Not with `--real-login-app`.
    #[arg(long, default_value = "wot.sqlite", env = "WGTK_DATABASE", conflicts_with = "real_login_app")]
    pub database: PathBuf,
}

/// Run a base app.
///
/// It takes the clients the hub it links with hands over. On SIGTERM, it drains:
/// it takes no more clients, and stops once those it has left.
#[derive(Debug, Args)]
pub struct AppBaseArgs {
    /// The address where the base app should be bound. Given a range of
    /// ports, as 127.0.0.1:20017-20020, it takes a free one at random.
    #[arg(long, default_value = "127.0.0.1:20017")]
    pub bind: RangeSocketAddr,
    /// The address where the other base apps of the cluster reach this one, on a free port by
    /// default. Their calls aren't encrypted: it has to be on a private network, that of the
    /// computer itself unless they run on several.
    #[arg(long, default_value = "127.0.0.1:0")]
    pub peer_bind: RangeSocketAddr,
    /// The hub to link with, `wgtk hub run`'s `--bind`.
    #[arg(long, default_value = "127.0.0.1:20019", env = "WGTK_HUB")]
    pub hub: SocketAddr,
    /// The file of the database what the players change is kept in, the same as the login
    /// apps' of the cluster.
    #[arg(long, default_value = "wot.sqlite", env = "WGTK_DATABASE")]
    pub database: PathBuf,
    #[command(flatten)]
    pub base: BaseArgs,
}

/// Run a base proxy.
///
/// It takes the clients a login proxy (`app login --real-login-app`) logs in, which the
/// hub it links with hands over, and forwards them to their real base app, logging
/// everything they exchange.
#[derive(Debug, Args)]
pub struct AppProxyArgs {
    /// The address where the base proxy should be bound. Given a range of
    /// ports, as 127.0.0.1:20017-20020, it takes a free one at random.
    #[arg(long, default_value = "127.0.0.1:20017")]
    pub bind: RangeSocketAddr,
    /// The hub to link with, `wgtk hub run`'s `--bind`.
    #[arg(long, default_value = "127.0.0.1:20019", env = "WGTK_HUB")]
    pub hub: SocketAddr,
    /// The real login app the login proxies forward to, only to check the base apps
    /// clients are switched to are on its network.
    #[arg(long)]
    pub real_login_app: SocketAddrV4,
    #[command(flatten)]
    pub capture: CaptureArgs,
}

/// Work on files offline, without running any app.
///
/// `replay` decodes the captures `app proxy --capture` records, `drive` and `spawns` read the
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
/// The capture is the file `app proxy --capture` records: every
/// base app packet, decrypted, then gzip-compressed.
///
/// Output:
///
/// - The console gets the proxy's protocol trace, one line per element, such as
///   `<- Nrl update: …`, filtered by RUST_LOG (INFO and up without it).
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
/// `data/map/spawn_slots.csv` holds them.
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
///   wot tool spawns --version 2.4 --map 105_germany <replays> -o data/map/spawn_slots.csv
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
    /// A map random battles are on, by its name in the game's
    /// `scripts/arena_defs/_list_.xml`. Can be repeated: each battle is on one of them,
    /// drawn at random. By default, every map with standard battles but the game's event
    /// maps. Training rooms' battles are on their own map, whichever this says.
    #[arg(long)]
    pub map: Vec<String>,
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
    /// the base app's if none, and a host name resolved as the server starts. That of the
    /// most specific network a client is in wins, else it is told the address the base app is
    /// bound to, or its computer's main one if bound to `0.0.0.0`. Can be repeated.
    #[arg(long, alias = "advertise", value_name = "NETWORK/PREFIX=HOST[:PORT]")]
    pub publish_addr: Vec<PublishAddr>,
    /// How long the players in the random queue wait, in seconds, for others to fill their
    /// battle, which starts before if full. The queue is the cluster's: the options of the
    /// base app hosting it count.
    #[arg(long, default_value_t = 10)]
    pub random_queue_wait: u64,
    /// How many players a random battle needs to start: they wait longer for them. They
    /// split between the two teams, one each in turn.
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(2..))]
    pub random_queue_min_players: u32,
    /// How many players each of the two teams of a random battle has at most, the others
    /// going into another battle.
    #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u32).range(1..))]
    pub random_queue_team_size: u32,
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
        Command::App(app) => match app.cmd {
            AppCommand::Login(args) => login::run(args),
            AppCommand::Base(args) => game_dir.and_then(|dir| base::run(args, dir)),
            AppCommand::Proxy(args) => game_dir.and_then(|dir| proxy::run(args, dir)),
        },
        Command::Tool(args) => game_dir.and_then(|dir| tool::run(args, dir)),
    };

    if let Err(message) = res {
        eprintln!("{message}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }

}

/// Bind the socket of an app on a free port of this range.
fn bind_app(range: RangeSocketAddr) -> CliResult<PacketSocket> {
    PacketSocket::bind(range).map_err(|e| format!("Failed to bind the app at {range}: {e}"))
}

/// Where the socket of an app is bound, on IPv4 as its clients are told addresses.
fn app_addr(socket: &PacketSocket) -> CliResult<SocketAddrV4> {
    match socket.addr() {
        Ok(SocketAddr::V4(addr)) => Ok(addr),
        Ok(SocketAddr::V6(addr)) => Err(format!("Expected an app bound on IPv4, got {addr}")),
        Err(e) => Err(format!("Failed to read the address of the app: {e}")),
    }
}

/// Log to the console, each line after the app's name if any, its port say, and to this
/// trace file.
///
/// The console gets the usual human-readable log, filtered by RUST_LOG, or INFO-and-up
/// without it. The trace file always gets DEBUG-and-up as JSON Lines, one line per event with its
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
                .with_default_directive(LevelFilter::INFO.into())
                .from_env_lossy()))
        .with(tracing_subscriber::fmt::layer()
            .json()
            .with_writer(std::sync::Mutex::new(trace_file))
            .with_filter(LevelFilter::DEBUG))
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
