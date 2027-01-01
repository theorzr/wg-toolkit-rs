//! How a vehicle moves, aims and reloads, as all that changes it has it, see [`VehicleModifiers`].

use crate::res::item_def::{AimingDef, MobilityDef};


/// How a vehicle moves, aims and reloads: as its definitions have it, or its siege mode's, then as its
/// crew's stun and each of its mechanics change it, in its own `modify`. All of them multiply, so that
/// their order doesn't matter, but for its optional devices, which come first as they also add.
#[derive(Debug, Clone)]
pub struct VehicleModifiers {
    /// How it moves.
    pub mobility_def: MobilityDef,
    /// How its turret and gun turn, aim and disperse.
    pub aiming_def: AimingDef,
    /// What its gun's reload time is multiplied by.
    pub reload_factor: f32,
    /// Its gun's own dispersion angle, in radians, before it is modified.
    pub own_dispersion_angle: f32,
    /// What its gun's dispersion is multiplied by as its client is told it.
    pub client_dispersion_factor: f32,
}

impl VehicleModifiers {

    /// Those of a vehicle moving and aiming as this, nothing changing it.
    pub fn new(mobility_def: MobilityDef, aiming_def: AimingDef) -> Self {
        Self {
            mobility_def,
            own_dispersion_angle: aiming_def.dispersion_angle,
            aiming_def,
            reload_factor: 1.0,
            client_dispersion_factor: 1.0,
        }
    }

    /// Have its gun's dispersion multiplied by this, its client told so.
    pub fn disperse(&mut self, dispersion_factor: f32) {
        self.aiming_def.dispersion_angle *= dispersion_factor;
        self.client_dispersion_factor *= dispersion_factor;
    }

}
