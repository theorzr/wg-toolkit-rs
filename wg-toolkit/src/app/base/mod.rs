//! Base application where clients send all their requests.
//!
//! It also holds the cell part of entities: unlike BigWorld, with no cell app of its
//! own. An entity gets into a space with its cell part, its position and how clients
//! see it. A client whose player entity is in a space has a witness of what it knows of
//! that space: each tick, see [`App::end_tick`], it is told what entered or left its
//! area of interest, where the entities it knows moved, and what changed of them. An
//! app holds any number of spaces, a game in each say, which never see each other, and
//! games scale by running on apps of their own, which their clients are switched to.

pub mod element;
mod event;

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};
use std::num::{NonZero, Wrapping};
use std::io::{self, Read, Write};
use std::borrow::Cow;
use std::sync::Arc;
use std::fmt;

use blowfish::cipher::KeyInit;
use tracing::{debug, info, warn};
use mio::event::Source;
use blowfish::Blowfish;
use rand::rngs::OsRng;
use rand::RngCore;
use mio::Token;
use glam::Vec3;

use crate::db::{BaseId, BasePublication, BaseStatus, Database, PublishAddr, RENEW_PERIOD};
use crate::net::bundle::{Bundle, NextElementReader, ElementReader};
use crate::net::element::{Element, ElementLength, SimpleElement};
use crate::util::io::{WgReadExt, WgWriteExt};
use crate::net::codec::{Codec, SimpleCodec};
use crate::net::socket::PacketSocket;
use crate::net::packet::PacketConfig;
use crate::script::{Script, Value};
use crate::net::proto::Protocol;

use super::entity::{
    self, AnyComponent, AnyEntity, BindError, Component, ComponentKey, ComponentSchema, ComponentState, EncodedCall, Entity,
    EntityComponents, EntityEncoder, EntityEvent, EntityId, EntityKey, EntitySchema, EntitySink, Methods, NrlNodeIds, RawComponent,
    RawEncoder, RawEntity, Registry, RemovedComponent, ScriptType,
};
use super::math::{PackedCreationYawPitchRoll, PackedXyz, PackedYawPitchRoll, calculate_reference_position};
use super::dispatch::{EntityDispatch, ScriptDispatch, MethodCall, MethodDef};
use super::client::element::{ChangedProperties, NrlBody, NrlStream};
use super::outbox::{ClientOutbox, Outbox};
use super::slot::{SlotKey, Slots};
use super::io_invalid_data;
use super::client;

use element::{LoginKey, SessionKey};

pub use event::{
    Event, IoErrorEvent, LoginEvent, DisconnectedEvent, Disconnection, EnableEntitiesEvent, BaseMethodEvent,
    CellMethodEvent, AvatarUpdateEvent, EnteredEvent, ComponentMethodEvent, NrlToCellEvent, BaseCallEvent,
    BaseLostEvent,
};


/// How long a reliable packet waits for its acknowledgment before being sent again. A
/// call of [`App::work`] now and then lets resends go out while no packet comes in.
/// Our choice.
const RESEND_TIMEOUT: Duration = Duration::from_millis(400);
/// How long a reliable packet is sent again before its client is assumed gone. Our
/// choice.
const RESEND_GIVE_UP: Duration = Duration::from_secs(20);

/// How long a client may go unheard before it is assumed gone, see
/// [`Disconnection::Timeout`]. Our choice: a client sends something every few seconds,
/// even idle in its garage.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(60);

/// The first id of the client's own client-only entities: an entity of ours must have a
/// lower one, or the client takes it for one of its own and never sends its base
/// method calls. BigWorld's `FIRST_LOCAL_ENTITY_ID`.
const FIRST_LOCAL_ENTITY_ID: u32 = 0x7F00_0000;

/// The most bytes of a resource each of its fragments carries, see
/// [`App::push_resource`]. Like the captured server's, whose fragments go up to 9.8 KB.
const RESOURCE_FRAGMENT_SIZE: usize = 8192;

/// The id of the [`BaseCall`] element, the bases having elements of their own.
const CLUSTER_CALL_ID: u8 = 0x00;

/// The most bytes the arguments of a call may take, a bundle being sent at once with no
/// flow control. Our choice.
const CLUSTER_CALL_ARGS_MAX_LEN: usize = 1 << 20;

/// How long a base tries to join a database that is busy before it fails. Our choice.
const CLUSTER_JOIN_WAIT: Duration = Duration::from_secs(5);
/// How long after a renewal that failed another one is tried, the lease lasting much longer.
/// Our choice.
const CLUSTER_RENEW_RETRY: Duration = Duration::from_millis(500);

// ========= //
//    APP    //
// ========= //

/// The base application.
///
/// Fully dynamic: driven by a loaded [`Script`] rather than a per-game generated
/// `AnyEntity` sum type -- entities, methods and properties are all resolved by name (or
/// exposed id) against that script model at runtime (see [`ScriptDispatch`]), so this
/// type itself never needs to know about any concrete game's entity types. Schemas
/// registered with [`Self::register_entity`] give typed access on top, see
/// [`super::entity`].
///
/// Clients, entities and spaces are given as keys, [`ClientKey`], [`EntityKey`] and
/// [`SpaceKey`], which go stale once what they name is gone.
#[derive(Debug)]
pub struct App {
    /// The database saying which bases there are, and what each hosts.
    database: Box<dyn Database>,
    /// The scripting model for this app, and its per entity-type dispatch tables
    /// computed from it at construction time.
    dispatch: ScriptDispatch,
    /// The registered entity schemas, see [`Self::register_entity`].
    entity_schemas: Registry,
    /// The registered component schemas, see [`Self::register_component`].
    component_schemas: Registry,
    /// Internal socket for this application.
    socket: PacketSocket,
    /// The channel tracker.
    protocol: Protocol,
    /// Queue of events that are waiting to be returned.
    events: VecDeque<Event>,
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
    /// acknowledged all it sent them, or it gave up, see [`Self::switch_base_app`].
    switched_clients: HashSet<SocketAddr>,
    /// Every entity this app has created.
    entities: Slots<EntityState>,
    /// The key of each entity, by its id.
    entity_keys: HashMap<u32, EntityKey<AnyEntity>>,
    /// The next id for entities, wrapping around, never giving an id in use. Ids stay
    /// below [`Self::entity_ids_end`].
    entities_next_id: Wrapping<u32>,
    /// The end of the ids it gives entities itself: [`FIRST_LOCAL_ENTITY_ID`], those
    /// above being the client's own entities, unless the caller keeps some below it, see
    /// [`Self::reserve_entity_ids`].
    entity_ids_end: u32,
    /// The spaces.
    spaces: Slots<SpaceState>,
    /// The key of each space, by its id.
    space_keys: HashMap<u32, SpaceKey>,
    /// The next id for spaces, never 0, wrapping around as for entities.
    spaces_next_id: Wrapping<u32>,
    /// The ticks ended since it started, see [`Self::end_tick`]: its game time, which
    /// clients get as they log in and count on from the tick syncs.
    game_time: u32,
    /// What it publishes in the database.
    cluster_publication: BasePublication,
    /// Its id in the database, none once its lease ended, until it joins again.
    cluster_id: Option<BaseId>,
    /// How it is doing, which the other bases know once its lease is next renewed.
    cluster_status: BaseStatus,
    /// When its lease is next renewed, and the other bases read.
    cluster_next_renewal: Instant,
    /// The other bases, by their address.
    cluster_peers: HashMap<SocketAddr, ClusterPeer>,
    /// The socket the bases talk on.
    cluster_socket: PacketSocket,
    /// The channels with the other bases.
    cluster_protocol: Protocol,
}

/// How it starts, and the script model its entities follow, with the schemas giving typed access
/// to them.
impl App {

    /// Start an app talking with its clients on this bound socket, its entities following this
    /// script model. It joins the other bases of this database, which it can then call, see
    /// [`Self::call_base`]: one alone may have a [`MemoryDatabase`] of its own.
    ///
    /// The bases talk on the second socket, bound to an address of a network which only they
    /// reach, the loopback say if they are all on one computer. What this one tells the others
    /// has this version, and it fails while bases of another one are alive.
    ///
    /// Whoever sends it clients tells them one of these addresses. It publishes them with
    /// its port where they have none, and one more telling the address it is bound to where none
    /// applies, see [`PublishAddr::complete`].
    ///
    /// The others take it for idle until its status is told, see [`Self::tell_status`], so it
    /// is to be made once ready to host something. Dropped, it leaves the database.
    ///
    /// [`MemoryDatabase`]: crate::db::MemoryDatabase
    pub fn start(
        socket: PacketSocket,
        peer_socket: PacketSocket,
        script: Script,
        mut database: Box<dyn Database>,
        version: u32,
        publish_addrs: Box<[PublishAddr]>,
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

        let start = Instant::now();
        let base = loop {
            match database.join(&publication) {
                Err(e) if e.kind() == io::ErrorKind::ResourceBusy && start.elapsed() < CLUSTER_JOIN_WAIT => {}
                joined => break joined?,
            }
        };

        info!(%base, "Joined the database, reached by the other bases on: {peer_addr}");

        Ok(Self {
            database,
            dispatch: ScriptDispatch::new(script),
            entity_schemas: Registry::default(),
            component_schemas: Registry::default(),
            socket,
            protocol: Protocol::new(),
            events: VecDeque::new(),
            outbox: Outbox::default(),
            bundle: Bundle::new(),
            pending_clients: HashMap::new(),
            clients: Slots::default(),
            client_keys: HashMap::new(),
            switched_clients: HashSet::new(),
            entities: Slots::default(),
            entity_keys: HashMap::new(),
            entities_next_id: Wrapping(OsRng.next_u32()),
            entity_ids_end: FIRST_LOCAL_ENTITY_ID,
            spaces: Slots::default(),
            space_keys: HashMap::new(),
            spaces_next_id: Wrapping(1),
            game_time: 0,
            cluster_publication: publication,
            cluster_id: Some(base),
            cluster_status: BaseStatus::default(),
            cluster_next_renewal: start,
            cluster_peers: HashMap::new(),
            cluster_socket: peer_socket,
            cluster_protocol: Protocol::new(),
        })

    }

    /// The dispatch tables of the script model this app was created with.
    pub fn dispatch(&self) -> &ScriptDispatch {
        &self.dispatch
    }

