//! Drives captured from the real server, see [`CapturedDrive`], and our hull replaying
//! them, see [`CapturedReplay`]: in windows, each starting from the real vehicle's state
//! and driven by its controls. The drive harness, `wot tool drive harness`, tells how
//! far the windows end from the real vehicle, `wot tool drive render` draws them.
//!
//! A drive is extracted from a capture's trace by `wot tool replay`, whose trace gives
//! each record's capture time, or from a battle replay by `wot tool drive extract`. Its
//! lines are its capture time in seconds, then either `flags,<vehicle_moveWith flags>`
//! the client sent, `pos,x,y,z,roll,pitch,yaw` the server gave the vehicle,
//! `siege,<0|1>` as the server switched its siege mode off or on, in which it moves as
//! its siege mode's definition says, or `nitro,<state>` as its liquid fuel boosters'
//! `RECHARGEABLE_NITRO_STATE` changed, which move it and push it as its definition says
//! while they burn, from as long after as its controls, see
//! [`CapturedDrive::mobility_at`], or `vehicle_contact` as the server told its client
//! it collided with another vehicle, which a drive without that vehicle's track can't
//! replay: the harness leaves the windows it touches out. Its header, lines starting
//! with `#`, gives:
//! - `# descr,<bytes>`: the vehicle's compact descriptor;
//! - `# space,<name>`: the map it drove on, whose grounds the hull is given, firm
//!   without;
//! - `# setup,<equipment kg>,<driver>,<medium ground>,<forward m/s>,<backward m/s>,<engine
//!   power>,<rotation>`: how the vehicle was set up, see [`CapturedSetup`], stock
//!   without;
//! - `# controls,engine_mode`: its flags are the vehicle's `engineMode` the server gave,
//!   from a battle replay, see [`ENGINE_MODE_DELAY`], instead of those its client sent;
//! - `# other,<vehicle>,<bytes>`: another vehicle near it, by its entity id, and its
//!   compact descriptor, whose positions are `other,<vehicle>,x,y,z,yaw` lines: the hull
//!   collides with it where the real server had it, see [`CapturedOther`].
//!
//! Other header lines are for the drive harness.

use std::sync::Arc;
use std::io;

use glam::{Quat, Vec2, Vec3};

use wgtk::res::fs::ResFilesystem;
use wgtk::space::Space;

use crate::game::item_def::{self, AimingDef, MobilityDef, RechargeableNitroDef, VehicleDef};
use crate::game::arena_def::{self, ArenaGameplay};
use crate::game::item_descr::VehicleDescr;

use crate::base::TICK;

use super::{rotation_of, wrap_angle, HullThrust, MovementFlags, Rubble, Vehicle, VehicleId, World};


/// How long after the client sends its controls the server's positions follow them, in
/// seconds, from the position a tick starts from: negative, a tick already moves as the
/// controls sent up to this long after its first position say. The capture has both as
/// the client got and sent them, so a tick's position reaches it a round trip after
/// controls the server moved it by. Fitted: the delay the drive harness's sweep finds
/// best on every drive, −0.06 s; at +0.05 s, the turns started and stopped a tick late,
/// and the median errors over 1 s were half as large again.
pub const CONTROL_DELAY: f64 = -0.06;

/// How long after the server gives a vehicle's `engineMode` its positions follow its
/// flags, as [`CONTROL_DELAY`] is for the flags its client sent: the flags show in the
/// tick the server starts driving by them, so its first position already moves by them.
/// Fitted: on the EBR 105 drive a replay and a capture both have, the delays from −0.15
/// to −0.1 s did best, and the replay's flags came 0.07 to 0.22 s after the capture's
/// (median 0.14 s).
pub const ENGINE_MODE_DELAY: f64 = -0.15;

/// The `RECHARGEABLE_NITRO_STATE`s of liquid fuel boosters burning: `ACTIVE`, then
/// `DEPLETING` under their threshold.
const NITRO_BURNING: [u8; 2] = [4, 8];

/// The weight of another vehicle of a drive, far over any vehicle's, see
/// [`CapturedOther`].
const OTHER_WEIGHT: f32 = 1e9;

/// How long after its last position another vehicle of a drive is still there, in
/// seconds: past it, it left the area the server tells the client about.
const OTHER_TIMEOUT: f64 = 0.5;

/// How long before and after a vehicle contact of a drive a span counts as touched by
/// it, see [`CapturedDrive::vehicle_contact_between`], in seconds. Our choice: the
/// server tells of a contact every tick its vehicles touch, a tick or two late.
pub const VEHICLE_CONTACT_NEAR: f64 = 0.3;


