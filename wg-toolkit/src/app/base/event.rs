//! What happens in a base app, given by its work, see [`Event`].

use std::net::{SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::io;

use glam::Vec3;

use crate::app::entity::{AnyComponent, AnyEntity, ComponentKey, EntityId, EntityKey};
use crate::app::client::element::NrlStream;
use crate::app::dispatch::MethodCall;
use crate::db::{AccountId, BaseId};

use super::ClientKey;


/// An event that happened in the base app.
#[derive(Debug)]
pub enum Event {
    /// An IO error happened, maybe of a client.
    IoError(IoErrorEvent),
    /// A client logs in with the key the login app gave it.
    Login(LoginEvent),
    /// A logged in client is ready for entities.
    EnableEntities(EnableEntitiesEvent),
    /// A client called a method of its base player entity.
    BaseMethod(BaseMethodEvent),
    /// A client called a cell method.
    CellMethod(CellMethodEvent),
    /// A client reports where its player entity is.
    AvatarUpdate(AvatarUpdateEvent),
    /// An entity was created on a client.
    Entered(EnteredEvent),
    /// A client called a cell method of one of its own components.
    ComponentMethod(ComponentMethodEvent),
    /// A client sent its NRL tree something besides its clock that the app doesn't
    /// decode, see [`NrlToCellEvent`].
    NrlToCell(NrlToCellEvent),
    /// A logged in client is gone.
    Disconnected(DisconnectedEvent),
    /// This base now hosts a global.
    GlobalHosted(GlobalHostedEvent),
    /// A base of the cluster, maybe this one, called a global hosted here.
    GlobalCall(GlobalCallEvent),
    /// A global hosted here is now on another base.
    GlobalMoved(GlobalMovedEvent),
    /// A global that this base called, followed or hosted is lost, or over.
    GlobalLost(GlobalLostEvent),
    /// A base of the cluster, maybe this one, called an account whose client is here.
    AccountCall(AccountCallEvent),
    /// An account hosted here is no longer in use on another base.
    AccountHosted(AccountHostedEvent),
    /// Another base now has an account hosted here.
    AccountReplaced(AccountReplacedEvent),
    /// Another base, maybe this one, moves a client of its own here, which is to log in.
    ClientHosted(ClientHostedEvent),
    /// Another base answered the move of a client.
    ClientMoved(ClientMovedEvent),
    /// Another base that this one talked with is gone, or can no longer be talked with.
    BaseLost(BaseLostEvent),
    /// The lease of this base ended, with all it hosted: the others took it for dead.
    LeaseLost,
}

/// Some IO error happened internally and optionally related to a client.
#[derive(Debug)]
pub struct IoErrorEvent {
    /// The IO error.
    pub error: io::Error,
    /// An optional client address related to the error.
    pub addr: Option<SocketAddr>,
}

/// A client is trying to connect.
#[derive(Debug)]
pub struct LoginEvent {
    /// The address the client logs in from.
    pub addr: SocketAddr,
    /// The key the login app gave the client, with this app's address.
    pub login_key: u32,
    /// Which attempt of the client's this is.
    pub attempt_num: u8,
}

/// A logged in client is gone, forgotten with its entities: its key is stale.
#[derive(Debug)]
pub struct DisconnectedEvent {
    /// The client gone, its key stale.
    pub client: ClientKey,
    /// Why it is gone.
    pub reason: Disconnection,
}

/// Why a client is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disconnection {
    /// It said so, with its reason, logging off or quitting the game.
    Client(u8),
    /// It wasn't heard from for a minute.
    Timeout,
}

/// A logged in client is ready for entities: the server may now create its player. The
/// client sends this once its logon is complete, and anything sent to it before is not
/// handled as it would be: a player created earlier is never read.
#[derive(Debug)]
pub struct EnableEntitiesEvent {
    /// The client ready.
    pub client: ClientKey,
}

/// A client called a method on its current base-player entity.
#[derive(Debug)]
pub struct BaseMethodEvent {
    /// The client calling.
    pub client: ClientKey,
    /// Its base player entity, which the call is for.
    pub entity: EntityKey<AnyEntity>,
    /// The decoded call, resolved dynamically against the entity's own base-method
    /// table, see [`App::decode`] to decode it further.
    ///
    /// [`App::decode`]: super::App::decode
    pub call: MethodCall,
}

/// A client called a cell method, on its own cell entity or on another one it targets.
#[derive(Debug)]
pub struct CellMethodEvent {
    /// The client calling.
    pub client: ClientKey,
    /// The target entity, with the wire's `0` already resolved to the client's own.
    pub entity: EntityKey<AnyEntity>,
    /// The decoded call, resolved dynamically against the entity's own cell-method
    /// table, see [`App::decode`] to decode it further.
    ///
    /// [`App::decode`]: super::App::decode
    pub call: MethodCall,
}

/// A client reports where its player entity is, see
/// [`element::AvatarUpdateImplicit`] and [`element::AvatarUpdateExplicit`].
///
/// [`element::AvatarUpdateImplicit`]: super::element::AvatarUpdateImplicit
/// [`element::AvatarUpdateExplicit`]: super::element::AvatarUpdateExplicit
#[derive(Debug)]
pub struct AvatarUpdateEvent {
    /// The client reporting.
    pub client: ClientKey,
    /// The vehicle it says it is on, when explicit.
    pub vehicle_id: Option<EntityId>,
    /// Where it says its player entity is.
    pub position: Vec3,
    /// Roll, pitch and yaw.
    pub direction: Vec3,
}

