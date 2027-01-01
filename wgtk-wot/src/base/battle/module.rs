//! A vehicle's modules that shells damage, see [`VehicleModules`]: its tracks, its gun, its optics, its engine, its
//! ammunition racks, its fuel tanks, its radio and its turret's ring.
//!
//! ```text
//!   state      its health                      then
//!   Whole      over its repaired health        hit, Damaged or Destroyed
//!   Damaged    up to its repaired health,      hit, Destroyed
//!              the crew repairing it to it
//!   Destroyed  from none, the crew repairing   at its repaired health, Damaged
//!              it to its repaired health
//!
//!   its vehicle     Damaged                Destroyed
//!   track           as whole               doesn't move
//!   gun             disperses more         doesn't fire
//!   optics          as whole               sees less far, see [`DESTROYED_OPTICS_VIEW_RANGE`]
//!   engine          less powerful          doesn't move
//!   ammo rack       reloads slower         explodes, destroying it, or reloads slower if it has no shell left
//!   fuel tanks      as whole               burns, see the `fire` module
//!   radio           reaches half as far    reaches nowhere, in contact with who reaches it
//!   turret ring     turns half as fast     doesn't turn, its gun still pitching
//! ```
//!
//! An engine may have its vehicle burn each time a shell damages it.
//!
//! Some have a repaired health that is their whole one: the crew makes them whole again. Hit again while it is
//! destroyed, a module loses what the crew repaired of it.
//!
//! A vehicle with two pairs of tracks has its outer ones protect its inner ones, which take no damage until the one
//! over them is destroyed. It still moves without its outer ones, slower, see [`OUTER_TRACK_LOSS`], and the crew
//! repairs them slower as it moves.

use tracing::info;
use glam::Vec3;

use wgtk::app::entity::{EntityId, EntityRef};
use wgtk::app::base::Ctx;
use wgtk::script_dict;

use crate::res::item_def::{ModuleHealthDef, VehicleModulesDef};
use crate::res::module::VehicleModuleKind;
use crate::res::device::DeviceEffects;

use super::vehicle::{MobilityFactors, Vehicle};
use super::ballistics::impact::ModuleHit;
use super::modifier::VehicleModifiers;
use super::own_vehicle::OwnVehicle;
use super::step::VehicleStep;
use super::Battle;


/// `DeviceRepairMode.NORMAL`: the crew repairs a module at its usual speed.
const NORMAL_REPAIR: u8 = 0;
/// `DeviceRepairMode.SLOWED`: it repairs it slower, its vehicle moving.
const SLOWED_REPAIR: u8 = 1;

/// The share of its engine's power, of its top speeds and of its traverse that a vehicle loses for each of its outer
/// tracks destroyed. Our choice, the game's `brokenTrackLosses` being known to its server only.
const OUTER_TRACK_LOSS: f32 = 0.25;

/// What a vehicle's view range is multiplied by while its optics are destroyed.
const DESTROYED_OPTICS_VIEW_RANGE: f32 = 0.15;

/// What a vehicle's engine's power is multiplied by while it is damaged.
const DAMAGED_ENGINE_POWER: f32 = 0.5;

/// What a vehicle's reload time is multiplied by while its ammunition rack is damaged: half the speed.
const DAMAGED_AMMO_BAY_RELOAD: f32 = 2.0;

/// What a vehicle's turret's speed is multiplied by while its ring is damaged, as captured.
const DAMAGED_RING_TURRET_SPEED: f32 = 0.5;

/// What a vehicle's radio's range is multiplied by while it is damaged. Our choice.
const DAMAGED_RADIO_RANGE: f32 = 0.5;

/// The extra of what happens to a whole vehicle, not to a module.
const NO_EXTRA: u8 = 0;

/// How a module is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleState {
    /// Working, shown whole.
    Whole,
    /// Working, shown damaged: a hit destroys it sooner.
    Damaged,
    /// Out of use, until the crew repaired it.
    Destroyed,
}

/// What its own client is told happened to a module, numbered as it knows it, an index of `DAMAGE_INFO_CODES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModuleDamageCode {
    /// A shell damaged it, `DEVICE_CRITICAL_AT_SHOT`.
    DamagedByShot = 3,
    /// A shell destroyed it, `DEVICE_DESTROYED_AT_SHOT`.
    DestroyedByShot = 4,
    /// A shell injured it, a crew member, `TANKMAN_HIT_AT_SHOT`.
    InjuredByShot = 7,
    /// A shell had it explode, destroying its vehicle, `DEATH_FROM_DEVICE_EXPLOSION_AT_SHOT`.
    ExplodedByShot = 8,
    /// The crew repaired it, still damaged, `DEVICE_REPAIRED_TO_CRITICAL`.
    RepairedToDamaged = 15,
    /// The crew repaired it in full, `DEVICE_REPAIRED`.
    Repaired = 16,
    /// A first aid kit healed it, a crew member, `TANKMAN_RESTORED`.
    Healed = 19,
    /// A shell injured the last of the crew, destroying its vehicle, `DEATH_FROM_INACTIVE_CREW_AT_SHOT`.
    CrewLostByShot = 26,
}

