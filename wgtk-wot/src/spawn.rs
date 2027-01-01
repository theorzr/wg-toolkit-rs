//! Extracting where the real server starts the vehicles of random standard battles,
//! each map's spawn slots, from battle replays of the game's, for
//! `res::arena_def` to start a battle's vehicles where the real server does.
//!
//! The real server starts each team's vehicles on slots of its own per map and team,
//! each class on its own, which the client's map definitions don't hold. A replay's
//! client sees its own team from the start, its allies created where they stand before
//! the battle begins: so merged, its replays show each team's slots, and the classes
//! started on each.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::fmt::Write as _;
use std::fs;
use std::io;

use glam::Vec2;

use wgtk::replay::{Replay, ReplayRecord};
use wgtk::program::ProgramResult;
use wgtk::res::fs::ResFilesystem;

use crate::res::arena_def::ArenaGameplay;
use crate::res::item_def::VehicleClass;
use crate::SpawnsArgs;


/// The battle type of random battles in a replay's description,
/// `ARENA_BONUS_TYPE.REGULAR`.
const RANDOM_BATTLE: u64 = 1;

/// How the real servers' names start, a replay's `serverName`: `WOT EU1`, `WOT ASIA1`,
/// `US Central` say. Ours are named otherwise.
const REAL_SERVER_PREFIXES: [&str; 2] = ["WOT ", "US "];

/// How long after the first vehicle a replay's allies may be created and still stand
/// at their start, in seconds. Our choice: its client gets them all at once.
const START_WINDOW: f32 = 3.0;

/// How close two starts are to be the same slot, in metres. Our choice: the same
/// slot's starts are centimetres apart, two slots metres.
const SLOT_RADIUS: f32 = 2.0;


pub fn run(args: SpawnsArgs, game_dir: &Path) -> ProgramResult<()> {

    let fs = ResFilesystem::new(game_dir.join("res"))
        .map_err(|e| format!("Failed to open the game's resources: {e}"))?;
    let classes = VehicleClass::by_vehicle(&fs)
        .map_err(|e| format!("Failed to read the vehicles' classes: {e}"))?;

    let mut paths = Vec::new();
    for path in &args.replays {
        collect_replays(path, &mut paths)
            .map_err(|e| format!("Failed to list the replays at {}: {e}", path.display()))?;
    }

    let mut slots = BTreeMap::<(String, u8), Vec<FoundSlot>>::new();
    let mut battles = BTreeMap::<(String, u8), u32>::new();
    for path in &paths {
        let replay = match Replay::open(path) {
            Ok(replay) => replay,
            Err(e) => {
                eprintln!("Ignored the replay at {}: {e}", path.display());
                continue;
            }
        };
        let team_start = ReplayedTeamStart::read(
            &replay,
            args.version.as_deref(),
            &args.map,
            &classes,
        );
        let Some(team_start) = team_start else { continue };
        let key = (team_start.map, team_start.team);
        *battles.entry(key.clone()).or_default() += 1;
        let team_slots = slots.entry(key).or_default();
        for &(position, yaw, class) in &team_start.starts {
            FoundSlot::add(team_slots, position, yaw, class);
        }
    }
    eprintln!("Read {} replays of random standard battles out of {}", battles.values().sum::<u32>(), paths.len());

    let mut team_rows = BTreeMap::<(String, u8), Vec<String>>::new();
    for ((map, team), team_slots) in &mut slots {
        team_slots.sort_by(|a, b| b.battles().cmp(&a.battles()));
        eprintln!("{map} team {team}: {} battles, {} slots", battles[&(map.clone(), *team)], team_slots.len());
        let rows = team_rows.entry((map.clone(), *team)).or_default();
        rows.extend(team_slots.iter().map(|slot| slot.row(map, *team)));
    }

    // Updating some maps keeps the other maps' rows already written, and those of the
    // maps no replay was read of.
    let header = table_header();
    let replaced_maps = slots.keys()
        .map(|(map, _)| map.clone())
        .collect::<BTreeSet<_>>();
    for map in args.map.iter().filter(|&map| !replaced_maps.contains(map)) {
        eprintln!("Kept the slots of {map}: no replay of it read");
    }
    if let Some(path) = args.output.as_deref().filter(|path| !args.map.is_empty() && path.exists()) {
        team_rows.extend(kept_rows(path, &header, &replaced_maps)?);
    }

    let mut table = header;
    table.push('\n');
    for row in team_rows.values().flatten() {
        table.push_str(row);
        table.push('\n');
    }

    match &args.output {
        Some(path) => fs::write(path, table)
            .map_err(|e| format!("Failed to write the slots at {}: {e}", path.display())),
        None => {
            print!("{table}");
            Ok(())
        }
    }

}

