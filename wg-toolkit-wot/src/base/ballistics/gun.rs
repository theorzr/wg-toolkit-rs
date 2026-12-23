//! A vehicle's gun as the server runs it, see [`Gun`]: its ammunition, the shell
//! loaded and the one it loads next, its magazine and bursts, and its reload, as the
//! client expects them; and where its shells go, off its aim within its dispersion, see
//! [`disperse`]. A shell fired then flies on its own, see [`Shot`].
//!
//! A gun fires two ways. Its trigger pulled, by its client or its bot,
//! [`Gun::fire`] fires its loaded shell, the first of its burst. Every tick,
//! [`Gun::fire_due`] fires what comes on its own: the rest of a burst, a dual
//! gun's volley once charged, an automatic gun's shells while its trigger is held.
//!
//! ```text
//!   loaded           fire: a shell, the first of its burst, its reload starting then
//!   in a burst       fire_due: the next shell, every burst interval
//!   after them       the magazine's interval, while it has shells left
//!   magazine empty   a whole reload, of the next shell, the magazine full again
//! ```
//!
//! Some guns have a part of their own, which changes how they fire:
//!
//! ```text
//!   dual           two barrels: fire fires the active one, in turn, and fire_due both
//!                  at once, once its volley charged
//!   auto_shoot     a trigger held: fire_due fires its magazine, a shell every interval,
//!                  several a tick for the fastest guns, each as it is due
//!   heat           each shell heats it, more dispersed; overheated, it fires nothing
//!                  until cooled down
//!   dual_accuracy  each shell leaves it more dispersed until cooled down, then
//!                  accurate until its next one
//!   auto_reload    its magazine loads one shell at a time, each shot starting the one
//!                  loading again: it fires while it holds one, never reloads whole
//!   chargeable_burst  single shells until they pierced enemies enough: then its
//!                  magazine holds its whole burst, which its next shot fires
//!   charge_shot    its loaded shot heats up, dealing more fired; held too long, it
//!                  fires nothing for a while
//!   auto_reload_surge  a charge spent cuts its magazine's shell loading short
//!   accuracy_stacks  more accurate the longer its vehicle stays slow, until it fires
//!   stationary_reload  its magazine reloads only with its turret locked, on its own
//!                  once empty, or on demand, which stops it too: it fires only idle
//!   extra_shot_clip  its magazine reloads whole once it holds one shell, which it
//!                  still fires meanwhile, its reload then longer
//!   propellant_gun  a charge building up over time: each shell deals more the higher
//!                  it is, and spends some
//!   secondary_gun  a second gun: its burst started on demand, see
//!                  Gun::activate_secondary, its shells fired as due, see
//!                  Gun::fire_secondary_due, then reloaded
//!   low_charge_shot  fire fires a low-charge shot during its reload, past its first
//!                  share and before its last seconds
//!   overheat_stacks  its loaded shot heats up while its vehicle stays slow, dealing
//!                  more, less dispersed; a shot or a shell change cools it whole
//! ```

use std::f32::consts::TAU;

use glam::Vec3;
use rand::Rng;

use crate::game::item_defs::{MagazineDef, SecondaryGunDef, ShotDef};
use crate::base::physics::{GunAim, GunDispersion};

use super::dual::{DualGun, DualGunBarrel, DualGunChargerAction, DualGunChargerStatus};
use super::auto_reload_surge::{AutoReloadSurgeRestrictions, GunAutoReloadSurge};
use super::stationary_reload::GunStationaryReload;
use super::chargeable_burst::GunChargeableBurst;
use super::overheat_stacks::GunOverheatStacks;
use super::accuracy_stacks::GunAccuracyStacks;
use super::low_charge_shot::GunLowChargeShot;
use super::extra_shot_clip::GunExtraShotClip;
use super::dual_accuracy::GunDualAccuracy;
use super::shot::{GunInstallation, Shot};
use super::propellant_gun::GunPropellant;
use super::secondary_gun::SecondaryGun;
use super::charge_shot::GunChargeShot;
use super::auto_reload::GunAutoReload;
use super::auto_shoot::AutoShootGun;
use super::heat::GunHeat;


/// How many σ of its shots' normal distribution the dispersion's radius is, stopped, see
/// [`dispersed_share`]. Our choice.
const CENTERED_SIGMAS: f32 = 2.0;

/// How early a reload counts as over, in seconds: a tenth of a tick, so that a shell
/// due every 3 ticks fires on its third even when the ticks run a hair short. Our
/// choice.
const RELOAD_TOLERANCE: f64 = 0.01;

/// The most shells an automatic gun fires in one tick, however short its interval. Our
/// choice: the fastest, the Tesák's 1200 a minute, fire 2.
const MAX_HELD_SHELLS: usize = 8;


/// A vehicle's gun, see the module's documentation.
#[derive(Debug, Clone)]
pub struct Gun {
    /// Each shell the gun fires, and how many are left of it, those in the gun included
    /// until fired.
    pub ammo: Vec<(ShotDef, u32)>,
    /// The index in `ammo` of the shell in the gun: the one it fires next, or loads
    /// while it reloads. The client knows it as `VEHICLE_SETTING.CURRENT_SHELLS`, and
    /// changes it by picking a shell twice, see [`Self::change_loaded`]. It only has none
    /// left once the gun has no shell left at all.
    loaded_shell: usize,
    /// The index in `ammo` of the shell the gun loads once its magazine is empty,
    /// `loaded_shell` itself unless the client picked another one since. The client
    /// knows it as `VEHICLE_SETTING.NEXT_SHELLS`, and changes it by picking a shell once,
    /// see [`Self::select_next`]. When there is none of it left by then, the gun loads
    /// the first shell it has some left of instead.
    next_shell: usize,
    /// How the gun's shells come beyond one per reload: its magazine and its bursts.
    magazine_def: MagazineDef,
    /// The shells of `loaded_shell` in the gun: those it fires before reloading whole,
    /// at most [`Self::magazine_size`], 1 for a gun without a magazine. Fired, they
    /// leave `ammo` too. Empty, the magazine fills again once its whole reload ends, as
    /// the client expects the shells to come.
    magazine_shells: u32,
    /// The burst going on: its shells left to fire, and the game time the next one fires
    /// at, see [`Self::fire_burst`].
    burst_shells: Option<(u32, f64)>,
    /// Whether a shell of its burst, fired on its own, started a reload since last
    /// asked, see [`Self::take_burst_reload_started`]: its client is told of a reload
    /// only as its trigger fires.
    burst_reload_started: bool,
    /// The length of a whole reload: of the magazine, for a gun with one, see
    /// [`Self::reload_time`].
    reload_time: f32,
    /// What its whole reloads take as long as, see [`Self::set_reload_factor`].
    reload_factor: f32,
    /// How long its reloads and its magazine's intervals take instead of their own, in
    /// seconds, its shells fired not counted then, see [`Self::set_forced_reload`].
    forced_reload: Option<f32>,
    /// How long changing the shell of a loaded gun takes, as a share of its whole
    /// reload; it takes a whole reload unless within 0 and 1.
    quick_change_factor: f32,
    /// The reload going on, between two shots of the magazine too.
    reload: Option<GunReload>,
    /// Its two barrels, for a dual gun, which reload on their own instead.
    dual_gun: Option<DualGun>,
    /// Its trigger, for an automatic gun, which fires its magazine while held.
    auto_shoot: Option<AutoShootGun>,
    /// Its temperature, for a gun that heats as it fires, and fires not overheated.
    heat: Option<GunHeat>,
    /// Its two accuracies, for a gun more dispersed after a shot until cooled down.
    dual_accuracy: Option<GunDualAccuracy>,
    /// Its magazine's loading, for a magazine loading one shell at a time, which never
    /// reloads whole.
    auto_reload: Option<GunAutoReload>,
    /// Its charges, for a gun firing its bursts only once charged.
    chargeable_burst: Option<GunChargeableBurst>,
    /// Its shot heating up, for a gun whose shot does.
    charge_shot: Option<GunChargeShot>,
    /// Its charges hurrying its magazine's shell loading, for a magazine whose loading
    /// is hurried on demand.
    auto_reload_surge: Option<GunAutoReloadSurge>,
    /// Its accuracy levels, for a gun more accurate the longer its vehicle stays slow.
    accuracy_stacks: Option<GunAccuracyStacks>,
    /// Its stationary reload, for a magazine reloading only with its turret locked,
    /// which never reloads whole otherwise.
    stationary_reload: Option<GunStationaryReload>,
    /// Its last shell, for a magazine reloading whole while it holds it, which it still
    /// fires meanwhile.
    extra_shot_clip: Option<GunExtraShotClip>,
    /// Its charge, for a gun whose charge builds up and boosts its shells' damage.
    propellant_gun: Option<GunPropellant>,
    /// Its secondary gun, for a gun that has one.
    secondary_gun: Option<SecondaryGun>,
    /// Its low-charge shot, for a gun firing early during its reload.
    low_charge_shot: Option<GunLowChargeShot>,
    /// Its heated shot, for a gun whose shot heats up the longer its vehicle stays slow.
    overheat_stacks: Option<GunOverheatStacks>,
    /// The id the next shell fired takes.
    next_shot_id: i32,
}

/// A reload going on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GunReload {
    /// Its length, in seconds: the magazine's interval between two of its shots. The
    /// client takes it as `baseTime`, and only takes the reload as just started, and
    /// lets the player fire again once it ends, when its time left is the same: else it
    /// holds the next shot for 2 seconds, see `__gunReloadCommandWaitEndTime`.
    pub base_time: f32,
    /// The game time it ends at.
    pub end: f64,
}

impl GunReload {

    /// Whether it is over by game time `now`, within [`RELOAD_TOLERANCE`].
    pub fn over(&self, now: f64) -> bool {
        now + RELOAD_TOLERANCE >= self.end
    }

}

impl Gun {

    // -- Made --

    /// A gun with these shells and no magazine, empty, loading nothing until its battle
    /// starts fighting, see [`Self::start_loading`], the first shell there is in it then.
    pub fn new(ammo: Vec<(ShotDef, u32)>, reload_time: f32) -> Self {

        let loaded = first_left(&ammo).unwrap_or(0);
        Self {
            ammo,
            loaded_shell: loaded,
            next_shell: loaded,
            magazine_def: MagazineDef::default(),
            magazine_shells: 0,
            burst_shells: None,
            burst_reload_started: false,
            reload_time,
            reload_factor: 1.0,
            forced_reload: None,
            quick_change_factor: 1.0,
            reload: None,
            dual_gun: None,
            auto_shoot: None,
            heat: None,
            dual_accuracy: None,
            auto_reload: None,
            chargeable_burst: None,
            charge_shot: None,
            auto_reload_surge: None,
            accuracy_stacks: None,
            stationary_reload: None,
            extra_shot_clip: None,
            propellant_gun: None,
            secondary_gun: None,
            low_charge_shot: None,
            overheat_stacks: None,
            next_shot_id: 1,
        }

    }