    /// Get the address this app is bound to.
    pub fn addr(&self) -> io::Result<SocketAddr> {
        self.socket.addr()
    }

    /// Bind a schema to its entity type of the loaded script, checking every member it
    /// declares, see [`super::entity`]. Its entities can then be created, viewed
    /// through it with [`Self::entity`], and their calls decoded with [`Self::decode`].
    pub fn register_entity<T: EntitySchema>(&mut self) -> Result<(), BindError> {
        self.entity_schemas.register::<T>(&self.dispatch)
    }

    /// Bind a component schema to its dynamic component type of the loaded script,
    /// checking every member it declares, see [`super::entity`]. Its components can
    /// then be added to entities, see [`Entity::add_component`], and viewed with
    /// [`Self::component`]. The client must have a class for it, for NRL to number it.
    pub fn register_component<C: ComponentSchema>(&mut self) -> Result<(), BindError> {

        let nrl_type_id = self.dispatch.entity_from_name(C::NAME)
            .and_then(|(type_id, _)| self.dispatch.component_nrl_id(type_id));
        if nrl_type_id.is_none() {
            return Err(BindError {
                schema: C::NAME,
                errors: vec!["no component type the client has a class for".to_string()],
            });
        }

        self.component_schemas.register::<C>(&self.dispatch)

    }

}

/// Its work: what goes with time, then what its clients send, each element handled here, giving
/// the events.
impl App {

