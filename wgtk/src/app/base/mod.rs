//! Base application where clients send all their requests.
//!
//! All of a program is in its entities: a struct each, `Account` say, implementing [`Entity`], whose
//! [`Entity::register`] says what it has and which of its functions are called, when. The app makes them, calls them, gives
//! what they tell to the clients or to the other bases, and creates them there. A function of theirs is lent a
//! [`Ctx`] for that, and never knows of the network:
//!
//! ```text
//!   base A                                              base B
//!   Account::command(&mut self, ctx, …)
//!     ctx.call(ctx.global::<RandomQueue>(),
//!              RandomQueue::ENTER,
//!              (ctx.me(), vehicle))   ── ClusterCall ──▶ RandomQueue::enter(&mut self, ctx, account, vehicle)
//!                                                         ctx.call(account, Account::QUEUE_JOINED, ())
//!   Account::queue_joined(&mut self, ctx)  ◀── ClusterCall ──
//! ```
//!
//! An [`EntityRef`] is all it takes to call an entity, on any base: the same one wherever it is sent.
//!
//! It also holds the cell part of entities: there is no cell app, each base does both. An
//! entity gets into a space with its cell part, its position and how clients see it. A
//! client whose entity is in a space has a witness of what it knows of that space: each
//! tick, see [`TICK`], it is told what entered or left its area of interest, where the
//! entities it knows moved, and what changed of them. An app holds any number of spaces, a
//! game in each say, which never see each other, and games scale by running on apps of
//! their own, which their clients are moved to.
//!
//! # How entities live
//!
//! | Made with | Lives |
//! |---|---|
//! | [`Ctx::create`], from the struct | with its creator, on its base |
//! | [`Ctx::create_anywhere`], from its data, see [`EntityData`] | on its own, on the least loaded base |
//! | [`Registration::global`], as it is first called | on its own, the only one of its type |
//! | [`Registration::from_login`], from its account, see [`AccountEntity`] | until its client goes to another entity, another one logs in to it, or it ends |
//!
//! An entity made from data is first loaded, off the app's thread, reading files say, then made on it.
//!
//! # What takes long
//!
//! The functions of the entities all run on the app's thread, one at a time: a slow one delays every entity and client of the
//! base. What may block or take long is done by its worker threads instead, by either loading an entity from its data, or
//! asking for a job with [`Ctx::run_apart`].
//!
//! Any ends with [`Ctx::destroy`], on the base it was made on: an entity never moves. One having to know of the end of another
//! watches it, see [`Ctx::watch`]: it is told once that one is destroyed, or lost with its base.
//!
//! # Where they are
//!
//! There is no central process: the bases call each other directly. An [`EntityRef`] is the base of an entity
//! and its [`EntityId`] there, so that calling it takes nothing else. The database only knows what no reference tells: where
//! the only entity of a type is, and on which base each account is. In the diagrams below:
//!
//! - `──▶` is a message from a base to another, an element sent over UDP on their peer sockets:
//!   `ClusterCall`, `ClusterCreate`…
//! - `╌╌▶` is a query to the database, with its answer.
//! - The rest is what happens on a base: an entity asking something through its [`Ctx`], or being
//!   called by the app. Nothing is sent.
//!
//! An entity calls the only one of a type, a queue here, that no base has yet:
//!
//! ```text
//!   ┌────────┐                           ┌────────┐                           ┌──────────┐
//!   │ Base A │                           │ Base B │                           │ Database │
//!   └────┬───┘                           └────┬───┘                           └─────┬────┘
//!        │ queue = ctx.global()               │                                     │
//!        ├╌ is there a "Queue"? no ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌▶│
//!        ├╌ claim it for B, the least loaded: it is B:12 ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌▶│
//!        │ ctx.call(queue, ENTER, …)          │                                     │
//!        ├─ ClusterCall {12, "enter"} ───────▶│                                     │
//!        │                                    ├╌ is 12 a claimed one? a "Queue" ╌╌╌▶│
//!        │                                    │ Queue made                          │
//!        │                                    │ Queue::enter(ctx, …)                │
//! ```
//!
//! # Draining
//!
//! A base to be stopped drains, see [`App::run`]: it takes nothing new, and stops once it has no entity left. Each of them
//! is told by [`Registration::on_drain`], and chooses:
//!
//! - It stays until it ends, as a battle.
//! - It destroys itself, as a queue, the only one of its type: those in it, watching it, enter the next one by themselves.
//! - It replaces itself, as a room: it is created on another base from its data, tells those using it, then destroys itself.
//!
//! ```text
//!   ┌────────┐                           ┌────────┐                           ┌────────┐
//!   │ Base C │                           │ Base A │                           │ Base B │
//!   └────┬───┘                           └────┬───┘                           └────┬───┘
//!        │                                    │ (drains) Room::drain(ctx)          │
//!        │                                    │ new = ctx.create_anywhere(data)    │
//!        │                                    ├─ ClusterCreate {15, data} ────────▶│
//!        │                                    │ ctx.call(account, REPLACED, new)   │ Room made from its data
//!        │◀─ ClusterCall {"replaced", B:15} ──┤                                    │
//!        │                                    │ ctx.destroy(ctx.me())              │
//!        │ Account::replaced(ctx, new)        │                                    │
//!        │ ctx.call(new, JOIN, …)             │                                    │
//!        ├─ ClusterCall {15, "join"} ─────────────────────────────────────────────▶│
//!        │                                    │                                    │ Room::join(ctx, …)
//! ```
//!
//! The new one has another reference, and what others called the former with in the meantime is lost. A call that comes before
//! it is made, from C here, waits for it.
//!
//! # Losing a base
//!
//! An entity is lost with its base. Those watching it find out as their own base renews its lease, every 2 s, and are told that
//! it is gone, as if it had been destroyed. Asking for the only one of a type then gives a new one, of another id:
//!
//! ```text
//!   ┌────────┐                           ┌────────┐                           ┌──────────┐
//!   │ Base A │                           │ Base B │                           │ Database │
//!   └────┬───┘                           └────┬───┘                           └─────┬────┘
//!        │ ctx.watch(room)                    │                                     │
//!        ├─ ClusterWatch {15} ───────────────▶│                                     │
//!        │                                    │ (crashes)                           │
//!        │                                    │                                     │ (B is dead, 10 s later)
//!        ├╌ is B alive? no ╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌▶│
//!        │ room_gone(ctx, room)               │                                     │
//! ```
//!
//! # Clients
//!
//! The login app hands over a client with a key and an account. The entity of that account is loaded and
//! made from it, see [`Registration::from_login`], then the client is accepted. An entity having a client can give it to another one,
//! with [`Ctx::move_client`]: an account to its avatar in a battle, on the base of that battle. The client is told to go to
//! the base of the other one, even if it is the same, forgetting all it knew:
//!
//! ```text
//!   ┌────────┐                                   ┌────────┐                      ┌──────────┐
//!   │ Base A │                                   │ Base B │                      │ Database │
//!   └────┬───┘                                   └────┬───┘                      └─────┬────┘
//!        │ ctx.move_client(ctx.me(), avatar)          │                                │
//!        │ (the avatar's id tells that it is on B)    │                                │
//!        ├─ ClusterClientMove {avatar, key} ─────────▶│                                │
//!        │                                            │ (awaits the client)            │
//!        │◀─ ClusterClientMoveAnswer {key, address} ──┤                                │
//!        │ (tells the client to go to B)              │                                │
//!        │                                            │ (the client logs in with key)  │
//!        │                                            │ client_ready(ctx)              │
//! ```
//!
//! The account goes with its client: once the client is told to go to B, the entity it had on A is destroyed. From then on, it
//! doesn't matter whether A drains or crashes.
//!
//! The avatar stays once its client is gone, closed or lost, for as long as its battle keeps it. Meanwhile, a player logging in
//! again plays it right away: the login app hands the client over to B, even if it drains, and the account isn't loaded. It takes
//! the place of the former client, if still there. A client that just logged in knows nothing of its account, so it is first given
//! a virtual one, see [`AccountEntity`], which it leaves at once for the avatar.
//!
//! B refuses a client for an entity that is gone, or that has one: the client is then still on A, its entity told by
//! [`Registration::on_client_kept`], as when B dies before it answers. The entity of a client that never comes is told that it
//! is gone.
//!
//! The client comes back by [`Ctx::log_in_again`]: the entity of its account is made again on the least loaded base, from what
//! is read of it, as when it logs in.
//!
//! An entity on its own client, and in areas of interest, is given to clients with the values of its properties at that time:
//! [`Ctx::set`] only keeps them before. All that its creation has is to be set by then.

pub mod element;
mod registration;
mod cluster;
mod worker;
mod clock;
mod guard;
mod ctx;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::net::{SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};
use std::num::{NonZero, Wrapping};
use std::io::{self, Read, Write};
use std::any::{Any, TypeId};
use std::borrow::Cow;
use std::sync::Arc;
use std::rc::Rc;
use std::fmt;

use mio::{Events, Poll, Token, Waker};
use tracing::{debug, info, trace, warn};
use blowfish::cipher::KeyInit;
use blowfish::Blowfish;
use rand::rngs::OsRng;
use rand::RngCore;
use glam::Vec3;

use crate::net::bundle::{Bundle, NextElementReader, ElementReader};
use crate::net::element::{Element, ElementLength, SimpleElement};
use crate::net::codec::{Codec, SimpleCodec, WgSocketAddrV4};
use crate::script::{Script, ScriptType, Ty, TyKind, Value};
use crate::net::socket::PacketSocket;
use crate::net::packet::PacketConfig;
use crate::util::load::LoadMeter;
use crate::net::proto::Protocol;

use super::entity::{
    self, AnyEntity, Audience, BindError, Base, ComponentState, EncodedCall, EntityEvent, EntityId, EntityRef,
    EntitySink, Method, NrlNodeIds, Property, RawEntity, RemovedComponent, Side,
};
use cluster::{
    ClientDestination, ClusterAccountLeave, ClusterAccountLeft, ClusterCall, ClusterClientCall, ClusterClientMove, ClusterClientMoveAnswer, ClusterCreate,
    ClusterGone, ClusterWatch,
};
use super::db::{
    AccountId, BaseId, BasePublication, BaseRecord, BaseStatus, Database, EntityRecord, PublishAddr, LEASE_DURATION,
    RENEW_PERIOD,
};
use super::math::{PackedCreationYawPitchRoll, PackedXyz, PackedYawPitchRoll, calculate_reference_position};
use super::dispatch::{EntityDispatch, ScriptDispatch, MethodCall, MethodDef};
use registration::{AnyEntityType, ClientMember, EntityType, Hook, Loaded};
use super::client::element::{ChangedProperties, NrlBody, NrlStream};
use super::outbox::{ClientOutbox, Outbox};
use worker::{WorkerLane, WorkerPool};
use element::{LoginKey, SessionKey};
use guard::{ModelGuard, ModelSlot};
use super::slot::{SlotKey, Slots};
use super::io_invalid_data;
use clock::TickClock;
use super::client;

pub use registration::{AccountEntity, Component, ComponentHandler, Entity, EntityData, Handler, Maker, Outcome, Registration};
pub use guard::{ComponentGuard, EntityGuard};
pub use ctx::Ctx;


/// How long a tick lasts, see [`App::run`]: 10 a second, as the captured server's.
pub const TICK: Duration = Duration::from_millis(100);

/// The token of the app's sockets on its poll. All it waits on is looked at each time it wakes,
/// whichever woke it.
const SOCKET_TOKEN: Token = Token(0);
/// The token of the waker of its poll, for the threads of its [`WorkerPool`].
const WAKER_TOKEN: Token = Token(1);
/// How long a worker thread stays with nothing to do before it stops, see [`WorkerPool`]. Our choice: longer than between two
/// jobs of a player busy in its garage.
const WORKER_IDLE_WAIT: Duration = Duration::from_secs(30);
/// How many events its poll gives at most each time, the others left for the next. Our choice.
const POLL_EVENTS: usize = 64;
/// How long the app may read its clients' packets for even if a tick is already due, so that a late app still hears them. Our
/// choice, a tenth of a tick.
const LATE_RECEIVE: Duration = Duration::from_millis(10);

/// How long a client that never came is awaited. Our choice: longer than a client keeps
/// trying to log in.
const LOGIN_WAIT: Duration = Duration::from_secs(60);
/// How long a draining base waits at least before it stops: clients sent to it before it drained
/// may still come. Our choice.
const LAST_LOGINS_WAIT: Duration = Duration::from_secs(10);
/// What the update frequency a client is told comes with, of unknown meaning, as the captured
/// server.
const UPDATE_FREQUENCY_UNKNOWN: u16 = 1;

/// How long a reliable packet waits for its acknowledgment before being sent again. The app works at each tick, letting
/// resends go out while no packet comes in. Our choice.
const RESEND_TIMEOUT: Duration = Duration::from_millis(400);
/// How long a reliable packet is sent again before its client is assumed gone. Our
/// choice.
const RESEND_GIVE_UP: Duration = Duration::from_secs(20);

/// How long a client may go unheard before it is assumed gone, see [`Disconnection::Timeout`]. Our choice: a client sends
/// something every few seconds, even idle in its garage.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(60);

/// The most bytes of a resource each of its fragments carries, see
/// [`App::push_resource`]. Like the captured server's, whose fragments go up to 9.8 KB.
const RESOURCE_FRAGMENT_SIZE: usize = 8192;

/// The most bytes the arguments of a call, or the data of an entity, may take from a base to another, a bundle being sent at
/// once with no flow control. Our choice.
const CLUSTER_DATA_MAX_LEN: usize = 1 << 20;

/// The id alias of an entity entering an area of interest without one.
const NO_ALIAS: u8 = 255;

/// What entity creations carry before their position, always this in captures, see
/// [`client::element::CreateEntity::resource_name`].
const RESOURCE_NAME: &str = "bw.default";

/// How long a base tries to join a database that is busy before it fails. Our choice.
const CLUSTER_JOIN_WAIT: Duration = Duration::from_secs(5);
/// How many indices the channels of a base take, for as many times that it, or the one it talks with, joins again. Our choice.
const CLUSTER_CHANNEL_JOINS: u32 = 1 << 12;
/// How long after a renewal that failed another one is tried, the lease lasting much longer.
/// Our choice.
const CLUSTER_RENEW_RETRY: Duration = Duration::from_millis(500);
/// How long what is told to an entity that isn't here yet waits for it: what creates it comes from another base. Our choice,
/// that base being gone by then if it didn't come.
const CLUSTER_CREATE_WAIT: Duration = Duration::from_secs(10);

// ============== //
//    BASE APP    //
// ============== //

/// The base application of a program, whose entities all share the state `S`: it is to be started, given the program's
/// entities, then run.
///
/// ```ignore
/// let mut app = App::start(socket, peer_socket, script, database, VERSION, publish_addrs, BaseState::load(…)?)?;
/// app.register::<Account>()?;
/// app.register::<RandomQueue>()?;
/// app.run(&drain)
/// ```
///
/// Everything else is up to these entities, through the [`Ctx`] that each of their functions is given.
///
/// It knows nothing of a game: entities, methods and properties are resolved by name in the loaded script as their types are
/// registered, see [`ScriptDispatch`].
///
/// It has its entities twice. The program's structs, and those of their components, are the [`Hosted`] ones, by their id in the
/// cluster. What the clients know
/// of them, if they do, is an [`EntityState`]: its properties, its components, and its place in a space.
pub struct App<S> {
    /// The database saying which bases there are, and what each hosts.
    database: Arc<dyn Database>,
    /// The state that its entities share.
    state: Arc<S>,
    /// The scripting model for this app, and its per entity-type dispatch tables
    /// computed from it at construction time.
    dispatch: ScriptDispatch,
    /// The types of entities that it knows, by name.
    types: HashMap<&'static str, Rc<dyn AnyEntityType<S>>>,
    /// The one of them that is the entity of the accounts, see [`AccountEntity`].
    account_type: Option<Rc<dyn AnyEntityType<S>>>,
    /// The poll, waiting on the sockets and on the worker threads.
    poll: Poll,
    /// The threads doing what may block or take long.
    workers: WorkerPool<S>,
    /// Its entities.
    hosted: BTreeMap<EntityId, Hosted<S>>,
    /// The entities to create from their data that are still being loaded, by the worker threads.
    loading: HashSet<EntityId>,
    /// What is to be done next, in order.
    tasks: VecDeque<Task>,
    /// What its entities asked to be called for later.
    timers: Vec<Timer<S>>,
    /// The clients on their way here, by the key they log in with.
    awaited_clients: HashMap<u32, AwaitedClient>,
    /// Tells when the ticks are due, and the game time, which clients get as they log in and count on from the tick syncs.
    clock: TickClock,
    /// Since when it drains, if it does.
    draining_since: Option<Instant>,
    /// Internal socket for this application.
    socket: PacketSocket,
    /// The channel tracker.
    protocol: Protocol,
    /// What waits to be sent to each client, until the next poll.
    outbox: Outbox,
    /// A bundle for what is sent right away rather than through the outbox: the login
    /// reply, before the client has a channel, resource fragments, and what goes to the
    /// other bases.
    bundle: Bundle,
    /// Clients that have made an initial client connection, associated to the request id.
    pending_clients: HashMap<SocketAddr, u32>,
    /// The logged in clients.
    clients: Slots<ClientState>,
    /// The key of each logged in client, by its address.
    client_keys: HashMap<SocketAddr, ClientKey>,
    /// The addresses of the clients it switched to another base app, until they
    /// acknowledged all it sent them, or it gave up, see [`Self::switch_client_base_app`].
    switched_clients: HashSet<SocketAddr>,
    /// What the clients know of its entities.
    entities: Slots<EntityState>,
    /// The key of each of these, by its id.
    entity_keys: HashMap<u32, EntityKey>,
    /// The next id for entities created here, wrapping around, never giving an id in use. Ids stay
    /// below [`EntityId::FIRST_ANYWHERE`].
    entities_next_id: Wrapping<u32>,
    /// The spaces.
    spaces: Slots<SpaceState>,
    /// The key of each space, by its id.
    space_keys: HashMap<u32, SpaceKey>,
    /// The next id for spaces, never 0, wrapping around as for entities.
    spaces_next_id: Wrapping<u32>,
    /// What it publishes in the database.
    cluster_publication: BasePublication,
    /// Its id in the database, which the references to its entities tell.
    cluster_base: BaseId,
    /// How many times it joined the database, again each time its lease ended.
    cluster_joins: u32,
    /// The same as [`Self::cluster_base`], none once its lease ended, until it joins again.
    cluster_id: Option<BaseId>,
    /// How it is doing, which the other bases know once its lease is next renewed.
    cluster_status: BaseStatus,
    /// When its lease is next renewed, and the other bases read.
    cluster_next_renewal: Instant,
    /// Until when its lease lasts, from when its last renewal was asked: past it, other bases
    /// may host what it did.
    cluster_lease_end: Instant,
    /// The entities that its own watch, here and elsewhere.
    cluster_watched: HashMap<EntityRef<AnyEntity>, WatchedEntity>,
    /// What was told to entities that are still to be created here, and since when.
    cluster_early: Vec<EarlyTask>,
    /// The entities created from anywhere that were here and are over: a call to another one means that it is still to be
    /// created.
    cluster_over: HashSet<EntityId>,
    /// The accounts played by an entity here, or by one being made, each with how many times it was hosted without leaving
    /// since.
    cluster_accounts: HashMap<AccountId, u32>,
    /// The accounts hosted here that another base is still to be done with, and which.
    cluster_account_waits: HashMap<AccountId, BaseId>,
    /// The accounts that another base has now, to be told once this one is done with them.
    cluster_account_replacers: HashMap<AccountId, BaseId>,
    /// The clients that a base is asked to take, and which one, maybe this one.
    cluster_client_moves: HashMap<ClientKey, BaseId>,
    /// The other bases that it told something, or that did, by their address.
    cluster_peers: HashMap<SocketAddr, ClusterPeer>,
    /// The socket the bases talk on.
    cluster_socket: PacketSocket,
    /// The channels with the other bases.
    cluster_protocol: Protocol,
}

/// How it starts.
impl<S: Send + Sync + 'static> App<S> {

    /// Start an app talking with its clients on this bound socket, its entities following this
    /// script model, and sharing this state. It joins the other bases of this database: one alone may have a
    /// [`MemoryDatabase`] of its own.
    ///
    /// The bases talk on the second socket, bound to an address of a network which only they
    /// reach, the loopback say if they are all on one computer. What this one tells the others
    /// has this version, and it fails while bases of another one are alive.
    ///
    /// Whoever sends it clients tells them one of these addresses. It publishes them with
    /// its port where they have none, and one more telling the address it is bound to where none
    /// applies, see [`PublishAddr::complete`].
    ///
    /// The others may have it host something at once, so it is to be started once the program is
    /// ready for it, then set up and run without delay, see [`Self::run`]. Dropped, it leaves the
    /// database.
    ///
    /// [`MemoryDatabase`]: crate::app::db::MemoryDatabase
    pub fn start(
        mut socket: PacketSocket,
        mut peer_socket: PacketSocket,
        script: Script,
        database: Arc<dyn Database>,
        version: u32,
        publish_addrs: Box<[PublishAddr]>,
        state: S,
    ) -> io::Result<Self> {

        let SocketAddr::V4(bound) = socket.addr()? else {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "clients reach a base app at an IPv4 address"));
        };

        let peer_addr = match peer_socket.addr()? {
            SocketAddr::V4(peer_addr) if !peer_addr.ip().is_unspecified() => peer_addr,
            peer_addr => return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the other bases can't be told to reach this one at {peer_addr}: an IPv4 address is needed"),
            )),
        };

        let publication = BasePublication {
            publish_addrs: PublishAddr::complete(publish_addrs, bound),
            peer_addr,
            version,
        };

        let poll = Poll::new()?;
        poll.registry().register(&mut socket, SOCKET_TOKEN, mio::Interest::READABLE)?;
        poll.registry().register(&mut peer_socket, SOCKET_TOKEN, mio::Interest::READABLE)?;
        let workers = WorkerPool::start(Arc::new(Waker::new(poll.registry(), WAKER_TOKEN)?), WORKER_IDLE_WAIT)?;

        let start = Instant::now();
        let record = loop {
            match database.base_join(&publication) {
                Err(e) if e.kind() == io::ErrorKind::ResourceBusy && start.elapsed() < CLUSTER_JOIN_WAIT => {}
                joined => break joined?,
            }
        };

        info!(base = %record.id, "Joined the database, reached by the other bases on: {peer_addr}");

        Ok(Self {
            database,
            state: Arc::new(state),
            dispatch: ScriptDispatch::new(script),
            types: HashMap::new(),
            account_type: None,
            poll,
            workers,
            hosted: BTreeMap::new(),
            loading: HashSet::new(),
            tasks: VecDeque::new(),
            timers: Vec::new(),
            awaited_clients: HashMap::new(),
            clock: TickClock::new(start),
            draining_since: None,
            socket,
            protocol: Protocol::new(),
            outbox: Outbox::default(),
            bundle: Bundle::new(),
            pending_clients: HashMap::new(),
            clients: Slots::default(),
            client_keys: HashMap::new(),
            switched_clients: HashSet::new(),
            entities: Slots::default(),
            entity_keys: HashMap::new(),
            entities_next_id: Wrapping(OsRng.next_u32()),
            spaces: Slots::default(),
            space_keys: HashMap::new(),
            spaces_next_id: Wrapping(1),
            cluster_publication: publication,
            cluster_base: record.id,
            cluster_joins: record.joins,
            cluster_id: Some(record.id),
            cluster_status: BaseStatus::default(),
            cluster_next_renewal: start,
            cluster_lease_end: Instant::now() + LEASE_DURATION,
            cluster_watched: HashMap::new(),
            cluster_early: Vec::new(),
            cluster_over: HashSet::new(),
            cluster_accounts: HashMap::new(),
            cluster_account_waits: HashMap::new(),
            cluster_account_replacers: HashMap::new(),
            cluster_client_moves: HashMap::new(),
            cluster_peers: HashMap::new(),
            cluster_socket: peer_socket,
            cluster_protocol: Protocol::new(),
        })

    }

    /// Have it know this type of entity, which says itself what it has and does, see [`Entity::register`]. It fails if the
    /// loaded script has not all of its members, or of other types, or if it is a second one for the accounts, see
    /// [`AccountEntity`].
    pub fn register<E: Entity<State = S>>(&mut self) -> Result<(), BindError> {

        let ty: Rc<dyn AnyEntityType<S>> = Rc::new(EntityType::<E>::new(&self.dispatch)?);
        if ty.login_loader().is_some() {
            if let Some(account_type) = &self.account_type {
                let error = format!("{} is already the entity of the accounts", account_type.name());
                return Err(BindError { entity: E::NAME, errors: vec![error] });
            }
            self.account_type = Some(Rc::clone(&ty));
        }

        self.types.insert(E::NAME, ty);
        Ok(())

    }

    /// The address its clients reach it at, as it is bound.
    pub fn addr(&self) -> io::Result<SocketAddr> {
        self.socket.addr()
    }

}

