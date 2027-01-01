//! Rust types that the scripts' values convert to and from, see [`ScriptType`], and the arguments of their methods, see
//! [`ScriptArgs`].
//!
//! A `FIXED_DICT` is a struct of its fields, declared by [`script_dict!`](crate::script_dict).

use std::marker::PhantomData;

use glam::{Vec2, Vec3, Vec4};

use crate::pickle;

use super::value::{PythonValue, StringValue, Value};
use super::ty::{Ty, TyKind};


/// A Rust type that values of some script types convert to and from.
pub trait ScriptType: Sized {

    /// Whether values of the given type convert to and from this one. Checked once,
    /// when an entity is registered.
    fn check(ty: &Ty) -> bool;

    /// The value of the given type, which [`Self::check`] accepted.
    fn into_value(self, ty: &Ty) -> Value;

    /// This value back, if it is one this type holds.
    fn from_value(value: Value) -> Option<Self>;

}

/// A Rust type of method arguments: a tuple of [`ScriptType`]s, implemented up to 16.
pub trait ScriptArgs: Sized {

    /// Each argument's type.
    const TYPES: &'static [TypeDecl];

    /// The arguments as values of the given types, which [`Self::TYPES`] accepted.
    fn into_values(self, tys: &[Ty]) -> Vec<Value>;

    /// The arguments back, if they are ones this type holds.
    fn from_values(values: Vec<Value>) -> Option<Self>;

}

/// A Rust type, as checked against a script type when an entity is registered.
#[derive(Clone, Copy)]
pub struct TypeDecl {
    /// See [`ScriptType::check`].
    pub check: fn(&Ty) -> bool,
    /// Its name in Rust.
    pub name: fn() -> &'static str,
}

impl TypeDecl {
    /// That of this type.
    pub const fn of<T: ScriptType>() -> Self {
        Self { check: T::check, name: std::any::type_name::<T> }
    }
}

macro_rules! impl_scalar {
    ($($rust:ty => $variant:ident),* $(,)?) => {
        $(impl ScriptType for $rust {
            fn check(ty: &Ty) -> bool {
                matches!(ty.unaliased_kind(), TyKind::$variant)
            }
            fn into_value(self, _ty: &Ty) -> Value {
                Value::$variant(self)
            }
            fn from_value(value: Value) -> Option<Self> {
                match value {
                    Value::$variant(v) => Some(v),
                    _ => None,
                }
            }
        })*
    };
}

impl_scalar! {
    i8 => Int8, i16 => Int16, i32 => Int32, i64 => Int64,
    u8 => UInt8, u16 => UInt16, u32 => UInt32, u64 => UInt64,
    f32 => Float32, f64 => Float64,
    Vec2 => Vector2, Vec3 => Vector3, Vec4 => Vector4,
}

/// `BOOL`, an alias of `UINT8`.
impl ScriptType for bool {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::UInt8)
    }
    fn into_value(self, _ty: &Ty) -> Value {
        Value::UInt8(self as u8)
    }
    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::UInt8(v) => Some(v != 0),
            _ => None,
        }
    }
}

/// A `STRING` holding text.
impl ScriptType for String {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::String)
    }
    fn into_value(self, _ty: &Ty) -> Value {
        Value::String(StringValue::String(self))
    }
    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::String(StringValue::String(s)) => Some(s),
            Value::String(StringValue::Raw(raw)) => String::from_utf8(raw).ok(),
            _ => None,
        }
    }
}

/// The bytes of a `STRING` or a `PYTHON` value, whatever they hold: a compact
/// descriptor, say, or an already encoded blob.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl ScriptType for Bytes {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::String | TyKind::Python)
    }
    fn into_value(self, ty: &Ty) -> Value {
        match ty.unaliased_kind() {
            TyKind::Python => Value::Python(PythonValue::Raw(self.0)),
            _ => Value::String(StringValue::Raw(self.0)),
        }
    }
    fn from_value(value: Value) -> Option<Self> {
        Some(Self(match value {
            Value::String(StringValue::Raw(raw)) |
            Value::Python(PythonValue::Raw(raw)) => raw,
            Value::String(StringValue::String(s)) => s.into_bytes(),
            Value::String(StringValue::Python(value)) |
            Value::Python(PythonValue::Decoded(value)) => pickle::to_bytes(&value),
            _ => return None,
        }))
    }
}