    /// Do what the app has to, until an event comes, none once every packet received is read.
    /// To be called now and then anyway, for what goes with time: the packets to send again,
    /// the clients gone quiet, its lease in the database to renew.
    ///
    /// While events are left to give, it gives the next one and does nothing else. Then what
    /// was written to clients is sent, one bundle per client, before more packets are read.
    ///
    /// It reads and sends on the app's sockets without ever blocking, only waiting for the
    /// database when renewing its lease, see [`Database`]. It must be called until it gives
    /// none before waiting on the [`mio::Poll`] the app is registered with, which only tells
    /// of packets coming, not of those left unread.
    pub fn work(&mut self) -> Option<Event> {

        if let Some(event) = self.events.pop_front() {
            return Some(event);
        }

        for (addr, error) in self.outbox.flush_all(&mut self.protocol, &self.socket) {
            self.events.push_back(Event::IoError(IoErrorEvent { error, addr: Some(addr) }));
        }

        if self.cluster_next_renewal <= Instant::now() {
            self.cluster_renew_lease();
            self.cluster_read_peers();
        }

        // Never given up: those of a base gone are forgotten with it.
        for (addr, packet) in self.cluster_protocol.take_resends(RESEND_TIMEOUT, Duration::MAX) {
            if let Err(e) = self.cluster_socket.send(&packet, addr) {
                warn!(%addr, "Failed to send a packet again to another base: {e}");
            }
        }

        self.cluster_receive();
        self.cluster_acknowledge();
        self.time_out_clients();

        loop {

            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }

            // Reliable packets the clients haven't acknowledged yet, likely lost.
            let resends = self.protocol.take_resends(RESEND_TIMEOUT, RESEND_GIVE_UP);
            if !resends.is_empty() {
                debug!("Resending {} unacknowledged packets", resends.len());
            }

            for (addr, packet) in resends {
                if let Err(error) = self.socket.send(&packet, addr) {
                    return Some(Event::IoError(IoErrorEvent { error, addr: Some(addr) }));
                }
            }
            self.switched_clients.retain(|addr| self.protocol.awaits_acknowledgment(*addr));

            let (packet, addr) = match self.socket.recv() {
                Ok(ret) => ret,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return None,
                Err(error) => return Some(Event::IoError(IoErrorEvent { error, addr: None })),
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
                    self.events.push_back(Event::IoError(IoErrorEvent { error, addr: Some(addr) }));
                }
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
                    self.events.push_back(Event::EnableEntities(EnableEntitiesEvent { client }));
                }
                Ok(())
            }
            element::id::DISCONNECT_CLIENT => {
                let disconnect = reader.read_simple::<element::DisconnectClient>()?;
                if let Some(client) = client {
                    self.disconnected(client, Disconnection::Client(disconnect.element.reason));
                }
                Ok(())
            }
            element::id::PING_DATACENTER => self.skip::<element::PingDatacenter>(reader),
            element::id::AVATAR_UPDATE_IMPLICIT => {
                let update = reader.read_simple::<element::AvatarUpdateImplicit>()?.element;
                let (yaw, pitch, roll) = update.direction.unpack(true);
                if let Some(client) = client {
                    self.events.push_back(Event::AvatarUpdate(AvatarUpdateEvent {
                        client, vehicle_id: None, position: update.position, direction: Vec3::new(roll, pitch, yaw),
                    }));
                }
                Ok(())
            }
            element::id::AVATAR_UPDATE_EXPLICIT => {
                let update = reader.read_simple::<element::AvatarUpdateExplicit>()?.element;
                let (yaw, pitch, roll) = update.direction.unpack(true);
                if let Some(client) = client {
                    self.events.push_back(Event::AvatarUpdate(AvatarUpdateEvent {
                        client, vehicle_id: Some(EntityId(update.vehicle_id)), position: update.position, direction: Vec3::new(roll, pitch, yaw),
                    }));
                }
                Ok(())
            }
            element::id::ACK_PHYSICS_CORRECTION => self.skip::<element::AckPhysicsCorrection>(reader),
            element::id::REQUEST_ENTITY_UPDATE => {
                let request = reader.read_simple::<element::RequestEntityUpdate>()?.element;
                if let Some(client) = client {
                    self.request_entity(client, request.entity_id);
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
            element::id::AVATAR_UPDATE_WARD_IMPLICIT => self.skip::<element::AvatarUpdateWardImplicit>(reader),
            element::id::AVATAR_UPDATE_WARD_EXPLICIT => self.skip::<element::AvatarUpdateWardExplicit>(reader),
            element::id::ACK_WARD_PHYSICS_CORRECTION => self.skip::<element::AckWardPhysicsCorrection>(reader),
            element::id::RESTORE_CLIENT_ACK => self.skip::<element::RestoreClientAck>(reader),
            element::id::CLIENT_TO_SERVER_HEARTBEAT => self.skip::<element::ClientToServerHeartbeat>(reader),
            element::id::SEND_TO_CELL => self.skip::<element::SendToCell>(reader),
            id if element::id::BASE_ENTITY_METHOD.contains(id) => self.handle_base_entity_method(client, reader),
            id if element::id::CELL_ENTITY_METHOD.contains(id) => self.handle_cell_entity_method(client, reader),
            id => Err(io_invalid_data(format_args!("unexpected element #{id}"))),
        }

    }

    /// A client sends the login key the login app gave it: the caller is told with an
    /// [`Event::Login`], and the reply waits for its answer, see
    /// [`Self::answer_login_success`].
    fn handle_client_auth(&mut self, addr: SocketAddr, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let auth = reader.read_simple::<LoginKey>()?;
        let request_id = auth.request_id
            .ok_or_else(|| io_invalid_data(format_args!("auth should be a request")))?;

        self.events.push_back(Event::Login(LoginEvent {
            addr,
            login_key: auth.element.login_key,
            attempt_num: auth.element.attempt_num,
        }));

        self.pending_clients.insert(addr, request_id);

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
    /// what the app doesn't decode, see [`NrlToCellEvent`].
    fn handle_nrl_to_cell(&mut self, client: ClientKey, stream: NrlStream) -> io::Result<()> {

        if is_server_tick(&stream) {
            return Ok(());
        }

        match self.component_call(client, &stream)? {
            Some((component, call)) => self.events.push_back(Event::ComponentMethod(ComponentMethodEvent { client, component, call })),
            None => self.events.push_back(Event::NrlToCell(NrlToCellEvent { client, stream })),
        }

        Ok(())

    }

    /// The call of a cell method the given stream makes, and the component of the
    /// client's own it calls, if it is one: a single update of the component's call
    /// node, see [`ComponentState::call_node`]. Its own components are those of its
    /// player entity and of the entities it controls.
    fn component_call(&self, client: ClientKey, stream: &NrlStream) -> io::Result<Option<(ComponentKey<AnyComponent>, MethodCall)>> {

        let [message] = &stream.messages[..] else { return Ok(None) };
        if !matches!(message.body, NrlBody::UpdateNode) {
            return Ok(None);
        }
        let Some(player) = self.clients.get(client.slot).and_then(|state| Some(state.witness.as_ref()?.entity)) else {
            return Ok(None);
        };

        for &entity in self.entity_keys.values() {

            let Some(cell) = self.entities.get(entity.slot).and_then(|state| state.cell.as_ref()) else { continue };
            if entity != player && !cell.is_controlled_by(player) {
                continue;
            }

            for (slot, component) in cell.components.iter() {
                if component.call_node(&self.dispatch)? == message.node_id {
                    let call = component.read_call(&self.dispatch, &stream.rest)?;
                    return Ok(Some((ComponentKey::new(entity, slot), call)));
                }
            }

        }

        Ok(None)

    }

    /// Decode and dispatch an incoming base method call, targeting the client's current
    /// base-player entity (there's only ever one -- the wire call itself carries no
    /// entity id). Decode happens right here, eagerly, dispatched dynamically against
    /// the entity's own type (resolved from `dispatch`, computed from the script model
    /// at construction time) -- not deferred to the caller.
    ///
    /// Propagates (rather than swallows) a genuine decode error from the dynamic method
    /// read: per its doc comment, that means the bundle reader rolled back to before this
    /// element, so returning `Ok(())` here (as if this element had been consumed) would
    /// make the next `poll()` iteration re-read the exact same unconsumed element
    /// forever.
    fn handle_base_entity_method(&mut self, client: Option<ClientKey>, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let Some((client, entity)) = client
            .and_then(|key| Some((key, self.clients.get(key.slot)?.player?))) else {
            return self.skip::<SkippedEntityMethod>(reader);
        };

        let Some(state) = self.entities.get(entity.slot) else {
            return self.skip::<SkippedEntityMethod>(reader);
        };

        let Some(dispatch) = self.dispatch.entity_from_id(state.type_id) else {
            return self.skip::<SkippedEntityMethod>(reader);
        };

        let call = reader.read::<element::BaseEntityMethod, _>(&dispatch.base_methods)?.element.call;
        self.events.push_back(Event::BaseMethod(BaseMethodEvent { client, entity, call }));

        Ok(())

    }

    /// Same as [`Self::handle_base_entity_method`], but for a cell-directed call. Unlike
    /// a base call, a cell call names its target, which is not necessarily the client's
    /// own entity (see [`element::CellMethodTables`]), so the table is resolved from that
    /// target. A client with no entity in a space has no business sending one.
    fn handle_cell_entity_method(&mut self, client: Option<ClientKey>, reader: ElementReader<'_, '_>) -> io::Result<()> {

        let Some((client, cell_entity)) = client
            .and_then(|key| Some((key, self.clients.get(key.slot)?.witness.as_ref()?.entity))) else {
            return self.skip::<SkippedEntityMethod>(reader);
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

        match entity {
            Some(entity) => self.events.push_back(Event::CellMethod(CellMethodEvent { client, entity, call: method.call })),
            None => debug!(addr = %client.addr, "Cell method call on unknown entity {}", method.entity_id),
        }

        Ok(())

    }

    /// Read (and discard) a single already-typed element, without aborting the rest of
    /// the bundle -- used for ids whose framing is known but that this app doesn't act
    /// on yet.
    fn skip<T: Element<()>>(&mut self, reader: ElementReader<'_, '_>) -> io::Result<()> {
        reader.read_simple::<T>()?;
        Ok(())
    }

}

impl Source for App {

    fn register(&mut self, registry: &mio::Registry, token: Token, interests: mio::Interest) -> io::Result<()> {
        self.socket.register(registry, token, interests)?;
        self.cluster_socket.register(registry, token, interests)
    }

    fn reregister(&mut self, registry: &mio::Registry, token: Token, interests: mio::Interest) -> io::Result<()> {
        self.socket.reregister(registry, token, interests)?;
        self.cluster_socket.reregister(registry, token, interests)
    }

    fn deregister(&mut self, registry: &mio::Registry) -> io::Result<()> {
        self.socket.deregister(registry)?;
        self.cluster_socket.deregister(registry)
    }

}

/// Resolves a client-to-cell call's method table from the entity it names, for
/// [`element::CellEntityMethod`].
struct CellTables<'a> {
    /// The app's entities.
    entities: &'a Slots<EntityState>,
    /// The key of each entity, by its id.
    entity_keys: &'a HashMap<u32, EntityKey<AnyEntity>>,
    /// The app's dispatch tables.
    dispatch: &'a ScriptDispatch,
    /// Substituted for a wire entity id of 0, exactly as the real base app does.
    cell_entity: EntityKey<AnyEntity>,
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

// ============= //
//    CLIENTS    //
// ============= //

/// Its clients: their login, the resources they are sent, their switch to another base app, and how
/// they go, their entities with them.
impl App {

    /// Accept the login of the given user, in response to [`Event::Login`], registering
    /// the client (blowfish key included -- everything sent to this client from this
    /// point on, including this very reply, goes out encrypted) and replying with a
    /// freshly generated session key. A client logged in earlier from the same address
    /// is gone, with its entities.
    ///
    /// This returns the new client, if one was actually waiting for this reply, or an
    /// error if the key is no blowfish key.
    pub fn answer_login_success(&mut self, addr: SocketAddr, blowfish_key: Arc<[u8]>) -> io::Result<Option<ClientKey>> {

        let blowfish = Blowfish::new_from_slice(&blowfish_key)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid blowfish key"))?;
        let Some(request_id) = self.pending_clients.remove(&addr) else {
            return Ok(None);
        };

        if let Some(previous) = self.client_keys.remove(&addr) {
            self.remove_client(previous);
        }

        let session_key = OsRng.next_u32();

        let slot = self.clients.insert(ClientState {
            session_key,
            blowfish_key,
            player: None,
            witness: None,
            heard: Instant::now(),
        });
        let key = ClientKey { slot, addr };
        self.client_keys.insert(addr, key);

        self.socket.set_encryption(addr, Arc::new(blowfish));

        self.bundle.clear();
        let _ = self.bundle.element_writer().write_simple_reply(SessionKey { session_key }, request_id);
        self.protocol.off_channel(addr).prepare(&mut self.bundle, false);
        let _ = self.socket.send_bundle(&self.bundle, addr);

        Ok(Some(key))

    }

    /// Tell a client the server's update frequency and its game time, see
    /// [`Self::game_time`], which the real server does right after the login reply.
    /// `unknown` is a field of unknown meaning, see
    /// [`client::element::UpdateFrequencyNotification`].
    pub fn update_frequency(&mut self, client: ClientKey, frequency: u8, unknown: u16) -> io::Result<()> {
        self.send_simple(client, client::element::UpdateFrequencyNotification {
            frequency,
            unknown,
            game_time: self.game_time,
        })
    }

    /// Tell a client where its cell app is, before creating its cell player.
    pub fn set_cell_app_ext_address(&mut self, client: ClientKey, cell_app_addr: SocketAddrV4) -> io::Result<()> {
        self.send_simple(client, client::element::SetCellAppExtAddress(cell_app_addr.into()))
    }

    /// A logged in client's session key, which it logs in again with as its login key
    /// once told to switch base app.
    pub fn session_key(&self, client: ClientKey) -> Option<u32> {
        self.client(client).ok().map(|client| client.session_key)
    }

    /// A logged in client's blowfish key, which its channel keeps once it switches base
    /// app.
    pub fn blowfish_key(&self, client: ClientKey) -> Option<Arc<[u8]>> {
        self.client(client).ok().map(|client| Arc::clone(&client.blowfish_key))
    }

    /// Tell the client to disconnect and reconnect to a (possibly different) base app
    /// address, then forget it, see [`Self::disconnect`]: it comes back, if to this app,
    /// as another client, from another address. The switch is sent again until the
    /// client acknowledges it, see [`Self::switches_unacknowledged`].
    pub fn switch_base_app(&mut self, client: ClientKey, base_addr: SocketAddrV4, reset_entities: bool) -> io::Result<()> {

        self.send_simple(client, client::element::SwitchBaseApp {
            base_addr: base_addr.into(),
            reset_entities,
        })?;

        self.switched_clients.insert(client.addr);
        self.disconnect(client)

    }

    /// Whether a client it switched to another base app may not have its switch yet:
    /// some of what it sent the client waits for its acknowledgment, not given up yet.
    pub fn switches_unacknowledged(&self) -> bool {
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
    pub fn push_resource(&mut self, client: ClientKey, res_id: u16, description: Vec<u8>, data: &[u8]) -> io::Result<()> {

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

    /// Reset all entities known to the given client, optionally keeping its current
    /// base-player entity alive (`keep_player_on_base`). This is the only entity
    /// *removal* mechanism the wire protocol has -- there's no way to remove a single
    /// arbitrary entity, only "reset everything" (see `re-work/doc/ENTITY.md`).
    pub fn reset_entities(&mut self, client: ClientKey, keep_player_on_base: bool) -> io::Result<()> {

        self.send_simple(client, client::element::ResetEntities { keep_player_on_base })?;

        let keep = keep_player_on_base
            .then(|| self.clients.get(client.slot).and_then(|c| c.player))
            .flatten();

        self.remove_entities(|entity, state| state.client == Some(client) && Some(entity) != keep);

        if let Some(keep) = keep {
            self.leave_space(keep);
        }
        if let Some(client) = self.clients.get_mut(client.slot) {
            if !keep_player_on_base {
                client.player = None;
            }
        }

        Ok(())

    }

    /// Forget a client and its entities.
    fn remove_client(&mut self, key: ClientKey) {
        self.clients.remove(key.slot);
        self.outbox.remove(key.addr);
        self.remove_entities(|_, state| state.client == Some(key));
    }

    /// Forget a client, after sending it what waits for it: told to go, kicked say. Its
    /// entities are gone, and no [`Event::Disconnected`] comes for it.
    pub fn disconnect(&mut self, client: ClientKey) -> io::Result<()> {
        self.client(client)?;
        let flushed = self.outbox.flush(client.addr, &mut self.protocol, &self.socket);
        self.forget_client(client);
        flushed
    }

    /// Forget the clients unheard for [`CLIENT_TIMEOUT`], each with an
    /// [`Event::Disconnected`].
    fn time_out_clients(&mut self) {
        let now = Instant::now();
        let gone = self.client_keys.values()
            .copied()
            .filter(|key| self.clients.get(key.slot).is_some_and(|state| now.duration_since(state.heard) >= CLIENT_TIMEOUT))
            .collect::<Vec<_>>();
        for client in gone {
            self.disconnected(client, Disconnection::Timeout);
        }
    }

    /// Forget a client gone, telling it with an [`Event::Disconnected`].
    fn disconnected(&mut self, client: ClientKey, reason: Disconnection) {
        self.forget_client(client);
        self.events.push_back(Event::Disconnected(DisconnectedEvent {
            client,
            reason,
        }));
    }

    /// Forget a client and its entities, and its address if still its.
    fn forget_client(&mut self, key: ClientKey) {
        if self.client_keys.get(&key.addr) == Some(&key) {
            self.client_keys.remove(&key.addr);
        }
        self.remove_client(key);
    }

    /// A logged in client, if not gone.
    fn client(&self, key: ClientKey) -> io::Result<&ClientState> {
        self.clients.get(key.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such client: {}", key.addr)))
    }

    /// The outbox of a logged in client.
    fn out(&mut self, key: ClientKey) -> io::Result<&mut ClientOutbox> {
        self.client(key)?;
        self.outbox.client(key.addr, &mut self.protocol, &self.socket)
    }

    /// Write a simple element to a client's outbox.
    fn send_simple<E: SimpleElement>(&mut self, client: ClientKey, element: E) -> io::Result<()> {
        self.out(client)?.write_simple(element)
    }

}

/// A logged in client of the base app: its address and its place among the app's
/// clients, which no later client at the same address takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClientKey {
    /// Its place among the app's clients.
    slot: SlotKey,
    /// The address the client is at.
    addr: SocketAddr,
}

impl ClientKey {

    /// The address the client is at.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

}

impl fmt::Display for ClientKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.addr, f)
    }
}

