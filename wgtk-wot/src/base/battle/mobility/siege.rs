//! A vehicle's siege mode, see [`Siege`], and the shell switcher or the pillbox mode some have with
//! it.

use tracing::info;

use wgtk::app::entity::{Audience, CellMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::own_vehicle::{OwnVehicle, SiegeStateStatus};
use crate::res::item_def::{PillboxSiegeDef, ShotDef, SiegeDef};
use crate::base::battle::modifier::VehicleModifiers;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::gun::Gun;
use crate::base::battle::Battle;


/// Where a vehicle is in switching its siege mode, numbered as the clients know it,
/// `VEHICLE_SIEGE_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiegeState {
    /// Out of its siege mode.
    Disabled = 0,
    /// Switching to its siege mode, or to its pillbox mode.
    SwitchingOn = 1,
    /// In its siege mode.
    Enabled = 2,
    /// Switching out of its siege mode, to its pillbox mode too, or out of its pillbox mode.
    SwitchingOff = 3,
    /// In its pillbox mode.
    PillboxEnabled = 4,
}

/// A mode a vehicle with a siege mode is in, or switches to, numbered as the clients
/// know its steady `VEHICLE_SIEGE_STATE`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiegeMode {
    /// Driving, out of its siege mode.
    Drive = 0,
    /// In its siege mode.
    Siege = 2,
    /// In its pillbox mode, see [`PillboxSiegeDef`].
    Pillbox = 4,
}

/// `SHELL_PARAMS_SWITCHER_STATE`: where a shell switcher is, its shells as its siege
/// mode has them, whose state it follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellSwitcherState {
    /// Its shells are their own, out of siege mode.
    NotCharged = 0,
    /// Its shells are calibrated, in siege mode.
    Charged = 1,
    /// It switches back to their own, switching out of siege mode.
    SwitchingOff = 2,
    /// It calibrates them, switching to siege mode.
    SwitchingOn = 3,
}

/// A vehicle's siege mode, see [`SiegeDef`], and where it is in switching it. Its vehicle's
/// components are [`ShellParamsSwitcherController`] for a shell switcher, and
/// [`PillboxSiegeComponent`] with a pillbox mode.
#[derive(Debug, Clone)]
pub struct Siege {
    /// How it moves and aims in siege mode, and how switching goes.
    def: SiegeDef,
    /// Its gun's shells out of siege mode.
    default_shot_defs: Vec<ShotDef>,
    /// The mode it is in, the one it switched from while it switches.
    mode: SiegeMode,
    /// The mode it switches to, its mode while it doesn't switch.
    next_mode: SiegeMode,
    /// How long its last switching took, in seconds.
    switch_time: f32,
    /// Whether its vehicle's engine is damaged or destroyed, which slows its switching.
    engine_damaged: bool,
    /// The game time it ends switching at.
    until: f64,
    /// Whether its vehicle moves and aims as in its siege mode, from the end of switching on to
    /// the end of switching off.
    in_effect: bool,
    /// The game time its gun last fired in siege mode at, 0 before it does: a shell
    /// switcher's last calibrated shell.
    last_siege_shot: f64,
}

impl Siege {

    /// The siege mode of this definition, out of it, its gun firing `default_shot_defs` then.
    pub fn new(def: SiegeDef, default_shot_defs: Vec<ShotDef>) -> Self {
        Self {
            def,
            default_shot_defs,
            mode: SiegeMode::Drive,
            next_mode: SiegeMode::Drive,
            switch_time: 0.0,
            engine_damaged: false,
            until: 0.0,
            in_effect: false,
            last_siege_shot: 0.0,
        }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        if self.def.shell_switcher {
            ctx.show_component::<ShellParamsSwitcherController>(vehicle, Audience::AllClients);
        }
        if self.def.pillbox_def.is_some() {
            ctx.show_component::<PillboxSiegeComponent>(vehicle, Audience::AllClients);
        }
        self.show_components(ctx, vehicle);
    }