/// A drive, see the module's documentation.
#[derive(Debug)]
pub struct CapturedDrive {
    /// Its vehicle's compact descriptor.
    pub descr: Vec<u8>,
    /// The map it drove on, if not a flat ground.
    pub space: Option<String>,
    /// How its vehicle was set up.
    pub setup: CapturedSetup,
    /// The controls its vehicle was driven by, and when they were sent.
    pub controls: Vec<(f64, MovementFlags)>,
    /// The positions the server gave its vehicle.
    pub poses: Vec<CapturedPose>,
    /// The other vehicles near it.
    pub others: Vec<CapturedOtherTrack>,
    /// When the server switched its siege mode on or off.
    pub siege: Vec<(f64, bool)>,
    /// When its liquid fuel boosters started or stopped burning, as the server gave
    /// their state.
    pub nitro: Vec<(f64, bool)>,
    /// When the server told its client it collided with another vehicle.
    pub vehicle_contacts: Vec<f64>,
    /// How long after its controls its positions follow them, in seconds: [`CONTROL_DELAY`]
    /// for the flags its client sent, [`ENGINE_MODE_DELAY`] for its `engineMode`'s.
    pub control_delay: f64,
}

impl CapturedDrive {

    /// The drive written in a drive file's text, see the module's documentation.
    pub fn parse(csv: &str) -> io::Result<Self> {

        let mut drive = Self {
            descr: Vec::new(),
            space: None,
            setup: CapturedSetup::STOCK,
            controls: Vec::new(),
            poses: Vec::new(),
            others: Vec::new(),
            siege: Vec::new(),
            nitro: Vec::new(),
            vehicle_contacts: Vec::new(),
            control_delay: CONTROL_DELAY,
        };

        for (number, line) in csv.lines().enumerate() {

            // The header, about the whole drive.
            if let Some(descr) = line.strip_prefix("# descr,") {
                drive.descr = parse_bytes(descr).ok_or_else(|| bad_line(number, line))?;
            } else if let Some(space) = line.strip_prefix("# space,") {
                drive.space = Some(space.to_string());
            } else if let Some(setup) = line.strip_prefix("# setup,") {
                drive.setup = CapturedSetup::parse(setup).ok_or_else(|| bad_line(number, line))?;
            } else if line == "# controls,engine_mode" {
                drive.control_delay = ENGINE_MODE_DELAY;
            } else if let Some(other) = line.strip_prefix("# other,") {
                let track = CapturedOtherTrack::parse(other).ok_or_else(|| bad_line(number, line))?;
                drive.others.push(track);
            } else if !line.starts_with('#') {
                drive.parse_record(line).ok_or_else(|| bad_line(number, line))?;
            }

        }

        if drive.poses.len() < 2 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a drive of fewer than 2 positions"));
        }
        Ok(drive)

    }

    /// Adds the record of one of its lines out of its header: what happened when, if
    /// it reads as one.
    fn parse_record(&mut self, line: &str) -> Option<()> {

        let fields = line.split(',').collect::<Vec<_>>();
        let t = fields.first()?.parse().ok()?;

        match *fields.get(1)? {
            "flags" => {
                let flags = MovementFlags::from_bits_retain(fields.get(2)?.parse().ok()?);
                self.controls.push((t, flags));
            }
            "siege" => self.siege.push((t, *fields.get(2)? == "1")),
            "vehicle_contact" => self.vehicle_contacts.push(t),
            "nitro" => {
                // Only when they start or stop burning.
                let burning = NITRO_BURNING.contains(&fields.get(2)?.parse().ok()?);
                if self.nitro.last().is_none_or(|&(_, last)| last != burning) {
                    self.nitro.push((t, burning));
                }
            }
            "pos" => {
                let values = parse_floats(fields.get(2..8)?)?;
                self.poses.push(CapturedPose {
                    t,
                    position: Vec3::from_slice(&values[0..3]),
                    direction: Vec3::from_slice(&values[3..6]),
                });
            }
            "other" => {
                let id = fields.get(2)?.parse::<u32>().ok()?;
                let values = parse_floats(fields.get(3..7)?)?;
                let track = self.others.iter_mut().find(|track| track.id == id)?;
                track.poses.push(CapturedPose {
                    t,
                    position: Vec3::from_slice(&values[0..3]),
                    direction: Vec3::new(0.0, 0.0, values[3]),
                });
            }
            _ => return None,
        }

        Some(())

    }

    /// The controls its vehicle is driven by at `t`, from `delay` after they were given.
    pub fn controls_at(&self, t: f64, delay: f64) -> MovementFlags {
        self.controls.iter()
            .rev()
            .find(|&&(at, _)| at + delay <= t)
            .map_or(MovementFlags::empty(), |&(_, flags)| flags)
    }

    /// Whether its vehicle collided with another vehicle from `from` to `to`, give or
    /// take [`VEHICLE_CONTACT_NEAR`], as the server told its client.
    pub fn vehicle_contact_between(&self, from: f64, to: f64) -> bool {
        self.vehicle_contacts.iter()
            .any(|&t| t >= from - VEHICLE_CONTACT_NEAR && t <= to + VEHICLE_CONTACT_NEAR)
    }

    /// Whether its vehicle is in its siege mode at `t`, as the server said.
    pub fn sieged_at(&self, t: f64) -> bool {
        self.siege.iter()
            .rev()
            .find(|&&(at, _)| at <= t)
            .is_some_and(|&(_, on)| on)
    }

    /// How its vehicle moves at `t`: as `siege_mobility_def` says in its siege mode,
    /// else as `mobility_def` does, boosted as `nitro_def` has it while its liquid fuel
    /// boosters burn, from `delay` after the server said so, as its controls.
    pub fn mobility_at(
        &self,
        t: f64,
        mobility_def: &MobilityDef,
        siege_mobility_def: Option<&MobilityDef>,
        nitro_def: Option<&RechargeableNitroDef>,
        delay: f64,
    ) -> MobilityDef {

        let sieged = self.sieged_at(t);
        let mobility_def = siege_mobility_def.filter(|_| sieged).unwrap_or(mobility_def);

        match nitro_def.filter(|_| self.nitro_lit_at(t - delay).is_some()) {
            Some(nitro_def) => nitro_def.boost_def.boosted(mobility_def),
            None => mobility_def.clone(),
        }

    }

    /// When its liquid fuel boosters burning at `t` lit, if they burn then.
    pub fn nitro_lit_at(&self, t: f64) -> Option<f64> {
        let index = self.nitro.partition_point(|&(at, _)| at <= t);
        let (lit, burning) = *self.nitro.get(index.checked_sub(1)?)?;
        burning.then_some(lit)
    }

    /// How its liquid fuel boosters push its vehicle at `t`, as `nitro_def` says, if
    /// they do: for their push's duration from as they light, from `delay` after the
    /// server said so, as its controls.
    pub fn thrust_at(
        &self,
        t: f64,
        nitro_def: Option<&RechargeableNitroDef>,
        delay: f64,
    ) -> Option<HullThrust> {
        let nitro_def = nitro_def?;
        let lit = self.nitro_lit_at(t - delay)?;
        let pushing = t - delay < lit + f64::from(nitro_def.push_def.duration);
        pushing.then(|| HullThrust {
            force: Vec3::Z * nitro_def.push_def.force,
            point: nitro_def.push_def.point,
        })
    }

}

