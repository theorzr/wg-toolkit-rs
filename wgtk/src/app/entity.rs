//! What an entity is made of, for the apps and the program: its methods and properties, typed, and how they meet those of
//! a loaded script.
//!
//! A program declares the members it uses of an entity type as constants, usually on the struct that is the entity:
//!
//! ```ignore
//! impl Vehicle {
//!     pub const HEALTH: Property<Self, i16> = Property::new("health");
//!     pub const SHOW_SHOOTING: ClientMethod<Self, (u8, i8, u8)> = Method::client("showShooting");
//!     pub const SET_REMOTE_CAMERA: CellMethod<Self, (Value,)> = Method::cell("setRemoteCamera");
//! }
//! ```
//!
//! A constant is a name with types: what gives and takes it knows them, `ctx.set(vehicle, Vehicle::HEALTH, 900)`. Those of a
//! dynamic component are on the struct that is this one, see [`Component`]: they are used the same, on the entity,
//! `ctx.set(vehicle, OwnVehicle::TARGETING_INFO, …)`.
//!
//! [`Component`]: super::base::Component
//!
//! As the entity is registered, each member is looked up by its name in the loaded script and its types are checked, so
//! that a game version that renamed or retyped one fails at startup, naming it, rather than mid-battle. After that, calls
//! and property changes go by the indices found then.
//!
//! A dynamic component has the tables of an entity type. Clients get it over NRL, see the `Nrl*` elements of
//! [`super::client::element`]: the app numbers its nodes, and the clients knowing the entity get it at the end of the tick,
//! with every property given a value by then, then what changes of it, each tick.
//!
//! Values cross into the script as [`Value`]s, through [`ScriptType`], and are encoded by `Value`'s own codec, the one
//! decoding live traffic: a Rust type only has to convert, never to encode.

use std::io::{self, Read, Write};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::any::TypeId;
use std::sync::Arc;
use std::fmt;

use crate::script::{Field, ScriptArgs, ScriptType, Ty, TyKind, TypeDecl, Value};
use crate::util::io::{WgReadExt, WgWriteExt};
use crate::app::db::{AccountId, BaseId};
use crate::net::codec::{self, Codec};

use super::client::element::{
    encode_nested_path, EntityMethod, IndexedEntityProperty, NestedEntityProperty, NrlBody, NrlChild,
    NrlComponentData, NrlData, NrlIdList, NrlMessage, NrlNode, NrlUnlinkTreeFlag, NrlUpdateNodeFlag, PropertyPathConfig,
    SliceEntityProperty,
};
use super::dispatch::{EntityDispatch, MethodCall, MethodDef, ScriptDispatch};
use super::client::element::EntityPropertyPathStep as PathStep;
use super::outbox::ClientOutbox;
use super::io_invalid_data;
use super::slot::SlotKey;
use super::base::Entity;


/// How deep a value inside a property may be, see [`Property::field`]. Our choice.
const PROPERTY_MAX_DEPTH: usize = 4;
/// The root node every entity node goes under, which the client has from the start.
const ROOT_NODE: u16 = 1;
/// The first node id given, after the root's.
const FIRST_NODE: u16 = 2;

// ============= //
//    MEMBERS    //
// ============= //

/// Which program a method runs in, or which part of its entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The clients.
    Client,
    /// The base part of an entity, called by its own client.
    Base,
    /// The cell part of an entity, called by its own client.
    Cell,
    /// The entity, called by any other one of the cluster, which the game knows nothing of.
    Cluster,
}

/// The client, as the caller or the called side of a [`Method`].
pub enum Client {}

/// The base, as the caller or the called side of a [`Method`].
pub enum Base {}

/// The cell, as the called side of a [`Method`].
pub enum Cell {}

/// A called side that a base app has: its own, and the cell's, as it also holds the cell part of its entities.
pub trait BaseSide: 'static {}

impl BaseSide for Base {}
impl BaseSide for Cell {}

/// A method of `C`, a component or an entity, called by the side `Caller` on the side `Callee`, with the arguments `A`, a
/// tuple. It is one of [`ClientMethod`], [`BaseMethod`], [`CellMethod`] and [`ClusterMethod`].
pub struct Method<C, Caller, Callee, A> {
    /// Its name.
    name: &'static str,
    /// The side it is of.
    side: Side,
    /// How its arguments are given.
    codec: MethodCodec<A>,
    /// What it is of.
    types: PhantomData<fn(C, Caller) -> Callee>,
}

/// A method that a client has, called by the entity.
pub type ClientMethod<C, A> = Method<C, Base, Client, A>;
/// A method of the base side, called by the entity's own client.
pub type BaseMethod<C, A> = Method<C, Client, Base, A>;
/// A method of the cell side, called by the entity's own client.
pub type CellMethod<C, A> = Method<C, Client, Cell, A>;
/// A method of ours, of an entity and never of a component, called by any other entity of the cluster.
pub type ClusterMethod<E, A> = Method<E, Base, Base, A>;

/// How the arguments of a method are given.
enum MethodCodec<A> {
    /// As values of the script.
    Script {
        /// The type of each.
        types: &'static [TypeDecl],
        /// See [`ScriptArgs::into_values`].
        into_values: fn(A, &[Ty]) -> Vec<Value>,
        /// See [`ScriptArgs::from_values`].
        from_values: fn(Vec<Value>) -> Option<A>,
    },
    /// Encoded, between base apps.
    Cluster {
        /// See [`Codec::write`].
        write: fn(&A, &mut dyn Write, &()) -> io::Result<()>,
        /// See [`Codec::read`].
        read: fn(&mut dyn Read, &()) -> io::Result<A>,
    },
}

impl<C, A: ScriptArgs> Method<C, Base, Client, A> {

    /// The client method of this name.
    pub const fn client(name: &'static str) -> Self {
        Self::of_script(name, Side::Client)
    }

}

impl<C, A: ScriptArgs> Method<C, Client, Base, A> {

    /// The base method of this name.
    pub const fn base(name: &'static str) -> Self {
        Self::of_script(name, Side::Base)
    }

}

impl<C, A: ScriptArgs> Method<C, Client, Cell, A> {

    /// The cell method of this name.
    pub const fn cell(name: &'static str) -> Self {
        Self::of_script(name, Side::Cell)
    }

}

impl<E: Entity, A: Codec<()>> Method<E, Base, Base, A> {

    /// A method of ours of this name.
    pub const fn cluster(name: &'static str) -> Self {
        Self {
            name,
            side: Side::Cluster,
            codec: MethodCodec::Cluster { write: A::write, read: A::read },
            types: PhantomData,
        }
    }

}

impl<C, Caller, Callee, A: ScriptArgs> Method<C, Caller, Callee, A> {

    /// The method of this name and side in the script.
    const fn of_script(name: &'static str, side: Side) -> Self {
        Self {
            name,
            side,
            codec: MethodCodec::Script {
                types: A::TYPES,
                into_values: A::into_values,
                from_values: A::from_values,
            },
            types: PhantomData,
        }
    }

}

impl<C, Caller, Callee, A> Method<C, Caller, Callee, A> {

    /// Its name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The side it is of.
    pub fn side(&self) -> Side {
        self.side
    }

