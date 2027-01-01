//! Who drives a vehicle of a battle, see [`Driver`], and what a client driving one is shown of it alone, see
//! [`ClientDriver`].

use tracing::{debug, info};
use glam::Vec3;

use wgtk::app::entity::EntityRef;
use wgtk::app::base::Ctx;

use super::own_vehicle::{GunMarker, GunMarkerComponent, OwnVehicle};
use super::physics::{self, GunAim};
use super::vehicle::Vehicle;
use super::avatar::Avatar;
use super::bot::Bot;
use super::Battle;


/// How long after the enemies start spotting a vehicle its commander's sixth sense
/// lights, in seconds: `commander_sixthSense`'s `delay` in `tankmen/tankmen.xml`, a skill
/// every commander has.
const SIXTH_SENSE_DELAY: f64 = 3.0;
/// `DIRECT_DETECTION_TYPE.RAYTRACE`: spotted in sight, which the sixth sense lights for.
const DETECTION_RAYTRACE: i16 = 0;

/// Who drives a vehicle: its controls and its aim.
#[derive(Debug)]
pub enum Driver {
    /// A client of the battle, through its avatar's and the vehicle's cell methods.
    Client(ClientDriver),
    /// The server, see [`Bot`].
    Bot(Bot),
    /// Nobody: the client driving it left the battle, and it stands where it stopped.
    Nobody,
}

/// The client driving a vehicle, and what only it knows of it, once it has it, see
/// [`Vehicle::client_entered`].
#[derive(Debug)]
pub struct ClientDriver {
    /// Its avatar, which the vehicle belongs to.
    avatar: EntityRef<Avatar>,
    /// Whether the vehicle was within an enemy infrared scanner's sector as its client
    /// was last told.
    pub scanned: bool,
    /// The avatar's `ownVehicleGear` last sent, sent again only once it changes.
    engine_gear: Option<u8>,
    /// The avatar's `ownVehicleHullAimingPitchPacked` last sent, its hull's tilt, sent
    /// again only once it changes.
    hull_tilt: Option<u16>,
    /// Since when, in game time, the enemies spot the vehicle, while they do, and whether
    /// its sixth sense lit since, see [`ClientDriver::update_sixth_sense`].
    observed: Option<(f64, bool)>,
}

impl ClientDriver {

    /// The client of this avatar, told nothing yet.
    pub fn new(avatar: EntityRef<Avatar>) -> Self {
        Self {
            avatar,
            scanned: false,
            engine_gear: None,
            hull_tilt: None,
            observed: None,
        }
    }

    /// The avatar of its client.
    pub fn avatar(&self) -> EntityRef<Avatar> {
        self.avatar
    }

    /// Give its client what only it knows of its vehicle, `driven` in the world: its
    /// server reticle, its gun's marker from its `aim`, its avatar where it is, once in the
    /// space, what it aims from, which must turn with the hull, and the engine's RPM, then its
    /// gear when it shifts, and its hull's tilt when it changes.
    pub fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, driven: &physics::Vehicle, aim: GunAim) {

        let avatar = self.avatar;
        if ctx.is_component_shown::<GunMarkerComponent>(vehicle) {
            ctx.set(vehicle, GunMarkerComponent::GUN_MARKER, Some(GunMarker {
                gunPosition: aim.position,
                shotVector: aim.velocity,
                dispersion: aim.dispersion.angle,
            }));
        }
        // Every tick, to compare with what the client simulates.
        debug!(%avatar, "Stepped the vehicle: at {:?}, direction {:?}, speed {:.2}, turret {:.4} {:.4}",
            driven.hull.position, driven.hull.direction(), driven.hull.speed, driven.turret.yaw, driven.turret.pitch);
        if ctx.position(avatar).is_some() {
            ctx.set_position(avatar, driven.hull.position, Vec3::ZERO);
        }
        ctx.set(avatar, Avatar::OWN_VEHICLE_AUX_PHYSICS_DATA, driven.hull.aux_physics_data());
        let (gear, _) = driven.hull.engine();
        if self.engine_gear != Some(gear) {
            self.engine_gear = Some(gear);
            ctx.set(avatar, Avatar::OWN_VEHICLE_GEAR, gear);
        }
        let tilt = driven.hull.hull_aiming_pitch();
        if self.hull_tilt != Some(tilt) {
            self.hull_tilt = Some(tilt);
            ctx.set(avatar, Avatar::OWN_VEHICLE_HULL_AIMING_PITCH_PACKED, tilt);
        }
    }

    /// Its commander's sixth sense, the enemies spotting its vehicle or not at game time
    /// `now`: it lights [`SIXTH_SENSE_DELAY`] after they start, once until they lose it,
    /// as `onObservedByEnemy` shows it, the client keeping its lamp on for a while.
    pub fn update_sixth_sense(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, observed: bool, now: f64) {

        if !observed {
            self.observed = None;
            return;
        }

        let (since, lit) = self.observed.get_or_insert((now, false));
        if *lit || now - *since < SIXTH_SENSE_DELAY {
            return;
        }
        *lit = true;

        if !ctx.is_component_shown::<OwnVehicle>(vehicle) {
            return;
        }
        info!(avatar = %self.avatar, "Lit the sixth sense");
        ctx.call(vehicle, OwnVehicle::ON_OBSERVED_BY_ENEMY, (DETECTION_RAYTRACE,));

    }

}
