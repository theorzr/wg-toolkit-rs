//! Drawing a drive replayed through our physics on a web page, beside the real server's:
//! the drive is replayed in windows as the harness does, see
//! [`CapturedReplay::window`], and the page, [`PAGE`] with the replay's data in it,
//! shows in 3D both vehicles' boxes and wheels at a time picked on a timeline of how far
//! apart they are, with the static models and the terrain near them.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::fs;

use serde_json::{json, Value as JsonValue};
use glam::Vec3;

use wgtk::space::statics::{StaticBodyKind, StaticTriangle};
use wgtk::program::ProgramResult;
use wgtk::res::fs::ResFilesystem;

use crate::base::battle::physics::{
    CapturedDrive,
    CapturedReplay,
    Hull,
    HullForce,
    HullForceKind,
    MovementFlags,
    Rubble,
    GRAVITY,
    VEHICLE_CONTACT_NEAR,
};
use crate::res::item_def::MobilityDef;
use crate::DriveRenderArgs;

use super::harness::Errors;


/// The page, its data in place of [`PAGE_DATA`].
const PAGE: &str = include_str!("render.html");

/// What the replay's data replaces in [`PAGE`].
const PAGE_DATA: &str = "/*DATA*/null";

/// How far from the real vehicle's path the static models' faces are drawn, in metres
/// across and up or down. Our choice: what its hull may touch.
const STATICS_NEAR: Vec3 = Vec3::new(10.0, 5.0, 10.0);

/// How many of the real vehicle's positions the static models' faces and the terrain
/// near it are looked for around: one in this many. Our choice: about every 1 to 2 m at
/// speed.
const NEAR_EVERY: usize = 5;

/// How far from the real vehicle's path the terrain's heights are drawn, in metres
/// across. Our choice: under its wheels wherever its hull turns.
const TERRAIN_NEAR: f32 = 10.0;

/// How far apart the terrain's heights are drawn, in metres. Our choice: about its
/// cells', 1 m on most maps.
const TERRAIN_STEP: f32 = 1.0;

/// How many of the windows ending furthest from the real vehicle the page lists. Our
/// choice.
const WORST_COUNT: usize = 10;


