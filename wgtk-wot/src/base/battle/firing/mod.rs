//! How a gun fires, when not a shell each time its trigger is pulled.
//!
//! ```text
//!   dual              a dual gun's two barrels, fired in turn or in a volley
//!   auto_shoot        an automatic gun's trigger, and its dispersion growing as it fires
//!   chargeable_burst  bursts fired only once charged by enemies pierced
//!   secondary_gun     a second gun firing a burst along the first on demand, then reloading: a
//!                     rocket launcher, a support weapon
//!   heat              a gun heating as it fires, more dispersed, and overheating
//! ```

pub mod dual;
pub mod auto_shoot;
pub mod chargeable_burst;
pub mod secondary_gun;
pub mod heat;