/// The error of a drive's line that doesn't read, of this index from 0.
fn bad_line(number: usize, line: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("bad drive line {}: {line}", number + 1))
}

/// The numbers among comma-separated values, if they all are.
fn parse_floats<S: AsRef<str>>(values: &[S]) -> Option<Vec<f32>> {
    values.iter()
        .map(|value| value.as_ref().parse::<f32>().ok())
        .collect()
}

/// The bytes among comma-separated values, if they all are.
fn parse_bytes(values: &str) -> Option<Vec<u8>> {
    values.split(',')
        .map(|byte| byte.parse().ok())
        .collect()
}

/// How a drive's vehicle was set up, apart from a stock one, from what the capture's
/// `setups` and `crewCompactDescrs` hold: the hull is given the same, to compare alike.
#[derive(Debug, Clone, Copy)]
pub struct CapturedSetup {
    /// The weight of its equipment, in kg, from `optional_devices.xml`.
    pub equipment_weight: f32,
    /// The factor its driver's skill divides every terrain resistance by, so multiplies
    /// its turning speed by, `0.57 + 0.43 · efficiency` in `VehicleDescrCrew.py`.
    pub driver: f32,
    /// What off-road driving divides medium ground's friction by, its
    /// `mediumGroundFactor` in `tankmen.xml`.
    pub medium_ground: f32,
    /// The top speed forward its equipment and its driver's `driver_motorExpert` add, in
    /// m/s: the equipment's `forwardMaxSpeedKMHTerm`.
    pub forward_speed: f32,
    /// The top speed backward they add, in m/s: the equipment's `backwardMaxSpeedKMHTerm`.
    pub backward_speed: f32,
    /// The factor its equipment multiplies its engine's power by, its `enginePowerFactor`.
    pub engine_power: f32,
    /// The factor its equipment multiplies its turning speed by, its
    /// `trackRotateSpeedFactor`.
    pub rotation: f32,
}

