//! A player in a battle: its avatar, its vehicle, its own arena info, what it sees of the
//! others' vehicles, within its view area, and on its minimap beyond, what its auto-aim
//! is locked on, what it watches once its vehicle is destroyed, and whether it is done
//! loading.

use tracing::{info, warn};
use glam::{Vec2, Vec3};

use wgtk::app::entity::{EntityId, EntityRef};
use wgtk::app::base::{Ctx, EntityGuard};
use wgtk::app::db::AccountPermissions;

use crate::base::debug::DebugChannels;
use crate::base::account::Account;

use super::period::{winner_wire, ArenaPeriod};
use super::chat::DEBUG_PERMISSION;
use super::spotting::Spotting;
use super::vehicle::Vehicle;
use super::avatar::Avatar;
use super::physics::World;
use super::arena::Arena;
use super::Battle;


/// How far from its vehicle a client sees the others' vehicles, in metres on the ground
/// plane, its view area: `AOI.VEHICLE_CIRCULAR_AOI_RADIUS`, the draw range circle its
/// minimap shows. Beyond, its minimap shows them, see [`Participant::show_spotted_vehicles`].
const VIEW_AREA_RADIUS: f32 = 565.0;
/// How far from its vehicle a vehicle in its view area goes before it leaves it, in
/// metres on the ground plane: `AOI.VEHICLE_CIRCULAR_AOI_RADIUS_HYSTERESIS_MARGIN`.
const VIEW_AREA_LEAVE_RADIUS: f32 = 570.0;
/// How often a client's minimap is told where the vehicles beyond its view area are,
/// in seconds: `AOI.UPDATE_INTERVAL`.
const MINIMAP_INTERVAL: f64 = 1.0;


/// Why a client's auto-aim lost its target, numbered as `TARGET_LOST_FLAGS` in its `constants.pyc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoAimLostReason {
    /// It can't lock on that vehicle.
    Invalid = 1,
    /// Its target was destroyed by its own vehicle.
    KilledByMe = 2,
    /// Its target was destroyed by another.
    KilledByOthers = 4,
    /// Its target is no longer spotted.
    Unreachable = 8,
}

/// See the module's documentation.
#[derive(Debug)]
pub struct Participant {
    /// Its account, gone once its client is on its avatar.
    pub account: EntityRef<Account>,
    /// Its avatar, whose client the battle tells its period, its shots, and what it sees.
    pub avatar: EntityRef<Avatar>,
    /// Its vehicle, by its index among the battle's.
    pub vehicle_index: usize,
    /// Its own arena info, of the battle's vehicles.
    pub arena: EntityRef<Arena>,
    /// Whether it sees each of the battle's vehicles, by index, in its view area, see
    /// [`Self::show_spotted_vehicles`].
    shown: Vec<bool>,
    /// Whether its minimap shows each of the battle's vehicles, by index, beyond its
    /// view area, see [`Self::show_spotted_vehicles`].
    on_minimap: Vec<bool>,
    /// When its minimap is next told where the vehicles beyond its view area are, in
    /// game time.
    next_minimap_update: f64,
    /// The vehicle its auto-aim is locked on, by index, see [`Self::auto_aim`].
    locked_index: Option<usize>,
    /// What it watches once its vehicle is destroyed, see [`Self::watch_vehicle`]: a vehicle, an
    /// ally or its own wreck, by its index, its avatar riding and following it, or none,
    /// its free camera, its avatar where the camera moves it, see [`Self::move_free_camera`].
    watched_index: Option<usize>,
    /// Whether its client is there, in the battle's space: until then, it is told nothing.
    pub arrived: bool,
    /// Whether its client is done loading, ready for the countdown.
    pub ready: bool,
    /// Whether its client is gone, or never came, its place kept, see `Battle::avatar_lost`.
    pub absent: bool,
    /// Its player's permissions, which say the chat commands it may use.
    pub permissions: AccountPermissions,
    /// The channels of the debug drawing that its client is shown, which its `/debug` changes.
    pub debug_channels: DebugChannels,
}

impl Participant {