    /// The types of its arguments in the script, none for a method of ours.
    pub(super) fn types(&self) -> &'static [TypeDecl] {
        match self.codec {
            MethodCodec::Script { types, .. } => types,
            MethodCodec::Cluster { .. } => &[],
        }
    }

    /// These arguments as values of these types, those it was registered with: none for a method of ours.
    pub(super) fn into_values(self, args: A, tys: &[Ty]) -> Vec<Value> {
        match self.codec {
            MethodCodec::Script { into_values, .. } => into_values(args, tys),
            MethodCodec::Cluster { .. } => Vec::new(),
        }
    }

    /// The arguments back, if these values are.
    pub(super) fn from_values(self, values: Vec<Value>) -> Option<A> {
        match self.codec {
            MethodCodec::Script { from_values, .. } => from_values(values),
            MethodCodec::Cluster { .. } => None,
        }
    }

    /// These arguments encoded, to be sent to another base app.
    pub(super) fn encode(self, args: &A) -> io::Result<Vec<u8>> {
        match self.codec {
            MethodCodec::Cluster { write, .. } => {
                let mut data = Vec::new();
                write(args, &mut data, &())?;
                Ok(data)
            }
            MethodCodec::Script { .. } => Err(io_invalid_data(format_args!("{} isn't called between base apps", self.name))),
        }
    }

    /// The arguments that [`Self::encode`] encoded.
    pub(super) fn decode(self, mut data: &[u8]) -> io::Result<A> {
        match self.codec {
            MethodCodec::Cluster { read, .. } => read(&mut data, &()),
            MethodCodec::Script { .. } => Err(io_invalid_data(format_args!("{} isn't called between base apps", self.name))),
        }
    }

}

impl<C, Caller, Callee, A> Clone for Method<C, Caller, Callee, A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C, Caller, Callee, A> Copy for Method<C, Caller, Callee, A> {}

impl<A> Clone for MethodCodec<A> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<A> Copy for MethodCodec<A> {}

impl<C, Caller, Callee, A> fmt::Debug for Method<C, Caller, Callee, A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} method {}", self.side, self.name)
    }
}


/// A property of `C`, a component or an entity, or a value inside one, of the type `V`.
pub struct Property<C, V> {
    /// The property's name.
    name: &'static str,
    /// Where the value is inside the property, from it.
    path: [Option<PropertyStep>; PROPERTY_MAX_DEPTH],
    /// The value's type.
    ty: TypeDecl,
    /// See [`ScriptType::into_value`].
    into_value: fn(V, &Ty) -> Value,
    /// What it is of.
    types: PhantomData<fn(C)>,
}

/// A step to a value inside another.
#[derive(Debug, Clone, Copy)]
enum PropertyStep {
    /// To the field of this name of a dict.
    Field(&'static str),
    /// To the item of this index of an array.
    Item(usize),
}

impl<C, V: ScriptType> Property<C, V> {

    /// The property of this name.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            path: [None; PROPERTY_MAX_DEPTH],
            ty: TypeDecl::of::<V>(),
            into_value: V::into_value,
            types: PhantomData,
        }
    }

}

impl<C, V> Property<C, V> {

    /// This field of a dict: only it is then given to the clients.
    pub fn field<Inner: ScriptType>(self, field: Field<V, Inner>) -> Property<C, Inner> {
        self.inside(PropertyStep::Field(field.name()))
    }

    /// The value one step inside it.
    fn inside<Inner: ScriptType>(mut self, step: PropertyStep) -> Property<C, Inner> {

        let next = self.path.iter_mut()
            .find(|step| step.is_none())
            .expect("no property is that deep");

        *next = Some(step);

        Property {
            name: self.name,
            path: self.path,
            ty: TypeDecl::of::<Inner>(),
            into_value: Inner::into_value,
            types: PhantomData,
        }

    }

    /// The property's name.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The value's type.
    pub(super) fn ty(&self) -> TypeDecl {
        self.ty
    }

    /// Where the value is inside the property, from it.
    pub(super) fn path(&self) -> Vec<PathStep> {
        self.path.iter()
            .flatten()
            .map(|step| match *step {
                PropertyStep::Field(name) => PathStep::Field(Arc::from(name)),
                PropertyStep::Item(index) => PathStep::Index(index as u32),
            })
            .collect()
    }

    /// This value as one of this type, which its own was checked with.
    pub(super) fn into_value(self, value: V, ty: &Ty) -> Value {
        (self.into_value)(value, ty)
    }

    /// This value, inside the property, as one of this type, unless its own isn't that: only the property's was checked.
    pub(super) fn into_inner_value(self, value: V, ty: &Ty) -> io::Result<Value> {
        if (self.ty.check)(ty) {
            Ok(self.into_value(value, ty))
        } else {
            Err(io_invalid_data(format_args!("{self:?} isn't a {}", (self.ty.name)())))
        }
    }

}

impl<C, I: ScriptType> Property<C, Vec<I>> {

    /// The item of this index: only it is then given to the clients.
    pub fn at(self, index: usize) -> Property<C, I> {
        self.inside(PropertyStep::Item(index))
    }

}

impl<C, V> Clone for Property<C, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<C, V> Copy for Property<C, V> {}

impl<C, V> fmt::Debug for Property<C, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)?;
        for step in self.path.iter().flatten() {
            match step {
                PropertyStep::Field(name) => write!(f, ".{name}")?,
                PropertyStep::Item(index) => write!(f, "[{index}]")?,
            }
        }
        Ok(())
    }
}

// ================ //
//    REFERENCES    //
// ================ //

/// A reference to an entity, on any base app: an id with a type. The entity may be gone, which only shows as it is used: a
/// call to it is then lost.
///
/// It is the same wherever it is sent. That to an account, its base being known, is that of any player logged in to it there, one
/// after the other.
pub struct EntityRef<E: ?Sized> {
    /// The base it is on, for as long as it lives.
    base: BaseId,
    /// Its id there, which its clients know it by too.
    entity_id: EntityId,
    /// Its type.
    ty: PhantomData<fn(&E)>,
}

/// The type of a reference to an entity of any type.
pub enum AnyEntity {}

impl<E: ?Sized> EntityRef<E> {

    /// That to no entity: no base has the id 0.
    pub const NONE: Self = Self::new(BaseId(0), EntityId(0));

    /// That to the entity of this id on this base.
    pub const fn new(base: BaseId, entity_id: EntityId) -> Self {
        Self { base, entity_id, ty: PhantomData }
    }

    /// The base it is on.
    pub fn base(self) -> BaseId {
        self.base
    }

    /// Its id there, which its clients know it by too.
    pub fn entity_id(self) -> EntityId {
        self.entity_id
    }

    /// Whether it is to none: an entity that could not be created, say.
    pub fn is_none(self) -> bool {
        self == Self::NONE
    }

    /// The same, to an entity of any type.
    pub fn any(self) -> EntityRef<AnyEntity> {
        EntityRef::new(self.base, self.entity_id)
    }

}

impl<E: ?Sized> Clone for EntityRef<E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E: ?Sized> Copy for EntityRef<E> {}

impl<E: ?Sized> PartialEq for EntityRef<E> {
    fn eq(&self, other: &Self) -> bool {
        (self.base, self.entity_id) == (other.base, other.entity_id)
    }
}

impl<E: ?Sized> Eq for EntityRef<E> {}

impl<E: ?Sized> Hash for EntityRef<E> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.base, self.entity_id).hash(state);
    }
}

impl<E: ?Sized> fmt::Debug for EntityRef<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EntityRef({self})")
    }
}

impl<E: ?Sized> fmt::Display for EntityRef<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_none() {
            f.write_str("none")
        } else {
            write!(f, "{}:{}", self.base, self.entity_id)
        }
    }
}