    /// The same gun numbering its shots from `first`: the client tells shots apart by
    /// their id alone, whoever fires them.
    pub fn with_shot_ids_from(mut self, first: i32) -> Self {
        self.next_shot_id = first;
        self
    }

    /// The same gun changing the shell it is loaded with in this share of its reload,
    /// see [`Self::change_loaded`].
    pub fn with_quick_change_factor(mut self, factor: f32) -> Self {
        self.quick_change_factor = factor;
        self
    }

    /// The same gun with this magazine and these bursts, empty, its two barrels for a
    /// dual gun, empty too, its trigger for an automatic gun, its temperature for a
    /// gun that heats, cold, its two accuracies for a gun that has them, cooled, its
    /// loading for a magazine loading one shell at a time, loading nothing, its
    /// charges for a gun firing its bursts once charged, none, its shot heating up for
    /// a gun whose shot does, idle, its surge's charges for a magazine whose loading is
    /// hurried on demand, its first ones, its accuracy levels for a gun more accurate
    /// the longer its vehicle stays slow, its initial one, its stationary reload for a
    /// magazine reloading only with its turret locked, idle, its low-charge shot for a
    /// gun firing early during its reload, empty, and its heated shot for a gun whose
    /// shot heats up the longer its vehicle stays slow, cold.
    pub fn with_magazine(mut self, magazine_def: MagazineDef) -> Self {
        self.dual_gun = magazine_def.dual_gun_def.clone().map(DualGun::new);
        self.auto_shoot = magazine_def.auto_shoot_def.clone().map(|def| AutoShootGun::new(def, magazine_def.interval));
        self.heat = magazine_def.heat_def.clone().map(GunHeat::new);
        self.dual_accuracy = magazine_def.dual_accuracy_def.clone().map(GunDualAccuracy::new);
        self.auto_reload = magazine_def.auto_reload_def.clone().map(GunAutoReload::new);
        self.chargeable_burst = magazine_def.chargeable_burst_def.clone().map(GunChargeableBurst::new);
        self.charge_shot = magazine_def.charge_shot_def.clone().map(GunChargeShot::new);
        self.auto_reload_surge = magazine_def.auto_reload_surge_def.clone().map(GunAutoReloadSurge::new);
        self.accuracy_stacks = magazine_def.accuracy_stacks_def.clone().map(GunAccuracyStacks::new);
        self.stationary_reload = magazine_def.stationary_reload_def.clone().map(GunStationaryReload::new);
        self.extra_shot_clip = magazine_def.extra_shot_clip_def.clone().map(GunExtraShotClip::new);
        self.propellant_gun = magazine_def.propellant_gun_def.clone().map(GunPropellant::new);
        self.low_charge_shot = magazine_def.low_charge_shot_def.clone().map(GunLowChargeShot::new);
        self.overheat_stacks = magazine_def.overheat_stacks_def.clone().map(GunOverheatStacks::new);
        self.magazine_def = magazine_def;
        self
    }

    /// The same gun, of this base dispersion angle, in radians, with this secondary
    /// gun, if any, loaded.
    pub fn with_secondary_gun(mut self, secondary_gun_def: Option<SecondaryGunDef>, dispersion_angle: f32) -> Self {
        self.secondary_gun = secondary_gun_def.map(|def| SecondaryGun::new(def, dispersion_angle));
        self
    }

    // -- Firing --

    /// Its trigger pulled at game time `now`, by its client or its bot: fire the loaded
    /// shell, aimed so, see [`disperse`], if the gun is loaded and has a shell left, the
    /// first of a burst, which [`Self::fire_due`] fires the rest of. Once they are
    /// fired, the gun waits for its magazine's interval while it has some left, else
    /// reloads whole with its next shell, or another one once there is none of it left.
    /// That reload starts now, the burst's other shells in it, for the client to know
    /// when it can fire again as soon as it fires; a charged burst's next shell loads in
    /// the burst's interval instead, see [`GunChargeableBurst`]. A gun whose shot heats up fires it
    /// with its level's damage, and nothing while blocked, see [`GunChargeShot`]; a gun
    /// of a stationary reload nothing unless idle, see [`GunStationaryReload`]; a
    /// magazine reloading while it holds its last shell fires it meanwhile, see
    /// [`GunExtraShotClip`]; a gun of a charge fires its shell boosted by it, unless
    /// one it boosts none of, and spends some, see [`GunPropellant`]; a gun firing early
    /// fires its shell during its reload, loaded at once, see [`GunLowChargeShot`]; a
    /// gun whose shot heats up while its vehicle stays slow fires it with its level's
    /// damage, decisive at its top level, cooling it whole, see [`GunOverheatStacks`].
    ///
    /// A dual gun fires its active barrel instead, see [`DualGun::fire`].
    pub fn fire(&mut self, now: f64, aim: &GunAim) -> Option<Shot> {
        if self.dual_gun.is_some() { self.fire_barrel(now, aim) } else { self.fire_magazine(now, aim) }
    }

    /// Fire a dual gun's active barrel, if it can, see [`DualGun::fire`]: the shell
    /// loaded, the next one once none of it is left.
    fn fire_barrel(&mut self, now: f64, aim: &GunAim) -> Option<Shot> {

        if !self.has_left(self.loaded_shell) {
            return None;
        }
        let barrel = self.dual_gun.as_mut()?.fire(now)?;

        let mut shot = self.take_shell(now, aim)?;
        shot.burst = Some(1);
        shot.barrel = barrel as u8;
        Some(shot)

    }

    /// Fire the shell loaded at game time `now`, aimed so, if any is left and the gun is
    /// not overheated: one fewer, unless its reload is forced, the gun heats, a gun of
    /// two accuracies disperses more for a while, and one of accuracy levels drops back,
    /// after this shell. A dual gun loads the
    /// next shell once none of it is left.
    fn take_shell(&mut self, now: f64, aim: &GunAim) -> Option<Shot> {

        if let Some(heat) = &mut self.heat {
            heat.settle(now);
            if !heat.fires() {
                return None;
            }
        }

        let (def, count) = self.ammo.get_mut(self.loaded_shell).filter(|(_, count)| *count > 0)?;
        if self.forced_reload.is_none() {
            *count -= 1;
        }
        let def = def.clone();
        if self.dual_gun.is_some() && !self.has_left(self.loaded_shell) {
            self.load_next();
        }

        if let Some(heat) = &mut self.heat {
            heat.fired(now);
        }
        if let Some(dual_accuracy) = &mut self.dual_accuracy {
            dual_accuracy.fired(now);
        }
        if let Some(accuracy_stacks) = &mut self.accuracy_stacks {
            accuracy_stacks.fired();
        }

        let id = self.next_shot_id;
        self.next_shot_id += 1;

        let direction = disperse(aim.velocity.normalize(), aim.dispersion, &mut rand::thread_rng());
        let velocity = direction * def.speed;
        Some(Shot::new(id, def, aim.position, velocity))

    }

    /// Fire the loaded shell of its magazine at game time `now`, aimed so, the first of
    /// a burst, its reload starting, as [`Self::fire`] does for a gun of a single barrel.
    fn fire_magazine(&mut self, now: f64, aim: &GunAim) -> Option<Shot> {

        self.settle_low_charge_shot(now);
        let fires_early = self.low_charge_shot.as_ref().is_some_and(GunLowChargeShot::fires_early);
        if fires_early && self.full_magazine() > 0 {
            self.magazine_shells = self.full_magazine();
            self.reload = None;
        }
        let fires_last = self.extra_shot_clip.as_ref().is_some_and(GunExtraShotClip::holds_last);
        if self.burst_shells.is_some() || !(self.is_loaded(now) || fires_last) || self.magazine_shells == 0 {
            return None;
        }
        if self.stationary_reload.as_ref().is_some_and(|stationary_reload| !stationary_reload.fires()) {
            return None;
        }
        if let Some(charge_shot) = &mut self.charge_shot {
            charge_shot.settle(now);
            if !charge_shot.fires() {
                return None;
            }
        }

        let burst = self.burst_size().min(self.magazine_shells);
        let mut shot = self.shoot(now, aim)?;
        shot.burst = Some(burst);
        if let Some(charge_shot) = &mut self.charge_shot {
            let damage_factor = charge_shot.damage_factor();
            shot.def.damage_near *= damage_factor;
            shot.def.damage_far *= damage_factor;
            charge_shot.fired();
        }
        if let Some(propellant) = &mut self.propellant_gun {
            propellant.settle(now);
            if !propellant.def().forbidden_shells.contains(&shot.def.compact_descr) {
                let damage_factor = propellant.damage_factor(now);
                shot.def.damage_near *= damage_factor;
                shot.def.damage_far *= damage_factor;
                propellant.fired(now);
            }
        }
        if let Some(overheat_stacks) = &mut self.overheat_stacks {
            let damage_factor = overheat_stacks.damage_factor();
            shot.def.damage_near *= damage_factor;
            shot.def.damage_far *= damage_factor;
            shot.decisive = overheat_stacks.at_max_level();
            overheat_stacks.fired(now);
        }

        // The rest of its burst to come, then the magazine's interval, or a whole reload
        // once the burst empties it. A charged burst's next shell loads in the burst's
        // interval, its reload starting once its last one is fired.
        if burst > 1 {
            let burst_interval = self.magazine_def.burst_interval;
            let burst_time = (burst - 1) as f32 * burst_interval;
            let wait = if self.magazine_shells > burst - 1 { self.interval() } else { self.reload_time() };
            self.burst_shells = Some((burst - 1, now + f64::from(burst_interval)));
            let reload_time = if self.chargeable_burst.is_some() { burst_interval } else { burst_time + wait };
            self.start_reload(now, reload_time);
        } else {
            self.after_shots(now);
        }

        Some(shot)

    }

    /// Fire a shell of the magazine at game time `now`, aimed so, without waiting or
    /// reloading: it starts flying, one fewer of a charged burst, and charging its gun's
    /// burst only if not fired by one.
    fn shoot(&mut self, now: f64, aim: &GunAim) -> Option<Shot> {

        if self.magazine_shells == 0 {
            return None;
        }

        let mut shot = self.take_shell(now, aim)?;
        self.magazine_shells -= 1;

        if let Some(chargeable_burst) = &mut self.chargeable_burst {
            shot.charges_burst = !chargeable_burst.charged();
            chargeable_burst.fired();
        }

        Some(shot)

    }