/// What a shell meeting a module does, see [`VehicleModules::draw_hit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleHitDraw {
    /// It damages it, and goes on.
    Damages,
    /// It doesn't, and goes on.
    Misses,
    /// It doesn't, and stops there: what is behind takes nothing.
    Stops,
}

/// A vehicle's modules that shells damage, each wearing down on its own, and the crew repairing them. Its
/// clients are shown a track destroyed come off, and its own client its damage panel.
#[derive(Debug)]
pub struct VehicleModules {
    /// What its gun's dispersion is multiplied by while it is damaged.
    damaged_gun_dispersion_factor: f32,
    /// The chance that its engine catches fire each time a shell damages it enough.
    engine_fire_chance: f32,
    /// The least damage of a shell that may have its engine catch fire.
    engine_fire_damage: f32,
    /// How much of its usual penalty its engine has once damaged, less with some optional devices.
    engine_penalty_factor: f32,
    /// How much of its usual penalty its ammunition rack has once damaged, as its engine.
    ammo_bay_penalty_factor: f32,
    /// Its modules.
    modules: Vec<VehicleModule>,
    /// Its tracks that every client is shown destroyed, as its `publicStateModifiers`.
    destroyed_extras: Vec<u8>,
    /// What happened last to each damaged or destroyed one, as its `vehicleDamageInfoList`.
    damage_infos: Vec<VehicleDamageInfo>,
    /// The repair of each destroyed one, as its `destroyedDevicesIsRepairing`.
    repairs: Vec<ModuleRepair>,
}

/// One of a vehicle's modules, see [`VehicleModules`].
#[derive(Debug)]
struct VehicleModule {
    /// What it is.
    kind: VehicleModuleKind,
    /// How much damage it takes, and how it is repaired.
    def: ModuleHealthDef,
    /// Whether it was destroyed, and the crew didn't repair it since.
    destroyed: bool,
    /// Its health when it last changed other than by its repair.
    health: f32,
    /// The game time it had that health at, repaired since.
    since: f64,
    /// Whether its repair is slowed since then, its vehicle moving.
    slowed: bool,
    /// Whether it gets its whole health back once the crew repaired it.
    repaired_in_full: bool,
}

impl VehicleModules {

    /// Those of a vehicle, whole.
    pub fn new(def: &VehicleModulesDef) -> Self {
        Self {
            damaged_gun_dispersion_factor: def.damaged_gun_dispersion_factor,
            engine_fire_chance: def.engine_fire_chance,
            engine_fire_damage: def.engine_fire_damage,
            engine_penalty_factor: 1.0,
            ammo_bay_penalty_factor: 1.0,
            modules: def.health_defs.iter()
                .map(|(kind, health_def)| VehicleModule::new(*kind, health_def.clone()))
                .collect(),
            destroyed_extras: Vec::new(),
            damage_infos: Vec::new(),
            repairs: Vec::new(),
        }
    }

    /// The crew repairs them this many times faster.
    pub fn with_repair_speed(mut self, factor: f32) -> Self {
        for module in &mut self.modules {
            module.def.repair_time /= factor;
        }
        self
    }

    /// The engine catches fire this many times as often.
    pub fn with_fire_chance(mut self, factor: f32) -> Self {
        self.engine_fire_chance *= factor;
        self
    }

    /// They are as these optional devices of their vehicle have them: more solid, and repaired faster.
    pub fn with_devices(mut self, effects: &DeviceEffects) -> Self {

        for module in &mut self.modules {

            let health_factor = match module.kind {
                VehicleModuleKind::Engine => effects.engine_health_factor,
                VehicleModuleKind::AmmoBay => effects.ammo_bay_health_factor,
                VehicleModuleKind::FuelTank => effects.fuel_tank_health_factor,
                kind if kind.is_track() => effects.track_health_factor,
                _ => 1.0,
            };
            module.def.max_health *= health_factor;
            module.def.repaired_health *= health_factor;
            module.health = module.def.max_health;

            if module.kind.is_track() {
                module.def.repair_time /= effects.track_repair_speed_factor;
                module.repaired_in_full = effects.repairs_tracks_in_full;
            }

        }

        self.engine_penalty_factor = effects.engine_penalty_factor;
        self.ammo_bay_penalty_factor = effects.ammo_bay_penalty_factor;
        self.with_repair_speed(effects.repair_speed_factor)
            .with_fire_chance(effects.fire_chance_factor)

    }

    /// The client driving their `vehicle` has it: it is told how they are at game time `now`.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {

        self.repairs = self.modules.iter()
            .filter(|module| module.destroyed)
            .map(|module| module.repair(now))
            .collect();