impl CapturedSetup {

    /// No equipment, field modifications or perks, and a crew whose skills don't change
    /// its mobility.
    pub const STOCK: Self = Self {
        equipment_weight: 0.0,
        driver: 1.0,
        medium_ground: 1.0,
        forward_speed: 0.0,
        backward_speed: 0.0,
        engine_power: 1.0,
        rotation: 1.0,
    };

    /// The setup a drive's `# setup,` header line gives, after its prefix, if it reads.
    fn parse(values: &str) -> Option<Self> {

        let values = parse_floats(&values.split(',').collect::<Vec<_>>())?;
        let [
            equipment_weight,
            driver,
            medium_ground,
            forward_speed,
            backward_speed,
            engine_power,
            rotation,
        ] = values[..] else {
            return None;
        };

        Some(Self {
            equipment_weight,
            driver,
            medium_ground,
            forward_speed,
            backward_speed,
            engine_power,
            rotation,
        })

    }

    /// A stock vehicle's mobility, set up as the drive's was.
    pub fn apply(&self, mobility_def: MobilityDef) -> MobilityDef {

        // The driver divides every resistance, and the weight slows the turn.
        let weight = mobility_def.weight + self.equipment_weight;
        let rotation_factor = self.rotation * self.driver * mobility_def.weight / weight;
        let rotation_speed = mobility_def.rotation_speed.map(|speed| speed * rotation_factor);
        let [firm_rotation, medium_rotation, soft_rotation] = rotation_speed;
        let [firm_friction, medium_friction, soft_friction] = mobility_def.rolling_friction;

        MobilityDef {
            speed_forward: mobility_def.speed_forward + self.forward_speed,
            speed_backward: mobility_def.speed_backward + self.backward_speed,
            rotation_speed: [
                firm_rotation,
                medium_rotation * self.medium_ground,
                soft_rotation,
            ],
            engine_power: mobility_def.engine_power * self.engine_power,
            weight,
            rolling_friction: [
                firm_friction / self.driver,
                medium_friction / (self.driver * self.medium_ground),
                soft_friction / self.driver,
            ],
            ..mobility_def
        }

    }

}

/// A position the server gave a vehicle.
#[derive(Debug, Clone, Copy)]
pub struct CapturedPose {
    /// When it reached the capture, in seconds.
    pub t: f64,
    /// Where the vehicle was.
    pub position: Vec3,
    /// Its roll, pitch and yaw, in radians.
    pub direction: Vec3,
}

impl CapturedPose {

    /// The vehicle as it was at this pose, moving as `mobility_def` says and aiming as
    /// `aiming_def` does, moving, turning, rolling and pitching as it did since the pose
    /// `before`, a tick earlier: the server gives one each tick, which reach the capture
    /// irregularly, bunched up after a stall. Counted on the drives' 100 ms clock, their
    /// gaps are one tick but for as many of 0 as of 2.
    pub fn vehicle(&self, before: &CapturedPose, mobility_def: MobilityDef, aiming_def: AimingDef) -> Vehicle {

        let mut vehicle = Vehicle::new(self.position, self.direction, mobility_def, aiming_def);
        let hull = &mut vehicle.hull;
        let dt = TICK.as_secs_f32();

        // Its velocity is its last tick's chord's, turned as it turned over half of it:
        // the chord lags its heading so, which would make it slide.
        let heading = Vec3::new(self.direction.z.sin(), 0.0, self.direction.z.cos());
        let right = Vec3::new(self.direction.z.cos(), 0.0, -self.direction.z.sin());
        hull.yaw_rate = wrap_angle(self.direction.z - before.direction.z) / dt;
        let chord = (self.position - before.position) / dt;
        let velocity = Quat::from_rotation_y(hull.yaw_rate * dt / 2.0) * chord;
        hull.speed = velocity.dot(heading);
        hull.slide = velocity.dot(right);
        hull.linear_velocity = velocity;
        hull.match_tracks();

        // It rolls and pitches as it did over its last tick: without, a hull starting as
        // it rears up onto a rise comes up late, and its belly meets it.
        let turned = rotation_of(self.direction) * rotation_of(before.direction).inverse();
        hull.angular_velocity = turned.to_scaled_axis() / dt;

        vehicle

    }

}

