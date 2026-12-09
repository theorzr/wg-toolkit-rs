//! A gun's coaxial rocket launcher, as the server runs it, see [`GunRocketLauncher`]: its
//! second gun installation, which fires a rocket along its gun on demand, then reloads.
//!
//! ```text
//!   ready      its rocket loaded, launched on demand
//!   cooldown   reloading, until its reload time is over
//! ```

use crate::game::item_defs::RocketLauncherDef;

use super::gun::GunReload;


/// A gun's coaxial rocket launcher, see the module's documentation.
#[derive(Debug, Clone)]
pub struct GunRocketLauncher {
    /// Its rocket, its reload and its dispersion.
    def: RocketLauncherDef,
    /// Its rockets' dispersion as a share of its gun's shells': they stray as much
    /// more as its gun's do, moving or not aimed.
    dispersion_factor: f32,
    /// Its reload after its last rocket, none while it holds one.
    reload: Option<GunReload>,
    /// Whether its state changed since its clients were last told, see
    /// [`Self::take_changed`].
    changed: bool,
}

/// `SECONDARY_GUN_STATE`: where a secondary gun is, of those a rocket launcher goes
/// through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RocketLauncherState {
    /// Its rocket loaded: `READY`.
    Ready = 1,
    /// Reloading: `COOLDOWN`.
    Cooldown = 3,
}

impl GunRocketLauncher {

    /// A rocket launcher of this definition, on a gun of this base dispersion angle, in
    /// radians, its rocket loaded.
    pub fn new(def: RocketLauncherDef, gun_dispersion_angle: f32) -> Self {
        Self {
            dispersion_factor: def.dispersion_angle / gun_dispersion_angle.max(f32::EPSILON),
            def,
            reload: None,
            changed: false,
        }
    }

    /// Launch its rocket at game time `now`, if it holds one, see [`Self::settle`]: its
    /// reload starts. Whether it launched it.
    pub fn launch(&mut self, now: f64) -> bool {

        self.settle(now);
        if self.reload.is_some() {
            return false;
        }

        self.reload = Some(GunReload {
            base_time: self.def.reload_time,
            end: now + f64::from(self.def.reload_time),
        });
        self.changed = true;
        true

    }

    /// Bring it to game time `now`: its rocket loaded once its reload is over.
    pub fn settle(&mut self, now: f64) {
        if self.reload.is_some_and(|reload| reload.over(now)) {
            self.reload = None;
            self.changed = true;
        }
    }

    /// Its rocket, its reload and its dispersion.
    pub fn def(&self) -> &RocketLauncherDef {
        &self.def
    }

    /// Its rockets' dispersion as a share of its gun's shells'.
    pub fn dispersion_factor(&self) -> f32 {
        self.dispersion_factor
    }

    /// Where it is.
    pub fn state(&self) -> RocketLauncherState {
        if self.reload.is_some() { RocketLauncherState::Cooldown } else { RocketLauncherState::Ready }
    }

    /// Its reload going on, if any.
    pub fn reload(&self) -> Option<GunReload> {
        self.reload
    }

    /// Whether its state changed since this was last called.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

}

#[cfg(test)]
mod tests {

    use crate::game::item_defs::{RocketLauncherDef, ShellKind};

    use super::super::fixtures::shot;
    use super::*;

    /// A rocket launcher reloading in 60 s.
    fn rocket_launcher() -> GunRocketLauncher {
        let def = RocketLauncherDef {
            shot_def: shot(ShellKind::HighExplosive, 120.0, 80.0),
            reload_time: 60.0,
            dispersion_angle: 0.0015,
            prefab: None,
        };
        GunRocketLauncher::new(def, 0.0036)
    }

    #[test]
    fn launches_then_reloads() {

        let mut rocket_launcher = rocket_launcher();
        assert!(rocket_launcher.launch(10.0));
        assert!(rocket_launcher.take_changed());
        assert_eq!(rocket_launcher.state(), RocketLauncherState::Cooldown);

        assert!(!rocket_launcher.launch(69.0));
        assert!(!rocket_launcher.take_changed());

        rocket_launcher.settle(70.0);
        assert!(rocket_launcher.take_changed());
        assert_eq!(rocket_launcher.state(), RocketLauncherState::Ready);
        assert!(rocket_launcher.launch(70.0));

    }

}
