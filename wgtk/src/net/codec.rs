//! This module contains the network codec trait and builtin implementations for trivial
//! types that are commonly used, such as ints, floats and various common blobs.

use std::net::{SocketAddr, SocketAddrV4, Ipv4Addr};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::borrow::Cow;
use std::hash::Hash;
use std::ops::Deref;
use std::fmt;

use glam::{Vec2, Vec3, Vec4};

use crate::script::{Ty, TyKind, Value, StringValue, PythonValue};
use crate::util::io::{WgReadExt, WgWriteExt};
use crate::pickle;


/// Represent a codec for some data that can be both encoded and decoded, with a 
/// configuration value that can alter how the data is actually encoded and decoded.
pub trait Codec<C: ?Sized>: Sized {

    /// Write the data onto the given writer and configuration.
    fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()>;

    /// Read the data from the given reader and configuration.
    fn read(read: &mut dyn Read, config: &C) -> io::Result<Self>;

}

/// Alternate trait to [`Codec`] without config value, automatically implementing the
/// [`Codec`] trait for any implementor, therefore it's not possible to impl both.
/// [`struct_codec!`] and [`enum_codec!`] implement it.
///
/// [`struct_codec!`]: crate::struct_codec
/// [`enum_codec!`]: crate::enum_codec
pub trait SimpleCodec: Sized {
    
    /// Write the data onto the given writer.
    fn write(&self, write: &mut dyn Write) -> io::Result<()>;

    /// Read the data from the given reader.
    fn read(read: &mut dyn Read) -> io::Result<Self>;
    
}

impl<C: SimpleCodec> Codec<()> for C {

    #[inline(always)]
    fn write(&self, write: &mut dyn Write, _config: &()) -> io::Result<()> {
        SimpleCodec::write(self, write)
    }

    #[inline(always)]
    fn read(read: &mut dyn Read, _config: &()) -> io::Result<Self> {
        SimpleCodec::read(read)
    }

}

impl SimpleCodec for () {

    #[inline(always)]
    fn write(&self, _write: &mut dyn Write) -> io::Result<()> {
        Ok(())
    }

    #[inline(always)]
    fn read(_read: &mut dyn Read) -> io::Result<Self> {
        Ok(())
    }

}

impl SimpleCodec for String {

    #[inline(always)]
    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_string_variable(self)
    }

    #[inline(always)]
    fn read(read: &mut dyn Read) -> io::Result<Self> {
        read.read_string_variable()
    }

}

impl<const LEN: usize, C: ?Sized, D: Codec<C>> Codec<C> for [D; LEN] {

    fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()> {
        for comp in self {
            comp.write(&mut *write, config)?;
        }
        Ok(())
    }

    fn read(read: &mut dyn Read, config: &C) -> io::Result<Self> {
        <Box<Self> as Codec<C>>::read(read, config).map(|array| *array)
    }

}

impl<const LEN: usize, C: ?Sized, D: Codec<C>> Codec<C> for Box<[D; LEN]> {

    fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()> {
        for comp in &**self {
            comp.write(&mut *write, config)?;
        }
        Ok(())
    }

    fn read(read: &mut dyn Read, config: &C) -> io::Result<Self> {
        
        let mut tmp = Vec::with_capacity(LEN);
        for _ in 0..LEN {
            tmp.push(D::read(&mut *read, config)?);
        }

        let Ok(ret) = tmp.into_boxed_slice().try_into() else {
            unreachable!();
        };

        Ok(ret)

    }
    
}

macro_rules! impl_tuple {
    ($($comp:ident $index:tt),*) => {
        /// Each in order.
        impl<C: ?Sized, $($comp: Codec<C>),*> Codec<C> for ($($comp,)*) {

            fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()> {
                $( self.$index.write(&mut *write, config)?; )*
                Ok(())
            }

            fn read(read: &mut dyn Read, config: &C) -> io::Result<Self> {
                Ok(($( $comp::read(&mut *read, config)?, )*))
            }

        }
    };
}