/// Replays the drive the arguments give in windows, prints the errors at their ends as
/// the harness does, and writes its page.
pub fn run(args: DriveRenderArgs, game_dir: &Path) -> ProgramResult<()> {

    let res = ResFilesystem::new(game_dir.join("res"))
        .map_err(|e| format!("Failed to open resource filesystem: {e}"))?;
    let csv = fs::read_to_string(&args.drive)
        .map_err(|e| format!("Failed to read the drive: {e}"))?;
    let drive = CapturedDrive::parse(&csv)
        .map_err(|e| format!("Failed to read the drive: {e}"))?;
    let replay = CapturedReplay::new(&drive, &res)
        .map_err(|e| format!("Failed to load the drive's vehicle or map: {e}"))?;
    let name = args.drive.file_name().and_then(|name| name.to_str()).unwrap_or_default();

    // The windows, one after the other, what our hull broke kept from a window to the
    // next, as the harness replays them: ours from its start, the real vehicle's pose
    // there, to its end.
    let poses = &drive.poses;
    let mut windows = Vec::new();
    let mut errors = Errors::default();
    let mut rubble = Rubble::default();
    let mut start = 1;
    while start < poses.len() {

        let mut ours = vec![pose_json(poses[start].position, poses[start].direction)];
        let mut forces = vec![Vec::new()];
        let window = replay.window(
            start,
            args.window,
            drive.control_delay,
            true,
            &mut rubble,
            |world, me| {
                ours.push(hull_json(&world.vehicle(me).hull));
                forces.push(world.forces(me).flat_map(force_json).collect());
            },
        );
        let Some((end, vehicle)) = window else { break };

        // A window its vehicle collided with another in is drawn, but counts as the
        // harness counts it: not at all.
        let contact = drive.vehicle_contact_between(poses[start].t, poses[end].t);
        let distance = (vehicle.hull.position - poses[end].position).with_y(0.0).length();
        if !contact {
            errors.add(poses[start], poses[end], &vehicle.hull);
        }
        windows.push((start, distance, ours, forces));
        start = end;

    }

    print!("{}", errors.report(&format!("{name}: {} s windows", args.window)));
    print!("{}", errors.report_worst(WORST_COUNT));

    // The page's data: the real vehicle's poses, controls and siege mode, ours in each
    // window, the windows ending furthest away, when it collided with other vehicles,
    // the vehicle's boxes and wheels at rest, and the statics and the terrain near its
    // path.
    let mut worst = windows.iter()
        .map(|&(start, distance, _, _)| (start, distance))
        .collect::<Vec<_>>();
    worst.sort_by(|a, b| b.1.total_cmp(&a.1));
    worst.truncate(WORST_COUNT);

    let resting = Hull::new(Vec3::ZERO, Vec3::ZERO, replay.mobility_def.clone());
    let data = json!({
        "name": name,
        "vehicle": replay.vehicle_def.name,
        "window": args.window,
        "boxes": resting.boxes()
            .map(|(center, half, [front, rear])| json!([
                center.x,
                center.y,
                center.z,
                half.x,
                half.y,
                half.z,
                front,
                rear,
            ]))
            .collect::<Vec<_>>(),
        "wheels": resting_wheels_json(&replay.mobility_def),
        "siegeWheels": replay.siege_mobility_def.as_ref().map(resting_wheels_json),
        "flags": MovementFlags::all()
            .iter_names()
            .map(|(name, flag)| json!([name, flag.bits()]))
            .collect::<Vec<_>>(),
        "real": poses.iter()
            .map(|pose| {
                let mut values = vec![round(pose.t as f32, 3)];
                values.extend(pose_json(pose.position, pose.direction));
                values.push(drive.controls_at(pose.t, drive.control_delay).bits().into());
                values.push(u8::from(drive.sieged_at(pose.t)).into());
                values
            })
            .collect::<Vec<_>>(),
        "windows": windows.iter()
            .map(|(start, _, ours, forces)| json!([start, ours, forces]))
            .collect::<Vec<_>>(),
        "forceKinds": HullForceKind::ALL
            .iter()
            .map(|kind| format!("{kind:?}"))
            .collect::<Vec<_>>(),
        "weight": round(replay.mobility_def.weight * GRAVITY / 1000.0, 1),
        "worst": worst.iter()
            .map(|&(start, distance)| json!([start, round(distance, 2)]))
            .collect::<Vec<_>>(),
        "vehicleContacts": drive.vehicle_contacts
            .iter()
            .map(|&t| round(t as f32, 3))
            .collect::<Vec<_>>(),
        "vehicleContactNear": VEHICLE_CONTACT_NEAR,
        "statics": statics_near(&replay),
        "terrain": terrain_near(&replay),
    });

    let page = PAGE.replace(PAGE_DATA, &data.to_string());
    let output = args.output.unwrap_or_else(|| args.drive.with_extension("html"));
    fs::write(&output, page)
        .map_err(|e| format!("Failed to write the page: {e}"))?;
    println!("Wrote the page to: {}", output.display());
    Ok(())

}

/// A hull's pose and wheels as the page takes them: its pose, see [`pose_json`], then
/// each wheel's middle in its own frame and its radius, see [`Hull::each_wheel`].
fn hull_json(hull: &Hull) -> Vec<JsonValue> {
    let mut values = pose_json(hull.position, hull.direction());
    hull.each_wheel(|center, radius| values.extend(wheel_json(center, radius)));
    values
}

/// A force on our hull as the page takes it: its kind's index in
/// [`HullForceKind::ALL`], where it pushes, then how hard and which way, in kN, rounded.
fn force_json(force: HullForce) -> [JsonValue; 7] {
    let kilo = force.force / 1000.0;
    [
        JsonValue::from(force.kind as u8),
        round(force.point.x, 2),
        round(force.point.y, 2),
        round(force.point.z, 2),
        round(kilo.x, 1),
        round(kilo.y, 1),
        round(kilo.z, 1),
    ]
}