impl<E: ?Sized> codec::SimpleCodec for EntityRef<E> {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        codec::SimpleCodec::write(&self.base, write)?;
        codec::SimpleCodec::write(&self.entity_id, write)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        let base = codec::SimpleCodec::read(read)?;
        let entity_id = codec::SimpleCodec::read(read)?;
        Ok(Self::new(base, entity_id))
    }

}

/// An entity's id as the protocol carries it, an `OBJECT_ID` say: in method arguments
/// and properties, where an [`EntityRef`] cannot go since the base of its
/// entity cannot be read back from a value. An entity has one on its base, unique there:
///
/// ```text
///   1              0x2000_0000        0x4000_0000                  0x7F00_0000        0xFFFF_FFFF
///   ├───────────────────┼───────────────────┼────────────────────────────┼──────────────────┤
///   │ created by one of │ created from      │ the accounts:              │ the client's own │
///   │ this base         │ anywhere: given   │ 0x4000_0000 + account id,  │ entities         │
///   │                   │ by the database   │ the same on every base     │ (never ours)     │
///   └───────────────────┴───────────────────┴────────────────────────────┴──────────────────┘
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityId(pub u32);

impl EntityId {

    /// The first of the entities created from anywhere, those before it being given by their base.
    /// Our choice.
    pub const FIRST_ANYWHERE: Self = Self(0x2000_0000);
    /// The first of the accounts, that of the account id 0. Our choice.
    pub const FIRST_ACCOUNT: Self = Self(0x4000_0000);
    /// The first of the client's own client-only entities: an entity of ours must have a
    /// lower one, or the client takes it for one of its own and never sends its base
    /// method calls.
    pub const FIRST_LOCAL: Self = Self(0x7F00_0000);

    /// The one a base's database gives after this one to an entity created there from anywhere. They start
    /// again after half a billion.
    pub fn next_of_anywhere(self) -> Self {
        let next = Self(self.0 + 1);
        if next.is_of_anywhere() { next } else { Self::FIRST_ANYWHERE }
    }

    /// That of the entity of this account, none if there are too many accounts.
    pub fn of_account(account_id: AccountId) -> Option<Self> {
        u32::try_from(account_id.0).ok()
            .and_then(|account_id| Self::FIRST_ACCOUNT.0.checked_add(account_id))
            .map(Self)
            .filter(|&id| id < Self::FIRST_LOCAL)
    }

    /// The account that it is the entity of, if it is one's.
    pub fn account_id(self) -> Option<AccountId> {
        (Self::FIRST_ACCOUNT..Self::FIRST_LOCAL).contains(&self)
            .then(|| AccountId(u64::from(self.0 - Self::FIRST_ACCOUNT.0)))
    }

    /// Whether it is one created from anywhere.
    pub fn is_of_anywhere(self) -> bool {
        (Self::FIRST_ANYWHERE..Self::FIRST_ACCOUNT).contains(&self)
    }

}

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl codec::SimpleCodec for EntityId {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        codec::SimpleCodec::write(&self.0, write)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        codec::SimpleCodec::read(read).map(Self)
    }

}

/// An `INT32` or a `UINT32`.
impl ScriptType for EntityId {
    fn check(ty: &Ty) -> bool {
        matches!(ty.unaliased_kind(), TyKind::Int32 | TyKind::UInt32)
    }
    fn into_value(self, ty: &Ty) -> Value {
        match ty.unaliased_kind() {
            TyKind::Int32 => Value::Int32(self.0 as i32),
            _ => Value::UInt32(self.0),
        }
    }
    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::Int32(id) => Some(Self(id as u32)),
            Value::UInt32(id) => Some(Self(id)),
            _ => None,
        }
    }
}

// ================== //
//    REGISTERED    //
// ================== //

/// Why an entity can't be registered: every member that doesn't match the loaded script, and what is said of it wrongly.
#[derive(Debug)]
pub struct BindError {
    /// The entity's name.
    pub entity: &'static str,
    /// What is wrong.
    pub errors: Vec<String>,
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "entity {} can't be registered: {}", self.entity, self.errors.join("; "))
    }
}

impl std::error::Error for BindError {}

/// The members registered of an entity type that the script has, and of its components.
#[derive(Debug)]
pub(super) struct ScriptMembers {
    /// The Rust type that is the entity.
    entity_type: TypeId,
    /// Those of the entity itself.
    entity: MemberTable,
    /// Those of each of its components, by the Rust type standing for it.
    components: HashMap<TypeId, ComponentTable>,
}

impl ScriptMembers {

    /// None registered yet, for the entity that this Rust type is, of this id in the script.
    pub fn new(entity_type: TypeId, type_id: u16) -> Self {
        Self { entity_type, entity: MemberTable::new(type_id), components: HashMap::new() }
    }

    /// Those of the entity itself.
    pub fn entity(&self) -> &MemberTable {
        &self.entity
    }

    /// Those of the entity itself if this Rust type is it, else of the component that it stands for.
    pub fn of(&self, owner: TypeId) -> Option<&MemberTable> {
        if owner == self.entity_type {
            Some(&self.entity)
        } else {
            self.components.get(&owner).map(|component| &component.members)
        }
    }

    /// See [`Self::of`].
    pub fn of_mut(&mut self, owner: TypeId) -> Option<&mut MemberTable> {
        if owner == self.entity_type {
            Some(&mut self.entity)
        } else {
            self.components.get_mut(&owner).map(|component| &mut component.members)
        }
    }

    /// The component that this Rust type stands for.
    pub fn component(&self, component: TypeId) -> Option<&ComponentTable> {
        self.components.get(&component)
    }

    /// Add the component that this Rust type stands for, of this name in the script. The client must have a class for it,
    /// for NRL to number it.
    pub fn add_component(&mut self, component: TypeId, name: &str, script: &ScriptDispatch) -> Result<(), String> {

        let type_id = script.entity_from_name(name)
            .map(|(type_id, _)| type_id)
            .ok_or_else(|| format!("no component {name}"))?;

        let nrl_type_id = script.component_nrl_id(type_id)
            .ok_or_else(|| format!("the client has no class for the component {name}"))?;

        self.components.insert(component, ComponentTable { members: MemberTable::new(type_id), nrl_type_id });
        Ok(())

    }

}

/// The members registered of a component, see [`ScriptMembers`].
#[derive(Debug)]
pub(super) struct ComponentTable {
    /// Its members.
    members: MemberTable,
    /// The id of its type for NRL.
    nrl_type_id: u16,
}

/// The members registered of an entity type or of a component type, each found in the script.
#[derive(Debug)]
pub(super) struct MemberTable {
    /// The id of the type.
    type_id: u16,
    /// The exposed id of each client method, by name.
    client_methods: HashMap<&'static str, u16>,
    /// The exposed id of each property, by name.
    properties: HashMap<&'static str, u16>,
}

impl MemberTable {

    /// None registered yet, for the type of this id.
    fn new(type_id: u16) -> Self {
        Self {
            type_id,
            client_methods: HashMap::new(),
            properties: HashMap::new(),
        }
    }

    /// The id of the type.
    pub fn script_type_id(&self) -> u16 {
        self.type_id
    }

    /// The exposed id of a client method registered.
    pub fn client_method(&self, name: &str) -> io::Result<u16> {
        self.client_methods.get(name).copied()
            .ok_or_else(|| io_invalid_data(format_args!("the client method {name} isn't registered")))
    }

    /// The exposed id of a property registered.
    pub fn property(&self, name: &str) -> io::Result<u16> {
        self.properties.get(name).copied()
            .ok_or_else(|| io_invalid_data(format_args!("the property {name} isn't registered")))
    }

