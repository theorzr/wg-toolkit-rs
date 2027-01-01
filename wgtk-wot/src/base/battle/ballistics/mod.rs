//! What shells do once fired: their flight through a map, then what they do to what they meet, a
//! vehicle's armour or the ground. It knows nothing of the guns firing them, nor of the battle but its
//! `physics`:
//! a gun makes a [`Shot`](shot::Shot), which the battle flies step by step against the vehicles as
//! their shooters saw them, until it lands; [`impact`] then says what it did.
//!
//! ```text
//!   Shells::fly, then every tick Shot::fly, step by step                 shot, history
//!                │
//!                ▼
//!   landed: on a vehicle, impact (pierced, stopped, off it, its damage)  impact, speed
//!           off armour or the ground, a ricochet flying on               ricochet
//! ```
//!
//! The modules:
//!
//! ```text
//!   shot           a shell's flight, step by step as the battle goes, until it lands
//!   history        the vehicles as they were on the last ticks, which shells fly against
//!   speed          a shell's speed, and the armour it pierces at it
//!   impact         what a shell does to a vehicle: pierced, stopped, off it, its damage
//!   ricochet       the way and the speed a shell goes off armour or the ground at
//! ```

pub mod shot;
pub mod history;
pub mod speed;
pub mod impact;
pub mod ricochet;

#[cfg(test)]
pub mod fixture;