impl_tuple!(A 0);
impl_tuple!(A 0, B 1);
impl_tuple!(A 0, B 1, D 2);
impl_tuple!(A 0, B 1, D 2, E 3);
impl_tuple!(A 0, B 1, D 2, E 3, F 4);
impl_tuple!(A 0, B 1, D 2, E 3, F 4, G 5);
impl_tuple!(A 0, B 1, D 2, E 3, F 4, G 5, H 6);
impl_tuple!(A 0, B 1, D 2, E 3, F 4, G 5, H 6, I 7);

/// As its entries in a [`Vec`], in any order.
impl<C: ?Sized, K: Codec<C> + Eq + Hash, V: Codec<C>> Codec<C> for HashMap<K, V> {

    fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()> {
        write.write_packed_u24(self.len() as u32)?;
        for (key, value) in self {
            key.write(&mut *write, config)?;
            value.write(&mut *write, config)?;
        }
        Ok(())
    }

    fn read(read: &mut dyn Read, config: &C) -> io::Result<Self> {
        <Vec<(K, V)> as Codec<C>>::read(read, config).map(Self::from_iter)
    }

}

/// As its entries in a [`Vec`], by key.
impl<C: ?Sized, K: Codec<C> + Ord, V: Codec<C>> Codec<C> for BTreeMap<K, V> {

    fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()> {
        write.write_packed_u24(self.len() as u32)?;
        for (key, value) in self {
            key.write(&mut *write, config)?;
            value.write(&mut *write, config)?;
        }
        Ok(())
    }

    fn read(read: &mut dyn Read, config: &C) -> io::Result<Self> {
        <Vec<(K, V)> as Codec<C>>::read(read, config).map(Self::from_iter)
    }

}

/// Whether there is a value, then that value.
impl<C: ?Sized, D: Codec<C>> Codec<C> for Option<D> {

    fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()> {
        write.write_bool(self.is_some())?;
        if let Some(value) = self {
            value.write(&mut *write, config)?;
        }
        Ok(())
    }

    fn read(read: &mut dyn Read, config: &C) -> io::Result<Self> {
        if read.read_bool()? {
            D::read(read, config).map(Some)
        } else {
            Ok(None)
        }
    }

}

impl<C: ?Sized, D: Codec<C>> Codec<C> for Vec<D> {

    fn write(&self, write: &mut dyn Write, config: &C) -> io::Result<()> {
        write.write_packed_u24(self.len() as u32)?;
        for comp in &**self {
            comp.write(&mut *write, config)?;
        }
        Ok(())
    }

    fn read(read: &mut dyn Read, config: &C) -> io::Result<Self> {
        let len = read.read_packed_u24()? as usize;
        let mut tmp = Vec::with_capacity(len);
        for _ in 0..len {
            tmp.push(D::read(&mut *read, config)?);
        }
        Ok(tmp)
    }

}

macro_rules! impl_builtin_copy {
    ($ty:ty, $write_method:ident, $read_method:ident) => {
        impl SimpleCodec for $ty {

            #[inline(always)]
            fn write(&self, write: &mut dyn Write) -> io::Result<()> {
                write.$write_method(*self)
            }
        
            #[inline(always)]
            fn read(read: &mut dyn Read) -> io::Result<Self> {
                read.$read_method()
            }
        
        }
    };
}

impl_builtin_copy!(bool, write_bool, read_bool);
impl_builtin_copy!(u8, write_u8, read_u8);
impl_builtin_copy!(i8, write_i8, read_i8);
impl_builtin_copy!(u16, write_u16, read_u16);
impl_builtin_copy!(i16, write_i16, read_i16);
impl_builtin_copy!(u32, write_u32, read_u32);
impl_builtin_copy!(i32, write_i32, read_i32);
impl_builtin_copy!(u64, write_u64, read_u64);
impl_builtin_copy!(i64, write_i64, read_i64);
impl_builtin_copy!(f32, write_f32, read_f32);
impl_builtin_copy!(f64, write_f64, read_f64);
impl_builtin_copy!(Vec2, write_vec2, read_vec2);
impl_builtin_copy!(Vec3, write_vec3, read_vec3);
impl_builtin_copy!(Vec4, write_vec4, read_vec4);

/// The address of an app, as Mercury writes it: an IPv4 socket address paired with a 16-bit
/// "salt". Here it tells TCP (1) from UDP (0), so it's always `0` for the client-facing
/// protocol, in UDP only. It is a field of its own so that code rewriting an
/// already-encoded address in place (e.g. a proxy patching a `SwitchBaseApp`'s embedded
/// address) can preserve or set it deliberately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WgSocketAddrV4 {
    pub addr: SocketAddrV4,
    pub salt: u16,
}