    /// Step it, its vehicle's `gun` firing its shells: one that switches on its own, see
    /// [`AutoSiegeDef`](crate::res::item_def::AutoSiegeDef), switches on below its speed and off
    /// above its own, then its switching ends once due, see [`Self::finish_switching`].
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, gun: &mut Gun) {

        let speed = step.driven.hull.speed.abs();
        let auto_mode = self.def.auto_siege_def.as_ref().and_then(|auto_siege_def| match self.state() {
            SiegeState::Disabled if speed < auto_siege_def.on_below => Some(SiegeMode::Siege),
            SiegeState::Enabled if speed > auto_siege_def.off_above => Some(SiegeMode::Drive),
            _ => None,
        });

        if let Some(auto_mode) = auto_mode {
            self.switch_to(ctx, step, gun, auto_mode);
        }
        self.finish_switching(ctx, step, gun);

    }

    /// Its vehicle's engine is damaged or destroyed, or whole again: its next switchings take longer,
    /// or not, see [`SiegeDef::damaged_engine_factor`].
    pub fn set_engine_damaged(&mut self, damaged: bool) {
        self.engine_damaged = damaged;
    }

    /// Its client pressed its siege key, shortly or `held`: a vehicle with a pillbox mode
    /// switches from the mode it is in, as its client's hints tell, see [`Self::switch_to`]. While
    /// it switches, it finishes first, the key doing nothing.
    ///
    /// ```text
    /// from      short    held
    /// drive     siege    pillbox
    /// siege     drive    pillbox
    /// pillbox   siege    drive
    /// ```
    pub fn press_key(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, gun: &mut Gun, held: bool) {

        if self.def.pillbox_def.is_none() || self.is_switching() {
            return;
        }

        let mode = match (self.mode, held) {
            (SiegeMode::Drive, false) => SiegeMode::Siege,
            (SiegeMode::Siege, false) => SiegeMode::Drive,
            (SiegeMode::Pillbox, false) => SiegeMode::Siege,
            (SiegeMode::Pillbox, true) => SiegeMode::Drive,
            (_, true) => SiegeMode::Pillbox,
        };

        self.switch_to(ctx, step, gun, mode);

    }

    /// Have its siege mode on while its vehicle's `gun`'s next shot is a low-charge one, as
    /// `low_charged` says, for a gun firing early: its low-charge shells and dispersion.
    pub fn follow_low_charge(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, gun: &mut Gun, low_charged: bool) {
        let mode = if low_charged { SiegeMode::Siege } else { SiegeMode::Drive };
        if self.next_mode != mode {
            self.switch_to(ctx, step, gun, mode);
        }
    }

    /// Switch to the given mode, unless it switches to it already: it takes its definition's
    /// time from the mode it is in, from the one it switched to if it switched, see
    /// [`Self::switch_time_to`], its vehicle stopped meanwhile if its definition stops its
    /// engine, its `gun` at its static yaw and pitch, then moving and aiming as in its new mode,
    /// see [`Self::finish_switching`].
    pub fn switch_to(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, gun: &mut Gun, mode: SiegeMode) {

        if self.next_mode != mode {

            self.mode = self.next_mode;
            self.switch_time = self.switch_time_to(mode);
            self.next_mode = mode;
            self.until = step.now + f64::from(self.switch_time);

            if mode == SiegeMode::Drive {
                gun.set_shot_defs(&self.default_shot_defs);
            }
            step.driven.hull.engine_stopped = self.def.stop_engine;
            step.driven.turret.switching = true;
            // Out of its pillbox mode, it no longer moves and aims as in it.
            step.modifiers_changed = true;
            info!(entity_id = %step.vehicle.entity_id(), ?mode, time = self.switch_time, "Switched the siege mode");

        }

        self.show(ctx, step.vehicle, step.now);
        self.finish_switching(ctx, step, gun);

    }

    /// Once its switching ends, its vehicle moves and aims as in its new mode, its engine on
    /// again, its `gun` free, and the clients are told.
    fn finish_switching(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, gun: &mut Gun) {

        if step.now < self.until || self.mode == self.next_mode {
            return;
        }

        self.mode = self.next_mode;
        self.in_effect = self.mode != SiegeMode::Drive;
        if self.in_effect {
            gun.set_shot_defs(&self.def.shot_defs);
        }

        step.driven.hull.engine_stopped = false;
        step.driven.turret.switching = false;
        step.modifiers_changed = true;
        self.show(ctx, step.vehicle, step.now);

    }

    /// Tell the clients of its `vehicle` where it is in switching at game time `now`, its own
    /// client how long is left of it too: from its `OwnVehicle`, but with a pillbox mode, whose
    /// [`PillboxSiegeComponent`] tells it.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {

        ctx.set(vehicle, Vehicle::SIEGE_STATE, self.state() as u8);
        self.show_components(ctx, vehicle);

        if self.def.pillbox_def.is_none() && ctx.is_component_shown::<OwnVehicle>(vehicle) {
            ctx.set(vehicle, OwnVehicle::SIEGE_STATE_STATUS, Some(SiegeStateStatus {
                status: self.state() as u8,
                endTime: self.until as f32,
                timeLeft: (self.until - now).max(0.0) as f32,
            }));
        }

    }

    /// Tell the clients where its shell switcher or its pillbox mode is, if a client drives its
    /// `vehicle`.
    fn show_components(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        if ctx.is_component_shown::<ShellParamsSwitcherController>(vehicle) {
            ctx.set(vehicle, ShellParamsSwitcherController::STATUS, self.switcher_status());
            ctx.set(vehicle, ShellParamsSwitcherController::PUBLIC_STATUS, self.switcher_public_status());
        }
        if ctx.is_component_shown::<PillboxSiegeComponent>(vehicle) {
            ctx.set(vehicle, PillboxSiegeComponent::STATUS, self.pillbox_status());
            ctx.set(vehicle, PillboxSiegeComponent::PUBLIC_STATUS, self.pillbox_public_status());
        }
    }

    /// Its `vehicle` fired at game time `now`: in siege mode, the clients are told its shell
    /// switcher fired a calibrated shell.
    pub fn fired(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {

        if !self.sieged() {
            return;
        }

        self.last_siege_shot = now;
        if ctx.is_component_shown::<ShellParamsSwitcherController>(vehicle) {
            ctx.set(vehicle, ShellParamsSwitcherController::PUBLIC_STATUS, self.switcher_public_status());
        }

    }

    /// How its vehicle moves and aims as in its siege mode, while it does, nothing else changing
    /// it.
    pub fn own_modifiers(&self) -> Option<VehicleModifiers> {
        self.in_effect.then(|| VehicleModifiers::new(self.def.mobility_def.clone(), self.def.aiming_def.clone()))
    }

    /// In its pillbox mode, its vehicle moves, aims and reloads as its definition has it.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {

        let Some(pillbox_def) = self.pillbox_def() else { return };
        let mobility_def = &mut modifiers.mobility_def;
        mobility_def.speed_forward *= pillbox_def.speed_forward;
        mobility_def.speed_backward *= pillbox_def.speed_backward;
        for speed in &mut mobility_def.rotation_speed {
            *speed *= pillbox_def.rotation_speed;
        }

        let hull_aiming_def = modifiers.aiming_def.hull_aiming.as_mut();
        if let Some(hull_pitch_def) = hull_aiming_def.and_then(|hull_aiming_def| hull_aiming_def.pitch.as_mut()) {
            hull_pitch_def.speed *= pillbox_def.hull_pitch_speed;
        }

        modifiers.disperse(pillbox_def.dispersion);
        modifiers.reload_factor *= pillbox_def.reload_time;

    }

    /// Where it is in switching, as its clients know it: switching on from driving, off from its
    /// siege mode and its pillbox mode, even from one to the other.
    fn state(&self) -> SiegeState {
        if self.mode == self.next_mode {
            match self.mode {
                SiegeMode::Drive => SiegeState::Disabled,
                SiegeMode::Siege => SiegeState::Enabled,
                SiegeMode::Pillbox => SiegeState::PillboxEnabled,
            }
        } else if self.mode == SiegeMode::Drive {
            SiegeState::SwitchingOn
        } else {
            SiegeState::SwitchingOff
        }
    }

    /// Whether it is switching to another mode.
    pub fn is_switching(&self) -> bool {
        self.mode != self.next_mode
    }

    /// Whether it is in its siege mode or its pillbox mode, not switching.
    fn sieged(&self) -> bool {
        self.mode == self.next_mode && self.mode != SiegeMode::Drive
    }

    /// How long switching from its mode to the given one takes, in seconds: its pillbox
    /// mode's own times from and to it, see [`PillboxSiegeDef`], else its siege mode's, longer
    /// with its engine damaged as it starts.
    fn switch_time_to(&self, mode: SiegeMode) -> f32 {

        let pillbox_def = self.def.pillbox_def.as_ref();
        let engine_factor = if self.engine_damaged { self.def.damaged_engine_factor } else { 1.0 };

        match (self.mode, mode) {
            (SiegeMode::Drive, SiegeMode::Pillbox) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.drive_to_pillbox),
            (SiegeMode::Siege, SiegeMode::Pillbox) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.siege_to_pillbox),
            (SiegeMode::Pillbox, SiegeMode::Siege) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.pillbox_to_siege),
            (SiegeMode::Pillbox, SiegeMode::Drive) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.pillbox_to_drive),
            (_, SiegeMode::Siege) => self.def.switch_on * engine_factor,
            (_, SiegeMode::Drive) => self.def.switch_off * engine_factor,
            (SiegeMode::Pillbox, SiegeMode::Pillbox) => 0.0,
        }

    }

    /// The pillbox mode's definition, while it is in it.
    fn pillbox_def(&self) -> Option<&PillboxSiegeDef> {
        self.def.pillbox_def.as_ref().filter(|_| self.sieged() && self.mode == SiegeMode::Pillbox)
    }

    /// The mode it is in and the one it switches to, as all clients show a pillbox
    /// siege mode.
    fn pillbox_public_status(&self) -> PillboxSiegePublicStatus {
        PillboxSiegePublicStatus {
            state: self.mode as u8,
            nextState: self.next_mode as u8,
        }
    }

    /// How long its switching takes, as its own client shows a pillbox siege mode.
    fn pillbox_status(&self) -> PillboxSiegeStatus {
        if self.mode == self.next_mode {
            PillboxSiegeStatus { baseTime: -1.0, endTime: 0.0 }
        } else {
            PillboxSiegeStatus { baseTime: self.switch_time, endTime: self.until as f32 }
        }
    }

    /// Where its shell switcher is, as its clients show it: its state follows its
    /// siege mode's, ending at the game time its switching does, 0 while it doesn't
    /// switch.
    fn switcher_status(&self) -> ShellParamsSwitcherStatus {

        let (state, switching) = match self.state() {
            SiegeState::SwitchingOn => (ShellSwitcherState::SwitchingOn, true),
            SiegeState::Enabled |
            SiegeState::PillboxEnabled => (ShellSwitcherState::Charged, false),
            SiegeState::SwitchingOff => (ShellSwitcherState::SwitchingOff, true),
            SiegeState::Disabled => (ShellSwitcherState::NotCharged, false),
        };

        ShellParamsSwitcherStatus {
            state: state as u8,
            endTime: if switching { self.until as f32 } else { 0.0 },
        }

    }

    /// Whether its shells are calibrated, in siege mode, and when it last fired one, as
    /// all clients show its gun.
    fn switcher_public_status(&self) -> ShellParamsSwitcherPublicStatus {
        ShellParamsSwitcherPublicStatus {
            isActive: self.sieged(),
            lastActiveShotTimestamp: self.last_siege_shot as f32,
        }
    }

}

