//! A client in a battle: its avatar, its vehicle, its own arena info, what it sees of the
//! others' vehicles, within its view area, and on its minimap beyond, what its auto-aim
//! is locked on, what it watches once its vehicle is destroyed, and whether it is done
//! loading.

use std::io;

use glam::{Vec2, Vec3};
use tracing::info;

use wgtk::app::entity::{ComponentKey, EntityId, EntityKey};
use wgtk::app::base::{self, ClientKey};

use crate::base::garage::role::PlayerRole;
use crate::base::{VehicleLoadout, TICK};
use crate::base::physics::World;
use crate::game::schema;

use super::period::{winner_wire, ArenaPeriod};
use super::vehicle::BattleVehicle;
use super::spotting::Spotting;


/// How far from its vehicle a client sees the others' vehicles, in metres on the ground
/// plane, its view area: `AOI.VEHICLE_CIRCULAR_AOI_RADIUS`, the draw range circle its
/// minimap shows. Beyond, its minimap shows them, see [`Participant::spot`].
const VIEW_AREA_RADIUS: f32 = 565.0;
/// How far from its vehicle a vehicle in its view area goes before it leaves it, in
/// metres on the ground plane: `AOI.VEHICLE_CIRCULAR_AOI_RADIUS_HYSTERESIS_MARGIN`.
const VIEW_AREA_LEAVE_RADIUS: f32 = 570.0;
/// How often a client's minimap is told where the vehicles beyond its view area are,
/// in seconds: `AOI.UPDATE_INTERVAL`.
const MINIMAP_INTERVAL: f64 = 1.0;


/// Why a client's auto-aim lost its target, numbered as it knows it, one of the
/// `TARGET_LOST_FLAGS` of the client's constants.py.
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
    /// Its client, which the battle tells what it sees.
    pub client: ClientKey,
    /// Its avatar, the player's entity, told the battle's period and shots.
    pub avatar: EntityKey<schema::Avatar>,
    /// Its vehicle's configuration.
    pub loadout: VehicleLoadout,
    /// Its vehicle, by its index among the battle's.
    pub vehicle: usize,
    /// The arena's vehicles, on its own info entity.
    pub vehicles_info: ComponentKey<schema::AvatarVehiclesInfo>,
    /// Whether it sees each of the battle's vehicles, by index, in its view area, see
    /// [`Self::spot`].
    shown: Vec<bool>,
    /// Whether its minimap shows each of the battle's vehicles, by index, beyond its
    /// view area, see [`Self::spot`].
    on_minimap: Vec<bool>,
    /// When its minimap is next told where the vehicles beyond its view area are, in
    /// game time.
    next_minimap_update: f64,
    /// The vehicle its auto-aim is locked on, by index, see [`Self::auto_aim`].
    locked: Option<usize>,
    /// What it watches once its vehicle is destroyed, see [`Self::watch`]: a vehicle, an
    /// ally or its own wreck, by its index, its avatar riding and following it, or none,
    /// its free camera, its avatar where the camera moves it, see [`Self::move_to`].
    watched: Option<usize>,
    /// Whether its client is done loading, ready for the countdown.
    pub ready: bool,
    /// Its player's role, which says the chat commands it may use.
    pub role: PlayerRole,
}

impl Participant {

    /// A client in a battle of `vehicles` vehicles, with its avatar and its vehicle's,
    /// and its player's role.
    pub fn new(
        client: ClientKey,
        avatar: EntityKey<schema::Avatar>,
        loadout: VehicleLoadout,
        vehicle: usize,
        vehicles_info: ComponentKey<schema::AvatarVehiclesInfo>,
        vehicles: usize,
        role: PlayerRole,
    ) -> Self {
        Self {
            client,
            avatar,
            loadout,
            vehicle,
            vehicles_info,
            shown: vec![false; vehicles],
            on_minimap: vec![false; vehicles],
            next_minimap_update: 0.0,
            locked: None,
            watched: None,
            ready: false,
            role,
        }
    }