impl WgSocketAddrV4 {

    pub fn new(addr: SocketAddrV4, salt: u16) -> Self {
        Self { addr, salt }
    }

    /// Encode into the exact 8 on-wire bytes (ip, then port big-endian, then salt
    /// little-endian) -- e.g. for locating/rewriting an in-place occurrence of this
    /// value within an already-encoded packet.
    pub fn to_bytes(&self) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[..4].copy_from_slice(&self.addr.ip().octets());
        out[4..6].copy_from_slice(&self.addr.port().to_be_bytes());
        out[6..8].copy_from_slice(&self.salt.to_le_bytes());
        out
    }

    /// Decode from the exact 8 on-wire bytes produced by [`Self::to_bytes`].
    pub fn from_bytes(bytes: [u8; 8]) -> Self {
        let ip = Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]);
        let port = u16::from_be_bytes([bytes[4], bytes[5]]);
        let salt = u16::from_le_bytes([bytes[6], bytes[7]]);
        Self { addr: SocketAddrV4::new(ip, port), salt }
    }

}

impl Deref for WgSocketAddrV4 {
    type Target = SocketAddrV4;
    fn deref(&self) -> &SocketAddrV4 {
        &self.addr
    }
}

impl fmt::Display for WgSocketAddrV4 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.addr, f)
    }
}

impl From<SocketAddrV4> for WgSocketAddrV4 {
    fn from(addr: SocketAddrV4) -> Self {
        Self { addr, salt: 0 }
    }
}

impl From<WgSocketAddrV4> for SocketAddrV4 {
    fn from(value: WgSocketAddrV4) -> Self {
        value.addr
    }
}

impl From<WgSocketAddrV4> for SocketAddr {
    fn from(value: WgSocketAddrV4) -> Self {
        SocketAddr::V4(value.addr)
    }
}

impl SimpleCodec for WgSocketAddrV4 {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_all(&self.to_bytes())
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let mut bytes = [0u8; 8];
        read.read_exact(&mut bytes)?;
        Ok(Self::from_bytes(bytes))
    }

}

/// [`StringValue`] is the string data type used by default for all STRING types, it
/// will try to decode as a Python pickle first, then fallback to UTF-8, then to raw
/// bytes.
impl SimpleCodec for StringValue {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_blob_variable(&*(match self {
            StringValue::String(v) => Cow::Borrowed(v.as_bytes()),
            StringValue::Python(v) => Cow::Owned(pickle::to_bytes(v)),
            StringValue::Raw(v) => Cow::Borrowed(&v[..]),
        }))
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {

        let raw = read.read_blob_variable()?;

        if let Ok(v) = pickle::from_reader(&raw[..]) {
            return Ok(Self::Python(v));
        }

        match String::from_utf8(raw) {
            Ok(s) => Ok(Self::String(s)),
            Err(e) => Ok(Self::Raw(e.into_bytes())),
        }

    }

}

/// [`PythonValue`] is the Python builtin data type.
impl SimpleCodec for PythonValue {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        match self {
            PythonValue::Decoded(v) => write.write_python_pickle(v),
            PythonValue::Raw(raw) => write.write_blob_variable(raw),
        }
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let raw = read.read_blob_variable()?;
        Ok(match pickle::from_reader(&raw[..]) {
            Ok(v) => PythonValue::Decoded(v),
            Err(_) => PythonValue::Raw(raw),
        })
    }

}

/// Codec for a full script [`Value`], the given [`Ty`] configuration is required to
/// know how to decode the layout, because [`Value`] alone doesn't carry its own type
/// (e.g. a dict's exact set of properties, or a sequence's element type and, for a
/// tuple, its fixed size).
impl Codec<Ty> for Value {