/// An entity in its space was created on a client, which from now on gets what it gives:
/// its properties set after its creation, say.
#[derive(Debug)]
pub struct EnteredEvent {
    /// The client the entity was created on.
    pub client: ClientKey,
    /// The entity created.
    pub entity: EntityKey<AnyEntity>,
}

/// A client called a cell method of one of its own components, those of its player
/// entity and of the entities it controls, over NRL.
#[derive(Debug)]
pub struct ComponentMethodEvent {
    /// The client calling.
    pub client: ClientKey,
    /// The component called, of its player entity or of an entity it controls.
    pub component: ComponentKey<AnyComponent>,
    /// The decoded call, resolved dynamically against the component's own cell-method
    /// table, see [`App::decode_component`] to decode it further.
    ///
    /// [`App::decode_component`]: super::App::decode_component
    pub call: MethodCall,
}

/// A client sent its NRL tree messages besides its clock that the app doesn't decode,
/// neither the call of a component's cell method. They are framed only, see
/// [`element::NrlMsgToCell`].
///
/// [`element::NrlMsgToCell`]: super::element::NrlMsgToCell
#[derive(Debug)]
pub struct NrlToCellEvent {
    /// The client sending.
    pub client: ClientKey,
    /// The messages it sent, framed only.
    pub stream: NrlStream,
}

/// This base now hosts a global: a call starts it, or another base moved it here. The calls to
/// it come after.
#[derive(Debug)]
pub struct GlobalHostedEvent {
    /// Its name.
    pub name: String,
    /// What it was moved with, see [`App::move_global`], none if it starts.
    ///
    /// [`App::move_global`]: super::App::move_global
    pub state: Option<Vec<u8>>,
}

/// A global hosted here is called, see [`App::call_global`].
///
/// [`App::call_global`]: super::App::call_global
#[derive(Debug)]
pub struct GlobalCallEvent {
    /// Its name.
    pub name: String,
    /// The call, encoded.
    pub data: Vec<u8>,
}

/// A global hosted here is now on another base, see [`App::move_global`]: it is to be dropped.
///
/// [`App::move_global`]: super::App::move_global
#[derive(Debug)]
pub struct GlobalMovedEvent {
    /// Its name.
    pub name: String,
    /// The base hosting it.
    pub base: BaseId,
}

/// A global is lost with the base hosting it, or removed by it. If it was this base, whose lease
/// ended, it is to be dropped: the next call starts another one.
#[derive(Debug)]
pub struct GlobalLostEvent {
    /// Its name.
    pub name: String,
}

/// An account whose client is here is called, see [`App::call_account`].
///
/// [`App::call_account`]: super::App::call_account
#[derive(Debug)]
pub struct AccountCallEvent {
    /// The account's id.
    pub account_id: AccountId,
    /// The call, encoded.
    pub data: Vec<u8>,
}

/// An account hosted here, see [`App::host_account`], is no longer in use on the base it was on
/// before, if any: what it wrote of the account can be read.
///
/// [`App::host_account`]: super::App::host_account
#[derive(Debug)]
pub struct AccountHostedEvent {
    /// The account's id.
    pub account_id: AccountId,
}

/// An account hosted here is now on another base, a client having logged in to it there. The client
/// it has here is to go, and the other base waits for [`App::release_account`], once nothing of
/// the account is left to write.
///
/// [`App::release_account`]: super::App::release_account
#[derive(Debug)]
pub struct AccountReplacedEvent {
    /// The account's id.
    pub account_id: AccountId,
}

/// A base moves a client here, see [`App::move_client`]: it is to log in with this key, from
/// this IP, unless it goes away meanwhile. Its account is hosted already, once, as by
/// [`App::host_account`].
///
/// [`App::move_client`]: super::App::move_client
/// [`App::host_account`]: super::App::host_account
#[derive(Debug)]
pub struct ClientHostedEvent {
    /// The id of its account.
    pub account_id: AccountId,
    /// Where it was, maybe on another port as it comes.
    pub addr: SocketAddrV4,
    /// The key it logs in with.
    pub login_key: u32,
    /// The key its channel is encrypted with, to be given to [`App::answer_login_success`].
    ///
    /// [`App::answer_login_success`]: super::App::answer_login_success
    pub blowfish_key: Arc<[u8]>,
    /// What it was moved with, encoded.
    pub state: Vec<u8>,
}

/// The move of a client ended, see [`App::move_client`].
///
/// [`App::move_client`]: super::App::move_client
#[derive(Debug)]
pub struct ClientMovedEvent {
    /// The client, still here.
    pub client: ClientKey,
    /// Where the base expecting it is for it, to be switched there with
    /// [`App::switch_base_app`]. None if that base refused it, or is gone.
    ///
    /// [`App::switch_base_app`]: super::App::switch_base_app
    pub base_addr: Option<SocketAddrV4>,
}

/// Another base that this one talked with is gone: its lease ended, or that of this base, which is then
/// another one for it. The calls not received yet, both ways, are lost.
#[derive(Debug)]
pub struct BaseLostEvent {
    /// The base.
    pub base: BaseId,
}