/// A pickled Python value, in a `PYTHON` or a `STRING` value.
#[derive(Debug, Clone, PartialEq)]
pub struct Pickle(pub pickle::Value);

impl ScriptType for Pickle {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::String | TyKind::Python)
    }
    fn into_value(self, ty: &Ty) -> Value {
        match ty.unaliased_kind() {
            TyKind::Python => Value::Python(PythonValue::Decoded(self.0)),
            _ => Value::String(StringValue::Python(self.0)),
        }
    }
    fn from_value(value: Value) -> Option<Self> {
        Some(Self(match value {
            Value::String(StringValue::Python(value)) |
            Value::Python(PythonValue::Decoded(value)) => value,
            Value::String(StringValue::Raw(raw)) |
            Value::Python(PythonValue::Raw(raw)) => pickle::from_bytes(&raw).ok()?,
            _ => return None,
        }))
    }
}

/// An `ARRAY` or a `TUPLE`.
impl<T: ScriptType> ScriptType for Vec<T> {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::Array(seq) | TyKind::Tuple(seq) if T::check(&seq.ty))
    }
    fn into_value(self, ty: &Ty) -> Value {
        let (TyKind::Array(seq) | TyKind::Tuple(seq)) = ty.unaliased_kind() else { unreachable!("checked") };
        Value::Seq(self.into_iter().map(|v| v.into_value(&seq.ty)).collect())
    }
    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::Seq(values) => values.into_iter().map(T::from_value).collect(),
            _ => None,
        }
    }
}

/// An `ARRAY` or a `TUPLE` of this size, or of any size.
impl<T: ScriptType, const N: usize> ScriptType for [T; N] {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::Array(seq) | TyKind::Tuple(seq)
            if T::check(&seq.ty) && seq.size.is_none_or(|size| size as usize == N))
    }
    fn into_value(self, ty: &Ty) -> Value {
        let (TyKind::Array(seq) | TyKind::Tuple(seq)) = ty.unaliased_kind() else { unreachable!("checked") };
        Value::Seq(self.into_iter().map(|v| v.into_value(&seq.ty)).collect())
    }
    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::Seq(values) => values.into_iter().map(T::from_value).collect::<Option<Vec<_>>>()?.try_into().ok(),
            _ => None,
        }
    }
}

/// A `FIXED_DICT` declaring `AllowNone`, `None` when Python's `None`.
impl<T: ScriptType> ScriptType for Option<T> {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::Dict(dict) if dict.allow_none) && T::check(ty)
    }
    fn into_value(self, ty: &Ty) -> Value {
        match self {
            Some(v) => v.into_value(ty),
            None => Value::None,
        }
    }
    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::None => Some(None),
            value => T::from_value(value).map(Some),
        }
    }
}

/// Any value, unchecked: for what has no Rust type yet.
impl ScriptType for Value {
    fn check(_ty: &Ty) -> bool {
        true
    }
    fn into_value(self, _ty: &Ty) -> Value {
        self
    }
    fn from_value(value: Value) -> Option<Self> {
        Some(value)
    }
}

macro_rules! impl_args {
    ($($arg:ident $name:ident),*) => {
        impl<$($arg: ScriptType),*> ScriptArgs for ($($arg,)*) {

            const TYPES: &'static [TypeDecl] = &[$(TypeDecl::of::<$arg>()),*];

            #[allow(unused)]
            fn into_values(self, tys: &[Ty]) -> Vec<Value> {
                let ($($name,)*) = self;
                let mut tys = tys.iter();
                vec![$($name.into_value(tys.next().expect("checked"))),*]
            }

            #[allow(unused)]
            fn from_values(values: Vec<Value>) -> Option<Self> {
                let mut values = values.into_iter();
                let args = ($($arg::from_value(values.next()?)?,)*);
                values.next().is_none().then_some(args)
            }

        }
    };
}

