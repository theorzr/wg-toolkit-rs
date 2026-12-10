//! What shells do: a gun's ammunition and reloads, a shell's flight through a map,
//! then what it does to what it meets, a vehicle's armour or the ground.
//!
//! # The big picture
//!
//! Each vehicle of a battle has a [`Gun`](gun::Gun): its shells, its magazine and
//! bursts, its reload, and, for the guns that have one, its part: a dual gun's two
//! barrels, an automatic gun's trigger, a gun's temperature, its two accuracies or a
//! magazine loading one shell at a time. A shell it fires is a [`Shot`](shot::Shot),
//! which the battle flies step by step against the vehicles as their shooters saw them,
//! until it lands; [`impact`] then says what it did.
//!
//! A gun fires two ways: its trigger pulled, once, or on its own, every tick.
//!
//! ```text
//!   client or bot                              battle tick, for every vehicle
//!   │                                          │
//!   ├─ shoot ──────────▶ Gun::fire             ├─ Gun::fire_due                  gun
//!   │  (a click)         the loaded shell,     │  ├─ the rest of a burst
//!   │                    the first of its      │  ├─ a dual gun's volley,         dual
//!   │                    burst, or a dual      │  │  once charged
//!   │                    gun's active barrel   │  └─ an automatic gun's shells,   auto_shoot
//!   │                                          │     while its trigger is held
//!   ├─ charge a volley ─▶ DualGun::charge      │
//!   ├─ hold the trigger ▶ AutoShootGun         ├─ a bot's trigger pulled, Gun::fire
//!   │                     ::activate           │
//!   │                                          ├─ each shell heats the gun        heat
//!   │                                          ├─ and disperses it more a while   dual_accuracy
//!   ▼                                          ▼
//!   the vehicle fired them, BattleVehicle::fired: seen for a while, its dispersion
//!   wider, its client told its gun; every client shown their tracers
//!                │
//!                ▼
//!   Shells::fly, then every tick Shot::fly, step by step               shot, history
//!                │
//!                ▼
//!   landed: on a vehicle, impact (pierced, stopped, off it, its damage)  impact, speed
//!           off armour or the ground, a ricochet flying on                ricochet
//! ```
//!
//! Then the battle steps each gun's part, `BattleVehicle::step_gun`: a dual gun's
//! barrels reload, an automatic gun's trigger lapses or shoots on continuously, a hot
//! gun cools, a gun of two accuracies cools down to its own, a burst charged by enemies
//! pierced aims as it has it, a surge's charges come back, accuracy levels are gained
//! while slow, a stationary reload locks its turret and goes on, a charge builds up, a
//! rocket launcher reloads, a gun firing early goes through its reload's stages, a
//! shot heats up while slow; and
//! every client is shown them, and its magazine's shells loading one at a time,
//! `BattleVehicle::show_loaded`, as the client's components expect:
//!
//! ```text
//!   dual           OwnVehicle.dualGunState and dualGunStatus
//!   auto_shoot     AutoShootGunController: stateStatus, dispersionStatus, onDiscreteShot
//!   heat           TemperatureGunController.stateStatus, OverheatGunComponent.state
//!   dual_accuracy  DualAccuracy.state
//!   auto_reload    OwnVehicle.vehicleClipReloadTime, vehicleAmmoList
//!   chargeable_burst  ChargeableBurstComponent: charges, shots, isBurstActive
//!   charge_shot    ChargeShotComponent: publicState, privateState, tryCharge
//!   auto_reload_surge  AutoreloaderSurgeController: abilityState, activate
//!   accuracy_stacks  AccuracyStacksController.abilityState
//!   stationary_reload  StationaryReloadController.status, OwnVehicle.fixAngles and
//!                  vehicleClipReloadTime
//!   extra_shot_clip  ExtraShotClipComponent.reloadState, before its reload's time
//!   propellant_gun  PropellantGunController: status, switchOvercharge
//!   secondary_gun  AuxiliaryRocketLauncherComponent: status, visualStatus,
//!                  tryActivate; SupportWeaponComponent: status, tryActivate;
//!                  SecondaryGunComponent.onDiscreteShot
//!   low_charge_shot  LowChargeShotController.stateStatus,
//!                  LowChargeShotPublicController.stateStatus, Vehicle.siegeState
//!   overheat_stacks  OverheatStacksController: gainState, curLevel,
//!                  delayTimerElapsed, timeElapsed, timeNextGain
//! ```
//!
//! The modules:
//!
//! ```text
//!   gun            its ammunition, magazine, bursts and reloads, and its dispersion
//!   dual           a dual gun's two barrels, fired in turn or in a volley
//!   auto_shoot     an automatic gun's trigger, and its dispersion growing as it fires
//!   heat           a gun heating as it fires, more dispersed, and overheating
//!   dual_accuracy  a gun more dispersed after a shot, until cooled down
//!   auto_reload    a magazine loading one shell at a time, each shot starting it again
//!   chargeable_burst  bursts fired only once charged by enemies pierced
//!   charge_shot    a shot heating up before it is fired, dealing more, blocking the gun
//!                  once held too long
//!   auto_reload_surge  a charge spent hurrying a magazine's shell loading, charges
//!                  coming back over time
//!   accuracy_stacks  a gun more accurate the longer its vehicle stays slow, until it
//!                  fires
//!   stationary_reload  a magazine reloading only with its turret locked, stopped on
//!                  demand
//!   extra_shot_clip  a magazine reloading whole once it holds one shell, which it still
//!                  fires meanwhile, its reload then longer
//!   propellant_gun  a charge building up over time, boosting each shell's damage and
//!                  spent by it, its limit lifted on demand
//!   secondary_gun  a second gun firing a burst along the first on demand, then
//!                  reloading: a rocket launcher, a support weapon
//!   low_charge_shot  a gun firing early during its reload, a low-charge shot
//!   overheat_stacks  a shot heating up while its vehicle stays slow, dealing more,
//!                  decisive at its top level, until fired
//!   shot           a shell's flight, step by step as the battle goes, until it lands
//!   history        the vehicles as they were on the last ticks, which shells fly against
//!   speed          a shell's speed, and the armour it pierces at it
//!   impact         what a shell does to a vehicle: pierced, stopped, off it, its damage
//!   ricochet       the way and the speed a shell goes off armour or the ground at
//! ```

pub mod gun;
pub mod dual;
pub mod auto_shoot;
pub mod heat;
pub mod dual_accuracy;
pub mod auto_reload;
pub mod auto_reload_surge;
pub mod accuracy_stacks;
pub mod stationary_reload;
pub mod extra_shot_clip;
pub mod propellant_gun;
pub mod secondary_gun;
pub mod low_charge_shot;
pub mod overheat_stacks;
pub mod chargeable_burst;
pub mod charge_shot;
pub mod history;
pub mod shot;
pub mod speed;
pub mod impact;
pub mod ricochet;

#[cfg(test)]
pub mod fixtures;