/// The shell switcher of a vehicle whose siege mode calibrates its shells, its gun's
/// `mechanics/shellParamsSwitcher`: its clients show where it is from it.
#[derive(Debug)]
pub enum ShellParamsSwitcherController {}

impl Component<Vehicle> for ShellParamsSwitcherController {

    const NAME: &'static str = "ShellParamsSwitcherController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATUS)
            .property(Self::PUBLIC_STATUS);
    }

}

impl ShellParamsSwitcherController {
    /// Where it is, switching or not, see [`ShellParamsSwitcherStatus`].
    pub const STATUS: Property<Self, ShellParamsSwitcherStatus> = Property::new("status");
    /// Whether its shells are calibrated, see
    /// [`ShellParamsSwitcherPublicStatus`].
    pub const PUBLIC_STATUS: Property<Self, ShellParamsSwitcherPublicStatus> = Property::new("publicStatus");
}

script_dict! {
    /// `SHELL_PARAMS_SWITCHER_STATUS`: where a shell switcher is.
    #[derive(Debug, Clone)]
    pub struct ShellParamsSwitcherStatus {
        /// A `SHELL_PARAMS_SWITCHER_STATE`, its `SHELL_PARAMS_SWITCHER_MASK` shifted
        /// left by 2 over it.
        pub state: u8,
        /// The game time its switching ends at, 0 while it doesn't switch.
        pub endTime: f32,
    }
}

