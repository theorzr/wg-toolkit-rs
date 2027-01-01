//! What a program says of its entities, see [`Entity::register`], and how the app then makes and calls them without knowing
//! their type.

use std::collections::HashMap;
use std::marker::PhantomData;
use std::any::{Any, TypeId};
use std::io::{self, Read};
use std::fmt::Debug;
use std::sync::Arc;

use crate::app::entity::{
    bind_method, AnyEntity, BaseSide, BindError, ClientMethod, EntityId, EntityRef, MemberTable, Method, Property, ScriptMembers, Side,
};
use crate::app::dispatch::{EntityDispatch, ScriptDispatch};
use crate::app::db::AccountRecord;
use crate::app::io_invalid_data;
use crate::net::codec::Codec;
use crate::script::Value;

use super::{App, Ctx};


/// An entity of a base app: the struct itself, `Account` say, which the app holds and calls. Its methods and properties are
/// constants on it, see [`crate::app::entity`].
#[diagnostic::on_unimplemented(message = "`{Self}` is not an entity")]
pub trait Entity: Debug + Sized + 'static {

    /// What all the entities of the app share, see [`Ctx::state`].
    type State: Send + Sync + 'static;

    /// Its name in the game's files, or among ours, which the other bases know it by.
    const NAME: &'static str;

    /// Say what it has and which of its functions are called, when. Each member is then looked up in the game's files.
    fn register(entity: &mut Registration<Self>);

}

/// A dynamic component that the entity `E` may have: the struct itself, which the app holds as it does entities, and calls. Its
/// methods and properties are constants on it, used on its entity.
///
/// ```ignore
/// impl Component<Vehicle> for InfraredScanner {
///
///     const NAME: &'static str = "SightPointerComponent";
///
///     fn register(component: &mut Registration<Vehicle, Self>) {
///         component
///             .property(Self::STATUS)
///             .on(Self::TRY_ACTIVATE, Self::switch_on);
///     }
///
/// }
/// ```
///
/// - [`Ctx::add_component`] gives the app the one of an entity, which [`Ctx::component`] then reaches.
/// - [`Ctx::show_component`] gives it to the clients of its entity, with its properties. One that is only for them has no struct
///   to be held: its type, an empty enum, just stands for it.
/// - Its functions are given itself, its entity too if registered with [`Registration::on_entity`], and the context of its entity,
///   whose [`Ctx::me`] is that entity.
///
/// Any entity is a component of itself, so that its own members are used the same.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a component of `{E}`")]
pub trait Component<E: Entity>: Debug + Sized + 'static {

    /// Its name in the game's files.
    const NAME: &'static str;

    /// Whether it is the entity itself, which some functions of [`Registration`] refuse as they are compiled. Never given by a
    /// program.
    #[doc(hidden)]
    const IS_ENTITY: bool = false;

    /// Say what it has and which functions are called, when. Each member is then looked up in the game's files.
    fn register(component: &mut Registration<E, Self>);

}

impl<E: Entity> Component<E> for E {

    const NAME: &'static str = <E as Entity>::NAME;

    const IS_ENTITY: bool = true;

    fn register(entity: &mut Registration<E>) {
        <E as Entity>::register(entity);
    }

}

/// An entity that may have the component `C`: [`Component`] seen from the entity, for the functions of [`Ctx`] given a component by
/// its type alone, `ctx.component::<InfraredScanner>(vehicle)`: bound by [`Component`], they would need the entity's type too.
/// Never implemented by a program.
#[diagnostic::on_unimplemented(message = "`{C}` is not a component of `{Self}`")]
pub trait HasComponent<C: 'static>: Entity {}

impl<E: Entity, C: Component<E>> HasComponent<C> for E {}

/// An entity made from data, in two steps: what may block is first done with it off the app's thread, reading files or the
/// database, then the entity is made from what came out of that. What is told to it meanwhile waits for it.
///
/// ```text
///   Data ── load ──▶ Loaded ── from_data ──▶ the entity
///          (off the app's thread)   (on it, with its context)
/// ```
///
/// Its [`Entity::register`] says where the data comes from: [`Registration::from_data`] if from any base, with
/// [`Ctx::create_anywhere`], [`Registration::from_login`] if it is an account of the database, as its player logs in.
pub trait EntityData: Entity {

