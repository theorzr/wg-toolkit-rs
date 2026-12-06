//! An automatic gun's trigger and dispersion as the server runs them, see
//! [`AutoShootGun`]: it fires its magazine while its trigger is held, as the client's
//! `AutoShootController` and `AutoShootGunController` expect it.
//!
//! ```text
//!   pressed        a discrete shot: its first shell, as soon as it is loaded
//!   held 0.25 s    continuous shooting, its dispersion growing as it fires
//!   let go         or unconfirmed for 2 s, or its magazine empty: it stops, and its
//!                  dispersion falls back; let go before its first shell, once fired
//! ```

use crate::game::item_defs::AutoShootDef;


/// How long the trigger stays held after its client last confirmed it, in seconds: the
/// client's `BURST_CONFIRMATION_TIMEOUT`, four of its 0.5 s confirmations.
const CONFIRMATION_TIMEOUT: f64 = 2.0;

/// How long the trigger is held, in seconds, before the gun shoots continuously: the
/// client's `DISCRETE_SHOOTING_THRESHOLD`.
const DISCRETE_THRESHOLD: f64 = 0.25;


/// An automatic gun, see the module's documentation.
#[derive(Debug, Clone)]
pub struct AutoShootGun {
    def: AutoShootDef,
    /// Seconds between two groups of its shells, its magazine's interval.
    interval: f32,
    /// Its trigger, while held.
    trigger: Option<AutoShootTrigger>,
    /// Whether it shoots, as its clients are told.
    state: AutoShootGunState,
    /// What its shells add to its dispersion factor.
    dispersion: AutoShootDispersion,
    /// Whether its state or its dispersion changed since last told, see
    /// [`Self::take_changed`].
    changed: bool,
    /// Whether it fired a discrete shot since last told, see
    /// [`Self::take_discrete_shot`].
    discrete_shot: bool,
}

/// An automatic gun's trigger held: the game time it was pressed at, and the one it
/// lapses at unless its client confirms it again; whether the gun fired since, and
/// whether its client let it go before, see [`AutoShootGun::release`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct AutoShootTrigger {
    since: f64,
    until: f64,
    fired: bool,
    released: bool,
}

/// Whether an automatic gun shoots, as `AutoShootGunState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoShootGunState {
    None = 0,
    /// Its trigger held past the discrete threshold.
    Continuous = 1,
    /// Its trigger just pressed: one shell, unless held on.
    Discrete = 2,
}

/// What an automatic gun's shells add to its dispersion factor, as the client's
/// `AutoShootDispersionState` computes it: `factor` at game time `since`, growing by
/// `rate` a second up to `max`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoShootDispersion {
    pub factor: f32,
    pub since: f64,
    pub rate: f32,
    pub max: f32,
}

impl AutoShootDispersion {

    /// None added, up to `max`.
    fn none(max: f32) -> Self {
        Self { factor: 0.0, since: 0.0, rate: 0.0, max }
    }

    /// What it adds at game time `now`.
    pub fn at(&self, now: f64) -> f32 {
        let grown = self.factor + (now - self.since).max(0.0) as f32 * self.rate;
        grown.min(self.max)
    }

}

impl AutoShootGun {

    /// The automatic gun of this definition, firing a group every `interval` seconds,
    /// its trigger let go.
    pub fn new(def: AutoShootDef, interval: f32) -> Self {
        let dispersion = AutoShootDispersion::none(def.max_dispersion);
        Self {
            def,
            interval,
            trigger: None,
            state: AutoShootGunState::None,
            dispersion,
            changed: false,
            discrete_shot: false,
        }
    }

    // -- Its trigger --

    /// Its client holds its trigger at game time `now`: pressed, a discrete shot, or held
    /// on, for [`CONFIRMATION_TIMEOUT`] more.
    pub fn activate(&mut self, now: f64) {

        let until = now + CONFIRMATION_TIMEOUT;
        if let Some(trigger) = &mut self.trigger {
            trigger.until = until;
            return;
        }

        self.trigger = Some(AutoShootTrigger {
            since: now,
            until,
            fired: false,
            released: false,
        });
        self.state = AutoShootGunState::Discrete;
        self.changed = true;

    }

    /// Its client lets its trigger go: it stops, once it fired its first shell if it has
    /// not yet, for a tap within a tick to fire one.
    pub fn release(&mut self) {
        match &mut self.trigger {
            Some(trigger) if !trigger.fired => trigger.released = true,
            _ => self.stop(),
        }
    }

    /// Whether its trigger is held, as settled.
    pub fn held(&self) -> bool {
        self.trigger.is_some()
    }