        ctx.set(vehicle, OwnVehicle::VEHICLE_DAMAGE_INFO_LIST, self.damage_infos.clone());
        ctx.set(vehicle, OwnVehicle::DESTROYED_DEVICES_IS_REPAIRING, self.repairs.clone());

    }

    /// Step them, their vehicle alive: the crew ends repairing those that are due, slower as it moves for some, and it
    /// doesn't move while its engine or one of its tracks that stop it is destroyed, nor fires while its gun is.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {

        if !step.alive {
            return;
        }

        for module_index in 0..self.modules.len() {

            let module = &mut self.modules[module_index];
            let slowed_changed = module.slow_repair(step.speed_kmh(), step.now);
            let destroyed = module.destroyed;

            if !module.end_repair(step.now) {
                if slowed_changed && destroyed {
                    let repair = module.repair(step.now);
                    self.show_repair(ctx, step.vehicle, repair);
                }
                continue;
            }

            let kind = module.kind;
            let state = module.state();
            step.modifiers_changed = true;
            let entity_id = step.vehicle.entity_id();
            info!(%entity_id, module = kind.name(), ?state, "Repaired a vehicle's module");
            self.show_repaired(ctx, step.vehicle, kind, state);

        }

        step.driven.hull.immobilized = self.stops_vehicle();
        step.driven.turret.set_gun_destroyed(self.state(VehicleModuleKind::Gun) == ModuleState::Destroyed);

    }

    /// A repair kit repairs them all in full, if one is damaged or destroyed: the clients are told of those that were.
    /// Whether it did.
    pub fn repair_all(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) -> bool {

        if self.modules.iter().all(|module| module.state() == ModuleState::Whole) {
            return false;
        }

        for module_index in 0..self.modules.len() {
            let module = &mut self.modules[module_index];
            let kind = module.kind;
            if module.repair_in_full(step.now) {
                self.show_repaired(ctx, step.vehicle, kind, ModuleState::Whole);
            }
        }

        step.modifiers_changed = true;
        true

    }

    /// Their vehicle moves slower for each of its outer tracks destroyed, its engine is weaker once damaged, its gun
    /// disperses more once damaged, and reloads slower once its ammunition rack is, and its turret turns slower once its
    /// ring is damaged, not at all once it is destroyed.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {

        let destroyed_count = self.modules.iter()
            .filter(|module| module.kind.is_outer_track() && module.destroyed)
            .count();

        let factor = 1.0 - OUTER_TRACK_LOSS * destroyed_count as f32;
        MobilityFactors { engine_power: factor, top_speed: factor, traverse: factor }.modify(modifiers);

        if self.state(VehicleModuleKind::Gun) != ModuleState::Whole {
            modifiers.disperse(self.damaged_gun_dispersion_factor);
        }
        if self.state(VehicleModuleKind::Engine) != ModuleState::Whole {
            modifiers.mobility_def.engine_power *= 1.0 - (1.0 - DAMAGED_ENGINE_POWER) * self.engine_penalty_factor;
        }
        if self.state(VehicleModuleKind::AmmoBay) != ModuleState::Whole {
            modifiers.reload_factor *= 1.0 + (DAMAGED_AMMO_BAY_RELOAD - 1.0) * self.ammo_bay_penalty_factor;
        }

        modifiers.aiming_def.turret_rotation_speed *= match self.state(VehicleModuleKind::TurretRotator) {
            ModuleState::Whole => 1.0,
            ModuleState::Damaged => DAMAGED_RING_TURRET_SPEED,
            ModuleState::Destroyed => 0.0,
        };

    }

    /// What their vehicle's view range is multiplied by, its optics destroyed or not.
    pub fn view_range_factor(&self) -> f32 {
        if self.state(VehicleModuleKind::Optics) == ModuleState::Destroyed { DESTROYED_OPTICS_VIEW_RANGE } else { 1.0 }
    }

    /// What their vehicle's radio's range is multiplied by, its radio damaged, destroyed or not.
    pub fn radio_range_factor(&self) -> f32 {
        match self.state(VehicleModuleKind::Radio) {
            ModuleState::Whole => 1.0,
            ModuleState::Damaged => DAMAGED_RADIO_RANGE,
            ModuleState::Destroyed => 0.0,
        }
    }

    /// How this one is: whole if their vehicle has none.
    pub fn state(&self, kind: VehicleModuleKind) -> ModuleState {
        self.modules.iter()
            .find(|module| module.kind == kind)
            .map_or(ModuleState::Whole, VehicleModule::state)
    }

    /// Whether another one, not destroyed, protects this one: it takes no damage.
    pub fn is_protected(&self, kind: VehicleModuleKind) -> bool {
        kind.protected_by().is_some_and(|protecting| {
            self.modules.iter().any(|module| module.kind == protecting && !module.destroyed)
        })
    }

    /// What a shell that met one of them, or a crew member, does, by what was drawn for it, `roll`, from 0 to 1: it damages it
    /// under this chance to, if it has one, see [`Self::hit_chance`].
    pub fn draw_hit(&self, module_hit: &ModuleHit, chance: Option<f32>, roll: f32) -> ModuleHitDraw {
        if chance.is_some_and(|chance| roll < chance) {
            ModuleHitDraw::Damages
        } else if !module_hit.by_explosion && self.module(module_hit.kind).is_some_and(|module| module.def.stops_shell) {
            ModuleHitDraw::Stops
        } else {
            ModuleHitDraw::Misses
        }
    }

    /// The chance of a shell that met one of them to damage it, from 0 to 1: none if shells don't damage it.
    pub fn hit_chance(&self, module_hit: &ModuleHit) -> Option<f32> {
        let def = &self.module(module_hit.kind)?.def;
        Some(if module_hit.by_explosion { def.explosion_hit_chance } else { def.hit_chance })
    }

    /// The one of this kind, if its vehicle has one that shells damage.
    fn module(&self, kind: VehicleModuleKind) -> Option<&VehicleModule> {
        self.modules.iter().find(|module| module.kind == kind)
    }

    /// One of them takes this damage of a shell of `shooter_id` at game time `now`, `point` in their `vehicle`'s frame
    /// being where the shell met it. How it is then, if that changed it. If it `explodes` once destroyed, its vehicle is
    /// too: the crew repairs nothing.
    pub fn damage(
        &mut self,
        ctx: &mut Ctx<Battle>,
        vehicle: EntityRef<Vehicle>,
        shooter_id: EntityId,
        kind: VehicleModuleKind,
        damage: f32,
        point: Vec3,
        explodes: bool,
        now: f64,
    ) -> Option<ModuleState> {

        let module = self.modules.iter_mut().find(|module| module.kind == kind)?;
        let before = module.state();
        module.damage(damage, now);

        let state = module.state();
        let repair = module.repair(now);
        info!(
            entity_id = %vehicle.entity_id(),
            shooter = %shooter_id,
            module = kind.name(),
            ?state,
            "Damaged a vehicle's module: {damage:.0}, {:.0} left",
            module.health,
        );

        let destroyed = state == ModuleState::Destroyed;
        if destroyed && !explodes {
            self.show_repair(ctx, vehicle, repair);
        }
        if state == before {
            return None;
        }

        let code = match state {
            ModuleState::Destroyed if explodes => ModuleDamageCode::ExplodedByShot,
            ModuleState::Destroyed => ModuleDamageCode::DestroyedByShot,
            ModuleState::Damaged |
            ModuleState::Whole => ModuleDamageCode::DamagedByShot,
        };
        self.show_damage(ctx, vehicle, VehicleDamageInfo::new(kind, code, shooter_id));

        // Every client shows a track come off: where first, which they read as it does.
        if destroyed && kind.is_track() {
            let extra_index = extra_index(kind);
            ctx.call(vehicle, Vehicle::ON_EXTRA_HITTED, (extra_index.into(), point));
            ctx.push(vehicle, Vehicle::PUBLIC_STATE_MODIFIERS, extra_index);
            self.destroyed_extras.push(extra_index);
        }

        Some(state)

    }

    /// Whether this one, which took this damage of a shell, `changed` by it or not, catches fire: fuel tanks as they are
    /// destroyed, an engine by what was drawn for it, `roll`, from 0 to 1, under its chance to.
    pub fn catches_fire(&self, kind: VehicleModuleKind, damage: f32, changed: Option<ModuleState>, roll: f32) -> bool {
        match kind {
            VehicleModuleKind::FuelTank => changed == Some(ModuleState::Destroyed),
            VehicleModuleKind::Engine => damage >= self.engine_fire_damage && roll < self.engine_fire_chance,
            _ => false,
        }
    }

    /// Tell the client driving their `vehicle`, if any, that a shell of `shooter_id` injured this crew member, or that it is
    /// healed if there is none: its damage panel shows the crew with them.
    pub fn show_crew_member(
        &mut self,
        ctx: &mut Ctx<Battle>,
        vehicle: EntityRef<Vehicle>,
        kind: VehicleModuleKind,
        shooter_id: Option<EntityId>,
    ) {
        let code = if shooter_id.is_some() { ModuleDamageCode::InjuredByShot } else { ModuleDamageCode::Healed };
        self.show_damage(ctx, vehicle, VehicleDamageInfo::new(kind, code, shooter_id.unwrap_or(EntityId(0))));
    }

    /// Tell the client driving their `vehicle`, if any, that it is destroyed, a shell of `shooter_id` having injured the last
    /// of its crew.
    pub fn show_crew_lost(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, shooter_id: EntityId) {
        self.show_damage(ctx, vehicle, VehicleDamageInfo {
            extraIndex: NO_EXTRA,
            damageIndex: ModuleDamageCode::CrewLostByShot as u8,
            entityID: shooter_id,
            equipmentID: 0,
            damageExtIndex: -1,
        });
    }

    /// Tell every client of their `vehicle` that this one is repaired, and its own client how it is then.
    fn show_repaired(
        &mut self,
        ctx: &mut Ctx<Battle>,
        vehicle: EntityRef<Vehicle>,
        kind: VehicleModuleKind,
        state: ModuleState,
    ) {

        let extra_index = extra_index(kind);
        if let Some(index) = self.destroyed_extras.iter().position(|&extra| extra == extra_index) {
            self.destroyed_extras.remove(index);
            ctx.splice(vehicle, Vehicle::PUBLIC_STATE_MODIFIERS, index..index + 1, Vec::new());
        }

        let whole = state == ModuleState::Whole;
        let code = if whole { ModuleDamageCode::Repaired } else { ModuleDamageCode::RepairedToDamaged };
        self.remove_repair(ctx, vehicle, extra_index);
        self.show_damage(ctx, vehicle, VehicleDamageInfo::new(kind, code, vehicle.entity_id()));

    }

    /// Tell the client driving their `vehicle`, if any, what happened to one of them, in place of what did before: it
    /// shows what is added to its list, and nothing of what is removed.
    fn show_damage(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, damage_info: VehicleDamageInfo) {

        let shown = ctx.is_component_shown::<OwnVehicle>(vehicle);
        let before = self.damage_infos.iter().position(|before| before.extraIndex == damage_info.extraIndex);

        if let Some(index) = before {
            self.damage_infos.remove(index);
            if shown {
                ctx.splice(vehicle, OwnVehicle::VEHICLE_DAMAGE_INFO_LIST, index..index + 1, Vec::new());
            }
        }
        if shown {
            ctx.push(vehicle, OwnVehicle::VEHICLE_DAMAGE_INFO_LIST, damage_info.clone());
        }
        self.damage_infos.push(damage_info);

    }

    /// Tell the client driving their `vehicle`, if any, that the crew repairs one of them, in place of its repair before.
    fn show_repair(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, repair: ModuleRepair) {
        self.remove_repair(ctx, vehicle, repair.extraIndex);
        if ctx.is_component_shown::<OwnVehicle>(vehicle) {
            ctx.push(vehicle, OwnVehicle::DESTROYED_DEVICES_IS_REPAIRING, repair.clone());
        }
        self.repairs.push(repair);
    }

    /// Remove the repair of the one of this extra, if it is repaired, for the client driving their `vehicle` too.
    fn remove_repair(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, extra_index: u8) {
        let Some(index) = self.repairs.iter().position(|repair| repair.extraIndex == extra_index) else { return };
        self.repairs.remove(index);
        if ctx.is_component_shown::<OwnVehicle>(vehicle) {
            ctx.splice(vehicle, OwnVehicle::DESTROYED_DEVICES_IS_REPAIRING, index..index + 1, Vec::new());
        }
    }

    /// Whether one that their vehicle can't move without is destroyed: its engine, or a track but an outer one.
    fn stops_vehicle(&self) -> bool {
        self.modules.iter().any(|module| {
            let inner_track = module.kind.is_track() && !module.kind.is_outer_track();
            module.destroyed && (inner_track || module.kind == VehicleModuleKind::Engine)
        })
    }

    /// The health of this one at game time `now` and in full, and how it is: none if it takes no damage.
    pub fn health(&self, kind: VehicleModuleKind, now: f64) -> Option<(f32, f32, ModuleState)> {
        self.modules.iter()
            .find(|module| module.kind == kind)
            .map(|module| (module.health_at(now), module.def.max_health, module.state()))
    }

}

