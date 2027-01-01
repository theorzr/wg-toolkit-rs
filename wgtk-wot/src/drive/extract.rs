//! Extracting a vehicle's drive from a battle replay of the game's, for the drive
//! harness, see the `harness` module, to compare our hull with the real server's.
//!
//! A replay holds what its client received: every vehicle's `engineMode`, whose flags
//! are the movement flags the server drives it by, its `siegeState`, and its positions.
//! So any vehicle its client saw long enough makes a drive, not only its player's. Its
//! NRL updates give its player's own vehicle's liquid fuel boosters' state too.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::fs;

use glam::Vec3;

use wgtk::replay::{Replay, ReplayEntityCreate, ReplayRecord};
use wgtk::app::client::element::{NrlBody, NrlNode};
use wgtk::program::{self, ProgramResult};
use wgtk::app::nrl::{NrlChange, NrlTree};
use wgtk::app::dispatch::ScriptDispatch;
use wgtk::script::{StringValue, Value};
use wgtk::net::codec::Codec;

use crate::DriveExtractArgs;


/// How close another vehicle must come to the drive's for its positions to be part of
/// the drive, in metres, so the hull collides with it. Our choice: farther ones never
/// touch it.
const OTHER_RANGE: f32 = 20.0;

/// `VEHICLE_SIEGE_STATE.DISABLED`: a vehicle out of its siege mode.
const SIEGE_DISABLED: u8 = 0;

/// `VEHICLE_SIEGE_STATE.ENABLED`: a vehicle in its siege mode.
const SIEGE_ENABLED: u8 = 2;

/// How far the NRL type ids of a replay's components may be from ours, see
/// [`nrl_id_offset`]. Our choice: a few components added or removed between versions.
const NRL_ID_OFFSET_RANGE: i32 = 16;


pub fn run(args: DriveExtractArgs, game_dir: &Path) -> ProgramResult<()> {

    let mut dispatch = ScriptDispatch::new(program::load_script(game_dir)?);
    let replay = Replay::open(&args.replay)
        .map_err(|e| format!("Failed to read the replay at {}: {e}", args.replay.display()))?;
    let nrl_id_offset = nrl_id_offset(&replay, &dispatch)?;
    if nrl_id_offset != 0 {
        eprintln!("Read the replay's NRL component type ids {nrl_id_offset} off ours");
    }
    dispatch.set_nrl_id_offset(nrl_id_offset);
    let replayed = ReplayedBattle::read(&replay, &dispatch)?;

    for (entity_id, vehicle) in &replayed.vehicles {
        eprintln!(
            "Vehicle {entity_id}: {} ({} bytes of descriptor), {} controls, {} positions, {} nitro states",
            vehicle.name,
            vehicle.descr.len(),
            vehicle.controls.len(),
            vehicle.positions.len(),
            vehicle.nitro.len(),
        );
    }

    let entity_id = match args.vehicle {
        Some(entity_id) => entity_id,
        None => replayed.player_vehicle()
            .ok_or_else(|| format!("Failed to find the player's vehicle: give --vehicle"))?,
    };
    let file_name = args.replay.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let drive = replayed.drive(entity_id, file_name)?;

    match &args.output {
        Some(path) => fs::write(path, drive)
            .map_err(|e| format!("Failed to write the drive at {}: {e}", path.display())),
        None => {
            print!("{drive}");
            Ok(())
        }
    }

}

/// What a replay shows of its battle's vehicles.
struct ReplayedBattle {
    /// The name of its battle's map, its space's directory.
    space: Option<String>,
    /// The name of its client's player.
    player_name: Option<String>,
    /// Its vehicles, by their entity id.
    vehicles: BTreeMap<u32, ReplayedVehicle>,
}

/// What a replay shows of one of its battle's vehicles.
#[derive(Default)]
struct ReplayedVehicle {
    /// Its player's name.
    name: String,
    /// Its compact descriptor.
    descr: Vec<u8>,
    /// The movement flags of its `engineMode` when they changed, by replay time.
    controls: Vec<(f64, u8)>,
    /// Whether it was in its siege mode when that changed, by replay time.
    siege: Vec<(f64, bool)>,
    /// Its positions, by replay time: where, and its roll, pitch and yaw.
    positions: Vec<(f64, Vec3, Vec3)>,
    /// The `RECHARGEABLE_NITRO_STATE` of its liquid fuel boosters when it changed, by
    /// replay time: only its client's player's own vehicle's are known.
    nitro: Vec<(f64, u8)>,
}