    /// Show it the battle's vehicles it knows of at game time `now`, or hide them: its
    /// allies always, its enemies once its team spots them, see [`Spotting`], and
    /// wrecks always, from when they are destroyed. It sees those within its view area,
    /// around its vehicle, or the one it watches, see [`Self::view_center`], and its
    /// minimap shows those alive beyond, where they are, every [`MINIMAP_INTERVAL`].
    /// Its own it always sees.
    pub fn spot(
        &mut self,
        app: &mut base::App,
        vehicles: &[BattleVehicle],
        world: &World,
        spotting: &Spotting,
        now: f64,
    ) -> io::Result<()> {

        let team = vehicles[self.vehicle].team;
        let view_center = self.view_center(app, vehicles, world);
        let updates_minimap = now >= self.next_minimap_update;
        if updates_minimap {
            self.next_minimap_update = now + MINIMAP_INTERVAL;
        }

        for (index, vehicle) in vehicles.iter().enumerate() {

            if index == self.vehicle {
                continue;
            }

            let position = world.vehicle(vehicle.id).hull.position;
            let distance = Vec2::new(position.x - view_center.x, position.z - view_center.z).length();
            let view_radius = if self.shown[index] { VIEW_AREA_LEAVE_RADIUS } else { VIEW_AREA_RADIUS };
            let known = !vehicle.alive() || vehicle.team == team || spotting.spotted(team, index, now);
            let shown = known && distance <= view_radius;
            let on_minimap = known && !shown && vehicle.alive();

            if shown != self.shown[index] {

                self.shown[index] = shown;
                if shown {
                    app.show(self.client, vehicle.entity)?;
                } else {
                    app.hide(self.client, vehicle.entity)?;
                }

                info!(client = %self.client, entity_id = %vehicle.entity.id(), team = ?vehicle.team, distance, "{} a vehicle", if shown { "Showed" } else { "Hid" });

            }

            if on_minimap && updates_minimap {
                self.on_minimap[index] = true;
                vehicle.show_on_minimap(app, self.vehicles_info, Some(position))?;
            } else if !on_minimap && self.on_minimap[index] {
                self.on_minimap[index] = false;
                vehicle.show_on_minimap(app, self.vehicles_info, None)?;
            }

        }

        Ok(())

    }

    /// The centre of its view area, see [`Self::spot`]: its vehicle, alive, else the
    /// vehicle it watches, else its free camera, where its avatar is.
    fn view_center(&self, app: &base::App, vehicles: &[BattleVehicle], world: &World) -> Vec3 {

        let centered = if vehicles[self.vehicle].alive() { Some(self.vehicle) } else { self.watched };
        match centered {
            Some(index) => world.vehicle(vehicles[index].id).hull.position,
            None => app.position(self.avatar).map(|(position, _)| position).unwrap_or_default(),
        }

    }

    /// Whether its client sees the battle's `index`th vehicle, in its view area, as last
    /// shown, see [`Self::spot`]: its own always.
    pub fn sees(&self, index: usize) -> bool {
        index == self.vehicle || self.shown[index]
    }

    /// Its client locks its auto-aim on the vehicle of this entity id, or unlocks it
    /// with 0. It locks only on an enemy alive that it sees, its client told otherwise
    /// that it lost it, as invalid.
    pub fn auto_aim(&mut self, app: &mut base::App, vehicles: &[BattleVehicle], target: EntityId) -> io::Result<()> {

        self.locked = None;
        if target.0 == 0 {
            info!(client = %self.client, "Unlocked the auto-aim");
            return Ok(());
        }

        let team = vehicles[self.vehicle].team;
        let locked = vehicles.iter()
            .position(|vehicle| vehicle.entity.id() == target)
            .filter(|&index| self.shown[index] && vehicles[index].alive() && vehicles[index].team != team);
        let Some(index) = locked else {
            info!(client = %self.client, entity_id = %target, "Refused to lock the auto-aim: not an enemy alive in sight");
            return app.entity(self.avatar)?.onAutoAimVehicleLost(AutoAimLostReason::Invalid as u8);
        };

        self.locked = Some(index);
        info!(client = %self.client, entity_id = %target, "Locked the auto-aim");
        Ok(())

    }

    /// Unlock its auto-aim once its target is destroyed, by its own vehicle or another,
    /// or once it no longer sees it, see [`Self::spot`], its client told why.
    pub fn keep_lock(&mut self, app: &mut base::App, vehicles: &[BattleVehicle]) -> io::Result<()> {

        let Some(index) = self.locked else { return Ok(()) };
        let target = &vehicles[index];
        let own = vehicles[self.vehicle].entity.id();
        let killer = target.info.deathInfo.as_ref().map(|death| death.killerID);

        let reason = if !target.alive() && killer == Some(own) {
            AutoAimLostReason::KilledByMe
        } else if !target.alive() {
            AutoAimLostReason::KilledByOthers
        } else if !self.shown[index] {
            AutoAimLostReason::Unreachable
        } else {
            return Ok(());
        };

        self.locked = None;
        app.entity(self.avatar)?.onAutoAimVehicleLost(reason as u8)?;
        info!(client = %self.client, entity_id = %target.entity.id(), ?reason, "Lost the auto-aim's target");
        Ok(())

    }

