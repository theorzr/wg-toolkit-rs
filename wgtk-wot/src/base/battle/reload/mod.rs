//! How a gun reloads, when not whole after its last shell.
//!
//! ```text
//!   auto_reload        a magazine loading one shell at a time, each shot starting it again
//!   auto_reload_surge  a charge spent hurrying a magazine's shell loading, charges coming back over
//!                      time
//!   stationary_reload  a magazine reloading only with its turret locked, stopped on demand
//!   extra_shot_clip    a magazine reloading whole once it holds one shell, which it still fires
//!                      meanwhile, its reload then longer
//!   low_charge_shot    a gun firing early during its reload, a low-charge shot
//!   fury               a vehicle's semi-automatic loading, faster as it hits enemies
//! ```

pub mod auto_reload;
pub mod auto_reload_surge;
pub mod stationary_reload;
pub mod extra_shot_clip;
pub mod low_charge_shot;
pub mod fury;