impl ReplayedBattle {

    /// Read a replay's vehicles, their properties and NRL updates decoded with the game's
    /// scripts.
    fn read(replay: &Replay, dispatch: &ScriptDispatch) -> ProgramResult<Self> {

        let (vehicle_type_id, _) = dispatch.entity_from_name("Vehicle")
            .ok_or_else(|| format!("Failed to find the Vehicle entity in the game's scripts"))?;
        let (nitro_type_id, _) = dispatch.entity_from_name("RechargeableNitroController")
            .ok_or_else(|| format!("Failed to find the RechargeableNitroController component in the game's scripts"))?;

        let mut tree = NrlTree::new();
        let mut nrl_failures = 0;
        let player_name = replay.blocks.first()
            .and_then(|block| serde_json::from_str::<serde_json::Value>(block).ok())
            .and_then(|description| description.get("playerName")?.as_str().map(str::to_string));

        let mut battle = Self { space: None, player_name, vehicles: BTreeMap::new() };
        for packet in replay.packets() {

            let packet = packet.map_err(|e| format!("Failed to read the replay's packets: {e}"))?;
            let record = packet.record()
                .map_err(|e| format!("Failed to read a replay packet of kind {}: {e}", packet.kind))?;
            let time = f64::from(packet.time);

            match record {
                ReplayRecord::Space(space) => {
                    battle.space = Some(space.path.trim_start_matches("spaces/").to_string());
                }
                ReplayRecord::EntityCreate(create) if create.type_id == vehicle_type_id => {
                    let vehicle = battle.vehicles.entry(create.entity_id).or_default();
                    for (name, value) in created_properties(&create, dispatch) {
                        vehicle.set(&name, &value, time);
                    }
                }
                ReplayRecord::EntityProperty(property) => {
                    let Some(vehicle) = battle.vehicles.get_mut(&property.entity_id) else { continue };
                    let entity = dispatch.entity_from_id(vehicle_type_id).unwrap();
                    let Some(property_def) = entity.properties.get(property.index as usize) else { continue };
                    if let Ok(value) = Value::read(&mut &property.data[..], &property_def.ty) {
                        vehicle.set(&property_def.name, &value, time);
                    }
                }
                ReplayRecord::Position(position) => {
                    let Some(vehicle) = battle.vehicles.get_mut(&position.entity_id) else { continue };
                    let direction = Vec3::new(position.roll, position.pitch, position.yaw);
                    // Several at once: the last one stands.
                    if vehicle.positions.last().is_some_and(|&(last, _, _)| last == time) {
                        vehicle.positions.pop();
                    }
                    vehicle.positions.push((time, position.position, direction));
                }
                ReplayRecord::NrlCreate(mut stream) => {
                    if stream.decode_components(dispatch).is_err() {
                        nrl_failures += 1;
                    }
                    tree.apply(&stream, dispatch);
                }
                ReplayRecord::NrlData(data) => {
                    // Each holds whole records: so a record misread on our scripts throws
                    // off none of the next packet's.
                    tree.clear_data();
                    tree.push_data(data);
                }
                ReplayRecord::NrlUnlinkFlag => {
                    if tree.unlink_tree_node().is_err() {
                        nrl_failures += 1;
                    }
                }
                ReplayRecord::NrlUpdateFlag => {
                    let Ok(update) = tree.update_node(dispatch) else {
                        nrl_failures += 1;
                        continue;
                    };
                    let Some(vehicle) = update.entity_id.and_then(|entity_id| battle.vehicles.get_mut(&entity_id)) else { continue };
                    if let NrlChange::Set { property, value } = &update.change {
                        if update.type_id == nitro_type_id && &**property == "stateStatus" {
                            vehicle.set_nitro(value, time);
                        }
                    }
                }
                _ => {}
            }

        }

        if nrl_failures != 0 {
            eprintln!("Failed to decode {nrl_failures} NRL records, and the updates buffered after them");
        }

        Ok(battle)

    }