/// A logged in client of the base app.
#[derive(Debug)]
struct ClientState {
    /// The session key for this client.
    session_key: u32,
    /// The blowfish key for encryption of this client's packets.
    blowfish_key: Arc<[u8]>,
    /// This client's current base-player entity, if any created yet. There's only ever
    /// one at a time (real BigWorld: `Proxy` holds a single client channel, and a base
    /// method call carries no entity id of its own -- it always targets this one).
    player: Option<EntityKey<AnyEntity>>,
    /// What it knows of the space its cell player is in (e.g. its `Avatar` while in a
    /// battle), which its cell calls go to, see [`App::create_cell_player`].
    witness: Option<Witness>,
    /// When it was last heard from, see [`CLIENT_TIMEOUT`].
    heard: Instant,
}

// ============== //
//    ENTITIES    //
// ============== //

/// The ids of its entities.
impl App {

    /// Keep the entity ids from this one up to the client's own for the caller to give,
    /// see [`Self::create_base_player_with_id`]: the entities the app creates itself get
    /// lower ones.
    pub fn reserve_entity_ids(&mut self, first: EntityId) {
        self.entity_ids_end = first.0.clamp(2, FIRST_LOCAL_ENTITY_ID);
    }

    /// A new unique entity id, below those the caller keeps, see
    /// [`Self::reserve_entity_ids`]: no entity of the app has it, and none gets it until
    /// the ids wrap around. For an entity to create, or something the clients take for
    /// an entity, none being created.
    pub fn new_entity_id(&mut self) -> EntityId {
        loop {
            let id = self.entities_next_id.0 % self.entity_ids_end;
            self.entities_next_id += 1;
            if id != 0 && !self.entity_keys.contains_key(&id) {
                break EntityId(id);
            }
        }
    }

}

/// Its entities and their components, seen through their schemas, and the calls they get decoded.
impl App {

    /// View an entity through its schema. What its client methods and properties give
    /// goes to its client right away, or once in a space, to the clients knowing it at
    /// the end of the tick, see [`Self::end_tick`].
    pub fn entity<T: EntitySchema>(&mut self, key: EntityKey<T>) -> io::Result<Entity<'_, T>> {

        let state = self.entities.get_mut(key.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such entity: {key}")))?;

        let bound = self.entity_schemas.bound(state.type_id)
            .filter(|bound| bound.is::<T>())
            .ok_or_else(|| io_invalid_data(format_args!("entity {key} is not a registered {}", T::NAME)))?;
        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown entity type: {}", state.type_id)))?;

        // In a space, what it gives goes to the clients knowing it, and it may have
        // components. Otherwise, it goes to its own client.
        let (sink, components) = match (&mut state.cell, state.client) {
            (Some(cell), _) => {

                let space = self.spaces.get_mut(cell.space.slot)
                    .ok_or_else(|| io_invalid_data(format_args!("entity {key} is in no space")))?;

                let components = EntityComponents {
                    components: &mut cell.components,
                    nrl_node: &mut cell.nrl_node,
                    nrl_nodes: &mut space.nrl_nodes,
                    registry: &self.component_schemas,
                    script: &self.dispatch,
                };

                (EntitySink::Space(&mut space.events), Some(components))

            }
            (None, Some(client)) => {

                let is_player = self.clients.get(client.slot)
                    .and_then(|c| c.player) == Some(key.any());

                let out = self.outbox.client(client.addr, &mut self.protocol, &self.socket)?;
                
                (EntitySink::Client { out, is_player }, None)
                
            }
            (None, None) => return Err(io_invalid_data(format_args!("entity {key} has no client and is in no space"))),
        };

        Ok(Entity::new(RawEntity {
            slot: key.slot,
            id: key.id,
            properties: &mut state.properties,
            dispatch,
            bound,
            sink,
            components,
        }))

    }

    /// View a component of an entity through its schema, see [`Entity::add_component`].
    pub fn component<C: ComponentSchema>(&mut self, key: ComponentKey<C>) -> io::Result<Component<'_, C>> {

        let state = self.entities.get_mut(key.entity.slot)
            .and_then(|state| state.cell.as_mut())
            .and_then(|cell| cell.components.get_mut(key.slot))
            .ok_or_else(|| io_invalid_data(format_args!("no such component: {key:?}")))?;

        let type_id = state.type_id();
        let bound = self.component_schemas.bound(type_id)
            .filter(|bound| bound.is::<C>())
            .ok_or_else(|| io_invalid_data(format_args!("component {key:?} is not a registered {}", C::NAME)))?;
        let dispatch = self.dispatch.entity_from_id(type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown component type: {type_id}")))?;

        Ok(Component::new(RawComponent {
            entity: key.entity,
            slot: key.slot,
            state,
            dispatch,
            bound,
        }))

    }

    /// Remove a component of an entity, see [`Entity::add_component`]: the clients that
    /// have it remove it at the end of the tick.
    pub fn remove_component<C: ComponentSchema>(&mut self, key: ComponentKey<C>) -> io::Result<()> {

        let cell = self.entities.get_mut(key.entity.slot)
            .and_then(|state| state.cell.as_mut())
            .ok_or_else(|| io_invalid_data(format_args!("no such component: {key:?}")))?;

        let state = cell.components.remove(key.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such component: {key:?}")))?;
        cell.removed_components.push(state.removed(key.slot));

        Ok(())

    }

    /// The key of the entity of this id, if the app has one.
    pub fn entity_key(&self, id: EntityId) -> Option<EntityKey<AnyEntity>> {
        self.entity_keys.get(&id.0).copied()
    }

    /// The key of an entity of any type as one of the given schema, if it is one.
    pub fn cast<T: EntitySchema>(&self, key: EntityKey<AnyEntity>) -> Option<EntityKey<T>> {
        let state = self.entities.get(key.slot)?;
        self.entity_schemas.bound(state.type_id)?
            .is::<T>()
            .then(|| key.cast())
    }

    /// Decode a call a client made to one of an entity's base or cell methods, if the
    /// entity is of the given calls' schema and the method one they declare.
    pub fn decode<M: Methods>(&self, entity: EntityKey<AnyEntity>, call: &MethodCall) -> Option<(EntityKey<M::Schema>, M)> {
        let state = self.entities.get(entity.slot)?;
        let call = self.entity_schemas.bound(state.type_id)?.decode(call)?;
        Some((entity.cast(), call))
    }

    /// Decode a call a client made to one of a component's cell methods, if the
    /// component is of the given calls' schema and the method one they declare.
    pub fn decode_component<M: Methods>(
        &self,
        component: ComponentKey<AnyComponent>,
        call: &MethodCall,
    ) -> Option<(ComponentKey<M::Schema>, M)> {
        let state = self.entities.get(component.entity.slot)?.cell.as_ref()?.components.get(component.slot)?;
        let call = self.component_schemas.bound(state.type_id())?.decode(call)?;
        Some((component.cast(), call))
    }

}

/// The base players: the entity each client owns, in a space or not.
impl App {

    /// Create a new base-player entity of the given schema for a client. This becomes
    /// that client's current base-player entity, replacing any previous one (real
    /// BigWorld only ever has one at a time).
    ///
    /// `entity_data` is of the entity's client-visible data type (see
    /// [`crate::app::dispatch::EntityDispatch::data_ty`]), checked before anything is
    /// sent: a dict of its first property values. A [`Value`] passes unchecked.
    pub fn create_base_player<T: EntitySchema, D: ScriptType>(
        &mut self,
        client: ClientKey,
        entity_data: D,
    ) -> io::Result<EntityKey<T>> {
        let entity_id = self.new_entity_id();
        self.create_base_player_with_id::<T, D>(client, entity_id, entity_data)
    }