    /// Register a client method, checking its types.
    pub fn add_client_method(&mut self, name: &'static str, types: &[TypeDecl], dispatch: &EntityDispatch, errors: &mut Vec<String>) {
        if let Some(exposed_id) = bind_method("client", name, types, &dispatch.client_methods, errors) {
            if self.client_methods.insert(name, exposed_id).is_some() {
                errors.push(format!("client method {name} is registered twice"));
            }
        }
    }

    /// Register a property, checking its type.
    pub fn add_property(&mut self, name: &'static str, ty: TypeDecl, dispatch: &EntityDispatch, errors: &mut Vec<String>) {

        let Some(exposed_id) = dispatch.properties.iter().position(|def| &*def.name == name) else {
            errors.push(format!("no client-visible property {name}"));
            return;
        };

        let def = &dispatch.properties[exposed_id];
        if !(ty.check)(&def.ty) {
            errors.push(format!("property {name} is a {}, not a {}", describe(&def.ty), (ty.name)()));
        }

        if self.properties.insert(name, exposed_id as u16).is_some() {
            errors.push(format!("property {name} is registered twice"));
        }

    }

}

/// The exposed id of a method of this kind in its dispatch table, if it is there, with an error for each of its arguments
/// that is of another type.
pub(super) fn bind_method(kind: &str, name: &str, types: &[TypeDecl], table: &[MethodDef], errors: &mut Vec<String>) -> Option<u16> {

    let Some(exposed_id) = table.iter().position(|def| &*def.name == name) else {
        errors.push(format!("no {kind} method {name}"));
        return None;
    };

    let def = &table[exposed_id];
    if def.args.len() != types.len() {
        errors.push(format!("{kind} method {name} takes {} arguments, not {}", def.args.len(), types.len()));
    }

    for (index, (ty, arg)) in def.args.iter().zip(types).enumerate() {
        if !(arg.check)(ty) {
            errors.push(format!("{kind} method {name} argument {index} is a {}, not a {}", describe(ty), (arg.name)()));
        }
    }

    Some(exposed_id as u16)

}

/// The error of a path leading to no value in this property.
fn no_value_at(path: &[PathStep], property: &str) -> io::Error {
    io_invalid_data(format_args!("no value at {path:?} in {property}"))
}

/// A type, briefly: its name, or its kind when it has none.
fn describe(ty: &Ty) -> String {
    match (ty.name(), ty.kind()) {
        ("", TyKind::Alias(inner)) => describe(inner),
        ("", TyKind::Dict(_)) => "FIXED_DICT".to_string(),
        ("", TyKind::Array(seq)) => format!("ARRAY of {}", describe(&seq.ty)),
        ("", TyKind::Tuple(seq)) => format!("TUPLE of {}", describe(&seq.ty)),
        ("", kind) => format!("{kind:?}"),
        (name, _) => name.to_string(),
    }
}

// ================ //
//    PROPERTIES    //
// ================ //

/// The property values of an entity, and where a change of them goes: to its own client, or to those knowing it.
pub(super) struct RawEntity<'a> {
    /// Its id.
    pub id: u32,
    /// Its client-visible property values, by exposed id, when known.
    pub properties: &'a mut [Option<Value>],
    /// The tables of its type.
    pub dispatch: &'a EntityDispatch,
    /// Where what it gives goes.
    pub sink: EntitySink<'a>,
}

/// Where what an entity gives its clients goes.
pub(super) enum EntitySink<'a> {
    /// Nowhere, no client having it yet: they are given its property values as they get it.
    Nowhere,
    /// The outbox of its own client, selecting it as its player.
    Client(&'a mut ClientOutbox),
    /// The events of the space of an entity in one, which go to the clients knowing it.
    Space(&'a mut Vec<EntityEvent>),
}

/// What an entity in a space gave its clients, for each of them to get at the end of the tick.
#[derive(Debug)]
pub(super) struct EntityEvent {
    /// The entity's id.
    pub entity_id: u32,
    /// Whether it goes to its own client only, rather than to every client knowing it.
    pub own_client: bool,
    /// What it gave.
    pub kind: EntityEventKind,
}

/// See [`EntityEvent`].
#[derive(Debug)]
pub(super) enum EntityEventKind {
    /// A call of a client method.
    Call {
        /// The method's exposed id.
        exposed_id: u16,
        /// Its arguments.
        args: Vec<Value>,
    },
    /// A property's value.
    Property {
        /// The property's exposed id.
        exposed_id: u16,
        /// Its value.
        value: Value,
    },
    /// A value inside a property, at a path from it, see [`RawEntity::set_property_at`].
    Nested {
        /// The property's exposed id.
        exposed_id: u16,
        /// The path from the property to the value.
        path: Vec<PathStep>,
        /// The value.
        value: Value,
        /// The property's value before, whose arrays' lengths the path is encoded by.
        before: Value,
    },
    /// A range of an array property replaced, see [`RawEntity::splice_property`].
    Slice {
        /// The property's exposed id.
        exposed_id: u16,
        /// The first element replaced.
        start: u32,
        /// The element after the last one replaced.
        end: u32,
        /// The elements in their place.
        values: Vec<Value>,
        /// The property's value before, whose length the range is encoded by.
        before: Value,
    },
}

impl EntityEventKind {

    /// Write it to an outbox, its entity already selected, against its entity type's
    /// tables.
    pub fn write(&self, out: &mut ClientOutbox, dispatch: &EntityDispatch) -> io::Result<()> {
        match self {
            &Self::Call { exposed_id, ref args } => {
                let name = Arc::clone(&dispatch.client_methods[exposed_id as usize].name);
                let call = EntityMethod {
                    call: MethodCall::Known { exposed_id, name, args: args.clone() },
                };
                out.write_selected(call, &dispatch.client_methods)
            }
            &Self::Property { exposed_id, ref value } => {
                out.write_selected(IndexedEntityProperty { exposed_id, value: value.clone() }, &dispatch.properties[..])
            }
            &Self::Nested { exposed_id, ref path, ref value, ref before } => {
                let name = Arc::clone(&dispatch.properties[exposed_id as usize].name);
                let values = HashMap::from([(Arc::clone(&name), before.clone())]);
                let config = PropertyPathConfig::with_values(&dispatch.properties, Some(&values));
                let path = std::iter::once(PathStep::Field(name)).chain(path.iter().cloned()).collect();
                out.write_selected(NestedEntityProperty::Known { path, value: value.clone() }, &config)
            }
            &Self::Slice { exposed_id, start, end, ref values, ref before } => {
                let name = Arc::clone(&dispatch.properties[exposed_id as usize].name);
                let live = HashMap::from([(Arc::clone(&name), before.clone())]);
                let config = PropertyPathConfig::with_values(&dispatch.properties, Some(&live));
                let slice = SliceEntityProperty::Known {
                    path: vec![PathStep::Field(name)],
                    start,
                    end,
                    values: values.clone(),
                };
                out.write_selected(slice, &config)
            }
        }
    }

}

impl RawEntity<'_> {

    /// Call a client method with these arguments, of its types.
    pub fn call_client(&mut self, exposed_id: u16, args: Vec<Value>) -> io::Result<()> {
        self.emit(EntityEventKind::Call { exposed_id, args }, false)
    }

    /// Set a property to this value of its type, and give it to the clients it is for.
    pub fn set_property(&mut self, exposed_id: u16, value: impl FnOnce(&Ty) -> Value) -> io::Result<()> {
        let def = &self.dispatch.properties[usize::from(exposed_id)];
        let value = value(&def.ty);
        self.properties[usize::from(exposed_id)] = Some(value.clone());
        self.emit(EntityEventKind::Property { exposed_id, value }, def.is_own_client())
    }

    /// Set a value inside a property, at the given path from it: its clients only get that value. The property must have a
    /// value, with the path in it.
    pub fn set_property_at(&mut self, exposed_id: u16, path: Vec<PathStep>, value: impl FnOnce(&Ty) -> io::Result<Value>) -> io::Result<()> {
        let def = &self.dispatch.properties[usize::from(exposed_id)];
        let value = value(ty_at(&def.ty, &path).ok_or_else(|| no_value_at(&path, &def.name))?)?;
        let before = replace_at(&mut self.properties[usize::from(exposed_id)], &path, value.clone())
            .ok_or_else(|| no_value_at(&path, &def.name))?;
        self.emit(EntityEventKind::Nested { exposed_id, path, value, before }, def.is_own_client())
    }

    /// Replace the elements `start..end` of an array property with these, a value of its type, as Python's
    /// `array[start:end] = values`: its clients only get that change. Without a range, they are appended to it, to an empty
    /// one if it has no value yet.
    pub fn splice_property(&mut self, exposed_id: u16, range: Option<(usize, usize)>, values: impl FnOnce(&Ty) -> Value) -> io::Result<()> {

        let def = &self.dispatch.properties[usize::from(exposed_id)];
        let property = &mut self.properties[usize::from(exposed_id)];
        let (start, end, values, before) = splice(property, range, values(&def.ty))
            .ok_or_else(|| io_invalid_data(format_args!("{range:?} is outside {}, or it is no array", def.name)))?;

        self.emit(EntityEventKind::Slice {
            exposed_id,
            start: start as u32,
            end: end as u32,
            values,
            before,
        }, def.is_own_client())

    }

    /// Give what an entity gave to its clients.
    fn emit(&mut self, kind: EntityEventKind, own_client: bool) -> io::Result<()> {
        match &mut self.sink {
            EntitySink::Nowhere => Ok(()),
            EntitySink::Client(out) => {
                out.select_player()?;
                kind.write(out, self.dispatch)
            }
            EntitySink::Space(events) => {
                events.push(EntityEvent { entity_id: self.id, own_client, kind });
                Ok(())
            }
        }
    }

}