    /// After a shot or a burst at game time `now`: wait for the magazine's interval while
    /// it has some left, else reload whole with the next shell, a stationary reload's
    /// magazine starting it. A magazine loading one shell at a time starts its next one
    /// again, and its gun waits for it once empty. A magazine reloading while it holds
    /// its last shell starts its reload once it holds one, and takes longer once that
    /// one is fired, see [`Self::extra_shot_fired`].
    fn after_shots(&mut self, now: f64) {

        let extra_shot_fired = self.extra_shot_clip.is_some() && self.extra_shot_fired(now);
        if extra_shot_fired {
            // Its last shell set its reload, see `extra_shot_fired`.
        } else if self.auto_reload.is_some() {

            if self.magazine_shells == 0 {
                self.load_next();
            }
            self.load_shell(now);

            match self.auto_reload.as_ref().and_then(GunAutoReload::loading) {
                Some(loading) if self.magazine_shells == 0 => self.reload = Some(loading),
                _ => self.start_reload(now, self.interval()),
            }

        } else if self.magazine_shells > 0 {
            self.start_reload(now, self.interval());
        } else {
            self.load_next();
            match &mut self.stationary_reload {
                Some(stationary_reload) => {
                    self.reload = None;
                    stationary_reload.start();
                }
                None => self.start_reload(now, self.reload_time()),
            }
        }

    }

    /// After a shot at game time `now`, for a magazine reloading while it holds its last
    /// shell: its last shell fired during its reload, the reload takes longer, the next
    /// shell loaded; or its shot left it the last one, and more to load, its whole reload
    /// starts, that last shell firing on demand. Whether either did.
    fn extra_shot_fired(&mut self, now: f64) -> bool {

        let holding_last = self.extra_shot_clip.as_ref().is_some_and(GunExtraShotClip::holds_last);
        let starts_reload = self.magazine_shells == 1 && self.full_magazine() > 1;

        let reload_time = self.reload_time();
        let Some(extra_shot_clip) = &mut self.extra_shot_clip else { return false };

        if holding_last {
            let extra_reload_time = extra_shot_clip.extra_reload_time();
            extra_shot_clip.last_fired();
            if let Some(reload) = &mut self.reload {
                reload.base_time += extra_reload_time;
                reload.end += f64::from(extra_reload_time);
            }
            self.load_next();
            true
        } else if starts_reload {
            extra_shot_clip.hold_last();
            self.start_reload(now, reload_time);
            true
        } else {
            false
        }

    }

    /// Fire what comes on its own by game time `now`, aimed so: the rest of its burst,
    /// and, unless `locked`, a dual gun's volley once charged and an automatic gun's
    /// shells while its trigger is held. A locked gun, under water or before the battle
    /// say, only ends its burst.
    pub fn fire_due(&mut self, now: f64, aim: &GunAim, locked: bool) -> Vec<Shot> {

        let mut shots = self.fire_burst(now, aim);
        if !locked {
            shots.extend(self.fire_volley(now, aim));
            shots.extend(self.fire_held(now, aim));
        }
        shots

    }

    /// Fire the shells of the burst going on due by game time `now`, as [`Self::fire`]
    /// does, whose reload goes on. Once the burst empties the magazine, the gun loads
    /// its next shell. A charged burst's shells each load the next one in the burst's
    /// interval, its last one starting the gun's reload.
    fn fire_burst(&mut self, now: f64, aim: &GunAim) -> Vec<Shot> {

        let mut shots = Vec::new();
        while let Some((left, at)) = self.burst_shells.filter(|&(_, at)| now >= at) {

            let Some(shot) = self.shoot(now, aim) else {
                self.burst_shells = None;
                self.after_shots(now);
                self.burst_reload_started = true;
                break;
            };
            shots.push(shot);

            if left > 1 {
                self.burst_shells = Some((left - 1, at + f64::from(self.magazine_def.burst_interval)));
                if self.chargeable_burst.is_some() {
                    self.start_reload(now, self.magazine_def.burst_interval);
                    self.burst_reload_started = true;
                }
            } else if self.chargeable_burst.is_some() {
                self.burst_shells = None;
                self.after_shots(now);
                self.burst_reload_started = true;
            } else {
                self.burst_shells = None;
                if self.magazine_shells == 0 {
                    self.load_next();
                }
            }

        }

        shots

    }

    /// Fire a dual gun's volley, once charged by game time `now`, see
    /// [`DualGun::take_volley`]: a shell from each barrel, while it has some left, the
    /// first one showing both barrels firing. Both go the same way off the aim, within
    /// its dispersion, as one shot.
    fn fire_volley(&mut self, now: f64, aim: &GunAim) -> Vec<Shot> {

        if !self.dual_gun.as_mut().is_some_and(|dual_gun| dual_gun.take_volley(now)) {
            return Vec::new();
        }

        let direction = disperse(aim.velocity.normalize(), aim.dispersion, &mut rand::thread_rng());
        let dispersed = GunAim {
            velocity: direction,
            dispersion: GunDispersion::NONE,
            ..*aim
        };

        let mut shots = Vec::new();
        for barrel in [DualGunBarrel::Left, DualGunBarrel::Right] {
            let Some(mut shot) = self.take_shell(now, &dispersed) else { break };
            shot.barrel = barrel as u8;
            shots.push(shot);
        }

        if let Some(first) = shots.first_mut() {
            first.burst = Some(1);
            first.volley = true;
        }

        shots

    }

    /// Fire an automatic gun's shells due by game time `now` while its trigger is held,
    /// see [`AutoShootGun`], as [`Self::fire`] fires them: the first as soon as loaded,
    /// then one every magazine interval, each at the time it is due, several a tick for
    /// the fastest guns. Its shells are no bursts: its component shows them, not
    /// `showShooting`. Its magazine empty, or the gun overheated, it stops until its
    /// trigger is pressed again.
    fn fire_held(&mut self, now: f64, aim: &GunAim) -> Vec<Shot> {

        let mut shots = Vec::new();
        let Some(auto_shoot) = self.auto_shoot.as_mut() else { return shots };
        auto_shoot.settle(now);

        while shots.len() < MAX_HELD_SHELLS {

            let due = self.auto_shoot.as_ref().and_then(|auto_shoot| auto_shoot.next_shell(now));
            let Some(at) = due.filter(|&at| at <= now + RELOAD_TOLERANCE).map(|at| at.min(now)) else {
                break;
            };
            let Some(mut shot) = self.fire(at, aim) else { break };
            shot.burst = None;
            shots.push(shot);

            let interval = self.interval();
            let stops = self.magazine_shells == 0 || self.overheated();
            let Some(auto_shoot) = self.auto_shoot.as_mut() else { break };
            auto_shoot.fired(at, interval);
            if stops {
                auto_shoot.stop();
            }

        }
        shots

    }

    /// Start its secondary gun's burst at game time `now`, if it is loaded, see
    /// [`SecondaryGun::activate`]: its shells are then due, see
    /// [`Self::fire_secondary_due`]. Whether it started.
    pub fn activate_secondary(&mut self, now: f64) -> bool {
        self.secondary_gun.as_mut().is_some_and(|secondary_gun| secondary_gun.activate(now))
    }

    /// Fire its secondary gun's shells due by game time `now`, see
    /// [`SecondaryGun::fire_due`], along its gun aimed so, as much more dispersed as the
    /// secondary gun is, each from its barrel, starting where
    /// `barrel_start` gives for the barrel's place in the turret's frame.
    pub fn fire_secondary_due(&mut self, now: f64, aim: &GunAim, barrel_start: impl Fn(Vec3) -> Vec3) -> Vec<Shot> {

        let Some(secondary_gun) = self.secondary_gun.as_mut() else { return Vec::new() };
        let barrels = secondary_gun.fire_due(now);
        let barrel_places = &secondary_gun.def().barrels;
        let def = &secondary_gun.def().shot_def;
        let dispersion = GunDispersion {
            angle: aim.dispersion.angle * secondary_gun.dispersion_factor(),
            focus: aim.dispersion.focus,
        };

        let mut shots = Vec::new();
        for barrel in barrels {
            let id = self.next_shot_id;
            self.next_shot_id += 1;
            let direction = disperse(aim.velocity.normalize(), dispersion, &mut rand::thread_rng());
            let start = barrel_places.get(usize::from(barrel)).map_or(aim.position, |&place| barrel_start(place));
            let mut shot = Shot::new(id, def.clone(), start, direction * def.speed);
            shot.installation = GunInstallation::Secondary;
            shot.barrel = barrel;
            shots.push(shot);
        }

        shots

    }

    // -- Its parts --

    /// Its two barrels, for a dual gun.
    pub fn dual_gun(&self) -> Option<&DualGun> {
        self.dual_gun.as_ref()
    }

    /// Its two barrels, for a dual gun, to be stepped.
    pub fn dual_gun_mut(&mut self) -> Option<&mut DualGun> {
        self.dual_gun.as_mut()
    }

    /// A client asks this of its dual gun's volley at game time `now`, see
    /// [`DualGun::charge`]. What its client is told, if anything; nothing without a dual
    /// gun.
    pub fn charge_volley(&mut self, now: f64, action: DualGunChargerAction) -> Option<DualGunChargerStatus> {
        self.dual_gun.as_mut()?.charge(now, action)
    }

    /// Its trigger, for an automatic gun.
    pub fn auto_shoot(&self) -> Option<&AutoShootGun> {
        self.auto_shoot.as_ref()
    }

    /// Its trigger, for an automatic gun, to be pressed, held or let go.
    pub fn auto_shoot_mut(&mut self) -> Option<&mut AutoShootGun> {
        self.auto_shoot.as_mut()
    }

    /// Its temperature, for a gun that heats as it fires.
    pub fn heat(&self) -> Option<&GunHeat> {
        self.heat.as_ref()
    }

    /// Its temperature, for a gun that heats as it fires, to be settled.
    pub fn heat_mut(&mut self) -> Option<&mut GunHeat> {
        self.heat.as_mut()
    }

    /// Its two accuracies, for a gun that has them.
    pub fn dual_accuracy(&self) -> Option<&GunDualAccuracy> {
        self.dual_accuracy.as_ref()
    }

    /// Its two accuracies, for a gun that has them, to be settled.
    pub fn dual_accuracy_mut(&mut self) -> Option<&mut GunDualAccuracy> {
        self.dual_accuracy.as_mut()
    }

    /// Its charges, for a gun firing its bursts only once charged.
    pub fn chargeable_burst(&self) -> Option<&GunChargeableBurst> {
        self.chargeable_burst.as_ref()
    }

    /// Its charges, for a gun firing its bursts only once charged, to be told.
    pub fn chargeable_burst_mut(&mut self) -> Option<&mut GunChargeableBurst> {
        self.chargeable_burst.as_mut()
    }