/// Its loop: what goes with time, then what its clients and the other bases send, each given to its
/// entity.
impl<S: Send + Sync + 'static> App<S> {

    /// Run it, until this flag is set, on a signal say, and it is then drained: it takes no more clients but those going to its
    /// entities, tells these, see [`Registration::on_drain`], and goes on until they are all gone, with its clients.
    ///
    /// Its entities tick every [`TICK`], then its clients are told what changed. Between ticks it waits for packets. When its
    /// ticks are late, it still reads what it receives between two of them, and past a second it drops those it missed.
    pub fn run(mut self, drain: &AtomicBool) -> io::Result<()> {

        info!("Running on: {}", self.addr()?);

        let mut poll_events = Events::with_capacity(POLL_EVENTS);
        let mut load_meter = LoadMeter::new();
        let mut work_start = Instant::now();
        self.clock = TickClock::new(work_start);

        loop {

            // One at a time: if the next one is due already, it comes right after the packets are read, without waiting.
            let now = Instant::now();
            let mut ticks_time = Duration::ZERO;
            if self.clock.is_due(now) {
                if let Some(late) = self.clock.drop_late(now) {
                    warn!(load = load_meter.load(), "Dropped the ticks missed, the game slowing down, late by: {late:.1?}");
                }
                ticks_time = TICK;
                self.tick();
            }

            if drain.load(Ordering::Relaxed) && !self.is_draining() {
                self.drain();
            }

            self.tell_status(BaseStatus {
                load: load_meter.load(),
                players: self.client_keys.len() as u32,
                draining: self.is_draining(),
            });

            if self.is_drained() {
                info!("Stopped once drained");
                return Ok(());
            }

            self.work();

            // The time it has to work is that of its ticks: the load tells if they are late.
            load_meter.update(work_start.elapsed(), ticks_time);

            let timeout = self.clock.next().saturating_duration_since(Instant::now());
            match self.poll.poll(&mut poll_events, Some(timeout)) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => {}
            }

            work_start = Instant::now();

        }

    }

    /// A tick ends: its entities tick, then its clients are told what changed.
    fn tick(&mut self) {

        let ticking = self.hosted.iter()
            .filter(|(_, hosted)| hosted.ty.has_hook(Hook::Tick))
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();

        for id in ticking {
            self.run_hook(id, Hook::Tick);
        }

        self.end_tick();

    }

    /// Whether it drains, see [`App::run`].
    fn is_draining(&self) -> bool {
        self.draining_since.is_some()
    }

    /// Start to drain, telling its entities.
    fn drain(&mut self) {
        info!(clients = self.client_keys.len(), entities = self.hosted.len(), "Started draining");
        self.draining_since = Some(Instant::now());
        self.tasks.extend(self.hosted.keys().map(|&entity| Task::Hook { entity, hook: Hook::Drain }));
    }

    /// Whether it drains and nothing is left here: no client nor entity, the clients it switched to another base having their
    /// switch, and the other bases all it told them.
    fn is_drained(&self) -> bool {
        self.draining_since.is_some_and(|since| since.elapsed() >= LAST_LOGINS_WAIT)
            && self.client_keys.is_empty()
            && self.awaited_clients.is_empty()
            && self.hosted.is_empty()
            && self.loading.is_empty()
            && !self.has_unacknowledged_switches()
            && !self.has_unacknowledged_calls()
    }

    /// Do what the app has to: what goes with time, then what was received, each given to its entity. It ends once every packet
    /// received is read, or once a tick is due, more then being maybe left to read, see [`Self::receive_packets`].
    ///
    /// It reads and sends on the app's sockets without ever blocking, only waiting for the
    /// database when renewing its lease and finding entities, see [`Database`].
    fn work(&mut self) {

        while let Some(result) = self.workers.result() {
            result(self);
        }

        self.run_timers();
        self.forget_absent_clients();
        self.time_out_clients();

        self.run_tasks();

        if Instant::now() >= self.cluster_next_renewal {
            self.cluster_renew_lease();
            self.cluster_check_peers();
            self.cluster_check_early_tasks();
        }

        self.resend_packets();
        self.run_tasks();
        self.cluster_receive_packets();
        self.cluster_acknowledge_peers();
        self.receive_packets();

        for (addr, error) in self.outbox.flush_all(&mut self.protocol, &self.socket) {
            log_io_error(Some(addr), &error);
        }

    }

    /// Send again the reliable packets not acknowledged yet, likely lost.
    fn resend_packets(&mut self) {

        let resends = self.protocol.take_resends(RESEND_TIMEOUT, RESEND_GIVE_UP);
        if !resends.is_empty() {
            debug!("Resending {} unacknowledged packets", resends.len());
        }

        for (addr, packet) in resends {
            if let Err(error) = self.socket.send(&packet, addr) {
                log_io_error(Some(addr), &error);
            }
        }
        self.switched_clients.retain(|addr| self.protocol.awaits_acknowledgment(*addr));

        // Never given up: those of a base gone are forgotten with it.
        for (addr, packet) in self.cluster_protocol.take_resends(RESEND_TIMEOUT, Duration::MAX) {
            if let Err(e) = self.cluster_socket.send(&packet, addr) {
                warn!(%addr, "Failed to send a packet again to another base: {e}");
            }
        }

    }

    /// Read the packets the clients sent, until none is left or a tick is due. If one is due already, it still reads them for
    /// [`LATE_RECEIVE`].
    fn receive_packets(&mut self) {
        let until = self.clock.next().max(Instant::now() + LATE_RECEIVE);
        while Instant::now() < until {

            let (packet, addr) = match self.socket.recv() {
                Ok(received) => received,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    log_io_error(None, &error);
                    return;
                }
            };

            if let Some(state) = self.client_keys.get(&addr).and_then(|key| self.clients.get_mut(key.slot)) {
                state.heard = Instant::now();
            }

            let Ok(mut channel) = self.protocol.accept(packet, addr) else {
                continue;
            };

            // A packet lost then received again may complete several at once.
            for bundle in channel.pop_bundles() {
                if let Err(error) = self.handle_bundle(addr, &bundle) {
                    log_io_error(Some(addr), &error);
                }
                self.run_tasks();
            }

        }
    }

    /// Handle a bundle received from the given address, up to its first element
    /// failing to be read.
    fn handle_bundle(&mut self, addr: SocketAddr, bundle: &Bundle) -> io::Result<()> {

        let mut reader = bundle.element_reader();
        while let Some(reader) = reader.next() {
            match reader {
                NextElementReader::Element(element) => {
                    self.handle_element(addr, element)?;
                }
                NextElementReader::Reply(reply) => {
                    return Err(io_invalid_data(format_args!("unexpected reply #{}", reply.request_id())));
                }
            }
        }

        Ok(())

    }

    /// Handle an element read from the given address.
    fn handle_element(&mut self, addr: SocketAddr, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let client = self.client_keys.get(&addr).copied();

        match reader.id() {
            LoginKey::ID => self.handle_client_auth(addr, reader),
            SessionKey::ID => self.handle_client_session_key(client, reader),
            element::id::ENABLE_ENTITIES => {
                reader.read_simple::<element::EnableEntities>()?;
                if let Some(client) = client {
                    self.enable_entities(client);
                }
                Ok(())
            }
            element::id::DISCONNECT_CLIENT => {
                let disconnect = reader.read_simple::<element::DisconnectClient>()?;
                if let Some(client) = client {
                    self.client_disconnected(client, Disconnection::Client(disconnect.element.reason));
                }
                Ok(())
            }
            element::id::PING_DATACENTER => self.skip_element::<element::PingDatacenter>(reader),
            element::id::AVATAR_UPDATE_IMPLICIT => {
                let update = reader.read_simple::<element::AvatarUpdateImplicit>()?.element;
                debug!(%addr, "Ignored where a client says it is: {:?}", update.position);
                Ok(())
            }
            element::id::AVATAR_UPDATE_EXPLICIT => {
                let update = reader.read_simple::<element::AvatarUpdateExplicit>()?.element;
                debug!(%addr, vehicle_id = update.vehicle_id, "Ignored where a client says it is: {:?}", update.position);
                Ok(())
            }
            element::id::ACK_PHYSICS_CORRECTION => self.skip_element::<element::AckPhysicsCorrection>(reader),
            element::id::REQUEST_ENTITY_UPDATE => {
                let request = reader.read_simple::<element::RequestEntityUpdate>()?.element;
                if let Some(client) = client {
                    self.entity_requested(client, request.entity_id);
                }
                Ok(())
            }
            element::id::NRL_MSG_TO_CELL => {
                let element::NrlMsgToCell(stream) = reader.read_simple::<element::NrlMsgToCell>()?.element;
                match client {
                    Some(client) => self.handle_nrl_to_cell(client, stream),
                    None => Ok(()),
                }
            }
            element::id::AVATAR_UPDATE_WARD_IMPLICIT => self.skip_element::<element::AvatarUpdateWardImplicit>(reader),
            element::id::AVATAR_UPDATE_WARD_EXPLICIT => self.skip_element::<element::AvatarUpdateWardExplicit>(reader),
            element::id::ACK_WARD_PHYSICS_CORRECTION => self.skip_element::<element::AckWardPhysicsCorrection>(reader),
            element::id::RESTORE_CLIENT_ACK => self.skip_element::<element::RestoreClientAck>(reader),
            element::id::CLIENT_TO_SERVER_HEARTBEAT => self.skip_element::<element::ClientToServerHeartbeat>(reader),
            element::id::SEND_TO_CELL => self.skip_element::<element::SendToCell>(reader),
            id if element::id::BASE_ENTITY_METHOD.contains(id) => self.handle_base_entity_method(client, reader),
            id if element::id::CELL_ENTITY_METHOD.contains(id) => self.handle_cell_entity_method(client, reader),
            id => Err(io_invalid_data(format_args!("unexpected element #{id}"))),
        }

    }

    /// A client sends the login key the login app gave it: the reply waits for
    /// [`Self::accept_client`].
    fn handle_client_auth(&mut self, addr: SocketAddr, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let auth = reader.read_simple::<LoginKey>()?;
        let request_id = auth.request_id
            .ok_or_else(|| io_invalid_data(format_args!("auth should be a request")))?;

        self.pending_clients.insert(addr, request_id);
        self.log_in_client(addr, auth.element.login_key, auth.element.attempt_num);

        Ok(())

    }

    /// A logged in client sends back its session key, which is only checked against the
    /// one it was given.
    fn handle_client_session_key(&mut self, client: Option<ClientKey>, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let session = reader.read_simple::<SessionKey>()?;

        if let Some(key) = client {
            if let Some(client) = self.clients.get(key.slot) {
                if client.session_key != session.element.session_key {
                    warn!(addr = %key.addr, "Session key mismatch: expected 0x{:08X}, got 0x{:08X}",
                        client.session_key, session.element.session_key);
                }
            }
        }

        Ok(())

    }

    /// A client's NRL stream, besides the clock it acknowledges each tick: a call of a
    /// cell method of one of its own components, see [`Self::component_call`], or else
    /// what the app doesn't decode, only logged.
    fn handle_nrl_to_cell(&mut self, client: ClientKey, stream: NrlStream) -> io::Result<()> {

        if is_server_tick(&stream) {
            return Ok(());
        }

        match self.component_call(client, &stream)? {
            Some((entity, type_id, call)) => self.call_from_client(client, entity, type_id, Side::Cell, call),
            None => info!(%client, "Ignored an NRL message to the cell: {stream:?}"),
        }

        Ok(())

    }

    /// The call of a cell method the given stream makes, the entity whose component it calls and the type of that component, if
    /// it is one: a single update of the component's call node, see [`ComponentState::call_node`]. The entity is the client's
    /// player or one that it controls.
    fn component_call(&self, client: ClientKey, stream: &NrlStream) -> io::Result<Option<(EntityKey, u16, MethodCall)>> {

        let [message] = &stream.messages[..] else { return Ok(None) };
        if !matches!(message.body, NrlBody::UpdateNode) {
            return Ok(None);
        }

        for &entity in self.entity_keys.values().filter(|&&entity| self.is_controlled(client, entity)) {
            let Some(state) = self.entities.get(entity.slot).filter(|state| state.cell.is_some()) else { continue };
            for (_, component) in state.components.iter() {
                if component.call_node(&self.dispatch)? == message.node_id {
                    let call = component.read_call(&self.dispatch, &stream.rest)?;
                    return Ok(Some((entity, component.script_type_id(), call)));
                }
            }
        }

        Ok(None)

    }

    /// A client calls a base method, of its player's as the call carries no entity id. Its arguments are read at once, by the
    /// tables of that entity's type.
    ///
    /// An error reading it is given back: the bundle reader is then still before this element, which would be read again
    /// forever if it was taken for done.
    fn handle_base_entity_method(&mut self, client: Option<ClientKey>, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let Some((client, entity)) = client
            .and_then(|key| Some((key, self.clients.get(key.slot)?.player?))) else {
            return self.skip_element::<SkippedEntityMethod>(reader);
        };
        let Some(type_id) = self.entities.get(entity.slot).map(|state| state.type_id) else {
            return self.skip_element::<SkippedEntityMethod>(reader);
        };
        let Some(dispatch) = self.dispatch.entity_from_id(type_id) else {
            return self.skip_element::<SkippedEntityMethod>(reader);
        };

        let call = reader.read::<element::BaseEntityMethod, _>(&dispatch.base_methods)?.element.call;
        self.call_from_client(client, entity, type_id, Side::Base, call);
        Ok(())

    }

    /// Same as [`Self::handle_base_entity_method`], but for a cell-directed call. Unlike
    /// a base call, a cell call names its target, which is not necessarily the client's
    /// own entity (see [`element::CellMethodTables`]), so the table is resolved from that
    /// target. A client with no entity in a space has no business sending one.
    fn handle_cell_entity_method(&mut self, client: Option<ClientKey>, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let Some((client, cell_entity)) = client
            .and_then(|key| Some((key, self.clients.get(key.slot)?.witness.as_ref()?.entity))) else {
            return self.skip_element::<SkippedEntityMethod>(reader);
        };

        let tables = CellTables {
            entities: &self.entities,
            entity_keys: &self.entity_keys,
            dispatch: &self.dispatch,
            cell_entity,
        };
        let method = reader.read::<element::CellEntityMethod, _>(&tables)?.element;
        let entity = match method.entity_id {
            0 => Some(cell_entity),
            id => self.entity_keys.get(&id).copied(),
        };

        let Some(entity) = entity.filter(|&entity| self.is_controlled(client, entity)) else {
            debug!(%client, "Ignored a call of a client to an entity that isn't its own: {}", method.entity_id);
            return Ok(());
        };

        if let Some(type_id) = self.entities.get(entity.slot).map(|state| state.type_id) {
            self.call_from_client(client, entity, type_id, Side::Cell, method.call);
        }
        Ok(())

    }

    /// Whether an entity is the player of a client, or is controlled by it, see [`EntityInit::controlled_by`].
    fn is_controlled(&self, client: ClientKey, entity: EntityKey) -> bool {
        let Some(player) = self.clients.get(client.slot).and_then(|state| state.player) else { return false };
        entity == player || self.entities.get(entity.slot)
            .and_then(|state| state.cell.as_ref())
            .is_some_and(|cell| cell.is_controlled_by(player))
    }

    /// A client calls a method of this side of an entity, or of the component of it of this type.
    fn call_from_client(&mut self, client: ClientKey, entity: EntityKey, type_id: u16, side: Side, call: MethodCall) {

        let MethodCall::Known { exposed_id, name, args } = call else {
            warn!(%client, %entity, ?side, "Ignored an unknown call: {call:?}");
            return;
        };

        // Its arguments may be a player's password or messages: only the most verbose logs have them.
        debug!(%client, %entity, ?side, "Received a call to {name}");
        trace!(%client, %entity, ?side, "Received the arguments of a call to {name}: {args:?}");

        self.tasks.push_back(Task::FromClient {
            entity: EntityId(entity.id),
            member: ClientMember { type_id, side, exposed_id },
            name,
            args,
        });

    }

    /// Read (and discard) a single already-typed element, without aborting the rest of
    /// the bundle -- used for ids whose framing is known but that this app doesn't act
    /// on yet.
    fn skip_element<T: Element<()>>(&mut self, reader: ElementReader<'_, '_>) -> io::Result<()> {
        reader.read_simple::<T>()?;
        Ok(())
    }

}

/// Resolves a client-to-cell call's method table from the entity it names, for
/// [`element::CellEntityMethod`].
struct CellTables<'a> {
    /// The app's entities.
    entities: &'a Slots<EntityState>,
    /// The key of each entity, by its id.
    entity_keys: &'a HashMap<u32, EntityKey>,
    /// The app's dispatch tables.
    dispatch: &'a ScriptDispatch,
    /// Substituted for a wire entity id of 0, exactly as the real base app does.
    cell_entity: EntityKey,
}

impl element::CellMethodTables for CellTables<'_> {
    fn cell_methods(&self, entity_id: u32) -> Option<&[MethodDef]> {
        let key = match entity_id {
            0 => self.cell_entity,
            id => *self.entity_keys.get(&id)?,
        };

        let state = self.entities.get(key.slot)?;
        Some(&self.dispatch.entity_from_id(state.type_id)?.cell_methods)
    }
}

/// Log that talking with a client or another base failed, at this address if it is known.
fn log_io_error(addr: Option<SocketAddr>, error: &io::Error) {
    match addr {
        Some(addr) => warn!(%addr, "Failed to talk with a client or a base: {error}"),
        None => warn!("Failed to use a socket: {error}"),
    }
}

/// Whether a client's NRL stream only acknowledges the server's clock, as it does every
/// tick: a single update of node 1, see [`element::NrlMsgToCell`].
fn is_server_tick(stream: &NrlStream) -> bool {
    matches!(&stream.messages[..], [message] if message.node_id == 1 && matches!(message.body, NrlBody::UpdateNode))
}

/// A `BASE_ENTITY_METHOD` or `CELL_ENTITY_METHOD`-range element skipped without knowing
/// its method table: its framing is always `Variable16`, whatever the entity.
struct SkippedEntityMethod;

impl Element<()> for SkippedEntityMethod {

    fn write_length(&self, _config: &()) -> io::Result<ElementLength> {
        unreachable!("SkippedEntityMethod is read-only")
    }

    fn write(&self, _write: &mut dyn Write, _config: &()) -> io::Result<u8> {
        unreachable!("SkippedEntityMethod is read-only")
    }

    fn read_length(_config: &(), _id: u8) -> io::Result<ElementLength> {
        Ok(ElementLength::Variable16)
    }

    fn read(read: &mut dyn Read, _config: &(), _len: usize, _id: u8) -> io::Result<Self> {
        io::copy(read, &mut io::sink())?;
        Ok(Self)
    }

}

// ============== //
//    ENTITIES    //
// ============== //

/// An entity of the program living here.
struct Hosted<S> {
    /// Its type.
    ty: Rc<dyn AnyEntityType<S>>,
    /// The entity itself, a struct of the program: there but while it is made or run, or while something has it, see
    /// [`Ctx::entity`].
    model: ModelSlot,
    /// Its components, by their type, structs of the program too, see [`Ctx::add_component`].
    components: HashMap<TypeId, ModelSlot>,
    /// The one that created it, whose end is its own, if any.
    creator: Option<EntityId>,
    /// What the clients know of it, if the script has it.
    key: Option<EntityKey>,
    /// Its client, once logged in.
    client: Option<ClientKey>,
    /// The account it is played by: its own for the entity of an account, else that of the client given to it, even once that
    /// client is gone: another one logging in to the account goes to it.
    account_id: Option<AccountId>,
    /// The other bases having entities that watch it.
    watching: HashSet<BaseId>,
}

/// What an entity is made from.
enum MakeFrom {
    /// Nothing, being the only one of its type.
    Nothing,
    /// Its data, loaded.
    Loaded(Loaded),
}

/// Something to be done by the app out of any call to an entity, in the order it came.
#[derive(Debug)]
enum Task {
    /// Another entity calls one.
    Call(ClusterCall),
    /// An entity of another base calls the client of one.
    ClientCall(ClusterClientCall),
    /// The client of an entity calls it.
    FromClient {
        /// The entity.
        entity: EntityId,
        /// The method.
        member: ClientMember,
        /// Its name.
        name: Arc<str>,
        /// Its arguments.
        args: Vec<Value>,
    },
    /// Something happens to an entity.
    Hook {
        /// The entity.
        entity: EntityId,
        /// What.
        hook: Hook,
    },
    /// An entity now is on the client of another one.
    Entered {
        /// The one whose client it is.
        entity: EntityId,
        /// The id of the one that entered.
        entered: EntityId,
    },
    /// An entity that another one watches is gone.
    WatchedGone {
        /// The one watching.
        entity: EntityId,
        /// The name of the type of the one gone.
        type_name: &'static str,
        /// The one gone.
        gone: EntityRef<AnyEntity>,
    },
    /// Another base watches an entity, or no longer does.
    Watch {
        /// That base.
        from: BaseId,
        /// The entity.
        watch: ClusterWatch,
    },
    /// An entity is to be created here.
    Create(ClusterCreate),
    /// An entity that is the only one of its type is to be made here, unless it already is.
    CreateGlobal(EntityRecord),
    /// A client is to play an entity, or to log in to its account again.
    TakeClient {
        /// The base that it comes from, maybe this one.
        from: BaseId,
        /// The client, and where it goes.
        client_move: ClusterClientMove,
    },
    /// A client logs in.
    LogIn {
        /// The key it logs in with.
        login_key: u32,
        /// The client.
        client: AwaitedClient,
    },
    /// Another base now has an account.
    ReplaceAccount(AccountId),
}

/// A call that an entity asked for later.
struct Timer<S> {
    /// When it is due.
    at: Instant,
    /// The entity.
    entity: EntityId,
    /// What calls its function.
    run: Box<dyn FnOnce(&mut App<S>)>,
}

/// Something for an entity that is still to be created here.
struct EarlyTask {
    /// Since when it waits, see [`CLUSTER_CREATE_WAIT`].
    since: Instant,
    /// The entity.
    entity: EntityId,
    /// What.
    task: Task,
}

/// Its entities: how they are created, called and destroyed.
///
/// An entity is taken out of the app while one of its functions runs, for this one to be lent the whole app. What it does to
/// others is either done at once, properties and clients' methods, or left for later as a [`Task`]: no entity is ever called
/// by another in the middle of a function, but by [`Ctx::with`].
impl<S: Send + Sync + 'static> App<S> {

    // -- What is to be done --

    /// Do all that is to be done, what comes meanwhile included.
    fn run_tasks(&mut self) {
        while let Some(task) = self.tasks.pop_front() {
            self.run_task(task);
        }
    }

    /// Do this.
    fn run_task(&mut self, task: Task) {
        match task {
            Task::Call(call) => self.run_call(call),
            Task::ClientCall(call) => {
                if let Err(e) = self.call_client_encoded(call) {
                    warn!("Failed to call the client of an entity: {e}");
                }
            }
            Task::FromClient { entity, member, name, args } => {
                let Ok(ty) = self.hosted_entity(entity).map(|hosted| Rc::clone(&hosted.ty)) else {
                    debug!(%entity, "Ignored a call of a client to {name}: its entity is gone");
                    return;
                };
                if let Err(e) = ty.client_call(self, entity, member, args) {
                    warn!(%entity, side = ?member.side, "Failed to handle a call of a client to {name}: {e}");
                }
            }
            Task::Hook { entity, hook } => self.run_hook(entity, hook),
            Task::Entered { entity, entered } => {
                if let Some(Err(e)) = self.run_hosted(entity, |ty, hosted, app| ty.entered(hosted, app, entity, entered)) {
                    warn!(%entity, "Failed to handle the entity {entered} entering: {e}");
                }
            }
            Task::WatchedGone { entity, type_name, gone } => {
                let handled = self.run_hosted(entity, |ty, hosted, app| ty.watched_gone(hosted, app, entity, type_name, gone));
                if let Some(Err(e)) = handled {
                    warn!(%entity, %gone, "Failed to handle the end of a {type_name}: {e}");
                }
            }
            Task::Watch { from, watch } => {
                let entity = watch.entity;
                if let Err(e) = self.cluster_update_watch(from, watch) {
                    warn!(%entity, "Failed to have an entity watched: {e}");
                }
            }
            Task::Create(create) => self.load_entity(create),
            Task::CreateGlobal(record) => {
                if self.hosted.contains_key(&record.entity_id) {
                    return;
                }
                match self.host_entity(record.entity_id, &record.type_name, Ok(MakeFrom::Nothing)) {
                    Ok(()) => info!(entity = %record.entity_id, "Hosted the {}", record.type_name),
                    Err(e) => warn!(entity = %record.entity_id, "Failed to make the {}: {e}", record.type_name),
                }
            }
            Task::TakeClient { from, client_move } => {
                let account_id = client_move.account_id;
                if let Err(e) = self.cluster_answer_client_move(from, client_move) {
                    warn!(%account_id, "Failed to answer a client moved here: {e}");
                }
            }
            Task::LogIn { login_key, client } => {
                let addr = client.addr;
                let account_id = client.account_id;
                if let Err(e) = self.start_login(login_key, client) {
                    warn!(%addr, %account_id, "Refused a login: failed to host its account: {e}");
                }
            }
            Task::ReplaceAccount(account_id) => self.replace_account(account_id, None),
        }
    }

    /// Give a call to its entity: it is kept if that one is still to be created.
    fn run_call(&mut self, call: ClusterCall) {

        let entity = call.entity;
        let Ok(ty) = self.hosted_entity(entity).map(|hosted| Rc::clone(&hosted.ty)) else {
            if !self.is_entity_coming(entity) {
                debug!(%entity, "Dropped a call to {}: its entity is gone", call.method);
            } else if let Err(e) = self.cluster_add_early_task(entity, Task::Call(call)) {
                warn!(%entity, "Failed to keep a call: {e}");
            }
            return;
        };

        if let Err(e) = ty.cluster_call(self, entity, &call.method, &call.args) {
            warn!(%entity, "Failed to handle a call to {}::{}: {e}", ty.name(), call.method);
        }

    }

    /// Tell an entity that this happens to it.
    fn run_hook(&mut self, entity: EntityId, hook: Hook) {
        if let Some((type_name, Err(e))) = self.run_hosted(entity, |ty, hosted, app| (ty.name(), ty.hook(hosted, app, entity, hook))) {
            warn!(%entity, "Failed to tell a {type_name} {hook:?}: {e}");
        }
    }

    /// Call the functions of the entities whose timers are due.
    fn run_timers(&mut self) {
        let now = Instant::now();
        loop {

            let due = self.timers.iter()
                .enumerate()
                .filter(|(_, timer)| timer.at <= now)
                .min_by_key(|(_, timer)| timer.at)
                .map(|(index, _)| index);

            let Some(due) = due else { return };
            let timer = self.timers.swap_remove(due);
            (timer.run)(self);

        }
    }

    /// Run an entity, taken out of the app meanwhile: none if it isn't here, or is being run.
    fn run_hosted<R>(
        &mut self,
        entity_id: EntityId,
        run: impl FnOnce(&dyn AnyEntityType<S>, &mut dyn Any, &mut Self) -> R,
    ) -> Option<R> {

        let hosted = self.hosted.get(&entity_id)?;
        let ty = Rc::clone(&hosted.ty);
        let slot = hosted.model.clone();

        let mut entity = slot.take()?;
        let result = run(&*ty, &mut *entity, self);
        slot.put(entity);
        Some(result)

    }

    /// Run an entity of a type known here: none if it can't be reached, see [`Self::entity_model`].
    fn run_entity<E: Entity<State = S>, R>(
        &mut self,
        entity_id: EntityId,
        run: impl FnOnce(&mut E, &mut Ctx<'_, E>) -> R,
    ) -> Option<R> {
        let mut entity = self.entity_model(entity_id).ok()?;
        Some(Ctx::run(self, entity_id, |ctx| run(entity.get_mut(), ctx)))
    }

    /// An entity of a type known here, taken out of the app until the guard is dropped, see [`Ctx::entity`].
    fn entity_model<E: 'static>(&self, entity_id: EntityId) -> io::Result<ModelGuard<E>> {
        self.hosted_entity(entity_id)?.model.guard()
    }

    /// A component of an entity, taken out of the app until the guard is dropped, see [`Ctx::component`].
    fn component_model<C: 'static>(&self, entity_id: EntityId) -> io::Result<ModelGuard<C>> {
        self.hosted_entity(entity_id)?.components.get(&TypeId::of::<C>())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "it has no such component"))?
            .guard()
    }

    // -- Their creation and their end --

    /// A new entity, here, created by another one and destroyed with it, made by this function, see [`Ctx::create_with`].
    fn create_entity<E: Entity<State = S>>(
        &mut self,
        creator: EntityId,
        make: impl FnOnce(&mut Ctx<'_, E>) -> E,
    ) -> io::Result<EntityRef<E>> {

        let ty = self.entity_type(E::NAME)?;
        let id = self.new_entity_id();

        self.insert_hosted(id, ty);
        if let Some(hosted) = self.hosted.get_mut(&id) {
            hosted.creator = Some(creator);
        }

        let entity = Ctx::run(self, id, make);

        // It may have destroyed itself.
        if let Some(hosted) = self.hosted.get_mut(&id) {
            hosted.model.put(Box::new(entity));
            self.tell_draining(id);
        }
        Ok(EntityRef::new(self.cluster_base, id))

    }

    /// Load an entity to be created here from its data, on a worker thread, then make it.
    fn load_entity(&mut self, create: ClusterCreate) {

        let id = create.entity;
        let loader = self.entity_type(&create.type_name).and_then(|ty| {
            ty.data_loader().ok_or_else(|| io_invalid_data(format_args!("no base creates it from its data")))
        });

        let type_name: Arc<str> = Arc::from(create.type_name);
        self.loading.insert(id);
        match loader {
            Ok(loader) => {
                let state = Arc::clone(&self.state);
                self.workers.run_then(
                    WorkerLane::Entity(id),
                    move || loader(&state, create.data),
                    move |app, loaded| app.entity_loaded(id, &type_name, loaded.unwrap_or_else(|e| Err(e.into()))),
                );
            }
            Err(e) => self.entity_loaded(id, &type_name, Err(e)),
        }

    }

    /// An entity created from its data is loaded, if it could be: it is made.
    fn entity_loaded(&mut self, entity_id: EntityId, type_name: &str, loaded: io::Result<Loaded>) {
        self.loading.remove(&entity_id);
        if let Err(e) = self.host_entity(entity_id, type_name, loaded.map(MakeFrom::Loaded)) {
            warn!(entity = %entity_id, "Failed to create a {type_name}: {e}");
        }
    }

    /// Make here an entity of an id known before it: the only one of its type, that of an account, or one created from any
    /// base. If that fails, or what it is made from did, it is gone at once, and what waited for it is told so.
    fn host_entity(&mut self, entity_id: EntityId, type_name: &str, from: io::Result<MakeFrom>) -> io::Result<()> {

        let made = from.and_then(|from| self.make_entity(entity_id, type_name, from));
        if made.is_err() {
            if self.hosted.contains_key(&entity_id) {
                self.destroy_entity(entity_id);
            } else {
                self.cluster_entity_over(entity_id, HashSet::new());
            }
        }

        let early = self.cluster_early
            .extract_if(.., |early| early.entity == entity_id)
            .map(|early| early.task)
            .collect::<Vec<_>>();

        for task in early.into_iter().rev() {
            self.tasks.push_front(task);
        }

        made

    }

    /// Make an entity from this, see [`Self::host_entity`].
    fn make_entity(&mut self, entity_id: EntityId, type_name: &str, from: MakeFrom) -> io::Result<()> {

        let ty = self.entity_type(type_name)?;
        self.insert_hosted(entity_id, Rc::clone(&ty));

        let entity = match from {
            MakeFrom::Nothing => ty.make_global(self, entity_id)?,
            MakeFrom::Loaded(loaded) => ty.make_loaded(self, entity_id, loaded)?,
        };

        // It may have destroyed itself.
        if let Some(hosted) = self.hosted.get_mut(&entity_id) {
            hosted.model.put(entity);
            self.tell_draining(entity_id);
        }
        Ok(())

    }

    /// Keep a new entity, still to be put there, with what the clients are to know of it if the script has it.
    fn insert_hosted(&mut self, entity_id: EntityId, ty: Rc<dyn AnyEntityType<S>>) {
        let key = ty.members().map(|members| self.insert_entity(entity_id, members.entity().script_type_id()));
        self.hosted.insert(entity_id, Hosted {
            ty,
            model: ModelSlot::default(),
            components: HashMap::new(),
            creator: None,
            key,
            client: None,
            account_id: entity_id.account_id(),
            watching: HashSet::new(),
        });
    }

    /// Tell a new entity that this base drains, if it does.
    fn tell_draining(&mut self, entity: EntityId) {
        if self.is_draining() {
            self.tasks.push_back(Task::Hook { entity, hook: Hook::Drain });
        }
    }

    /// Destroy an entity, with those it created: its client is disconnected, unless it is moving to another entity, and those
    /// watching it are told.
    fn destroy_entity(&mut self, entity_id: EntityId) {

        let created = self.hosted.iter()
            .filter(|(_, hosted)| hosted.creator == Some(entity_id))
            .map(|(&created, _)| created)
            .collect::<Vec<_>>();

        for created in created {
            self.destroy_entity(created);
        }

        let Some(hosted) = self.remove_hosted(entity_id) else { return };

        if let Some(client) = hosted.client.filter(|client| !self.cluster_client_moves.contains_key(client)) {
            if let Err(e) = self.disconnect_client(client) {
                debug!(%client, "Failed to send a client the last it was told: {e}");
            }
        }

        self.cluster_entity_over(entity_id, hosted.watching);

    }

    /// Forget an entity, which is over, with what it asked for.
    fn remove_hosted(&mut self, entity_id: EntityId) -> Option<Hosted<S>> {

        let hosted = self.hosted.remove(&entity_id)?;

        if let Some(key) = hosted.key {
            self.remove_entity(key);
        }

        let spaces = self.space_keys.values()
            .copied()
            .filter(|space| self.spaces.get(space.slot).is_some_and(|space| space.owner == entity_id))
            .collect::<Vec<_>>();

        for space in spaces {
            self.destroy_space(space);
        }

        self.timers.retain(|timer| timer.entity != entity_id);
        self.awaited_clients.retain(|_, client| client.entity != Some(entity_id));

        let watched = self.cluster_watched.iter()
            .filter(|(_, watched)| watched.watchers.contains(&entity_id))
            .map(|(&watched, _)| watched)
            .collect::<Vec<_>>();

        for watched in watched {
            self.unwatch_entity(entity_id, watched);
        }

        if let Some(account_id) = hosted.account_id {
            self.leave_account_later(account_id);
        }

        Some(hosted)

    }

    /// Whether an entity is this other one, or was created by it, or by one that it created…
    fn is_created_by(&self, mut entity_id: EntityId, creator: EntityId) -> bool {
        while entity_id != creator {
            let Some(next) = self.hosted.get(&entity_id).and_then(|hosted| hosted.creator) else { return false };
            entity_id = next;
        }
        self.hosted.contains_key(&entity_id)
    }

    /// The type of this name.
    fn entity_type(&self, type_name: &str) -> io::Result<Rc<dyn AnyEntityType<S>>> {
        self.types.get(type_name).cloned()
            .ok_or_else(|| io_invalid_data(format_args!("{type_name} isn't registered")))
    }

    /// An entity here, if not gone.
    fn hosted_entity(&self, entity_id: EntityId) -> io::Result<&Hosted<S>> {
        self.hosted.get(&entity_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("the entity {entity_id} isn't here")))
    }

    /// The id of an entity on this base, maybe gone since: an error if it is on another one.
    fn entity_id_here<E: ?Sized>(&self, entity: EntityRef<E>) -> io::Result<EntityId> {
        if entity.base() == self.cluster_base {
            Ok(entity.entity_id())
        } else {
            Err(io::Error::new(io::ErrorKind::NotFound, format!("the entity {entity} isn't on this base")))
        }
    }

    // -- What they ask for --

    /// Have an entity called once this delay has passed, see [`Ctx::after`].
    fn add_timer<E: Entity<State = S>>(
        &mut self,
        entity: EntityId,
        delay: Duration,
        run: impl FnOnce(&mut E, &mut Ctx<'_, E>) -> io::Result<()> + 'static,
    ) {
        self.timers.push(Timer {
            at: Instant::now() + delay,
            entity,
            run: Box::new(move |app| {
                if let Some(Err(e)) = app.run_entity(entity, run) {
                    warn!(%entity, "Failed to do what an entity asked for later: {e}");
                }
            }),
        });
    }

    /// Do a job for an entity on a worker thread, then call the entity with its result, see [`Ctx::run_apart`]. If the job
    /// panics, the entity is destroyed: nobody knows what was done, so what it holds may no longer be right.
    fn add_job<E: Entity<State = S>, Done: Send + 'static>(
        &mut self,
        entity: EntityId,
        job: impl FnOnce(&S) -> Done + Send + 'static,
        then: impl FnOnce(&mut E, &mut Ctx<'_, E>, Done) -> io::Result<()> + Send + 'static,
    ) {
        let state = Arc::clone(&self.state);
        let account_id = self.hosted.get(&entity).and_then(|hosted| hosted.account_id);
        let lane = account_id.map_or(WorkerLane::Entity(entity), WorkerLane::Account);
        self.workers.run_then(lane, move || job(&state), move |app, result| {
            match result.map(|result| app.run_entity(entity, |entity, ctx| then(entity, ctx, result))) {
                Ok(Some(Err(e))) => warn!(%entity, "Failed to handle what was done apart: {e}"),
                Ok(_) => {}
                Err(e) => {
                    warn!(%entity, "Destroyed an entity: a job it asked for failed, {e}");
                    app.destroy_entity(entity);
                }
            }
        });
    }

}

