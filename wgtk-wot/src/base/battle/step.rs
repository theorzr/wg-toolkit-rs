//! A vehicle as its mechanics are stepped, see [`VehicleStep`].

use wgtk::app::entity::EntityRef;

use super::vehicle::Vehicle;
use super::physics;


/// What a vehicle's mechanics know of it as they are stepped, or asked something by its client, and
/// what they do to it: each acts on `driven`, tells the clients of `vehicle` its own component, and
/// says here what its vehicle is to do after, see `Vehicle::run_step`.
#[derive(Debug)]
pub struct VehicleStep<'a> {
    /// Its entity, whose clients are shown its mechanics while a client drives it.
    pub vehicle: EntityRef<Vehicle>,
    /// It in the world.
    pub driven: &'a mut physics::Vehicle,
    /// The game time.
    pub now: f64,
    /// Whether its battle fights.
    pub fighting: bool,
    /// Whether it is alive.
    pub alive: bool,
    /// How far it sees, in metres.
    pub view_range: f32,
    /// Whether how it moves, aims or reloads changed: the modifiers of all its mechanics are
    /// applied again after the step, see `VehicleModifiers`.
    pub modifiers_changed: bool,
}

impl VehicleStep<'_> {

    /// Whether it can use its mechanics: alive, its battle fighting.
    pub fn fights(&self) -> bool {
        self.fighting && self.alive
    }

    /// How fast it goes, whichever way, in km/h.
    pub fn speed_kmh(&self) -> f32 {
        let hull = &self.driven.hull;
        hull.speed.hypot(hull.slide) * 3.6
    }

}