    /// Its shot heating up, for a gun whose shot does.
    pub fn charge_shot(&self) -> Option<&GunChargeShot> {
        self.charge_shot.as_ref()
    }

    /// Its shot heating up, for a gun whose shot does, to be settled.
    pub fn charge_shot_mut(&mut self) -> Option<&mut GunChargeShot> {
        self.charge_shot.as_mut()
    }

    /// Start heating up its shot at game time `now`, for a gun whose shot does, if it is
    /// loaded and idle, see [`GunChargeShot::start`]. Whether it started.
    pub fn charge(&mut self, now: f64) -> bool {

        self.settle(now);
        let loaded = self.is_loaded(now) && self.magazine_shells > 0 && self.burst_shells.is_none();
        let Some(charge_shot) = &mut self.charge_shot else { return false };
        charge_shot.settle(now);
        loaded && charge_shot.start(now)

    }

    /// This shell of its pierced an enemy at game time `now`: a gun firing its bursts
    /// only once charged charges, by its single shells only, see
    /// [`GunChargeableBurst::pierced`], and its magazine, if loaded, holds its whole
    /// burst at once.
    pub fn pierced(&mut self, shot: &Shot, now: f64) {

        let burst_size = self.magazine_def.burst_size;
        let burst_charged = self.chargeable_burst
            .as_mut()
            .filter(|_| shot.charges_burst)
            .is_some_and(|chargeable_burst| chargeable_burst.pierced(burst_size));

        if burst_charged {
            self.settle(now);
            if self.burst_shells.is_none() && self.magazine_shells > 0 {
                self.magazine_shells = self.full_magazine();
            }
        }

    }

    /// Its accuracy levels, for a gun more accurate the longer its vehicle stays slow.
    pub fn accuracy_stacks(&self) -> Option<&GunAccuracyStacks> {
        self.accuracy_stacks.as_ref()
    }

    /// Its accuracy levels, for a gun more accurate the longer its vehicle stays slow, to
    /// be settled.
    pub fn accuracy_stacks_mut(&mut self) -> Option<&mut GunAccuracyStacks> {
        self.accuracy_stacks.as_mut()
    }

    /// Its heated shot, for a gun whose shot heats up the longer its vehicle stays slow.
    pub fn overheat_stacks(&self) -> Option<&GunOverheatStacks> {
        self.overheat_stacks.as_ref()
    }

    /// Its heated shot, for a gun whose shot heats up the longer its vehicle stays slow,
    /// to be settled.
    pub fn overheat_stacks_mut(&mut self) -> Option<&mut GunOverheatStacks> {
        self.overheat_stacks.as_mut()
    }

    /// Its stationary reload, for a magazine reloading only with its turret locked.
    pub fn stationary_reload(&self) -> Option<&GunStationaryReload> {
        self.stationary_reload.as_ref()
    }

    /// Its stationary reload, for a magazine reloading only with its turret locked, to
    /// be told its turret reached its angles, or asked whether it changed.
    pub fn stationary_reload_mut(&mut self) -> Option<&mut GunStationaryReload> {
        self.stationary_reload.as_mut()
    }

    /// Its charge, for a gun whose charge builds up and boosts its shells' damage.
    pub fn propellant_gun(&self) -> Option<&GunPropellant> {
        self.propellant_gun.as_ref()
    }

    /// Its charge, for a gun whose charge builds up and boosts its shells' damage, to be
    /// settled or switched.
    pub fn propellant_gun_mut(&mut self) -> Option<&mut GunPropellant> {
        self.propellant_gun.as_mut()
    }

    /// Whether the shell loaded is one its charge boosts none of, for a gun of a charge.
    pub fn propellant_forbidden(&self) -> bool {
        let loaded = self.ammo.get(self.loaded_shell).map(|(def, _)| def.compact_descr);
        self.propellant_gun.as_ref()
            .zip(loaded)
            .is_some_and(|(propellant, loaded)| propellant.def().forbidden_shells.contains(&loaded))
    }

    /// Its last shell, for a magazine reloading whole while it holds it.
    pub fn extra_shot_clip(&self) -> Option<&GunExtraShotClip> {
        self.extra_shot_clip.as_ref()
    }

    /// Its last shell, for a magazine reloading whole while it holds it, mutably.
    pub fn extra_shot_clip_mut(&mut self) -> Option<&mut GunExtraShotClip> {
        self.extra_shot_clip.as_mut()
    }

    /// Its secondary gun, if it has one.
    pub fn secondary_gun(&self) -> Option<&SecondaryGun> {
        self.secondary_gun.as_ref()
    }

    /// Its secondary gun, if it has one, to step.
    pub fn secondary_gun_mut(&mut self) -> Option<&mut SecondaryGun> {
        self.secondary_gun.as_mut()
    }

    /// Its low-charge shot, for a gun firing early during its reload.
    pub fn low_charge_shot(&self) -> Option<&GunLowChargeShot> {
        self.low_charge_shot.as_ref()
    }

    /// Its low-charge shot, for a gun firing early during its reload, to tell its
    /// clients once it changed.
    pub fn low_charge_shot_mut(&mut self) -> Option<&mut GunLowChargeShot> {
        self.low_charge_shot.as_mut()
    }

    /// Bring it to game time `now`, see [`Self::settle`], then its low-charge shot, if
    /// it has one, to where its reload is, see [`GunLowChargeShot::settle`].
    pub fn settle_low_charge_shot(&mut self, now: f64) {
        self.settle(now);
        let loaded = self.magazine_shells > 0;
        if let Some(low_charge_shot) = &mut self.low_charge_shot {
            low_charge_shot.settle(now, self.reload, loaded);
        }
    }

    /// Its surge's charges, for a magazine whose loading is hurried on demand.
    pub fn auto_reload_surge(&self) -> Option<&GunAutoReloadSurge> {
        self.auto_reload_surge.as_ref()
    }

    /// Spend a surge's charge at game time `now`, for a magazine whose loading is
    /// hurried on demand, unless restricted, see [`Self::surge_restrictions`]: its shell
    /// loading ends in the surge's time from now, the gun's reload too while its
    /// magazine is empty. Whether it was spent.
    pub fn surge(&mut self, now: f64) -> bool {

        self.settle(now);
        if !self.surge_restrictions(now).is_empty() {
            return false;
        }
        let Some(surge) = &mut self.auto_reload_surge else { return false };
        surge.spend(now);

        let time = surge.reload_time();
        let loading = GunReload { base_time: time, end: now + f64::from(time) };
        if let Some(auto_reload) = &mut self.auto_reload {
            auto_reload.load(Some(loading));
        }
        if self.magazine_shells == 0 {
            self.reload = Some(loading);
        }
        true

    }

    /// What keeps a surge from being spent at game time `now`, see
    /// [`GunAutoReloadSurge::restrictions`]:
    /// its magazine full, its shell loading ending sooner than the surge's time, or no
    /// shell left to load too. Unavailable without a surge.
    pub fn surge_restrictions(&self, now: f64) -> AutoReloadSurgeRestrictions {

        let Some(surge) = &self.auto_reload_surge else {
            return AutoReloadSurgeRestrictions::UNAVAILABLE;
        };
        let mut restrictions = surge.restrictions();

        let left = self.ammo.get(self.loaded_shell).map_or(0, |&(_, count)| count);
        match self.shell_loading() {
            None if left <= self.magazine_shells => restrictions |= AutoReloadSurgeRestrictions::NO_AMMO,
            None => restrictions |= AutoReloadSurgeRestrictions::MAGAZINE_FULL,
            Some(loading) if loading.end - now <= f64::from(surge.reload_time()) => {
                restrictions |= AutoReloadSurgeRestrictions::SHORT_RELOAD_TIME;
            }
            Some(_) => {}
        }
        restrictions

    }

    /// Whether it is overheated, for a gun that heats: it fires nothing until cooled.
    pub fn overheated(&self) -> bool {
        self.heat.as_ref().is_some_and(|heat| !heat.fires())
    }

    // -- Its shells --

    /// Load the shell of this integer descriptor once the gun fires, if it has some
    /// left: `VEHICLE_SETTING.NEXT_SHELLS`. Whether it does.
    pub fn select_next(&mut self, compact_descr: i64) -> bool {
        let Some(index) = self.shell_left(compact_descr) else { return false };
        self.next_shell = index;
        true
    }

    /// Load the shell of this integer descriptor instead of the one loaded, and after it
    /// too, if it has some left: `VEHICLE_SETTING.CURRENT_SHELLS`. The gun then reloads,
    /// in its quick change factor of a reload if it was loaded, as captured. Whether it
    /// reloads.
    ///
    /// A magazine is emptied and reloaded whole with it, quickly only when it was full,
    /// as the client predicts. Not while firing a burst.
    pub fn change_loaded(&mut self, now: f64, compact_descr: i64) -> bool {

        self.settle(now);
        if self.burst_shells.is_some() {
            return false;
        }

        let Some(index) = self.shell_left(compact_descr) else {
            return false
        };

        self.next_shell = index;
        if index == self.loaded_shell {
            return false;
        }

        // A dual gun's barrels keep their shells, the new one coming with their next
        // reloads.
        if self.dual_gun.is_some() {
            self.loaded_shell = index;
            return false;
        }

        // Quickly, only from a full magazine, loaded, with a quick change factor.
        let full = self.magazine_shells > 0 && self.magazine_shells == self.full_magazine();
        let factor = self.quick_change_factor;
        let quick = full && self.is_loaded(now) && factor > 0.0 && factor < 1.0;
        let time = if quick { self.reload_time() * factor } else { self.reload_time() };

        self.loaded_shell = index;
        self.magazine_shells = 0;
        self.start_reload(now, time);
        self.load_first_shell();
        if let Some(extra_shot_clip) = &mut self.extra_shot_clip {
            extra_shot_clip.reset();
        }
        true

    }

    /// Reload a magazine that is not full or not of the next shell, whole, with the next
    /// shell: `VEHICLE_SETTING.RELOAD_PARTIAL_CLIP`. Whether it reloads: not without a
    /// magazine, while firing a burst, or already reloading whole. A stationary reload's
    /// magazine starts it, or stops it, see [`Self::toggle_stationary_reload`]. A
    /// magazine reloading while it holds its last shell keeps it, full too, see
    /// [`Self::reload_holding_last`]: `VEHICLE_SETTING.RESET_FULL_CLIP` as well.
    pub fn reload_magazine(&mut self, now: f64) -> bool {

        self.settle(now);

        // Not without a magazine, while firing a burst, empty, or reloading whole.
        let refused = self.magazine_size() <= 1
            || self.burst_shells.is_some()
            || self.magazine_shells == 0
            || self.extra_shot_clip.as_ref().is_some_and(GunExtraShotClip::reloading);
        let other_shell = self.next_shell != self.loaded_shell;
        let full = self.magazine_shells == self.full_magazine();

        if self.stationary_reload.is_some() {
            self.toggle_stationary_reload(now)
        } else if refused {
            false
        } else if self.extra_shot_clip.is_some() && !other_shell {
            self.reload_holding_last(now)
        } else if full && !other_shell {
            false
        } else {
            self.magazine_shells = 0;
            self.load_next();
            self.start_reload(now, self.reload_time());
            self.load_first_shell();
            true
        }

    }