impl VehicleModule {

    /// One of this health, whole.
    fn new(kind: VehicleModuleKind, def: ModuleHealthDef) -> Self {
        Self {
            kind,
            destroyed: false,
            health: def.max_health,
            since: 0.0,
            slowed: false,
            repaired_in_full: false,
            def,
        }
    }

    /// It takes this damage at game time `now`.
    fn damage(&mut self, damage: f32, now: f64) {
        self.health = (self.health_at(now) - damage).max(0.0);
        self.since = now;
        self.destroyed |= self.health == 0.0;
    }

    /// How it is, by its health, but once destroyed: it stays so until the crew repaired it, whatever its health.
    fn state(&self) -> ModuleState {
        if self.destroyed {
            ModuleState::Destroyed
        } else if self.health > self.def.repaired_health || self.health == self.def.max_health {
            ModuleState::Whole
        } else {
            ModuleState::Damaged
        }
    }

    /// Its health at game time `now`: under its repaired health, the crew repairs it to it, at the speed it does from none.
    fn health_at(&self, now: f64) -> f32 {
        let repaired_health = self.def.repaired_health;
        if self.health >= repaired_health {
            return self.health;
        }
        let repaired = repaired_health * (now - self.since) as f32 * self.repair_speed() / self.def.repair_time;
        (self.health + repaired).min(repaired_health)
    }