impl_args!();
impl_args!(A0 a0);
impl_args!(A0 a0, A1 a1);
impl_args!(A0 a0, A1 a1, A2 a2);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8, A9 a9);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8, A9 a9, A10 a10);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8, A9 a9, A10 a10, A11 a11);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8, A9 a9, A10 a10, A11 a11, A12 a12);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8, A9 a9, A10 a10, A11 a11, A12 a12, A13 a13);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8, A9 a9, A10 a10, A11 a11, A12 a12, A13 a13, A14 a14);
impl_args!(A0 a0, A1 a1, A2 a2, A3 a3, A4 a4, A5 a5, A6 a6, A7 a7, A8 a8, A9 a9, A10 a10, A11 a11, A12 a12, A13 a13, A14 a14, A15 a15);


/// A field of a dict `D`, of the type `V`, to set it alone inside a property, see
/// [`Property::field`](crate::app::entity::Property::field). It is declared as a
/// constant of the dict's struct, `pub const TIME_LEFT: Field<Self, f32> = Field::new("timeLeft");`.
pub struct Field<D, V> {
    /// Its name.
    name: &'static str,
    /// What it is of.
    types: PhantomData<fn(D) -> V>,
}

impl<D, V> Field<D, V> {

    /// The field of this name.
    pub const fn new(name: &'static str) -> Self {
        Self { name, types: PhantomData }
    }

    /// Its name.
    pub fn name(&self) -> &'static str {
        self.name
    }

}


/// Declare a struct converting to and from a `FIXED_DICT`, field for field: registering a member of its type
/// checks the dict has exactly these fields, of these types. A field to set alone inside a property has a constant, see
/// [`Property::field`].
///
/// ```ignore
/// script_dict! {
///     #[derive(Debug, Clone)]
///     pub struct GunReloadTime {
///         pub baseTime: f32,
///         pub clipTime: f32,
///         pub endTime: f32,
///         pub timeLeft: f32,
///     }
/// }
///
/// impl GunReloadTime {
///     pub const TIME_LEFT: Field<Self, f32> = Field::new("timeLeft");
/// }
///
/// ctx.set(vehicle, OwnVehicle::VEHICLE_GUN_RELOAD_TIME.field(GunReloadTime::TIME_LEFT), 0.0);
/// ```
///
/// [`Property::field`]: crate::app::entity::Property::field
#[macro_export]
macro_rules! script_dict {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $( $(#[$field_meta:meta])* $field_vis:vis $field:ident : $ty:ty ),* $(,)?
        }
    ) => {

        $(#[$meta])*
        #[allow(non_snake_case)]
        $vis struct $name {
            $( $(#[$field_meta])* $field_vis $field: $ty ),*
        }

        impl $crate::script::ScriptType for $name {

            fn check(ty: &$crate::script::Ty) -> bool {
                ty.is_dict_of(&[
                    $( (stringify!($field), <$ty as $crate::script::ScriptType>::check) ),*
                ])
            }

            fn into_value(self, ty: &$crate::script::Ty) -> $crate::script::Value {
                let mut dict = ::std::collections::BTreeMap::new();
                $(
                    let field_ty = ty.dict_field(stringify!($field)).expect("checked");
                    dict.insert(::std::sync::Arc::from(stringify!($field)), $crate::script::ScriptType::into_value(self.$field, field_ty));
                )*
                $crate::script::Value::Dict(dict)
            }

            fn from_value(value: $crate::script::Value) -> ::std::option::Option<Self> {
                let $crate::script::Value::Dict(mut dict) = value else { return None };
                Some(Self {
                    $( $field: $crate::script::ScriptType::from_value(dict.remove(stringify!($field))?)? ),*
                })
            }

        }

    };
}