/// Another vehicle of a drive: its descriptor and its positions.
#[derive(Debug)]
pub struct CapturedOtherTrack {
    /// Its entity id, which its positions' lines name it by.
    pub id: u32,
    /// Its compact descriptor.
    pub descr: Vec<u8>,
    /// The positions the server gave it, their roll and pitch left level.
    pub poses: Vec<CapturedPose>,
}

impl CapturedOtherTrack {

    /// The other vehicle a drive's `# other,` header line gives, after its prefix, its
    /// positions to come, if it reads.
    fn parse(values: &str) -> Option<Self> {
        let (id, descr) = values.split_once(',')?;
        Some(Self {
            id: id.parse().ok()?,
            descr: parse_bytes(descr)?,
            poses: Vec::new(),
        })
    }

}

/// Another vehicle the hull collides with where the real server had it, as heavy as
/// [`OTHER_WEIGHT`]: its track already holds how the real hull pushed it, so the hull
/// gets all of the push, and its speed into it.
pub struct CapturedOther<'a> {
    /// How it moves, as heavy as [`OTHER_WEIGHT`].
    mobility_def: MobilityDef,
    /// How its gun aims.
    aiming_def: AimingDef,
    /// The positions the server gave it.
    poses: &'a [CapturedPose],
}

impl<'a> CapturedOther<'a> {

    /// The vehicle of this track, its definition from the game's files.
    pub fn new(track: &'a CapturedOtherTrack, res: &ResFilesystem) -> io::Result<Self> {

        let def = load_vehicle_def(res, &track.descr)?;

        Ok(Self {
            mobility_def: MobilityDef {
                weight: OTHER_WEIGHT,
                ..def.mobility_def
            },
            aiming_def: def.aiming_def,
            poses: &track.poses,
        })

    }

    /// The vehicle as it was at `t`, moving as it went then, if it was known.
    pub fn at(&self, t: f64) -> Option<Vehicle> {

        let index = self.poses.partition_point(|pose| pose.t <= t);
        let before = *self.poses.get(index.checked_sub(2)?)?;
        let at = self.poses[index - 1];
        if t - at.t > OTHER_TIMEOUT {
            return None;
        }

        // Its velocity over its last two positions, still if faster than it drives: it
        // jumped where the capture lost it.
        let velocity = (at.position - before.position).with_y(0.0) / (at.t - before.t).max(1e-3) as f32;
        let jumped = velocity.length() > 2.0 * self.mobility_def.speed_forward;
        let velocity = if jumped { Vec3::ZERO } else { velocity };
        let heading = Vec3::new(at.direction.z.sin(), 0.0, at.direction.z.cos());
        let right = Vec3::new(at.direction.z.cos(), 0.0, -at.direction.z.sin());

        let mut vehicle = Vehicle::new(
            at.position,
            at.direction,
            self.mobility_def.clone(),
            self.aiming_def.clone(),
        );
        vehicle.hull.speed = velocity.dot(heading);
        vehicle.hull.slide = velocity.dot(right);
        Some(vehicle)

    }

}

/// A drive our hull replays: its vehicle, set up as it was, on its map, among the other
/// vehicles near it.
pub struct CapturedReplay<'a> {
    /// The drive.
    pub drive: &'a CapturedDrive,
    /// Its vehicle's definition.
    pub vehicle_def: VehicleDef,
    /// How its vehicle moves out of its siege mode, set up as it was.
    pub mobility_def: MobilityDef,
    /// How its vehicle moves in its siege mode, if it has one, set up as it was.
    pub siege_mobility_def: Option<MobilityDef>,
    /// The other vehicles near it.
    pub others: Vec<CapturedOther<'a>>,
    /// The map it drove on, flat without.
    pub space: Arc<Space>,
    /// Its map's bounds, if it was on one.
    pub bounds: Option<(Vec2, Vec2)>,
}

impl<'a> CapturedReplay<'a> {

