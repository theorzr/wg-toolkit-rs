//! A World of Tanks server built on wgtk.

mod base;
mod drive;
mod spawn;
mod res;
mod db;

use std::process::ExitCode;
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use wgtk::app::login::DEFAULT_PASSWORD_LEN_MIN;
use wgtk::util::socket::RangeSocketAddr;
use wgtk::app::db::PublishAddr;
use wgtk::program;

use crate::base::DebugChannel;


/// World of Tanks server.
///
/// `base` runs a base app, those sharing a database making a cluster with the login apps of `wgtk-login`, which
/// `wgtk-run` runs together. `drive` and `spawns` work on files offline, without running any app. A server:
///
///   $ wgtk-run wgtk-login 'wgtk-wot base --bind 127.0.0.1:20017-20020'
///
/// The client should be modified to register the login app into
/// `res/scripts_config.xml`, with the login app's public key when given its private
/// key. Use the following Packed XML filter to register it into the file:
///
///   $ wgtk-pxml -f D:\Games\WoT\res\scripts_config.xml.bak0000 --raw '$tmp=login/host;$n=str(WGTK);$u=str(localhost:20016);$tmp/name=$n;$tmp/short_name=$n;$tmp/url=$u;$tmp/url_token=$u;$tmp/public_key_path=str(loginapp_wgtk.pubkey);$tmp/periphery_id=int(205);login/host[^]=$tmp' > D:\Games\WoT\res\scripts_config.xml
///
#[derive(Debug, Parser)]
#[command(version, author, disable_help_subcommand = true, max_term_width = 100)]
pub struct Cli {
    /// Path to the game's directory, used to load its script model (entities,
    /// interfaces, aliases) dynamically at startup -- see `wgtk::script::load`.
    #[arg(long, global = true, env = "WGTK_GAME_DIR")]
    pub game_dir: Option<PathBuf>,
    #[command(subcommand)]
    pub cmd: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Base(BaseArgs),
    Drive(DriveArgs),
    Spawns(SpawnsArgs),
}

/// Run a base app.
///
/// It takes the clients that the login apps of its cluster hand over. On SIGTERM, it drains:
/// it takes no more clients, and stops once those it has left.
#[derive(Debug, Args)]
pub struct BaseArgs {
    /// The address where the base app should be bound. Given a range of
    /// ports, as 127.0.0.1:20017-20020, it takes a free one at random.
    #[arg(long, default_value = "127.0.0.1:20017")]
    pub bind: RangeSocketAddr,
    /// The address where the other base apps of the cluster reach this one, on a free port by
    /// default. Their calls aren't encrypted: it has to be on a private network, that of the
    /// computer itself unless they run on several.
    #[arg(long, default_value = "127.0.0.1:0")]
    pub peer_bind: RangeSocketAddr,
    /// The file of the database what the players change is kept in, the same as the login
    /// apps' of the cluster.
    #[arg(long, default_value = "wgtk.sqlite", env = "WGTK_DB", value_name = "FILE")]
    pub db: PathBuf,
    /// A map random battles are on, by its name in the game's
    /// `scripts/arena_defs/_list_.xml`. Can be repeated: each battle is on one of them,
    /// drawn at random. By default, every map with standard battles but the game's event
    /// maps. Training rooms' battles are on their own map, whichever this says.
    #[arg(long)]
    pub map: Vec<String>,
    /// What battles draw to be debugged in the world of the players having the permission
    /// `battle.debug`, until they change it with `/debug`, as a list of channels,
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
    /// How many characters a player's new password has at least, as it changes it in its
    /// garage's chat with the server. That of a new account is checked by the login app.
    #[arg(long, default_value_t = DEFAULT_PASSWORD_LEN_MIN)]
    pub password_len_min: usize,
    /// Whom the players should ask for a copy of what the server keeps of them, or to delete it, an email say, as
    /// `/privacy` tells them in their garage's chat with the server.
    #[arg(long, value_name = "TEXT")]
    pub privacy_contact: Option<String>,
}

/// Work on drives: how the real server moved one vehicle, the controls it drove it by
/// and the positions it gave it, which our physics replays.
#[derive(Debug, Args)]
pub struct DriveArgs {
    #[command(subcommand)]
    pub cmd: DriveCommand,
}

#[derive(Debug, Subcommand)]
pub enum DriveCommand {
    Extract(DriveExtractArgs),
    Harness(DriveHarnessArgs),
    Render(DriveRenderArgs),
}

/// Extract a vehicle's drive from a battle replay of the game's, for `drive harness`
/// and `drive render`.
///
/// A drive is how the real server moved one vehicle: the controls it drove it by and
/// the positions it gave it, which `base::battle::physics::captured` replays through our hull.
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
pub struct DriveExtractArgs {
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
pub struct DriveHarnessArgs {
    /// The drives, `.csv` files as `drive extract` writes them, or directories of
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
/// driven by its controls, as `drive harness` does. The page shows them from
/// above, the real vehicle's path and ours in each window, the static models' steep
/// faces near it, and both vehicles at a time picked on a timeline of how far apart
/// they are. The standard output gets the errors at the windows' ends, as the harness
/// prints them.
#[derive(Debug, Args)]
#[command(verbatim_doc_comment)]
pub struct DriveRenderArgs {
    /// The drive, a `.csv` file as `drive extract` writes it.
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
///   wgtk-wot spawns --version 2.4 --map 105_germany <replays> -o data/map/spawn_slots.csv
#[derive(Debug, Args)]
#[command(verbatim_doc_comment)]
pub struct SpawnsArgs {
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

/// Parse a `--spawn` value, `<x>,<z>,<yaw>`.
fn parse_spawn(value: &str) -> Result<(f32, f32, f32), String> {
    let parts = value.split(',').map(str::trim).map(str::parse::<f32>).collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Expected <x>,<z>,<yaw>: {e}"))?;
    match parts[..] {
        [x, z, yaw] => Ok((x, z, yaw)),
        _ => Err(format!("Expected <x>,<z>,<yaw>, got {value}")),
    }
}


fn main() -> ExitCode {

    let args = Cli::parse();
    let game_dir = args.game_dir.as_deref()
        .ok_or_else(|| format!("The game's directory is required, give --game-dir or set WGTK_GAME_DIR"));

    let result = match args.cmd {
        Command::Base(args) => game_dir.and_then(|dir| base::run(args, dir)),
        Command::Drive(args) => game_dir.and_then(|dir| drive::run(args, dir)),
        Command::Spawns(args) => game_dir.and_then(|dir| spawn::run(args, dir)),
    };

    program::exit(result)

}
