//! This module provides a way of understanding the script definitions and the dynamic
//! types used by them, and how these convert to Rust types.

mod value;
mod ty;

mod def;

mod parse;
mod load;

mod convert;

pub use def::{Script, Component, Entity, Interface, Method, Arg, Property, PropertyFlags, VariableHeaderSize};
pub use convert::{ScriptType, ScriptArgs, TypeDecl, Bytes, Pickle, Field};
pub use ty::{TySystem, Ty, TyKind, TyDict, TyDictProp, TySeq};
pub use value::{Value, StringValue, PythonValue};
pub use load::load;
