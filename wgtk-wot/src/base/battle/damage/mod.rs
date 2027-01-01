//! What makes a shell deal more damage than its own.
//!
//! ```text
//!   charge_shot     a shot heating up before it is fired, dealing more, blocking the gun once held
//!                   too long
//!   overheat_stack  a shot heating up while its vehicle stays slow, dealing more, decisive at its
//!                   top level, until fired
//!   propellant_gun  a charge building up over time, boosting each shell's damage and spent by it,
//!                   its limit lifted on demand
//! ```

pub mod charge_shot;
pub mod overheat_stack;
pub mod propellant_gun;