    /// The entity id of its client's player's vehicle, the one of its name.
    fn player_vehicle(&self) -> Option<u32> {
        let player_name = self.player_name.as_deref()?;
        self.vehicles.iter()
            .find(|(_, vehicle)| vehicle.name == player_name)
            .map(|(&entity_id, _)| entity_id)
    }

    /// The drive of one of its vehicles, see the harness's documentation for its
    /// layout, with the vehicles that came close to it.
    fn drive(&self, entity_id: u32, file_name: &str) -> ProgramResult<String> {

        let vehicle = self.vehicles.get(&entity_id)
            .ok_or_else(|| format!("Failed to find vehicle {entity_id} in the replay"))?;
        let others = self.vehicles.iter()
            .filter(|&(&other_id, other)| other_id != entity_id && other.comes_close(vehicle))
            .collect::<Vec<_>>();

        let mut lines = Vec::new();
        lines.push(format!(
            "# The drive of vehicle {entity_id}, {}'s, in the battle replay {file_name}, as `wgtk-wot drive`",
            vehicle.name,
        ));
        lines.push(format!("# extracts it: replay time in seconds, then `flags,<engineMode flags>`, `siege,<0|1>`"));
        lines.push(format!("# and `nitro,<RECHARGEABLE_NITRO_STATE>` as the server gave them, or"));
        lines.push(format!("# `pos,x,y,z,roll,pitch,yaw` its positions."));
        lines.push(format!("# controls,engine_mode"));
        if let Some(space) = &self.space {
            lines.push(format!("# space,{space}"));
        }
        lines.push(format!("# descr,{}", descr_bytes(&vehicle.descr)));
        for (other_id, other) in &others {
            lines.push(format!("# other,{other_id},{}", descr_bytes(&other.descr)));
        }

        let mut timed = Vec::new();
        for &(time, flags) in &vehicle.controls {
            timed.push((time, format!("flags,{flags}")));
        }
        for &(time, siege) in &vehicle.siege {
            timed.push((time, format!("siege,{}", u8::from(siege))));
        }
        for &(time, state) in &vehicle.nitro {
            timed.push((time, format!("nitro,{state}")));
        }
        for &(time, position, direction) in &vehicle.positions {
            timed.push((time, format!(
                "pos,{},{},{},{},{},{}",
                position.x,
                position.y,
                position.z,
                direction.x,
                direction.y,
                direction.z,
            )));
        }
        for (other_id, other) in &others {
            for &(time, position, direction) in &other.positions {
                timed.push((time, format!("other,{other_id},{},{},{},{}", position.x, position.y, position.z, direction.z)));
            }
        }
        // Stable: at the same time, controls come before positions, as they were given.
        timed.sort_by(|(a, _), (b, _)| a.total_cmp(b));

        let mut drive = String::new();
        for line in lines {
            writeln!(drive, "{line}").unwrap();
        }
        for (time, line) in timed {
            writeln!(drive, "{time},{line}").unwrap();
        }
        Ok(drive)

    }

}

/// The properties an entity entering the view is created with, by name, decoded with
/// the game's scripts, up to the first one that fails to decode.
fn created_properties(create: &ReplayEntityCreate, dispatch: &ScriptDispatch) -> Vec<(String, Value)> {

    let mut properties = Vec::new();
    let Some(entity) = dispatch.entity_from_id(create.type_id) else { return properties };
    let mut data = create.properties;
    let Some((&count, rest)) = data.split_first() else { return properties };
    data = rest;

    for _ in 0..count {
        let Some((&index, rest)) = data.split_first() else { break };
        data = rest;
        let Some(property_def) = entity.properties.get(usize::from(index)) else { break };
        let Ok(value) = Value::read(&mut data, &property_def.ty) else { break };
        properties.push((property_def.name.to_string(), value));
    }

    properties

}