// ============ //
//    LOGINS    //
// ============ //

/// The clients on their way here: logging in, maybe again with [`Ctx::log_in_again`], or moved to an entity here by
/// [`Ctx::move_client`].
///
/// ```text
///   to an account                    to another entity
///        │ LoginKey, from the login app   │ ClusterClientMove
///        │ or ClusterClientMove           │
///        ▼                                │
///   waits for the base that had           │
///   the account, if any                   │
///        ▼                                │
///   its data is read, on a worker thread, │
///   see Registration::from_login          │
///        ▼                                │
///   the entity of the account is made     │
///   from it                               ▼
///        │                           waits for the client, LOGIN_WAIT at most
///        ▼                                ▼ LoginKey
///   the client is accepted, and ready once it enables its entities
/// ```
impl<S: Send + Sync + 'static> App<S> {

    /// A client logs in with a key: that of one on its way here, else of one that the login app handed over.
    fn log_in_client(&mut self, addr: SocketAddr, login_key: u32, attempt: u8) {

        let Some(client) = self.awaited_clients.get_mut(&login_key) else {
            if self.clients.iter().any(|(_, client)| client.login_key == login_key) {
                debug!(%addr, attempt, "Ignored a login: its client is logged in");
            } else if let Err(e) = self.take_login(addr, login_key, attempt) {
                warn!(%addr, attempt, "Refused a login: {e}");
            }
            return;
        };

        // Its IP only: it may come from another port.
        if client.addr.ip() != addr.ip() {
            warn!(%addr, attempt, account_id = %client.account_id, "Refused a login: invalid address");
        } else {
            client.addr = addr;
            client.asked = true;
            self.accept_client(login_key);
        }

    }

    /// Start the login of a client that the login app handed over with its key, if it did.
    fn take_login(&mut self, addr: SocketAddr, login_key: u32, attempt: u8) -> io::Result<()> {

        let record = self.database.login_take(login_key, addr.ip())?
            .ok_or_else(|| io_invalid_data(format_args!("invalid key")))?;
        <Blowfish>::new_from_slice(&record.blowfish_key)
            .map_err(|_| io_invalid_data(format_args!("invalid blowfish key")))?;
        let account_id: AccountId = SimpleCodec::read(&mut &record.data[..])?;

        info!(%addr, attempt, %account_id, "Started a login");
        self.tasks.push_back(Task::LogIn {
            login_key,
            client: AwaitedClient {
                addr,
                account_id,
                blowfish_key: Arc::from(record.blowfish_key),
                entity: None,
                first_call: None,
                knows_account: false,
                loading: false,
                asked: true,
                since: Instant::now(),
            },
        });
        Ok(())

    }

    /// Have a client play the entity that the former one of its account was moved to here, if any, else host that account: its
    /// former client goes first, one here now, and one on another base before the account is read.
    fn start_login(&mut self, login_key: u32, client: AwaitedClient) -> io::Result<()> {

        let account_id = client.account_id;
        if let Some(entity) = self.moved_to_entity(account_id) {
            self.resume_entity(login_key, client, entity);
            return Ok(());
        }

        // Before the other goes, for the account to stay here meanwhile.
        let former_base = self.host_account(account_id, None)?;

        self.replace_account(account_id, None);
        self.awaited_clients.insert(login_key, client);
        if let Some(former_base) = former_base {
            self.ask_account(account_id, former_base);
        }
        if !self.cluster_account_waits.contains_key(&account_id) {
            self.load_account(account_id);
        }
        Ok(())

    }

    /// The entity here that the client of this account was moved to, maybe gone since, unless that client is leaving it.
    fn moved_to_entity(&self, account_id: AccountId) -> Option<EntityId> {
        self.hosted.iter()
            .find(|&(&entity, hosted)| {
                hosted.account_id == Some(account_id) && entity.account_id().is_none() && !self.is_client_leaving(hosted.client)
            })
            .map(|(&entity, _)| entity)
    }

    /// Whether this client of an entity, if any, is moving to another one.
    fn is_client_leaving(&self, client: Option<ClientKey>) -> bool {
        client.is_some_and(|client| self.cluster_client_moves.contains_key(&client))
    }

    /// Have a client log in to an entity that the former one of its account was moved to: that one goes, if still there or
    /// on its way.
    fn resume_entity(&mut self, login_key: u32, mut client: AwaitedClient, entity: EntityId) {

        info!(account_id = %client.account_id, %entity, "Resumed an entity: its player logged in again");
        self.take_client(entity);

        client.entity = Some(entity);
        self.awaited_clients.insert(login_key, client);
        self.accept_client(login_key);

    }

    /// Take the client of an entity, if still there or on its way: its player logged in again from another one, which it is
    /// told first if there, then that it is gone.
    fn take_client(&mut self, entity: EntityId) {

        let client = self.hosted.get(&entity).and_then(|hosted| hosted.client);
        if let Some(client) = client {
            info!(%client, %entity, "Replaced a client: its player logged in again");
            self.run_hook(entity, Hook::Replaced);
            self.client_disconnected(client, Disconnection::Server);
        } else if self.is_client_awaited(entity) {
            self.awaited_clients.retain(|_, client| client.entity != Some(entity));
            self.tasks.push_back(Task::Hook { entity, hook: Hook::ClientLost });
        }

    }

    /// This account is now played by another entity, here or on another base, `replacing` being that one if it is here. The
    /// entity of the account is destroyed, told first if its client stays there: its player logged in again from another one.
    /// So is an entity being made. One that the client was moved to only loses it, and no longer is of that account, unless
    /// the client is leaving it, see [`Self::cluster_end_client_move`].
    fn replace_account(&mut self, account_id: AccountId, replacing: Option<EntityId>) {

        let replaced = self.hosted.iter()
            .filter(|&(&entity, hosted)| hosted.account_id == Some(account_id) && Some(entity) != replacing)
            .map(|(&entity, hosted)| (entity, self.is_client_leaving(hosted.client)))
            .collect::<Vec<_>>();

        for (entity, client_leaving) in replaced {

            let own = entity.account_id().is_some();
            if !client_leaving {
                self.take_client(entity);
            }

            if own {
                self.destroy_entity(entity);
            } else if !client_leaving && let Some(hosted) = self.hosted.get_mut(&entity) {
                hosted.account_id = None;
                self.leave_account_later(account_id);
            }

        }

        let loading = self.awaited_clients
            .extract_if(|_, client| client.account_id == account_id && client.entity.is_none())
            .count();

        for _ in 0..loading {
            self.leave_account_later(account_id);
        }

    }

    /// Have the entity of an account loaded, no other base using it any longer, if a client logs in to it.
    fn load_account(&mut self, account_id: AccountId) {

        let loading = self.awaited_clients.iter_mut()
            .find(|(_, client)| client.account_id == account_id && client.entity.is_none() && !client.loading);
        let Some((&login_key, client)) = loading else { return };
        client.loading = true;

        let loader = self.account_type.as_ref().and_then(|ty| Some((ty.name(), ty.login_loader()?)));
        let state = Arc::clone(&self.state);
        let database = Arc::clone(&self.database);
        self.workers.run_then(
            WorkerLane::Account(account_id),
            move || {
                let (type_name, loader) = loader
                    .ok_or_else(|| io_invalid_data(format_args!("no entity is registered for the accounts")))?;
                let account = database.account_record_by_id(account_id)?
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such account"))?;
                Ok((type_name, loader(&state, account)?))
            },
            move |app, loaded| app.account_loaded(login_key, account_id, loaded.unwrap_or_else(|e| Err(e.into()))),
        );

    }

    /// The entity of an account is loaded, if it could be, and if its client isn't gone meanwhile: it is made, and its client
    /// accepted.
    fn account_loaded(&mut self, login_key: u32, account_id: AccountId, loaded: io::Result<(&'static str, Loaded)>) {

        if !self.awaited_clients.contains_key(&login_key) {
            return;
        }

        let made = match loaded.and_then(|loaded| Ok((self.account_entity(account_id)?, loaded))) {
            Ok((id, (type_name, loaded))) => {

                let mut first_call = None;
                if let Some(client) = self.awaited_clients.get_mut(&login_key) {
                    client.entity = Some(id);
                    first_call = client.first_call.take();
                }

                let hosted = self.host_entity(id, type_name, Ok(MakeFrom::Loaded(loaded)));
                if let Some((method, args)) = first_call.filter(|_| hosted.is_ok()) {
                    self.tasks.push_front(Task::Call(ClusterCall { entity: id, method, args }));
                }
                hosted

            }
            Err(e) => {
                self.leave_account_later(account_id);
                Err(e)
            }
        };

        match made {
            Ok(()) => self.accept_client(login_key),
            Err(e) => {
                warn!(%account_id, "Refused a login: failed to make its account: {e}");
                self.awaited_clients.remove(&login_key);
            }
        }

    }

    /// The entity that this account has here, made or not.
    fn account_entity(&self, account_id: AccountId) -> io::Result<EntityId> {
        EntityId::of_account(account_id)
            .ok_or_else(|| io_invalid_data(format_args!("no entity id is left for the account {account_id}")))
    }

    /// Accept an awaited client, if it asked to log in, and if its entity is made.
    fn accept_client(&mut self, login_key: u32) {

        let Some(awaited) = self.awaited_clients.get(&login_key).filter(|client| client.asked) else { return };
        let Some(entity) = awaited.entity else { return };
        let addr = awaited.addr;

        // A client before it at the same address is gone, never having said so.
        if let Some(&previous) = self.client_keys.get(&addr) {
            self.client_disconnected(previous, Disconnection::Replaced);
        }

        let Some(awaited) = self.awaited_clients.remove(&login_key) else { return };
        let account_id = awaited.account_id;
        let client = match self.answer_login_success(login_key, awaited, entity) {
            Ok(client) => client,
            Err(e) => {
                warn!(%addr, %account_id, "Failed to accept a login: {e}");
                self.tasks.push_back(Task::Hook { entity, hook: Hook::ClientLost });
                return;
            }
        };

        info!(%client, %account_id, %entity, "Logged in a client");
        if let Some(hosted) = self.hosted.get_mut(&entity) {
            hosted.client = Some(client);
        }

        let frequency = (1.0 / TICK.as_secs_f32()) as u8;
        if let Err(e) = self.tell_update_frequency(client, frequency, UPDATE_FREQUENCY_UNKNOWN) {
            warn!(%client, "Failed to send the update frequency: {e}");
        }

    }

    /// A client is ready for entities: it is given the one it plays, which is told.
    fn enable_entities(&mut self, client: ClientKey) {

        let Ok(state) = self.client(client) else { return };
        if state.player.is_some() {
            debug!(%client, "Ignored a client enabling its entities: it has one");
            return;
        }

        let entity = state.entity;
        if !state.knows_account && entity.account_id().is_none() {
            if let Err(e) = self.give_virtual_account(client) {
                warn!(%client, "Failed to give a client a virtual account: {e}");
                self.client_disconnected(client, Disconnection::Server);
            }
            return;
        }

        match self.create_base_player(client, entity) {
            Ok(()) => {
                info!(%client, %entity, "Gave a client its entity");
                self.tasks.push_back(Task::Hook { entity, hook: Hook::ClientReady });
            }
            Err(e) => {
                warn!(%client, %entity, "Failed to give a client its entity: {e}");
                self.client_disconnected(client, Disconnection::Server);
            }
        }

    }

    /// Give a client a virtual account, see [`AccountEntity`], which it is told to leave at once: it keeps what it needs of it,
    /// then enables its entities again, to be given the one it plays. Nothing of that account stays here.
    fn give_virtual_account(&mut self, client: ClientKey) -> io::Result<()> {

        let ty = self.account_type.clone()
            .ok_or_else(|| io_invalid_data(format_args!("no entity is registered for the accounts")))?;
        let account_id = self.client(client)?.account_id;
        let entity = self.account_entity(account_id)?;
        let account = self.database.account_record_by_id(account_id)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such account"))?;

        if self.hosted.contains_key(&entity) {
            return Err(io_invalid_data(format_args!("the entity {entity} of the account is still here")));
        }

        self.insert_hosted(entity, Rc::clone(&ty));
        ty.set_account_properties(self, entity, &account);
        let given = self.create_base_player(client, entity);
        self.remove_hosted(entity);

        if let Some(state) = self.clients.get_mut(client.slot) {
            state.player = None;
            state.knows_account = true;
        }

        given?;
        self.send_simple_element(client, client::element::ResetEntities { keep_player_on_base: false })?;
        info!(%client, %account_id, "Gave a client a virtual account");
        Ok(())

    }

    /// Forget the awaited clients that never came.
    fn forget_absent_clients(&mut self) {

        let absent = self.awaited_clients
            .extract_if(|_, client| client.since.elapsed() >= LOGIN_WAIT)
            .map(|(_, client)| client)
            .collect::<Vec<_>>();

        for client in absent {
            info!(addr = %client.addr, account_id = %client.account_id, "Forgot a client: it never logged in");
            match client.entity {
                Some(entity) => self.tasks.push_back(Task::Hook { entity, hook: Hook::ClientLost }),
                None => self.leave_account_later(client.account_id),
            }
        }

    }

}

/// A client on its way here.
#[derive(Debug)]
struct AwaitedClient {
    /// Where it is, whose IP its login must come from.
    addr: SocketAddr,
    /// The account of its player.
    account_id: AccountId,
    /// The key its channel is encrypted with.
    blowfish_key: Arc<[u8]>,
    /// The entity it is to play, none until the one of its account is made.
    entity: Option<EntityId>,
    /// The method that the entity of its account is called with as it is made, if any, with the arguments encoded, see
    /// [`Ctx::log_in_again`].
    first_call: Option<(String, Vec<u8>)>,
    /// Whether it was given the entity of its account before, virtual or not, on any base: not if it just logged in.
    knows_account: bool,
    /// Whether its account is being read, on a worker thread.
    loading: bool,
    /// Whether it waits for its login to be answered.
    asked: bool,
    /// Since when it is awaited, see [`LOGIN_WAIT`].
    since: Instant,
}

/// Why a client is no longer here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disconnection {
    /// It said that it goes, for this reason, see [`element::DisconnectClient`].
    Client(u8),
    /// It wasn't heard from for [`CLIENT_TIMEOUT`].
    Timeout,
    /// Another one logged in from its address.
    Replaced,
    /// An entity asked for it, see [`Ctx::disconnect`], it could not be given its own, or its player logged in again from
    /// another one.
    Server,
}

// ============= //
//    CLIENTS    //
// ============= //

/// Its clients: their login, the resources they are sent, their switch to another base app, and how
/// they go.
impl<S: Send + Sync + 'static> App<S> {

    /// Accept the login of an awaited client, which logs in with this key to play this entity, with a new session key: all it
    /// is sent from then on is encrypted, this answer included. It fails if the client no longer waits for it.
    fn answer_login_success(&mut self, login_key: u32, awaited: AwaitedClient, entity: EntityId) -> io::Result<ClientKey> {

        let addr = awaited.addr;
        let blowfish = Blowfish::new_from_slice(&awaited.blowfish_key)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid blowfish key"))?;
        let request_id = self.pending_clients.remove(&addr)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "its client no longer waits for it"))?;

        let session_key = OsRng.next_u32();
        let slot = self.clients.insert(ClientState {
            login_key,
            session_key,
            blowfish_key: awaited.blowfish_key,
            account_id: awaited.account_id,
            knows_account: awaited.knows_account,
            entity,
            player: None,
            witness: None,
            heard: Instant::now(),
        });
        let key = ClientKey { slot, addr };
        self.client_keys.insert(addr, key);

        self.socket.set_encryption(addr, Arc::new(blowfish));

        self.bundle.clear();
        self.bundle.element_writer().write_simple_reply(SessionKey { session_key }, request_id)?;
        self.protocol.off_channel(addr).prepare(&mut self.bundle, false);
        self.socket.send_bundle(&self.bundle, addr)?;

        Ok(key)

    }

    /// Tell a client the server's update frequency and its game time, see
    /// [`TickClock::ended`], which the real server does right after the login reply.
    /// `unknown` is a field of unknown meaning, see
    /// [`client::element::UpdateFrequencyNotification`].
    fn tell_update_frequency(&mut self, client: ClientKey, frequency: u8, unknown: u16) -> io::Result<()> {
        self.send_simple_element(client, client::element::UpdateFrequencyNotification {
            frequency,
            unknown,
            game_time: self.clock.ended(),
        })
    }

    /// Tell the client to disconnect and reconnect to a (possibly different) base app
    /// address, then forget it, see [`Self::disconnect_client`]: it comes back, if to this app,
    /// as another client, from another address. The switch is sent again until the
    /// client acknowledges it, see [`Self::has_unacknowledged_switches`].
    fn switch_client_base_app(&mut self, client: ClientKey, base_addr: SocketAddrV4, reset_entities: bool) -> io::Result<()> {

        self.send_simple_element(client, client::element::SwitchBaseApp {
            base_addr: base_addr.into(),
            reset_entities,
        })?;

        self.switched_clients.insert(client.addr);
        self.disconnect_client(client)

    }

    /// Whether a client it switched to another base app may not have its switch yet:
    /// some of what it sent the client waits for its acknowledgment, not given up yet.
    fn has_unacknowledged_switches(&self) -> bool {
        self.switched_clients.iter().any(|addr| self.protocol.awaits_acknowledgment(*addr))
    }

    /// Push a resource to the client (`ResourceHeader` followed by one or more
    /// `ResourceFragment`s), e.g. in response to `ClientCommandsPort.doCmdInt3` asking
    /// for a `RES_STREAM` reply. `data` is sent as-is, chunked into fragments -- any
    /// compression/framing (e.g. WoT's zlib+pickle blobs) is the caller's job, since
    /// this library has no opinion on it.
    ///
    /// Sent as one reliable bundle per fragment rather than one giant multi-packet
    /// bundle: `Protocol`'s own bundle-fragment reassembly has a hardcoded 10s timeout
    /// (`FRAGMENT_TIMEOUT`), and real captured traffic paces large resources over
    /// several seconds of separate fragments rather than one burst. Fragments are 8 KB,
    /// like the real server's (up to 9.8 KB for a 443 KB account cache), so that a
    /// resource that large fits the 256 fragments a one-byte sequence number can count.
    /// What waits in the client's outbox is sent before, to keep the order it was written
    /// in.
    fn push_resource(&mut self, client: ClientKey, res_id: u16, description: Vec<u8>, data: &[u8]) -> io::Result<()> {

        self.client(client)?;
        let addr = client.addr;

        if data.len() > RESOURCE_FRAGMENT_SIZE * 256 {
            return Err(io_invalid_data(format_args!("resource of {} bytes, more than 256 fragments", data.len())));
        }

        self.outbox.flush(addr, &mut self.protocol, &self.socket)?;

        self.bundle.clear();
        self.bundle.element_writer().write_simple(client::element::ResourceHeader { id: res_id, description })?;
        self.protocol.channel(addr, None).prepare(&mut self.bundle, true);
        self.socket.send_bundle(&self.bundle, addr)?;

        let chunks: Vec<&[u8]> = if data.is_empty() {
            vec![&[]]
        } else {
            data.chunks(RESOURCE_FRAGMENT_SIZE).collect()
        };

        let last_seq = (chunks.len() - 1) as u8;

        for (seq, chunk) in chunks.into_iter().enumerate() {
            self.bundle.clear();
            self.bundle.element_writer().write_simple(client::element::ResourceFragment {
                id: res_id,
                sequence_num: seq as u8,
                last: seq as u8 == last_seq,
                data: chunk.to_vec(),
            })?;
            self.protocol.channel(addr, None).prepare(&mut self.bundle, true);
            self.socket.send_bundle(&self.bundle, addr)?;
        }

        Ok(())

    }

    /// Forget a client, after sending it what waits for it: told to go, kicked say. Its entity isn't told.
    fn disconnect_client(&mut self, client: ClientKey) -> io::Result<()> {
        self.client(client)?;
        let flushed = self.outbox.flush(client.addr, &mut self.protocol, &self.socket);
        self.forget_client(client);
        flushed
    }

    /// Forget the clients unheard for [`CLIENT_TIMEOUT`].
    fn time_out_clients(&mut self) {

        let now = Instant::now();
        let gone = self.client_keys.values()
            .copied()
            .filter(|key| self.clients.get(key.slot).is_some_and(|state| now.duration_since(state.heard) >= CLIENT_TIMEOUT))
            .collect::<Vec<_>>();

        for client in gone {
            self.client_disconnected(client, Disconnection::Timeout);
        }

    }

    /// A client is gone, sent what waited for it if it was asked to go: its entity is told.
    fn client_disconnected(&mut self, client: ClientKey, reason: Disconnection) {

        let Some(state) = self.clients.get(client.slot) else { return };
        let entity = state.entity;
        info!(%client, ?reason, account_id = %state.account_id, "Disconnected a client");

        if reason == Disconnection::Server {
            if let Err(e) = self.disconnect_client(client) {
                debug!(%client, "Failed to send a client the last it was told: {e}");
            }
        } else {
            self.forget_client(client);
        }

        self.tasks.push_back(Task::Hook { entity, hook: Hook::ClientLost });

    }

    /// Forget a client, and its address if still its: its entity no longer has one, and is out of its space.
    fn forget_client(&mut self, key: ClientKey) {

        if self.client_keys.get(&key.addr) == Some(&key) {
            self.client_keys.remove(&key.addr);
        }

        let Some(state) = self.clients.remove(key.slot) else { return };
        self.cluster_client_moves.remove(&key);
        self.outbox.remove(key.addr);

        if let Some(player) = state.player {
            self.leave_space(player);
            if let Some(player) = self.entities.get_mut(player.slot) {
                player.client = None;
            }
        }
        if let Some(hosted) = self.hosted.get_mut(&state.entity).filter(|hosted| hosted.client == Some(key)) {
            hosted.client = None;
        }

    }

    /// A logged in client, if not gone.
    fn client(&self, key: ClientKey) -> io::Result<&ClientState> {
        self.clients.get(key.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such client: {}", key.addr)))
    }

    /// The outbox of a logged in client.
    fn client_outbox(&mut self, key: ClientKey) -> io::Result<&mut ClientOutbox> {
        self.client(key)?;
        self.outbox.client(key.addr, &mut self.protocol, &self.socket)
    }

    /// Write a simple element to a client's outbox.
    fn send_simple_element<T: SimpleElement>(&mut self, client: ClientKey, element: T) -> io::Result<()> {
        self.client_outbox(client)?.write_simple(element)
    }

}

