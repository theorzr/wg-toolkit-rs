//! What shells do: a gun's ammunition and reloads, a shell's flight through a map,
//! then what it does to what it meets, a vehicle's armour or the ground.
//!
//! ```text
//!   gun          its ammunition, magazine, bursts and reloads, and its dispersion
//!   dual_gun     a dual gun's two barrels, fired in turn or in a volley
//!   auto_shoot   an automatic gun's trigger, and its dispersion growing as it fires
//!   shot         a shell's flight, step by step as the battle goes, until it lands
//!   history      the vehicles as they were on the last ticks, which shells fly against
//!   speed        a shell's speed, and the armour it pierces at it
//!   impact       what a shell does to a vehicle: pierced, stopped, off it, its damage
//!   ricochet     the way and the speed a shell goes off armour or the ground at
//! ```

pub mod gun;
pub mod dual_gun;
pub mod auto_shoot;
pub mod history;
pub mod shot;
pub mod speed;
pub mod impact;
pub mod ricochet;

#[cfg(test)]
pub mod fixtures;