/// Add the replays at this path to these: itself if a file, those under it if a
/// directory.
fn collect_replays(path: &Path, paths: &mut Vec<PathBuf>) -> io::Result<()> {

    if !path.is_dir() {
        paths.push(path.to_path_buf());
        return Ok(());
    }

    let mut entries = fs::read_dir(path)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort();
    for entry in entries {
        if entry.is_dir() || entry.extension().is_some_and(|extension| extension == "wotreplay") {
            collect_replays(&entry, paths)?;
        }
    }

    Ok(())

}

/// Where a replay's battle started its client's team.
struct ReplayedTeamStart {
    /// The name of its battle's map, `08_ruinberg` say.
    map: String,
    /// Its client's team, 1 or 2, as the replay numbers it.
    team: u8,
    /// Where each of the team's vehicles started, on the ground plane, its yaw and its
    /// class.
    starts: Vec<(Vec2, f32, VehicleClass)>,
}

impl ReplayedTeamStart {

    /// Where a replay's battle started its client's team, for a random standard battle
    /// on a real server, of a client version starting with `version` if given, on one
    /// of these maps if any, recorded from before the battle began. Its vehicles of a
    /// class not in these, every vehicle's by its `nation:name`, are left out.
    fn read(
        replay: &Replay,
        version: Option<&str>,
        maps: &[String],
        classes: &HashMap<String, VehicleClass>,
    ) -> Option<Self> {

        let description = replay.blocks.first()
            .and_then(|block| serde_json::from_str::<serde_json::Value>(block).ok())?;
        let real_server = description["serverName"].as_str()
            .is_some_and(|server| REAL_SERVER_PREFIXES.iter().any(|prefix| server.starts_with(prefix)));
        let wanted_version = version.is_none_or(|version| {
            description["clientVersionFromExe"].as_str().is_some_and(|client| client.starts_with(version))
        });
        let random_standard = description["battleType"].as_u64() == Some(RANDOM_BATTLE)
            && description["gameplayID"].as_str() == Some(ArenaGameplay::Ctf.name());
        if !real_server || !wanted_version || !random_standard {
            return None;
        }

        let map = description["mapName"].as_str()?.to_string();
        if !maps.is_empty() && !maps.contains(&map) {
            return None;
        }

        let player_name = description["playerName"].as_str()?;
        let vehicles = description["vehicles"].as_object()?;
        let team = vehicles.values()
            .find(|vehicle| vehicle["name"].as_str() == Some(player_name))
            .and_then(|vehicle| vehicle["team"].as_u64())? as u8;
        let vehicle_teams = vehicles.iter()
            .filter_map(|(entity_id, vehicle)| Some((entity_id.parse::<u32>().ok()?, vehicle["team"].as_u64()?)))
            .collect::<BTreeMap<_, _>>();
        let vehicle_classes = vehicles.iter()
            .filter_map(|(entity_id, vehicle)| {
                let class = classes.get(vehicle["vehicleType"].as_str()?)?;
                Some((entity_id.parse::<u32>().ok()?, *class))
            })
            .collect::<BTreeMap<_, _>>();

        // Its client's team's vehicles created at first. An enemy among them means the
        // battle had begun when it started recording, enemies being hidden before.
        let mut starts = Vec::new();
        let mut first_time = None;
        for packet in replay.packets() {
            let Ok(packet) = packet else { break };
            let Ok(ReplayRecord::EntityCreate(create)) = packet.record() else { continue };
            let Some(&vehicle_team) = vehicle_teams.get(&create.entity_id) else { continue };
            let first_time = *first_time.get_or_insert(packet.time);
            if packet.time > first_time + START_WINDOW {
                break;
            }
            if vehicle_team != u64::from(team) {
                return None;
            }
            if let Some(&class) = vehicle_classes.get(&create.entity_id) {
                let position = Vec2::new(create.position.x, create.position.z);
                starts.push((position, create.direction.z, class));
            }
        }

        Some(Self { map, team, starts })

    }

}