/// The type of the value at this path from one of this type, if one may be there.
fn ty_at<'t>(ty: &'t Ty, path: &[PathStep]) -> Option<&'t Ty> {
    path.iter().try_fold(ty, |ty, step| match (ty.unaliased_kind(), step) {
        (TyKind::Dict(_), PathStep::Field(name)) => ty.dict_field(name),
        (TyKind::Array(seq) | TyKind::Tuple(seq), PathStep::Index(_)) => Some(&seq.ty),
        _ => None,
    })
}

/// Replace the value at this path inside this property, returning the whole property as it was: none if there is no value
/// there.
fn replace_at(property: &mut Option<Value>, path: &[PathStep], value: Value) -> Option<Value> {

    let root = property.as_mut()?;
    let before = root.clone();
    let slot = path.iter().try_fold(root, |value, step| match (value, step) {
        (Value::Dict(dict), PathStep::Field(name)) => dict.get_mut(name),
        (Value::Seq(items), PathStep::Index(index)) => items.get_mut(*index as usize),
        _ => None,
    })?;

    *slot = value;
    Some(before)

}

/// Replace this range of this array property with these values, or append them without one. It returns the range, the values
/// and the whole property as it was, none if it is no array or if the range is outside.
fn splice(property: &mut Option<Value>, range: Option<(usize, usize)>, values: Value) -> Option<(usize, usize, Vec<Value>, Value)> {

    let Value::Seq(values) = values else { return None };
    let Value::Seq(items) = property.get_or_insert_with(|| Value::Seq(Vec::new())) else { return None };
    let (start, end) = range.unwrap_or((items.len(), items.len()));
    if start > end || end > items.len() {
        return None;
    }

    let before = Value::Seq(items.clone());
    items.splice(start..end, values.iter().cloned());
    Some((start, end, values, before))

}

/// Mark the child at this index as present in a presence mask, see
/// [`ComponentState::create`].
fn mark_present(present: &mut [u8], index: usize) {
    present[index / 8] |= 1 << (index % 8);
}

/// Insert at `start` the packed length of what follows it in an update record.
fn insert_length(fragment: &mut Vec<u8>, start: usize) -> io::Result<()> {
    let mut prefix = [0; 4];
    let mut write = &mut prefix[..];
    write.write_packed_u24((fragment.len() - start) as u32)?;
    let len = 4 - write.len();
    fragment.splice(start..start, prefix[..len].iter().copied());
    Ok(())
}

// =================== //
//    ENCODED CALLS    //
// =================== //

/// A client method call encoded apart from any entity, for the client of an entity on
/// another app: the type of the entity it is for, the method's exposed id and its
/// arguments as the client gets them, the ids little-endian:
///
/// ```text
/// | type id: u16 | exposed id: u16 | arguments: Vec<u8> |
/// ```
///
/// Both ids are the game's, from its definition files, so they hold between apps
/// loading the same ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedCall {
    /// The type of the entity it is for.
    type_id: u16,
    /// The client method's exposed id, in that type's table.
    exposed_id: u16,
    /// Its arguments, encoded.
    args: Vec<u8>,
}

impl EncodedCall {

    /// A call of this client method, with these arguments of its types.
    pub(super) fn encode(type_id: u16, exposed_id: u16, args: &[Value], dispatch: &EntityDispatch) -> io::Result<Self> {
        let mut encoded = Vec::new();
        dispatch.client_methods[usize::from(exposed_id)].write_args(&mut encoded, args)?;
        Ok(Self { type_id, exposed_id, args: encoded })
    }

    /// The method's exposed id and its arguments, for an entity of the type of this id and of these tables: an error if it
    /// is for another.
    pub(super) fn decode(&self, type_id: u16, dispatch: &EntityDispatch) -> io::Result<(u16, Vec<Value>)> {

        if self.type_id != type_id {
            return Err(io_invalid_data(format_args!("the call is for an entity of type {}, not {type_id}", self.type_id)));
        }

        let def = dispatch.client_methods.get(usize::from(self.exposed_id))
            .ok_or_else(|| io_invalid_data(format_args!("no client method of exposed id {}", self.exposed_id)))?;
        let mut read = &self.args[..];
        let args = def.read_args(&mut read)?;
        if !read.is_empty() {
            return Err(io_invalid_data(format_args!("{} bytes left after the arguments of {}", read.len(), def.name)));
        }

        Ok((self.exposed_id, args))

    }

}

impl codec::SimpleCodec for EncodedCall {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_u16(self.type_id)?;
        write.write_u16(self.exposed_id)?;
        Codec::write(&self.args, write, &())
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        Ok(Self {
            type_id: read.read_u16()?,
            exposed_id: read.read_u16()?,
            args: Codec::read(read, &())?,
        })
    }

}

// ================ //
//    COMPONENTS    //
// ================ //

/// Who gets a component, of the clients knowing its entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Every one of them.
    AllClients,
    /// Its entity's own client only: the client of the entity itself, or of the one
    /// controlling it (see `EntityInit::controlled_by`).
    OwnClient,
}