    /// What it is made from.
    type Data: Send + 'static;

    /// The same, with all that had to be read for it.
    type Loaded: Send + 'static;

    /// Read all that it needs, which may block. It isn't made if that fails.
    fn load(state: &Self::State, data: Self::Data) -> io::Result<Self::Loaded>;

    /// Make it. It is gone at once if that fails.
    fn from_data(ctx: &mut Ctx<Self>, loaded: Self::Loaded) -> io::Result<Self>;

}

/// The entity of the accounts, the only type of an app that is [`Registration::from_login`]: the first that a client which just
/// logged in is given, as it keeps what it needs of its account from it.
///
/// A client that goes straight back to the entity it was moved to before, see [`Ctx::move_client`], is given a virtual account
/// first: the client has it, and leaves it at once, but there is none here, nothing being loaded.
pub trait AccountEntity: EntityData<Data = AccountRecord> {

    /// Set the properties that a client is given it with, from its account: before it is made, or for a virtual one, which is
    /// never made.
    fn set_account_properties(ctx: &mut Ctx<Self>, account: &AccountRecord);

}

// =============== //
//    FUNCTIONS    //
// =============== //

/// A function of an entity: `fn(&mut E, &mut Ctx<E>, …the arguments)`, or of a component `C` of it,
/// `fn(&mut C, &mut Ctx<E>, …the arguments)`. It may fail with an [`io::Error`], then logged. Never named nor implemented by a
/// program.
#[diagnostic::on_unimplemented(message = "this function doesn't take the arguments of the method, {A}")]
pub trait Handler<E: Entity, A, Model = E>: 'static {
    /// Call it on this entity, or on this component.
    fn call(&self, model: &mut Model, ctx: &mut Ctx<'_, E>, args: A) -> io::Result<()>;
}

/// A function of a component `C` given its entity as well: `fn(&mut C, &mut E, &mut Ctx<E>, …the arguments)`. It may fail as a
/// [`Handler`]. Never named nor implemented by a program.
#[diagnostic::on_unimplemented(message = "this function doesn't take the entity then the arguments of the method, {A}")]
pub trait ComponentHandler<E: Entity, A, C>: 'static {
    /// Call it on this component of this entity.
    fn call(&self, component: &mut C, entity: &mut E, ctx: &mut Ctx<'_, E>, args: A) -> io::Result<()>;
}

/// A function making an entity: `fn(&mut Ctx<E>, …the arguments) -> E`, which may fail as well. Never named nor implemented
/// by a program.
#[diagnostic::on_unimplemented(message = "this function doesn't make the entity from {A}")]
pub trait Maker<E: Entity, A>: 'static {
    /// Call it.
    fn make(&self, ctx: &mut Ctx<'_, E>, args: A) -> io::Result<E>;
}

/// What a function gives, or an error in its place.
pub trait Outcome<T> {
    /// What it gives, or the error.
    fn into_result(self) -> io::Result<T>;
}

impl<T> Outcome<T> for T {
    fn into_result(self) -> io::Result<T> {
        Ok(self)
    }
}

impl<T> Outcome<T> for io::Result<T> {
    fn into_result(self) -> io::Result<T> {
        self
    }
}