/// A spawn slot replays showed.
struct FoundSlot {
    /// The sum of the positions it was seen at, on the ground plane.
    position_sum: Vec2,
    /// The sum of the directions it faced, as unit vectors on the ground plane, so that
    /// yaws either side of ±π average right.
    heading_sum: Vec2,
    /// How many battles started a vehicle of each class on it, by class.
    class_battles: [u32; VehicleClass::ALL.len()],
}

impl FoundSlot {

    /// A vehicle of this class started at this position and yaw: on the slot it's within
    /// [`SLOT_RADIUS`] of among these, else on a new one.
    fn add(slots: &mut Vec<FoundSlot>, position: Vec2, yaw: f32, class: VehicleClass) {

        let heading = Vec2::new(yaw.sin(), yaw.cos());
        let index = slots.iter().position(|slot| slot.position().distance(position) <= SLOT_RADIUS);
        let index = index.unwrap_or_else(|| {
            slots.push(FoundSlot {
                position_sum: Vec2::ZERO,
                heading_sum: Vec2::ZERO,
                class_battles: [0; VehicleClass::ALL.len()],
            });
            slots.len() - 1
        });

        let slot = &mut slots[index];
        slot.position_sum += position;
        slot.heading_sum += heading;
        slot.class_battles[class as usize] += 1;

    }

    /// Where it is, on the ground plane: the mean of where it was seen.
    fn position(&self) -> Vec2 {
        self.position_sum / self.battles() as f32
    }

    /// How many battles started a vehicle on it.
    fn battles(&self) -> u32 {
        self.class_battles.iter().sum()
    }

    /// Its row in the slots table, as this map's and team's.
    fn row(&self, map: &str, team: u8) -> String {

        let position = self.position();
        let mut row = format!("{map},{team},{:.2},{:.2},{:.3}", position.x, position.y, self.yaw());
        for class_battles in self.class_battles {
            write!(row, ",{class_battles}").unwrap();
        }

        row

    }

    /// Its yaw, in radians: the mean of those it was seen facing.
    fn yaw(&self) -> f32 {
        self.heading_sum.x.atan2(self.heading_sum.y)
    }

}

/// The slots table's header row: `map,team,x,z,yaw`, then each class's tag in the order
/// of [`VehicleClass::ALL`].
fn table_header() -> String {

    let mut header = String::from("map,team,x,z,yaw");
    for class in VehicleClass::ALL {
        write!(header, ",{}", class.tag()).unwrap();
    }

    header

}

/// The rows of the slots table at this path, by map and team, but those of these maps.
fn kept_rows(
    path: &Path,
    header: &str,
    replaced_maps: &BTreeSet<String>,
) -> ProgramResult<BTreeMap<(String, u8), Vec<String>>> {

    let table = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read the slots at {}: {e}", path.display()))?;
    let mut lines = table.lines();
    if lines.next() != Some(header) {
        return Err(format!("Failed to update the slots at {}: its columns differ from ours", path.display()));
    }

    let mut rows = BTreeMap::<(String, u8), Vec<String>>::new();
    for line in lines.filter(|line| !line.is_empty()) {
        let mut fields = line.split(',');
        let map = fields.next().unwrap_or_default();
        let team = fields.next()
            .and_then(|team| team.parse::<u8>().ok())
            .ok_or_else(|| format!("Failed to read the slots at {}: bad row: {line}", path.display()))?;
        if !replaced_maps.contains(map) {
            rows.entry((map.to_string(), team)).or_default().push(line.to_string());
        }
    }

    Ok(rows)

}