    /// The replay of this drive, its vehicle, its map and the other vehicles from the
    /// game's files.
    pub fn new(drive: &'a CapturedDrive, res: &ResFilesystem) -> io::Result<Self> {

        // Its vehicle, set up as it was.
        let vehicle_def = load_vehicle_def(res, &drive.descr)?;
        let mobility_def = drive.setup.apply(vehicle_def.mobility_def.clone());
        let siege_mobility_def = vehicle_def.siege_def
            .clone()
            .map(|siege_def| drive.setup.apply(siege_def.mobility_def));

        // The map it drove on, flat and boundless without, and the vehicles around it.
        let space = match &drive.space {
            Some(space) => Space::load(res, &format!("spaces/{space}"), ArenaGameplay::Ctf.name())?,
            None => Space::default(),
        };
        let bounds = match &drive.space {
            Some(space) => {
                let arena = item_def::read_xml(res, &format!("scripts/arena_defs/{space}.xml"))?;
                Some(arena_def::read_bounds(&arena, space)?)
            }
            None => None,
        };
        let others = drive.others.iter()
            .map(|track| CapturedOther::new(track, res))
            .collect::<io::Result<Vec<_>>>()?;

        Ok(Self {
            drive,
            vehicle_def,
            mobility_def,
            siege_mobility_def,
            others,
            space: Arc::new(space),
            bounds,
        })

    }

    /// Replays the window of the drive from its position of index `start`, from 1, until
    /// its first position `length` seconds later: our hull starting from the real
    /// vehicle's state there, see [`CapturedPose::vehicle`], driven as its controls say
    /// `delay` after they were sent, among the other vehicles where the real server had
    /// them if `with_others`, finding `rubble` as it was left and leaving it as it
    /// breaks it. Each tick, `ticked` is given the world as it ends it, and our vehicle's
    /// id in it, to see it and the forces on it, see [`World::forces`]. The index of
    /// the window's last position, and our vehicle there, unless the drive ends first.
    pub fn window(
        &self,
        start: usize,
        length: f64,
        delay: f64,
        with_others: bool,
        rubble: &mut Rubble,
        mut ticked: impl FnMut(&World, VehicleId),
    ) -> Option<(usize, Vehicle)> {

        let poses = &self.drive.poses;
        let others = if with_others { &self.others[..] } else { &[] };
        let before = poses[start - 1];
        let from = poses[start];
        let end = poses[start..].iter()
            .position(|pose| pose.t >= from.t + length)
            .map(|offset| start + offset)?;

        // The world: the vehicle as the real one was, the walls it broke so far, and the
        // other vehicles, added as they are there.
        let mut world = World::new(self.space.clone(), self.bounds);
        let mut vehicle = from.vehicle(&before, self.mobility_at(from.t, delay), self.vehicle_def.aiming_def.clone());
        vehicle.hull.flags = self.drive.controls_at(from.t, delay);
        let me = world.add(vehicle);
        std::mem::swap(world.rubble_mut(), rubble);
        let mut present = vec![None; others.len()];

        // Each tick of the window, driven as its controls say, among the others where
        // the real server had them.
        for pair in poses[start..=end].windows(2) {

            let t = pair[0].t;
            let hull = &mut world.vehicle_mut(me).hull;
            hull.flags = self.drive.controls_at(t, delay);
            hull.mobility_def = self.mobility_at(t, delay);
            hull.thrust = self.drive.thrust_at(t, self.vehicle_def.rechargeable_nitro_def.as_ref(), delay);

            for (other, id) in others.iter().zip(&mut present) {
                match (other.at(t), *id) {
                    (Some(vehicle), Some(known)) => *world.vehicle_mut(known) = vehicle,
                    (Some(vehicle), None) => *id = Some(world.add(vehicle)),
                    (None, Some(known)) => {
                        world.remove(known);
                        *id = None;
                    }
                    (None, None) => {}
                }
            }

            world.step(TICK.as_secs_f32());
            ticked(&world, me);

        }

        // The walls it broke kept.
        std::mem::swap(world.rubble_mut(), rubble);
        Some((end, world.remove(me)?))

    }

    /// How its vehicle moves at `t`, its controls applying `delay` after they were sent.
    pub fn mobility_at(&self, t: f64, delay: f64) -> MobilityDef {
        self.drive.mobility_at(
            t,
            &self.mobility_def,
            self.siege_mobility_def.as_ref(),
            self.vehicle_def.rechargeable_nitro_def.as_ref(),
            delay,
        )
    }

}

/// The definition of the vehicle of this compact descriptor, from the game's files.
fn load_vehicle_def(res: &ResFilesystem, descr: &[u8]) -> io::Result<VehicleDef> {
    let decoded = VehicleDescr::decode(descr)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("bad vehicle descriptor: {e:?}")))?;
    VehicleDef::load_by_id(res, decoded.nation, decoded.type_id)
}