    /// How fast the crew repairs it now, 1 at its usual speed.
    fn repair_speed(&self) -> f32 {
        match &self.def.repair_limiter_def {
            Some(limiter_def) if self.slowed => limiter_def.speed_factor,
            _ => 1.0,
        }
    }

    /// Have its repair be slowed or not from game time `now` on, its vehicle going at this speed, in km/h. Whether that
    /// changes.
    fn slow_repair(&mut self, speed_kmh: f32, now: f64) -> bool {

        let Some(limiter_def) = &self.def.repair_limiter_def else { return false };
        let speed_over = if self.slowed { limiter_def.stop_speed } else { limiter_def.start_speed };
        let slowed = speed_kmh > speed_over;
        if slowed == self.slowed {
            return false;
        }

        self.health = self.health_at(now);
        self.since = now;
        self.slowed = slowed;
        true

    }

    /// End its repair if the crew repaired it by game time `now`: it works again if it was destroyed. Whether that
    /// changes how it is.
    fn end_repair(&mut self, now: f64) -> bool {

        if self.health >= self.def.repaired_health || self.health_at(now) < self.def.repaired_health {
            return false;
        }

        let before = self.state();
        self.health = if self.repaired_in_full { self.def.max_health } else { self.def.repaired_health };
        self.since = now;
        self.destroyed = false;
        self.state() != before

    }

    /// It gets its whole health at once, at game time `now`, working again if it was destroyed. Whether that changes how
    /// it is.
    fn repair_in_full(&mut self, now: f64) -> bool {
        let before = self.state();
        self.health = self.def.max_health;
        self.since = now;
        self.destroyed = false;
        self.state() != before
    }