    /// Its client, its vehicle destroyed, watches the vehicle of this entity id, see
    /// [`Self::watchable`], which it is told to switch to, then its avatar rides it, see
    /// [`Self::board`]: the client binds its camera to the vehicle its avatar rides,
    /// once switched to it.
    pub fn watch(&mut self, app: &mut base::App, vehicles: &[BattleVehicle], world: &World, target: EntityId) -> io::Result<()> {

        let Some(watched) = self.watchable(vehicles, target) else { return Ok(()) };

        if watched.is_some() {
            app.entity(self.avatar)?.onSwitchViewpoint(target, Vec3::ZERO)?;
            info!(client = %self.client, entity_id = %target, "Switched the viewpoint to a vehicle");
        }

        self.board(app, vehicles, world, watched)

    }

    /// Its avatar rides the vehicle of this entity id, its own destroyed, see
    /// [`Self::watchable`], as its client binds it, or none, for its free camera.
    pub fn bind(&mut self, app: &mut base::App, vehicles: &[BattleVehicle], world: &World, target: EntityId) -> io::Result<()> {
        let Some(watched) = self.watchable(vehicles, target) else { return Ok(()) };
        self.board(app, vehicles, world, watched)
    }

    /// What it may watch of the vehicle of this entity id, its own destroyed: an ally's,
    /// or its own wreck, by index; with 0, none, its free camera. None if refused.
    fn watchable(&self, vehicles: &[BattleVehicle], target: EntityId) -> Option<Option<usize>> {

        let own = &vehicles[self.vehicle];
        if own.alive() {
            info!(client = %self.client, entity_id = %target, "Refused to switch the viewpoint: its vehicle is alive");
            return None;
        }

        if target.0 == 0 {
            return Some(None);
        }

        let watched = vehicles.iter()
            .position(|vehicle| vehicle.entity.id() == target)
            .filter(|&index| vehicles[index].team == own.team);
        if watched.is_none() {
            info!(client = %self.client, entity_id = %target, "Refused to switch the viewpoint: not an ally");
            return None;
        }

        Some(watched)

    }

    /// Its avatar rides the vehicle it now watches, by index, from where it is, see
    /// [`Self::follow`], or none, staying where it is, see [`base::App::teleport`].
    fn board(&mut self, app: &mut base::App, vehicles: &[BattleVehicle], world: &World, watched: Option<usize>) -> io::Result<()> {

        self.watched = watched;

        let Some(index) = watched else {
            let (position, _) = app.position(self.avatar).unwrap_or_default();
            info!(client = %self.client, "Freed the camera");
            return app.teleport(self.avatar, None, position, Vec3::ZERO);
        };

        let vehicle = &vehicles[index];
        let position = world.vehicle(vehicle.id).hull.position;
        app.teleport(self.avatar, Some(vehicle.entity.id()), position, Vec3::ZERO)

    }

    /// Its free camera moves to a position, its vehicle destroyed: its avatar, off any
    /// vehicle, goes there, what it sees with it.
    pub fn move_to(&mut self, app: &mut base::App, vehicles: &[BattleVehicle], position: Vec3) -> io::Result<()> {

        if vehicles[self.vehicle].alive() {
            return Ok(());
        }

        self.watched = None;
        app.teleport(self.avatar, None, position, Vec3::ZERO)

    }

    /// Its avatar follows the vehicle it watches, its own destroyed, where it is in the
    /// world, see [`Self::watch`].
    pub fn follow(&self, app: &mut base::App, vehicles: &[BattleVehicle], world: &World) -> io::Result<()> {
        let Some(index) = self.watched.filter(|_| !vehicles[self.vehicle].alive()) else { return Ok(()) };
        let position = world.vehicle(vehicles[index].id).hull.position;
        app.set_position(self.avatar, position, Vec3::ZERO)
    }

    /// Tell its client the battle's period, as long as is left of it, from the app's game
    /// time, see [`base::App::game_time`]. Once over, it is first told who won, which it
    /// shows.
    pub fn show_period(&self, app: &mut base::App, period: ArenaPeriod) -> io::Result<()> {

        if let ArenaPeriod::AfterBattle { winner, reason, .. } = period {
            app.entity(self.avatar)?.onRoundFinished(winner_wire(winner) as i8, reason as u8)?;
            info!(client = %self.client, ?winner, ?reason, "Told the battle's end");
        }

        let game_time = f64::from(app.game_time()) * TICK.as_secs_f64();
        let Some((kind, data)) = period.arena_update(game_time)? else { return Ok(()) };
        app.entity(self.avatar)?.updateArena(kind, data)?;
        info!(client = %self.client, ?period, "Changed the arena period");
        Ok(())

    }

}