/// How much the NRL type ids of a replay's components exceed ours, for a replay recorded
/// on other scripts, see [`ScriptDispatch::set_nrl_id_offset`]: the smallest one, within
/// [`NRL_ID_OFFSET_RANGE`], at which every component it creates fits one of ours, a
/// child for each of its properties and client methods and a trailing one, for a
/// dispatch of no offset yet.
fn nrl_id_offset(replay: &Replay, dispatch: &ScriptDispatch) -> ProgramResult<i32> {

    let mut components = Vec::new();
    for packet in replay.packets() {
        let packet = packet.map_err(|e| format!("Failed to read the replay's packets: {e}"))?;
        let Ok(ReplayRecord::NrlCreate(stream)) = packet.record() else { continue };
        for message in stream.messages {
            let nodes = match message.body {
                NrlBody::CreateNode { node, .. } => vec![node],
                NrlBody::CreateChildren { nodes, .. } => nodes.into_iter().map(|(_, node)| node).collect(),
                _ => Vec::new(),
            };
            components.extend(nodes.into_iter().filter_map(|node| match node {
                NrlNode::DynComponent { component_type_id, children, .. } =>
                    Some((i32::from(component_type_id), children.ids.len())),
                _ => None,
            }));
        }
    }

    (0..=NRL_ID_OFFSET_RANGE)
        .flat_map(|offset| [offset, -offset])
        .find(|offset| components.iter().all(|&(nrl_id, children)| {
            u16::try_from(nrl_id - offset).ok()
                .and_then(|nrl_id| dispatch.component_from_nrl_id(nrl_id))
                .is_some_and(|(_, component)| component.properties.len() + component.client_methods.len() + 1 == children)
        }))
        .ok_or_else(|| format!("Failed to match the replay's NRL components with the game's scripts"))

}

/// A compact descriptor as the drives write it: its bytes in decimal, comma-separated.
fn descr_bytes(descr: &[u8]) -> String {
    descr.iter().map(u8::to_string).collect::<Vec<_>>().join(",")
}

impl ReplayedVehicle {

    /// One of its properties set at replay time `time`: those a drive needs are kept.
    fn set(&mut self, name: &str, value: &Value, time: f64) {
        match (name, value) {
            ("publicInfo", Value::Dict(public_info)) => {
                if let Some(Value::String(StringValue::String(name))) = public_info.get("name") {
                    self.name = name.clone();
                }
                match public_info.get("compDescr") {
                    Some(Value::String(StringValue::String(descr))) => self.descr = descr.as_bytes().to_vec(),
                    Some(Value::String(StringValue::Raw(descr))) => self.descr = descr.clone(),
                    _ => {}
                }
            }
            ("engineMode", Value::Seq(mode)) => {
                let Some(flags) = mode.get(1).and_then(Value::as_i64) else { return };
                let flags = flags as u8;
                if self.controls.last().is_none_or(|&(_, last)| last != flags) {
                    self.controls.push((time, flags));
                }
            }
            ("siegeState", Value::UInt8(state)) => {
                let siege = match *state {
                    SIEGE_DISABLED => false,
                    SIEGE_ENABLED => true,
                    _ => return,
                };
                if self.siege.last().is_none_or(|&(_, last)| last != siege) {
                    self.siege.push((time, siege));
                }
            }
            _ => {}
        }
    }

    /// Its liquid fuel boosters' `RechargeableNitroStateStatus` set at replay time
    /// `time`: their state is kept when it changed.
    fn set_nitro(&mut self, status: &Value, time: f64) {
        let Value::Dict(status) = status else { return };
        let Some(state) = status.get("status").and_then(Value::as_i64) else { return };
        let state = state as u8;
        if self.nitro.last().is_none_or(|&(_, last)| last != state) {
            self.nitro.push((time, state));
        }
    }

    /// Whether it came within [`OTHER_RANGE`] of this other vehicle, at the times they
    /// both had a position.
    fn comes_close(&self, other: &ReplayedVehicle) -> bool {
        self.positions.iter().any(|&(time, position, _)| {
            other.position_at(time).is_some_and(|other_position| position.distance(other_position) <= OTHER_RANGE)
        })
    }

    /// Its last position at or before replay time `time`, if it had one then.
    fn position_at(&self, time: f64) -> Option<Vec3> {
        let index = self.positions.partition_point(|&(at, _, _)| at <= time);
        index.checked_sub(1).map(|index| self.positions[index].1)
    }

}