    /// Its repair at game time `now`, as its client is told it.
    fn repair(&self, now: f64) -> ModuleRepair {
        let progress = self.health_at(now) / self.def.repaired_health;
        let time_left = self.def.repair_time * (1.0 - progress) / self.repair_speed();
        ModuleRepair {
            extraIndex: extra_index(self.kind),
            progress: (progress * 100.0) as u8,
            endTime: (now + f64::from(time_left)) as f32,
            timeLeft: time_left,
            repairMode: if self.slowed { SLOWED_REPAIR } else { NORMAL_REPAIR },
        }
    }

}

/// The index of a module or a crew member among the `extras` of the game's common `vehicle.xml`, `leftTrack0Health` say,
/// which every vehicle's start with: its place there, from 1. The outer tracks are those of the vehicles that have
/// some, added after the common ones.
pub fn extra_index(kind: VehicleModuleKind) -> u8 {
    match kind {
        VehicleModuleKind::Engine |
        VehicleModuleKind::Transmission => 62,
        VehicleModuleKind::AmmoBay => 63,
        VehicleModuleKind::FuelTank => 64,
        VehicleModuleKind::Radio => 65,
        VehicleModuleKind::LeftTrack => 66,
        VehicleModuleKind::RightTrack => 67,
        VehicleModuleKind::Gun => 68,
        VehicleModuleKind::TurretRotator => 69,
        VehicleModuleKind::Optics => 70,
        VehicleModuleKind::Commander => 71,
        VehicleModuleKind::Driver => 72,
        VehicleModuleKind::Radioman1 => 73,
        VehicleModuleKind::Radioman2 => 74,
        VehicleModuleKind::Gunner1 => 75,
        VehicleModuleKind::Gunner2 => 76,
        VehicleModuleKind::Loader1 => 77,
        VehicleModuleKind::Loader2 => 78,
        VehicleModuleKind::OuterLeftTrack => 114,
        VehicleModuleKind::OuterRightTrack => 115,
    }
}

script_dict! {
    /// `VEHICLE_DAMAGE_INFO`: what happened to a module of its own vehicle.
    #[derive(Debug, Clone)]
    pub struct VehicleDamageInfo {
        /// The module, among the vehicle's extras.
        pub extraIndex: u8,
        /// What happened to it, a [`ModuleDamageCode`].
        pub damageIndex: u8,
        /// The vehicle that did it, itself for a repair.
        pub entityID: EntityId,
        /// The equipment that did it, 0 for none.
        pub equipmentID: u16,
        /// More of what happened to it, -1 for nothing.
        pub damageExtIndex: i8,
    }
}

impl VehicleDamageInfo {

    /// This happened to a module of this kind, by this vehicle.
    fn new(kind: VehicleModuleKind, code: ModuleDamageCode, vehicle_id: EntityId) -> Self {
        Self {
            extraIndex: extra_index(kind),
            damageIndex: code as u8,
            entityID: vehicle_id,
            equipmentID: 0,
            damageExtIndex: -1,
        }
    }

}

script_dict! {
    /// `DESTROYED_DEVICE_IS_REPAIRING`: the crew repairing a destroyed module of its own vehicle.
    #[derive(Debug, Clone)]
    pub struct ModuleRepair {
        /// The module, among the vehicle's extras.
        pub extraIndex: u8,
        /// How much of it is repaired, in percents.
        pub progress: u8,
        /// The game time its repair ends at.
        pub endTime: f32,
        /// How long its repair still takes, in seconds.
        pub timeLeft: f32,
        /// How the crew repairs it, a `DeviceRepairMode`.
        pub repairMode: u8,
    }
}

#[cfg(test)]
mod tests {

    use crate::base::battle::physics::fixture::{chieftain_aiming, chieftain_mobility};
    use crate::res::item_def::RepairLimiterDef;

    use super::*;

    /// A Chieftain's track, whole, repaired in 12 s.
    fn track() -> VehicleModule {
        let def = ModuleHealthDef {
            max_health: 250.0,
            repaired_health: 190.0,
            repair_time: 12.0,
            repair_limiter_def: None,
            hit_chance: 1.0,
            explosion_hit_chance: 0.0,
            stops_shell: false,
        };
        VehicleModule::new(VehicleModuleKind::LeftTrack, def)
    }

    /// The modules of a vehicle of these tracks, with a gun, optics, an engine, an ammunition rack, a turret ring and a
    /// radio hit as they are.
    fn modules(track_def: ModuleHealthDef, outer_track_def: Option<ModuleHealthDef>) -> VehicleModules {

        let mut health_defs = [
            VehicleModuleKind::LeftTrack,
            VehicleModuleKind::RightTrack,
            VehicleModuleKind::Gun,
            VehicleModuleKind::Optics,
            VehicleModuleKind::Engine,
            VehicleModuleKind::AmmoBay,
            VehicleModuleKind::TurretRotator,
            VehicleModuleKind::Radio,
        ].map(|kind| (kind, track_def.clone())).to_vec();

        if let Some(outer_track_def) = outer_track_def {
            health_defs.push((VehicleModuleKind::OuterLeftTrack, outer_track_def.clone()));
            health_defs.push((VehicleModuleKind::OuterRightTrack, outer_track_def));
        }

        VehicleModules::new(&VehicleModulesDef {
            health_defs,
            damaged_gun_dispersion_factor: 2.0,
            engine_fire_chance: 0.2,
            engine_fire_damage: 21.0,
        })

    }