/// A logged in client: its address and its place among the app's clients, which no later client at the same address takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct ClientKey {
    /// Its place among the app's clients.
    slot: SlotKey,
    /// The address the client is at.
    addr: SocketAddr,
}

impl fmt::Display for ClientKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.addr, f)
    }
}

/// A logged in client of the base app.
#[derive(Debug)]
struct ClientState {
    /// The key it logged in with.
    login_key: u32,
    /// The session key for this client.
    session_key: u32,
    /// The blowfish key for encryption of this client's packets.
    blowfish_key: Arc<[u8]>,
    /// The account of its player.
    account_id: AccountId,
    /// Whether it was given the entity of its account, virtual or not, see [`App::give_virtual_account`].
    knows_account: bool,
    /// The entity it plays, maybe gone while it is moving to another.
    entity: EntityId,
    /// What it knows of that entity, once given it. There's only ever one at a time: a base
    /// method call carries no entity id of its own -- it always targets this one.
    player: Option<EntityKey>,
    /// What it knows of the space its player is in (e.g. its `Avatar` while in a
    /// battle), which its cell calls go to, see [`App::enter_space_as_player`].
    witness: Option<Witness>,
    /// When it was last heard from, see [`CLIENT_TIMEOUT`].
    heard: Instant,
}

// ===================== //
//    WHAT IS SHOWN     //
// ===================== //

/// What the clients know of its entities: their ids, their properties and their components.
///
/// The properties of an entity are only kept until a client has it: its creation there is made from them.
impl<S: Send + Sync + 'static> App<S> {

    /// A new entity id, for one created here: no entity here has it, and none gets it until the ids wrap around.
    fn new_entity_id(&mut self) -> EntityId {
        loop {
            let entity = EntityId(self.entities_next_id.0 % EntityId::FIRST_ANYWHERE.0);
            self.entities_next_id += 1;
            if entity.0 != 0 && !self.hosted.contains_key(&entity) {
                break entity;
            }
        }
    }

    /// Set a property of an entity, or of its component, or a value inside one, see [`Ctx::set`].
    fn set_property<C: 'static, V>(&mut self, entity_id: EntityId, property: Property<C, V>, value: V) -> io::Result<()> {

        let (key, ty) = self.shown_entity(entity_id)?;
        let members = members_of::<C, _>(&*ty)?;
        let exposed_id = members.property(property.name())?;
        let path = property.path();

        if is_component::<C, _>(&*ty) {
            let (component, script) = self.component_mut(key, members.script_type_id())?;
            if path.is_empty() {
                component.set_property(exposed_id, |ty| property.into_value(value, ty), script)
            } else {
                component.set_property_at(exposed_id, path, |ty| property.into_inner_value(value, ty), script)
            }
        } else if path.is_empty() {
            self.raw_entity(key)?.set_property(exposed_id, |ty| property.into_value(value, ty))
        } else {
            self.raw_entity(key)?.set_property_at(exposed_id, path, |ty| property.into_inner_value(value, ty))
        }

    }

    /// Replace this range of an array property with these items, or append them without one, see [`Ctx::splice`].
    fn splice_property<C: 'static, I: ScriptType>(
        &mut self,
        entity_id: EntityId,
        property: Property<C, Vec<I>>,
        range: Option<(usize, usize)>,
        items: Vec<I>,
    ) -> io::Result<()> {

        let (key, ty) = self.shown_entity(entity_id)?;
        let members = members_of::<C, _>(&*ty)?;
        let exposed_id = members.property(property.name())?;
        if !property.path().is_empty() {
            return Err(io_invalid_data(format_args!("an array inside a property can only be set whole")));
        }

        if is_component::<C, _>(&*ty) {
            let (component, script) = self.component_mut(key, members.script_type_id())?;
            component.splice_property(exposed_id, range, |ty| property.into_value(items, ty), script)
        } else {
            self.raw_entity(key)?.splice_property(exposed_id, range, |ty| property.into_value(items, ty))
        }

    }

    /// Call a method of the clients of an entity, wherever it is, see [`Ctx::call`].
    fn call_client<E: Entity, C: Component<E>, Callee, A>(
        &mut self,
        entity: EntityRef<E>,
        method: Method<C, Base, Callee, A>,
        args: A,
    ) -> io::Result<()> {

        // One elsewhere is of a type registered here too.
        let here = self.entity_id_here(entity).ok().filter(|id| self.hosted.contains_key(id));
        let ty = self.entity_type(E::NAME)?;
        let members = members_of::<C, _>(&*ty)?;
        let type_id = members.script_type_id();
        let exposed_id = members.client_method(method.name())?;
        let dispatch = self.dispatch.entity_from_id(type_id)
            .ok_or_else(|| unknown_type(type_id))?;
        let args = method.into_values(args, &dispatch.client_methods[usize::from(exposed_id)].args);

        let of_component = TypeId::of::<C>() != TypeId::of::<E>();
        if let Some(id) = here {
            let key = self.entity_key(id)?;
            if of_component {
                self.component_mut(key, type_id)?.0.call_client(exposed_id, args);
                Ok(())
            } else {
                self.raw_entity(key)?.call_client(exposed_id, args)
            }
        } else if of_component {
            Err(io_invalid_data(format_args!("a component is only called on the base of its entity")))
        } else {
            let call = EncodedCall::encode(type_id, exposed_id, &args, dispatch)?;
            self.cluster_call_client(entity, call)
        }

    }

    /// Another base calls the client of an entity here: it is kept if that one is still to be created.
    fn call_client_encoded(&mut self, call: ClusterClientCall) -> io::Result<()> {

        if !self.hosted.contains_key(&call.entity) {
            if self.is_entity_coming(call.entity) {
                return self.cluster_add_early_task(call.entity, Task::ClientCall(call));
            }
            debug!(entity = %call.entity, "Dropped a call to the client of an entity: it is gone");
            return Ok(());
        }

        let (key, ty) = self.shown_entity(call.entity)?;
        let type_id = own_members(&*ty)?.script_type_id();
        let dispatch = self.dispatch.entity_from_id(type_id)
            .ok_or_else(|| unknown_type(type_id))?;
        let (exposed_id, args) = call.call.decode(type_id, dispatch)?;
        self.raw_entity(key)?.call_client(exposed_id, args)

    }

    /// Hold a component of an entity, see [`Ctx::add_component`].
    fn add_component<C: 'static>(&mut self, entity_id: EntityId, component: C) -> io::Result<()> {

        let (key, ty) = self.shown_entity(entity_id)?;
        if !is_component::<C, _>(&*ty) {
            return Err(not_component::<C, _>(&*ty));
        }

        let components = self.hosted.get_mut(&entity_id)
            .map(|hosted| &mut hosted.components)
            .ok_or_else(|| no_entity(key))?;
        if components.contains_key(&TypeId::of::<C>()) {
            return Err(io_invalid_data(format_args!("the entity {key} has this component already")));
        }

        components.entry(TypeId::of::<C>()).or_default().put(Box::new(component));
        Ok(())

    }

    /// Show a component of an entity to clients, see [`Ctx::show_component`].
    fn show_component<C: 'static>(&mut self, entity_id: EntityId, audience: Audience) -> io::Result<()> {

        let (key, ty) = self.shown_entity(entity_id)?;
        let component = ty.members()
            .and_then(|members| members.component(TypeId::of::<C>()))
            .ok_or_else(|| not_component::<C, _>(&*ty))?;

        let mut component = ComponentState::new(component, audience, &self.dispatch)?;
        let state = self.entities.get_mut(key.slot)
            .ok_or_else(|| no_entity(key))?;
        if state.components.iter().any(|(_, other)| other.script_type_id() == component.script_type_id()) {
            return Ok(());
        }

        if let Some(cell) = &mut state.cell {
            let space = self.spaces.get_mut(cell.space.slot)
                .ok_or_else(|| no_space(cell.space))?;
            cell.place_component(&mut component, &mut space.nrl_nodes, &self.dispatch)?;
        }

        state.components.insert(component);
        Ok(())

    }

    /// Remove a component of an entity, see [`Ctx::remove_component`].
    fn remove_component<C: 'static>(&mut self, entity_id: EntityId) -> io::Result<()> {

        let (key, ty) = self.shown_entity(entity_id)?;
        let type_id = members_of::<C, _>(&*ty)?.script_type_id();
        let state = self.entities.get_mut(key.slot)
            .ok_or_else(|| no_entity(key))?;

        let slot = state.components.iter()
            .find(|(_, component)| component.script_type_id() == type_id)
            .map(|(slot, _)| slot);

        let model = self.hosted.get_mut(&entity_id).and_then(|hosted| hosted.components.remove(&TypeId::of::<C>()));
        if slot.is_none() && model.is_none() {
            return Err(not_shown(key));
        }

        if let Some(slot) = slot {
            let removed = state.components.remove(slot).and_then(|component| component.removed(slot));
            state.removed_components.extend(removed);
        }
        Ok(())

    }

    /// Whether a component of an entity is shown to clients, see [`Ctx::is_component_shown`].
    fn is_component_shown<C: 'static>(&self, entity_id: EntityId) -> io::Result<bool> {
        let (key, ty) = self.shown_entity(entity_id)?;
        let type_id = members_of::<C, _>(&*ty)?.script_type_id();
        Ok(self.entity_state(key)?.components.iter().any(|(_, component)| component.script_type_id() == type_id))
    }

    /// The component of this type of an entity, with the script.
    fn component_mut(&mut self, key: EntityKey, type_id: u16) -> io::Result<(&mut ComponentState, &ScriptDispatch)> {
        let component = self.entities.get_mut(key.slot)
            .and_then(|state| state.components.iter_mut().find(|(_, component)| component.script_type_id() == type_id))
            .map(|(_, component)| component)
            .ok_or_else(|| not_shown(key))?;

        Ok((component, &self.dispatch))
    }

    /// The property values of an entity, which are also given to the clients that have it: its own right away, or once in a
    /// space, those knowing it at the end of the tick, see [`TICK`].
    fn raw_entity(&mut self, key: EntityKey) -> io::Result<RawEntity<'_>> {

        let state = self.entities.get_mut(key.slot)
            .ok_or_else(|| no_entity(key))?;
        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| unknown_type(state.type_id))?;

        let sink = match (&state.cell, state.client) {
            (Some(cell), _) => {
                let space = self.spaces.get_mut(cell.space.slot)
                    .ok_or_else(|| no_space(cell.space))?;
                EntitySink::Space(&mut space.events)
            }
            (None, Some(client)) => EntitySink::Client(self.outbox.client(client.addr, &mut self.protocol, &self.socket)?),
            (None, None) => EntitySink::Nowhere,
        };

        Ok(RawEntity {
            id: key.id,
            properties: &mut state.properties,
            dispatch,
            sink,
        })

    }

    /// What the clients know of an entity here, with its type: an error if they know nothing of it.
    fn shown_entity(&self, entity_id: EntityId) -> io::Result<(EntityKey, Rc<dyn AnyEntityType<S>>)> {
        Ok((self.entity_key(entity_id)?, Rc::clone(&self.hosted_entity(entity_id)?.ty)))
    }

    /// What the clients know of an entity here: an error if they know nothing of it.
    fn entity_key(&self, entity_id: EntityId) -> io::Result<EntityKey> {
        let hosted = self.hosted_entity(entity_id)?;
        hosted.key.ok_or_else(|| io_invalid_data(format_args!("the script has no {}", hosted.ty.name())))
    }

    /// Give a client the entity that it plays, made from its property values set so far: one that its type says to be in its
    /// creation must have been.
    fn create_base_player(&mut self, client: ClientKey, entity_id: EntityId) -> io::Result<()> {

        let key = self.entity_key(entity_id)?;
        let state = self.entities.get(key.slot)
            .ok_or_else(|| no_entity(key))?;
        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| unknown_type(state.type_id))?;
        let entity_data = data_value(state, dispatch, &dispatch.data_ty)?;

        self.outbox.client(client.addr, &mut self.protocol, &self.socket)?.write(
            client::element::CreateBasePlayer {
                entity_id: key.id,
                entity_type_id: state.type_id,
                entity_data: Cow::Borrowed(&entity_data),
                entity_components_count: dispatch.static_components_count,
            },
            dispatch,
        )?;

        if let Some(state) = self.entities.get_mut(key.slot) {
            state.client = Some(client);
        }
        if let Some(client) = self.clients.get_mut(client.slot) {
            client.player = Some(key);
        }
        Ok(())

    }

    /// What the clients know of an entity, if not gone.
    fn entity_state(&self, key: EntityKey) -> io::Result<&EntityState> {
        self.entities.get(key.slot)
            .ok_or_else(|| no_entity(key))
    }

    /// Keep what the clients are to know of a new entity, of this type and this id, which no other has.
    fn insert_entity(&mut self, entity_id: EntityId, type_id: u16) -> EntityKey {

        let properties = self.dispatch.entity_from_id(type_id).map_or(0, |dispatch| dispatch.properties.len());
        let slot = self.entities.insert(EntityState {
            client: None,
            type_id,
            properties: vec![None; properties],
            components: Slots::default(),
            removed_components: Vec::new(),
            cell: None,
        });

        let key = EntityKey { slot, id: entity_id.0 };
        self.entity_keys.insert(entity_id.0, key);
        key

    }

    /// Forget what the clients know of an entity, which leaves its space.
    fn remove_entity(&mut self, key: EntityKey) {
        self.leave_space(key);
        if self.entities.remove(key.slot).is_some() {
            self.entity_keys.remove(&key.id);
        }
    }

}

/// What the clients know of an entity: the id they know it by, and its place among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct EntityKey {
    /// Its place among those of the app.
    slot: SlotKey,
    /// Its id, as the protocol carries it.
    id: u32,
}

impl fmt::Display for EntityKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.id, f)
    }
}

/// What the clients know of an entity, or are to know.
#[derive(Debug)]
struct EntityState {
    /// The client playing it, once given it.
    client: Option<ClientKey>,
    /// Its wire type id.
    type_id: u16,
    /// Its client-visible property values, by exposed id, when known.
    properties: Vec<Option<Value>>,
    /// Its dynamic components, one of a type at most.
    components: Slots<ComponentState>,
    /// Its dynamic components removed during the tick.
    removed_components: Vec<RemovedComponent>,
    /// Its cell part, once in a space.
    cell: Option<EntityCell>,
}

/// The cell part of an entity, in a space.
#[derive(Debug)]
struct EntityCell {
    /// The space it is in.
    space: SpaceKey,
    /// Where it is.
    position: Vec3,
    /// Roll, pitch and yaw.
    direction: Vec3,
    /// Whether it moved during the tick.
    moved: bool,
    /// The entity it rides, a client's player only, see [`App::teleport_entity`].
    vehicle: Option<EntityId>,
    /// Whether it enters areas of interest with an id alias, see [`EntityInit::alias`].
    alias: bool,
    /// The entity whose client is its own, see [`EntityInit::controlled_by`].
    controlled_by: Option<EntityKey>,
    /// Which clients of its space know it, see [`EntityInit::visibility`].
    visibility: Visibility,
    /// Its NRL node, once it has any component.
    nrl_node: Option<u16>,
}

impl EntityCell {

    /// The cell part of an entity just in its space: it hasn't moved yet, and has no node.
    fn new(space: SpaceKey, position: Vec3, direction: Vec3, alias: bool, controlled_by: Option<EntityKey>, visibility: Visibility) -> Self {
        Self {
            space,
            position,
            direction,
            moved: false,
            vehicle: None,
            alias,
            controlled_by,
            visibility,
            nrl_node: None,
        }
    }

    /// Give a component of it nodes of its space, and one to itself before the first.
    fn place_component(&mut self, component: &mut ComponentState, nodes: &mut NrlNodeIds, script: &ScriptDispatch) -> io::Result<()> {
        if self.nrl_node.is_none() {
            self.nrl_node = Some(nodes.take(1)?);
        }
        component.place(nodes, script)
    }

    /// Whether the given entity controls it, whose client is then its own.
    fn is_controlled_by(&self, entity: EntityKey) -> bool {
        self.controlled_by == Some(entity)
    }

    /// Its position and direction relative to the vehicle it rides, the engine's
    /// `localPosition_`, as its client is told them: its vehicle's origin, as the captured
    /// server tells it, else where it is.
    fn local_position(&self) -> (Vec3, Vec3) {
        if self.vehicle.is_some() { (Vec3::ZERO, Vec3::ZERO) } else { (self.position, self.direction) }
    }

}

/// The members registered of a type of entity.
fn own_members<S>(ty: &dyn AnyEntityType<S>) -> io::Result<&entity::MemberTable> {
    ty.members()
        .map(|members| members.entity())
        .ok_or_else(|| io_invalid_data(format_args!("no member is registered for a {}", ty.name())))
}

/// The members registered of a type of entity, or of its component, whichever `C` is.
fn members_of<C: 'static, S>(ty: &dyn AnyEntityType<S>) -> io::Result<&entity::MemberTable> {
    ty.members()
        .and_then(|members| members.of(TypeId::of::<C>()))
        .ok_or_else(|| not_component::<C, _>(ty))
}

/// Whether `C` is a component of this type of entity, rather than the entity itself.
fn is_component<C: 'static, S>(ty: &dyn AnyEntityType<S>) -> bool {
    ty.members().is_some_and(|members| members.component(TypeId::of::<C>()).is_some())
}

/// A dict of this type, one of those of the creation of a player, of the property values of an entity: an error telling the
/// first one that wasn't set.
fn data_value(state: &EntityState, dispatch: &EntityDispatch, ty: &Ty) -> io::Result<Value> {

    let TyKind::Dict(dict) = ty.unaliased_kind() else {
        return Err(io_invalid_data(format_args!("the creation of an entity is no dict")));
    };

    let mut fields = HashMap::with_capacity(dict.properties.len());
    for field in &dict.properties {
        let value = dispatch.properties.iter()
            .position(|def| def.name == field.name)
            .and_then(|exposed_id| state.properties[exposed_id].clone())
            .ok_or_else(|| io_invalid_data(format_args!("its property {} was never set", field.name)))?;

        fields.insert(Arc::clone(&field.name), value);
    }

    Ok(Value::Dict(fields.into_iter().collect()))

}

/// What of an entity's properties a client gets as it enters its area of interest, in its
/// outer level of detail or in the inner ones: those with a known value, but those for its
/// own client only when it is.
fn visible_properties(state: &EntityState, dispatch: &EntityDispatch, own: bool, inner: bool) -> ChangedProperties {

    let values = state.properties.iter().enumerate()
        .filter_map(|(exposed_id, value)| {
            let def = &dispatch.properties[exposed_id];
            let value = value.as_ref().filter(|_| (own || !def.is_own_client()) && def.detail_level.is_some() == inner)?;
            Some((exposed_id as u8, Arc::clone(&def.name), value.clone()))
        })
        .collect();

    ChangedProperties { values, stopped: None }

}

/// The error of an entity that is gone.
fn no_entity(key: EntityKey) -> io::Error {
    io_invalid_data(format_args!("no such entity: {key}"))
}

/// The error of an entity that is no client's.
fn no_client(key: EntityKey) -> io::Error {
    io_invalid_data(format_args!("the entity {key} has no client"))
}

/// The error of a space that is gone.
fn no_space(key: SpaceKey) -> io::Error {
    io_invalid_data(format_args!("no such space: {key}"))
}

/// The error of an entity type that the script doesn't have.
fn unknown_type(type_id: u16) -> io::Error {
    io_invalid_data(format_args!("unknown entity type: {type_id}"))
}

/// The error of a type of entity never having the component `C`, or no member at all.
fn not_component<C, S>(ty: &dyn AnyEntityType<S>) -> io::Error {
    io_invalid_data(format_args!("{} isn't registered for a {}", std::any::type_name::<C>(), ty.name()))
}

/// The error of an entity not having a component, or not showing it.
fn not_shown(key: EntityKey) -> io::Error {
    io_invalid_data(format_args!("the entity {key} doesn't have this component, or it isn't shown"))
}

/// The error of what needs the lease of this base, lost for now.
fn no_lease() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "this base isn't in the database for now")
}

// ============ //
//    SPACES    //
// ============ //

/// Its spaces, each made by an entity, and what clients are given of them.
impl<S: Send + Sync + 'static> App<S> {

    /// Create a space, of a new id, to be destroyed with this entity at the latest.
    fn create_space(&mut self, owner: EntityId) -> SpaceKey {

        let id = loop {
            let id = self.spaces_next_id.0;
            self.spaces_next_id += 1;
            if id != 0 && !self.space_keys.contains_key(&id) {
                break id;
            }
        };

        let slot = self.spaces.insert(SpaceState {
            owner,
            entities: Vec::new(),
            data: Vec::new(),
            events: Vec::new(),
            nrl_nodes: NrlNodeIds::default(),
        });

        let key = SpaceKey { slot, id };
        self.space_keys.insert(id, key);
        key

    }

    /// Give a space one of its properties, see [`Ctx::set_space_property`].
    fn set_space_property(&mut self, space: SpaceKey, data: Vec<u8>) -> io::Result<()> {
        self.add_space_data(space, SpaceData::Property(data))
    }

    /// Map a geometry into a space, see [`Ctx::add_space_geometry_mapping`].
    fn add_space_geometry_mapping(&mut self, space: SpaceKey, entry_id: SocketAddrV4, path: &str) -> io::Result<()> {
        self.add_space_data(space, SpaceData::GeometryMapping { entry_id, path: path.to_string() })
    }

    /// Destroy a space, which its entities leave.
    fn destroy_space(&mut self, key: SpaceKey) {

        let Some(space) = self.spaces.get(key.slot) else { return };
        for entity in space.entities.clone() {
            self.leave_space(entity);
        }

        self.spaces.remove(key.slot);
        self.space_keys.remove(&key.id);

    }

    /// Keep some data of a space for every client getting into it, and give it to those
    /// already in it.
    fn add_space_data(&mut self, key: SpaceKey, data: SpaceData) -> io::Result<()> {

        let space = self.spaces.get_mut(key.slot)
            .ok_or_else(|| no_space(key))?;

        let clients = space.entities.iter()
            .filter_map(|entity| self.entities.get(entity.slot)?.client)
            .filter(|client| self.clients.get(client.slot).is_some_and(|c| c.witness.is_some()));

        for client in clients {
            data.write(self.outbox.client(client.addr, &mut self.protocol, &self.socket)?, key)?;
        }

        space.data.push(data);
        Ok(())

    }

}

/// The entities in its spaces: how they get in and out, and where they are.
impl<S: Send + Sync + 'static> App<S> {

    /// Get an entity having a client into a space, see [`Ctx::enter_space_as_player`].
    fn enter_space_as_player(&mut self, player: EntityKey, space: SpaceKey, init: PlayerInit) -> io::Result<()> {

        self.leave_space(player);

        let state = self.entity_state(player)?;
        let client = state.client
            .ok_or_else(|| no_client(player))?;
        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| unknown_type(state.type_id))?;
        let data = &self.spaces.get(space.slot)
            .ok_or_else(|| no_space(space))?
            .data;

        let mut cell_data = Vec::new();
        data_value(state, dispatch, &dispatch.cell_data_ty)?.write(&mut cell_data, &dispatch.cell_data_ty)?;
        cell_data.push(dispatch.static_components_count);
        data_value(state, dispatch, &dispatch.cell_components_data_ty)?.write(&mut cell_data, &dispatch.cell_components_data_ty)?;

        let out = self.outbox.client(client.addr, &mut self.protocol, &self.socket)?;
        out.write_simple(client::element::CreateCellPlayer {
            unk_flag: 0,
            space_id: space.id,
            unk_short: 0,
            vehicle_id: init.vehicle_id.0,
            position: init.position,
            packed_xz_scale: init.packed_xz_scale,
            direction: init.direction,
            cell_data,
        })?;
        for data in data {
            data.write(out, space)?;
        }

        // The client controls its cell player from its creation on, ignoring where it is
        // told its player is, until the server takes it back, as the real server does
        // right away: its player then moves as the server tells it.
        out.write_simple(client::element::ControlEntity { entity_id: player.id, on: false })?;

        let mut cell = EntityCell::new(space, init.position, init.direction, true, None, Visibility::Interest);
        cell.vehicle = Some(init.vehicle_id).filter(|vehicle| vehicle.0 != 0);
        self.insert_cell(player, cell)?;

        if let Some(client) = self.clients.get_mut(client.slot) {
            client.witness = Some(Witness::new(player, init.packed_xz_scale));
        }

        Ok(())

    }

    /// Get an entity into a space, see [`Ctx::enter_space`].
    fn enter_space(&mut self, entity: EntityKey, space: SpaceKey, init: EntityInit) -> io::Result<()> {

        self.leave_space(entity);

        let controlled_by = match init.controlled_by {
            Some(controlled_by) => Some(self.entity_key(self.entity_id_here(controlled_by)?)?),
            None => None,
        };

        self.insert_cell(entity, EntityCell::new(
            space,
            init.position,
            init.direction,
            init.alias,
            controlled_by,
            init.visibility,
        ))

    }

    /// Put this cell part of an entity in its space, with the nodes of its components.
    fn insert_cell(&mut self, key: EntityKey, mut cell: EntityCell) -> io::Result<()> {

        let state = self.entities.get_mut(key.slot)
            .ok_or_else(|| no_entity(key))?;
        let space = self.spaces.get_mut(cell.space.slot)
            .ok_or_else(|| no_space(cell.space))?;

        for (_, component) in state.components.iter_mut() {
            cell.place_component(component, &mut space.nrl_nodes, &self.dispatch)?;
        }

        state.cell = Some(cell);
        space.entities.push(key);
        Ok(())

    }

    /// Take an entity out of its space, if in one: it leaves the area of interest of the
    /// clients knowing it, and its own client no longer knows that space.
    fn leave_space(&mut self, entity: EntityKey) {

        let Some(state) = self.entities.get_mut(entity.slot) else { return };
        let Some(cell) = state.cell.take() else { return };

        state.removed_components.clear();
        for (_, component) in state.components.iter_mut() {
            component.leave_space();
        }

        if let Some(space) = self.spaces.get_mut(cell.space.slot) {
            space.entities.retain(|&other| other != entity);
        }

        if let Some(client) = state.client.and_then(|client| self.clients.get_mut(client.slot)) {
            if client.witness.as_ref().is_some_and(|witness| witness.entity == entity) {
                client.witness = None;
            }
        }

    }

    /// The cell part of an entity here.
    fn cell_mut(&mut self, entity_id: EntityId) -> io::Result<(EntityKey, &mut EntityCell)> {
        let key = self.entity_key(entity_id)?;
        self.entities.get_mut(key.slot)
            .and_then(|state| state.cell.as_mut())
            .map(|cell| (key, cell))
            .ok_or_else(|| io_invalid_data(format_args!("the entity {key} is in no space")))
    }

    /// Move the entity of a client at once, see [`Ctx::teleport`].
    fn teleport_entity(&mut self, entity_id: EntityId, vehicle: Option<EntityId>, position: Vec3, direction: Vec3) -> io::Result<()> {

        let (key, cell) = self.cell_mut(entity_id)?;
        cell.position = position;
        cell.direction = direction;
        cell.vehicle = vehicle;
        cell.moved = true;
        let (position, direction) = cell.local_position();
        let space_id = cell.space.id;

        let client = self.entity_state(key)?.client
            .ok_or_else(|| no_client(key))?;
        let out = self.outbox.client(client.addr, &mut self.protocol, &self.socket)?;
        out.write_simple(client::element::ForcedPosition {
            entity_id: key.id,
            space_id,
            vehicle_entity_id: vehicle.map_or(0, |vehicle| vehicle.0),
            unk: 0,
            position,
            direction,
        })

    }

}

