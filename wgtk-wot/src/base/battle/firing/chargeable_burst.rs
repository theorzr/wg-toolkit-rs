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

use tracing::debug;

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};

use crate::base::battle::modifier::VehicleModifiers;
use crate::res::item_def::ChargeableBurstDef;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::Battle;


/// A gun firing its bursts only once charged, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/chargeableBurst`: its clients show its
/// charges and its burst from it, and fire single shells until it is charged.
#[derive(Debug, Clone)]
pub struct GunChargeableBurst {
    /// How many enemies its shells pierce to charge it, and how it aims charged.
    def: ChargeableBurstDef,
    /// The enemies its shells pierced since its last burst, at most its penetration
    /// count.
    charges: u32,
    /// The shells of its burst it has yet to fire, while charged, none else.
    shots: u32,
    /// Whether its state changed since its clients were last told.
    changed: bool,
}

impl Component<Vehicle> for GunChargeableBurst {

    const NAME: &'static str = "ChargeableBurstComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::CHARGES)
            .property(Self::SHOTS)
            .property(Self::IS_BURST_ACTIVE);
    }

}

impl GunChargeableBurst {

    /// The enemies its shells pierced since its last burst.
    pub const CHARGES: Property<Self, u32> = Property::new("charges");
    /// The shells of its burst it has yet to fire, while charged.
    pub const SHOTS: Property<Self, u32> = Property::new("shots");
    /// Whether it is charged: its next shot fires its burst.
    pub const IS_BURST_ACTIVE: Property<Self, bool> = Property::new("isBurstActive");

    /// A gun of this definition, not charged.
    pub fn new(def: ChargeableBurstDef) -> Self {
        Self { def, charges: 0, shots: 0, changed: false }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.show(ctx, vehicle);
    }

    /// Tell the clients its charges and its burst, if a client drives its `vehicle`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::CHARGES, self.charges);
            ctx.set(vehicle, Self::SHOTS, self.shots);
            ctx.set(vehicle, Self::IS_BURST_ACTIVE, self.charged());
        }
    }

    /// Step it: once charged or fired, its gun aims as its charge has it, and the clients are
    /// told. Whether it changed, its magazine holding its whole burst once charged.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) -> bool {

        if !std::mem::take(&mut self.changed) {
            return false;
        }

        debug!(entity_id = %step.vehicle.entity_id(), charges = self.charges, shots = self.shots, "Changed the gun's burst");
        step.modifiers_changed = true;
        self.show(ctx, step.vehicle);
        true

    }

    /// Whether it is charged: its next shot fires its burst.
    pub fn charged(&self) -> bool {
        self.shots > 0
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

    /// Charged, its gun aims as its definition has it.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        if self.charged() {
            modifiers.aiming_def = self.def.aiming(&modifiers.aiming_def);
        }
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
        assert!(!gun.charged() && !std::mem::take(&mut gun.changed));

        // Two enemies pierced charge it, a third one not counting.
        assert!(!gun.pierced(2));
        assert!(std::mem::take(&mut gun.changed) && gun.charges == 1);
        assert!(gun.pierced(2));
        assert!(gun.charged() && gun.shots == 2);
        assert!(!gun.pierced(2));
        assert_eq!(gun.charges, 2);

        // Its burst fired, it charges from none again.
        gun.fired();
        assert!(gun.charged() && gun.shots == 1);
        gun.fired();
        assert!(!gun.charged() && gun.charges == 0);
        assert!(std::mem::take(&mut gun.changed));

    }

}