    /// The one of this kind among these.
    fn module_mut(modules: &mut VehicleModules, kind: VehicleModuleKind) -> &mut VehicleModule {
        modules.modules.iter_mut().find(|module| module.kind == kind).unwrap()
    }

    /// Hit lightly, it is still whole, then damaged, repaired to its repaired health only.
    #[test]
    fn wears_down() {

        let mut track = track();
        track.damage(50.0, 0.0);
        assert_eq!((track.state(), track.health_at(100.0)), (ModuleState::Whole, 200.0));

        track.damage(105.0, 100.0);
        assert_eq!((track.state(), track.health_at(106.0)), (ModuleState::Damaged, 190.0));
        assert!(!track.end_repair(106.0));

    }

    /// Destroyed, it works again once repaired, damaged. Hit meanwhile, its repair starts again.
    #[test]
    fn destroyed_then_repaired() {

        let mut track = track();
        track.damage(400.0, 0.0);
        assert_eq!(track.state(), ModuleState::Destroyed);
        assert!(!track.end_repair(11.9));
        let repair = track.repair(6.0);
        assert_eq!((repair.progress, repair.timeLeft, repair.endTime), (50, 6.0, 12.0));

        track.damage(400.0, 6.0);
        assert!(!track.end_repair(12.1));
        assert!(track.end_repair(18.1));
        assert_eq!((track.state(), track.health), (ModuleState::Damaged, 190.0));

    }

    /// One that the crew repairs to its whole health is whole at first, and again once repaired, damaged or destroyed.
    #[test]
    fn repaired_in_full() {

        let mut track = track();
        track.def.repaired_health = track.def.max_health;
        assert_eq!(track.state(), ModuleState::Whole);

        for (damage, state) in [(100.0, ModuleState::Damaged), (400.0, ModuleState::Destroyed)] {
            track.damage(damage, 0.0);
            assert_eq!(track.state(), state);
            assert!(track.end_repair(12.1));
            assert_eq!(track.state(), ModuleState::Whole);
        }

    }

    /// A repair kit makes a damaged or a destroyed track whole, and changes nothing of a whole one but its health.
    #[test]
    fn repaired_by_kit() {

        let mut track = track();
        for (damage, changed) in [(50.0, false), (105.0, true), (400.0, true)] {
            track.damage(damage, 0.0);
            assert_eq!(track.repair_in_full(1.0), changed, "{damage}");
            assert_eq!((track.state(), track.health_at(1.0)), (ModuleState::Whole, 250.0));
        }

    }

    /// An outer track protects the inner one of its side until it is destroyed, and is repaired at half the speed over
    /// 5 km/h, until it goes under 3 km/h.
    #[test]
    fn two_pairs_of_tracks() {

        let mut outer_def = track().def;
        outer_def.repair_limiter_def = Some(RepairLimiterDef { speed_factor: 0.5, start_speed: 5.0, stop_speed: 3.0 });
        let mut modules = modules(track().def, Some(outer_def));
        assert!(modules.is_protected(VehicleModuleKind::LeftTrack));
        assert!(!modules.is_protected(VehicleModuleKind::OuterLeftTrack));

        let outer = module_mut(&mut modules, VehicleModuleKind::OuterLeftTrack);
        outer.damage(400.0, 0.0);
        assert!(!outer.slow_repair(4.0, 0.0));
        assert!(outer.slow_repair(6.0, 6.0));
        assert!(!outer.slow_repair(4.0, 7.0));
        let repair = outer.repair(6.0);
        assert_eq!((repair.progress, repair.timeLeft, repair.repairMode), (50, 12.0, SLOWED_REPAIR));
        assert!(outer.slow_repair(2.0, 12.0));
        assert_eq!(outer.repair(12.0).timeLeft, 3.0);

        assert!(!modules.is_protected(VehicleModuleKind::LeftTrack));
        assert!(modules.is_protected(VehicleModuleKind::RightTrack));
        assert!(!modules.stops_vehicle());
        module_mut(&mut modules, VehicleModuleKind::LeftTrack).damage(400.0, 0.0);
        assert!(modules.stops_vehicle());

    }

    /// A gun damaged disperses more, destroyed as well; optics destroyed see less far, damaged as far. They are hit by
    /// their chances.
    #[test]
    fn gun_and_optics() {

        let mut modules = modules(track().def, None);
        let own_modifiers = VehicleModifiers::new(chieftain_mobility(), chieftain_aiming());
        assert_eq!((dispersion_factor(&modules, &own_modifiers), modules.view_range_factor()), (1.0, 1.0));

        for (damage, view_range_factor) in [(100.0, 1.0), (200.0, DESTROYED_OPTICS_VIEW_RANGE)] {
            module_mut(&mut modules, VehicleModuleKind::Gun).damage(damage, 0.0);
            module_mut(&mut modules, VehicleModuleKind::Optics).damage(damage, 0.0);
            assert_eq!(dispersion_factor(&modules, &own_modifiers), 2.0);
            assert_eq!(modules.view_range_factor(), view_range_factor);
        }
        assert!(!modules.stops_vehicle());

        for by_explosion in [false, true] {
            let module_hit = ModuleHit { kind: VehicleModuleKind::Gun, damage: 1.0, point: Vec3::ZERO, by_explosion };
            let draw = if by_explosion { ModuleHitDraw::Misses } else { ModuleHitDraw::Damages };
            assert_eq!(modules.draw_hit(&module_hit, modules.hit_chance(&module_hit), 0.5), draw);
        }

    }