    /// Create a new base-player entity of the given schema for a client, as
    /// [`Self::create_base_player`] does, with this id: one of those the caller keeps,
    /// see [`Self::reserve_entity_ids`]. An entity of this id is replaced.
    pub fn create_base_player_with_id<T: EntitySchema, D: ScriptType>(
        &mut self,
        client: ClientKey,
        entity_id: EntityId,
        entity_data: D,
    ) -> io::Result<EntityKey<T>> {

        self.client(client)?;
        let entity_type_id = self.entity_schemas.type_of::<T>()?;
        let entity_data = self.base_player_data::<T, D>(entity_type_id, entity_data)?;

        let dispatch = self.dispatch.entity_from_id(entity_type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown entity type: {entity_type_id}")))?;
        
        self.outbox.client(client.addr, &mut self.protocol, &self.socket)?.write(
            client::element::CreateBasePlayer {
                entity_id: entity_id.0,
                entity_type_id,
                entity_data: Cow::Borrowed(&entity_data),
                entity_components_count: dispatch.static_components_count,
            },
            dispatch,
        )?;

        let key = self.insert_base_player(client, entity_id, entity_type_id, entity_data)?;
        Ok(key.cast())

    }

    /// A base player's data, of its entity's client-visible data type, checked.
    fn base_player_data<T: EntitySchema, D: ScriptType>(&self, entity_type_id: u16, entity_data: D) -> io::Result<Value> {

        let dispatch = self.dispatch.entity_from_id(entity_type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown entity type: {entity_type_id}")))?;
        
        if !D::check(&dispatch.data_ty) {
            return Err(io_invalid_data(format_args!("{} is not the data of a {}", std::any::type_name_of_val(&entity_data), T::NAME)));
        }

        Ok(entity_data.into_value(&dispatch.data_ty))

    }

    /// Track a client's new base player, of these first property values, making it the
    /// client's current one.
    fn insert_base_player(
        &mut self,
        client: ClientKey,
        entity_id: EntityId,
        entity_type_id: u16,
        entity_data: Value,
    ) -> io::Result<EntityKey<AnyEntity>> {

        let dispatch = self.dispatch.entity_from_id(entity_type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown entity type: {entity_type_id}")))?;
        let properties = match entity_data {
            Value::Dict(fields) => fields.into_iter()
                .filter_map(|(name, value)| Some((dispatch.properties.iter().position(|def| def.name == name)?, value)))
                .collect(),
            _ => Vec::new(),
        };

        let key = self.insert_entity(entity_id.0, Some(client), entity_type_id, None);
        self.store_properties(key, properties);

        if let Some(client) = self.clients.get_mut(client.slot) {
            client.player = Some(key);
        }

        Ok(key)

    }

}

/// The calls of entities' client methods other than through their schema: by name, or encoded once
/// for clients of any app.
impl App {

    /// Call a method, resolved by name against the target entity's client-method table,
    /// on the client owning the given entity, selecting it first if needed: for calls a
    /// schema doesn't declare, those replayed from a capture say.
    pub fn call_method<T>(&mut self, entity: EntityKey<T>, method_name: &str, args: Vec<Value>) -> io::Result<()> {

        let state = self.entity_state(entity)?;
        let client = state.client.ok_or_else(|| io_invalid_data(format_args!("entity {entity} has no client")))?;

        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| io_invalid_data(format_args!("no dispatch table for entity: {entity}")))?;

        let exposed_id = dispatch.client_methods.iter()
            .position(|method| &*method.name == method_name)
            .ok_or_else(|| io_invalid_data(format_args!("unknown client method: {method_name}")))?;

        self.write_client_call(entity, client, exposed_id as u16, args)

    }

    /// Write a call of a client method, by exposed id, to the client owning the given
    /// entity, selecting it first if needed.
    fn write_client_call<T>(
        &mut self,
        entity: EntityKey<T>,
        client: ClientKey,
        exposed_id: u16,
        args: Vec<Value>,
    ) -> io::Result<()> {

        let state = self.entity_state(entity)?;
        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| io_invalid_data(format_args!("no dispatch table for entity: {entity}")))?;
        let name = Arc::clone(&dispatch.client_methods[exposed_id as usize].name);

        let is_player = self.client(client)?.player == Some(entity.any());
        let out = self.outbox.client(client.addr, &mut self.protocol, &self.socket)?;
        if is_player {
            out.select_player()?;
        } else {
            out.select_entity(entity.id)?;
        }

        out.write_selected(
            client::element::EntityMethod {
                call: MethodCall::Known { exposed_id, name, args },
            },
            &dispatch.client_methods,
        )

    }

    /// The encoder of an entity type's client calls, for the clients of entities of
    /// that type on other apps, see [`EncodedCall`] and [`Self::call_encoded`].
    pub fn encoder<T: EntitySchema>(&self) -> io::Result<T::Encoder<'_>> {

        let type_id = self.entity_schemas.type_of::<T>()?;
        let bound = self.entity_schemas.bound(type_id)
            .ok_or_else(|| io_invalid_data(format_args!("schema {} is not registered", T::NAME)))?;
        let dispatch = self.dispatch.entity_from_id(type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown entity type: {type_id}")))?;

        Ok(T::Encoder::new(RawEncoder { type_id, dispatch, bound }))

    }

    /// Make a call encoded here or on another app, see [`Self::encoder`], on the client
    /// owning the given entity, selecting it first if needed. The entity must be of the
    /// type the call is for, its arguments being decoded against that type's table.
    pub fn call_encoded<T>(&mut self, entity: EntityKey<T>, call: &EncodedCall) -> io::Result<()> {

        let state = self.entity_state(entity)?;
        let client = state.client.ok_or_else(|| io_invalid_data(format_args!("entity {entity} has no client")))?;
        if state.type_id != call.type_id() {
            return Err(io_invalid_data(format_args!("entity {entity} is not of type {}", call.type_id())));
        }

        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| io_invalid_data(format_args!("no dispatch table for entity: {entity}")))?;
        let def = dispatch.client_methods.get(call.exposed_id() as usize)
            .ok_or_else(|| io_invalid_data(format_args!("no client method of exposed id {}", call.exposed_id())))?;

        let mut read = call.args();
        let args = def.read_args(&mut read)?;
        if !read.is_empty() {
            return Err(io_invalid_data(format_args!("{} bytes left after the arguments of {}", read.len(), def.name)));
        }

        self.write_client_call(entity, client, call.exposed_id(), args)

    }

}

/// The states of its entities, kept until they are removed.
impl App {

    /// An entity, if not gone.
    fn entity_state<T>(&self, key: EntityKey<T>) -> io::Result<&EntityState> {
        self.entities.get(key.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such entity: {key}")))
    }

    /// Track a new entity, of a client or in a space, replacing any of the same id.
    fn insert_entity(&mut self, id: u32, client: Option<ClientKey>, type_id: u16, cell: Option<EntityCell>) -> EntityKey<AnyEntity> {

        if let Some(&previous) = self.entity_keys.get(&id) {
            self.remove_entity(previous);
        }

        let space = cell.as_ref().map(|cell| cell.space);
        let properties = self.dispatch.entity_from_id(type_id).map_or(0, |dispatch| dispatch.properties.len());
        let slot = self.entities.insert(EntityState {
            client,
            type_id,
            properties: vec![None; properties],
            cell,
        });
        let key = EntityKey::new(slot, id);
        self.entity_keys.insert(id, key);

        if let Some(space) = space.and_then(|space| self.spaces.get_mut(space.slot)) {
            space.entities.push(key);
        }

        key

    }

    /// Forget an entity, and its cell part.
    fn remove_entity(&mut self, key: EntityKey<AnyEntity>) {
        self.leave_space(key);
        if self.entities.remove(key.slot).is_some() {
            self.entity_keys.remove(&key.id);
        }
    }

    /// Forget the entities the given predicate selects.
    fn remove_entities(&mut self, mut predicate: impl FnMut(EntityKey<AnyEntity>, &EntityState) -> bool) {

        let entities = &self.entities;
        let removed: Vec<_> = self.entity_keys.values()
            .copied()
            .filter(|&key| entities.get(key.slot).is_some_and(|state| predicate(key, state)))
            .collect();

        for key in removed {
            self.remove_entity(key);
        }

    }

    /// Keep the given property values of an entity, by exposed id.
    fn store_properties<T>(&mut self, key: EntityKey<T>, values: impl IntoIterator<Item = (usize, Value)>) {
        let Some(state) = self.entities.get_mut(key.slot) else { return };
        for (exposed_id, value) in values {
            if let Some(slot) = state.properties.get_mut(exposed_id) {
                *slot = Some(value);
            }
        }
    }

}

/// One entity this app has created.
#[derive(Debug)]
struct EntityState {
    /// The client that owns it, if a base entity.
    client: Option<ClientKey>,
    /// Its wire type id.
    type_id: u16,
    /// Its client-visible property values, by exposed id, when known.
    properties: Vec<Option<Value>>,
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
    /// The entity it rides, a client's player only, see [`App::teleport`].
    vehicle: Option<EntityId>,
    /// Whether it enters areas of interest with an id alias, see [`EntityInit::alias`].
    alias: bool,
    /// The entity whose client is its own, see [`EntityInit::controlled_by`].
    controlled_by: Option<EntityKey<AnyEntity>>,
    /// Which clients of its space know it, see [`EntityInit::visibility`].
    visibility: Visibility,
    /// Its dynamic components.
    components: Slots<ComponentState>,
    /// Its dynamic components removed during the tick.
    removed_components: Vec<RemovedComponent>,
    /// Its NRL node, once it has any.
    nrl_node: Option<u16>,
}

impl EntityCell {

    /// The cell part of an entity just in its space: it hasn't moved yet, and has no
    /// component.
    fn new(space: SpaceKey, position: Vec3, direction: Vec3, alias: bool, controlled_by: Option<EntityKey<AnyEntity>>, visibility: Visibility) -> Self {
        Self { 
            space, 
            position, 
            direction, 
            moved: false,
            vehicle: None,
            alias,
            controlled_by, 
            visibility, 
            components: Slots::default(), 
            removed_components: Vec::new(),
            nrl_node: None,
        }
    }

    /// Whether the given entity controls it, whose client is then its own.
    fn is_controlled_by(&self, entity: EntityKey<AnyEntity>) -> bool {
        self.controlled_by == Some(entity)
    }

    /// Its position and direction relative to the vehicle it rides, BigWorld's
    /// `localPosition_`, as its client is told them: its vehicle's origin, as the
    /// captured server tells it, else where it is.
    fn local_position(&self) -> (Vec3, Vec3) {
        if self.vehicle.is_some() { (Vec3::ZERO, Vec3::ZERO) } else { (self.position, self.direction) }
    }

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

// ============ //
//    SPACES    //
// ============ //

/// Its spaces, and what the clients in them are told of each.
impl App {

    /// Create a space, of a new id.
    pub fn create_space(&mut self) -> SpaceKey {

        let id = loop {
            let id = self.spaces_next_id.0;
            self.spaces_next_id += 1;
            if id != 0 && !self.space_keys.contains_key(&id) {
                break id;
            }
        };

        let slot = self.spaces.insert(SpaceState::default());
        let key = SpaceKey { slot, id };
        self.space_keys.insert(id, key);
        key

    }

    /// Destroy a space: the entities in it without a client are gone, the others only
    /// leave it.
    pub fn destroy_space(&mut self, key: SpaceKey) {

        let Some(space) = self.spaces.get(key.slot) else { return };

        for entity in space.entities.clone() {
            match self.entities.get(entity.slot).and_then(|state| state.client) {
                Some(_) => self.leave_space(entity),
                None => self.remove_entity(entity),
            }
        }

        self.spaces.remove(key.slot);
        self.space_keys.remove(&key.id);

    }

    /// Give a space one of its properties, still raw, see [`client::element::SpaceProperty`]:
    /// clients get it once in the space, in the order given.
    pub fn set_space_property(&mut self, space: SpaceKey, data: Vec<u8>) -> io::Result<()> {
        self.add_space_data(space, SpaceData::Property(data))
    }

    /// Map a geometry (a map, `spaces/08_ruinberg` say) into a space, at the identity
    /// transform: clients get it once in the space, after what was given before.
    pub fn add_space_geometry_mapping(&mut self, space: SpaceKey, entry_id: SocketAddrV4, path: &str) -> io::Result<()> {
        self.add_space_data(space, SpaceData::GeometryMapping {
            entry_id,
            path: path.to_string(),
        })
    }