    /// Reload its magazine whole at game time `now`, holding its last shell, its others
    /// taken out, if it has more to load: that shell fires on demand. Whether it
    /// reloads.
    fn reload_holding_last(&mut self, now: f64) -> bool {

        if self.full_magazine() <= 1 {
            return false;
        }

        self.magazine_shells = 1;
        self.start_reload(now, self.reload_time());
        if let Some(extra_shot_clip) = &mut self.extra_shot_clip {
            extra_shot_clip.hold_last();
        }
        true

    }

    /// Stop its stationary reload going on at game time `now`, if its magazine holds a
    /// shell, else start one, idle, if its magazine is not full or not of the next shell,
    /// emptied then. Whether it stopped or started.
    fn toggle_stationary_reload(&mut self, now: f64) -> bool {

        let held = self.magazine_shells;
        let other_shell = self.next_shell != self.loaded_shell;
        let full = held >= self.full_magazine() && !other_shell;
        let Some(stationary_reload) = &mut self.stationary_reload else { return false };

        if stationary_reload.stop(now, held) {
            return true;
        }
        if !stationary_reload.fires() || full {
            return false;
        }

        stationary_reload.start();
        self.reload = None;
        if other_shell {
            self.magazine_shells = 0;
            self.load_next();
        }
        true

    }

    /// Load the next shell, or another one once there is none of it left.
    fn load_next(&mut self) {
        if !self.has_left(self.next_shell) {
            self.next_shell = first_left(&self.ammo).unwrap_or(self.next_shell);
        }
        self.loaded_shell = self.next_shell;
    }

    /// The shell loaded, and the shell it loads after.
    pub fn shells(&self) -> (Option<&ShotDef>, Option<&ShotDef>) {
        let loaded = self.ammo.get(self.loaded_shell).map(|(def, _)| def);
        let next = self.ammo.get(self.next_shell).map(|(def, _)| def);
        (loaded, next)
    }

    /// It fires its shells as these definitions have them from now on, each its own of
    /// the same compact descriptor, as a shell switcher switches them: how many are left
    /// of each, and which is loaded, stay.
    pub fn set_shot_defs(&mut self, shot_defs: &[ShotDef]) {
        for (def, _) in &mut self.ammo {
            if let Some(shot_def) = shot_defs.iter().find(|shot_def| shot_def.compact_descr == def.compact_descr) {
                *def = shot_def.clone();
            }
        }
    }

    /// Each shell, how many are left of it, and how many of them are in the magazine:
    /// none without one, as captured, and only the loaded shell's with one.
    pub fn ammo_state(&self) -> impl Iterator<Item = (&ShotDef, u32, u32)> {
        let magazine_shells = if self.has_magazine() { self.magazine_shells } else { 0 };
        self.ammo.iter()
            .enumerate()
            .map(move |(index, (def, count))| {
                let in_magazine = if index == self.loaded_shell { magazine_shells } else { 0 };
                (def, *count, in_magazine)
            })
    }

    /// Whether its magazine is empty: it reloads whole.
    pub fn magazine_empty(&self) -> bool {
        self.magazine_shells == 0
    }

    /// Whether the gun has a magazine, or fires bursts, as its client counts them from
    /// its gun's descriptor: shells come more than one per reload then, a burst fired
    /// only once charged counting too.
    pub fn has_magazine(&self) -> bool {
        self.magazine_def.size.max(self.magazine_def.burst_size) > 1
    }

    /// The index of the shell of this integer descriptor, if the gun has some left.
    fn shell_left(&self, compact_descr: i64) -> Option<usize> {
        self.ammo.iter()
            .position(|&(ref def, count)| def.compact_descr.to_int() == compact_descr && count > 0)
    }

    /// Whether the gun has some left of its shell of this index.
    fn has_left(&self, index: usize) -> bool {
        self.ammo.get(index).is_some_and(|&(_, count)| count > 0)
    }

    // -- Its reload --

    /// Start loading it, empty, at game time `now`, as its battle starts fighting: it
    /// reloads whole from then, a magazine loading one shell at a time loading its first
    /// one, a dual gun its active barrel, then its other one, see
    /// [`DualGun::start_loading`], a stationary reload's magazine starting it. A surge's
    /// charges come back from then, accuracy levels are gained, a shot heats up, and a
    /// charge builds up.
    pub fn start_loading(&mut self, now: f64) {

        if let Some(accuracy_stacks) = &mut self.accuracy_stacks {
            accuracy_stacks.start();
        }
        if let Some(overheat_stacks) = &mut self.overheat_stacks {
            overheat_stacks.start(now);
        }
        if let Some(propellant) = &mut self.propellant_gun {
            propellant.start(now);
        }
        if let Some(surge) = &mut self.auto_reload_surge {
            surge.start(now, false);
        }

        if let Some(dual_gun) = &mut self.dual_gun {
            dual_gun.start_loading(now);
        } else if let Some(stationary_reload) = &mut self.stationary_reload {
            stationary_reload.start();
        } else {
            self.start_reload(now, self.reload_time());
            self.load_first_shell();
        }

    }

    /// Load it whole at once at game time `now`, its magazine full, a dual gun both its
    /// barrels, see [`DualGun::fill`]: as its battle starts fighting with its guns
    /// loaded. A surge's charges come back from then, accuracy levels are gained, a shot
    /// heats up, and a charge builds up.
    pub fn fill(&mut self, now: f64) {
        if let Some(accuracy_stacks) = &mut self.accuracy_stacks {
            accuracy_stacks.start();
        }
        if let Some(overheat_stacks) = &mut self.overheat_stacks {
            overheat_stacks.start(now);
        }
        if let Some(propellant) = &mut self.propellant_gun {
            propellant.start(now);
        }
        self.magazine_shells = self.full_magazine();
        if let Some(dual_gun) = &mut self.dual_gun {
            dual_gun.fill();
        }
        if let Some(surge) = &mut self.auto_reload_surge {
            surge.start(now, true);
        }
    }

    /// Whether the gun got loaded by game time `now` since last asked, its magazine
    /// filled again if it reloaded whole.
    pub fn take_loaded(&mut self, now: f64) -> bool {
        self.settle(now);
        self.reload.take_if(|reload| reload.over(now)).is_some()
    }

    /// Whether a shell of its burst, fired on its own, started a reload since last
    /// asked, which its client must be told of: a charged burst's.
    pub fn take_burst_reload_started(&mut self) -> bool {
        std::mem::take(&mut self.burst_reload_started)
    }

    /// The reload going on.
    pub fn reload(&self) -> Option<GunReload> {
        self.reload
    }

    /// Whether a shell got loaded into its magazine by game time `now` since last asked,
    /// for a magazine loading one shell at a time, or a stationary reload's.
    pub fn take_shell_loaded(&mut self, now: f64) -> bool {
        self.settle(now);
        let auto_loaded = self.auto_reload.as_mut().is_some_and(GunAutoReload::take_loaded);
        let stationary_loaded = self.stationary_reload.as_mut().is_some_and(GunStationaryReload::take_shell_loaded);
        auto_loaded || stationary_loaded
    }

    /// The shell its magazine loads, for a magazine loading one shell at a time: none
    /// once full; or a stationary reload's while it reloads.
    pub fn shell_loading(&self) -> Option<GunReload> {
        match (&self.auto_reload, &self.stationary_reload) {
            (Some(auto_reload), _) => auto_reload.loading(),
            (None, Some(stationary_reload)) => stationary_reload.loading(),
            (None, None) => None,
        }
    }

    /// Whether it loads one shell at a time.
    pub fn auto_reloads(&self) -> bool {
        self.auto_reload.is_some()
    }

    /// Whether its reloads take longer than their own, its crew stunned.
    pub fn reload_slowed(&self) -> bool {
        self.reload_factor > 1.0
    }

    /// The length of a whole reload, in seconds, as long as its factor has it, unless
    /// forced: of its first shell, into an empty magazine, for a magazine loading one
    /// shell at a time.
    pub fn reload_time(&self) -> f32 {
        self.shell_time(0)
    }

    /// How long a shell takes to load into its magazine holding this many, in seconds,
    /// as long as its factor has it, unless forced: a whole reload, unless its magazine
    /// loads one shell at a time.
    fn shell_time(&self, held: u32) -> f32 {
        let time = self.auto_reload.as_ref().map_or(self.reload_time, |auto_reload| auto_reload.reload_time(held));
        self.forced_reload.unwrap_or(time * self.reload_factor)
    }

    /// The wait between two shots of its magazine, in seconds, unless forced as its
    /// reloads are.
    fn interval(&self) -> f32 {
        self.forced_reload.unwrap_or(self.magazine_def.interval)
    }

    /// Have its whole reloads from now on take as long as this factor of their own, a
    /// stunned crew's longer, the one going on as it is.
    pub fn set_reload_factor(&mut self, factor: f32) {
        self.reload_factor = factor;
        if let Some(dual_gun) = &mut self.dual_gun {
            dual_gun.set_pace(factor, self.forced_reload);
        }
    }

    /// How long its reloads and its magazine's intervals take instead of their own, in
    /// seconds, see [`Self::set_forced_reload`].
    pub fn forced_reload(&self) -> Option<f32> {
        self.forced_reload
    }

    /// Have its reloads and its magazine's intervals take this many seconds from game
    /// time `now` on, the one going on ending now, and its shells fired not counted, or
    /// as long as their own again. A burst's shells keep their interval.
    pub fn set_forced_reload(&mut self, now: f64, time: Option<f32>) {
        self.forced_reload = time;
        if let Some(dual_gun) = &mut self.dual_gun {
            dual_gun.set_pace(self.reload_factor, time);
        }
        if let Some(reload) = self.reload.as_mut().filter(|_| time.is_some()) {
            reload.end = reload.end.min(now);
        }
        if let Some(auto_reload) = self.auto_reload.as_mut().filter(|_| time.is_some()) {
            auto_reload.hurry(now);
        }
    }