macro_rules! impl_functions {
    ($($arg:ident)*) => {

        impl<F, R, E: Entity, Model, $($arg),*> Handler<E, ($($arg,)*), Model> for F
        where
            F: Fn(&mut Model, &mut Ctx<'_, E>, $($arg),*) -> R + 'static,
            R: Outcome<()>,
        {
            #[allow(non_snake_case)]
            fn call(&self, model: &mut Model, ctx: &mut Ctx<'_, E>, ($($arg,)*): ($($arg,)*)) -> io::Result<()> {
                self(model, ctx, $($arg),*).into_result()
            }
        }

        impl<F, R, E: Entity, C, $($arg),*> ComponentHandler<E, ($($arg,)*), C> for F
        where
            F: Fn(&mut C, &mut E, &mut Ctx<'_, E>, $($arg),*) -> R + 'static,
            R: Outcome<()>,
        {
            #[allow(non_snake_case)]
            fn call(&self, component: &mut C, entity: &mut E, ctx: &mut Ctx<'_, E>, ($($arg,)*): ($($arg,)*)) -> io::Result<()> {
                self(component, entity, ctx, $($arg),*).into_result()
            }
        }

        impl<F, R, E: Entity, $($arg),*> Maker<E, ($($arg,)*)> for F
        where
            F: Fn(&mut Ctx<'_, E>, $($arg),*) -> R + 'static,
            R: Outcome<E>,
        {
            #[allow(non_snake_case)]
            fn make(&self, ctx: &mut Ctx<'_, E>, ($($arg,)*): ($($arg,)*)) -> io::Result<E> {
                self(ctx, $($arg),*).into_result()
            }
        }

    };
}

impl_functions!();
impl_functions!(A0);
impl_functions!(A0 A1);
impl_functions!(A0 A1 A2);
impl_functions!(A0 A1 A2 A3);
impl_functions!(A0 A1 A2 A3 A4);
impl_functions!(A0 A1 A2 A3 A4 A5);
impl_functions!(A0 A1 A2 A3 A4 A5 A6);
impl_functions!(A0 A1 A2 A3 A4 A5 A6 A7);
impl_functions!(A0 A1 A2 A3 A4 A5 A6 A7 A8);

// ================== //
//    REGISTRATION    //
// ================== //

/// What is said of an entity `E`, or of its component `C`, as it is registered.
///
/// ```ignore
/// impl Entity for Account {
///
///     type State = BaseState;
///
///     const NAME: &'static str = "Account";
///
///     fn register(entity: &mut Registration<Self>) {
///         entity
///             .from_login()
///             .method(Self::onCmdResponse)
///             .on_client_ready(Self::client_ready)
///             .on(Self::doCmdStr, Self::command)
///             .on(Self::BATTLE_CREATED, Self::battle_created);
///     }
///
/// }
/// ```
///
/// It has three families of functions: what makes the entity, if [`Ctx::create`] doesn't, `from_…` and `global`; what it
/// has, `property`, `method` and `component`; when it is called, `on…`.
pub struct Registration<'a, E: Entity, C = E> {
    /// What is known of its type so far.
    ty: &'a mut EntityType<E>,
    /// The loaded script, which its members are looked up in.
    script: &'a ScriptDispatch,
    /// What is wrong so far.
    errors: &'a mut Vec<String>,
    /// What its members are of: the entity, or its component.
    owner: PhantomData<fn(C)>,
}

impl<'a, E: Entity, C: Component<E>> Registration<'a, E, C> {

    // -- What it has --

    /// A method of its clients that it calls.
    pub fn method<A>(&mut self, method: ClientMethod<C, A>) -> &mut Self {
        if let Some((members, dispatch)) = Self::members(self.ty, self.script, self.errors) {
            members.add_client_method(method.name(), method.types(), dispatch, self.errors);
        }
        self
    }

    /// A property that its clients see.
    pub fn property<V>(&mut self, property: Property<C, V>) -> &mut Self {
        if let Some((members, dispatch)) = Self::members(self.ty, self.script, self.errors) {
            members.add_property(property.name(), property.ty(), dispatch, self.errors);
        }
        self
    }

    // -- When it is called --

    /// This method of it is called: a base or cell one by its own client, a cluster one by any other entity. The function is
    /// its own.
    pub fn on<Caller: 'static, Callee: BaseSide, A: 'static>(
        &mut self,
        method: Method<C, Caller, Callee, A>,
        handler: impl Handler<E, A, C>,
    ) -> &mut Self {
        self.on_method(method, move |ctx, args| handler.call(ctx.my_model::<C>()?.get_mut(), ctx, args))
    }

    /// Same as [`Self::on`] for a method of a component, whose function is given the entity as well. The entity can't be
    /// reached otherwise meanwhile, as [`Ctx::entity`] would. It doesn't compile for an entity's own methods, which would be given
    /// it twice.
    pub fn on_entity<Caller: 'static, Callee: BaseSide, A: 'static>(
        &mut self,
        method: Method<C, Caller, Callee, A>,
        handler: impl ComponentHandler<E, A, C>,
    ) -> &mut Self {

        const { assert!(!C::IS_ENTITY, "an entity can't be given twice to a function of its own: use `on`") };

        self.on_method(method, move |ctx, args| {
            let mut component = ctx.my_model::<C>()?;
            let mut entity = ctx.my_model::<E>()?;
            handler.call(component.get_mut(), entity.get_mut(), ctx, args)
        })

    }

    /// This method of it is called, which `call` does.
    fn on_method<Caller: 'static, Callee: BaseSide, A: 'static>(
        &mut self,
        method: Method<C, Caller, Callee, A>,
        call: impl Fn(&mut Ctx<'_, E>, A) -> io::Result<()> + 'static,
    ) -> &mut Self {
        if method.side() == Side::Cluster {
            self.on_cluster(method, call);
        } else {
            self.on_client(method, call);
        }
        self
    }

    /// See [`Self::on`], for a cluster method.
    fn on_cluster<Caller: 'static, Callee: BaseSide, A: 'static>(
        &mut self,
        method: Method<C, Caller, Callee, A>,
        call: impl Fn(&mut Ctx<'_, E>, A) -> io::Result<()> + 'static,
    ) {

        let name = method.name();
        let handler: ClusterHandler<E> = Box::new(move |ctx, args| {
            let args = method.decode(args)?;
            call(ctx, args)
        });

        if self.ty.cluster_handlers.insert(name, handler).is_some() {
            self.errors.push(format!("cluster method {name} is registered twice"));
        }

    }

    /// See [`Self::on`], for a base or a cell method.
    fn on_client<Caller: 'static, Callee: BaseSide, A: 'static>(
        &mut self,
        method: Method<C, Caller, Callee, A>,
        call: impl Fn(&mut Ctx<'_, E>, A) -> io::Result<()> + 'static,
    ) {

        let name = method.name();
        let side = method.side();
        let Some((members, dispatch)) = Self::members(self.ty, self.script, self.errors) else { return };
        let type_id = members.script_type_id();

        let bound =
            if side == Side::Base {
                bind_method("base", name, method.types(), &dispatch.base_methods, self.errors)
            } else {
                bind_method("cell", name, method.types(), &dispatch.cell_methods, self.errors)
            };

        let Some(exposed_id) = bound else { return };
        let handler: ClientHandler<E> = Box::new(move |ctx, args| {
            let args = method.from_values(args)
                .ok_or_else(|| io_invalid_data(format_args!("the arguments of {name} aren't of its types")))?;
            call(ctx, args)
        });

        if self.ty.client_handlers.insert(ClientMember { type_id, side, exposed_id }, handler).is_some() {
            self.errors.push(format!("{side:?} method {name} is registered twice"));
        }

    }

    /// The members registered so far of this type, or of its component `C`, with their tables: none, an error being kept, if
    /// the script doesn't have it.
    fn members<'t>(
        ty: &'t mut EntityType<E>,
        script: &'a ScriptDispatch,
        errors: &mut Vec<String>,
    ) -> Option<(&'t mut MemberTable, &'a EntityDispatch)> {

        let members = ty.members.as_mut().and_then(|members| members.of_mut(TypeId::of::<C>()));
        let Some(members) = members else {
            let error = format!("the script has no {}", E::NAME);
            if TypeId::of::<C>() == TypeId::of::<E>() && !errors.contains(&error) {
                errors.push(error);
            }
            return None;
        };

        let dispatch = script.entity_from_id(members.script_type_id())?;
        Some((members, dispatch))

    }

}

impl<E: Entity> Registration<'_, E> {

    // -- What makes it --

    /// It is made from its data, see [`EntityData`], which any base creates it with, see [`Ctx::create_anywhere`]. Each is
    /// loaded on a worker thread, however long it takes.
    pub fn from_data(&mut self) -> &mut Self
    where
        E: EntityData<Data: Codec<()>>,
    {
        self.ty.data_loader = Some(Arc::new(|state, data| {
            let data = <E::Data as Codec<()>>::read(&mut &data[..] as &mut dyn Read, &())?;
            Ok(Box::new(E::load(state, data)?))
        }));
        self.ty.loaded = Some(Box::new(|ctx, loaded| {
            let loaded = loaded.downcast::<E::Loaded>().map_err(|_| other_type())?;
            E::from_data(ctx, *loaded)
        }));
        self
    }

    /// It is the entity of the accounts, see [`AccountEntity`], the only type of the app that is: made from its account as a
    /// player logs in, once no other base uses that account. The login is refused if that fails.
    ///
    /// An account is loaded once all the jobs asked about it before, with [`Ctx::run_apart`], are done: it is read with all that
    /// was written.
    pub fn from_login(&mut self) -> &mut Self
    where
        E: AccountEntity,
    {
        self.ty.login_loader = Some(Arc::new(|state, account| Ok(Box::new((account.clone(), E::load(state, account)?)))));
        self.ty.loaded = Some(Box::new(|ctx, loaded| {
            let loaded = loaded.downcast::<(AccountRecord, E::Loaded)>().map_err(|_| other_type())?;
            let (account, loaded) = *loaded;
            E::set_account_properties(ctx, &account);
            E::from_data(ctx, loaded)
        }));
        self.ty.account_properties_handler = Some(E::set_account_properties);
        self
    }

    /// There is only one of it in the cluster, found with [`Ctx::global`]. This function makes it as it is first called, and
    /// again on another base once it is gone: it is only to hold what those using it can tell it again.
    pub fn global(&mut self, maker: impl Maker<E, ()>) -> &mut Self {
        self.ty.global = Some(Box::new(move |ctx| maker.make(ctx, ())));
        self
    }

    // -- Its components --

    /// A component that it can have, see [`Component::register`]. It doesn't compile for the entity itself.
    pub fn component<C: Component<E>>(&mut self) -> &mut Self {

        const { assert!(!C::IS_ENTITY, "an entity can't be registered as a component of itself") };

        match &mut self.ty.members {
            Some(members) => {
                if let Err(error) = members.add_component(TypeId::of::<C>(), C::NAME, self.script) {
                    self.errors.push(error);
                }
            }
            None => self.errors.push(format!("the script has no {} for its component {}", <E as Entity>::NAME, C::NAME)),
        }

        C::register(&mut Registration {
            ty: &mut *self.ty,
            script: self.script,
            errors: &mut *self.errors,
            owner: PhantomData,
        });
        self

    }

    // -- When it is called --

    /// A tick ends, see [`TICK`]: its clients are told what changed right after.
    ///
    /// [`TICK`]: super::TICK
    pub fn on_tick(&mut self, handler: impl Handler<E, ()>) -> &mut Self {
        self.on_hook(Hook::Tick, handler)
    }

    /// Its client is here and on it: logged in, or come from another entity, see [`Ctx::move_client`]. It was just given
    /// the property values set until then.
    pub fn on_client_ready(&mut self, handler: impl Handler<E, ()>) -> &mut Self {
        self.on_hook(Hook::ClientReady, handler)
    }

    /// Its client is gone, or never came. It stays until it is destroyed: one that the client was moved to is played by the
    /// next one logging in to the account, see [`Ctx::move_client`].
    pub fn on_client_lost(&mut self, handler: impl Handler<E, ()>) -> &mut Self {
        self.on_hook(Hook::ClientLost, handler)
    }

    /// Its client stays: the entity that it was to play didn't take it, see [`Ctx::move_client`].
    pub fn on_client_kept(&mut self, handler: impl Handler<E, ()>) -> &mut Self {
        self.on_hook(Hook::ClientKept, handler)
    }

    /// Its player logged in again from another client: its own is disconnected right after, once sent what it is told here, as
    /// [`Self::on_client_lost`] then tells. The entity of an account is destroyed at once. One that a client was moved to stays:
    /// the other client comes to it.
    pub fn on_replaced(&mut self, handler: impl Handler<E, ()>) -> &mut Self {
        self.on_hook(Hook::Replaced, handler)
    }

    /// Its base drains, from now on or since before it was here: the base only stops once all its entities are gone. One that
    /// is to go on elsewhere creates itself again there, see [`Ctx::create_anywhere`], then destroys itself.
    pub fn on_drain(&mut self, handler: impl Handler<E, ()>) -> &mut Self {
        self.on_hook(Hook::Drain, handler)
    }

    /// An entity of its space, of this id, now is on its client, which from now on gets what that one gives.
    pub fn on_entered(&mut self, handler: impl Handler<E, (EntityId,)>) -> &mut Self {
        self.ty.entered_handler = Some(Box::new(move |entity, ctx, entered| handler.call(entity, ctx, (entered,))));
        self
    }

    /// An entity of the type `F` that it watched is gone, destroyed or lost with its base, see [`Ctx::watch`].
    pub fn on_gone<F: Entity>(&mut self, handler: impl Handler<E, (EntityRef<F>,)>) -> &mut Self {
        let handler: GoneHandler<E> = Box::new(move |entity, ctx, gone| {
            handler.call(entity, ctx, (EntityRef::new(gone.base(), gone.entity_id()),))
        });
        if self.ty.gone_handlers.insert(F::NAME, handler).is_some() {
            self.errors.push(format!("the end of a {} is registered twice", F::NAME));
        }
        self
    }

    /// This happens to it.
    fn on_hook(&mut self, hook: Hook, handler: impl Handler<E, ()>) -> &mut Self {
        if self.ty.hook_handlers.insert(hook, Box::new(move |entity, ctx| handler.call(entity, ctx, ()))).is_some() {
            self.errors.push(format!("{hook:?} is registered twice"));
        }
        self
    }

}

// =========== //
//    TYPES    //
// =========== //

/// What an entity is told of, but its calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Hook {
    /// See [`Registration::on_tick`].
    Tick,
    /// See [`Registration::on_client_ready`].
    ClientReady,
    /// See [`Registration::on_client_lost`].
    ClientLost,
    /// See [`Registration::on_client_kept`].
    ClientKept,
    /// See [`Registration::on_replaced`].
    Replaced,
    /// See [`Registration::on_drain`].
    Drain,
}

/// A method of an entity, or of a component of it, that its client calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientMember {
    /// The type of the entity, or of the component.
    pub type_id: u16,
    /// The side it is of.
    pub side: Side,
    /// Its exposed id.
    pub exposed_id: u16,
}

/// What an entity is made from once loaded, its [`EntityData::Loaded`].
pub type Loaded = Box<dyn Any + Send>;

/// What loads an entity from `Data`, given the app's state, see [`EntityData::load`].
pub type Loader<S, Data> = Arc<dyn Fn(&S, Data) -> io::Result<Loaded> + Send + Sync>;

/// A call of a cluster method, with its encoded arguments. It reaches what its function is of by itself.
type ClusterHandler<E> = Box<dyn Fn(&mut Ctx<'_, E>, &[u8]) -> io::Result<()>>;
/// A call of a base or cell method, of the entity or of a component. It reaches what its function is of by itself.
type ClientHandler<E> = Box<dyn Fn(&mut Ctx<'_, E>, Vec<Value>) -> io::Result<()>>;
/// See [`Hook`].
type HookHandler<E> = Box<dyn Fn(&mut E, &mut Ctx<'_, E>) -> io::Result<()>>;
/// See [`Registration::on_entered`].
type EnteredHandler<E> = Box<dyn Fn(&mut E, &mut Ctx<'_, E>, EntityId) -> io::Result<()>>;
/// See [`Registration::on_gone`].
type GoneHandler<E> = Box<dyn Fn(&mut E, &mut Ctx<'_, E>, EntityRef<AnyEntity>) -> io::Result<()>>;
/// See [`Registration::global`].
type GlobalMaker<E> = Box<dyn Fn(&mut Ctx<'_, E>) -> io::Result<E>>;
/// See [`EntityData::from_data`].
type LoadedMaker<E> = Box<dyn Fn(&mut Ctx<'_, E>, Loaded) -> io::Result<E>>;
/// See [`AccountEntity::set_account_properties`].
type AccountPropertiesHandler<E> = fn(&mut Ctx<'_, E>, &AccountRecord);

/// All that was said of an entity as it was registered.
pub struct EntityType<E: Entity> {
    /// Its members in the script, none if the clients know nothing of it.
    members: Option<ScriptMembers>,
    /// What makes it as it is first called, for the only one of its type.
    global: Option<GlobalMaker<E>>,
    /// What loads it from its data, encoded, created by any base.
    data_loader: Option<Loader<E::State, Vec<u8>>>,
    /// What loads it from its account as its player logs in, for the entity of the accounts.
    login_loader: Option<Loader<E::State, AccountRecord>>,
    /// What makes it once loaded, from either.
    loaded: Option<LoadedMaker<E>>,
    /// What sets the properties that a client is given it with, for the entity of the accounts.
    account_properties_handler: Option<AccountPropertiesHandler<E>>,
    /// Its cluster methods, by name.
    cluster_handlers: HashMap<&'static str, ClusterHandler<E>>,
    /// Its methods that its client calls, and those of its components.
    client_handlers: HashMap<ClientMember, ClientHandler<E>>,
    /// What else it is told.
    hook_handlers: HashMap<Hook, HookHandler<E>>,
    /// See [`Registration::on_entered`].
    entered_handler: Option<EnteredHandler<E>>,
    /// Its functions for the ends of what it watches, by the name of its type.
    gone_handlers: HashMap<&'static str, GoneHandler<E>>,
}

impl<E: Entity> EntityType<E> {

    /// Register it, its members being those of this script.
    pub fn new(script: &ScriptDispatch) -> Result<Self, BindError> {

        let mut ty = Self {
            members: script.entity_from_name(E::NAME).map(|(type_id, _)| ScriptMembers::new(TypeId::of::<E>(), type_id)),
            global: None,
            data_loader: None,
            login_loader: None,
            loaded: None,
            account_properties_handler: None,
            cluster_handlers: HashMap::new(),
            client_handlers: HashMap::new(),
            hook_handlers: HashMap::new(),
            entered_handler: None,
            gone_handlers: HashMap::new(),
        };

        let mut errors = Vec::new();
        E::register(&mut Registration {
            ty: &mut ty,
            script,
            errors: &mut errors,
            owner: PhantomData,
        });

        if errors.is_empty() { Ok(ty) } else { Err(BindError { entity: E::NAME, errors }) }

    }

}

/// An [`EntityType`], whatever its type is, of an app of the state `S`. The entities that it is given are of its type: their
/// functions run with the context of this id, the entity's own.
pub trait AnyEntityType<S> {

    /// See [`Entity::NAME`].
    fn name(&self) -> &'static str;

    /// Its members in the script, none if the clients know nothing of it.
    fn members(&self) -> Option<&ScriptMembers>;

    /// What loads it from its data, encoded, if any base may create it.
    fn data_loader(&self) -> Option<Loader<S, Vec<u8>>>;

    /// What loads it from its account as its player logs in, for the entity of the accounts.
    fn login_loader(&self) -> Option<Loader<S, AccountRecord>>;

    /// Whether there is only one in the cluster.
    fn is_global(&self) -> bool;

    /// Whether it has a function for this.
    fn has_hook(&self, hook: Hook) -> bool;

    /// Make the only one of its type.
    fn make_global(&self, app: &mut App<S>, entity_id: EntityId) -> io::Result<Box<dyn Any>>;

    /// Make one from what one of its loaders gave.
    fn make_loaded(&self, app: &mut App<S>, entity_id: EntityId, loaded: Loaded) -> io::Result<Box<dyn Any>>;

    /// Set the properties that a client is given it with, for the entity of the accounts, see
    /// [`AccountEntity::set_account_properties`].
    fn set_account_properties(&self, app: &mut App<S>, entity_id: EntityId, account: &AccountRecord);

    /// Another entity calls this cluster method of it.
    fn cluster_call(
        &self,
        app: &mut App<S>,
        entity_id: EntityId,
        method: &str,
        args: &[u8],
    ) -> io::Result<()>;

    /// Its client calls this method of it, or of one of its components.
    fn client_call(
        &self,
        app: &mut App<S>,
        entity_id: EntityId,
        member: ClientMember,
        args: Vec<Value>,
    ) -> io::Result<()>;

    /// This happens to it, which it may have no function for.
    fn hook(&self, entity: &mut dyn Any, app: &mut App<S>, entity_id: EntityId, hook: Hook) -> io::Result<()>;

    /// See [`Registration::on_entered`].
    fn entered(&self, entity: &mut dyn Any, app: &mut App<S>, entity_id: EntityId, entered: EntityId) -> io::Result<()>;

    /// See [`Registration::on_gone`], what is gone being of the type of this name.
    fn watched_gone(
        &self,
        entity: &mut dyn Any,
        app: &mut App<S>,
        entity_id: EntityId,
        type_name: &str,
        gone: EntityRef<AnyEntity>,
    ) -> io::Result<()>;

}

impl<E: Entity> AnyEntityType<E::State> for EntityType<E> {

    fn name(&self) -> &'static str {
        E::NAME
    }

    fn members(&self) -> Option<&ScriptMembers> {
        self.members.as_ref()
    }

    fn data_loader(&self) -> Option<Loader<E::State, Vec<u8>>> {
        self.data_loader.clone()
    }

    fn login_loader(&self) -> Option<Loader<E::State, AccountRecord>> {
        self.login_loader.clone()
    }

    fn is_global(&self) -> bool {
        self.global.is_some()
    }

    fn has_hook(&self, hook: Hook) -> bool {
        self.hook_handlers.contains_key(&hook)
    }

    fn make_global(&self, app: &mut App<E::State>, entity_id: EntityId) -> io::Result<Box<dyn Any>> {
        let maker = self.global.as_ref()
            .ok_or_else(|| io_invalid_data(format_args!("{} isn't the only one of its type", E::NAME)))?;
        Ok(Box::new(Ctx::run(app, entity_id, |ctx| maker(ctx))?))
    }

    fn make_loaded(&self, app: &mut App<E::State>, entity_id: EntityId, loaded: Loaded) -> io::Result<Box<dyn Any>> {
        let maker = self.loaded.as_ref()
            .ok_or_else(|| io_invalid_data(format_args!("nothing makes a {} from its data", E::NAME)))?;
        Ok(Box::new(Ctx::run(app, entity_id, |ctx| maker(ctx, loaded))?))
    }

    fn set_account_properties(&self, app: &mut App<E::State>, entity_id: EntityId, account: &AccountRecord) {
        if let Some(handler) = self.account_properties_handler {
            Ctx::run(app, entity_id, |ctx| handler(ctx, account));
        }
    }

    fn cluster_call(
        &self,
        app: &mut App<E::State>,
        entity_id: EntityId,
        method: &str,
        args: &[u8],
    ) -> io::Result<()> {
        let handler = self.cluster_handlers.get(method).ok_or_else(not_handled)?;
        Ctx::run(app, entity_id, |ctx| handler(ctx, args))
    }

    fn client_call(
        &self,
        app: &mut App<E::State>,
        entity_id: EntityId,
        member: ClientMember,
        args: Vec<Value>,
    ) -> io::Result<()> {
        let handler = self.client_handlers.get(&member).ok_or_else(not_handled)?;
        Ctx::run(app, entity_id, |ctx| handler(ctx, args))
    }

    fn hook(&self, entity: &mut dyn Any, app: &mut App<E::State>, entity_id: EntityId, hook: Hook) -> io::Result<()> {
        let Some(handler) = self.hook_handlers.get(&hook) else { return Ok(()) };
        let entity = entity.downcast_mut().ok_or_else(other_type)?;
        Ctx::run(app, entity_id, |ctx| handler(entity, ctx))
    }

    fn entered(
        &self,
        entity: &mut dyn Any,
        app: &mut App<E::State>,
        entity_id: EntityId,
        entered: EntityId,
    ) -> io::Result<()> {
        let Some(handler) = &self.entered_handler else { return Ok(()) };
        let entity = entity.downcast_mut().ok_or_else(other_type)?;
        Ctx::run(app, entity_id, |ctx| handler(entity, ctx, entered))
    }

    fn watched_gone(
        &self,
        entity: &mut dyn Any,
        app: &mut App<E::State>,
        entity_id: EntityId,
        type_name: &str,
        gone: EntityRef<AnyEntity>,
    ) -> io::Result<()> {
        let handler = self.gone_handlers.get(type_name).ok_or_else(not_handled)?;
        let entity = entity.downcast_mut().ok_or_else(other_type)?;
        Ctx::run(app, entity_id, |ctx| handler(entity, ctx, gone))
    }

}

/// The error of a type given an entity of another.
pub fn other_type() -> io::Error {
    io::Error::other("the entity is of another type")
}

/// The error of a call that nothing was registered for.
fn not_handled() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "no function is registered for it")
}
