//! A gun firing its bursts only once charged, as the server runs it, see
//! [`GunChargeableBurst`]: single shells until they pierced enemies so many times, then
//! its next shot fires its burst. Its clients show its charges and its burst from its
//! state, as the client's `ChargeableBurstComponent` expects it.
//!
//! ```text
//!   not charged   single shells, each piercing an enemy a charge
//!   charged       its next shot fires its burst, aiming as its modifiers have it,
//!                 its burst's shells piercing no charges, even landing after it
//!   burst fired   not charged again, its charges counted from none
//! ```

use crate::game::item_defs::ChargeableBurstDef;


/// A gun firing its bursts only once charged, see the module's documentation.
#[derive(Debug, Clone)]
pub struct GunChargeableBurst {
    /// How many enemies its shells pierce to charge it, and how it aims charged.
    def: ChargeableBurstDef,
    /// The enemies its shells pierced since its last burst, at most its penetration
    /// count.
    charges: u32,
    /// The shells of its burst it has yet to fire, while charged, none else.
    shots: u32,
    /// Whether its state changed since its clients were last told, see
    /// [`Self::take_changed`].
    changed: bool,
}

impl GunChargeableBurst {

    /// A gun of this definition, not charged.
    pub fn new(def: ChargeableBurstDef) -> Self {
        Self { def, charges: 0, shots: 0, changed: false }
    }

    /// How many enemies its shells pierce to charge it, and how it aims charged.
    pub fn def(&self) -> &ChargeableBurstDef {
        &self.def
    }

    /// Whether it is charged: its next shot fires its burst.
    pub fn charged(&self) -> bool {
        self.shots > 0
    }

    /// The enemies its shells pierced since its last burst.
    pub fn charges(&self) -> u32 {
        self.charges
    }

    /// The shells of its burst it has yet to fire, while charged.
    pub fn shots(&self) -> u32 {
        self.shots
    }

    /// One of its shells pierced an enemy: one more charge, unless charged, and charged
    /// once pierced as many times as its penetration count, with a burst of this many
    /// shells. Whether it got charged.
    pub fn pierced(&mut self, burst_size: u32) -> bool {

        if self.charged() {
            return false;
        }

        self.charges = (self.charges + 1).min(self.def.penetration_count);
        self.changed = true;
        if self.charges < self.def.penetration_count {
            return false;
        }

        self.shots = burst_size;
        true

    }

    /// It fired a shell: while charged, one fewer of its burst, and not charged anymore
    /// after its last one, its charges counted from none again.
    pub fn fired(&mut self) {

        if !self.charged() {
            return;
        }

        self.shots -= 1;
        if self.shots == 0 {
            self.charges = 0;
        }
        self.changed = true;

    }

    /// Whether its state changed since last asked, which its clients are to be told.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A Black Rock's gun: charged by 2 enemies pierced.
    fn black_rock() -> GunChargeableBurst {
        GunChargeableBurst::new(ChargeableBurstDef {
            penetration_count: 2,
            aiming_time: 0.3,
            dispersion_movement: 0.0,
            dispersion_rotation: 0.0,
            dispersion_turret_rotation: 0.0,
        })
    }

    #[test]
    fn charges_then_fires_its_burst() {

        let mut gun = black_rock();
        gun.fired();
        assert!(!gun.charged() && !gun.take_changed());

        // Two enemies pierced charge it, a third one not counting.
        assert!(!gun.pierced(2));
        assert!(gun.take_changed() && gun.charges() == 1);
        assert!(gun.pierced(2));
        assert!(gun.charged() && gun.shots() == 2);
        assert!(!gun.pierced(2));
        assert_eq!(gun.charges(), 2);

        // Its burst fired, it charges from none again.
        gun.fired();
        assert!(gun.charged() && gun.shots() == 1);
        gun.fired();
        assert!(!gun.charged() && gun.charges() == 0);
        assert!(gun.take_changed());

    }

}