script_dict! {
    /// `SHELL_PARAMS_SWITCHER_PUBLIC_STATUS`: whether a shell switcher's shells are
    /// calibrated, as every client shows its gun.
    #[derive(Debug, Clone)]
    pub struct ShellParamsSwitcherPublicStatus {
        /// Its shells are calibrated.
        pub isActive: bool,
        /// The game time it last fired a calibrated shell at, 0 before it does.
        pub lastActiveShotTimestamp: f32,
    }
}

/// The siege modes of a vehicle of `mechanics/pillboxSiegeMode`, driving, its siege
/// mode and its pillbox mode: the client binds its siege key through it, switching
/// them, and shows them from it. It holds nothing: the modes are its vehicle's [`Siege`].
#[derive(Debug)]
pub struct PillboxSiegeComponent;

impl Component<Vehicle> for PillboxSiegeComponent {

    const NAME: &'static str = "PillboxSiegeComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATUS)
            .property(Self::PUBLIC_STATUS)
            .on_entity(Self::HANDLE_SHORT_KEY_EVENT, Self::press_key)
            .on_entity(Self::HANDLE_LONG_KEY_EVENT, Self::hold_key);
    }

}

impl PillboxSiegeComponent {

    /// How long its switching takes, for its own client only.
    pub const STATUS: Property<Self, PillboxSiegeStatus> = Property::new("status");
    /// The mode it is in, and the one it switches to.
    pub const PUBLIC_STATUS: Property<Self, PillboxSiegePublicStatus> = Property::new("publicStatus");
    /// Its siege key was pressed shortly.
    pub const HANDLE_SHORT_KEY_EVENT: CellMethod<Self, ()> = Method::cell("handleShortKeyEvent");
    /// Its siege key was held.
    pub const HANDLE_LONG_KEY_EVENT: CellMethod<Self, ()> = Method::cell("handleLongKeyEvent");