    /// Fill the magazine again once its whole reload is over by game time `now`, before
    /// [`Self::take_loaded`] tells it, for the client to fire as soon as it is. A
    /// magazine loading one shell at a time takes each shell loaded by then instead,
    /// loading the next one from the time it was, a surge's hurried one ending its use,
    /// and its surge's charges come back at its magazine's pace. A stationary reload's
    /// magazine takes the shells it loaded by then, each its share of a whole reload, see
    /// [`GunStationaryReload::settle`]. A magazine reloading while it holds its last
    /// shell is full again once its reload is over, that shell fired or not.
    fn settle(&mut self, now: f64) {

        let held = self.magazine_shells;
        let full = self.full_magazine();
        let shell_time = self.reload_time() / self.magazine_size() as f32;
        let reload_over = self.is_loaded(now) && self.reload.is_some();
        if let Some(stationary_reload) = &mut self.stationary_reload {
            self.magazine_shells += stationary_reload.settle(now, held, full, shell_time);
        } else if self.auto_reload.is_some() {
            while let Some(loaded) = self.auto_reload.as_mut().and_then(|auto_reload| auto_reload.take_due(now)) {
                self.magazine_shells += 1;
                if let Some(surge) = &mut self.auto_reload_surge {
                    surge.loaded();
                }
                self.load_shell(loaded.end);
            }
            let magazine_full = self.shell_loading().is_none();
            if let Some(surge) = &mut self.auto_reload_surge {
                surge.settle(now, magazine_full);
            }
        } else if let Some(extra_shot_clip) = self.extra_shot_clip.as_mut().filter(|clip| clip.reloading()) {
            if reload_over {
                extra_shot_clip.reset();
                self.magazine_shells = full;
            }
        } else if self.magazine_shells == 0 && reload_over {
            self.magazine_shells = full;
        }

    }

    /// Have a magazine loading one shell at a time load its next one from game time `at`,
    /// as long as the shells it holds have it, unless full: no longer than its surge's
    /// time while a charge spent hurries it.
    fn load_shell(&mut self, at: f64) {

        let held = self.magazine_shells;
        let time = match self.auto_reload_surge.as_ref().filter(|surge| surge.in_use()) {
            Some(surge) => surge.reload_time().min(self.shell_time(held)),
            None => self.shell_time(held),
        };
        let full = held >= self.full_magazine();

        if let Some(auto_reload) = &mut self.auto_reload {
            let loading = GunReload { base_time: time, end: at + f64::from(time) };
            auto_reload.load(if full { None } else { Some(loading) });
        }

    }

    /// Have a magazine loading one shell at a time, emptied, load its first one as long
    /// as the gun's reload going on.
    fn load_first_shell(&mut self) {
        let reload = self.reload;
        if let Some(auto_reload) = &mut self.auto_reload {
            auto_reload.load(reload);
        }
    }

    /// Whether the gun is loaded by game time `now`.
    pub fn is_loaded(&self, now: f64) -> bool {
        self.reload.is_none_or(|reload| reload.over(now))
    }

    /// Start a reload of this many seconds at game time `now`.
    fn start_reload(&mut self, now: f64, time: f32) {
        self.reload = Some(GunReload {
            base_time: time,
            end: now + f64::from(time),
        });
    }

    /// The shells of `loaded_shell` the gun holds once reloaded whole, fewer when it has
    /// fewer left.
    fn full_magazine(&self) -> u32 {
        self.ammo.get(self.loaded_shell).map_or(0, |&(_, count)| count.min(self.magazine_size()))
    }

    /// The shells the gun holds once reloaded: its magazine's, or its burst's when it
    /// fires bursts without a magazine, as the client counts them; 1 without either.
    fn magazine_size(&self) -> u32 {
        self.magazine_def.size.max(self.burst_size()).max(1)
    }

    /// The shells it fires each time it is fired: its bursts', a single one for a gun
    /// firing them only once charged, until it is.
    fn burst_size(&self) -> u32 {
        match &self.chargeable_burst {
            Some(chargeable_burst) if !chargeable_burst.charged() => 1,
            _ => self.magazine_def.burst_size,
        }
    }

}

/// The index of the first shell of `ammo` some are left of.
fn first_left(ammo: &[(ShotDef, u32)]) -> Option<usize> {
    ammo.iter().position(|&(_, count)| count > 0)
}

/// A direction off `direction` within the dispersion's angle, as far off as
/// [`dispersed_share`] says, any way around.
fn disperse(direction: Vec3, dispersion: GunDispersion, rng: &mut impl Rng) -> Vec3 {

    // How far off, and which way around.
    let off = dispersion.angle * dispersed_share(dispersion.focus, rng);
    let around = rng.r#gen::<f32>() * TAU;

    // Turned off `direction` that far, toward that way.
    let side = direction.any_orthonormal_vector();
    let up = direction.cross(side);
    (direction * off.cos() + (side * around.cos() + up * around.sin()) * off.sin()).normalize()

}

/// How far off its centre a shot strays, as a share of the dispersion's radius `R`, by
/// its `focus`: a 2D normal distribution of σ = R / k cut at the radius, whose distance
/// is a Rayleigh's, drawn through its inverse. At full focus the radius is
/// [`CENTERED_SIGMAS`] σ; with less, σ grows, to uniform over the disc at none (the
/// limit k → 0 gives √u). k goes with √focus, so that the median share goes about
/// linearly with the focus, from 0.53 (2σ) to 0.71 (uniform).
///
/// ```text
///   k     = CENTERED_SIGMAS · √focus
///   share = √( −2 · ln(1 + u · (e^(−k²/2) − 1)) ) / k,    u uniform in [0, 1]
/// ```
fn dispersed_share(focus: f32, rng: &mut impl Rng) -> f32 {

    let u = rng.r#gen::<f32>();
    let k = CENTERED_SIGMAS * focus.clamp(0.0, 1.0).sqrt();
    if k < 1e-4 {
        return u.sqrt();
    }

    let share = (-2.0 * (u * (-k * k / 2.0).exp_m1()).ln_1p()).sqrt() / k;
    share.min(1.0)

}


#[cfg(test)]
mod tests {

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use crate::game::items::{IntCompactDescr, ItemType};
    use crate::game::item_defs::{
        AutoReloadDef, AutoShootDef, ChargeableBurstDef, DualGunDef, ExtraShotClipDef, ShellKind,
        LowChargeShotDef, StationaryReloadDef,
    };

    use super::super::stationary_reload::StationaryReloadState;
    use super::super::extra_shot_clip::ExtraShotClipState;
    use super::super::fixtures::shot;
    use super::*;

    /// An AP shell of this id.
    fn shell_of(id: u16) -> ShotDef {
        ShotDef {
            compact_descr: IntCompactDescr {
                item_type: ItemType::Shell,
                nation: 5,
                id,
            },
            ..shot(ShellKind::ArmorPiercing, 120.0, 250.0)
        }
    }

    /// A magazine of this size, of shots 2 s apart, of bursts of this size, of shots
    /// 0.5 s apart.
    fn magazine(size: u32, burst_size: u32) -> MagazineDef {
        MagazineDef {
            size,
            interval: 2.0,
            burst_size,
            burst_interval: 0.5,
            ..MagazineDef::default()
        }
    }

    /// A reload of this length, ending at this game time.
    fn reloading(base_time: f32, end: f64) -> Option<GunReload> {
        Some(GunReload {
            base_time,
            end,
        })
    }

    /// Aimed from the origin along +Z, without dispersion.
    const AIM: GunAim = GunAim {
        position: Vec3::ZERO,
        velocity: Vec3::Z,
        dispersion: GunDispersion::NONE,
    };

    /// Pull its trigger at game time `now`.
    fn fire(gun: &mut Gun, now: f64) -> Option<Shot> {
        gun.fire(now, &AIM)
    }

    /// Fire its burst on at game time `now`: its one shell due then.
    fn fire_burst(gun: &mut Gun, now: f64) -> Option<Shot> {
        let mut shots = gun.fire_due(now, &AIM, false);
        assert!(shots.len() <= 1);
        shots.pop()
    }

    /// The ids of the shell loaded and of the shell it loads after.
    fn loaded_ids(gun: &Gun) -> (u16, u16) {
        let (loaded, next) = gun.shells();
        (loaded.unwrap().compact_descr.id, next.unwrap().compact_descr.id)
    }

    /// How many of each shell are in the magazine.
    fn magazine_shells(gun: &Gun) -> Vec<u32> {
        gun.ammo_state()
            .map(|(_, _, magazine_shells)| magazine_shells)
            .collect()
    }

    /// The gun loaded whole, as its battle starts fighting with its guns loaded.
    fn filled(mut gun: Gun) -> Gun {
        gun.fill(0.0);
        gun
    }

    #[test]
    fn fires_then_reloads() {

        let mut gun = filled(Gun::new(vec![(shell_of(1), 2)], 10.0));
        let shot = fire(&mut gun, 0.0).unwrap();
        assert_eq!(shot.start_velocity, Vec3::Z * 800.0);

        assert!(fire(&mut gun, 5.0).is_none());
        assert!(!gun.take_loaded(5.0));
        assert!(gun.take_loaded(10.0));
        assert!(!gun.take_loaded(10.0));
        assert!(fire(&mut gun, 10.0).is_some());

        // Out of shells.
        assert!(fire(&mut gun, 20.0).is_none());

    }

    #[test]
    fn fires_early_during_its_reload() {

        let mut magazine_def = magazine(1, 1);
        magazine_def.low_charge_shot_def = Some(LowChargeShotDef {
            reload_time_factor: 0.5,
            almost_finished_time: 2.0,
            dispersion_factor: 1.3,
        });
        let mut gun = filled(Gun::new(vec![(shell_of(1), 10)], 20.0).with_magazine(magazine_def));
        assert!(fire(&mut gun, 0.0).is_some());

        // Its reload's first half, then a low-charge shot starting it again.
        assert!(fire(&mut gun, 9.0).is_none());
        assert!(fire(&mut gun, 10.5).is_some());
        assert_eq!(gun.reload(), reloading(20.0, 30.5));

        // Its reload's last seconds, then loaded.
        assert!(fire(&mut gun, 29.0).is_none());
        assert!(fire(&mut gun, 30.5).is_some());

    }

    #[test]
    fn loads_the_next_shell_after_firing() {

        let mut gun = filled(Gun::new(vec![(shell_of(1), 1), (shell_of(2), 5)], 10.0));
        assert!(gun.select_next(shell_of(2).compact_descr.to_int()));
        assert_eq!(loaded_ids(&gun), (1, 2));
        assert_eq!(fire(&mut gun, 0.0).unwrap().def.compact_descr.id, 1);
        assert_eq!(loaded_ids(&gun), (2, 2));

        // None of the first left to select.
        assert!(!gun.select_next(shell_of(1).compact_descr.to_int()));
        assert_eq!(loaded_ids(&gun), (2, 2));

    }