/// A space of the app: its id and its place among the app's spaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SpaceKey {
    /// Its place among the app's spaces.
    slot: SlotKey,
    /// The space's id, as the protocol carries it.
    id: u32,
}

impl SpaceKey {

    /// The space's id, as the protocol carries it.
    pub fn id(&self) -> u32 {
        self.id
    }

}

impl fmt::Display for SpaceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.id, f)
    }
}

/// A space: its entities, and what its clients get of it.
#[derive(Debug)]
struct SpaceState {
    /// The entity that it is destroyed with.
    owner: EntityId,
    /// Its entities, in the order they got in it, which they enter areas of interest in.
    entities: Vec<EntityKey>,
    /// Its properties and geometry mappings, which clients get once in it.
    data: Vec<SpaceData>,
    /// What its entities gave their clients during the tick.
    events: Vec<EntityEvent>,
    /// The NRL node ids of its entities and their components.
    nrl_nodes: NrlNodeIds,
}

/// Something of a space its clients get once in it.
#[derive(Debug)]
enum SpaceData {
    /// See [`client::element::SpaceProperty`].
    Property(Vec<u8>),
    /// A geometry mapped at the identity transform.
    GeometryMapping {
        /// The id of its mapping, see [`client::element::AddSpaceGeometryMapping`].
        entry_id: SocketAddrV4,
        /// The geometry's path in the game's resources.
        path: String,
    },
}

impl SpaceData {

    /// Give it to a client in this space.
    fn write(&self, out: &mut ClientOutbox, space: SpaceKey) -> io::Result<()> {
        match self {
            Self::Property(data) => out.write_simple(client::element::SpaceProperty { data: data.clone() }),
            Self::GeometryMapping { entry_id, path } => {

                let mut transform = [0.0; 16];
                for i in 0..4 {
                    transform[i * 5] = 1.0;
                }

                out.write_simple(client::element::AddSpaceGeometryMapping {
                    space_id: space.id,
                    entry_id: (*entry_id).into(),
                    path: path.clone(),
                    transform,
                    unk: 1,
                    rest: Vec::new(),
                })

            }
        }
    }

}

/// Where an entity gets into a space, and who sees it there, see [`Ctx::enter_space`].
#[derive(Debug, Clone, Default)]
pub struct EntityInit {
    /// Where it is.
    pub position: Vec3,
    /// Roll, pitch and yaw.
    pub direction: Vec3,
    /// Whether it enters areas of interest with an id alias, which its position updates
    /// use. Each client asks for one that has one before it is created; one without is
    /// created right away, an arena's info entity say.
    pub alias: bool,
    /// The entity whose client is its own, for those of its properties that only its own
    /// client gets: the avatar driving a vehicle, say. Its own client always knows it.
    pub controlled_by: Option<EntityRef<AnyEntity>>,
    /// Which clients of its space know it.
    pub visibility: Visibility,
}

/// How an entity having a client gets into a space, see [`Ctx::enter_space_as_player`].
#[derive(Debug, Clone)]
pub struct PlayerInit {
    /// The entity the player is on, see [`client::element::CreateCellPlayer`].
    pub vehicle_id: EntityId,
    /// Where the player is.
    pub position: Vec3,
    /// Roll, pitch and yaw.
    pub direction: Vec3,
    /// How its space's packed positions scale `x` and `z`, see
    /// [`client::element::CreateCellPlayer`].
    pub packed_xz_scale: f32,
}

// =============== //
//    WITNESSES    //
// =============== //

/// What each client knows of the space its player entity is in, told at the end of each tick.
impl<S: Send + Sync + 'static> App<S> {

    /// End a tick: give each client the tick's sync, and tell each in a space what changed
    /// in its area of interest since the last one, in a bundle the tick opens, see
    /// [`Witness`]. The game time then counts it.
    fn end_tick(&mut self) {

        let clients: Vec<_> = self.client_keys.values().copied().collect();
        for client in clients {
            if let Err(error) = self.tick_client(client) {
                log_io_error(Some(client.addr), &error);
            }
        }

        for (_, state) in self.entities.iter_mut() {
            if let Some(cell) = &mut state.cell {
                cell.moved = false;
            }
            state.removed_components.clear();
            for (_, component) in state.components.iter_mut() {
                component.end_tick();
            }
        }

        for (_, space) in self.spaces.iter_mut() {
            space.events.clear();
        }

        self.clock.end_tick();

    }

    /// A client asks for an entity that entered its area of interest: it was created on
    /// it already, with its entering, as the captured server does, see
    /// [`Witness::write_created`].
    fn entity_requested(&mut self, client: ClientKey, entity_id: u32) {

        let known = self.clients.get(client.slot)
            .and_then(|client| client.witness.as_ref())
            .is_some_and(|witness| witness.known.iter().any(|known| known.entity.id == entity_id));

        if !known {
            debug!(addr = %client.addr, "Asked for entity {entity_id}, which it doesn't know");
        }

    }

    /// Tell a client in a space what changed in its area of interest, see
    /// [`Witness::write_tick`].
    fn tick_client(&mut self, client: ClientKey) -> io::Result<()> {

        // What was written to it before goes first, the tick opens a bundle with its sync,
        // the game time's low byte, which the real server sends every client each tick,
        // in a space or not, the client counting its server time on from it.
        self.outbox.flush(client.addr, &mut self.protocol, &self.socket)?;
        self.outbox.client(client.addr, &mut self.protocol, &self.socket)?
            .write_simple(client::element::TickSync { tick: self.clock.ended() as u8 })?;

        // Taken out of its client for the tick, which reads the rest of the app.
        let Some(mut witness) = self.clients.get_mut(client.slot).and_then(|c| c.witness.take()) else {
            return Ok(());
        };

        let result = self.write_tick(client, &mut witness);

        if let Some(state) = self.clients.get_mut(client.slot) {
            state.witness = Some(witness);
        }

        result

    }

    /// Write a client's tick through its witness, taken out of it, see
    /// [`Witness::write_tick`]: the entity it plays is told of those created on it,
    /// see [`Registration::on_entered`].
    fn write_tick(&mut self, client: ClientKey, witness: &mut Witness) -> io::Result<()> {

        let Some(player) = self.entities.get(witness.entity.slot).and_then(|state| state.cell.as_ref()) else { return Ok(()) };
        let Some(space) = self.spaces.get(player.space.slot) else { return Ok(()) };
        let view = TickView {
            entities: &self.entities,
            space,
            dispatch: &self.dispatch,
            player,
        };

        let out = self.outbox.client(client.addr, &mut self.protocol, &self.socket)?;

        let mut created = Vec::new();
        let result = witness.write_tick(out, &view, &mut created);

        let player = EntityId(witness.entity.id);
        self.tasks.extend(created.into_iter().map(|entity| Task::Entered { entity: player, entered: EntityId(entity.id) }));

        result

    }

    /// What the client of an entity here knows of the space that entity is in.
    fn witness_mut(&mut self, entity_id: EntityId) -> io::Result<&mut Witness> {
        let key = self.entity_key(entity_id)?;
        let client = self.entity_state(key)?.client
            .ok_or_else(|| no_client(key))?;
        self.clients.get_mut(client.slot)
            .and_then(|state| state.witness.as_mut())
            .ok_or_else(|| io_invalid_data(format_args!("the client of {key} is in no space")))
    }

}

/// What of its space a client knows, see [`Ctx::set_interest`]: which entities are in its
/// area of interest, besides those it controls and those always visible (see
/// [`Visibility`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Interest {
    /// Every entity of its space.
    #[default]
    WholeSpace,
    /// The entities near its player entity on the ground plane, entering closer than they
    /// leave, so that one on the edge doesn't come and go.
    Radius {
        /// How near an entity enters its area of interest, in metres.
        enter: f32,
        /// How far an entity leaves it, in metres.
        leave: f32,
    },
    /// The entities shown to it, see [`Ctx::show`]: those an enemy spotted, say.
    Manual,
}

/// Which clients of its space know an entity, see [`EntityInit::visibility`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Visibility {
    /// Those whose interest has it, see [`Interest`].
    #[default]
    Interest,
    /// Every one of them, whatever their interest: an arena's info entity, say.
    Always,
}

/// What a client knows of the space its player entity is in.
///
/// Each tick sends it, in a bundle the tick opens: the entities entering and leaving its
/// area of interest, those it asked for, where it and those it knows are, what their
/// properties and client methods gave, then their dynamic components.
#[derive(Debug)]
struct Witness {
    /// Its player entity.
    entity: EntityKey,
    /// The entities in its area of interest, in the order they entered it.
    known: Vec<WitnessEntity>,
    /// Which id aliases are taken.
    aliases: Vec<bool>,
    /// What of its space it knows.
    interest: Interest,
    /// The entities shown to it, see [`Ctx::show`].
    shown: HashSet<EntityKey>,
    /// The entities whose NRL node it has, with their components it has.
    nrl: HashMap<EntityKey, Vec<SlotKey>>,
    /// How its space's packed positions scale `x` and `z`, see
    /// [`client::element::CreateCellPlayer`] and [`Self::write_positions`].
    packed_xz_scale: f32,
}

/// An entity in the area of interest of a witness.
#[derive(Debug)]
struct WitnessEntity {
    /// The entity.
    entity: EntityKey,
    /// Its id alias on the client, if it has one, see [`EntityInit::alias`].
    alias: Option<u8>,
    /// Whether it was created on its client, see [`Witness::write_created`].
    created: bool,
}

/// What a witness's tick reads: the space its player entity is in, with the entities
/// and the tables.
struct TickView<'a> {
    /// The app's entities.
    entities: &'a Slots<EntityState>,
    /// The space its player entity is in.
    space: &'a SpaceState,
    /// The app's dispatch tables.
    dispatch: &'a ScriptDispatch,
    /// The cell of its player entity.
    player: &'a EntityCell,
}

impl<'a> TickView<'a> {

    /// An entity in a space, with its cell.
    fn get(&self, key: EntityKey) -> Option<(&'a EntityState, &'a EntityCell)> {
        let state = self.entities.get(key.slot)?;
        Some((state, state.cell.as_ref()?))
    }

    /// The tables of an entity's type.
    fn dispatch(&self, state: &EntityState) -> io::Result<&'a EntityDispatch> {
        self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| unknown_type(state.type_id))
    }

}

impl Witness {

    /// What the client of this player entity knows of the space it just got in: its
    /// interest is the whole space, and it knows no entity yet.
    fn new(entity: EntityKey, packed_xz_scale: f32) -> Self {
        Self {
            entity,
            known: Vec::new(),
            aliases: vec![false; usize::from(NO_ALIAS)],
            interest: Interest::WholeSpace,
            shown: HashSet::new(),
            nrl: HashMap::new(),
            packed_xz_scale,
        }
    }

    /// Whether an entity of its space is in its area of interest, knowing it already or
    /// not, with its player entity at `from`.
    fn sees(&self, from: Vec3, key: EntityKey, cell: &EntityCell, known: bool) -> bool {

        if cell.visibility == Visibility::Always || cell.is_controlled_by(self.entity) {
            return true;
        }

        match self.interest {
            Interest::WholeSpace => true,
            Interest::Radius { enter, leave } => {
                let offset = cell.position - from;
                let distance = (offset.x * offset.x + offset.z * offset.z).sqrt();
                distance <= if known { leave.max(enter) } else { enter }
            }
            Interest::Manual => self.shown.contains(&key),
        }

    }

    /// Take the first free id alias.
    fn take_alias(&mut self) -> Option<u8> {
        let alias = self.aliases.iter().position(|&taken| !taken)?;
        self.aliases[alias] = true;
        Some(alias as u8)
    }

    /// Write what changed in its area of interest since the last tick, adding the
    /// entities created on its client to `created`.
    fn write_tick(&mut self, out: &mut ClientOutbox, view: &TickView, created: &mut Vec<EntityKey>) -> io::Result<()> {

        self.write_leaving(out, view)?;
        self.write_entering(out, view)?;
        self.write_created(out, view, created)?;
        self.write_positions(out, view)?;
        self.write_events(out, view, created)?;
        self.write_components(out, view)

    }

    /// The entities gone, no longer in its space, or out of its interest.
    fn write_leaving(&mut self, out: &mut ClientOutbox, view: &TickView) -> io::Result<()> {

        self.shown.retain(|key| view.space.entities.contains(key));

        let (known, left): (Vec<_>, Vec<_>) = std::mem::take(&mut self.known).into_iter()
            .partition(|known| view.space.entities.contains(&known.entity)
                && view.get(known.entity).is_some_and(|(_, cell)| self.sees(view.player.position, known.entity, cell, true)));
        self.known = known;

        for left in left {

            out.write_simple(client::element::LeaveAoi {
                entity_id: left.entity.id,
                last_event_numbers: Vec::new(),
            })?;

            if let Some(alias) = left.alias {
                self.aliases[usize::from(alias)] = false;
            }

            // The client drops its NRL nodes with it: the captured server creates them
            // again, with the same ids, when it comes back.
            self.nrl.remove(&left.entity);

        }

        Ok(())

    }

    /// The entities new to its area of interest, in the order they got in the space.
    fn write_entering(&mut self, out: &mut ClientOutbox, view: &TickView) -> io::Result<()> {

        let entering: Vec<_> = view.space.entities.iter()
            .filter(|&&key| key != self.entity && !self.known.iter().any(|known| known.entity == key))
            .filter_map(|&key| Some((key, view.get(key)?.1)))
            .filter(|&(key, cell)| self.sees(view.player.position, key, cell, false))
            .collect();

        for (key, cell) in entering {

            let alias =
                if cell.alias {
                    Some(self.take_alias().ok_or_else(|| io_invalid_data(format_args!("no alias left for {key}")))?)
                } else {
                    None
                };

            out.write_simple(client::element::EnterAoi {
                entity_id: key.id,
                id_alias: alias.unwrap_or(NO_ALIAS),
            })?;

            self.known.push(WitnessEntity {
                entity: key,
                alias,
                created: false,
            });

        }

        Ok(())

    }

    /// The entities new to its client, created with what of them is visible to it: in the
    /// tick they entered its area of interest, the client's request for them following,
    /// as the captured server does.
    fn write_created(&mut self, out: &mut ClientOutbox, view: &TickView, created: &mut Vec<EntityKey>) -> io::Result<()> {

        for known in &mut self.known {

            if known.created {
                continue;
            }

            let Some((state, cell)) = view.get(known.entity) else { continue };
            let dispatch = view.dispatch(state)?;
            let own = cell.is_controlled_by(self.entity);
            let client_data = visible_properties(state, dispatch, own, false).encode(&dispatch.properties)?;

            let roll = cell.direction.x;
            let pitch = cell.direction.y;
            let yaw = cell.direction.z;
            match known.alias {
                Some(_) => out.write_simple(client::element::CreateEntity {
                    entity_id: known.entity.id,
                    entity_type_id: state.type_id,
                    unk_u16: 0,
                    resource_name: RESOURCE_NAME.to_string(),
                    position: cell.position,
                    direction: PackedCreationYawPitchRoll::pack(yaw, pitch, roll, false),
                    client_data,
                })?,
                None => out.write_simple(client::element::CreateEntityDetailed {
                    entity_id: known.entity.id,
                    entity_type_id: state.type_id,
                    unk_u16: 0,
                    resource_name: RESOURCE_NAME.to_string(),
                    position: cell.position,
                    direction: cell.direction,
                    client_data,
                })?,
            }

            // Its inner levels of detail follow at once, as captured for a vehicle and its
            // `MY_VEHICLE` level. NOTE: Distance levels are not modelled: its own client
            // gets every inner level, and the others none.
            if own {
                let inner = visible_properties(state, dispatch, own, true);
                if !inner.values.is_empty() {
                    out.select_entity(known.entity.id)?;
                    out.write_selected(client::element::UpdateEntity(inner), &dispatch.properties[..])?;
                }
            }

            known.created = true;
            created.push(known.entity);

        }

        Ok(())

    }

    /// Where its player entity and the entities it knows are, as the captured server
    /// tells them: each tick, its player's position, the reference position, its
    /// player's rounded to the metre, and the entity its player controls, its vehicle,
    /// in floats; the others packed from the reference position, once they moved.
    fn write_positions(&self, out: &mut ClientOutbox, view: &TickView) -> io::Result<()> {

        // The player's position every tick, moved or not, as the real server sends it:
        // its client's filter takes a tick without one as lag. The reference position
        // after it: the client sets its own to its player's detailed position, rounded
        // (`detailedPositionReceived`), relative to the vehicle it rides, here the
        // origin, which would offset every packed position by its player's.
        let (position, direction) = view.player.local_position();
        out.write_simple(client::element::AvatarUpdatePlayerDetailed {
            ref_num: 0,
            position,
            direction,
        })?;

        let reference = calculate_reference_position(view.player.position);
        out.write_simple(client::element::RelativePosition { position: reference })?;

        // Each position update of the others selects its entity by alias. The entity its
        // player controls, its vehicle, gets one every tick, moved or not, as the real
        // server sends it: its client's filters take a tick without one as lag.
        for known in &self.known {

            let Some(id_alias) = known.alias.filter(|_| known.created) else { continue };
            let Some((_, cell)) = view.get(known.entity) else { continue };
            let controlled = cell.is_controlled_by(self.entity);
            if !controlled && !cell.moved {
                continue;
            }

            if controlled {
                out.write_simple(client::element::AvatarUpdateAliasDetailed {
                    ref_num: 0,
                    id_alias,
                    position: cell.position,
                    direction: cell.direction,
                })?;
                continue;
            }

            // Its direction as its creation's, see `PackedCreationYawPitchRoll`, but its
            // pitch over half a turn: its 3 direction bytes, and the one after them, the
            // roll's last bits.
            let packed = PackedCreationYawPitchRoll::pack(cell.direction.z, cell.direction.y, cell.direction.x, true);
            let [yaw_pitch @ .., roll] = packed.0;
            out.write_simple(client::element::AvatarUpdateAliasFullPosYawPitchRoll {
                ref_num: 0,
                id_alias,
                position: PackedXyz::pack(cell.position - reference, self.packed_xz_scale),
                direction: PackedYawPitchRoll(yaw_pitch),
                unk: [roll],
            })?;

        }

        Ok(())

    }

    /// What the properties and client methods of its player entity and the entities it
    /// has gave, in the order given. Those of an entity created on it this tick are left
    /// out: its creation has its current properties.
    fn write_events(&self, out: &mut ClientOutbox, view: &TickView, created: &[EntityKey]) -> io::Result<()> {

        for event in &view.space.events {

            let entity = if event.entity_id == self.entity.id {
                out.select_player()?;
                self.entity
            } else {

                let Some(known) = self.known.iter()
                    .find(|known| known.entity.id == event.entity_id && known.created && !created.contains(&known.entity)) else { continue };

                // Some go to its own client only.
                let own = view.get(known.entity).is_some_and(|(_, cell)| cell.is_controlled_by(self.entity));
                if event.own_client && !own {
                    continue;
                }

                out.select_entity(event.entity_id)?;
                known.entity

            };

            let Some((state, _)) = view.get(entity) else { continue };
            event.kind.write(out, view.dispatch(state)?)?;

        }

        Ok(())

    }

    /// The dynamic components of its player entity and the entities it has, those it
    /// gets: each removed one it has unlinked, each new one created, in an element of its own since the client reads no
    /// further than the first component of one, under its entity's node the first time,
    /// then what changed of the others.
    fn write_components(&mut self, out: &mut ClientOutbox, view: &TickView) -> io::Result<()> {

        let created = self.known.iter().filter(|known| known.created).map(|known| known.entity);

        for entity in std::iter::once(self.entity).chain(created) {

            let Some((state, cell)) = view.get(entity) else { continue };
            let Some(entity_node) = cell.nrl_node else { continue };
            let own = entity == self.entity || cell.is_controlled_by(self.entity);

            if let Some(slots) = self.nrl.get_mut(&entity) {
                for removed in &state.removed_components {
                    if let Some(index) = slots.iter().position(|&slot| slot == removed.slot) {
                        slots.swap_remove(index);
                        removed.write(out)?;
                    }
                }
            }

            for (slot, component) in state.components.iter() {

                if !component.is_for(own) {
                    continue;
                }

                let known = self.nrl.get(&entity);
                let new = !known.is_some_and(|slots| slots.contains(&slot));

                if new {

                    let mut messages = Vec::with_capacity(2);
                    if known.is_none() {
                        messages.push(entity::create_entity_node(entity.id, entity_node));
                    }
                    messages.push(component.create(entity_node, view.dispatch)?);

                    out.write_simple(client::element::NrlCreateNode(client::element::NrlStream { messages, rest: Vec::new() }))?;
                    self.nrl.entry(entity).or_default().push(slot);

                }

                component.write_events(out, view.dispatch, new)?;

            }

        }

        Ok(())

    }

}

// ============= //
//    CLUSTER    //
// ============= //

/// Another base of the cluster, one this app talks with over its peer socket.
///
/// Two bases know nothing of each other until one has something to tell the other, which reads
/// it in the database and opens a channel. It is reliable, its index being told by the greater of their
/// ids, and by how many times they joined: another one started at the same address has a greater id than all before, and one
/// that joins again has joined more times, so that nothing left of an older channel is taken for the new one's.
///
/// Nothing is encrypted nor checked but the address and the index: no one else is to reach that
/// network.
///
/// ```text
///   base 3 ◀── channel of 5 ──▶ base 5 ◀── channel of 7 ──▶ base 7
///     (3 and 7 have nothing to tell each other: no channel)
/// ```
///
/// What was sent on a channel is sent again until acknowledged, as long as the database says
/// that the other base is alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClusterPeer {
    /// Its id.
    base: BaseId,
    /// How many times it joined.
    joins: u32,
    /// The index of the channel with it.
    channel: NonZero<u32>,
}

impl ClusterPeer {

    /// The base of this record, for the one of this id that joined this many times. Both find the same channel.
    fn new(record: &BaseRecord, own: BaseId, own_joins: u32) -> Self {
        let joins = record.joins.wrapping_add(own_joins) % CLUSTER_CHANNEL_JOINS;
        let channel = record.id.max(own).0.wrapping_mul(CLUSTER_CHANNEL_JOINS).wrapping_add(joins);
        Self {
            base: record.id,
            joins: record.joins,
            channel: NonZero::new(channel).unwrap_or(NonZero::<u32>::MIN),
        }
    }

    /// Whether this record is of this base, and since it last joined.
    fn is_of(&self, record: &BaseRecord) -> bool {
        self.base == record.id && self.joins == record.joins
    }

}

/// An entity that some here watch, see [`Ctx::watch`].
#[derive(Debug)]
struct WatchedEntity {
    /// The name of its type.
    type_name: &'static str,
    /// Those watching it.
    watchers: Vec<EntityId>,
}

