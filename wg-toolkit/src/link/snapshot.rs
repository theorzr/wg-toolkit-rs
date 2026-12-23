//! What a hub knows of its cluster, for humans to look at: its apps, their loads, the
//! clients and the globals they host, see the [`super`] module's "Observing".

use std::net::{SocketAddr, SocketAddrV4};

use serde::{Deserialize, Serialize};

use super::{LinkId, Role};


/// What a hub knows of its cluster, as it answers an observer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HubSnapshot {
    /// Where it listens for the apps.
    listen: SocketAddr,
    /// The apps linked with it, by their link's id.
    apps: Vec<HubAppSnapshot>,
    /// The globals it routes calls to, by name.
    globals: Vec<HubGlobalSnapshot>,
    /// How many clients it routes calls to.
    routed_clients: u32,
}

/// An app, as the hub it links with sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HubAppSnapshot {
    /// The id of its link.
    link: LinkId,
    /// What it is.
    role: Role,
    /// Where it is bound, if it is.
    bind: Option<SocketAddrV4>,
    /// Whether it takes clients.
    state: HubAppState,
    /// Its number of players, as it last told it, 0 if it never did.
    players: u32,
    /// How many clients are on their way to it: the hub has it host them, or already sends
    /// it their calls, but it doesn't count them in its players yet.
    arriving_clients: u32,
    /// How many of its players are on their way to another base app: the hub has it host
    /// them, or already sends it their calls, but they haven't left this one yet.
    leaving_clients: u32,
    /// How busy it is, as it last told it, see [`Message::Status`], none while it
    /// starts, until it first does.
    ///
    /// [`Message::Status`]: super::Message::Status
    load: Option<f32>,
}

/// Whether an app takes clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HubAppState {
    /// It never registered, hosting nothing: a login app, or a base app still starting.
    Linked,
    /// It is registered, and may be asked to host clients and globals.
    Registered,
    /// It left with `Bye` but keeps its link while its clients and globals leave it.
    Draining,
}

/// A global, as the hub routing its calls sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubGlobalSnapshot {
    /// Its name.
    name: String,
    /// The link of the app hosting it, none while one is being asked to.
    host: Option<LinkId>,
    /// How many calls for it are held until it is hosted.
    held_calls: u32,
}

impl HubSnapshot {

    /// What a hub listening there knows, these apps linked with it, routing the calls of
    /// these globals and of this many clients.
    pub fn new(
        listen: SocketAddr,
        apps: Vec<HubAppSnapshot>,
        globals: Vec<HubGlobalSnapshot>,
        routed_clients: u32,
    ) -> Self {
        Self {
            listen,
            apps,
            globals,
            routed_clients,
        }
    }

    /// Where it listens for the apps.
    pub fn listen(&self) -> SocketAddr {
        self.listen
    }

    /// The apps linked with it, by their link's id.
    pub fn apps(&self) -> &[HubAppSnapshot] {
        &self.apps
    }

    /// The globals it routes calls to, by name.
    pub fn globals(&self) -> &[HubGlobalSnapshot] {
        &self.globals
    }

    /// How many clients it routes calls to.
    pub fn routed_clients(&self) -> u32 {
        self.routed_clients
    }

}

impl HubAppSnapshot {

    /// An app of this role on this link, bound there, in this state, of this many players,
    /// this many clients on their way to it and from it, and this load.
    pub fn new(
        link: LinkId,
        role: Role,
        bind: Option<SocketAddrV4>,
        state: HubAppState,
        players: u32,
        arriving_clients: u32,
        leaving_clients: u32,
        load: Option<f32>,
    ) -> Self {
        Self {
            link,
            role,
            bind,
            state,
            players,
            arriving_clients,
            leaving_clients,
            load,
        }
    }

    /// The id of its link.
    pub fn link(&self) -> LinkId {
        self.link
    }

    /// What it is.
    pub fn role(&self) -> Role {
        self.role
    }

    /// Where it is bound, if it is.
    pub fn bind(&self) -> Option<SocketAddrV4> {
        self.bind
    }

    /// Whether it takes clients.
    pub fn state(&self) -> HubAppState {
        self.state
    }

    /// Its number of players, as it last told it, 0 if it never did.
    pub fn players(&self) -> u32 {
        self.players
    }

    /// How many clients are on their way to it, not among its players yet.
    pub fn arriving_clients(&self) -> u32 {
        self.arriving_clients
    }

    /// How many of its players are on their way to another base app.
    pub fn leaving_clients(&self) -> u32 {
        self.leaving_clients
    }

    /// How busy it is, as it last told it, none while it starts, until it first does.
    pub fn load(&self) -> Option<f32> {
        self.load
    }

}

impl HubGlobalSnapshot {

    /// A global of this name, hosted on this link, with this many calls held for it.
    pub fn new(name: String, host: Option<LinkId>, held_calls: u32) -> Self {
        Self { name, host, held_calls }
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The link of the app hosting it, none while one is being asked to.
    pub fn host(&self) -> Option<LinkId> {
        self.host
    }

    /// How many calls for it are held until it is hosted.
    pub fn held_calls(&self) -> u32 {
        self.held_calls
    }

}