    #[test]
    fn next_shell_falls_back_once_out() {
        let mut gun = filled(Gun::new(vec![(shell_of(1), 1), (shell_of(2), 5)], 10.0));
        fire(&mut gun, 0.0).unwrap();
        assert_eq!(loaded_ids(&gun), (2, 2));
    }

    #[test]
    fn changes_the_loaded_shell_quickly_once_loaded() {

        let ammo = vec![(shell_of(1), 5), (shell_of(2), 5)];
        let mut gun = filled(Gun::new(ammo, 10.0).with_quick_change_factor(0.25));
        assert!(gun.change_loaded(0.0, shell_of(2).compact_descr.to_int()));
        assert_eq!(loaded_ids(&gun), (2, 2));
        assert_eq!(gun.reload(), reloading(2.5, 2.5));

        // Again while reloading: a whole reload.
        assert!(gun.change_loaded(1.0, shell_of(1).compact_descr.to_int()));
        assert_eq!(gun.reload(), reloading(10.0, 11.0));
        assert!(!gun.is_loaded(10.0));
        assert!(gun.take_loaded(11.0));

        // Already loaded with it.
        assert!(!gun.change_loaded(12.0, shell_of(1).compact_descr.to_int()));
        assert_eq!(gun.reload(), None);

    }

    #[test]
    fn empties_its_magazine_then_reloads_it_whole() {

        let ammo = vec![(shell_of(1), 5), (shell_of(2), 5)];
        let mut gun = filled(Gun::new(ammo, 10.0).with_magazine(magazine(3, 1)));
        assert_eq!(magazine_shells(&gun), [3, 0]);
        assert_eq!(fire(&mut gun, 0.0).unwrap().burst, Some(1));

        // The magazine's interval, as a reload of its own for the client to fire again.
        assert_eq!(gun.reload(), reloading(2.0, 2.0));
        assert!(fire(&mut gun, 1.0).is_none());
        assert!(gun.take_loaded(2.0));
        fire(&mut gun, 2.0).unwrap();

        // The next shell is only loaded with the magazine.
        assert!(gun.select_next(shell_of(2).compact_descr.to_int()));
        assert!(gun.take_loaded(4.0));
        assert_eq!(fire(&mut gun, 4.0).unwrap().def.compact_descr.id, 1);
        assert_eq!(magazine_shells(&gun), [0, 0]);
        assert_eq!(loaded_ids(&gun), (2, 2));
        assert_eq!(gun.reload(), reloading(10.0, 14.0));
        assert!(gun.take_loaded(14.0));
        assert_eq!(magazine_shells(&gun), [0, 3]);

    }