/// The cluster it is in: its lease in the database, renewed as it works, and what its bases tell
/// each other.
impl<S: Send + Sync + 'static> App<S> {

    /// The addresses clients are told to reach it at, as it published them.
    pub fn publish_addrs(&self) -> &[PublishAddr] {
        &self.cluster_publication.publish_addrs
    }

    /// Tell the other bases of its cluster how it is doing, which they know within
    /// [`RENEW_PERIOD`], or at the next [`Self::work`] if it now drains, or no longer does.
    ///
    /// [`RENEW_PERIOD`]: crate::app::db::RENEW_PERIOD
    fn tell_status(&mut self, status: BaseStatus) {
        if status.draining != self.cluster_status.draining {
            self.cluster_next_renewal = Instant::now();
        }
        self.cluster_status = status;
    }

    /// Renew the lease, or join again if it ended.
    fn cluster_renew_lease(&mut self) {

        let now = Instant::now();
        self.cluster_next_renewal = now + RENEW_PERIOD;

        let Some(base) = self.cluster_id else {
            self.cluster_join_again();
            return;
        };

        match self.database.base_renew(base, &self.cluster_status) {
            Ok(true) => {
                self.cluster_lease_end = now + LEASE_DURATION;
            }
            Ok(false) => {
                warn!(%base, "Lost the lease in the database: it wasn't renewed in time");
                self.cluster_lose_lease();
                self.cluster_join_again();
            }
            Err(e) => {
                warn!(%base, "Failed to renew the lease in the database: {e}");
                self.cluster_next_renewal = now + CLUSTER_RENEW_RETRY;
                if self.cluster_lease_end <= now {
                    self.cluster_lose_lease();
                }
            }
        }

    }

    /// Its lease ended: it is gone for the other bases, as they are for it. Those of its entities that another may now have,
    /// being the only ones of their types, go; the others stay, unknown to the others until it joins again.
    fn cluster_lose_lease(&mut self) {

        self.cluster_id = None;

        let peers = self.cluster_peers.keys().copied().collect::<Vec<_>>();
        for addr in peers {
            self.cluster_lose_peer(addr);
        }

        let globals = self.hosted.iter()
            .filter(|(_, hosted)| hosted.ty.is_global())
            .map(|(&id, _)| id)
            .collect::<Vec<_>>();

        for id in globals {
            self.remove_hosted(id);
            self.cluster_over.insert(id);
            self.cluster_tell_watchers(EntityRef::new(self.cluster_base, id));
        }

        for hosted in self.hosted.values_mut() {
            hosted.watching.clear();
        }

    }

    /// Join again, its lease renewed at once for the others to know its status: it may be draining.
    fn cluster_join_again(&mut self) {
        let now = Instant::now();
        let base = self.cluster_base;
        match self.database.base_join_again(base, &self.cluster_publication) {
            Ok(record) => {
                info!(%base, "Joined the database again");
                self.cluster_id = Some(base);
                self.cluster_joins = record.joins;
                self.cluster_lease_end = now + LEASE_DURATION;
                if let Err(e) = self.database.base_renew(base, &self.cluster_status) {
                    warn!(%base, "Failed to tell the database the status: {e}");
                    self.cluster_next_renewal = Instant::now() + CLUSTER_RENEW_RETRY;
                }
                self.cluster_tell_accounts(base);
            }
            Err(e) => {
                warn!("Failed to join the database again: {e}");
                self.cluster_next_renewal = Instant::now() + CLUSTER_RENEW_RETRY;
            }
        }
    }

    /// Tell the database that the accounts here are on this base, joined again, but those that
    /// another one has meanwhile, whose entities here are replaced.
    fn cluster_tell_accounts(&mut self, base: BaseId) {
        for &account_id in self.cluster_accounts.keys() {
            let told = match self.database.client_base(account_id) {
                Ok(None) => self.database.client_move(account_id, base, self.moved_to_entity(account_id)).map(|_| ()),
                Ok(Some(other)) if other == base => Ok(()),
                Ok(Some(_)) => {
                    self.tasks.push_back(Task::ReplaceAccount(account_id));
                    Ok(())
                }
                Err(e) => Err(e),
            };

            if let Err(e) = told {
                warn!(%account_id, "Failed to tell the database where an account is: {e}");
            }
        }
    }

    /// Check that the bases this one talks with are still alive: the channels with those gone, or that joined again, are
    /// closed.
    fn cluster_check_peers(&mut self) {

        if self.cluster_peers.is_empty() {
            return;
        }

        let bases = self.cluster_peers.values().map(|peer| peer.base).collect::<Vec<_>>();
        let alive = match self.database.base_records_of(&bases) {
            Ok(alive) => alive,
            Err(e) => {
                warn!("Failed to read the other bases: {e}");
                return;
            }
        };

        let lost = self.cluster_peers.iter()
            .filter(|(_, peer)| !alive.iter().any(|record| peer.is_of(record)))
            .map(|(&addr, _)| addr)
            .collect::<Vec<_>>();

        for addr in lost {
            self.cluster_lose_peer(addr);
        }

    }

    /// The database told of a base to talk with. The one known at its address until then is
    /// lost if it joined before. None if it is that one, or what ran at the address of this base.
    fn cluster_know_peer(&mut self, record: &BaseRecord) -> Option<ClusterPeer> {

        let own = self.cluster_id?;
        if record.peer_addr == self.cluster_publication.peer_addr {
            return None;
        }

        let addr = SocketAddr::V4(record.peer_addr);
        if let Some(&known) = self.cluster_peers.get(&addr) {
            if known.is_of(record) {
                return Some(known);
            }
            if (known.base, known.joins) > (record.id, record.joins) {
                return None;
            }
            self.cluster_lose_peer(addr);
        }

        let peer = ClusterPeer::new(record, own, self.cluster_joins);
        self.cluster_peers.insert(addr, peer);
        Some(peer)

    }

    /// The base at this address is lost: what it was to answer is ended without it, and the entities watched there are lost.
    fn cluster_lose_peer(&mut self, addr: SocketAddr) {

        let Some(peer) = self.cluster_peers.remove(&addr) else { return };
        info!(base = %peer.base, "Lost another base");
        self.cluster_protocol.forget(addr);

        for hosted in self.hosted.values_mut() {
            hosted.watching.remove(&peer.base);
        }

        let watched = self.cluster_watched.keys()
            .copied()
            .filter(|watched| watched.base() == peer.base)
            .collect::<Vec<_>>();

        for watched in watched {
            self.cluster_tell_watchers(watched);
        }

        let unanswered = self.cluster_client_moves.iter()
            .filter(|(_, base)| **base == peer.base)
            .map(|(&client, _)| client)
            .collect::<Vec<_>>();

        for client in unanswered {
            self.cluster_client_refused(client);
        }

        let left = self.cluster_account_waits
            .extract_if(|_, base| *base == peer.base)
            .map(|(account_id, _)| account_id)
            .collect::<Vec<_>>();

        for account_id in left {
            self.load_account(account_id);
        }

    }

    /// Read every packet the other bases sent.
    fn cluster_receive_packets(&mut self) {
        loop {

            let (packet, addr) = match self.cluster_socket.recv() {
                Ok(received) => received,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    log_io_error(None, &error);
                    return;
                }
            };

            let mut config = PacketConfig::new();
            let channel = packet.read_config(&mut config).ok()
                .and_then(|()| config.indexed_channel())
                .map(|(index, _)| index);

            let Some(peer) = channel.and_then(|channel| self.cluster_sending_peer(addr, channel)) else {
                debug!(%addr, "Ignored a packet: not from a base of the cluster, or no longer there");
                continue;
            };

            let Ok(mut channel) = self.cluster_protocol.accept(packet, addr) else { continue };
            for bundle in channel.pop_bundles() {
                if let Err(error) = self.cluster_read_bundle(peer.base, &bundle) {
                    log_io_error(Some(addr), &error);
                }
                self.run_tasks();
            }

        }
    }

    /// The base that sent a packet from this address, on the channel of this index, read in the
    /// database if this one doesn't talk with it yet.
    fn cluster_sending_peer(&mut self, addr: SocketAddr, channel: NonZero<u32>) -> Option<ClusterPeer> {

        let known = self.cluster_peers.get(&addr).copied().filter(|peer| peer.channel == channel);
        if known.is_some() {
            return known;
        }

        let SocketAddr::V4(peer_addr) = addr else { return None };
        match self.database.base_record_at(peer_addr) {
            Ok(record) => self.cluster_know_peer(&record?).filter(|peer| peer.channel == channel),
            Err(e) => {
                warn!(%addr, "Failed to read another base: {e}");
                None
            }
        }

    }

    /// Read what a base sent in this bundle.
    fn cluster_read_bundle(&mut self, base: BaseId, bundle: &Bundle) -> io::Result<()> {

        let mut reader = bundle.element_reader();
        while let Some(reader) = reader.next() {

            let element = match reader {
                NextElementReader::Element(element) => element,
                NextElementReader::Reply(reply) => {
                    return Err(io_invalid_data(format_args!("unexpected reply #{} from the base {base}", reply.request_id())));
                }
            };

            match element.id() {
                ClusterCall::ID => {
                    self.tasks.push_back(Task::Call(element.read_simple()?.element));
                }
                ClusterClientCall::ID => {
                    self.tasks.push_back(Task::ClientCall(element.read_simple()?.element));
                }
                ClusterCreate::ID => {
                    self.tasks.push_back(Task::Create(element.read_simple()?.element));
                }
                ClusterWatch::ID => {
                    self.tasks.push_back(Task::Watch { from: base, watch: element.read_simple()?.element });
                }
                ClusterGone::ID => {
                    let gone = element.read_simple::<ClusterGone>()?.element;
                    self.cluster_tell_watchers(EntityRef::new(base, gone.entity));
                }
                ClusterClientMove::ID => {
                    self.tasks.push_back(Task::TakeClient { from: base, client_move: element.read_simple()?.element });
                }
                ClusterClientMoveAnswer::ID => {
                    self.cluster_end_client_move(base, element.read_simple()?.element);
                }
                ClusterAccountLeave::ID => {
                    let leave = element.read_simple::<ClusterAccountLeave>()?.element;
                    self.cluster_leave_account(base, leave.account_id)?;
                }
                ClusterAccountLeft::ID => {
                    let left = element.read_simple::<ClusterAccountLeft>()?.element;
                    if self.cluster_account_waits.get(&left.account_id) == Some(&base) {
                        self.cluster_account_waits.remove(&left.account_id);
                        self.load_account(left.account_id);
                    }
                }
                id => return Err(io_invalid_data(format_args!("unexpected element #{id} from the base {base}"))),
            }

        }

        Ok(())

    }

    /// Acknowledge what the other bases sent, on its own: nothing else may go to them to carry
    /// it.
    fn cluster_acknowledge_peers(&mut self) {
        for (&addr, peer) in &self.cluster_peers {
            while self.cluster_protocol.owes_acknowledgment(addr, Some(peer.channel)) {
                self.bundle.clear();
                self.bundle.push_empty();
                self.cluster_protocol.channel(addr, Some(peer.channel)).prepare(&mut self.bundle, false);
                if let Err(e) = self.cluster_socket.send_bundle(&self.bundle, addr) {
                    warn!(base = %peer.base, "Failed to acknowledge what a base sent: {e}");
                }
            }
        }
    }

    /// Whether another base may not have all this one told it yet: some of it waits for its
    /// acknowledgment. To be waited for before stopping.
    fn has_unacknowledged_calls(&self) -> bool {
        self.cluster_peers.keys().any(|addr| self.cluster_protocol.awaits_acknowledgment(*addr))
    }

    /// The least loaded base that isn't draining, maybe this one, whose status in the database is
    /// that of its last renewal.
    fn cluster_least_loaded_base(&self) -> io::Result<Option<BaseId>> {

        let own = self.cluster_id.filter(|_| !self.cluster_status.draining);
        let load = self.cluster_status.load;

        Ok(self.database.base_least_loaded(self.cluster_id)?
            .filter(|other| own.is_none() || other.status.load < load)
            .map(|other| other.id)
            .or(own))

    }

    /// Tell something to another base, read in the database if this one doesn't talk with it yet.
    /// What is told arrives in order, each at most once, lost if that base is.
    fn cluster_send(&mut self, base: BaseId, element: impl SimpleElement) -> io::Result<()> {

        if !self.cluster_peers.values().any(|peer| peer.base == base) {
            for record in self.database.base_records_of(&[base])? {
                self.cluster_know_peer(&record);
            }
        }

        let Some((&addr, peer)) = self.cluster_peers.iter().find(|(_, peer)| peer.base == base) else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, format!("the base {base} is gone")));
        };

        self.bundle.clear();
        self.bundle.element_writer().write_simple(element)?;
        self.cluster_protocol.channel(addr, Some(peer.channel)).prepare(&mut self.bundle, true);
        self.cluster_socket.send_bundle(&self.bundle, addr).map(|_| ())

    }

}

/// Its entities among those of the cluster: which are called and watched, wherever they are. How is in the module's
/// documentation.
impl<S: Send + Sync + 'static> App<S> {

    // -- Where they are --

    /// Whether an entity that isn't hosted here is on its way, or made here as it is first called: gone if not.
    fn is_entity_coming(&self, entity_id: EntityId) -> bool {
        if let Some(account_id) = entity_id.account_id() {
            self.awaited_clients.values().any(|client| client.account_id == account_id && client.entity.is_none())
        } else {
            entity_id.is_of_anywhere() && !self.cluster_over.contains(&entity_id)
        }
    }

    /// Whether a client is on its way to this entity.
    fn is_client_awaited(&self, entity_id: EntityId) -> bool {
        self.awaited_clients.values().any(|client| client.entity == Some(entity_id))
    }

    /// Keep what is for an entity coming here until it is here, and make that one now if it is the only one of its type.
    fn cluster_add_early_task(&mut self, entity: EntityId, task: Task) -> io::Result<()> {
        self.cluster_early.push(EarlyTask { since: Instant::now(), entity, task });
        if let Some(record) = self.database.entity_record_by_id(self.cluster_base, entity)? {
            self.tasks.push_front(Task::CreateGlobal(record));
        }
        Ok(())
    }

    /// The only entity of this type, to be made on the least loaded base if there is none.
    fn cluster_global_entity<E: Entity>(&self) -> io::Result<EntityRef<E>> {

        if !self.entity_type(E::NAME)?.is_global() {
            return Err(io_invalid_data(format_args!("{} isn't the only one of its type", E::NAME)));
        }

        let here = self.hosted.iter()
            .find(|(_, hosted)| hosted.ty.name() == E::NAME)
            .map(|(&id, _)| id);

        if let Some(id) = here {
            return Ok(EntityRef::new(self.cluster_base, id));
        }

        let record = match self.database.entity_record(E::NAME)? {
            Some(record) => record,
            None => {
                let base = self.cluster_least_loaded_base()?
                    .ok_or_else(all_draining)?;
                self.database.entity_claim(E::NAME, base)?
            }
        };

        Ok(EntityRef::new(record.base_id, record.entity_id))

    }

    /// The entity of this account, if a client is logged in to it. It is gone while that client plays another entity.
    fn cluster_account_entity<E: Entity>(&self, account_id: AccountId) -> io::Result<Option<EntityRef<E>>> {

        let id = self.account_entity(account_id)?;
        let base =
            if self.hosted.contains_key(&id) {
                Some(self.cluster_base)
            } else {
                self.database.client_base(account_id)?
            };

        Ok(base.map(|base| EntityRef::new(base, id)))

    }

    // -- Their calls --

    /// Call an entity, wherever it is, later if here: dropped if it is gone.
    fn cluster_call_entity<E: Entity>(&mut self, entity: EntityRef<E>, method: &str, args: Vec<u8>) -> io::Result<()> {
        let call = ClusterCall { entity: entity.entity_id(), method: method.to_string(), args };
        if entity.is_none() {
            debug!("Dropped a call to {method}: it is to no entity");
            Ok(())
        } else if entity.base() == self.cluster_base {
            self.tasks.push_back(Task::Call(call));
            Ok(())
        } else {
            self.cluster_send(entity.base(), call)
        }
    }

    /// Same as [`Self::cluster_call_entity`], for a call to the client of an entity that isn't hosted here.
    fn cluster_call_client<E: Entity>(&mut self, entity: EntityRef<E>, call: EncodedCall) -> io::Result<()> {
        let call = ClusterClientCall { entity: entity.entity_id(), call };
        if entity.is_none() {
            debug!("Dropped a call to a client: it is to no entity");
            Ok(())
        } else if entity.base() == self.cluster_base {
            self.tasks.push_back(Task::ClientCall(call));
            Ok(())
        } else {
            self.cluster_send(entity.base(), call)
        }
    }

    // -- Their creation and their end --

    /// Create an entity from its data on the least loaded base, see [`Ctx::create_anywhere`].
    fn cluster_create_entity<E: Entity>(&mut self, data: Vec<u8>) -> io::Result<EntityRef<E>> {

        let base = self.cluster_least_loaded_base()?
            .ok_or_else(all_draining)?;
        let entity = self.database.entity_new_id(base)?;
        let create = ClusterCreate { entity, type_name: E::NAME.to_string(), data };

        if base == self.cluster_base {
            self.tasks.push_back(Task::Create(create));
        } else {
            self.cluster_send(base, create)?;
        }
        Ok(EntityRef::new(base, entity))

    }

    /// An entity that was here, or was to be, is destroyed: those watching it are told, on these bases and here, and the
    /// database in case it was the only one of its type.
    fn cluster_entity_over(&mut self, entity_id: EntityId, watching: HashSet<BaseId>) {

        if entity_id.is_of_anywhere() {
            self.cluster_over.insert(entity_id);
            if let Err(e) = self.database.entity_remove(self.cluster_base, entity_id) {
                warn!(entity = %entity_id, "Failed to tell the database that an entity is gone: {e}");
            }
        }

        self.cluster_tell_entity_gone(self.cluster_base, entity_id);
        for base in watching {
            self.cluster_tell_entity_gone(base, entity_id);
        }

    }

    /// Tell a base, maybe this one, that an entity here that it watches is gone.
    fn cluster_tell_entity_gone(&mut self, base: BaseId, entity_id: EntityId) {
        if base == self.cluster_base {
            self.cluster_tell_watchers(EntityRef::new(base, entity_id));
        } else if let Err(e) = self.cluster_send(base, ClusterGone { entity: entity_id }) {
            debug!(entity = %entity_id, "Failed to tell the base {base} that an entity is gone: {e}");
        }
    }

    /// Tell those here watching an entity that it is gone.
    fn cluster_tell_watchers(&mut self, gone: EntityRef<AnyEntity>) {
        if let Some(watched) = self.cluster_watched.remove(&gone) {
            self.tasks.extend(watched.watchers.into_iter().map(|entity| Task::WatchedGone {
                entity,
                type_name: watched.type_name,
                gone,
            }));
        }
    }

    // -- Those watched --

    /// Have an entity here told once another one is gone, see [`Ctx::watch`].
    fn watch_entity(&mut self, watcher: EntityId, entity: EntityRef<AnyEntity>, type_name: &'static str) -> io::Result<()> {

        // It may just have destroyed itself.
        if !self.hosted.contains_key(&watcher) {
            return Ok(());
        }

        if let Some(watched) = self.cluster_watched.get_mut(&entity) {
            if !watched.watchers.contains(&watcher) {
                watched.watchers.push(watcher);
            }
            return Ok(());
        }

        self.cluster_watched.insert(entity, WatchedEntity { type_name, watchers: vec![watcher] });
        let watch = ClusterWatch { entity: entity.entity_id(), watching: true };
        if entity.is_none() {
            self.cluster_tell_watchers(entity);
        } else if entity.base() == self.cluster_base {
            self.cluster_update_watch(self.cluster_base, watch)?;
        } else if let Err(e) = self.cluster_send(entity.base(), watch) {
            debug!(%entity, "Failed to watch an entity: {e}");
            self.cluster_tell_watchers(entity);
        }
        Ok(())

    }

    /// An entity here no longer watches another one, see [`Ctx::unwatch`].
    fn unwatch_entity(&mut self, watcher: EntityId, entity: EntityRef<AnyEntity>) {

        self.tasks.retain(|task| !matches!(task, Task::WatchedGone { entity: told, gone, .. } if *told == watcher && *gone == entity));

        let Some(watched) = self.cluster_watched.get_mut(&entity) else { return };
        watched.watchers.retain(|&other| other != watcher);
        if !watched.watchers.is_empty() {
            return;
        }

        self.cluster_watched.remove(&entity);
        if entity.base() != self.cluster_base {
            let watch = ClusterWatch { entity: entity.entity_id(), watching: false };
            if let Err(e) = self.cluster_send(entity.base(), watch) {
                debug!(%entity, "Failed to no longer watch an entity: {e}");
            }
        }

    }

    /// A base, maybe this one, watches an entity of this one, or no longer does.
    fn cluster_update_watch(&mut self, from: BaseId, watch: ClusterWatch) -> io::Result<()> {

        if let Some(hosted) = self.hosted.get_mut(&watch.entity) {
            if !watch.watching {
                hosted.watching.remove(&from);
            } else if from != self.cluster_base {
                hosted.watching.insert(from);
            }
            return Ok(());
        }

        if self.is_entity_coming(watch.entity) {
            self.cluster_add_early_task(watch.entity, Task::Watch { from, watch })?;
        } else if watch.watching {
            self.cluster_tell_entity_gone(from, watch.entity);
        }
        Ok(())

    }

    /// Give up on the entities that were to come here and didn't: what was for them is dropped, those watching them being told.
    /// Those being loaded did.
    fn cluster_check_early_tasks(&mut self) {

        let late = self.cluster_early
            .extract_if(.., |early| early.since.elapsed() >= CLUSTER_CREATE_WAIT && !self.loading.contains(&early.entity))
            .collect::<Vec<_>>();

        for early in late {
            warn!(entity = %early.entity, "Gave up on an entity: it was never created here");
            if early.entity.is_of_anywhere() {
                self.cluster_entity_over(early.entity, HashSet::new());
            }
            self.tasks.push_back(early.task);
        }

    }

}

/// The clients moved from an entity to another, or to their account, on any base, each expected there before it is told to go.
/// How is in the module's documentation.
impl<S: Send + Sync + 'static> App<S> {

    /// Have the client of an entity here go there, on this base, maybe this one: it is asked to take it, see
    /// [`Ctx::move_client`] and [`Ctx::log_in_again`].
    fn move_client(&mut self, from: EntityId, base: BaseId, to: ClientDestination) -> io::Result<()> {

        let client = self.hosted_entity(from)?.client
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "it has no client"))?;
        if self.cluster_client_moves.contains_key(&client) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("the client {client} is moving")));
        }

        let SocketAddr::V4(addr) = client.addr else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "only clients over IPv4 can be moved"));
        };

        let state = self.client(client)?;
        let client_move = ClusterClientMove {
            to,
            account_id: state.account_id,
            addr: addr.into(),
            login_key: state.session_key,
            blowfish_key: state.blowfish_key.to_vec(),
        };

        if base == self.cluster_base {
            self.tasks.push_back(Task::TakeClient { from: base, client_move });
        } else {
            self.cluster_send(base, client_move)?;
        }
        self.cluster_client_moves.insert(client, base);
        Ok(())

    }

    /// Answer a base, or this one, that moves a client here.
    fn cluster_answer_client_move(&mut self, from: BaseId, client_move: ClusterClientMove) -> io::Result<()> {

        let login_key = client_move.login_key;
        if let ClientDestination::Entity { entity } = client_move.to {
            if !self.hosted.contains_key(&entity) && self.is_entity_coming(entity) {
                return self.cluster_add_early_task(entity, Task::TakeClient { from, client_move });
            }
        }

        let account_id = client_move.account_id;
        let entity = match client_move.to {
            ClientDestination::Entity { entity } => Some(entity),
            ClientDestination::Account { .. } => None,
        };

        let awaited = self.await_client(client_move)
            .inspect_err(|e| warn!(%account_id, "Refused a client moved here: {e}"))
            .ok();

        let base_addr = awaited.map(|(base_addr, _)| WgSocketAddrV4::from(base_addr));
        let answer = ClusterClientMoveAnswer { login_key, base_addr };
        if from == self.cluster_base {
            self.cluster_end_client_move(from, answer);
        } else {
            self.cluster_send(from, answer)?;
        }

        // Only after the answer: the entity it played has then switched its client, and is destroyed without a word.
        if let (Some(entity), Some((_, former_base))) = (entity, awaited) {
            self.replace_account(account_id, Some(entity));
            if let Some(former_base) = former_base {
                self.ask_account(account_id, former_base);
            }
        }
        Ok(())

    }

    /// Await a client that is to play an entity here, or to log in to its account again. The address to tell it is returned,
    /// and, if it is to play an entity, the other base that its account is to leave. It fails if the entity is gone or has a
    /// client.
    fn await_client(&mut self, client_move: ClusterClientMove) -> io::Result<(SocketAddrV4, Option<BaseId>)> {

        let addr = SocketAddr::V4(client_move.addr.into());
        let base_addr = PublishAddr::told_addr(self.publish_addrs(), addr)
            .ok_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, format!("nothing is published for {addr}")))?;

        let mut client = AwaitedClient {
            addr,
            account_id: client_move.account_id,
            blowfish_key: Arc::from(client_move.blowfish_key),
            entity: None,
            first_call: None,
            knows_account: true,
            loading: false,
            asked: false,
            since: Instant::now(),
        };

        match client_move.to {
            ClientDestination::Entity { entity } => {

                if self.is_client_awaited(entity) || self.hosted_entity(entity)?.client.is_some() {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("the entity {entity} has a client")));
                }

                let former_base = self.host_account(client.account_id, Some(entity))?;
                let former_account = self.hosted.get_mut(&entity)
                    .and_then(|hosted| hosted.account_id.replace(client.account_id));
                if let Some(former_account) = former_account {
                    self.leave_account_later(former_account);
                }

                client.entity = Some(entity);
                self.awaited_clients.insert(client_move.login_key, client);
                Ok((base_addr, former_base))

            }
            ClientDestination::Account { method, args } => {
                client.first_call = Some((method, args));
                self.start_login(client_move.login_key, client)?;
                Ok((base_addr, None))
            }
        }

    }

    /// A base, maybe this one, answered the move of a client, maybe gone since: it is told to go, or stays. The entity it leaves
    /// is destroyed, that of an account once the other base asks for it, see [`Self::replace_account`].
    fn cluster_end_client_move(&mut self, base: BaseId, answer: ClusterClientMoveAnswer) {

        let client = self.cluster_client_moves.iter()
            .filter(|(_, asked)| **asked == base)
            .map(|(&client, _)| client)
            .find(|client| self.clients.get(client.slot).is_some_and(|state| state.session_key == answer.login_key));

        let Some(client) = client else { return };
        let Some(base_addr) = answer.base_addr else {
            self.cluster_client_refused(client);
            return;
        };

        let left = self.clients.get(client.slot)
            .map(|state| state.entity)
            .filter(|entity| entity.account_id().is_none());

        self.cluster_client_moves.remove(&client);
        info!(%client, "Switched a client to: {}", SocketAddrV4::from(base_addr));
        if let Err(e) = self.switch_client_base_app(client, base_addr.into(), true) {
            warn!(%client, "Failed to switch a client: {e}");
            self.client_disconnected(client, Disconnection::Server);
        } else if let Some(left) = left {
            self.destroy_entity(left);
        }

    }

    /// The base asked to take a client didn't: it stays, its entity being told, or goes if that one is destroyed since.
    fn cluster_client_refused(&mut self, client: ClientKey) {

        self.cluster_client_moves.remove(&client);
        let Some(state) = self.clients.get(client.slot) else { return };
        let entity = state.entity;
        info!(%client, %entity, "Kept a client: it isn't taken where it was to go");
        if self.hosted.contains_key(&entity) {
            self.tasks.push_back(Task::Hook { entity, hook: Hook::ClientKept });
        } else {
            self.client_disconnected(client, Disconnection::Server);
        }

    }

}

/// The accounts of the cluster, each in use on one base at a time: the one its client is on, or is going to. It is played there
/// by a single entity, its own, or the one its client was moved to, see [`Ctx::move_client`].
///
/// When a client comes to another base, the former one is told, and destroys the entity that the account played. If the client
/// logs in, the new base waits until the former one is done with the account, or dead, before reading it:
///
/// ```text
///   base B                       base C                    database
///     │                            │ (a client logs in to 7)│
///     │                            ├───────────────────────▶│ 7 is on C, it was on B
///     │◀─── ClusterAccountLeave ───┤                        │
///     │ on_replaced(ctx), if the entity still has a client  │
///     │ (destroys that entity, then writes what is left of it)
///     ├──── ClusterAccountLeft ───▶│                        │
///     │                            │ (reads the account, makes its entity)
/// ```
impl<S: Send + Sync + 'static> App<S> {

    /// The client of this account is now here, or on its way: to the entity it is moved to, if any, else to that of its account.
    /// The other base that had the account is returned, if any, to be asked to leave it, see [`Self::ask_account`].
    ///
    /// The account has to leave this base as many times as it was hosted, see [`Self::leave_account_later`]: a client may come
    /// here again before the former one left.
    fn host_account(&mut self, account_id: AccountId, moved_to: Option<EntityId>) -> io::Result<Option<BaseId>> {
        let own = self.cluster_id.ok_or_else(no_lease)?;
        let former_base = self.database.client_move(account_id, own, moved_to)?.filter(|&former_base| former_base != own);
        *self.cluster_accounts.entry(account_id).or_default() += 1;
        Ok(former_base)
    }

    /// Ask the base that had this account to leave it. Until it answers, the account isn't read here, see
    /// [`Self::load_account`].
    fn ask_account(&mut self, account_id: AccountId, former_base: BaseId) {
        match self.cluster_send(former_base, ClusterAccountLeave { account_id }) {
            Ok(()) => {
                self.cluster_account_waits.insert(account_id, former_base);
            }
            Err(e) => debug!(%account_id, "Failed to tell the base {former_base} that it lost an account: {e}"),
        }
    }

    /// Another base has an account that was here. It is answered at once if the account isn't here any longer.
    fn cluster_leave_account(&mut self, base: BaseId, account_id: AccountId) -> io::Result<()> {
        if self.cluster_accounts.contains_key(&account_id) {
            self.cluster_account_replacers.insert(account_id, base);
            self.tasks.push_back(Task::ReplaceAccount(account_id));
            Ok(())
        } else {
            self.cluster_send(base, ClusterAccountLeft { account_id })
        }
    }

    /// An entity that had an account is gone, or was never made: the account leaves once the jobs asked about it before are
    /// done, as they may still have something of it to write.
    fn leave_account_later(&mut self, account_id: AccountId) {
        self.workers.run_then(WorkerLane::Account(account_id), || (), move |app, _| app.leave_account(account_id));
    }

    /// An account is no longer here, see [`Self::host_account`], nothing of it being left to write: the base having it now is
    /// told.
    fn leave_account(&mut self, account_id: AccountId) {

        if let Some(base) = self.cluster_account_replacers.remove(&account_id) {
            if let Err(e) = self.cluster_send(base, ClusterAccountLeft { account_id }) {
                debug!(%account_id, "Failed to tell the base {base} that it can use an account: {e}");
            }
        }

        let Some(times) = self.cluster_accounts.get_mut(&account_id) else { return };
        *times -= 1;
        if *times != 0 {
            return;
        }

        self.cluster_accounts.remove(&account_id);
        self.cluster_account_waits.remove(&account_id);
        if let Some(base) = self.cluster_id {
            if let Err(e) = self.database.client_remove(account_id, base) {
                warn!(%account_id, "Failed to tell the database that an account left: {e}");
            }
        }

    }

}