    fn write(&self, write: &mut dyn Write, config: &Ty) -> io::Result<()> {
        match (self, config.kind()) {
            (_, TyKind::Alias(inner)) => self.write(write, inner),
            (Value::Int8(v), TyKind::Int8) => write.write_i8(*v),
            (Value::Int16(v), TyKind::Int16) => write.write_i16(*v),
            (Value::Int32(v), TyKind::Int32) => write.write_i32(*v),
            (Value::Int64(v), TyKind::Int64) => write.write_i64(*v),
            (Value::UInt8(v), TyKind::UInt8) => write.write_u8(*v),
            (Value::UInt16(v), TyKind::UInt16) => write.write_u16(*v),
            (Value::UInt32(v), TyKind::UInt32) => write.write_u32(*v),
            (Value::UInt64(v), TyKind::UInt64) => write.write_u64(*v),
            (Value::Float32(v), TyKind::Float32) => write.write_f32(*v),
            (Value::Float64(v), TyKind::Float64) => write.write_f64(*v),
            (Value::Vector2(v), TyKind::Vector2) => write.write_vec2(*v),
            (Value::Vector3(v), TyKind::Vector3) => write.write_vec3(*v),
            (Value::Vector4(v), TyKind::Vector4) => write.write_vec4(*v),
            (Value::String(v), TyKind::String) => SimpleCodec::write(v, write),
            (Value::Python(v), TyKind::Python) => SimpleCodec::write(v, write),
            (Value::Mailbox, TyKind::Mailbox) =>
                Err(io::Error::new(io::ErrorKind::InvalidData, "mailbox codec not yet supported")),
            (Value::None, TyKind::Dict(dict)) if dict.allow_none => write.write_u8(0),
            (Value::Dict(map), TyKind::Dict(dict)) => {
                if dict.allow_none {
                    write.write_u8(1)?;
                }
                for prop in &dict.properties {
                    let value = map.get(&prop.name).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, format!("missing property: {}", prop.name))
                    })?;
                    value.write(write, &prop.ty)?;
                }
                Ok(())
            }
            (Value::Seq(list), TyKind::Array(seq) | TyKind::Tuple(seq)) => {
                if seq.size.is_none() {
                    write.write_packed_u24(list.len() as u32)?;
                }
                for value in list {
                    value.write(write, &seq.ty)?;
                }
                Ok(())
            }
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "value doesn't match type")),
        }
    }

    fn read(read: &mut dyn Read, config: &Ty) -> io::Result<Self> {
        Ok(match config.kind() {
            TyKind::Alias(inner) => return Self::read(read, inner),
            TyKind::Int8 => Value::Int8(read.read_i8()?),
            TyKind::Int16 => Value::Int16(read.read_i16()?),
            TyKind::Int32 => Value::Int32(read.read_i32()?),
            TyKind::Int64 => Value::Int64(read.read_i64()?),
            TyKind::UInt8 => Value::UInt8(read.read_u8()?),
            TyKind::UInt16 => Value::UInt16(read.read_u16()?),
            TyKind::UInt32 => Value::UInt32(read.read_u32()?),
            TyKind::UInt64 => Value::UInt64(read.read_u64()?),
            TyKind::Float32 => Value::Float32(read.read_f32()?),
            TyKind::Float64 => Value::Float64(read.read_f64()?),
            TyKind::Vector2 => Value::Vector2(read.read_vec2()?),
            TyKind::Vector3 => Value::Vector3(read.read_vec3()?),
            TyKind::Vector4 => Value::Vector4(read.read_vec4()?),
            TyKind::String => Value::String(SimpleCodec::read(read)?),
            TyKind::Python => Value::Python(SimpleCodec::read(read)?),
            TyKind::Mailbox =>
                return Err(io::Error::new(io::ErrorKind::InvalidData, "mailbox codec not yet supported")),
            TyKind::Dict(dict) => {
                if dict.allow_none && read.read_u8()? == 0 {
                    Value::None
                } else {
                    let mut map = BTreeMap::new();
                    for prop in &dict.properties {
                        map.insert(prop.name.clone(), Value::read(read, &prop.ty)?);
                    }
                    Value::Dict(map)
                }
            }
            TyKind::Array(seq) |
            TyKind::Tuple(seq) => {
                let len = match seq.size {
                    Some(size) => size as usize,
                    None => read.read_packed_u24()? as usize,
                };
                let mut list = Vec::with_capacity(len);
                for _ in 0..len {
                    list.push(Value::read(read, &seq.ty)?);
                }
                Value::Seq(list)
            }
        })
    }

}

