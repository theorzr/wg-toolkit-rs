//! A gun of two accuracies, as the server runs it, see [`GunDualAccuracy`]: each shell
//! leaves it dispersing more, its after-shot dispersion, until it fired none for its
//! cooling delay; cooled, it disperses as its own dispersion has it, until its next
//! shell. Its clients draw its two reticles from its state, as the client's `DualAccuracy`
//! component expects it.
//!
//! ```text
//!   a shell     hot: its after-shot dispersion, ACTIVE to the clients
//!   after it    hot for its cooling delay, each shell starting it again
//!   then        cooled: its own dispersion, NOT_ACTIVE, until its next shell
//! ```

use crate::game::item_defs::DualAccuracyDef;


/// Whether a gun of two accuracies disperses more, as `DUAL_ACCURACY_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualAccuracyState {
    /// Hot, after a shot: its after-shot dispersion.
    Active = 1,
    /// Cooled: its own dispersion.
    NotActive = 2,
}

/// A gun of two accuracies, see the module's documentation.
#[derive(Debug, Clone)]
pub struct GunDualAccuracy {
    /// How much it disperses after a shot, and for how long.
    def: DualAccuracyDef,
    /// The game time it cools down at, after its last shell, while it is hot.
    hot_until: Option<f64>,
    /// Whether its state changed since its clients were last told, see
    /// [`Self::take_changed`].
    changed: bool,
}

impl GunDualAccuracy {

    /// A gun of two accuracies of this definition, cooled.
    pub fn new(def: DualAccuracyDef) -> Self {
        Self { def, hot_until: None, changed: false }
    }

    /// Whether it disperses more, hot after a shot, or not, cooled.
    pub fn state(&self) -> DualAccuracyState {
        if self.hot_until.is_some() { DualAccuracyState::Active } else { DualAccuracyState::NotActive }
    }

    /// What its gun's own dispersion, of this angle, is multiplied by: its after-shot
    /// dispersion over it while hot, 1 cooled.
    pub fn dispersion_factor(&self, dispersion_angle: f32) -> f32 {
        match self.state() {
            DualAccuracyState::Active => self.def.dispersion_angle / dispersion_angle,
            DualAccuracyState::NotActive => 1.0,
        }
    }

    /// It fired a shell at game time `now`: hot from there for its cooling delay.
    pub fn fired(&mut self, now: f64) {
        self.changed |= self.hot_until.is_none();
        self.hot_until = Some(now + f64::from(self.def.cooling_delay));
    }

    /// Settle it at game time `now`: cooled once its cooling delay since its last shell
    /// is over.
    pub fn settle(&mut self, now: f64) {
        if self.hot_until.is_some_and(|until| now >= until) {
            self.hot_until = None;
            self.changed = true;
        }
    }

    /// Whether its state changed since last asked, which its clients are to be told.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A Type 71's gun: 0.22 m at 100 m of its own, 0.38 m after a shot, for 12 s.
    fn type_71() -> GunDualAccuracy {
        GunDualAccuracy::new(DualAccuracyDef {
            dispersion_angle: (0.38f32 / 100.0).atan(),
            cooling_delay: 12.0,
        })
    }

    #[test]
    fn disperses_more_after_a_shot_until_cooled() {

        let own = (0.22f32 / 100.0).atan();
        let mut gun = type_71();
        assert_eq!(gun.state(), DualAccuracyState::NotActive);
        assert_eq!(gun.dispersion_factor(own), 1.0);

        // Hot after a shot, its dispersion the after-shot one.
        gun.fired(10.0);
        assert!(gun.take_changed() && !gun.take_changed());
        assert_eq!(gun.state(), DualAccuracyState::Active);
        assert!((own * gun.dispersion_factor(own) - (0.38f32 / 100.0).atan()).abs() < 1e-7);

        // Another shell, 9 s later, keeps it hot 12 s more.
        gun.fired(19.0);
        assert!(!gun.take_changed());
        gun.settle(30.9);
        assert_eq!(gun.state(), DualAccuracyState::Active);
        gun.settle(31.0);
        assert!(gun.take_changed());
        assert_eq!(gun.state(), DualAccuracyState::NotActive);

    }

}