/// The error of an entity that no base can host.
fn all_draining() -> io::Error {
    io::Error::new(io::ErrorKind::NotConnected, "every base is draining")
}

/// Encode the data of an entity, unless too large, see [`CLUSTER_DATA_MAX_LEN`].
fn encode_cluster_data(value: &impl Codec<()>) -> io::Result<Vec<u8>> {

    let mut data = Vec::new();
    value.write(&mut data as &mut dyn Write, &())?;

    if data.len() > CLUSTER_DATA_MAX_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("it takes {} bytes, more than {CLUSTER_DATA_MAX_LEN}", data.len()),
        ));
    }

    Ok(data)

}

impl<S> Drop for App<S> {
    /// It leaves the database, even if its lease ended, once all that was asked to its workers is done: the
    /// others may read what it wrote from then on.
    fn drop(&mut self) {
        self.workers.finish();
        let base = self.cluster_base;
        match self.database.base_leave(base) {
            Ok(()) => info!(%base, "Left the database"),
            Err(e) => warn!(%base, "Failed to leave the database: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {

    use std::net::Ipv4Addr;
    use std::sync::Mutex;
    use std::thread;

    use crate::script::{Arg, Interface, Method as ScriptMethod, Property as ScriptProperty, PropertyFlags, VariableHeaderSize};
    use crate::app::entity::{BaseMethod, CellMethod, ClientMethod, ClusterMethod};
    use crate::app::db::{AccountRecord, LoginRecord, MemoryDatabase};

    use super::*;

    /// How long a test waits for something to happen.
    const SETTLE: Duration = Duration::from_secs(5);

    // -- Interest --

    /// An entity of this space, this far from its origin along X.
    fn cell_at(space: SpaceKey, x: f32) -> EntityCell {
        EntityCell::new(space, Vec3::new(x, 5.0, 0.0), Vec3::ZERO, true, None, Visibility::Interest)
    }

    #[test]
    fn interest_keeps_entities_until_past_the_leave_radius_and_shows_others() {

        let mut slots = Slots::default();
        let space = SpaceKey { slot: slots.insert(()), id: 1 };
        let key = EntityKey { slot: slots.insert(()), id: 2 };
        let player = EntityKey { slot: slots.insert(()), id: 3 };

        let mut witness = Witness::new(player, 1.0);
        witness.interest = Interest::Radius { enter: 10.0, leave: 15.0 };
        assert!(witness.sees(Vec3::ZERO, key, &cell_at(space, 9.0), false));
        assert!(!witness.sees(Vec3::ZERO, key, &cell_at(space, 12.0), false));
        assert!(witness.sees(Vec3::ZERO, key, &cell_at(space, 12.0), true));
        assert!(!witness.sees(Vec3::ZERO, key, &cell_at(space, 16.0), true));

        let mut controlled = cell_at(space, 1000.0);
        controlled.controlled_by = Some(player);
        assert!(witness.sees(Vec3::ZERO, key, &controlled, false));

        witness.interest = Interest::Manual;
        assert!(!witness.sees(Vec3::ZERO, key, &cell_at(space, 0.0), false));
        witness.shown.insert(key);
        assert!(witness.sees(Vec3::ZERO, key, &cell_at(space, 0.0), false));

        let mut always = cell_at(space, 1000.0);
        always.visibility = Visibility::Always;
        assert!(witness.sees(Vec3::ZERO, player, &always, false));

    }

    // -- The entities of the tests --

    /// What the entities of an app were told, in order: its state.
    #[derive(Clone, Default)]
    struct Journal(Arc<Mutex<Vec<String>>>);

    impl Journal {

        /// Note this.
        fn write(&self, note: impl Into<String>) {
            self.0.lock().unwrap().push(note.into());
        }

        /// Take all that was noted.
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }

    }

    /// Counts for the cluster.
    #[derive(Debug)]
    struct Counter {
        /// What it counted.
        total: u32,
    }

    impl Entity for Counter {

        type State = Journal;

        const NAME: &'static str = "Counter";

        fn register(entity: &mut Registration<Self>) {
            entity
                .global(|ctx: &mut Ctx<Self>| { ctx.state().write("counter made"); Self { total: 0 } })
                .on(Self::ADD, Self::add)
                .on(Self::WATCH, |_: &mut Self, ctx: &mut Ctx<Self>, room: EntityRef<Room>| ctx.watch(room))
                .on_gone(|counter: &mut Self, ctx: &mut Ctx<Self>, _: EntityRef<Room>| {
                    ctx.state().write(format!("room gone at {}", counter.total));
                });
        }

    }

    impl Counter {

        /// Count more.
        const ADD: ClusterMethod<Self, (u32, String)> = Method::cluster("add");
        /// Watch a room.
        const WATCH: ClusterMethod<Self, (EntityRef<Room>,)> = Method::cluster("watch");

        fn add(&mut self, ctx: &mut Ctx<Self>, count: u32, text: String) {
            self.total += count;
            ctx.state().write(format!("{text} {}", self.total));
        }

    }

    /// Created anywhere, with a plane for the pilots, and again elsewhere once its base drains.
    #[derive(Debug)]
    struct Room {
        /// What it is made from.
        name: String,
        /// Its plane.
        plane: EntityRef<Plane>,
    }

    impl Entity for Room {

        type State = Journal;

        const NAME: &'static str = "Room";

        fn register(entity: &mut Registration<Self>) {
            entity
                .from_data()
                .on(Self::ENTER, Self::enter)
                .on(Self::LEAVE, Self::leave)
                .on(Self::END, Self::end)
                .on(Self::CLOSE, |_: &mut Self, ctx: &mut Ctx<Self>| ctx.destroy(ctx.me()))
                .on_drain(Self::replace);
        }

    }

    impl EntityData for Room {

        type Data = String;

        type Loaded = String;

        fn load(state: &Journal, name: String) -> io::Result<String> {
            match name.strip_prefix("slow ") {
                _ if name == "unreadable" => Err(io::Error::other("an unreadable room")),
                _ if name == "panicking" => panic!("a panicking room"),
                Some(name) => {
                    thread::sleep(Duration::from_millis(100));
                    state.write("loaded");
                    Ok(name.to_string())
                }
                None => Ok(name),
            }
        }

        fn from_data(ctx: &mut Ctx<Self>, name: String) -> io::Result<Self> {

            if name == "broken" {
                return Err(io::Error::other("a broken room"));
            }

            ctx.state().write(format!("room {name}"));
            let plane = ctx.create(Plane { room: ctx.me() });
            let space = ctx.create_space();
            ctx.set(plane, Plane::FUEL, 1);
            ctx.enter_space(plane, space, EntityInit::default());
            Ok(Self { name, plane })

        }

    }

    impl Room {

        /// A pilot asks for the plane.
        const ENTER: ClusterMethod<Self, (EntityRef<Pilot>,)> = Method::cluster("enter");
        /// The one in the plane is to log in again.
        const LEAVE: ClusterMethod<Self, ()> = Method::cluster("leave");
        /// The one in the plane is to log in again, and it is over.
        const END: ClusterMethod<Self, ()> = Method::cluster("end");
        /// It is over.
        const CLOSE: ClusterMethod<Self, ()> = Method::cluster("close");

        fn replace(&mut self, ctx: &mut Ctx<Self>) {
            if ctx.create_anywhere::<Self>(self.name.clone()).is_none() {
                ctx.after(Duration::from_millis(1), Self::replace);
            } else {
                ctx.destroy(ctx.me());
            }
        }

        fn enter(&mut self, ctx: &mut Ctx<Self>, pilot: EntityRef<Pilot>) {
            ctx.leave_space(self.plane);
            ctx.set(self.plane, Plane::FUEL, 9);
            ctx.call(pilot, Pilot::BOARD, (self.plane,));
        }

        fn leave(&mut self, ctx: &mut Ctx<Self>) {
            ctx.log_in_again(self.plane, Pilot::NOTE, ("back".to_string(),));
        }

        fn end(&mut self, ctx: &mut Ctx<Self>) {
            ctx.log_in_again(self.plane, Pilot::NOTE, ("the end".to_string(),));
            ctx.destroy(ctx.me());
        }

    }

    /// What a client plays in a room.
    #[derive(Debug)]
    struct Plane {
        /// Its room.
        room: EntityRef<Room>,
    }

    impl Entity for Plane {

        type State = Journal;

        const NAME: &'static str = "Plane";

        fn register(entity: &mut Registration<Self>) {
            entity
                .property(Self::FUEL)
                .component::<Radio>()
                .on_client_ready(|plane: &mut Self, ctx: &mut Ctx<Self>| {
                    // The room runs, but not the plane from it.
                    let ran = ctx.with(plane.room, |room, ctx| ctx.with(room.plane, |_, _| ()));
                    assert_eq!(ran, Some(None));
                    ctx.state().write("plane ready");
                })
                .on_client_lost(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.state().write("plane lost"))
                .on_replaced(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.state().write("plane replaced"));
        }

    }

    impl Plane {
        /// What is left.
        const FUEL: Property<Self, u8> = Property::new("fuel");
    }

    /// The radio of a plane.
    #[derive(Debug)]
    struct Radio {
        /// What it is tuned to.
        channel: u8,
    }

    impl Component<Plane> for Radio {

        const NAME: &'static str = "PlaneRadio";

        fn register(component: &mut Registration<Plane, Self>) {
            component
                .property(Self::CHANNEL)
                .on(Self::TUNE, Self::tune)
                .on_entity(Self::REFUEL, Self::refuel);
        }

    }

    impl Radio {

        /// See [`Self::channel`].
        const CHANNEL: Property<Self, u8> = Property::new("channel");
        /// Its client tunes it.
        const TUNE: CellMethod<Self, (u8,)> = Method::cell("tune");
        /// Its client asks the plane for fuel.
        const REFUEL: CellMethod<Self, (u8,)> = Method::cell("refuel");

        fn tune(&mut self, ctx: &mut Ctx<Plane>, channel: u8) {
            assert!(ctx.component::<Self>(ctx.me()).is_none(), "it is being run");
            let plane = ctx.entity(ctx.me()).unwrap();
            assert!(plane.room.is_none());
            self.channel = channel;
            ctx.state().write(format!("tuned to {channel}"));
        }

        fn refuel(&mut self, plane: &mut Plane, ctx: &mut Ctx<Plane>, fuel: u8) {
            assert!(plane.room.is_none());
            assert!(ctx.component::<Self>(ctx.me()).is_none() && ctx.entity(ctx.me()).is_none(), "both are given");
            ctx.state().write(format!("refueled by {fuel} on {}", self.channel));
        }

    }

    /// The entity of the accounts.
    #[derive(Debug)]
    struct Pilot {
        /// Its account.
        name: String,
    }

    impl Entity for Pilot {

        type State = Journal;

        const NAME: &'static str = "Pilot";

        fn register(entity: &mut Registration<Self>) {
            entity
                .from_login()
                .property(Self::RANK)
                .method(Self::GREETED)
                .on(Self::GREET, Self::greet_back)
                .on(Self::NOTE, |_: &mut Self, ctx: &mut Ctx<Self>, text: String| ctx.state().write(text))
                .on(Self::BOARD, |_: &mut Self, ctx: &mut Ctx<Self>, plane: EntityRef<Plane>| ctx.move_client(ctx.me(), plane))
                .on(Self::WORK, Self::work)
                .on_client_ready(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.state().write("ready"))
                .on_client_kept(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.state().write("kept"))
                .on_client_lost(|_: &mut Self, ctx: &mut Ctx<Self>| { ctx.state().write("lost"); ctx.destroy(ctx.me()) })
                .on_replaced(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.state().write("replaced"))
                .on_drain(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.state().write("draining"));
        }

    }

    impl EntityData for Pilot {

        type Data = AccountRecord;

        type Loaded = String;

        fn load(_state: &Journal, account: AccountRecord) -> io::Result<String> {
            Ok(account.name)
        }

        fn from_data(ctx: &mut Ctx<Self>, name: String) -> io::Result<Self> {
            ctx.state().write(format!("pilot {name}"));
            Ok(Self { name })
        }

    }

    impl AccountEntity for Pilot {
        fn set_account_properties(ctx: &mut Ctx<Self>, account: &AccountRecord) {
            ctx.set(ctx.me(), Self::RANK, account.id.0 as u8);
        }
    }

    impl Pilot {

        /// Its rank, which its client can't be given it without.
        const RANK: Property<Self, u8> = Property::new("rank");
        const GREETED: ClientMethod<Self, (u8,)> = Method::client("greeted");
        const GREET: BaseMethod<Self, (u8,)> = Method::base("greet");
        /// Something to note.
        const NOTE: ClusterMethod<Self, (String,)> = Method::cluster("note");
        /// A plane is for it.
        const BOARD: ClusterMethod<Self, (EntityRef<Plane>,)> = Method::cluster("board");
        /// Write this apart, or panic if there is nothing to write.
        const WORK: ClusterMethod<Self, (String,)> = Method::cluster("work");

        fn work(&mut self, ctx: &mut Ctx<Self>, text: String) {
            ctx.run_apart(
                move |journal| {
                    assert!(!text.is_empty(), "nothing to write");
                    thread::sleep(Duration::from_millis(20));
                    journal.write(format!("wrote {text}"));
                },
                |_, ctx, ()| ctx.state().write("worked"),
            );
        }

        fn greet_back(&mut self, ctx: &mut Ctx<Self>, count: u8) {
            assert!(ctx.has_client(ctx.me()));
            ctx.call(ctx.me(), Self::GREETED, (count + 1,));
            ctx.run_apart(move |_| count * 2, |pilot, ctx, double| ctx.state().write(format!("{} apart {double}", pilot.name)));
            ctx.after(Duration::from_millis(20), move |_, ctx| ctx.state().write(format!("later {count}")));
        }

    }

    /// Another entity for the accounts, one too many.
    #[derive(Debug)]
    struct Copilot;

    impl Entity for Copilot {

        type State = Journal;

        const NAME: &'static str = "Copilot";

        fn register(entity: &mut Registration<Self>) {
            entity.from_login();
        }

    }

    impl EntityData for Copilot {

        type Data = AccountRecord;

        type Loaded = ();

        fn load(_state: &Journal, _account: AccountRecord) -> io::Result<()> {
            Ok(())
        }

        fn from_data(_ctx: &mut Ctx<Self>, (): ()) -> io::Result<Self> {
            Ok(Self)
        }

    }

    impl AccountEntity for Copilot {
        fn set_account_properties(_ctx: &mut Ctx<Self>, _account: &AccountRecord) {}
    }

    // -- Their apps --

    /// The script of these entities, all their members taking bytes.
    fn script() -> Script {

        let mut script = Script::default();
        let ty = script.tys.register(None, TyKind::UInt8);

        let pilot = Interface {
            name: "Pilot".into(),
            implements: Vec::new(),
            properties: vec![script_property(&ty, "rank")],
            temp_properties: Vec::new(),
            client_methods: vec![script_method(&ty, "greeted")],
            base_methods: vec![script_method(&ty, "greet")],
            cell_methods: Vec::new(),
        };
        let radio = Interface {
            name: "PlaneRadio".into(),
            implements: Vec::new(),
            properties: vec![script_property(&ty, "channel")],
            temp_properties: Vec::new(),
            client_methods: Vec::new(),
            base_methods: Vec::new(),
            cell_methods: vec![script_method(&ty, "tune"), script_method(&ty, "refuel")],
        };
        let plane = Interface {
            name: "Plane".into(),
            implements: Vec::new(),
            properties: vec![script_property(&ty, "fuel")],
            temp_properties: Vec::new(),
            client_methods: Vec::new(),
            base_methods: Vec::new(),
            cell_methods: Vec::new(),
        };

        script.entities.push(crate::script::Entity { interface: pilot, parent: None, id: 1, from_extension: None });
        script.entities.push(crate::script::Entity { interface: plane, parent: None, id: 2, from_extension: None });
        script.dynamic_components.push(crate::script::Component {
            name: "PlaneRadio".into(),
            of_entities: Vec::new(),
            interface: radio,
            has_client_class: true,
        });
        script

    }

    /// A property of this name for the script, of this type.
    fn script_property(ty: &Ty, name: &str) -> ScriptProperty {
        ScriptProperty {
            name: name.into(),
            ty: ty.clone(),
            persistent: false,
            identifier: false,
            indexed: false,
            database_len: None,
            default: None,
            flags: PropertyFlags::BaseAndClient,
            volatile: false,
            detail_level: None,
        }
    }

    /// A method of this name for the script, its only argument of this type.
    fn script_method(ty: &Ty, name: &str) -> ScriptMethod {
        ScriptMethod {
            name: name.into(),
            exposed_to_all_clients: false,
            exposed_to_own_client: true,
            variable_header_size: VariableHeaderSize::Variable8,
            args: vec![Arg { ty: ty.clone() }],
        }
    }

    /// A base app in the cluster of this database, having all these entities, with its journal.
    fn start(database: &Arc<MemoryDatabase>) -> (App<Journal>, Journal) {
        start_at(database, 0)
    }

    /// Same as [`start`], the others reaching it at this port.
    fn start_at(database: &Arc<MemoryDatabase>, port: u16) -> (App<Journal>, Journal) {
        let journal = Journal::default();
        let mut app = try_start(database, SocketAddr::from((Ipv4Addr::LOCALHOST, port)), 1, journal.clone()).unwrap();
        app.register::<Counter>().unwrap();
        app.register::<Room>().unwrap();
        app.register::<Plane>().unwrap();
        app.register::<Pilot>().unwrap();
        (app, journal)
    }

    /// An app with no entity, at this address and of this version, or why it can't start.
    fn try_start(database: &Arc<MemoryDatabase>, peer_addr: SocketAddr, version: u32, journal: Journal) -> io::Result<App<Journal>> {
        let socket = PacketSocket::bind("127.0.0.1:0").unwrap();
        let peer_socket = PacketSocket::bind(peer_addr).unwrap();
        App::start(socket, peer_socket, script(), database.clone(), version, Box::new([]), journal)
    }

    /// Have an app tell its load at once.
    fn tell_load(app: &mut App<Journal>, load: f32) {
        app.tell_status(BaseStatus { load, ..app.cluster_status });
        renew(app);
    }

    /// Have an app renew its lease, reading the database, at once.
    fn renew(app: &mut App<Journal>) {
        app.cluster_next_renewal = Instant::now();
        app.work();
    }

    /// Have an app drain, the others knowing it.
    fn drain(app: &mut App<Journal>) {
        app.drain();
        app.tell_status(BaseStatus { draining: true, ..app.cluster_status });
        app.work();
    }

    /// Call from an app, as one of its entities would.
    fn call<E: Entity, A>(app: &mut App<Journal>, entity: EntityRef<E>, method: ClusterMethod<E, A>, args: A) {
        ctx(app, |ctx| ctx.call(entity, method, args));
    }

    /// Run this with the context of no entity.
    fn ctx<R>(app: &mut App<Journal>, run: impl FnOnce(&mut Ctx<Counter>) -> R) -> R {
        Ctx::run(app, EntityId(0), run)
    }

    /// Have the only counter count this.
    fn count(app: &mut App<Journal>, count: u32, text: &str) {
        ctx(app, |ctx| ctx.call(ctx.global::<Counter>(), Counter::ADD, (count, text.to_string())));
    }

    /// Have the only counter watch this room.
    fn have_watched(app: &mut App<Journal>, room: EntityRef<Room>) {
        ctx(app, |ctx| ctx.call(ctx.global::<Counter>(), Counter::WATCH, (room,)));
    }

    /// Run these apps until this is true.
    fn wait_until(apps: &mut [&mut App<Journal>], mut done: impl FnMut(&mut [&mut App<Journal>]) -> bool) {
        let start = Instant::now();
        while !done(apps) {
            for app in apps.iter_mut() {
                app.work();
            }
            assert!(start.elapsed() < SETTLE, "never happened");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Run these apps until the next lines of this journal are these.
    #[track_caller]
    fn wait_journal(apps: &mut [&mut App<Journal>], journal: &Journal, lines: &[&str]) {
        let start = Instant::now();
        while journal.0.lock().unwrap().len() < lines.len() {
            for app in apps.iter_mut() {
                app.work();
            }
            assert!(start.elapsed() < SETTLE, "only {:?}", journal.take());
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(journal.take(), lines);
    }

    // -- Entities and components held --

    /// Entities and their components are reached one at a time each, the context being free meanwhile, and are back once the
    /// guard is dropped.
    #[test]
    fn guards_entities_and_components() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut app, _) = start(&database);
        let plane = ctx(&mut app, |ctx| ctx.create(Plane { room: EntityRef::NONE }));
        Ctx::run(&mut app, plane.entity_id(), |ctx: &mut Ctx<Plane>| {

            assert!(ctx.component::<Radio>(plane).is_none());
            ctx.add_component(plane, Radio { channel: 1 });
            ctx.add_component(plane, Radio { channel: 2 });

            let entity = ctx.entity(plane).unwrap();
            assert!(ctx.entity(plane).is_none());
            assert_eq!(ctx.with(plane, |_, _| ()), None);

            // Its components are still there, one of each type, and what the clients see of it.
            let mut radio = ctx.component::<Radio>(plane).unwrap();
            assert_eq!(radio.channel, 1);
            radio.channel = 3;
            assert!(ctx.component::<Radio>(plane).is_none());
            ctx.set(plane, Plane::FUEL, 5);
            drop((entity, radio));

            assert!(ctx.entity(plane).is_some());
            assert_eq!(ctx.component::<Radio>(plane).unwrap().channel, 3);

            // Shown apart from being held.
            assert!(!ctx.is_component_shown::<Radio>(plane));
            ctx.show_component::<Radio>(plane, Audience::AllClients);
            assert!(ctx.is_component_shown::<Radio>(plane));
            ctx.remove_component::<Radio>(plane);
            assert!(!ctx.is_component_shown::<Radio>(plane));
            assert!(ctx.component::<Radio>(plane).is_none());

            // Made by a function knowing its reference, and reached with others.
            let mut made = EntityRef::NONE;
            let other = ctx.create_with(|ctx: &mut Ctx<Plane>| {
                made = ctx.me();
                ctx.set(ctx.me(), Plane::FUEL, 1);
                Plane { room: EntityRef::NONE }
            });
            assert_eq!(made, other);
            let entities = ctx.entities(&[other, plane]).unwrap();
            assert!(ctx.entity(other).is_none());
            assert!(ctx.entities(&[other]).is_none());
            assert_eq!(entities.len(), 2);
            drop(entities);

            // Destroyed while something has it: that one still does.
            let entity = ctx.entity(plane).unwrap();
            ctx.destroy(plane);
            assert!(entity.room.is_none());
            drop(entity);
            assert!(ctx.entity(plane).is_none());

        });

    }

    /// What the client asks of a component runs on it, or on its entity, the other one being reached from there.
    #[test]
    fn calls_components() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut app, journal) = start(&database);
        let plane = ctx(&mut app, |ctx| ctx.create(Plane { room: EntityRef::NONE }));
        Ctx::run(&mut app, plane.entity_id(), |ctx: &mut Ctx<Plane>| ctx.add_component(plane, Radio { channel: 1 }));

        let type_id = app.dispatch.entity_from_name("PlaneRadio").unwrap().0;
        for (exposed_id, name) in ["tune", "refuel"].into_iter().enumerate() {
            app.run_task(Task::FromClient {
                entity: plane.entity_id(),
                member: ClientMember { type_id, side: Side::Cell, exposed_id: exposed_id as u16 },
                name: name.into(),
                args: vec![Value::UInt8(7)],
            });
        }

        assert_eq!(journal.take(), ["tuned to 7", "refueled by 7 on 7"]);
        assert_eq!(ctx(&mut app, |ctx| ctx.component::<Radio>(plane).unwrap().channel), 7);

    }

    // -- Calls --

    /// The only one of its type starts on the least loaded base as it is called, from any base, its
    /// calls in order, large ones too, even from a base it doesn't know at first.
    #[test]
    fn called_global() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, first_journal) = start(&database);
        let (mut second, second_journal) = start(&database);
        tell_load(&mut second, 0.5);

        let large = "b".repeat(600_000);
        count(&mut second, 1, "a");
        count(&mut second, 1, &large);
        count(&mut second, 1, "c");
        wait_journal(&mut [&mut second, &mut first], &first_journal, &["counter made", "a 1", &format!("{large} 2"), "c 3"]);

        count(&mut first, 1, "d");
        wait_journal(&mut [&mut first], &first_journal, &["d 4"]);
        wait_until(&mut [&mut first, &mut second], |apps| apps.iter().all(|app| !app.has_unacknowledged_calls()));