    #[test]
    fn reloads_its_magazine_with_its_turret_locked() {

        // An AS XX 40 t's: 5 shells in 33 s, 4.5 s before, 3 s after.
        let stationary_reload_def = StationaryReloadDef {
            preparing_delay: 4.5,
            finishing_delay: 3.0,
            fix_yaw: 0.0,
            fix_pitch: 0.0,
        };
        let def = MagazineDef { stationary_reload_def: Some(stationary_reload_def), ..magazine(5, 1) };
        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 33.0).with_magazine(def));
        for shot in 0..5 {
            assert!(fire(&mut gun, f64::from(shot) * 2.0).is_some());
        }

        // Emptied at 8 s, its turret turning, then fixed at 10 s: it fires nothing.
        assert_eq!(gun.stationary_reload().unwrap().state(), StationaryReloadState::FixingGun);
        assert_eq!(gun.reload(), None);
        gun.stationary_reload_mut().unwrap().gun_fixed(10.0);
        assert!(!gun.take_shell_loaded(14.5));
        assert!((gun.shell_loading().unwrap().end - 21.1).abs() < 1e-4);

        // A shell loaded at 21.1 s, stopped there: it fires from 24.2 s.
        assert!(gun.take_shell_loaded(21.2));
        assert_eq!(magazine_shells(&gun), [1]);
        assert!(gun.reload_magazine(21.2));
        assert!(fire(&mut gun, 24.0).is_none());
        assert!(fire(&mut gun, 24.2).is_some());

        // Empty again, it reloads on its own, and stops not before it holds a shell.
        assert_eq!(gun.stationary_reload().unwrap().state(), StationaryReloadState::FixingGun);
        assert!(!gun.reload_magazine(25.0));

    }

    #[test]
    fn reloads_its_magazine_holding_its_last_shell() {

        // An AMX 67's: 4 shells, 2 s apart here, reloaded in 31 s, 4.5 s longer once the
        // last one is fired during it.
        let extra_shot_clip_def = ExtraShotClipDef { extra_reload_time: 4.5 };
        let def = MagazineDef { extra_shot_clip_def: Some(extra_shot_clip_def), ..magazine(4, 1) };
        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 31.0).with_magazine(def));
        for shot in 0..3 {
            assert!(fire(&mut gun, f64::from(shot) * 2.0).is_some());
        }

        // Its third shot at 4 s starts its reload, its last shell fired at once, as its
        // client allows it.
        assert_eq!(gun.extra_shot_clip().unwrap().state(), ExtraShotClipState::HoldingLast);
        assert_eq!(gun.reload(), reloading(31.0, 35.0));
        assert!(fire(&mut gun, 4.0).is_some());

        // Fired, its reload ends 4.5 s later, full again.
        assert_eq!(gun.extra_shot_clip().unwrap().state(), ExtraShotClipState::LastFired);
        assert_eq!(gun.reload(), reloading(35.5, 39.5));
        assert!(fire(&mut gun, 39.0).is_none());
        assert!(fire(&mut gun, 39.5).is_some());
        assert_eq!(gun.extra_shot_clip().unwrap().state(), ExtraShotClipState::Idle);
        assert_eq!(magazine_shells(&gun), [3]);

        // Reset full on demand, it keeps its last shell, and is full again unfired.
        assert!(gun.reload_magazine(42.0));
        assert_eq!(magazine_shells(&gun), [1]);
        assert!(!gun.reload_magazine(43.0));
        assert!(gun.take_loaded(73.0));
        assert_eq!(magazine_shells(&gun), [4]);

    }

    #[test]
    fn loads_its_magazine_one_shell_at_a_time() {

        // A Progetto 65's: its first shell in 16 s, its last in 10 s.
        let def = MagazineDef {
            auto_reload_def: Some(AutoReloadDef { reload_times: vec![10.0, 12.0, 14.0, 16.0] }),
            ..magazine(4, 1)
        };
        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 15.4).with_magazine(def));
        assert_eq!(magazine_shells(&gun), [4]);
        assert_eq!(gun.reload_time(), 16.0);
        assert_eq!(gun.shell_loading(), None);

        // A shot, its last shell loading, the next shot the magazine's interval later.
        fire(&mut gun, 0.0).unwrap();
        assert_eq!(gun.reload(), reloading(2.0, 2.0));
        assert_eq!(gun.shell_loading(), reloading(10.0, 10.0));

        // Another one before it is loaded starts the next one loading again.
        assert!(gun.take_loaded(5.0));
        fire(&mut gun, 5.0).unwrap();
        assert_eq!(magazine_shells(&gun), [2]);
        assert_eq!(gun.shell_loading(), reloading(12.0, 17.0));

        // Loaded, the next one loads from then.
        assert!(!gun.take_shell_loaded(16.0));
        assert!(gun.take_shell_loaded(17.0));
        assert!(!gun.take_shell_loaded(17.0));
        assert_eq!(magazine_shells(&gun), [3]);
        assert_eq!(gun.shell_loading(), reloading(10.0, 27.0));

        // Emptied, the gun waits for its first shell.
        for now in [18.0, 20.0, 22.0] {
            assert!(gun.take_loaded(now));
            fire(&mut gun, now).unwrap();
        }
        assert_eq!(magazine_shells(&gun), [0]);
        assert_eq!(gun.reload(), reloading(16.0, 38.0));
        assert!(fire(&mut gun, 30.0).is_none());
        assert!(gun.take_loaded(38.0));
        assert_eq!(magazine_shells(&gun), [1]);
        assert_eq!(gun.shell_loading(), reloading(14.0, 52.0));
        assert!(fire(&mut gun, 38.0).is_some());

    }

    #[test]
    fn starts_loading_empty() {

        // Empty, loading nothing until it starts.
        let mut gun = Gun::new(vec![(shell_of(1), 20)], 10.0).with_magazine(magazine(3, 1));
        assert_eq!(magazine_shells(&gun), [0]);
        assert!(fire(&mut gun, 100.0).is_none());
        assert!(!gun.take_loaded(100.0));

        // A magazine, empty until its whole reload is over.
        gun.start_loading(105.0);
        assert!(fire(&mut gun, 110.0).is_none());
        assert!(gun.take_loaded(115.0));
        assert_eq!(magazine_shells(&gun), [3]);

        // A Progetto 65's, its first shell loading in 16 s.
        let def = MagazineDef {
            auto_reload_def: Some(AutoReloadDef { reload_times: vec![10.0, 12.0, 14.0, 16.0] }),
            ..magazine(4, 1)
        };
        let mut gun = Gun::new(vec![(shell_of(1), 20)], 15.4).with_magazine(def);
        gun.start_loading(0.0);
        assert_eq!(gun.reload(), reloading(16.0, 16.0));
        assert_eq!(gun.shell_loading(), reloading(16.0, 16.0));
        assert!(gun.take_shell_loaded(16.0) && gun.take_loaded(16.0));
        assert_eq!(magazine_shells(&gun), [1]);
        assert_eq!(gun.shell_loading(), reloading(14.0, 30.0));

    }

    #[test]
    fn fills_its_magazine_with_what_is_left() {
        let mut gun = filled(Gun::new(vec![(shell_of(1), 2)], 10.0).with_magazine(magazine(3, 1)));
        assert_eq!(magazine_shells(&gun), [2]);
        fire(&mut gun, 0.0).unwrap();
        fire(&mut gun, 2.0).unwrap();
        assert!(fire(&mut gun, 20.0).is_none());
    }

    #[test]
    fn fires_a_burst_then_waits_its_magazine_interval() {

        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 10.0).with_magazine(magazine(6, 3)));
        let first = fire(&mut gun, 0.0).unwrap();
        assert_eq!(first.burst, Some(3));

        // The burst's other shells, then the magazine's interval.
        assert_eq!(gun.reload(), reloading(3.0, 3.0));
        assert!(fire(&mut gun, 0.1).is_none());
        assert!(fire_burst(&mut gun, 0.4).is_none());
        let second = fire_burst(&mut gun, 0.5).unwrap();
        assert_eq!((second.burst, second.id), (None, first.id + 1));
        fire_burst(&mut gun, 1.0).unwrap();
        assert!(fire_burst(&mut gun, 1.5).is_none());
        assert_eq!(gun.reload(), reloading(3.0, 3.0));
        assert_eq!(magazine_shells(&gun), [3]);

        // The second burst empties the magazine.
        fire(&mut gun, 3.0).unwrap();
        fire_burst(&mut gun, 3.5).unwrap();
        fire_burst(&mut gun, 4.0).unwrap();
        assert_eq!(gun.reload(), reloading(11.0, 14.0));

    }

    #[test]
    fn holds_a_burst_without_a_magazine() {
        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 10.0).with_magazine(magazine(1, 2)));
        assert_eq!(magazine_shells(&gun), [2]);
        assert_eq!(fire(&mut gun, 0.0).unwrap().burst, Some(2));
        fire_burst(&mut gun, 0.5).unwrap();
        assert_eq!(gun.reload(), reloading(10.5, 10.5));
    }

    #[test]
    fn fires_its_burst_once_charged() {

        // A Black Rock's: bursts of 2 once 2 enemies were pierced.
        let def = MagazineDef {
            chargeable_burst_def: Some(ChargeableBurstDef {
                penetration_count: 2,
                aiming_time: 0.3,
                dispersion_movement: 0.0,
                dispersion_rotation: 0.0,
                dispersion_turret_rotation: 0.0,
            }),
            ..magazine(1, 2)
        };
        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 10.0).with_magazine(def));
        assert_eq!(magazine_shells(&gun), [1]);

        // Single shells while not charged, charging it.
        let single = fire(&mut gun, 0.0).unwrap();
        assert!(single.burst == Some(1) && single.charges_burst);
        assert_eq!(gun.reload(), reloading(10.0, 10.0));
        gun.pierced(&single, 1.0);
        gun.pierced(&single, 2.0);
        assert!(gun.chargeable_burst().unwrap().charged());

        // Charged while reloading, its magazine fills with its whole burst.
        assert!(gun.take_loaded(10.0));
        assert_eq!(magazine_shells(&gun), [2]);
        // Its burst's shells charge it no more, even landing once it is not charged. Its
        // next shell loads in the burst's interval, its last one starting its reload,
        // which its client is told of.
        let first = fire(&mut gun, 10.0).unwrap();
        assert!(first.burst == Some(2) && !first.charges_burst);
        assert_eq!(gun.reload(), reloading(0.5, 10.5));
        assert!(!gun.take_burst_reload_started());
        let last = fire_burst(&mut gun, 10.5).unwrap();
        assert!(!last.charges_burst);
        assert_eq!(gun.reload(), reloading(10.0, 20.5));
        assert!(gun.take_burst_reload_started());
        gun.pierced(&last, 11.0);
        let chargeable_burst = gun.chargeable_burst().unwrap();
        assert!(!chargeable_burst.charged() && chargeable_burst.charges() == 0);

        // Charged loaded, its magazine takes its burst's other shell at once.
        assert!(gun.take_loaded(20.5));
        gun.pierced(&single, 21.0);
        gun.pierced(&single, 21.0);
        assert_eq!(magazine_shells(&gun), [2]);

    }

    #[test]
    fn reloads_a_partial_magazine() {

        // Full, of the next shell.
        let ammo = vec![(shell_of(1), 10), (shell_of(2), 10)];
        let mut gun = filled(Gun::new(ammo.clone(), 10.0).with_magazine(magazine(3, 1)));
        assert!(!gun.reload_magazine(0.0));
        fire(&mut gun, 0.0).unwrap();
        assert!(gun.reload_magazine(1.0));
        assert_eq!(magazine_shells(&gun), [0, 0]);
        assert_eq!(gun.reload(), reloading(10.0, 11.0));

        // Already reloading whole.
        assert!(!gun.reload_magazine(2.0));

        // Before the tick tells it, the client may fire as soon as it is loaded.
        assert!(fire(&mut gun, 11.0).is_some());
        assert_eq!(magazine_shells(&gun), [2, 0]);

        // A full magazine of another shell than the next.
        let mut gun = filled(Gun::new(ammo, 10.0).with_magazine(magazine(3, 1)));
        gun.select_next(shell_of(2).compact_descr.to_int());
        assert!(gun.reload_magazine(0.0));
        assert_eq!(loaded_ids(&gun), (2, 2));

    }

    #[test]
    fn changes_shells_quickly_only_with_a_full_magazine() {

        let ammo = vec![(shell_of(1), 10), (shell_of(2), 10)];
        let gun = Gun::new(ammo, 10.0)
            .with_magazine(magazine(3, 1))
            .with_quick_change_factor(0.25);
        let mut gun = filled(gun);

        fire(&mut gun, 0.0).unwrap();
        assert!(gun.take_loaded(2.0));
        assert!(gun.change_loaded(2.0, shell_of(2).compact_descr.to_int()));
        assert_eq!(gun.reload(), reloading(10.0, 12.0));

        assert!(gun.take_loaded(12.0));
        assert_eq!(magazine_shells(&gun), [0, 3]);
        assert!(gun.change_loaded(12.0, shell_of(1).compact_descr.to_int()));
        assert_eq!(gun.reload(), reloading(2.5, 14.5));

    }

    #[test]
    fn reloads_as_forced_once_set() {

        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 10.0).with_magazine(magazine(2, 1)));
        fire(&mut gun, 0.0).unwrap();
        fire(&mut gun, 2.0).unwrap();
        assert_eq!(gun.reload(), reloading(10.0, 12.0));

        // The reload going on ends now, the next ones take the forced time, the shells
        // fired not counted.
        gun.set_forced_reload(5.0, Some(0.5));
        assert!(gun.take_loaded(5.0));
        fire(&mut gun, 5.0).unwrap();
        assert_eq!(gun.reload(), reloading(0.5, 5.5));
        assert!(fire(&mut gun, 5.4).is_none());
        fire(&mut gun, 5.5).unwrap();
        assert_eq!(gun.reload(), reloading(0.5, 6.0));
        assert!(gun.take_loaded(6.0));
        fire(&mut gun, 6.0).unwrap();
        assert_eq!(gun.ammo[0].1, 18);

        // As long as they should again, once its magazine is empty.
        gun.set_forced_reload(6.0, None);
        fire(&mut gun, 6.5).unwrap();
        assert_eq!(gun.reload(), reloading(10.0, 16.5));
        assert!(fire(&mut gun, 7.0).is_none());

    }

    #[test]
    fn forced_reloads_keep_the_burst_interval() {
        let mut gun = filled(Gun::new(vec![(shell_of(1), 20)], 10.0).with_magazine(magazine(6, 3)));
        gun.set_forced_reload(0.0, Some(0.5));
        fire(&mut gun, 0.0).unwrap();
        assert_eq!(gun.reload(), reloading(1.5, 1.5));
        assert!(fire_burst(&mut gun, 0.4).is_none());
        fire_burst(&mut gun, 0.5).unwrap();
    }

    #[test]
    fn fires_both_shells_of_a_volley_the_same_way() {

        let dual_gun = DualGunDef {
            reload_times: [10.0, 10.0],
            rate_time: 1.0,
            charge_threshold: 0.5,
            charge_time: 2.0,
            reload_lock_time: 3.0,
        };
        let magazine = MagazineDef {
            dual_gun_def: Some(dual_gun),
            ..magazine(1, 1)
        };
        let mut gun = filled(Gun::new(vec![(shell_of(1), 10)], 10.0).with_magazine(magazine));
        gun.charge_volley(0.0, DualGunChargerAction::StartImmediately);

        let wide = GunAim {
            dispersion: GunDispersion {
                angle: 0.1,
                focus: 0.0,
            },
            ..AIM
        };
        let shots = gun.fire_due(2.0, &wide, false);
        assert_eq!(shots.len(), 2);
        assert_eq!(shots[0].start_velocity, shots[1].start_velocity);

    }

    #[test]
    fn fires_each_held_shell_as_it_is_due() {

        // The Tesák's: 64 shells, 20 a second.
        let auto_shoot = AutoShootDef {
            dispersion_per_shot: 0.0625,
            max_dispersion: 10.0,
            group_size: 1,
            aiming_delay: 0.0,
        };
        let magazine = MagazineDef {
            interval: 0.05,
            auto_shoot_def: Some(auto_shoot),
            ..magazine(64, 1)
        };
        let mut gun = filled(Gun::new(vec![(shell_of(1), 100)], 17.0).with_magazine(magazine));
        gun.auto_shoot_mut().unwrap().activate(0.0);

        // Its first shell as soon as pressed, then two a tick.
        assert_eq!(gun.fire_due(0.0, &AIM, false).len(), 1);
        assert_eq!(gun.fire_due(0.1, &AIM, false).len(), 2);
        assert_eq!(gun.fire_due(0.2, &AIM, false).len(), 2);

        // Not while locked, nor once let go.
        assert!(gun.fire_due(0.3, &AIM, true).is_empty());
        gun.auto_shoot_mut().unwrap().release();
        assert!(gun.fire_due(0.4, &AIM, false).is_empty());

    }

    #[test]
    fn dispersion_stays_within_its_angle() {
        let mut rng = rand::thread_rng();
        for focus in [0.0, 0.5, 1.0] {
            let dispersion = GunDispersion {
                angle: 0.01,
                focus,
            };
            for _ in 0..1000 {
                let direction = disperse(Vec3::Z, dispersion, &mut rng);
                assert!(direction.angle_between(Vec3::Z) <= 0.01 + 1e-5);
            }
        }
    }

    #[test]
    fn dispersion_gathers_with_its_focus() {

        let mut rng = StdRng::seed_from_u64(1);

        // Uniform over the disc: half the shots within 1/√2 of the radius.
        let uniform = median_share(0.0, &mut rng);
        assert!((uniform - 0.5f32.sqrt()).abs() < 0.01, "median {uniform}");

        // Stopped, the radius is 2σ: half within 0.53 of it.
        let centred = median_share(1.0, &mut rng);
        assert!((centred - 0.532).abs() < 0.01, "median {centred}");

        // Halfway, about halfway.
        let half = median_share(0.5, &mut rng);
        assert!((half - (uniform + centred) / 2.0).abs() < 0.01, "median {half}");

    }

    /// The median of many [`dispersed_share`]s at this focus.
    fn median_share(focus: f32, rng: &mut StdRng) -> f32 {
        let mut shares = (0..20_000)
            .map(|_| dispersed_share(focus, rng))
            .collect::<Vec<_>>();
        shares.sort_by(f32::total_cmp);
        shares[shares.len() / 2]
    }

}