    /// The client driving its vehicle pressed its siege key shortly.
    fn press_key(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command(ctx, |vehicle, ctx, step| vehicle.press_siege_key(ctx, step, false));
    }

    /// The client driving its vehicle held its siege key.
    fn hold_key(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command(ctx, |vehicle, ctx, step| vehicle.press_siege_key(ctx, step, true));
    }

}

script_dict! {
    /// `PILLBOX_SIEGE_STATUS`: how long a pillbox siege mode's switching takes.
    #[derive(Debug, Clone)]
    pub struct PillboxSiegeStatus {
        /// How long it takes in all, in seconds, -1 while it doesn't switch.
        pub baseTime: f32,
        /// The game time it ends at, 0 while it doesn't switch.
        pub endTime: f32,
    }
}

script_dict! {
    /// `PILLBOX_SIEGE_PUBLIC_STATUS`: the mode a pillbox siege mode is in, and the one
    /// it switches to, the same while it doesn't switch.
    #[derive(Debug, Clone)]
    pub struct PillboxSiegePublicStatus {
        /// The mode it is in, its `VEHICLE_SIEGE_STATE`: disabled, enabled or
        /// pillbox enabled.
        pub state: u8,
        /// The mode it switches to, as `state`.
        pub nextState: u8,
    }
}