        // Too large, then no base to start another one.
        count(&mut second, 1, &"e".repeat(CLUSTER_DATA_MAX_LEN));
        let id = *first.hosted.keys().next().unwrap();
        first.destroy_entity(id);
        assert_eq!(database.entity_records().unwrap(), []);
        drain(&mut first);
        drain(&mut second);
        count(&mut second, 1, "f");
        first.work();
        second.work();
        assert_eq!((first_journal.take(), second_journal.take()), (vec![], vec![]));

    }

    /// An entity creates itself again on another base as its own drains, once one takes it, and those watching the former are
    /// told. The base stops once nothing is left there.
    #[test]
    fn drained_base() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, first_journal) = start(&database);
        let room = ctx(&mut first, |ctx| ctx.create_anywhere::<Room>("one".to_string()));
        wait_journal(&mut [&mut first], &first_journal, &["room one"]);
        have_watched(&mut first, room);
        wait_journal(&mut [&mut first], &first_journal, &["counter made"]);

        drain(&mut first);
        first.draining_since = Some(Instant::now() - LAST_LOGINS_WAIT);
        first.work();
        assert!(!first.is_drained() && first.hosted.contains_key(&room.entity_id()));

        let (mut second, second_journal) = start(&database);
        wait_journal(&mut [&mut first, &mut second], &second_journal, &["room one"]);
        wait_journal(&mut [&mut first, &mut second], &first_journal, &["room gone at 0"]);
        call(&mut second, room, Room::CLOSE, ());
        assert!(!first.is_drained());
        let counter = first.cluster_global_entity::<Counter>().unwrap();
        first.destroy_entity(counter.entity_id());
        wait_until(&mut [&mut second, &mut first], |apps| apps[1].is_drained());
        count(&mut second, 1, "a");
        wait_journal(&mut [&mut first, &mut second], &second_journal, &["counter made", "a 1"]);

    }

    /// An entity created from its data is loaded apart, however long it takes: what is told to it meanwhile waits, and its base
    /// doesn't stop.
    #[test]
    fn slow_entity() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, first_journal) = start(&database);
        let (mut second, second_journal) = start(&database);
        tell_load(&mut second, 0.5);

        let room = ctx(&mut second, |ctx| ctx.create_anywhere::<Room>("slow one".to_string()));
        call(&mut second, room, Room::CLOSE, ());
        wait_until(&mut [&mut second, &mut first], |apps| !apps[1].cluster_early.is_empty());
        for early in &mut first.cluster_early {
            early.since -= CLUSTER_CREATE_WAIT;
        }
        drain(&mut first);
        first.draining_since = Some(Instant::now() - LAST_LOGINS_WAIT);
        renew(&mut first);
        assert!(first.loading.contains(&room.entity_id()) && !first.is_drained());

        wait_journal(&mut [&mut second, &mut first], &first_journal, &["loaded", "room one"]);
        wait_until(&mut [&mut second, &mut first], |apps| apps[1].is_drained());
        assert_eq!(second_journal.take(), Vec::<String>::new());

    }

    /// An entity that can't be loaded nor made is gone at once, those watching it from another base being told.
    #[test]
    fn unmade_entity() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, first_journal) = start(&database);
        let (mut second, _) = start(&database);
        tell_load(&mut second, 0.5);
        count(&mut first, 0, "a");
        wait_journal(&mut [&mut first], &first_journal, &["counter made", "a 0"]);
        tell_load(&mut first, 1.0);

        for name in ["unreadable", "panicking", "broken"] {
            let room = ctx(&mut first, |ctx| ctx.create_anywhere::<Room>(name.to_string()));
            assert_eq!(room.base(), second.cluster_base);
            have_watched(&mut first, room);
            wait_journal(&mut [&mut first, &mut second], &first_journal, &["room gone at 0"]);
        }

    }

    /// An entity watched on another base is told gone once destroyed, or lost with its base, and at once if it already is.
    /// One no longer watched isn't.
    #[test]
    fn watched_entity() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, first_journal) = start(&database);
        let (mut second, second_journal) = start(&database);
        tell_load(&mut second, 0.5);
        count(&mut first, 0, "a");
        tell_load(&mut first, 1.0);
        let rooms = ["one", "two", "three"].map(|name| ctx(&mut first, |ctx| ctx.create_anywhere::<Room>(name.to_string())));
        for room in rooms {
            have_watched(&mut first, room);
        }
        wait_journal(&mut [&mut first], &first_journal, &["counter made", "a 0"]);
        // Each is loaded on its own.
        wait_until(&mut [&mut first, &mut second], |_| second_journal.0.lock().unwrap().len() == rooms.len());
        second_journal.take();

        call(&mut first, rooms[0], Room::CLOSE, ());
        wait_journal(&mut [&mut second, &mut first], &first_journal, &["room gone at 0"]);
        have_watched(&mut first, rooms[0]);
        wait_journal(&mut [&mut second, &mut first], &first_journal, &["room gone at 0"]);

        let watcher = first.cluster_global_entity::<Counter>().unwrap();
        first.unwatch_entity(watcher.entity_id(), rooms[1].any());
        wait_until(&mut [&mut first, &mut second], |apps| apps[1].hosted[&rooms[1].entity_id()].watching.is_empty());

        drop(second);
        renew(&mut first);
        wait_journal(&mut [&mut first], &first_journal, &["room gone at 0"]);

        // One that can't be made is gone too.
        let broken = ctx(&mut first, |ctx| ctx.create_anywhere::<Room>("broken".to_string()));
        have_watched(&mut first, broken);
        wait_journal(&mut [&mut first], &first_journal, &["room gone at 0"]);

    }

    /// An entity of another base isn't taken for the one of the same id here.
    #[test]
    fn same_id_elsewhere() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, first_journal) = start(&database);
        let (mut second, second_journal) = start(&database);
        second.entities_next_id = first.entities_next_id;
        ctx(&mut first, |ctx| ctx.create_anywhere::<Room>("one".to_string()));
        wait_journal(&mut [&mut first], &first_journal, &["room one"]);
        tell_load(&mut first, 0.5);
        ctx(&mut first, |ctx| ctx.create_anywhere::<Room>("two".to_string()));
        wait_journal(&mut [&mut first, &mut second], &second_journal, &["room two"]);

        let [here, elsewhere] = [&first, &second].map(|app| {
            let id = app.hosted.iter().find(|(_, hosted)| hosted.ty.name() == <Plane as Entity>::NAME).map(|(&id, _)| id).unwrap();
            EntityRef::<Plane>::new(app.cluster_base, id)
        });
        assert!(here.entity_id() == elsewhere.entity_id() && here != elsewhere);

        Ctx::<Plane>::run(&mut first, here.entity_id(), |ctx| {
            assert!(ctx.position(here).is_some() && ctx.position(elsewhere).is_none());
            assert!(ctx.with(here, |_, _| ()).is_some() && ctx.with(elsewhere, |_, _| ()).is_none());
            ctx.destroy(elsewhere);
            assert!(ctx.position(here).is_some());
            ctx.destroy(here);
            assert!(ctx.position(here).is_none());
        });

    }

    /// A base whose lease ended drops the only ones of their types, as another base may have them, and keeps the others, which
    /// are lost for those watching them, but called where they were once it joined again, being the same base.
    #[test]
    fn lost_lease() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, first_journal) = start(&database);
        let (mut second, second_journal) = start(&database);
        tell_load(&mut second, 0.5);
        count(&mut second, 1, "a");
        let room = ctx(&mut second, |ctx| ctx.create_anywhere::<Room>("one".to_string()));
        wait_journal(&mut [&mut second, &mut first], &first_journal, &["counter made", "a 1", "room one"]);

        let base = first.cluster_base;
        let channel = second.cluster_peers.values().next().unwrap().channel;
        database.end_lease(base);
        count(&mut second, 1, "b");
        have_watched(&mut second, room);
        wait_journal(&mut [&mut second], &second_journal, &["counter made", "b 1"]);

        renew(&mut first);
        assert_eq!((first.cluster_id, first.cluster_joins), (Some(base), 2));
        assert_eq!(first.hosted.values().map(|hosted| hosted.ty.name()).collect::<Vec<_>>(), ["Plane", "Room"]);
        renew(&mut second);
        wait_journal(&mut [&mut second], &second_journal, &["room gone at 1"]);
        have_watched(&mut second, room);
        call(&mut second, room, Room::CLOSE, ());
        wait_journal(&mut [&mut first, &mut second], &second_journal, &["room gone at 1"]);
        assert_ne!(second.cluster_peers.values().next().unwrap().channel, channel);
        assert!(first.hosted.is_empty() && first.entities.iter().count() == 0 && first.space_keys.is_empty());

        // Another one created there doesn't have the id of the one that is over.
        tell_load(&mut second, 0.5);
        let other = ctx(&mut second, |ctx| ctx.create_anywhere::<Room>("two".to_string()));
        assert_eq!(other.base(), base);
        assert!(other.entity_id() > room.entity_id());
        wait_until(&mut [&mut second, &mut first], |apps| apps[1].hosted.contains_key(&other.entity_id()));

    }

    // -- Bases --

    /// The status told is that of the next renewal, and of the base joining again once its
    /// lease ended, with the same addresses.
    #[test]
    fn told_status() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut app, _) = start(&database);
        let base = app.cluster_id.unwrap();
        assert_eq!(database.base_records().unwrap()[0].status, BaseStatus::default());

        let port = app.addr().unwrap().port();
        let addrs = [format!("0.0.0.0/0=127.0.0.1:{port}").parse().unwrap()];
        assert_eq!(app.publish_addrs(), addrs);
        assert_eq!(*database.base_records().unwrap()[0].publish_addrs, addrs);

        let status = BaseStatus { players: 2, draining: true, ..BaseStatus::default() };
        app.tell_status(status);
        app.work();
        assert_eq!(database.base_records().unwrap()[0].status, status);

        database.end_lease(base);
        renew(&mut app);
        let bases = database.base_records().unwrap();
        assert_eq!((bases[0].id, bases[0].joins), (base, 2));
        assert_eq!(bases[0].status, status);
        assert_eq!(*bases[0].publish_addrs, addrs);

        drop(app);
        assert_eq!(database.base_records().unwrap(), []);

    }

    /// What ran before at the address of a base isn't talked with, and a base of another version,
    /// or bound to every address, doesn't start.
    #[test]
    fn replaced_peers() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, _) = start(&database);
        let (second, _) = start(&database);
        let second_base = second.cluster_id.unwrap();
        let first_replacing = database.base_join(&first.cluster_publication).unwrap().id;
        let replacing = database.base_join(&second.cluster_publication).unwrap().id;

        let sent = [replacing, second_base, first_replacing]
            .map(|base| first.cluster_send(base, ClusterGone { entity: EntityId(0) }).is_ok());

        assert_eq!(sent, [true, false, false]);
        assert!(first.cluster_peers.values().all(|peer| peer.base == replacing));

        assert!(try_start(&database, "127.0.0.1:0".parse().unwrap(), 2, Journal::default()).is_err());
        assert!(try_start(&database, "0.0.0.0:0".parse().unwrap(), 1, Journal::default()).is_err());

    }

    /// A base only talks with those it needs to. One stopped is lost, and one started again at its address is another, whose
    /// calls aren't mistaken for the former's.
    #[test]
    fn restarted_base() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut first, journal) = start(&database);
        let (mut second, _) = start(&database);
        let (mut other, _) = start(&database);
        let second_port = second.cluster_publication.peer_addr.port();
        tell_load(&mut second, 0.5);
        tell_load(&mut other, 0.5);
        count(&mut second, 1, "a");
        wait_journal(&mut [&mut second, &mut other, &mut first], &journal, &["counter made", "a 1"]);
        assert_eq!([&first, &second, &other].map(|app| app.cluster_peers.len()), [1, 1, 0]);

        let second_base = second.cluster_id.unwrap();
        drop(second);
        let (mut third, _) = start_at(&database, second_port);
        assert_ne!(third.cluster_id, Some(second_base));
        count(&mut third, 1, "b");
        wait_journal(&mut [&mut third, &mut first], &journal, &["b 2"]);
        assert!(first.cluster_peers.values().all(|peer| Some(peer.base) == third.cluster_id));

    }

    // -- Clients --

    /// A client asks to log in with this key, from this port.
    fn ask_login(app: &mut App<Journal>, login_key: u32, port: u16) {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        app.pending_clients.insert(addr, 1);
        app.log_in_client(addr, login_key, 0);
    }

    /// Have the login app hand over a client of this account with this key, and it ask to log in.
    fn hand_over(database: &MemoryDatabase, app: &mut App<Journal>, account_id: AccountId, login_key: u32, port: u16) {
        let mut data = Vec::new();
        SimpleCodec::write(&account_id, &mut data).unwrap();
        database.login_add(&LoginRecord {
            login_key,
            client_ip: Ipv4Addr::LOCALHOST.into(),
            blowfish_key: vec![7; 16],
            data,
        }).unwrap();
        ask_login(app, login_key, port);
    }

    /// The client at this port.
    fn client_at(app: &App<Journal>, port: u16) -> Option<ClientKey> {
        app.client_keys.get(&SocketAddr::from((Ipv4Addr::LOCALHOST, port))).copied()
    }

    /// The entity of this account here.
    fn pilot(app: &App<Journal>, account_id: AccountId) -> EntityRef<Pilot> {
        EntityRef::new(app.cluster_base, app.account_entity(account_id).unwrap())
    }

    /// The accounts have only one entity in an app.
    #[test]
    fn second_account_entity() {
        let (mut app, _) = start(&Arc::new(MemoryDatabase::new()));
        let error = app.register::<Copilot>().unwrap_err();
        assert_eq!(error.to_string(), "entity Copilot can't be registered: Pilot is already the entity of the accounts");
        assert!(!app.types.contains_key("Copilot"));
    }

    /// An account handed over by the login app is made and called by its client. It is gone once its client plays an entity of
    /// another base, or of its own, and made again as its client logs in again, until that one is gone and the account free.
    #[test]
    fn played_account() {

        let database = Arc::new(MemoryDatabase::new());
        let account_id = database.account_create("theo", "", None).unwrap().unwrap().id;
        let (mut first, journal) = start(&database);
        let (mut second, second_journal) = start(&database);
        tell_load(&mut second, 0.5);

        ask_login(&mut first, 5, 4000);
        assert!(first.awaited_clients.is_empty() && first.client_keys.is_empty());
        hand_over(&database, &mut first, account_id, 5, 4000);
        wait_journal(&mut [&mut first], &journal, &["pilot theo"]);
        let client = client_at(&first, 4000).unwrap();
        first.enable_entities(client);
        wait_journal(&mut [&mut first], &journal, &["ready"]);

        let entity = first.clients.get(client.slot).unwrap().player.unwrap();
        let greet = MethodCall::Known { exposed_id: 0, name: "greet".into(), args: vec![Value::UInt8(3)] };
        first.call_from_client(client, entity, 1, Side::Base, greet);
        wait_journal(&mut [&mut first], &journal, &["theo apart 6", "later 3"]);
        assert!(first.protocol.awaits_acknowledgment(client.addr));

        // Its client is called from another base too, and nothing more than it.
        let pilot_ref = pilot(&first, account_id);
        ctx(&mut second, |ctx| ctx.call(pilot_ref, Pilot::GREETED, (1,)));
        ctx(&mut second, |ctx| ctx.set(EntityRef::<Plane>::new(pilot_ref.base(), pilot_ref.entity_id()), Plane::FUEL, 1));
        wait_until(&mut [&mut first, &mut second], |apps| !apps[1].has_unacknowledged_calls());

        // To the plane, on the other base.
        tell_load(&mut first, 1.0);
        let room = ctx(&mut first, |ctx| ctx.create_anywhere::<Room>("one".to_string()));
        let login_key = first.clients.get(client.slot).unwrap().session_key;
        call(&mut first, room, Room::ENTER, (pilot_ref,));
        wait_until(&mut [&mut first, &mut second], |apps| client_at(apps[0], 4000).is_none());
        assert_eq!(second_journal.take(), ["room one"]);
        wait_until(&mut [&mut first, &mut second], |apps| apps[0].hosted.is_empty());
        assert_eq!((journal.take(), database.client_base(account_id).unwrap()), (vec![], second.cluster_id));
        ask_login(&mut second, login_key, 4001);
        let client = client_at(&second, 4001).unwrap();
        second.enable_entities(client);
        wait_journal(&mut [&mut second], &second_journal, &["plane ready"]);

        // Its former base may stop meanwhile.
        drain(&mut first);
        first.draining_since = Some(Instant::now() - LAST_LOGINS_WAIT);
        wait_until(&mut [&mut second, &mut first], |apps| {
            let addrs = apps[1].switched_clients.drain().collect::<Vec<_>>();
            for addr in addrs {
                apps[1].protocol.forget(addr);
            }
            apps[1].is_drained()
        });
        drop(first);

        // Back to its account, on the base of the plane, which is gone, then to another plane of that base.
        let login_key = second.clients.get(client.slot).unwrap().session_key;
        call(&mut second, room, Room::LEAVE, ());
        wait_journal(&mut [&mut second], &second_journal, &["pilot theo", "back"]);
        assert!(client_at(&second, 4001).is_none());
        assert!(second.hosted.values().all(|hosted| hosted.ty.name() != <Plane as Entity>::NAME));
        ask_login(&mut second, login_key, 4000);
        let client = client_at(&second, 4000).unwrap();
        second.enable_entities(client);
        wait_journal(&mut [&mut second], &second_journal, &["ready"]);

        let login_key = second.clients.get(client.slot).unwrap().session_key;
        let room = ctx(&mut second, |ctx| ctx.create_anywhere::<Room>("two".to_string()));
        let pilot_ref = pilot(&second, account_id);
        call(&mut second, room, Room::ENTER, (pilot_ref,));
        wait_journal(&mut [&mut second], &second_journal, &["room two"]);
        wait_until(&mut [&mut second], |apps| !apps[0].hosted.contains_key(&pilot_ref.entity_id()));
        ask_login(&mut second, login_key, 4001);
        let client = client_at(&second, 4001).unwrap();
        second.enable_entities(client);
        wait_journal(&mut [&mut second], &second_journal, &["plane ready"]);

        // To its account on a third base.
        let (mut third, third_journal) = start(&database);
        tell_load(&mut second, 1.0);
        let login_key = second.clients.get(client.slot).unwrap().session_key;
        call(&mut second, room, Room::END, ());
        wait_until(&mut [&mut second, &mut third], |apps| client_at(apps[0], 4001).is_none());
        ask_login(&mut third, login_key, 4002);
        wait_journal(&mut [&mut second, &mut third], &third_journal, &["pilot theo", "the end"]);
        assert_eq!(second_journal.take(), Vec::<String>::new());
        let third_ref = pilot(&third, account_id);
        assert_eq!(ctx(&mut second, |ctx| ctx.account::<Pilot>(account_id)), Some(third_ref));

        let client = client_at(&third, 4002).unwrap();
        third.enable_entities(client);
        wait_journal(&mut [&mut third], &third_journal, &["ready"]);
        third.client_disconnected(client, Disconnection::Client(0));
        wait_journal(&mut [&mut third], &third_journal, &["lost"]);
        wait_until(&mut [&mut third], |_| database.client_base(account_id).unwrap().is_none());
        assert_eq!(ctx(&mut second, |ctx| ctx.account::<Pilot>(account_id)), None);

    }

    /// A client stays where it is when the entity it is to play is gone, or has a client already.
    #[test]
    fn kept_client() {

        let database = Arc::new(MemoryDatabase::new());
        let account_ids = ["one", "two"].map(|name| database.account_create(name, "", None).unwrap().unwrap().id);
        let (mut app, journal) = start(&database);
        hand_over(&database, &mut app, account_ids[0], 5, 4000);
        wait_journal(&mut [&mut app], &journal, &["pilot one"]);
        hand_over(&database, &mut app, account_ids[1], 6, 4001);
        wait_journal(&mut [&mut app], &journal, &["pilot two"]);

        let room = ctx(&mut app, |ctx| ctx.create_anywhere::<Room>("one".to_string()));
        let first = pilot(&app, account_ids[0]);
        let second = pilot(&app, account_ids[1]);
        call(&mut app, room, Room::ENTER, (first,));
        call(&mut app, room, Room::ENTER, (second,));
        wait_journal(&mut [&mut app], &journal, &["room one", "kept"]);
        assert!(client_at(&app, 4000).is_none() && client_at(&app, 4001).is_some());

        // The first one never comes to the plane.
        app.awaited_clients.values_mut().next().unwrap().since -= LOGIN_WAIT;
        wait_journal(&mut [&mut app], &journal, &["plane lost"]);
        call(&mut app, second, Pilot::BOARD, (EntityRef::NONE,));
        wait_journal(&mut [&mut app], &journal, &["kept"]);

    }

    /// An account logged in to again replaces its client, on the same base then on another one, which
    /// waits for the former. One whose client never comes is told so.
    #[test]
    fn replaced_account() {

        let database = Arc::new(MemoryDatabase::new());
        let account_id = database.account_create("theo", "", None).unwrap().unwrap().id;
        let (mut first, first_journal) = start(&database);
        let (mut second, second_journal) = start(&database);

        hand_over(&database, &mut first, account_id, 5, 4000);
        wait_journal(&mut [&mut first], &first_journal, &["pilot theo"]);
        hand_over(&database, &mut first, account_id, 6, 4001);
        wait_journal(&mut [&mut first], &first_journal, &["replaced", "pilot theo"]);
        assert!(client_at(&first, 4000).is_none() && client_at(&first, 4001).is_some());

        hand_over(&database, &mut second, account_id, 7, 4002);
        second.work();
        assert!(second.hosted.is_empty() && !second.cluster_account_waits.is_empty());
        wait_journal(&mut [&mut second, &mut first], &second_journal, &["pilot theo"]);
        assert_eq!(first_journal.take(), ["replaced"]);
        assert!(first.hosted.is_empty() && client_at(&second, 4002).is_some());

        // Its lease ends, another base has the account meanwhile.
        database.end_lease(second.cluster_base);
        renew(&mut second);
        assert_eq!(database.client_base(account_id).unwrap(), second.cluster_id);
        database.end_lease(second.cluster_base);
        hand_over(&database, &mut first, account_id, 8, 4003);
        wait_journal(&mut [&mut first], &first_journal, &["pilot theo"]);
        renew(&mut second);
        wait_journal(&mut [&mut second], &second_journal, &["replaced"]);
        assert!(second.hosted.is_empty() && client_at(&second, 4002).is_none());

        // Two at once: the last one has it.
        hand_over(&database, &mut first, account_id, 9, 4004);
        hand_over(&database, &mut first, account_id, 10, 4005);
        wait_journal(&mut [&mut first], &first_journal, &["replaced", "pilot theo"]);
        assert!(client_at(&first, 4004).is_none() && client_at(&first, 4005).is_some());
        wait_until(&mut [&mut first], |apps| apps[0].cluster_accounts.get(&account_id) == Some(&1));

    }

    /// An account logged in to again replaces the client of the entity it plays, which is told so, wherever it is, and stays:
    /// the new client can go to it.
    #[test]
    fn replaced_in_plane() {

        let database = Arc::new(MemoryDatabase::new());
        let account_id = database.account_create("theo", "", None).unwrap().unwrap().id;
        let (mut first, first_journal) = start(&database);
        hand_over(&database, &mut first, account_id, 5, 4000);
        wait_journal(&mut [&mut first], &first_journal, &["pilot theo"]);
        let login_key = first.clients.get(client_at(&first, 4000).unwrap().slot).unwrap().session_key;
        let room = ctx(&mut first, |ctx| ctx.create_anywhere::<Room>("one".to_string()));
        let pilot_ref = pilot(&first, account_id);
        call(&mut first, room, Room::ENTER, (pilot_ref,));
        wait_until(&mut [&mut first], |apps| client_at(apps[0], 4000).is_none());
        ask_login(&mut first, login_key, 4001);
        assert!(client_at(&first, 4001).is_some());
        assert_eq!(first_journal.take(), ["room one"]);

        let (mut second, second_journal) = start(&database);
        hand_over(&database, &mut second, account_id, 6, 4002);
        wait_journal(&mut [&mut second, &mut first], &second_journal, &["pilot theo"]);
        assert_eq!(first_journal.take(), ["plane replaced", "plane lost"]);
        assert!(client_at(&first, 4001).is_none() && first.hosted.contains_key(&room.entity_id()));
        assert_eq!(database.client_base(account_id).unwrap(), second.cluster_id);
        assert_eq!(database.client_moved_base(account_id).unwrap(), None);

        // The plane is still there: a client can be moved to it.
        let login_key = second.clients.get(client_at(&second, 4002).unwrap().slot).unwrap().session_key;
        let pilot_ref = pilot(&second, account_id);
        call(&mut first, room, Room::ENTER, (pilot_ref,));
        wait_until(&mut [&mut first, &mut second], |apps| client_at(apps[1], 4002).is_none());
        ask_login(&mut first, login_key, 4003);
        assert!(client_at(&first, 4003).is_some());
        wait_until(&mut [&mut first, &mut second], |apps| apps[1].hosted.is_empty());
        assert_eq!(database.client_moved_base(account_id).unwrap().map(|base| base.id), first.cluster_id);

    }

    /// The entity that a client was moved to is played by the next client logging in to the account on its base, whether the
    /// former is gone, still there, or on its way, until the entity is destroyed.
    #[test]
    fn resumed_plane() {

        let database = Arc::new(MemoryDatabase::new());
        let account_id = database.account_create("theo", "", None).unwrap().unwrap().id;
        let (mut app, journal) = start(&database);
        hand_over(&database, &mut app, account_id, 5, 4000);
        wait_journal(&mut [&mut app], &journal, &["pilot theo"]);
        let login_key = app.clients.get(client_at(&app, 4000).unwrap().slot).unwrap().session_key;
        let room = ctx(&mut app, |ctx| ctx.create_anywhere::<Room>("one".to_string()));
        let pilot_ref = pilot(&app, account_id);
        call(&mut app, room, Room::ENTER, (pilot_ref,));
        wait_until(&mut [&mut app], |apps| client_at(apps[0], 4000).is_none());

        // On its way.
        hand_over(&database, &mut app, account_id, 6, 4001);
        app.work();
        ask_login(&mut app, login_key, 4002);
        assert!(client_at(&app, 4001).is_some() && client_at(&app, 4002).is_none());
        assert_eq!(journal.take(), ["room one", "plane lost"]);

        // Still there.
        hand_over(&database, &mut app, account_id, 7, 4003);
        wait_journal(&mut [&mut app], &journal, &["plane replaced", "plane lost"]);
        assert!(client_at(&app, 4001).is_none());

        // Gone.
        let client = client_at(&app, 4003).unwrap();
        app.client_disconnected(client, Disconnection::Timeout);
        wait_journal(&mut [&mut app], &journal, &["plane lost"]);
        assert_eq!(database.client_moved_base(account_id).unwrap().map(|base| base.id), app.cluster_id);
        hand_over(&database, &mut app, account_id, 8, 4004);
        wait_until(&mut [&mut app], |apps| client_at(apps[0], 4004).is_some());
        assert_eq!(app.cluster_accounts.get(&account_id), Some(&1));
        assert!(journal.take().is_empty());

        // It has a virtual account, then the plane once ready again.
        let client = client_at(&app, 4004).unwrap();
        app.enable_entities(client);
        assert!(journal.take().is_empty());
        assert!(app.clients.get(client.slot).unwrap().player.is_none());
        assert!(!app.hosted.contains_key(&pilot_ref.entity_id()));
        app.enable_entities(client);
        wait_journal(&mut [&mut app], &journal, &["plane ready"]);
        assert!(app.clients.get(client.slot).unwrap().player.is_some());

        // Destroyed with its room.
        call(&mut app, room, Room::CLOSE, ());
        wait_until(&mut [&mut app], |_| database.client_base(account_id).unwrap().is_none());
        hand_over(&database, &mut app, account_id, 9, 4005);
        wait_journal(&mut [&mut app], &journal, &["pilot theo"]);

    }

    // -- What takes long --

    /// The jobs about an account are done in order, the next login reading it after them. One that panics takes its entity with
    /// it, but the account can be logged in to again, on any base.
    #[test]
    fn worked_apart() {

        let database = Arc::new(MemoryDatabase::new());
        let account_id = database.account_create("theo", "", None).unwrap().unwrap().id;
        let (mut first, first_journal) = start(&database);
        let (mut second, second_journal) = start(&database);
        hand_over(&database, &mut first, account_id, 5, 4000);
        wait_journal(&mut [&mut first], &first_journal, &["pilot theo"]);
        let pilot_ref = pilot(&first, account_id);

        for text in ["a", "b"] {
            call(&mut first, pilot_ref, Pilot::WORK, (text.to_string(),));
        }
        wait_until(&mut [&mut first], |_| first_journal.0.lock().unwrap().len() == 4);
        let notes = first_journal.take();
        assert_eq!(notes.iter().filter(|note| note.starts_with("wrote")).collect::<Vec<_>>(), ["wrote a", "wrote b"]);

        call(&mut first, pilot_ref, Pilot::WORK, ("c".to_string(),));
        hand_over(&database, &mut first, account_id, 6, 4001);
        wait_journal(&mut [&mut first], &first_journal, &["replaced", "wrote c", "pilot theo"]);

        call(&mut first, pilot_ref, Pilot::WORK, (String::new(),));
        wait_until(&mut [&mut first], |apps| apps[0].hosted.is_empty());
        assert!(client_at(&first, 4001).is_none());
        hand_over(&database, &mut first, account_id, 7, 4002);
        wait_journal(&mut [&mut first], &first_journal, &["pilot theo"]);
        hand_over(&database, &mut second, account_id, 8, 4003);
        wait_journal(&mut [&mut first, &mut second], &second_journal, &["pilot theo"]);

    }

    /// An app whose ticks are late still reads what its clients send.
    #[test]
    fn late_app() {

        let database = Arc::new(MemoryDatabase::new());
        let (mut app, _) = start(&database);
        app.clock = TickClock::new(Instant::now() - 5 * TICK);
        let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(&[0; 20], app.addr().unwrap()).unwrap();
        thread::sleep(Duration::from_millis(10));

        assert!(app.clock.is_due(Instant::now()));
        app.receive_packets();
        assert_eq!(app.socket.recv().map(|_| ()).unwrap_err().kind(), io::ErrorKind::WouldBlock);

    }

}
