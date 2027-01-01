//! What makes a gun more or less accurate than its own dispersion.
//!
//! ```text
//!   dual_accuracy   a gun more dispersed after a shot, until cooled down
//!   accuracy_stack  a gun more accurate the longer its vehicle stays slow, until it fires
//! ```

pub mod dual_accuracy;
pub mod accuracy_stack;