    /// An engine damaged has half its power, destroyed it stops its vehicle; a damaged rack makes the reload twice as
    /// long. A shell that doesn't damage one of them stops there.
    #[test]
    fn engine_and_ammo_bay() {

        let mut modules = modules(track().def, None);
        let own_modifiers = VehicleModifiers::new(chieftain_mobility(), chieftain_aiming());
        module_mut(&mut modules, VehicleModuleKind::Engine).damage(100.0, 0.0);
        module_mut(&mut modules, VehicleModuleKind::AmmoBay).damage(100.0, 0.0);

        let mut modifiers = own_modifiers.clone();
        modules.modify(&mut modifiers);
        assert_eq!(modifiers.mobility_def.engine_power, own_modifiers.mobility_def.engine_power * 0.5);
        assert_eq!(modifiers.reload_factor, 2.0);
        assert!(!modules.stops_vehicle());

        let engine = module_mut(&mut modules, VehicleModuleKind::Engine);
        engine.damage(400.0, 0.0);
        engine.def.hit_chance = 0.0;
        engine.def.stops_shell = true;
        assert!(modules.stops_vehicle());

        for (by_explosion, draw) in [(false, ModuleHitDraw::Stops), (true, ModuleHitDraw::Misses)] {
            let module_hit = ModuleHit { kind: VehicleModuleKind::Engine, damage: 1.0, point: Vec3::ZERO, by_explosion };
            assert_eq!(modules.draw_hit(&module_hit, modules.hit_chance(&module_hit), 0.5), draw);
        }

    }

    /// A turret turns half as fast on a damaged ring and not at all on a destroyed one, then half as fast again once the
    /// crew repaired it, its gun pitching as fast all along.
    #[test]
    fn turret_ring() {

        let mut modules = modules(track().def, None);
        let own_modifiers = VehicleModifiers::new(chieftain_mobility(), chieftain_aiming());
        let own_speed = own_modifiers.aiming_def.turret_rotation_speed;

        for (damage, speed_factor) in [(0.0, 1.0), (100.0, 0.5), (400.0, 0.0)] {
            module_mut(&mut modules, VehicleModuleKind::TurretRotator).damage(damage, 0.0);
            let mut modifiers = own_modifiers.clone();
            modules.modify(&mut modifiers);
            assert_eq!(modifiers.aiming_def.turret_rotation_speed, own_speed * speed_factor);
            assert_eq!(modifiers.aiming_def.gun_rotation_speed, own_modifiers.aiming_def.gun_rotation_speed);
        }

        assert!(!modules.stops_vehicle());
        assert!(module_mut(&mut modules, VehicleModuleKind::TurretRotator).end_repair(12.1));
        let mut modifiers = own_modifiers.clone();
        modules.modify(&mut modifiers);
        assert_eq!(modifiers.aiming_def.turret_rotation_speed, own_speed * 0.5);

    }

    /// A radio reaches half as far damaged, and nowhere destroyed.
    #[test]
    fn radio() {
        let mut modules = modules(track().def, None);
        for (damage, range_factor) in [(0.0, 1.0), (100.0, 0.5), (400.0, 0.0)] {
            module_mut(&mut modules, VehicleModuleKind::Radio).damage(damage, 0.0);
            assert_eq!(modules.radio_range_factor(), range_factor);
        }
    }

    /// Fuel tanks burn as they are destroyed only, an engine one time out of five, if damaged enough.
    #[test]
    fn fires() {

        let modules = modules(track().def, None);
        for (kind, damage, changed, roll, burns) in [
            (VehicleModuleKind::FuelTank, 150.0, Some(ModuleState::Damaged), 0.0, false),
            (VehicleModuleKind::FuelTank, 150.0, Some(ModuleState::Destroyed), 0.9, true),
            (VehicleModuleKind::FuelTank, 150.0, None, 0.0, false),
            (VehicleModuleKind::Engine, 150.0, None, 0.19, true),
            (VehicleModuleKind::Engine, 150.0, Some(ModuleState::Destroyed), 0.2, false),
            (VehicleModuleKind::Engine, 20.0, Some(ModuleState::Damaged), 0.0, false),
            (VehicleModuleKind::AmmoBay, 150.0, Some(ModuleState::Destroyed), 0.0, false),
        ] {
            assert_eq!(modules.catches_fire(kind, damage, changed, roll), burns, "{kind:?}, {damage}, {changed:?}, {roll}");
        }

    }

    /// What these modules multiply their gun's dispersion by, of a vehicle of these modifiers.
    fn dispersion_factor(modules: &VehicleModules, own_modifiers: &VehicleModifiers) -> f32 {
        let mut modifiers = own_modifiers.clone();
        modules.modify(&mut modifiers);
        modifiers.client_dispersion_factor
    }

}