#[cfg(test)]
mod tests {

    use crate::base::battle::physics::fixture::{chieftain_aiming, chieftain_mobility};

    use super::*;

    /// A siege mode with a pillbox mode, going from this mode to this other one.
    fn switching(mode: SiegeMode, next_mode: SiegeMode) -> Siege {
        let def = SiegeDef {
            mobility_def: chieftain_mobility(),
            aiming_def: chieftain_aiming(),
            switch_on: 2.0,
            switch_off: 1.0,
            damaged_engine_factor: 2.0,
            stop_engine: true,
            auto_siege_def: None,
            shot_defs: Vec::new(),
            shell_switcher: false,
            pillbox_def: Some(PillboxSiegeDef {
                drive_to_pillbox: 5.0,
                siege_to_pillbox: 3.0,
                pillbox_to_siege: 3.0,
                pillbox_to_drive: 4.0,
                speed_forward: 0.0,
                speed_backward: 0.0,
                rotation_speed: 0.4,
                hull_pitch_speed: 0.6,
                reload_time: 0.925,
                dispersion: 0.85,
            }),
        };
        Siege { mode, next_mode, switch_time: 3.0, until: 7.0, ..Siege::new(def, Vec::new()) }
    }

    /// A damaged engine makes switching between driving and the siege mode twice longer, as in the game's replays of a
    /// UDES 03, but not from and to the pillbox mode.
    #[test]
    fn damaged_engine() {
        for (mode, next_mode, times) in [
            (SiegeMode::Drive, SiegeMode::Siege, [2.0, 4.0]),
            (SiegeMode::Siege, SiegeMode::Drive, [1.0, 2.0]),
            (SiegeMode::Siege, SiegeMode::Pillbox, [3.0, 3.0]),
        ] {
            let mut siege = switching(mode, mode);
            let whole_time = siege.switch_time_to(next_mode);
            siege.set_engine_damaged(true);
            assert_eq!([whole_time, siege.switch_time_to(next_mode)], times, "{mode:?} to {next_mode:?}");
        }
    }

    /// The clients are told of each switch as the game's server tells them, in the replays of a
    /// Strv 107-12: off from the siege mode to the pillbox mode, not on.
    #[test]
    fn told_states() {

        for (mode, next_mode, state) in [
            (SiegeMode::Drive, SiegeMode::Drive, SiegeState::Disabled),
            (SiegeMode::Drive, SiegeMode::Siege, SiegeState::SwitchingOn),
            (SiegeMode::Drive, SiegeMode::Pillbox, SiegeState::SwitchingOn),
            (SiegeMode::Siege, SiegeMode::Siege, SiegeState::Enabled),
            (SiegeMode::Siege, SiegeMode::Drive, SiegeState::SwitchingOff),
            (SiegeMode::Siege, SiegeMode::Pillbox, SiegeState::SwitchingOff),
            (SiegeMode::Pillbox, SiegeMode::Pillbox, SiegeState::PillboxEnabled),
            (SiegeMode::Pillbox, SiegeMode::Siege, SiegeState::SwitchingOff),
            (SiegeMode::Pillbox, SiegeMode::Drive, SiegeState::SwitchingOff),
        ] {

            let siege = switching(mode, next_mode);
            assert_eq!(siege.state(), state, "{mode:?} to {next_mode:?}");
            assert_eq!(siege.is_switching(), mode != next_mode);

            let status = siege.pillbox_status();
            let expected = if mode == next_mode { [-1.0, 0.0] } else { [3.0, 7.0] };
            assert_eq!([status.baseTime, status.endTime], expected);

        }

    }

}