/// A dynamic component of an entity: its type, its property values, and its NRL nodes once the entity is in a space.
#[derive(Debug)]
pub(super) struct ComponentState {
    /// Its type id, numbered as entity types are.
    type_id: u16,
    /// The id NRL gives its type.
    nrl_type_id: u16,
    /// Who gets it.
    audience: Audience,
    /// Its node, once in a space, its children's following it: one per property, one per client method,
    /// then one more.
    node: Option<u16>,
    /// Its property values, by index in its table, when given.
    values: Vec<Option<Value>>,
    /// What changed of it during the tick, in order.
    events: Vec<ComponentEvent>,
}

/// Something that changed of a component during the tick, see [`ComponentState`].
#[derive(Debug, PartialEq)]
enum ComponentEvent {
    /// A property was set, its value being the current one.
    Set {
        /// Its index.
        property: u16,
    },
    /// A value inside a property was set.
    SetAt {
        /// The property's index.
        property: u16,
        /// The path from the property to the value.
        path: Vec<PathStep>,
        /// The value.
        value: Value,
    },
    /// A client method was called.
    Call {
        /// Its index.
        method: u16,
        /// Its arguments.
        args: Vec<Value>,
    },
}

impl ComponentState {

    /// A new one, with no value yet, in no space.
    pub fn new(component: &ComponentTable, audience: Audience, script: &ScriptDispatch) -> io::Result<Self> {
        let type_id = component.members.type_id;
        let dispatch = script.entity_from_id(type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown component type: {type_id}")))?;
        Ok(Self {
            type_id,
            nrl_type_id: component.nrl_type_id,
            audience,
            node: None,
            values: vec![None; dispatch.properties.len()],
            events: Vec::new(),
        })
    }

    /// Give it nodes of the space its entity is now in.
    pub fn place(&mut self, nodes: &mut NrlNodeIds, script: &ScriptDispatch) -> io::Result<()> {
        self.node = Some(nodes.take(1 + self.values.len() + self.dispatch(script)?.client_methods.len() + 1)?);
        Ok(())
    }

    /// Its entity left its space: it has no node any longer.
    pub fn leave_space(&mut self) {
        self.node = None;
    }

    /// Its type id, numbered as entity types are.
    pub fn script_type_id(&self) -> u16 {
        self.type_id
    }

    /// Whether the given client gets it, if it is its entity's own client or not.
    pub fn is_for(&self, own: bool) -> bool {
        own || self.audience == Audience::AllClients
    }

    /// Call a client method with these arguments, of its types.
    pub fn call_client(&mut self, method: u16, args: Vec<Value>) {
        self.events.push(ComponentEvent::Call { method, args });
    }

    /// Set a property to this value of its type. Set again in the same tick, its clients only get its last value.
    pub fn set_property(&mut self, property: u16, value: impl FnOnce(&Ty) -> Value, script: &ScriptDispatch) -> io::Result<()> {
        let value = value(&self.dispatch(script)?.properties[usize::from(property)].ty);
        self.values[usize::from(property)] = Some(value);
        self.property_set(property);
        Ok(())
    }

    /// Set a value inside a property, at the given path from it: its clients only get that value. The property must have a
    /// value, with the path in it.
    pub fn set_property_at(
        &mut self,
        property: u16,
        path: Vec<PathStep>,
        value: impl FnOnce(&Ty) -> io::Result<Value>,
        script: &ScriptDispatch,
    ) -> io::Result<()> {

        let def = &self.dispatch(script)?.properties[usize::from(property)];
        let value = value(ty_at(&def.ty, &path).ok_or_else(|| no_value_at(&path, &def.name))?)?;
        replace_at(&mut self.values[usize::from(property)], &path, value.clone())
            .ok_or_else(|| no_value_at(&path, &def.name))?;

        self.events.push(ComponentEvent::SetAt { property, path, value });
        Ok(())

    }

    /// Replace elements of an array property, see [`RawEntity::splice_property`]: its clients get it whole.
    pub fn splice_property(
        &mut self,
        property: u16,
        range: Option<(usize, usize)>,
        values: impl FnOnce(&Ty) -> Value,
        script: &ScriptDispatch,
    ) -> io::Result<()> {

        let def = &self.dispatch(script)?.properties[usize::from(property)];
        splice(&mut self.values[usize::from(property)], range, values(&def.ty))
            .ok_or_else(|| io_invalid_data(format_args!("{range:?} is outside {}, or it is no array", def.name)))?;

        self.property_set(property);
        Ok(())

    }

    /// A property is to be given whole at the end of the tick, once.
    fn property_set(&mut self, property: u16) {
        let set = ComponentEvent::Set { property };
        if !self.events.contains(&set) {
            self.events.push(set);
        }
    }

    /// Forget what changed of it during the tick, every client having got it.
    pub fn end_tick(&mut self) {
        self.events.clear();
    }

    /// What its clients need to remove it once removed from the given slot, none if they don't have it.
    pub fn removed(&self, slot: SlotKey) -> Option<RemovedComponent> {
        Some(RemovedComponent { slot, node: self.node? })
    }

    /// The node its own client calls its cell methods through: its trailing child, see
    /// [`Self::create`].
    pub fn call_node(&self, script: &ScriptDispatch) -> io::Result<u16> {
        let dispatch = self.dispatch(script)?;
        Ok(self.node()? + (self.values.len() + dispatch.client_methods.len() + 1) as u16)
    }

    /// Its node, an error in no space.
    fn node(&self) -> io::Result<u16> {
        self.node.ok_or_else(|| io_invalid_data(format_args!("the component is in no space")))
    }

    /// Decode a call of one of its cell methods, an update of its call node, see
    /// [`Self::call_node`]: `[exposed id: u8][arguments]`.
    pub fn read_call(&self, script: &ScriptDispatch, mut data: &[u8]) -> io::Result<MethodCall> {

        let dispatch = self.dispatch(script)?;
        let exposed_id = u16::from(data.read_u8()?);
        let Some(def) = dispatch.cell_methods.get(usize::from(exposed_id)) else {
            return Ok(MethodCall::Unknown { exposed_id, data: data.to_vec() });
        };

        Ok(MethodCall::Known {
            exposed_id,
            name: Arc::clone(&def.name),
            args: def.read_args(&mut data)?,
        })

    }

    /// The NRL message creating it under its entity's node, with every property given a
    /// value. Its method children all carry their method, in table order.
    pub fn create(&self, entity_node: u16, script: &ScriptDispatch) -> io::Result<NrlMessage> {

        let dispatch = self.dispatch(script)?;
        let methods = dispatch.client_methods.len();
        let count = self.values.len() + methods + 1;
        let node = self.node()?;
        let ids: Vec<u32> = (1..=count as u32).map(|i| u32::from(node) + i).collect();

        // The children present, in order, each with a bit in the presence mask.
        let mut present = vec![0u8; count.div_ceil(8)];
        let mut children = Vec::new();
        for (index, value) in self.values.iter().enumerate() {
            if let Some(value) = value {
                mark_present(&mut present, index);
                children.push((ids[index], NrlChild::Property {
                    name: Arc::clone(&dispatch.properties[index].name),
                    value: value.clone(),
                }));
            }
        }
        for (method_index, def) in dispatch.client_methods.iter().enumerate() {
            let index = self.values.len() + method_index;
            mark_present(&mut present, index);
            children.push((ids[index], NrlChild::Method {
                name: Arc::clone(&def.name),
                method_index: method_index as u32,
            }));
        }

        mark_present(&mut present, count - 1);
        children.push((ids[count - 1], NrlChild::Trailing));

        Ok(NrlMessage {
            node_id: node,
            body: NrlBody::CreateNode {
                parent_id: entity_node,
                node: NrlNode::DynComponent {
                    component_type_id: self.nrl_type_id,
                    name: String::new(),
                    data: Some(NrlComponentData::encode(script, self.nrl_type_id, children)?),
                    children: NrlIdList::new(node.into(), ids, Some(present)),
                },
            },
        })

    }

    /// Write what changed of it during the tick to a client. Just created on it, it has
    /// its properties already, and only gets its calls.
    pub fn write_events(&self, out: &mut ClientOutbox, script: &ScriptDispatch, created: bool) -> io::Result<()> {

        let dispatch = self.dispatch(script)?;

        for event in &self.events {

            // An update record, `[node id: u16 big-endian][update]`, goes to the client's
            // NRL buffer, then a flag applies it.
            let fragment = match *event {
                ComponentEvent::Set { .. } if created => continue,
                ComponentEvent::Set { property } => {

                    let def = &dispatch.properties[usize::from(property)];
                    let value = self.values[usize::from(property)].as_ref().expect("set");
                    let mut fragment = self.record(property)?;

                    if def.volatile || !def.ty.is_nestable() {
                        value.write(&mut fragment, &def.ty)?;
                    } else {
                        // `[kind 0: the whole value][packed length][value]`.
                        fragment.push(0);
                        let start = fragment.len();
                        value.write(&mut fragment, &def.ty)?;
                        insert_length(&mut fragment, start)?;
                    }

                    fragment

                }
                ComponentEvent::SetAt { .. } if created => continue,
                ComponentEvent::SetAt { property, ref path, ref value } => {

                    // `[kind 2: a value inside][packed length][path][value]`, the path
                    // starting at the component's property table. Its `Array` lengths
                    // come from the property's value.
                    let name = &dispatch.properties[usize::from(property)].name;
                    let current = self.values[usize::from(property)].clone().expect("set");
                    let values = HashMap::from([(Arc::clone(name), current)]);
                    let full_path: Vec<PathStep> = std::iter::once(PathStep::Field(Arc::clone(name)))
                        .chain(path.iter().cloned())
                        .collect();

                    let mut fragment = self.record(property)?;
                    fragment.push(2);
                    let start = fragment.len();
                    encode_nested_path(&dispatch.properties, &values, &full_path, value, &mut fragment)?;
                    insert_length(&mut fragment, start)?;
                    fragment

                }
                ComponentEvent::Call { method, ref args } => {
                    let mut fragment = self.record(self.values.len() as u16 + method)?;
                    dispatch.client_methods[usize::from(method)].write_args(&mut fragment, args)?;
                    fragment
                }
            };

            out.write_simple(NrlData { fragment })?;
            out.write_simple(NrlUpdateNodeFlag)?;

        }

        Ok(())

    }

    /// An update record's start: the node id of its child at the given index, see
    /// [`Self::create`].
    fn record(&self, child: u16) -> io::Result<Vec<u8>> {
        Ok((self.node()? + 1 + child).to_be_bytes().to_vec())
    }

    /// The tables of its type.
    fn dispatch<'s>(&self, script: &'s ScriptDispatch) -> io::Result<&'s EntityDispatch> {
        script.entity_from_id(self.type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown component type: {}", self.type_id)))
    }

}