    /// The player of this account in a battle of `vehicle_count` vehicles, with its avatar and its
    /// vehicle, and its permissions, its client still to arrive. It is shown the channels `debug_draw` of the
    /// debug drawing if it may use `/debug`.
    pub fn new(
        account: EntityRef<Account>,
        avatar: EntityRef<Avatar>,
        vehicle_index: usize,
        arena: EntityRef<Arena>,
        vehicle_count: usize,
        permissions: AccountPermissions,
        debug_draw: DebugChannels,
    ) -> Self {

        let may_debug = permissions.allows(DEBUG_PERMISSION);

        Self {
            account,
            avatar,
            vehicle_index,
            arena,
            shown: vec![false; vehicle_count],
            on_minimap: vec![false; vehicle_count],
            next_minimap_update: 0.0,
            locked_index: None,
            watched_index: None,
            arrived: false,
            ready: false,
            absent: false,
            permissions,
            debug_channels: if may_debug { debug_draw } else { DebugChannels::default() },
        }

    }

    /// Its client is gone, or never came: it is absent, and one coming back is shown all anew.
    pub fn client_lost(&mut self) {
        self.shown.fill(false);
        self.next_minimap_update = 0.0;
        self.locked_index = None;
        self.watched_index = None;
        self.arrived = false;
        self.ready = false;
        self.absent = true;
    }

    /// Show it the battle's vehicles it knows of at game time `now`, or hide them: those
    /// its vehicle sees or is told of by radio, enemies or allies, see [`Spotting`], but once it is
    /// destroyed, all its allies and the enemies its team spots, and wrecks always, from when they are destroyed. It sees those within its view area,
    /// around its vehicle, or the one it watches, see [`Self::view_center`], and its
    /// minimap shows those alive beyond, where they are, every [`MINIMAP_INTERVAL`].
    /// Its own it always sees.
    pub fn show_spotted_vehicles(
        &mut self,
        ctx: &mut Ctx<Battle>,
        vehicles: &[EntityGuard<Vehicle>],
        world: &World,
        spotting: &Spotting,
        now: f64,
    ) {

        let team = vehicles[self.vehicle_index].team;
        let alive = vehicles[self.vehicle_index].alive();
        let view_center = self.view_center(ctx, vehicles, world);
        let updates_minimap = now >= self.next_minimap_update;
        if updates_minimap {
            self.next_minimap_update = now + MINIMAP_INTERVAL;
        }

        for (vehicle_index, vehicle) in vehicles.iter().enumerate() {

            if vehicle_index == self.vehicle_index {
                continue;
            }

            let position = world.vehicle(vehicle.physics_id).hull.position;
            let distance = Vec2::new(position.x - view_center.x, position.z - view_center.z).length();
            let view_radius = if self.shown[vehicle_index] { VIEW_AREA_LEAVE_RADIUS } else { VIEW_AREA_RADIUS };
            let known =
                if !vehicle.alive() {
                    true
                } else if vehicle.team == team {
                    !alive || spotting.knows_ally(self.vehicle_index, vehicle_index, now)
                } else if alive {
                    spotting.knows_enemy(self.vehicle_index, vehicle_index, now)
                } else {
                    spotting.is_spotted(vehicle_index, now)
                };

            let shown = known && distance <= view_radius;
            let on_minimap = known && !shown && vehicle.alive();

            if shown != self.shown[vehicle_index] {

                self.shown[vehicle_index] = shown;
                if shown {
                    ctx.show(self.avatar, vehicle.entity);
                } else {
                    ctx.hide(self.avatar, vehicle.entity);
                }

                info!(
                    avatar = %self.avatar,
                    entity_id = %vehicle.entity.entity_id(),
                    team = ?vehicle.team,
                    distance,
                    "{} a vehicle",
                    if shown { "Showed" } else { "Hid" },
                );

            }

            if on_minimap && updates_minimap {
                self.on_minimap[vehicle_index] = true;
                vehicle.show_on_minimap(ctx, self.arena, Some(position));
            } else if !on_minimap && self.on_minimap[vehicle_index] {
                self.on_minimap[vehicle_index] = false;
                vehicle.show_on_minimap(ctx, self.arena, None);
            }

        }

    }