/// A pose as the page takes it: its position, then its roll, pitch and yaw in degrees,
/// rounded.
fn pose_json(position: Vec3, direction: Vec3) -> Vec<JsonValue> {
    vec![
        round(position.x, 3),
        round(position.y, 3),
        round(position.z, 3),
        round(direction.x.to_degrees(), 2),
        round(direction.y.to_degrees(), 2),
        round(direction.z.to_degrees(), 2),
    ]
}

/// The wheels of a hull moving as `mobility_def` says, hanging at rest, as the page
/// takes them, see [`wheel_json`].
fn resting_wheels_json(mobility_def: &MobilityDef) -> Vec<JsonValue> {
    let mut values = Vec::new();
    Hull::new(Vec3::ZERO, Vec3::ZERO, mobility_def.clone())
        .each_wheel(|center, radius| values.extend(wheel_json(center, radius)));
    values
}

/// A wheel as the page takes it: its middle in its hull's frame, then its radius,
/// rounded.
fn wheel_json(center: Vec3, radius: f32) -> [JsonValue; 4] {
    [
        round(center.x, 3),
        round(center.y, 3),
        round(center.z, 3),
        round(radius, 3),
    ]
}

/// A number rounded to this many decimals, for the page.
fn round(value: f32, decimals: i32) -> JsonValue {
    let scale = 10f64.powi(decimals);
    ((f64::from(value) * scale).round() / scale).into()
}

/// The faces of the static models near the real vehicle's path that stop it or carry
/// it, see [`STATICS_NEAR`], as the page takes them: their kind's index, then their
/// corners, rounded.
fn statics_near(replay: &CapturedReplay) -> Vec<JsonValue> {

    let kinds = [
        StaticBodyKind::Solid,
        StaticBodyKind::Ramp,
        StaticBodyKind::Destructible,
    ];

    let statics = &replay.space.statics;
    let mut seen = HashSet::<*const StaticTriangle>::new();
    let mut faces = Vec::new();
    for pose in replay.drive.poses.iter().step_by(NEAR_EVERY) {
        for kind in kinds {
            let near = statics.triangles_in(kind, pose.position - STATICS_NEAR, pose.position + STATICS_NEAR);
            for triangle in near {
                if seen.insert(triangle) {
                    let mut values = vec![JsonValue::from(kind as u8)];
                    for vertex in triangle.vertices {
                        values.push(round(vertex.x, 2));
                        values.push(round(vertex.y, 2));
                        values.push(round(vertex.z, 2));
                    }
                    faces.push(JsonValue::Array(values));
                }
            }
        }
    }

    faces

}

/// The terrain's heights near the real vehicle's path, see [`TERRAIN_NEAR`], every
/// [`TERRAIN_STEP`], as the page takes them: the step's size, then each height's place
/// on the grid, along x and z, then the height, rounded.
fn terrain_near(replay: &CapturedReplay) -> JsonValue {

    let terrain = &replay.space.terrain;
    let reach = (TERRAIN_NEAR / TERRAIN_STEP).ceil() as i32;
    let mut heights = HashMap::<(i32, i32), f32>::new();
    for pose in replay.drive.poses.iter().step_by(NEAR_EVERY) {
        let x = (pose.position.x / TERRAIN_STEP).round() as i32;
        let z = (pose.position.z / TERRAIN_STEP).round() as i32;
        for cell_x in x - reach..=x + reach {
            for cell_z in z - reach..=z + reach {
                if heights.contains_key(&(cell_x, cell_z)) {
                    continue;
                }
                let height = terrain.height_at(cell_x as f32 * TERRAIN_STEP, cell_z as f32 * TERRAIN_STEP);
                if let Some(height) = height {
                    heights.insert((cell_x, cell_z), height);
                }
            }
        }
    }

    let mut values = Vec::with_capacity(heights.len() * 3);
    for ((x, z), height) in heights {
        values.push(JsonValue::from(x));
        values.push(JsonValue::from(z));
        values.push(round(height, 2));
    }
    json!([TERRAIN_STEP, values])

}