/// A component removed during the tick, which its clients still have.
#[derive(Debug, Clone, Copy)]
pub(super) struct RemovedComponent {
    /// Its place among its entity's.
    pub slot: SlotKey,
    /// The node it had.
    node: u16,
}

impl RemovedComponent {

    /// Write its removal to a client: its node's id goes to the client's NRL buffer, then
    /// a flag unlinks that node and its children, as captured for a fire put out.
    pub fn write(&self, out: &mut ClientOutbox) -> io::Result<()> {
        out.write_simple(NrlData { fragment: self.node.to_be_bytes().to_vec() })?;
        out.write_simple(NrlUnlinkTreeFlag)
    }

}

/// The NRL node ids of a space's entities and components, never reused: an id the
/// client may still have is not given again, see `App`.
#[derive(Debug)]
pub(super) struct NrlNodeIds {
    /// The next one given.
    next: u16,
}

impl Default for NrlNodeIds {
    fn default() -> Self {
        Self { next: FIRST_NODE }
    }
}

impl NrlNodeIds {

    /// The first of `count` consecutive new ids.
    pub fn take(&mut self, count: usize) -> io::Result<u16> {
        let first = self.next;
        self.next = u16::try_from(count).ok()
            .and_then(|count| first.checked_add(count))
            .ok_or_else(|| io_invalid_data(format_args!("no NRL node id left in the space")))?;
        Ok(first)
    }

}

