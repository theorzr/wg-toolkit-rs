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
//!
//! While held, its shells come every interval of its magazine, each at the time it is
//! due, see [`AutoShootGun::next_shell`], several a tick for the fastest guns. Each one
//! is shown to its clients, see [`AutoShootGun::take_shots`].

use crate::game::item_defs::AutoShootDef;
use crate::base::TICK;


/// How long the trigger stays held after its client last confirmed it, in seconds: the
/// client's `BURST_CONFIRMATION_TIMEOUT`, four of its 0.5 s confirmations.
const CONFIRMATION_TIMEOUT: f64 = 2.0;

/// How long the trigger is held, in seconds, before the gun shoots continuously: the
/// client's `DISCRETE_SHOOTING_THRESHOLD`.
const DISCRETE_THRESHOLD: f64 = 0.25;


/// An automatic gun, see the module's documentation.
#[derive(Debug, Clone)]
pub struct AutoShootGun {
    /// How its dispersion grows, and its shells' groups.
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
    /// The shells it fired since last told, see [`Self::take_shots`].
    shots: u32,
}

/// An automatic gun's trigger, held, see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AutoShootTrigger {
    /// The game time it was pressed at.
    since: f64,
    /// The game time it lapses at, unless its client confirms it again.
    until: f64,
    /// The game time its next shell is due at, once it fired one: an interval after
    /// that one. None before its first, which is due as soon as the gun is loaded.
    next: Option<f64>,
    /// Whether its client let it go before the gun fired.
    released: bool,
}

/// Whether an automatic gun shoots, as `AutoShootGunState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoShootGunState {
    /// Its trigger let go.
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
    /// What its shells add at game time `since`.
    pub factor: f32,
    /// The game time `factor` is as of.
    pub since: f64,
    /// How much it grows by a second from there.
    pub rate: f32,
    /// The most it grows to.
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
            shots: 0,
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
            next: None,
            released: false,
        });
        self.state = AutoShootGunState::Discrete;
        self.changed = true;

    }

    /// Its client lets its trigger go: it stops, once it fired its first shell if it has
    /// not yet, for a tap within a tick to fire one.
    pub fn release(&mut self) {
        match &mut self.trigger {
            Some(trigger) if trigger.next.is_none() => trigger.released = true,
            _ => self.stop(),
        }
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

    /// The game time its next shell is due at, while its trigger is held: as soon as
    /// pressed, then an interval after the last one, a tick late at most, the shells
    /// missed further back skipped.
    pub fn next_shell(&self, now: f64) -> Option<f64> {
        let trigger = self.trigger?;
        Some(trigger.next.map_or(now, |next| next.max(now - TICK.as_secs_f64())))
    }

    /// It fired a shell at game time `now`, the next one due `interval` seconds later,
    /// its clients to be shown it whether it shoots discretely or continuously: a
    /// discrete shot adds its share to its dispersion at once, continuous ones grow it
    /// as they go. Its trigger let go before, it stops.
    pub fn fired(&mut self, now: f64, interval: f32) {

        let Some(trigger) = &mut self.trigger else { return };
        trigger.next = Some(now + f64::from(interval));
        let released = trigger.released;
        self.shots += 1;

        if self.state == AutoShootGunState::Discrete {
            let factor = self.dispersion.at(now) + self.def.dispersion_per_shot;
            self.dispersion = AutoShootDispersion {
                factor: factor.min(self.def.max_dispersion),
                since: now,
                rate: 0.0,
                max: self.def.max_dispersion,
            };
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

    /// The shells it fired since last asked: each one the client's `onDiscreteShot`,
    /// which shows its flash and sound, continuous shooting only adding its own effects
    /// around them.
    pub fn take_shots(&mut self) -> u32 {
        std::mem::take(&mut self.shots)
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
        assert!(gun.next_shell(0.0).is_some());
        assert_eq!(gun.state(), AutoShootGunState::Discrete);
        assert!(gun.take_changed());

        gun.fired(1.0, 0.3);
        assert_eq!(gun.take_shots(), 1);
        assert!((gun.dispersion().at(1.0) - 0.45).abs() < 1e-6);

        // Held past the threshold, growing by 1.5 a second.
        gun.settle(1.25);
        assert_eq!(gun.state(), AutoShootGunState::Continuous);
        gun.fired(1.3, 0.3);
        assert_eq!(gun.take_shots(), 1);
        assert!((gun.dispersion().at(2.25) - 1.95).abs() < 1e-4);
        assert!((gun.dispersion().at(100.0) - 10.0).abs() < 1e-6);

        gun.release();
        assert!(gun.next_shell(0.0).is_none());
        assert_eq!(gun.state(), AutoShootGunState::None);
        assert_eq!(gun.dispersion().at(3.0), 0.0);

    }

    #[test]
    fn fires_a_tap_let_go_before_its_shell() {

        let mut gun = ares();
        gun.activate(0.0);
        gun.release();
        assert!(gun.next_shell(0.0).is_some());

        // Not continuous, however long until it is loaded.
        gun.settle(0.5);
        assert_eq!(gun.state(), AutoShootGunState::Discrete);
        gun.fired(0.5, 0.3);
        assert_eq!(gun.take_shots(), 1);
        assert!(gun.next_shell(0.0).is_none());
        assert_eq!(gun.state(), AutoShootGunState::None);

    }

    #[test]
    fn stops_once_unconfirmed() {

        let mut gun = ares();
        gun.activate(0.0);
        gun.activate(1.5);
        gun.settle(3.0);
        assert!(gun.next_shell(0.0).is_some());

        gun.settle(3.6);
        assert!(gun.next_shell(0.0).is_none());
        assert_eq!(gun.state(), AutoShootGunState::None);

    }

}