/// Define an enumeration and implement [`SimpleCodec`] for it: it is written as the index of its
/// variant, on one byte, whatever number that variant is given, then the fields of that variant
/// in order.
///
/// ```
/// use wgtk::enum_codec;
/// use wgtk::net::codec::SimpleCodec;
///
/// enum_codec! {
///     /// An order given to a player.
///     #[derive(Debug, PartialEq)]
///     pub enum Order {
///         /// Stop there.
///         Stop,
///         /// Go somewhere.
///         Go {
///             /// Where to.
///             x: u16,
///             /// Through where, if anywhere.
///             through: Option<u16>,
///         },
///     }
/// }
///
/// let order = Order::Go { x: 3, through: None };
/// let mut data = Vec::new();
/// order.write(&mut data).unwrap();
/// assert_eq!(data, [1, 3, 0, 0]);
/// assert_eq!(Order::read(&mut &data[..]).unwrap(), order);
/// ```
///
/// A variant is alone or has named fields, not a tuple's, each of a [`Codec<()>`] type, which
/// every [`SimpleCodec`] is. An index of no variant fails to be read. So variants must keep
/// their order for what was written to be read back.
///
/// For structures, see [`struct_codec!`].
///
/// [`struct_codec!`]: crate::struct_codec
/// [`SimpleCodec`]: crate::net::codec::SimpleCodec
/// [`Codec<()>`]: crate::net::codec::Codec
#[macro_export]
macro_rules! enum_codec {
    (
        $(#[$attr:meta])*
        $enum_vis:vis enum $enum_name:ident {
            $(
                $(#[$variant_attr:meta])*
                $variant_name:ident
                $( { $( $(#[$field_attr:meta])* $field_name:ident : $field_ty:ty ),* $(,)? } )?
                $( = $discriminant:expr )?
            ),*
            $(,)?
        }
    ) => {
        $(#[$attr])*
        $enum_vis enum $enum_name {
            $(
                $(#[$variant_attr])*
                $variant_name $( { $( $(#[$field_attr])* $field_name : $field_ty, )* } )? $( = $discriminant )?,
            )*
        }

        const _: () = {

            /// The variants, numbered in their order.
            enum Index { $( $variant_name, )* }

            #[allow(unused_imports)]
            impl $crate::net::codec::SimpleCodec for $enum_name {
                fn write(&self, write: &mut dyn ::std::io::Write) -> ::std::io::Result<()> {
                    use $crate::net::codec::Codec;
                    match self {
                        $(
                            Self::$variant_name $( { $( $field_name, )* } )? => {
                                Codec::<()>::write(&(Index::$variant_name as u8), &mut *write, &())?;
                                $( $( Codec::<()>::write($field_name, &mut *write, &())?; )* )?
                            }
                        )*
                    }
                    Ok(())
                }
                fn read(read: &mut dyn ::std::io::Read) -> ::std::io::Result<Self> {
                    use $crate::net::codec::Codec;
                    let index = <u8 as Codec<()>>::read(&mut *read, &())?;
                    $(
                        if index == Index::$variant_name as u8 {
                            return Ok(Self::$variant_name $( { $( $field_name: Codec::<()>::read(&mut *read, &())?, )* } )?);
                        }
                    )*
                    Err(::std::io::Error::new(
                        ::std::io::ErrorKind::InvalidData,
                        format!("no such {}: {index}", stringify!($enum_name)),
                    ))
                }
            }

        };
    };
}

/// Define a structure and implement [`SimpleCodec`] for it: it is written as its fields, in
/// order, with nothing between them.
///
/// ```
/// use wgtk::struct_codec;
/// use wgtk::net::codec::SimpleCodec;
///
/// struct_codec! {
///     /// A player waiting for a battle.
///     #[derive(Debug, PartialEq)]
///     pub struct QueuedPlayer {
///         /// Its account's id.
///         pub account_id: u32,
///         /// Its name.
///         pub name: String,
///     }
/// }
///
/// let player = QueuedPlayer { account_id: 7, name: "Bob".to_string() };
/// let mut data = Vec::new();
/// player.write(&mut data).unwrap();
/// assert_eq!(data, [7, 0, 0, 0, 3, b'B', b'o', b'b']);
/// assert_eq!(QueuedPlayer::read(&mut &data[..]).unwrap(), player);
/// ```
///
/// Its fields are named, each of a [`Codec<()>`] type, which every [`SimpleCodec`] is.
///
/// For enumerations, see [`enum_codec!`].
///
/// [`enum_codec!`]: crate::enum_codec
/// [`SimpleCodec`]: crate::net::codec::SimpleCodec
/// [`Codec<()>`]: crate::net::codec::Codec
#[macro_export]
macro_rules! struct_codec {
    (
        $(#[$attr:meta])*
        $struct_vis:vis struct $struct_name:ident {
            $( $(#[$field_attr:meta])* $field_vis:vis $field_name:ident : $field_ty:ty ),*
            $(,)?
        }
    ) => {
        $(#[$attr])*
        $struct_vis struct $struct_name {
            $( $(#[$field_attr])* $field_vis $field_name : $field_ty,)*
        }

        #[allow(unused_imports, unused_variables)]
        impl $crate::net::codec::SimpleCodec for $struct_name {
            fn write(&self, write: &mut dyn ::std::io::Write) -> ::std::io::Result<()> {
                use $crate::net::codec::Codec;
                $( Codec::<()>::write(&self.$field_name, &mut *write, &())?; )*
                Ok(())
            }
            fn read(read: &mut dyn ::std::io::Read) -> ::std::io::Result<Self> {
                use $crate::net::codec::Codec;
                Ok(Self {
                    $( $field_name: Codec::<()>::read(&mut *read, &())?, )*
                })
            }
        }
    };
}


#[cfg(test)]
mod tests {

    use super::*;

    crate::enum_codec! {
        /// An enumeration with both kinds of variants.
        #[derive(Debug, PartialEq)]
        enum Shape {
            /// Alone.
            Point,
            /// With fields.
            Box {
                /// How wide it is.
                width: u16,
                /// Its name, if any.
                name: Option<String>,
            },
        }
    }

    crate::enum_codec! {
        /// An enumeration with numbers of its own.
        #[derive(Debug, PartialEq)]
        enum Team {
            /// Team one.
            One = 1,
            /// Team two.
            Two = 2,
        }
    }

    /// Maps are written as their entries, and read back.
    #[test]
    fn maps_round_trip() {

        let sorted = BTreeMap::from([(2u8, "b".to_string()), (1, "a".to_string())]);
        let mut data = Vec::new();
        Codec::write(&sorted, &mut data, &()).unwrap();
        assert_eq!(data, [2, 1, 1, b'a', 2, 1, b'b']);
        assert_eq!(<BTreeMap<u8, String> as Codec<()>>::read(&mut &data[..], &()).unwrap(), sorted);

        let map = HashMap::from_iter(sorted);
        data.clear();
        Codec::write(&map, &mut data, &()).unwrap();
        assert_eq!(<HashMap<u8, String> as Codec<()>>::read(&mut &data[..], &()).unwrap(), map);

    }

    /// Enumerations are written as the index of their variant, whatever its number, then its
    /// fields, and read back. An index too large isn't read.
    #[test]
    fn enums_round_trip() {

        let mut data = Vec::new();
        SimpleCodec::write(&Shape::Point, &mut data).unwrap();
        SimpleCodec::write(&Shape::Box { width: 3, name: None }, &mut data).unwrap();
        SimpleCodec::write(&Shape::Box { width: 4, name: Some("a".to_string()) }, &mut data).unwrap();
        SimpleCodec::write(&Team::Two, &mut data).unwrap();
        assert_eq!(data, [0, 1, 3, 0, 0, 1, 4, 0, 1, 1, b'a', 1]);

        let read = &mut &data[..];
        assert_eq!(<Shape as SimpleCodec>::read(read).unwrap(), Shape::Point);
        assert_eq!(<Shape as SimpleCodec>::read(read).unwrap(), Shape::Box { width: 3, name: None });
        assert_eq!(<Shape as SimpleCodec>::read(read).unwrap(), Shape::Box { width: 4, name: Some("a".to_string()) });
        assert_eq!(<Team as SimpleCodec>::read(read).unwrap(), Team::Two);
        assert_eq!(Team::One as u8, 1);
        assert!(<Team as SimpleCodec>::read(&mut &[2][..]).is_err());

    }

}
