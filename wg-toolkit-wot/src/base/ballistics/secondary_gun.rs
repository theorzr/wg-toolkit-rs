//! A gun's secondary gun, as the server runs it, see [`SecondaryGun`]: its second gun
//! installation, which fires a burst of shells along its gun on demand, from its
//! barrels in turn, then reloads.
//!
//! ```text
//!   ready      loaded, fired on demand
//!   active     firing its burst, a shell each interval
//!   cooldown   reloading, until its reload time is over
//! ```

use crate::game::item_defs::SecondaryGunDef;

use super::gun::GunReload;


/// A gun's secondary gun, see the module's documentation.
#[derive(Debug, Clone)]
pub struct SecondaryGun {
    /// Its shell, its burst, its barrels, its reload and its dispersion.
    def: SecondaryGunDef,
    /// Its shells' dispersion as a share of its gun's shells': they stray as much more
    /// as its gun's do, moving or not aimed.
    dispersion_factor: f32,
    /// Its burst being fired, none unless active.
    burst: Option<SecondaryBurst>,
    /// Its reload after its last burst, none while it is loaded.
    reload: Option<GunReload>,
    /// Whether its state changed since its clients were last told, see
    /// [`Self::take_changed`].
    changed: bool,
}

/// A secondary gun's burst being fired.
#[derive(Debug, Clone, Copy)]
struct SecondaryBurst {
    /// The game time it started at, its first shell's.
    start: f64,
    /// How many of its shells were fired.
    fired: u32,
}

/// `SECONDARY_GUN_STATE`: where a secondary gun is, of those it goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SecondaryGunState {
    /// Loaded: `READY`.
    Ready = 1,
    /// Firing its burst: `ACTIVE`.
    Active = 2,
    /// Reloading: `COOLDOWN`.
    Cooldown = 3,
}

impl SecondaryGun {

    /// A secondary gun of this definition, on a gun of this base dispersion angle, in
    /// radians, loaded.
    pub fn new(def: SecondaryGunDef, gun_dispersion_angle: f32) -> Self {
        Self {
            dispersion_factor: def.dispersion_angle / gun_dispersion_angle.max(f32::EPSILON),
            def,
            burst: None,
            reload: None,
            changed: false,
        }
    }

    /// Start firing its burst at game time `now`, if it is loaded, see
    /// [`Self::settle`]: its shells are then due, see [`Self::fire_due`]. Whether it
    /// started.
    pub fn activate(&mut self, now: f64) -> bool {

        self.settle(now);
        if self.state() != SecondaryGunState::Ready {
            return false;
        }

        self.burst = Some(SecondaryBurst { start: now, fired: 0 });
        self.changed = true;
        true

    }

    /// Fire the shells of its burst due by game time `now`, a burst interval apart:
    /// which barrel fires each, in turn, by its index, the [`Shot::barrel`] of its shell.
    /// Its reload starts with its last one.
    ///
    /// [`Shot::barrel`]: super::shot::Shot::barrel
    pub fn fire_due(&mut self, now: f64) -> Vec<u8> {

        let mut barrels = Vec::new();
        let Some(burst) = &mut self.burst else { return barrels };
        let interval = f64::from(self.def.burst_interval);
        let barrel_count = self.def.barrels.len().max(1) as u32;

        while burst.fired < self.def.burst {
            let at = burst.start + f64::from(burst.fired) * interval;
            if at > now {
                break;
            }
            barrels.push((burst.fired % barrel_count) as u8);
            burst.fired += 1;
        }

        if burst.fired >= self.def.burst {
            let last = burst.start + f64::from(self.def.burst - 1) * interval;
            self.burst = None;
            self.reload = Some(GunReload {
                base_time: self.def.reload_time,
                end: last + f64::from(self.def.reload_time),
            });
            self.changed = true;
        }

        barrels

    }

    /// Bring it to game time `now`: loaded once its reload is over.
    pub fn settle(&mut self, now: f64) {
        if self.reload.is_some_and(|reload| reload.over(now)) {
            self.reload = None;
            self.changed = true;
        }
    }

    /// Its shell, its burst, its barrels, its reload and its dispersion.
    pub fn def(&self) -> &SecondaryGunDef {
        &self.def
    }

    /// Its shells' dispersion as a share of its gun's shells'.
    pub fn dispersion_factor(&self) -> f32 {
        self.dispersion_factor
    }

    /// Where it is.
    pub fn state(&self) -> SecondaryGunState {
        if self.burst.is_some() {
            SecondaryGunState::Active
        } else if self.reload.is_some() {
            SecondaryGunState::Cooldown
        } else {
            SecondaryGunState::Ready
        }
    }

    /// Its reload going on, if any.
    pub fn reload(&self) -> Option<GunReload> {
        self.reload
    }

    /// Its burst going on, if any, as a reload of its length, from its first shell to
    /// its last.
    pub fn burst(&self) -> Option<GunReload> {
        let burst = self.burst?;
        let length = self.def.burst_interval * self.def.burst.saturating_sub(1) as f32;
        Some(GunReload {
            base_time: length,
            end: burst.start + f64::from(length),
        })
    }

    /// Whether its state changed since this was last called.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

}

#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::game::item_defs::{SecondaryGunKind, ShellKind};

    use super::super::fixtures::shot;
    use super::*;

    /// A secondary gun of `burst` shells 0.5 s apart from two barrels, reloading in
    /// 60 s.
    fn secondary_gun(burst: u32) -> SecondaryGun {
        let def = SecondaryGunDef {
            kind: SecondaryGunKind::SupportWeapon,
            shot_def: shot(ShellKind::HighExplosive, 81.4, 80.0),
            reload_time: 60.0,
            dispersion_angle: 0.0015,
            burst,
            burst_interval: 0.5,
            barrels: vec![Vec3::new(-0.35, 0.6, 1.8), Vec3::new(0.35, 0.6, 1.8)],
            prefab: None,
        };
        SecondaryGun::new(def, 0.0036)
    }

    #[test]
    fn fires_one_shell_then_reloads() {

        let mut secondary_gun = secondary_gun(1);
        assert!(secondary_gun.activate(10.0));
        assert_eq!(secondary_gun.fire_due(10.0), [0]);
        assert!(secondary_gun.take_changed());
        assert_eq!(secondary_gun.state(), SecondaryGunState::Cooldown);

        assert!(!secondary_gun.activate(69.0));
        assert!(!secondary_gun.take_changed());

        secondary_gun.settle(70.0);
        assert!(secondary_gun.take_changed());
        assert_eq!(secondary_gun.state(), SecondaryGunState::Ready);
        assert!(secondary_gun.activate(70.0));

    }

    #[test]
    fn fires_its_burst_from_its_barrels_in_turn() {

        let mut secondary_gun = secondary_gun(2);
        assert!(secondary_gun.activate(10.0));
        assert_eq!(secondary_gun.fire_due(10.0), [0]);
        assert_eq!(secondary_gun.state(), SecondaryGunState::Active);
        assert_eq!(secondary_gun.burst().unwrap().end, 10.5);
        assert!(secondary_gun.fire_due(10.3).is_empty());
        assert!(!secondary_gun.activate(10.4));

        assert_eq!(secondary_gun.fire_due(10.6), [1]);
        assert_eq!(secondary_gun.state(), SecondaryGunState::Cooldown);
        assert_eq!(secondary_gun.reload().unwrap().end, 70.5);

    }

}