    /// Settle it at game time `now`: its trigger lapsed, it stops; held past the
    /// discrete threshold, it shoots continuously, its dispersion growing from there by
    /// each shell's share every interval.
    pub fn settle(&mut self, now: f64) {

        let Some(trigger) = self.trigger else { return };
        if now > trigger.until {
            self.stop();
            return;
        }

        let continuous = !trigger.released && now - trigger.since >= DISCRETE_THRESHOLD;
        if self.state == AutoShootGunState::Discrete && continuous {
            self.state = AutoShootGunState::Continuous;
            self.dispersion = AutoShootDispersion {
                factor: self.dispersion.at(now),
                since: now,
                rate: self.dispersion_rate(),
                max: self.def.max_dispersion,
            };
            self.changed = true;
        }

    }

    /// How fast its dispersion grows while it shoots continuously, a second: each
    /// shell's share, a group every interval.
    fn dispersion_rate(&self) -> f32 {
        if self.interval > 0.0 {
            self.def.dispersion_per_shot * self.def.group_size as f32 / self.interval
        } else {
            0.0
        }
    }

    /// It fired a shell at game time `now`: a discrete shot adds its share to its
    /// dispersion at once, continuous ones grow it as they go. Its trigger let go
    /// before, it stops.
    pub fn fired(&mut self, now: f64) {

        let Some(trigger) = &mut self.trigger else { return };
        trigger.fired = true;
        let released = trigger.released;

        if self.state == AutoShootGunState::Discrete {
            let factor = self.dispersion.at(now) + self.def.dispersion_per_shot;
            self.dispersion = AutoShootDispersion {
                factor: factor.min(self.def.max_dispersion),
                since: now,
                rate: 0.0,
                max: self.def.max_dispersion,
            };
            self.discrete_shot = true;
            self.changed = true;
        }

        if released {
            self.stop();
        }

    }

    /// Stop shooting: its trigger let go, its dispersion back to none.
    pub fn stop(&mut self) {
        if self.trigger.take().is_some() || self.state != AutoShootGunState::None {
            self.state = AutoShootGunState::None;
            self.dispersion = AutoShootDispersion::none(self.def.max_dispersion);
            self.changed = true;
        }
    }

    // -- What its clients are told --

    /// Whether it shoots.
    pub fn state(&self) -> AutoShootGunState {
        self.state
    }

    /// What its shells add to its dispersion factor.
    pub fn dispersion(&self) -> AutoShootDispersion {
        self.dispersion
    }

    /// Whether its state or its dispersion changed since last asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Whether it fired a discrete shot since last asked.
    pub fn take_discrete_shot(&mut self) -> bool {
        std::mem::take(&mut self.discrete_shot)
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A gun firing every 0.3 s, each shell adding 0.45 to its dispersion, up to 10: the
    /// Ares 90's.
    fn ares() -> AutoShootGun {
        let def = AutoShootDef {
            dispersion_per_shot: 0.45,
            max_dispersion: 10.0,
            group_size: 1,
        };
        AutoShootGun::new(def, 0.3)
    }

    #[test]
    fn fires_a_discrete_shot_then_continuously() {

        let mut gun = ares();
        gun.activate(1.0);
        assert!(gun.held());
        assert_eq!(gun.state(), AutoShootGunState::Discrete);
        assert!(gun.take_changed());

        gun.fired(1.0);
        assert!(gun.take_discrete_shot());
        assert!((gun.dispersion().at(1.0) - 0.45).abs() < 1e-6);

        // Held past the threshold, growing by 1.5 a second.
        gun.settle(1.25);
        assert_eq!(gun.state(), AutoShootGunState::Continuous);
        gun.fired(1.3);
        assert!(!gun.take_discrete_shot());
        assert!((gun.dispersion().at(2.25) - 1.95).abs() < 1e-4);
        assert!((gun.dispersion().at(100.0) - 10.0).abs() < 1e-6);

        gun.release();
        assert!(!gun.held());
        assert_eq!(gun.state(), AutoShootGunState::None);
        assert_eq!(gun.dispersion().at(3.0), 0.0);

    }

    #[test]
    fn fires_a_tap_let_go_before_its_shell() {

        let mut gun = ares();
        gun.activate(0.0);
        gun.release();
        assert!(gun.held());

        // Not continuous, however long until it is loaded.
        gun.settle(0.5);
        assert_eq!(gun.state(), AutoShootGunState::Discrete);
        gun.fired(0.5);
        assert!(gun.take_discrete_shot());
        assert!(!gun.held());
        assert_eq!(gun.state(), AutoShootGunState::None);

    }

    #[test]
    fn stops_once_unconfirmed() {

        let mut gun = ares();
        gun.activate(0.0);
        gun.activate(1.5);
        gun.settle(3.0);
        assert!(gun.held());

        gun.settle(3.6);
        assert!(!gun.held());
        assert_eq!(gun.state(), AutoShootGunState::None);

    }

}