/// The NRL message creating an entity's node.
pub(super) fn create_entity_node(entity_id: u32, node: u16) -> NrlMessage {
    NrlMessage {
        node_id: node,
        body: NrlBody::CreateNode {
            parent_id: ROOT_NODE,
            node: NrlNode::Entity { entity_id },
        },
    }
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::script::{PropertyFlags, TyDict, TyDictProp, TySeq, TySystem};
    use crate::net::element::ElementLength;
    use crate::app::dispatch::PropertyDef;
    use crate::app::base::Registration;

    use super::*;

    crate::script_dict! {
        #[derive(Debug, Clone, PartialEq)]
        pub struct Marker {
            pub gunPosition: Vec3,
            pub dispersion: f32,
        }
    }

    impl Marker {
        const DISPERSION: Field<Self, f32> = Field::new("dispersion");
        const DISPERSION_AS_INT: Field<Self, u8> = Field::new("dispersion");
    }

    /// An entity with some of the members of [`dispatch`].
    #[derive(Debug)]
    struct Tank;

    impl Entity for Tank {
        type State = ();
        const NAME: &'static str = "Tank";
        fn register(_entity: &mut Registration<Self>) {}
    }

    impl Tank {
        const SHOW_SHOOTING: ClientMethod<Self, (u8, i8)> = Method::client("showShooting");
        const SET_MARKER: ClientMethod<Self, (Marker,)> = Method::client("setMarker");
        const VEHICLE_MOVE_WITH: CellMethod<Self, (u8,)> = Method::cell("vehicle_moveWith");
        const HEALTH: Property<Self, i16> = Property::new("health");
        const STICKERS: Property<Self, Vec<u8>> = Property::new("stickers");
        const MARKERS: Property<Self, Vec<Marker>> = Property::new("markers");
        const MOVE: ClusterMethod<Self, (u32, String)> = Method::cluster("move");
    }

    fn method(name: &str, args: Vec<Ty>) -> MethodDef {
        MethodDef {
            name: name.into(),
            args,
            length: ElementLength::Variable8,
        }
    }

    fn property(name: &str, ty: Ty, flags: PropertyFlags) -> PropertyDef {
        PropertyDef {
            name: name.into(),
            ty,
            length: ElementLength::Variable8,
            flags,
            volatile: false,
            detail_level: None,
        }
    }

    fn dispatch() -> EntityDispatch {
        let mut tys = TySystem::default();
        let u8_ty = tys.register(None, TyKind::UInt8);
        let i8_ty = tys.register(None, TyKind::Int8);
        let i16_ty = tys.register(None, TyKind::Int16);
        let f32_ty = tys.register(None, TyKind::Float32);
        let vec3_ty = tys.register(None, TyKind::Vector3);
        let marker_ty = tys.register(None, TyKind::Dict(TyDict { allow_none: false, properties: vec![
            TyDictProp {
                name: "gunPosition".into(),
                ty: vec3_ty,
                default: None,
            },
            TyDictProp {
                name: "dispersion".into(),
                ty: f32_ty,
                default: None,
            },
        ] }));
        let stickers_ty = tys.register(None, TyKind::Array(TySeq { ty: u8_ty.clone(), size: None }));
        let markers_ty = tys.register(None, TyKind::Array(TySeq { ty: marker_ty.clone(), size: None }));
        let empty = tys.register(None, TyKind::Dict(TyDict::default()));
        EntityDispatch {
            base_methods: Vec::new(),
            cell_methods: vec![
                method("other", vec![]),
                method("vehicle_moveWith", vec![u8_ty.clone()]),
            ],
            // The calls' exposed ids are not their declaration order.
            client_methods: vec![
                method("setMarker", vec![marker_ty]),
                method("showShooting", vec![u8_ty, i8_ty]),
            ],
            properties: vec![
                property("health", i16_ty, PropertyFlags::AllClients),
                property("markers", markers_ty, PropertyFlags::AllClients),
                property("stickers", stickers_ty, PropertyFlags::AllClients),
            ],
            data_ty: empty.clone(),
            cell_data_ty: empty.clone(),
            cell_components_data_ty: empty,
            static_components_count: 0,
        }
    }

    /// Members are found by name whatever their exposed ids, and what doesn't match is told, all of it.
    #[test]
    fn binds_by_name() {

        let dispatch = dispatch();
        let mut members = MemberTable::new(7);
        let mut errors = Vec::new();
        members.add_client_method(Tank::SHOW_SHOOTING.name(), Tank::SHOW_SHOOTING.types(), &dispatch, &mut errors);
        members.add_client_method(Tank::SET_MARKER.name(), Tank::SET_MARKER.types(), &dispatch, &mut errors);
        members.add_property(Tank::HEALTH.name(), Tank::HEALTH.ty(), &dispatch, &mut errors);
        members.add_property(Tank::MARKERS.name(), Tank::MARKERS.ty(), &dispatch, &mut errors);
        let moved = Tank::VEHICLE_MOVE_WITH;
        assert_eq!(bind_method("cell", moved.name(), moved.types(), &dispatch.cell_methods, &mut errors), Some(1));
        assert_eq!(errors, [""; 0]);
        assert_eq!(members.client_method("showShooting").unwrap(), 1);
        assert_eq!(members.property("markers").unwrap(), 1);
        assert!(members.property("stickers").is_err(), "not registered");

        members.add_client_method("showShooting", <(u16, i8)>::TYPES, &dispatch, &mut errors);
        members.add_client_method("missing", &[], &dispatch, &mut errors);
        members.add_property("stickers", TypeDecl::of::<i16>(), &dispatch, &mut errors);
        assert_eq!(errors.len(), 4, "{errors:?}");
        assert!(errors[0].contains("showShooting argument 0"));
        assert!(errors[1].contains("showShooting is registered twice"));
        assert!(errors[2].contains("no client method missing"));
        assert!(errors[3].contains("stickers is a"));

    }

    /// Appending to an array property, then setting an element, or a field of one, gives its clients those changes only, and
    /// keeps them in its value, which a client that gets it later is created with.
    #[test]
    fn keeps_its_spliced_and_nested_changes() {

        let dispatch = dispatch();
        let mut properties = vec![None, None, None];
        let mut events = Vec::new();
        let mut tank = RawEntity {
            id: 1,
            properties: &mut properties,
            dispatch: &dispatch,
            sink: EntitySink::Space(&mut events),
        };

        tank.splice_property(2, None, |ty| Tank::STICKERS.into_value(vec![7], ty)).unwrap();
        tank.splice_property(2, None, |ty| Tank::STICKERS.into_value(vec![8], ty)).unwrap();
        tank.set_property_at(2, Tank::STICKERS.at(0).path(), |ty| Tank::STICKERS.at(0).into_inner_value(9, ty)).unwrap();
        assert!(tank.splice_property(2, Some((1, 3)), |ty| Tank::STICKERS.into_value(vec![8], ty)).is_err());

        let marker = Marker { gunPosition: Vec3::ZERO, dispersion: 0.5 };
        tank.set_property(1, |ty| Tank::MARKERS.into_value(vec![marker], ty)).unwrap();
        let dispersion = Tank::MARKERS.at(0).field(Marker::DISPERSION);
        assert_eq!(format!("{dispersion:?}"), "markers[0].dispersion");
        tank.set_property_at(1, dispersion.path(), |ty| dispersion.into_inner_value(0.25, ty)).unwrap();
        assert!(tank.set_property_at(1, Tank::MARKERS.at(1).path(), |_| Ok(Value::None)).is_err());

        let as_int = Tank::MARKERS.at(0).field(Marker::DISPERSION_AS_INT);
        assert!(tank.set_property_at(1, as_int.path(), |ty| as_int.into_inner_value(1, ty)).is_err());

        assert_eq!(properties[2], Some(Value::Seq(vec![Value::UInt8(9), Value::UInt8(8)])));
        let markers = Vec::<Marker>::from_value(properties[1].clone().unwrap()).unwrap();
        assert_eq!(markers[0].dispersion, 0.25);
        assert!(matches!(&events[..], [
            EntityEvent { kind: EntityEventKind::Slice { exposed_id: 2, start: 0, end: 0, .. }, .. },
            EntityEvent { kind: EntityEventKind::Slice { exposed_id: 2, start: 1, end: 1, .. }, .. },
            EntityEvent { kind: EntityEventKind::Nested { exposed_id: 2, .. }, .. },
            EntityEvent { kind: EntityEventKind::Property { exposed_id: 1, .. }, .. },
            EntityEvent { kind: EntityEventKind::Nested { exposed_id: 1, .. }, .. },
        ]), "{events:?}");

    }

    /// A call encoded on a base is read back on another, but for an entity of another type.
    #[test]
    fn encodes_calls_apart_from_entities() {

        let dispatch = dispatch();
        let args = Tank::SHOW_SHOOTING.into_values((3, -1), &dispatch.client_methods[1].args);
        let call = EncodedCall::encode(7, 1, &args, &dispatch).unwrap();

        let mut data = Vec::new();
        call.write(&mut data, &()).unwrap();
        assert_eq!(data, [7, 0, 1, 0, 2, 3, 0xFF]);
        assert_eq!(EncodedCall::read(&mut &data[..], &()).unwrap(), call);
        assert_eq!(call.decode(7, &dispatch).unwrap(), (1, args.clone()));
        assert_eq!(Tank::SHOW_SHOOTING.from_values(args), Some((3, -1)));
        assert!(call.decode(8, &dispatch).is_err());

    }

    /// The arguments of our own methods read back as sent, and those of the game's aren't sent.
    #[test]
    fn encodes_cluster_calls() {
        let data = Tank::MOVE.encode(&(7, "here".to_string())).unwrap();
        assert_eq!(Tank::MOVE.decode(&data).unwrap(), (7, "here".to_string()));
        assert!(Tank::MOVE.decode(&data[..3]).is_err());
        assert!(Tank::SHOW_SHOOTING.encode(&(3, -1)).is_err());
    }

    #[test]
    fn dict_round_trips() {
        let dispatch = dispatch();
        let ty = &dispatch.client_methods[0].args[0];
        assert!(Marker::check(ty));
        let marker = Marker {
            gunPosition: Vec3::new(1.0, 2.0, 3.0),
            dispersion: 0.5,
        };
        let value = marker.clone().into_value(ty);
        assert!(ty.is_instance(&value));
        assert_eq!(Marker::from_value(value), Some(marker));
    }

}