    /// Keep some data of a space for every client getting into it, and give it to those
    /// already in it.
    fn add_space_data(&mut self, key: SpaceKey, data: SpaceData) -> io::Result<()> {

        let space = self.spaces.get_mut(key.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such space: {key}")))?;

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
impl App {

    /// Get a client's base-player entity into a space, with a cell part: the client gets
    /// its cell player, the space's data and the server's control of its player right
    /// away, then what is in the space from the end of the tick on. Its cell method calls
    /// go to it.
    pub fn create_cell_player<T, D, C>(&mut self, player: EntityKey<T>, space: SpaceKey, init: CellPlayerInit<D, C>) -> io::Result<()>
    where
        D: ScriptType,
        C: ScriptType,
    {

        let state = self.entity_state(player)?;
        let client = state.client.ok_or_else(|| io_invalid_data(format_args!("entity {player} has no client")))?;
        let dispatch = self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown entity type: {}", state.type_id)))?;
        if !D::check(&dispatch.cell_data_ty) || !C::check(&dispatch.cell_components_data_ty) {
            return Err(io_invalid_data(format_args!("not the cell data of entity {player}")));
        }
        let mut cell_data = Vec::new();
        init.data.into_value(&dispatch.cell_data_ty).write(&mut cell_data, &dispatch.cell_data_ty)?;
        cell_data.push(dispatch.static_components_count);
        init.components_data.into_value(&dispatch.cell_components_data_ty).write(&mut cell_data, &dispatch.cell_components_data_ty)?;
        let data = &self.spaces.get(space.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such space: {space}")))?
            .data;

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

        self.leave_space(player.any());
        if let Some(state) = self.entities.get_mut(player.slot) {
            let mut cell = EntityCell::new(space, init.position, init.direction, true, None, Visibility::Interest);
            cell.vehicle = Some(init.vehicle_id).filter(|vehicle| vehicle.0 != 0);
            state.cell = Some(cell);
        }
        if let Some(space) = self.spaces.get_mut(space.slot) {
            space.entities.push(player.any());
        }
        if let Some(client) = self.clients.get_mut(client.slot) {
            client.witness = Some(Witness::new(player.any(), init.packed_xz_scale));
        }

        Ok(())

    }

    /// Create an entity of the given schema in a space, see [`Self::create_entity_dynamic`].
    pub fn create_entity<T: EntitySchema>(&mut self, space: SpaceKey, init: EntityInit) -> io::Result<EntityKey<T>> {
        let type_id = self.entity_schemas.type_of::<T>()?;
        self.create_entity_dynamic(space, type_id, init).map(EntityKey::cast)
    }

    /// Create an entity of the given type in a space, which needs no schema. Its
    /// properties are its first property values: clients get those visible to them as
    /// it enters their area of interest, see [`EntityInit::alias`].
    pub fn create_entity_dynamic(&mut self, space: SpaceKey, type_id: u16, init: EntityInit) -> io::Result<EntityKey<AnyEntity>> {

        if self.dispatch.entity_from_id(type_id).is_none() {
            return Err(io_invalid_data(format_args!("unknown entity type: {type_id}")));
        }
        if self.spaces.get(space.slot).is_none() {
            return Err(io_invalid_data(format_args!("no such space: {space}")));
        }

        let id = match init.id {
            Some(EntityId(id)) => id,
            None => self.new_entity_id().0,
        };

        let cell = EntityCell::new(space, init.position, init.direction, init.alias, init.controlled_by, init.visibility);
        let key = self.insert_entity(id, None, type_id, Some(cell));
        self.store_properties(key, init.properties.values.into_iter().map(|(exposed_id, _, value)| (exposed_id.into(), value)));
        Ok(key)

    }

    /// Destroy an entity: it leaves the area of interest of the clients knowing it.
    pub fn destroy_entity<T>(&mut self, key: EntityKey<T>) {
        self.remove_entity(key.any());
    }

    /// Take an entity out of its space, if in one: it leaves the area of interest of the
    /// clients knowing it, and its own client no longer knows that space.
    pub fn leave_space<T>(&mut self, entity: EntityKey<T>) {

        let Some(state) = self.entities.get_mut(entity.slot) else { return };
        let Some(cell) = state.cell.take() else { return };

        if let Some(space) = self.spaces.get_mut(cell.space.slot) {
            space.entities.retain(|&other| other != entity.any());
        }

        if let Some(client) = state.client.and_then(|client| self.clients.get_mut(client.slot)) {
            if client.witness.as_ref().is_some_and(|witness| witness.entity == entity.any()) {
                client.witness = None;
            }
        }

    }

    /// The space of an entity, if in one.
    pub fn space_of<T>(&self, entity: EntityKey<T>) -> Option<SpaceKey> {
        Some(self.entities.get(entity.slot)?.cell.as_ref()?.space)
    }

    /// Where an entity in a space is, and its direction (roll, pitch and yaw).
    pub fn position<T>(&self, entity: EntityKey<T>) -> Option<(Vec3, Vec3)> {
        let cell = self.entities.get(entity.slot)?.cell.as_ref()?;
        Some((cell.position, cell.direction))
    }

    /// Move an entity in a space, with its direction (roll, pitch and yaw): the clients
    /// knowing it get where it is at the end of the tick.
    pub fn set_position<T>(&mut self, entity: EntityKey<T>, position: Vec3, direction: Vec3) -> io::Result<()> {

        let cell = self.entities.get_mut(entity.slot)
            .and_then(|state| state.cell.as_mut())
            .ok_or_else(|| io_invalid_data(format_args!("entity {entity} is in no space")))?;

        cell.position = position;
        cell.direction = direction;
        cell.moved = true;
        Ok(())

    }

    /// Move a client's player entity at once, as BigWorld's `teleport`, onto the vehicle
    /// of this entity id or off any, with its direction (roll, pitch and yaw): its client
    /// gets a forced position, relative to the vehicle, which it acknowledges, and from
    /// then on its own position relative to it: the vehicle's origin, else where it is.
    pub fn teleport<T>(&mut self, player: EntityKey<T>, vehicle: Option<EntityId>, position: Vec3, direction: Vec3) -> io::Result<()> {

        let state = self.entities.get_mut(player.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such entity: {player}")))?;
        let client = state.client
            .ok_or_else(|| io_invalid_data(format_args!("entity {player} has no client")))?;
        let cell = state.cell.as_mut()
            .ok_or_else(|| io_invalid_data(format_args!("entity {player} is in no space")))?;

        cell.position = position;
        cell.direction = direction;
        cell.vehicle = vehicle;
        cell.moved = true;
        let (position, direction) = cell.local_position();
        let space_id = cell.space.id;

        let out = self.outbox.client(client.addr, &mut self.protocol, &self.socket)?;
        out.write_simple(client::element::ForcedPosition {
            entity_id: player.id,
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
#[derive(Debug, Default)]
struct SpaceState {
    /// Its entities, in the order they got in it, which they enter areas of interest in.
    entities: Vec<EntityKey<AnyEntity>>,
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

/// The first state of an entity created in a space, see [`App::create_entity`].
#[derive(Debug, Clone, Default)]
pub struct EntityInit {
    /// Its id, a new one when none: one from a capture, say.
    pub id: Option<EntityId>,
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
    pub controlled_by: Option<EntityKey<AnyEntity>>,
    /// Which clients of its space know it.
    pub visibility: Visibility,
    /// Its first property values, given in its type's property table.
    pub properties: ChangedProperties,
}

/// The cell part of a client's player entity, see [`App::create_cell_player`].
#[derive(Debug, Clone)]
pub struct CellPlayerInit<D, C> {
    /// The entity the player is on, see [`client::element::CreateCellPlayer`].
    pub vehicle_id: EntityId,
    /// Where the player is.
    pub position: Vec3,
    /// Roll, pitch and yaw.
    pub direction: Vec3,
    /// How its space's packed positions scale `x` and `z`, see
    /// [`client::element::CreateCellPlayer`].
    pub packed_xz_scale: f32,
    /// The player's cell-hosted, client-visible properties, as a dict.
    pub data: D,
    /// Its static components' cell-hosted, client-visible properties, as one dict.
    pub components_data: C,
}

// =============== //
//    WITNESSES    //
// =============== //

/// What each client knows of the space its player entity is in, told at the end of each tick.
impl App {

    /// Set what of its space a client knows, from the next tick on: [`Interest::WholeSpace`]
    /// until then. It must have a cell player, see [`Self::create_cell_player`].
    pub fn set_interest(&mut self, client: ClientKey, interest: Interest) -> io::Result<()> {
        self.witness_mut(client)?.interest = interest;
        Ok(())
    }

    /// Show an entity of its space to a client whose interest is [`Interest::Manual`]: it
    /// enters its area of interest with the next tick, until hidden.
    pub fn show<T>(&mut self, client: ClientKey, entity: EntityKey<T>) -> io::Result<()> {
        self.witness_mut(client)?.shown.insert(entity.any());
        Ok(())
    }

    /// Hide an entity shown to a client, see [`Self::show`]: it leaves its area of
    /// interest with the next tick.
    pub fn hide<T>(&mut self, client: ClientKey, entity: EntityKey<T>) -> io::Result<()> {
        self.witness_mut(client)?.shown.remove(&entity.any());
        Ok(())
    }

    /// The smoothed time a client takes to acknowledge what it is sent, once it
    /// acknowledged something: its way here and back, and until it next sends a packet,
    /// see [`Protocol::round_trip`].
    pub fn round_trip(&self, client: ClientKey) -> Option<Duration> {
        self.protocol.round_trip(client.addr, None)
    }

    /// Its game time: the ticks ended since it started, see [`Self::end_tick`].
    pub fn game_time(&self) -> u32 {
        self.game_time
    }

    /// End a tick: give each client the tick's sync, and tell each in a space what changed
    /// in its area of interest since the last one, in a bundle the tick opens, see
    /// [`Witness`]. The game time then counts it.
    pub fn end_tick(&mut self) {

        let clients: Vec<_> = self.client_keys.values().copied().collect();
        for client in clients {
            if let Err(error) = self.tick_client(client) {
                self.events.push_back(Event::IoError(IoErrorEvent { error, addr: Some(client.addr) }));
            }
        }

        for (_, state) in self.entities.iter_mut() {
            if let Some(cell) = &mut state.cell {
                cell.moved = false;
                cell.removed_components.clear();
                for (_, component) in cell.components.iter_mut() {
                    component.end_tick();
                }
            }
        }

        for (_, space) in self.spaces.iter_mut() {
            space.events.clear();
        }

        self.game_time = self.game_time.wrapping_add(1);

    }

    /// A client asks for an entity that entered its area of interest: it was created on
    /// it already, with its entering, as the captured server does, see
    /// [`Witness::write_created`].
    fn request_entity(&mut self, client: ClientKey, entity_id: u32) {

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
            .write_simple(client::element::TickSync { tick: self.game_time as u8 })?;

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
    /// [`Witness::write_tick`]: the caller is told of the entities created on it, each
    /// with an [`Event::Entered`].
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

        for entity in created {
            self.events.push_back(Event::Entered(EnteredEvent { client, entity }));
        }

        result

    }

    /// What a client knows of its space, if it has a cell player.
    fn witness_mut(&mut self, key: ClientKey) -> io::Result<&mut Witness> {
        self.clients.get_mut(key.slot)
            .ok_or_else(|| io_invalid_data(format_args!("no such client: {}", key.addr)))?
            .witness.as_mut()
            .ok_or_else(|| io_invalid_data(format_args!("client {} has no cell player", key.addr)))
    }

}

/// What of its space a client knows, see [`App::set_interest`]: which entities are in its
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
    /// The entities shown to it, see [`App::show`]: those an enemy spotted, say.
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
    entity: EntityKey<AnyEntity>,
    /// The entities in its area of interest, in the order they entered it.
    known: Vec<WitnessEntity>,
    /// Which id aliases are taken.
    aliases: Vec<bool>,
    /// What of its space it knows.
    interest: Interest,
    /// The entities shown to it, see [`App::show`].
    shown: HashSet<EntityKey<AnyEntity>>,
    /// The entities whose NRL node it has, with their components it has.
    nrl: HashMap<EntityKey<AnyEntity>, Vec<SlotKey>>,
    /// How its space's packed positions scale `x` and `z`, see
    /// [`client::element::CreateCellPlayer`] and [`Self::write_positions`].
    packed_xz_scale: f32,
}

/// An entity in the area of interest of a witness.
#[derive(Debug)]
struct WitnessEntity {
    /// The entity.
    entity: EntityKey<AnyEntity>,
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
    fn get(&self, key: EntityKey<AnyEntity>) -> Option<(&'a EntityState, &'a EntityCell)> {
        let state = self.entities.get(key.slot)?;
        Some((state, state.cell.as_ref()?))
    }

    /// The tables of an entity's type.
    fn dispatch(&self, state: &EntityState) -> io::Result<&'a EntityDispatch> {
        self.dispatch.entity_from_id(state.type_id)
            .ok_or_else(|| io_invalid_data(format_args!("unknown entity type: {}", state.type_id)))
    }

}

impl Witness {

    /// What the client of this player entity knows of the space it just got in: its
    /// interest is the whole space, and it knows no entity yet.
    fn new(entity: EntityKey<AnyEntity>, packed_xz_scale: f32) -> Self {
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
    fn sees(&self, from: Vec3, key: EntityKey<AnyEntity>, cell: &EntityCell, known: bool) -> bool {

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
    fn write_tick(&mut self, out: &mut ClientOutbox, view: &TickView, created: &mut Vec<EntityKey<AnyEntity>>) -> io::Result<()> {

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

            let alias = match cell.alias {
                true => Some(self.take_alias().ok_or_else(|| io_invalid_data(format_args!("no alias left for {key}")))?),
                false => None,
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
    fn write_created(&mut self, out: &mut ClientOutbox, view: &TickView, created: &mut Vec<EntityKey<AnyEntity>>) -> io::Result<()> {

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
    fn write_events(&self, out: &mut ClientOutbox, view: &TickView, created: &[EntityKey<AnyEntity>]) -> io::Result<()> {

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

            let Some((_, cell)) = view.get(entity) else { continue };
            let Some(entity_node) = cell.nrl_node else { continue };
            let own = entity == self.entity || cell.is_controlled_by(self.entity);

            if let Some(slots) = self.nrl.get_mut(&entity) {
                for removed in &cell.removed_components {
                    if let Some(index) = slots.iter().position(|&slot| slot == removed.slot) {
                        slots.swap_remove(index);
                        removed.write(out)?;
                    }
                }
            }

            for (slot, component) in cell.components.iter() {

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

/// The id alias of an entity entering an area of interest without one.
const NO_ALIAS: u8 = 255;

/// What entity creations carry before their position, always this in captures, see
/// [`client::element::CreateEntity::resource_name`].
const RESOURCE_NAME: &str = "bw.default";

// ============= //
//    CLUSTER    //
// ============= //

/// Another base of the cluster, one this app talks with over its peer socket.
///
/// Two bases talk over a reliable channel, whose index is the greater of their ids: one that
/// joins again, or another one started at the same address, has a greater id than all before,
/// so that nothing left of an older channel is taken for the new one's.
///
/// Nothing is encrypted nor checked but the address and the index: no one else is to reach that
/// network.
///
/// ```text
///   base 3 ◀── channel 5 ──▶ base 5
///     ▲                        ▲
///     └── channel 7 ──▶ base 7 ┘ channel 7
/// ```
///
/// What was sent on a channel is sent again until acknowledged, as long as the database says
/// that the other base is alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClusterPeer {
    /// Its id.
    base: BaseId,
    /// The index of the channel with it.
    channel: NonZero<u32>,
}

/// A call of an entity hosted by another base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseCall {
    /// The name of the entity in the cluster.
    pub entity: String,
    /// The number of the method called, in its type.
    pub method_id: u16,
    /// Its arguments, encoded.
    pub args: Vec<u8>,
}

/// The cluster it is in: its lease in the database, renewed as it works, and the calls between its
/// bases.
impl App {

    /// The addresses clients are told to reach it at, as it published them.
    pub fn publish_addrs(&self) -> &[PublishAddr] {
        &self.cluster_publication.publish_addrs
    }

    /// The database of its cluster, telling which bases there are, and what each hosts. Its
    /// own lease is renewed as it works, see [`Self::work`].
    pub fn database(&mut self) -> &mut dyn Database {
        &mut *self.database
    }

    /// Tell the other bases of its cluster how it is doing, which they know within
    /// [`RENEW_PERIOD`].
    ///
    /// [`RENEW_PERIOD`]: crate::db::RENEW_PERIOD
    pub fn tell_status(&mut self, status: BaseStatus) {
        self.cluster_status = status;
    }

    /// Call an entity of another base of its cluster, which gets an [`Event::BaseCall`].
    ///
    /// The calls of a base arrive in order, each at most once: those it hadn't received are
    /// lost with it, see [`Event::BaseLost`]. It never blocks, and fails if the base isn't
    /// known, or if the call is too large.
    pub fn call_base(&mut self, base: BaseId, call: BaseCall) -> io::Result<()> {

        if call.args.len() > CLUSTER_CALL_ARGS_MAX_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the arguments take {} bytes, more than {CLUSTER_CALL_ARGS_MAX_LEN}", call.args.len()),
            ));
        }

        let Some((&addr, peer)) = self.cluster_peers.iter().find(|(_, peer)| peer.base == base) else {
            return Err(io::Error::new(io::ErrorKind::NotConnected, format!("the base {base} isn't known")));
        };

        self.bundle.clear();
        self.bundle.element_writer().write_simple(call)?;
        self.cluster_protocol.channel(addr, Some(peer.channel)).prepare(&mut self.bundle, true);
        self.cluster_socket.send_bundle(&self.bundle, addr).map(|_| ())

    }

    /// Renew the lease, or join again if it ended.
    fn cluster_renew_lease(&mut self) {

        self.cluster_next_renewal = Instant::now() + RENEW_PERIOD;

        let Some(base) = self.cluster_id else {
            self.cluster_join_again();
            return;
        };

        match self.database.renew(base, &self.cluster_status) {
            Ok(true) => {}
            Ok(false) => {
                warn!(%base, "Lost the lease in the database: it wasn't renewed in time");
                self.cluster_id = None;
                self.cluster_join_again();
            }
            Err(e) => {
                warn!(%base, "Failed to renew the lease in the database: {e}");
                self.cluster_next_renewal = Instant::now() + CLUSTER_RENEW_RETRY;
            }
        }

    }

    /// Join as another base, its lease renewed at once for the others to know its status: it
    /// may be draining.
    fn cluster_join_again(&mut self) {
        match self.database.join(&self.cluster_publication) {
            Ok(base) => {
                info!(%base, "Joined the database again");
                self.cluster_id = Some(base);
                if let Err(e) = self.database.renew(base, &self.cluster_status) {
                    warn!(%base, "Failed to tell the database the status: {e}");
                    self.cluster_next_renewal = Instant::now() + CLUSTER_RENEW_RETRY;
                }
            }
            Err(e) => {
                warn!("Failed to join the database again: {e}");
                self.cluster_next_renewal = Instant::now() + CLUSTER_RENEW_RETRY;
            }
        }
    }

    /// Read the other bases, if this one is in the database: the channels with those gone are
    /// closed, each with an [`Event::BaseLost`].
    ///
    /// One at the same address as another, or as this one, is what ran there before, its
    /// lease not ended yet: the last to join is the one there.
    fn cluster_read_peers(&mut self) {

        let Some(own) = self.cluster_id else { return };
        let bases = match self.database.bases() {
            Ok(bases) => bases,
            Err(e) => {
                warn!(base = %own, "Failed to read the other bases: {e}");
                return;
            }
        };

        // They are by id, the last one at an address replacing those before.
        let peers = bases.iter()
            .filter(|other| other.id != own && other.peer_addr != self.cluster_publication.peer_addr)
            .map(|other| {
                let channel = NonZero::new(other.id.max(own).0).unwrap_or(NonZero::<u32>::MIN);
                (SocketAddr::V4(other.peer_addr), ClusterPeer { base: other.id, channel })
            })
            .collect::<HashMap<_, _>>();

        for (addr, peer) in &self.cluster_peers {
            if peers.get(addr) != Some(peer) {
                self.cluster_protocol.forget(*addr);
                self.events.push_back(Event::BaseLost(BaseLostEvent { base: peer.base }));
            }
        }

        self.cluster_peers = peers;

    }

    /// Read every packet the other bases sent.
    ///
    /// That of a base unknown yet is ignored: it joined since the bases were last read, and
    /// sends it again until this one knows it.
    fn cluster_receive(&mut self) {
        loop {

            let (packet, addr) = match self.cluster_socket.recv() {
                Ok(received) => received,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(error) => {
                    self.events.push_back(Event::IoError(IoErrorEvent { error, addr: None }));
                    return;
                }
            };

            let mut config = PacketConfig::new();
            let channel = packet.read_config(&mut config).ok()
                .and_then(|()| config.indexed_channel())
                .map(|(index, _)| index);

            let peer = self.cluster_peers.get(&addr)
                .copied()
                .filter(|peer| channel == Some(peer.channel));
            let Some(peer) = peer else {
                debug!(%addr, "Ignored a packet: from a base unknown yet, or no longer there");
                continue;
            };

            let Ok(mut channel) = self.cluster_protocol.accept(packet, addr) else { continue };
            for bundle in channel.pop_bundles() {
                if let Err(error) = self.cluster_read_bundle(peer.base, &bundle) {
                    self.events.push_back(Event::IoError(IoErrorEvent { error, addr: Some(addr) }));
                }
            }

        }
    }

    /// Read what a base sent in this bundle, each call giving an [`Event::BaseCall`].
    fn cluster_read_bundle(&mut self, base: BaseId, bundle: &Bundle) -> io::Result<()> {

        let mut reader = bundle.element_reader();
        while let Some(reader) = reader.next() {
            match reader {
                NextElementReader::Element(element) if element.id() == CLUSTER_CALL_ID => {
                    let call = element.read_simple::<BaseCall>()?.element;
                    self.events.push_back(Event::BaseCall(BaseCallEvent { base, call }));
                }
                NextElementReader::Element(element) => {
                    return Err(io_invalid_data(format_args!("unexpected element #{} from the base {base}", element.id())));
                }
                NextElementReader::Reply(reply) => {
                    return Err(io_invalid_data(format_args!("unexpected reply #{} from the base {base}", reply.request_id())));
                }
            }
        }

        Ok(())

    }

    /// Acknowledge what the other bases sent, on its own: nothing else may go to them to carry
    /// it.
    fn cluster_acknowledge(&mut self) {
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

}

impl Drop for App {
    /// It leaves the database, if in it.
    fn drop(&mut self) {
        if let Some(base) = self.cluster_id {
            match self.database.leave(base) {
                Ok(()) => info!(%base, "Left the database"),
                Err(e) => warn!(%base, "Failed to leave the database: {e}"),
            }
        }
    }
}

impl SimpleCodec for BaseCall {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_string_variable(&self.entity)?;
        write.write_u16(self.method_id)?;
        write.write_blob(&self.args)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        Ok(Self {
            entity: read.read_string_variable()?,
            method_id: read.read_u16()?,
            args: read.read_blob_to_end()?,
        })
    }

}

impl SimpleElement for BaseCall {
    const ID: u8 = CLUSTER_CALL_ID;
    const LEN: ElementLength = ElementLength::Variable32;
}


#[cfg(test)]
mod tests {

    use std::net::Ipv4Addr;
    use std::thread;

    use crate::db::MemoryDatabase;

    use super::*;

    /// How long a test waits for something to happen.
    const SETTLE: Duration = Duration::from_secs(5);

    /// An entity of this space, this far from its origin along X.
    fn cell_at(space: SpaceKey, x: f32) -> EntityCell {
        EntityCell::new(space, Vec3::new(x, 5.0, 0.0), Vec3::ZERO, true, None, Visibility::Interest)
    }

    #[test]
    fn interest_keeps_entities_until_past_the_leave_radius_and_shows_others() {

        let mut slots = Slots::default();
        let space = SpaceKey { slot: slots.insert(()), id: 1 };
        let key = EntityKey::new(slots.insert(()), 2);
        let player = EntityKey::new(slots.insert(()), 3);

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

    // -- Cluster --

    /// A base app in the cluster of this database, the others reaching it at this port.
    fn start(database: &MemoryDatabase, port: u16) -> App {
        try_start(database, SocketAddr::from((Ipv4Addr::LOCALHOST, port)), 1).unwrap()
    }

    /// Same as [`start`], at this address and of this version, or why it can't.
    fn try_start(database: &MemoryDatabase, peer_addr: SocketAddr, version: u32) -> io::Result<App> {
        let socket = PacketSocket::bind("127.0.0.1:0").unwrap();
        let peer_socket = PacketSocket::bind(peer_addr).unwrap();
        App::start(socket, peer_socket, Script::default(), Box::new(database.clone()), version, Box::new([]))
    }

    /// The port the others reach an app at.
    fn port(app: &App) -> u16 {
        app.cluster_publication.peer_addr.port()
    }

    /// The id of the app at this port, the last to have joined.
    fn base_at(database: &MemoryDatabase, port: u16) -> BaseId {
        database.clone().bases().unwrap().iter()
            .rfind(|base| base.peer_addr.port() == port)
            .unwrap()
            .id
    }

    /// A call of this number, with this many bytes.
    fn call(method_id: u16, len: usize) -> BaseCall {
        BaseCall { entity: "random_queue".to_string(), method_id, args: vec![method_id as u8; len] }
    }

    /// Run these apps until the last gives an event.
    fn next_event(others: &mut [&mut App], app: &mut App) -> Event {
        let start = Instant::now();
        loop {
            for other in others.iter_mut() {
                assert!(other.work().is_none());
            }
            if let Some(event) = app.work() {
                return event;
            }
            assert!(start.elapsed() < SETTLE, "no event");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Run this app until it knows this many other bases.
    fn know(app: &mut App, others: usize) {
        let start = Instant::now();
        while app.cluster_peers.len() != others {
            app.cluster_next_renewal = Instant::now();
            let _ = app.work();
            assert!(start.elapsed() < SETTLE, "no such number of bases");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Calls arrive in order, large ones too, from a base the other doesn't know at first, and
    /// nothing waits for an acknowledgment then.
    #[test]
    fn calls() {

        let database = MemoryDatabase::new();
        let mut first = start(&database, 0);
        know(&mut first, 0);
        let mut second = start(&database, 0);
        know(&mut second, 1);

        let first_base = base_at(&database, port(&first));
        let second_base = base_at(&database, port(&second));
        let calls = [call(1, 0), call(2, 600_000), call(3, 10)];
        for call in &calls {
            second.call_base(first_base, call.clone()).unwrap();
        }

        for call in &calls {
            let Event::BaseCall(event) = next_event(&mut [&mut second], &mut first) else { panic!("not a call") };
            assert_eq!(event.base, second_base);
            assert!(event.call == *call);
        }

        first.call_base(second_base, call(4, 1)).unwrap();
        assert!(matches!(next_event(&mut [&mut first], &mut second), Event::BaseCall(event) if event.call.method_id == 4));

        let start = Instant::now();
        while first.cluster_protocol.awaits_acknowledgment(second.cluster_socket.addr().unwrap()) ||
            second.cluster_protocol.awaits_acknowledgment(first.cluster_socket.addr().unwrap()) {
            assert!(first.work().is_none() && second.work().is_none());
            assert!(start.elapsed() < SETTLE, "never acknowledged");
        }

    }

    /// A call too large, or of a base that isn't there, is refused.
    #[test]
    fn refused_calls() {
        let database = MemoryDatabase::new();
        let mut first = start(&database, 0);
        let second = start(&database, 0);
        know(&mut first, 1);
        let base = base_at(&database, port(&second));
        assert!(first.call_base(base, call(1, CLUSTER_CALL_ARGS_MAX_LEN + 1)).is_err());
        assert!(first.call_base(BaseId(1000), call(1, 1)).is_err());
    }

    /// The status told is that of the next renewal, and of the base joining again once its
    /// lease ended.
    #[test]
    fn told_status() {

        let mut database = MemoryDatabase::new();
        let mut app = start(&database, 0);
        let base = base_at(&database, port(&app));
        assert_eq!(database.bases().unwrap()[0].status, BaseStatus::default());

        let status = BaseStatus { players: 2, draining: true, ..BaseStatus::default() };
        app.tell_status(status);
        app.cluster_next_renewal = Instant::now();
        assert!(app.work().is_none());
        assert_eq!(database.bases().unwrap()[0].status, status);

        database.leave(base).unwrap();
        app.cluster_next_renewal = Instant::now();
        assert!(app.work().is_none());
        let bases = database.bases().unwrap();
        assert_ne!(bases[0].id, base);
        assert_eq!(bases[0].status, status);

        drop(app);
        assert_eq!(database.bases().unwrap(), []);

    }

    /// A base publishes complete addresses, the same as it joins again.
    #[test]
    fn published_addrs() {

        let mut database = MemoryDatabase::new();
        let mut app = start(&database, 0);

        let port = app.socket.addr().unwrap().port();
        let addrs = [format!("0.0.0.0/0=127.0.0.1:{port}").parse().unwrap()];
        assert_eq!(app.publish_addrs(), addrs);
        assert_eq!(*database.bases().unwrap()[0].publish_addrs, addrs);

        let base = base_at(&database, self::port(&app));
        database.leave(base).unwrap();
        app.cluster_next_renewal = Instant::now();
        assert!(app.work().is_none());
        assert_eq!(*database.bases().unwrap()[0].publish_addrs, addrs);

    }

    /// The other bases are known each once, without what ran before at an address, and one of
    /// another version, or bound to every address, doesn't start.
    #[test]
    fn known_peers() {

        let database = MemoryDatabase::new();
        let mut first = start(&database, 0);
        let second = start(&database, 0);
        let replacing = database.clone().join(&second.cluster_publication).unwrap();
        database.clone().join(&first.cluster_publication).unwrap();
        know(&mut first, 1);
        assert!(first.cluster_peers.values().all(|peer| peer.base == replacing));

        assert!(try_start(&database, "127.0.0.1:0".parse().unwrap(), 2).is_err());
        assert!(try_start(&database, "0.0.0.0:0".parse().unwrap(), 1).is_err());

    }

    /// A base stopped is lost, and one started again at its address is another, whose calls
    /// aren't mistaken for the former's.
    #[test]
    fn restarted_base() {

        let database = MemoryDatabase::new();
        let mut first = start(&database, 0);
        let mut second = start(&database, 0);
        let first_base = base_at(&database, port(&first));
        let second_port = port(&second);
        let second_base = base_at(&database, second_port);
        know(&mut second, 1);

        for method_id in 0..3 {
            second.call_base(first_base, call(method_id, 1)).unwrap();
            assert!(matches!(next_event(&mut [&mut second], &mut first), Event::BaseCall(_)));
        }

        drop(second);
        let mut third = start(&database, second_port);
        let third_base = base_at(&database, second_port);
        assert_ne!(third_base, second_base);
        know(&mut third, 1);
        third.call_base(first_base, call(9, 1)).unwrap();

        assert!(matches!(next_event(&mut [&mut third], &mut first), Event::BaseLost(event) if event.base == second_base));
        let Event::BaseCall(event) = next_event(&mut [&mut third], &mut first) else { panic!("not a call") };
        assert_eq!((event.base, event.call.method_id), (third_base, 9));

    }

}