    /// The centre of its view area, see [`Self::show_spotted_vehicles`]: its vehicle, alive, else the
    /// vehicle it watches, else its free camera, where its avatar is.
    fn view_center(&self, ctx: &Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>], world: &World) -> Vec3 {

        let centered_index = if vehicles[self.vehicle_index].alive() { Some(self.vehicle_index) } else { self.watched_index };
        match centered_index {
            Some(vehicle_index) => world.vehicle(vehicles[vehicle_index].physics_id).hull.position,
            None => ctx.position(self.avatar).map(|(position, _)| position).unwrap_or_default(),
        }

    }

    /// Whether its client sees the battle's `vehicle_index`th vehicle, in its view area, as last
    /// shown, see [`Self::show_spotted_vehicles`]: its own always.
    pub fn sees_vehicle(&self, vehicle_index: usize) -> bool {
        vehicle_index == self.vehicle_index || self.shown[vehicle_index]
    }

    /// Its client locks its auto-aim on the vehicle of this entity id, or unlocks it
    /// with 0. It locks only on an enemy alive that it sees, its client told otherwise
    /// that it lost it, as invalid.
    pub fn auto_aim(&mut self, ctx: &mut Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>], target_id: EntityId) {

        self.locked_index = None;
        if target_id.0 == 0 {
            info!(avatar = %self.avatar, "Unlocked the auto-aim");
            return;
        }

        let team = vehicles[self.vehicle_index].team;
        let target_index = vehicles.iter()
            .position(|vehicle| vehicle.entity.entity_id() == target_id)
            .filter(|&target_index| self.shown[target_index] && vehicles[target_index].alive() && vehicles[target_index].team != team);

        let Some(target_index) = target_index else {
            info!(avatar = %self.avatar, entity_id = %target_id, "Refused to lock the auto-aim: not an enemy alive in sight");
            return ctx.call(self.avatar, Avatar::ON_AUTO_AIM_VEHICLE_LOST, (AutoAimLostReason::Invalid as u8,));
        };

        self.locked_index = Some(target_index);
        info!(avatar = %self.avatar, entity_id = %target_id, "Locked the auto-aim");

    }

    /// Unlock its auto-aim once its target is destroyed, by its own vehicle or another,
    /// or once it no longer sees it, see [`Self::show_spotted_vehicles`], its client told why.
    pub fn keep_auto_aim_lock(&mut self, ctx: &mut Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>]) {

        let Some(target_index) = self.locked_index else { return };
        let target = &vehicles[target_index];
        let own_id = vehicles[self.vehicle_index].entity.entity_id();
        let killer_id = target.info.deathInfo.as_ref().map(|death| death.killerID);

        let reason = if !target.alive() && killer_id == Some(own_id) {
            AutoAimLostReason::KilledByMe
        } else if !target.alive() {
            AutoAimLostReason::KilledByOthers
        } else if !self.shown[target_index] {
            AutoAimLostReason::Unreachable
        } else {
            return;
        };

        self.locked_index = None;
        ctx.call(self.avatar, Avatar::ON_AUTO_AIM_VEHICLE_LOST, (reason as u8,));
        info!(avatar = %self.avatar, entity_id = %target.entity.entity_id(), ?reason, "Lost the auto-aim's target");

    }

    /// Its client, its vehicle destroyed, watches the vehicle of this entity id, see
    /// [`Self::watchable_vehicle_index`], which it is told to switch to, then its avatar rides it, see
    /// [`Self::ride_vehicle`]: the client binds its camera to the vehicle its avatar rides,
    /// once switched to it.
    pub fn watch_vehicle(&mut self, ctx: &mut Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>], world: &World, vehicle_id: EntityId) {

        let Some(watched_index) = self.watchable_vehicle_index(vehicles, vehicle_id) else { return };

        if watched_index.is_some() {
            ctx.call(self.avatar, Avatar::ON_SWITCH_VIEWPOINT, (vehicle_id, Vec3::ZERO));
            info!(avatar = %self.avatar, entity_id = %vehicle_id, "Switched the viewpoint to a vehicle");
        }

        self.ride_vehicle(ctx, vehicles, world, watched_index);

    }

    /// Its avatar rides the vehicle of this entity id, its own destroyed, see
    /// [`Self::watchable_vehicle_index`], as its client binds it, or none, for its free camera.
    pub fn bind_to_vehicle(&mut self, ctx: &mut Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>], world: &World, vehicle_id: EntityId) {
        let Some(watched_index) = self.watchable_vehicle_index(vehicles, vehicle_id) else { return };
        self.ride_vehicle(ctx, vehicles, world, watched_index);
    }

    /// What it may watch of the vehicle of this entity id, its own destroyed: an ally's,
    /// or its own wreck, by index; with 0, none, its free camera. None if refused.
    fn watchable_vehicle_index(&self, vehicles: &[EntityGuard<Vehicle>], vehicle_id: EntityId) -> Option<Option<usize>> {

        let own_vehicle = &vehicles[self.vehicle_index];
        if own_vehicle.alive() {
            info!(avatar = %self.avatar, entity_id = %vehicle_id, "Refused to switch the viewpoint: its vehicle is alive");
            return None;
        }

        if vehicle_id.0 == 0 {
            return Some(None);
        }

        let watched_index = vehicles.iter()
            .position(|vehicle| vehicle.entity.entity_id() == vehicle_id)
            .filter(|&vehicle_index| vehicles[vehicle_index].team == own_vehicle.team);

        if watched_index.is_none() {
            info!(avatar = %self.avatar, entity_id = %vehicle_id, "Refused to switch the viewpoint: not an ally");
            return None;
        }

        Some(watched_index)

    }

    /// Its avatar rides the vehicle it now watches, by index, from where it is, see
    /// [`Self::follow_watched_vehicle`], or none, staying where it is, see [`Ctx::teleport`].
    fn ride_vehicle(&mut self, ctx: &mut Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>], world: &World, vehicle_index: Option<usize>) {

        self.watched_index = vehicle_index;

        let Some(vehicle_index) = vehicle_index else {
            let (position, _) = ctx.position(self.avatar).unwrap_or_default();
            info!(avatar = %self.avatar, "Freed the camera");
            return ctx.teleport(self.avatar, None, position, Vec3::ZERO);
        };

        let vehicle = &vehicles[vehicle_index];
        let position = world.vehicle(vehicle.physics_id).hull.position;
        ctx.teleport(self.avatar, Some(vehicle.entity.entity_id()), position, Vec3::ZERO);

    }

    /// Its free camera moves to a position, its vehicle destroyed: its avatar, off any
    /// vehicle, goes there, what it sees with it.
    pub fn move_free_camera(&mut self, ctx: &mut Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>], position: Vec3) {

        if vehicles[self.vehicle_index].alive() {
            return;
        }

        self.watched_index = None;
        ctx.teleport(self.avatar, None, position, Vec3::ZERO);

    }

    /// Its avatar follows the vehicle it watches, its own destroyed, where it is in the
    /// world, see [`Self::watch_vehicle`].
    pub fn follow_watched_vehicle(&self, ctx: &mut Ctx<Battle>, vehicles: &[EntityGuard<Vehicle>], world: &World) {
        let Some(watched_index) = self.watched_index.filter(|_| !vehicles[self.vehicle_index].alive()) else { return };
        let position = world.vehicle(vehicles[watched_index].physics_id).hull.position;
        ctx.set_position(self.avatar, position, Vec3::ZERO);
    }

    /// Tell its client the battle's period, and when it ends. Once over, it is first told who
    /// won, which it shows.
    pub fn show_period(&self, ctx: &mut Ctx<Battle>, period: ArenaPeriod) {

        if let ArenaPeriod::AfterBattle { winner, reason, .. } = period {
            ctx.call(self.avatar, Avatar::ON_ROUND_FINISHED, (winner_wire(winner) as i8, reason as u8));
            info!(avatar = %self.avatar, ?winner, ?reason, "Told the battle's end");
        }

        match period.arena_update() {
            Ok(Some((kind, data))) => {
                ctx.call(self.avatar, Avatar::UPDATE_ARENA, (kind, data));
                info!(avatar = %self.avatar, ?period, "Changed the arena period");
            }
            Ok(None) => {}
            Err(e) => {
                warn!(avatar = %self.avatar, "Failed to encode the arena period: {e}");
            }
        }

    }

}

