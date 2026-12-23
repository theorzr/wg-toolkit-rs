//! The hub of a cluster: every app links with it, and it knows where everything is. It registers the base apps, has them host the clients and the globals the apps ask
//! it to place, each on the least loaded, and routes the calls for them, see the
//! [`super`] module. It answers observers with what it knows, see its "Observing".

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use std::net::SocketAddrV4;
use std::mem;

use tracing::{debug, info, warn};
use rand::seq::SliceRandom;

use super::{
    ClientState, HubAppSnapshot, HubAppState, HubGlobalSnapshot, HubSnapshot, LinkEvent, LinkId, LinkListener,
    Message, Role, LINK_POLL,
};


/// How long it waits for a base app to answer a request, before asking another. Our
/// choice: a base app answers within a tick,
/// leaving time to ask others before a client gives up, about 17 s after its first login
/// request, 10 requests 1 s apart, each waited for 8 s (BigWorld's
/// `LoginRequestProtocol`).
const REPLY_WAIT: Duration = Duration::from_secs(5);

/// How long a hub just started waits before having the globals called hosted, those no
/// base app told it hosts. Our choice: longer than apps take to link again.
const SETTLE_WAIT: Duration = Duration::from_secs(3);

/// The hub of a cluster, see the module's documentation. An app of its own runs it with
/// [`Self::run`]; one doing more besides, starting base apps say, calls [`Self::poll`].
#[derive(Debug)]
pub struct LinkHub {
    /// The links with the apps.
    link_listener: LinkListener,
    /// The app of each link.
    apps: HashMap<LinkId, LinkedApp>,
    /// The registered base apps.
    base_apps: HashMap<LinkId, AppStatus>,
    /// The base apps that unregistered but keep their link while they drain, as they
    /// last told their status.
    draining: HashMap<LinkId, AppStatus>,
    /// The id the next request to a base app gets, wrapping around.
    next_request_id: u32,
    /// The clients being hosted, by the id of the request waiting for a reply.
    client_hostings: HashMap<u32, ClientHosting>,
    /// The base app hosting each client, by its account id, the last one that hosted it.
    client_routes: HashMap<u64, LinkId>,
    /// The base app hosting each global, by its name, or the calls held while one is
    /// asked to.
    global_routes: HashMap<String, GlobalRoute>,
    /// The globals being hosted, by the id of the request waiting for a reply.
    global_hostings: HashMap<u32, GlobalHosting>,
    /// Until when it learns what the base apps host already, see [`SETTLE_WAIT`].
    settling_until: Instant,
    /// The calls held meanwhile for the globals it doesn't know, oldest first.
    settling_calls: Vec<SettlingCall>,
    /// What happened to the clients, see [`Self::poll`].
    events: VecDeque<LinkHubEvent>,
}

/// An app linked with the hub, as it introduced itself.
#[derive(Debug)]
struct LinkedApp {
    /// What it is.
    role: Role,
    /// Where it is bound, if it is.
    bind: Option<SocketAddrV4>,
    /// The id of its process.
    process_id: u32,
    /// The status it last told, if it did, unless it is a base app: kept with the
    /// registered or the draining ones.
    status: Option<AppStatus>,
}

/// What an app last told of how busy it is, see [`Message::Status`].
#[derive(Debug)]
struct AppStatus {
    /// Its number of players.
    players: u32,
    /// How busy it is.
    load: f32,
}

/// A client being hosted.
#[derive(Debug)]
struct ClientHosting {
    /// The client.
    client: ClientState,
    /// The app placing it, waiting for the reply to its request.
    placement: PlacementRequest,
    /// The base app asked.
    link: LinkId,
    /// The base apps left to ask if this one does not host the client, the least loaded
    /// last.
    links: Vec<LinkId>,
    /// When to ask the next if this one hasn't answered.
    deadline: Instant,
}

/// A placement an app asked, waiting for its reply.
#[derive(Debug, Clone, Copy)]
struct PlacementRequest {
    /// The app's link.
    link: LinkId,
    /// The id of its request.
    request_id: u32,
}

/// Where a global is.
#[derive(Debug)]
enum GlobalRoute {
    /// On the base app of this link.
    Hosted(LinkId),
    /// Being hosted, see [`LinkHub::global_hostings`], with the calls for it
    /// held until it is, oldest first.
    BeingHosted(Vec<Vec<u8>>),
}

/// A global being hosted.
#[derive(Debug)]
struct GlobalHosting {
    /// Its name.
    name: String,
    /// The state it is hosted from.
    state: Vec<u8>,
    /// Who wants it hosted.
    origin: GlobalHostingOrigin,
    /// The base app asked.
    link: LinkId,
    /// The base apps left to ask if this one does not host it, the least loaded last.
    links: Vec<LinkId>,
    /// When to ask the next if this one hasn't answered.
    deadline: Instant,
}

/// Who wants a global hosted.
#[derive(Debug, Clone, Copy)]
enum GlobalHostingOrigin {
    /// A call for it, none hosting it.
    Call,
    /// An app placing it, waiting for the reply to its request.
    Placement(PlacementRequest),
}

/// A call for a global held while the hub settles.
#[derive(Debug)]
struct SettlingCall {
    /// The global's name.
    name: String,
    /// What the call says.
    data: Vec<u8>,
}

/// What happened to a client the hub placed, for the app running it, see
/// [`LinkHub::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkHubEvent {
    /// A client was placed on a base app, or on none, the app placing it told so.
    ClientPlaced {
        /// The address of the base app hosting it, as it is told it, none if none does.
        base_app: Option<SocketAddrV4>,
    },
}

impl LinkHub {

    /// The hub of the apps linking with this listener, none yet.
    pub fn new(link_listener: LinkListener) -> Self {
        Self {
            link_listener,
            base_apps: HashMap::new(),
            draining: HashMap::new(),
            apps: HashMap::new(),
            next_request_id: 0,
            client_hostings: HashMap::new(),
            client_routes: HashMap::new(),
            global_routes: HashMap::new(),
            global_hostings: HashMap::new(),
            settling_until: Instant::now() + SETTLE_WAIT,
            settling_calls: Vec::new(),
            events: VecDeque::new(),
        }
    }

    /// Run the hub alone, forever.
    pub fn run(mut self) {
        loop {
            self.wait(LINK_POLL);
            while let Some(event) = self.poll() {
                debug!("Placed a client: {event:?}");
            }
        }
    }

    /// Wait for something to come on its links, no longer than this, for [`Self::poll`]
    /// to be called then.
    pub fn wait(&mut self, timeout: Duration) {
        if let Some(event) = self.link_listener.event_timeout(timeout) {
            self.handle(event);
        }
    }

    // -- Base apps --

    /// Whether the base app of this process is registered: it runs, and doesn't drain.
    pub fn is_registered(&self, process_id: u32) -> bool {
        self.base_apps.keys()
            .filter_map(|link| self.apps.get(link))
            .any(|app| app.process_id == process_id)
    }

    /// The next event, if any.
    pub fn poll(&mut self) -> Option<LinkHubEvent> {

        while let Some(event) = self.link_listener.try_event() {
            self.handle(event);
        }

        let now = Instant::now();
        if self.settling_until <= now {
            for call in mem::take(&mut self.settling_calls) {
                self.call_global(call.name, call.data);
            }
        }

        let expired = self.client_hostings.iter()
            .filter(|(_, hosting)| hosting.deadline <= now)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in expired {
            let hosting = self.client_hostings.remove(&request_id).unwrap();
            debug!(link = ?hosting.link, addr = %hosting.client.addr, "Failed to host a client: no answer in time");
            self.ask_next_client_host(hosting.client, hosting.placement, hosting.links);
        }

        let expired = self.global_hostings.iter()
            .filter(|(_, hosting)| hosting.deadline <= now)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in expired {
            let hosting = self.global_hostings.remove(&request_id).unwrap();
            debug!(link = ?hosting.link, name = hosting.name, "Failed to host a global: no answer in time");
            self.ask_next_global_host(hosting.name, hosting.state, hosting.origin, hosting.links);
        }

        self.events.pop_front()

    }

    /// Handle an event of its links: registering, unregistering, and the replies and
    /// requests of the base apps.
    fn handle(&mut self, event: LinkEvent<LinkId>) {
        match event {
            LinkEvent::Linked(_) => {}
            LinkEvent::Message(link, Message::Hello { role: Some(role), bind, process_id }) => {
                self.apps.insert(link, LinkedApp {
                    role,
                    bind,
                    process_id,
                    status: None,
                });
            }
            LinkEvent::Message(link, Message::Status { players, load }) => {
                self.learn_status(link, AppStatus { players, load });
            }
            // A base app stopping may keep its link while it drains, but is no longer
            // picked, keeping its clients.
            LinkEvent::Message(link, Message::Bye) => {
                self.unregister(link);
            }
            LinkEvent::Unlinked(link) => {
                self.unregister(link);
                self.unroute_clients(link);
                self.drop_globals(link);
                self.forget_app(link);
            }
            LinkEvent::Message(_, Message::ClientCall { account_id, data }) => {
                self.call_client(account_id, data);
            }
            LinkEvent::Message(link, Message::ClientHere { account_id }) => {
                self.route_client(account_id, link);
            }
            LinkEvent::Message(link, Message::GlobalHere { name }) => {
                self.global_here(link, name);
            }
            LinkEvent::Message(link, Message::ClientGone { account_id }) => {
                self.unroute_client(link, account_id);
            }
            LinkEvent::Message(_, Message::ClientHosted { request_id, base_app }) => {
                if let Some(hosting) = self.client_hostings.remove(&request_id) {
                    match base_app {
                        Some(_) => {
                            self.route_client(hosting.client.account_id, hosting.link);
                            self.client_placed(&hosting.client, hosting.placement, base_app);
                        }
                        None => self.ask_next_client_host(hosting.client, hosting.placement, hosting.links),
                    }
                }
            }
            LinkEvent::Message(link, Message::ClientPlace { request_id, client, global }) => {
                self.place_client(link, request_id, client, global);
            }
            LinkEvent::Message(_, Message::GlobalCall { name, data }) => {
                self.call_global(name, data);
            }
            LinkEvent::Message(link, Message::GlobalPlace { request_id, name, state }) => {
                self.place_global(link, request_id, name, state);
            }
            LinkEvent::Message(link, Message::GlobalHosted { request_id, hosted }) => {
                if let Some(hosting) = self.global_hostings.remove(&request_id) {
                    if hosted {
                        self.global_hosted(hosting.name, hosting.origin, Some(link));
                    } else {
                        self.ask_next_global_host(hosting.name, hosting.state, hosting.origin, hosting.links);
                    }
                }
            }
            LinkEvent::Message(link, Message::GlobalDropped { name }) => {
                self.drop_global(link, &name);
            }
            LinkEvent::Message(link, Message::Snapshot) => {
                self.answer_observer(link);
            }
            LinkEvent::Message(link, message) => {
                warn!(?link, "Received an unexpected message from a base app: {message:?}");
            }
        }
    }

    /// Keep the status of this app, registering it if it is a base app that wasn't.
    fn learn_status(&mut self, link: LinkId, status: AppStatus) {

        let Some(app) = self.apps.get_mut(&link) else { return };
        if !app.role.hosts_clients() {
            app.status = Some(status);
            return;
        }

        if !self.base_apps.contains_key(&link) {
            info!(?link, players = status.players, load = status.load, "Registered a base app");
        }

        self.draining.remove(&link);
        self.base_apps.insert(link, status);

    }

    /// Unregister this base app, draining while it keeps its link, asking the next base
    /// app for the clients it was asked to host.
    fn unregister(&mut self, link: LinkId) {

        if let Some(base_app) = self.base_apps.remove(&link) {
            info!(?link, "Unregistered a base app");
            self.draining.insert(link, base_app);
        }

        let request_ids = self.client_hostings.iter()
            .filter(|(_, hosting)| hosting.link == link)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in request_ids {
            let hosting = self.client_hostings.remove(&request_id).unwrap();
            self.ask_next_client_host(hosting.client, hosting.placement, hosting.links);
        }

        let request_ids = self.global_hostings.iter()
            .filter(|(_, hosting)| hosting.link == link)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in request_ids {
            let hosting = self.global_hostings.remove(&request_id).unwrap();
            self.ask_next_global_host(hosting.name, hosting.state, hosting.origin, hosting.links);
        }

    }

    /// Forget this app, unlinked, and its status as it drained.
    fn forget_app(&mut self, link: LinkId) {
        self.apps.remove(&link);
        self.draining.remove(&link);
    }

    /// The links of its registered base apps, the most loaded first, to be asked from the
    /// last: by load, then by players, those alike in a random order.
    fn links_by_load(&self) -> Vec<LinkId> {

        let mut links = self.base_apps.keys().copied().collect::<Vec<_>>();
        links.shuffle(&mut rand::thread_rng());
        links.sort_by(|a, b| {
            let a = &self.base_apps[a];
            let b = &self.base_apps[b];
            b.load.total_cmp(&a.load).then(b.players.cmp(&a.players))
        });

        links

    }

    // -- Clients --

    /// An app places a client, as its request of this id: on the base app hosting the
    /// global of this name, else on the least loaded registered base app, a draining one,
    /// unregistered, never on itself.
    fn place_client(&mut self, link: LinkId, request_id: u32, client: ClientState, global: Option<String>) {

        let placement = PlacementRequest { link, request_id };
        let Some(global) = global else {
            let links = self.links_by_load();
            self.ask_next_client_host(client, placement, links);
            return;
        };

        match self.global_routes.get(&global) {
            Some(GlobalRoute::Hosted(host)) => {
                let host = *host;
                self.ask_next_client_host(client, placement, vec![host]);
            }
            Some(GlobalRoute::BeingHosted(_)) |
            None => {
                debug!(?link, global, "Refused to place a client: its global isn't hosted");
                self.client_placed(&client, placement, None);
            }
        }

    }

    /// Ask the next of these base apps to host the client, or once none is left, tell the
    /// app placing it that none does. A base app it fails to send to is unregistered, its
    /// link closed.
    fn ask_next_client_host(
        &mut self,
        client: ClientState,
        placement: PlacementRequest,
        mut links: Vec<LinkId>,
    ) {

        while let Some(link) = links.pop() {

            let request_id = self.next_request_id;
            self.next_request_id = self.next_request_id.wrapping_add(1);

            let message = Message::ClientHost { request_id, client: client.clone() };
            if let Err(e) = self.link_listener.send(link, &message) {
                debug!(?link, "Failed to ask a base app to host a client: {e}");
                if self.base_apps.remove(&link).is_some() {
                    info!(?link, "Unregistered a base app: unlinked");
                }
                continue;
            }

            let deadline = Instant::now() + REPLY_WAIT;
            self.client_hostings.insert(request_id, ClientHosting {
                client,
                placement,
                link,
                links,
                deadline,
            });
            return;

        }

        self.client_placed(&client, placement, None);

    }

    /// Answer the app placing this client: hosted by the base app at this address, or by
    /// none.
    fn client_placed(&mut self, client: &ClientState, placement: PlacementRequest, base_app: Option<SocketAddrV4>) {

        let link = placement.link;
        let request_id = placement.request_id;
        debug!(?link, addr = %client.addr, ?base_app, "Placed a client");

        if let Err(e) = self.link_listener.send(link, &Message::ClientPlaced { request_id, base_app }) {
            debug!(?link, "Failed to answer an app placing a client: {e}");
        }

        self.events.push_back(LinkHubEvent::ClientPlaced { base_app });

    }

    /// Send a call to the base app hosting this client, dropping it if none does.
    fn call_client(&mut self, account_id: u64, data: Vec<u8>) {

        let Some(&link) = self.client_routes.get(&account_id) else {
            debug!(account_id, "Dropped a call: no base app hosts its client");
            return;
        };

        if let Err(e) = self.link_listener.send(link, &Message::ClientCall { account_id, data }) {
            debug!(?link, account_id, "Failed to send a call to a base app: {e}");
        }

    }

    /// Route the calls for this client to this base app, which hosts it now: none for a
    /// proxy's, of no account.
    fn route_client(&mut self, account_id: u64, link: LinkId) {
        if account_id != 0 {
            self.client_routes.insert(account_id, link);
        }
    }

    /// Forget the route to this client if this base app hosted it.
    fn unroute_client(&mut self, link: LinkId, account_id: u64) {
        if self.client_routes.get(&account_id) == Some(&link) {
            self.client_routes.remove(&account_id);
        }
    }

    /// Forget the routes to every client of this base app, unlinked.
    fn unroute_clients(&mut self, link: LinkId) {
        self.client_routes.retain(|_, route| *route != link);
    }

    // -- Globals --

    /// Send a call to the base app hosting this global, holding it while the global is
    /// being hosted, having it hosted from no state if none hosts it, once settled.
    fn call_global(&mut self, name: String, data: Vec<u8>) {
        match self.global_routes.get_mut(&name) {
            Some(GlobalRoute::Hosted(link)) => {
                let link = *link;
                self.send_global_call(link, name, data);
            }
            Some(GlobalRoute::BeingHosted(calls)) => calls.push(data),
            None if Instant::now() < self.settling_until => {
                self.settling_calls.push(SettlingCall { name, data });
            }
            None => {
                self.global_routes.insert(name.clone(), GlobalRoute::BeingHosted(vec![data]));
                self.start_global_hosting(name, Vec::new(), GlobalHostingOrigin::Call);
            }
        }
    }

    /// Send a call to this base app, hosting its global.
    fn send_global_call(&mut self, link: LinkId, name: String, data: Vec<u8>) {
        if let Err(e) = self.link_listener.send(link, &Message::GlobalCall { name, data }) {
            debug!(?link, "Failed to send a call to a global: {e}");
        }
    }

    /// Have one of the registered base apps host this global from this state, asking
    /// the least loaded first, see [`Self::ask_next_global_host`].
    fn start_global_hosting(&mut self, name: String, state: Vec<u8>, origin: GlobalHostingOrigin) {

        let links = self.links_by_load();
        self.ask_next_global_host(name, state, origin, links);

    }

    /// Ask the next of these base apps to host a global, or once none is left, drop it,
    /// telling who wants it hosted that none does. A base app it fails to send to is
    /// unregistered, its link closed.
    fn ask_next_global_host(
        &mut self,
        name: String,
        state: Vec<u8>,
        origin: GlobalHostingOrigin,
        mut links: Vec<LinkId>,
    ) {

        while let Some(link) = links.pop() {

            let request_id = self.next_request_id;
            self.next_request_id = self.next_request_id.wrapping_add(1);

            let message = Message::GlobalHost {
                request_id,
                name: name.clone(),
                state: state.clone(),
            };
            if let Err(e) = self.link_listener.send(link, &message) {
                debug!(?link, "Failed to ask a base app to host a global: {e}");
                if self.base_apps.remove(&link).is_some() {
                    info!(?link, "Unregistered a base app: unlinked");
                }
                continue;
            }

            let deadline = Instant::now() + REPLY_WAIT;
            self.global_hostings.insert(request_id, GlobalHosting {
                name,
                state,
                origin,
                link,
                links,
                deadline,
            });
            return;

        }

        self.global_hosted(name, origin, None);

    }

    /// A global hosted by the base app of this link, or by none: sent the calls held for
    /// it, or dropped with them, who placed it told.
    fn global_hosted(&mut self, name: String, origin: GlobalHostingOrigin, link: Option<LinkId>) {

        let held = match self.global_routes.remove(&name) {
            Some(GlobalRoute::BeingHosted(calls)) => calls,
            Some(GlobalRoute::Hosted(_)) |
            None => Vec::new(),
        };

        if let Some(link) = link {
            info!(?link, name, "Hosted a global");
            self.global_routes.insert(name.clone(), GlobalRoute::Hosted(link));
            for data in held {
                self.send_global_call(link, name.clone(), data);
            }
        } else {
            warn!(name, calls = held.len(), "Dropped a global: no base app hosts it");
        }

        if let GlobalHostingOrigin::Placement(placement) = origin {
            let placed = Message::GlobalPlaced {
                request_id: placement.request_id,
                placed: link.is_some(),
            };
            if let Err(e) = self.link_listener.send(placement.link, &placed) {
                debug!(link = ?placement.link, "Failed to answer a base app placing a global: {e}");
            }
        }

    }

    /// A base app places a global, as its request of this id: hosted from this state, if
    /// no global has its name.
    fn place_global(&mut self, link: LinkId, request_id: u32, name: String, state: Vec<u8>) {

        if self.global_routes.contains_key(&name) {
            debug!(?link, name, "Refused to place a global: one has its name");
            if let Err(e) = self.link_listener.send(link, &Message::GlobalPlaced { request_id, placed: false }) {
                debug!(?link, "Failed to answer a base app placing a global: {e}");
            }
            return;
        }

        self.global_routes.insert(name.clone(), GlobalRoute::BeingHosted(Vec::new()));
        self.start_global_hosting(name, state, GlobalHostingOrigin::Placement(PlacementRequest { link, request_id }));

    }

    /// This base app hosts the global of this name, for another hub or since before it
    /// linked: routed to it unless another hosts it, or is being asked to.
    fn global_here(&mut self, link: LinkId, name: String) {

        if let Some(route) = self.global_routes.get(&name) {
            if !matches!(route, GlobalRoute::Hosted(host) if *host == link) {
                warn!(?link, name, "Ignored a global: another base app hosts it");
            }
            return;
        }

        info!(?link, name, "Learned of a global");
        self.global_routes.insert(name, GlobalRoute::Hosted(link));

    }

    /// Forget a global if this base app hosted it, the next call hosting it again.
    fn drop_global(&mut self, link: LinkId, name: &str) {
        if matches!(self.global_routes.get(name), Some(GlobalRoute::Hosted(host)) if *host == link) {
            self.global_routes.remove(name);
            info!(?link, name, "Dropped a global");
        }
    }

    /// Forget every global of this base app, unlinked.
    fn drop_globals(&mut self, link: LinkId) {
        self.global_routes.retain(|name, route| {
            let hosted_there = matches!(route, GlobalRoute::Hosted(host) if *host == link);
            if hosted_there {
                info!(?link, name, "Dropped a global: its base app unlinked");
            }
            !hosted_there
        });
    }

    // -- Observing --

    /// Answer the observer of this link with what it knows.
    fn answer_observer(&self, link: LinkId) {
        if let Err(e) = self.link_listener.send(link, &Message::Snapshoted { snapshot: self.snapshot() }) {
            debug!(?link, "Failed to answer an observer: {e}");
        }
    }

    /// What it knows: its apps by link, but the observers, its globals by name, and how many clients it routes calls to.
    pub fn snapshot(&self) -> HubSnapshot {

        let mut apps = self.apps.iter()
            .filter(|(_, app)| app.role != Role::Observer)
            .map(|(&link, app)| self.app_snapshot(link, app))
            .collect::<Vec<_>>();

        apps.sort_by_key(HubAppSnapshot::link);

        let mut globals = self.global_routes.iter()
            .map(|(name, route)| match route {
                GlobalRoute::Hosted(link) => HubGlobalSnapshot::new(name.clone(), Some(*link), 0),
                GlobalRoute::BeingHosted(calls) => HubGlobalSnapshot::new(name.clone(), None, calls.len() as u32),
            })
            .collect::<Vec<_>>();

        globals.sort_by(|a, b| a.name().cmp(b.name()));

        HubSnapshot::new(self.link_listener.addr(), apps, globals, self.client_routes.len() as u32)

    }

    /// This app on this link, with the status it last told, if any.
    fn app_snapshot(&self, link: LinkId, app: &LinkedApp) -> HubAppSnapshot {

        let registered = self.base_apps.get(&link);
        let draining = self.draining.get(&link);
        let status = registered.or(draining).or(app.status.as_ref());
        let state =
            if registered.is_some() {
                HubAppState::Registered
            } else if draining.is_some() {
                HubAppState::Draining
            } else {
                HubAppState::Linked
            };

        HubAppSnapshot::new(
            link,
            app.role,
            app.bind,
            state,
            status.map_or(0, |status| status.players),
            status.map_or(0.0, |status| status.load),
        )

    }

}


#[cfg(test)]
mod tests {

    use crate::link::LinkStream;

    use super::*;

    /// How long a test waits for what goes over its links, on the loopback.
    const SETTLE: Duration = Duration::from_millis(200);

    fn client(port: u16) -> ClientState {
        ClientState {
            login_key: 1,
            addr: format!("127.0.0.1:{port}").parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: None,
            account_id: 1,
            app_state: Vec::new(),
        }
    }

    /// A link listener on the loopback, on any free port.
    fn listener() -> LinkListener {
        LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap()
    }

    /// The hub of this link listener, settled already.
    fn settled_hub(listener: LinkListener) -> LinkHub {
        let mut hub = LinkHub::new(listener);
        hub.settling_until = Instant::now();
        hub
    }

    /// A base app linked with this link listener.
    fn base_app(listener: &LinkListener) -> LinkStream {
        app(listener, Role::Base)
    }

    /// Where the apps are bound.
    fn bind() -> SocketAddrV4 {
        "127.0.0.1:20016".parse().unwrap()
    }

    /// An app of this role linked with this link listener.
    fn app(listener: &LinkListener, role: Role) -> LinkStream {
        let stream = LinkStream::connect(listener.addr(), role, Some(bind())).unwrap();
        assert_eq!(stream.event_timeout(SETTLE * 10), Some(LinkEvent::Linked(())));
        stream
    }

    /// The hub's next event, waited for no longer than [`SETTLE`].
    fn settle(hub: &mut LinkHub) -> Option<LinkHubEvent> {

        let deadline = Instant::now() + SETTLE;
        while Instant::now() < deadline {
            if let Some(event) = hub.poll() {
                return Some(event);
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        None

    }

    /// The next message this base app receives, waited for no longer than [`SETTLE`].
    fn next_message(stream: &LinkStream) -> Option<Message> {
        match stream.event_timeout(SETTLE)? {
            LinkEvent::Message((), message) => Some(message),
            _ => None,
        }
    }

    /// Answer every `ClientHost` of this base app, hosting the client if it's the given
    /// answer.
    fn answer(stream: &LinkStream, base_app: Option<SocketAddrV4>) {
        while let Some(message) = next_message(stream) {
            if let Message::ClientHost { request_id, .. } = message {
                stream.send(&Message::ClientHosted { request_id, base_app }).unwrap();
            }
        }
    }

    /// The reply this base app gets to its `ClientPlace`.
    fn placed(stream: &LinkStream) -> Option<Message> {
        std::iter::from_fn(|| next_message(stream))
            .find(|message| matches!(message, Message::ClientPlaced { .. }))
    }

    /// A client placed by a login app is hosted by the base app taking it, whichever is
    /// asked first, and by none before any registered.
    #[test]
    fn login_client() {

        let listener = listener();
        let login = base_app(&listener);
        let full = base_app(&listener);
        let free = base_app(&listener);
        let mut hub = settled_hub(listener);

        login.send(&place(1, client(1))).unwrap();
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app: None }));
        assert_eq!(placed(&login), Some(Message::ClientPlaced { request_id: 1, base_app: None }));

        full.send(&status(0, 0.0)).unwrap();
        free.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        login.send(&place(2, client(2))).unwrap();
        let mut event = settle(&mut hub);
        for _ in 0..2 {
            if event.is_none() {
                answer(&full, None);
                answer(&free, base_app);
                event = settle(&mut hub);
            }
        }
        assert_eq!(event, Some(LinkHubEvent::ClientPlaced { base_app }));
        assert_eq!(placed(&login), Some(Message::ClientPlaced { request_id: 2, base_app }));

    }

    /// The request of this id placing this client on the least loaded base app.
    fn place(request_id: u32, client: ClientState) -> Message {
        Message::ClientPlace {
            request_id,
            client,
            global: None,
        }
    }

    /// A call goes to the base app hosting its client, until it says it no longer does,
    /// another saying so changing nothing. It is then dropped.
    #[test]
    fn routed_call() {

        let listener = listener();
        let caller = base_app(&listener);
        let host = base_app(&listener);
        let mut hub = settled_hub(listener);

        host.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        caller.send(&place(1, client(5))).unwrap();
        assert_eq!(settle(&mut hub), None);
        answer(&host, base_app);
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app }));

        let call = Message::ClientCall { account_id: 1, data: vec![7, 8] };
        caller.send(&Message::ClientGone { account_id: 1 }).unwrap();
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&host), Some(call.clone()));

        host.send(&Message::ClientGone { account_id: 1 }).unwrap();
        assert_eq!(settle(&mut hub), None);
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&host), None);

    }

    /// An observer gets the apps by link, a login app that never registered and a base
    /// app kept as it drains, and the globals with their hosts, but not itself.
    #[test]
    fn observed() {

        let listener = listener();
        let login = app(&listener, Role::Login);
        let draining = base_app(&listener);
        let observer = app(&listener, Role::Observer);
        let mut hub = settled_hub(listener);

        login.send(&status(3, 0.5)).unwrap();
        draining.send(&status(1, 0.25)).unwrap();
        draining.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let Some(Message::GlobalHost { request_id, .. }) = next_message(&draining) else { panic!("not asked") };
        draining.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        draining.send(&Message::Bye).unwrap();
        assert_eq!(settle(&mut hub), None);

        observer.send(&Message::Snapshot).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Snapshoted { snapshot }) = next_message(&observer) else { panic!("not answered") };
        assert_eq!(snapshot.listen(), hub.link_listener.addr());

        let apps = snapshot.apps();
        assert_eq!(apps.len(), 2);
        let login_snapshot = apps.iter().find(|app| app.state() == HubAppState::Linked).unwrap();
        assert_eq!(login_snapshot.role(), Role::Login);
        assert_eq!(login_snapshot.bind(), Some(bind()));
        assert_eq!((login_snapshot.players(), login_snapshot.load()), (3, 0.5));
        let draining_snapshot = apps.iter().find(|app| app.state() == HubAppState::Draining).unwrap();
        assert_eq!((draining_snapshot.players(), draining_snapshot.load()), (1, 0.25));

        let global = HubGlobalSnapshot::new("training".to_string(), Some(draining_snapshot.link()), 0);
        assert_eq!(snapshot.globals(), [global]);

        // Once unlinked, the draining one is gone, its global with it.
        drop(draining);
        assert_eq!(settle(&mut hub), None);
        assert_eq!(hub.snapshot().apps().len(), 1);
        assert!(hub.snapshot().globals().is_empty());

    }

    #[test]
    fn unplaced_client() {

        let listener = listener();
        let draining = base_app(&listener);
        let mut hub = settled_hub(listener);

        draining.send(&status(1, 0.0)).unwrap();
        draining.send(&Message::Bye).unwrap();
        draining.send(&Message::ClientPlace { request_id: 7, client: client(2), global: None }).unwrap();

        // No other base app registered: told at once, the draining one too.
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app: None }));
        let reply = Message::ClientPlaced { request_id: 7, base_app: None };
        assert_eq!(placed(&draining), Some(reply));

    }

    /// A global's calls, held while the least loaded base app hosts it, which a busier
    /// one refusing to doesn't change: given in order once hosted, then right away.
    #[test]
    fn held_global_calls() {

        let listener = listener();
        let busy = base_app(&listener);
        let idle = base_app(&listener);
        let mut hub = settled_hub(listener);

        busy.send(&status(5, 0.5)).unwrap();
        idle.send(&status(1, 0.1)).unwrap();
        assert_eq!(settle(&mut hub), None);

        busy.send(&global_call(1)).unwrap();
        busy.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&busy), None);

        let Some(Message::GlobalHost { request_id, name, state }) = next_message(&idle) else {
            panic!("not asked to host");
        };
        assert_eq!((name.as_str(), state.len()), ("training", 0));
        idle.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&idle), Some(global_call(1)));
        assert_eq!(next_message(&idle), Some(global_call(2)));

        busy.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&idle), Some(global_call(3)));

    }

    /// A hub just started holds the calls for a global it doesn't know, then sends them
    /// to the base app that told it hosts it, a client's call going the same way.
    #[test]
    fn started_again() {

        let listener = listener();
        let caller = base_app(&listener);
        let host = base_app(&listener);
        let mut hub = LinkHub::new(listener);

        caller.send(&status(0, 0.0)).unwrap();
        caller.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&caller), None);

        host.send(&Message::GlobalHere { name: "training".to_string() }).unwrap();
        host.send(&Message::ClientHere { account_id: 1 }).unwrap();
        assert_eq!(settle(&mut hub), None);
        hub.settling_until = Instant::now();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&host), Some(global_call(1)));

        let call = Message::ClientCall { account_id: 1, data: vec![7] };
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&host), Some(call));

    }

    /// A global refused by every base app is dropped with its calls, the next call
    /// asking again. Dropped by its base app, the next call hosts it again.
    #[test]
    fn dropped_global() {

        let listener = listener();
        let base = base_app(&listener);
        let mut hub = settled_hub(listener);

        base.send(&status(0, 0.0)).unwrap();
        base.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::GlobalHost { request_id, .. }) = next_message(&base) else { panic!("not asked") };
        base.send(&Message::GlobalHosted { request_id, hosted: false }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), None);

        base.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::GlobalHost { request_id, .. }) = next_message(&base) else { panic!("not asked") };
        base.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), Some(global_call(2)));

        base.send(&Message::GlobalDropped { name: "training".to_string() }).unwrap();
        base.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert!(matches!(next_message(&base), Some(Message::GlobalHost { .. })));

    }

    /// A placed global is hosted from its state, the placing base app told, and one of
    /// a name taken is refused.
    #[test]
    fn placed_global() {

        let listener = listener();
        let base = base_app(&listener);
        let mut hub = settled_hub(listener);

        base.send(&status(0, 0.0)).unwrap();
        let place = Message::GlobalPlace {
            request_id: 4,
            name: "battle".to_string(),
            state: vec![9],
        };
        base.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);

        let Some(Message::GlobalHost { request_id, state, .. }) = next_message(&base) else { panic!("not asked") };
        assert_eq!(state, [9]);
        base.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), Some(Message::GlobalPlaced { request_id: 4, placed: true }));

        base.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), Some(Message::GlobalPlaced { request_id: 4, placed: false }));

    }

    /// A base app's status, of this many players and this load, bound nowhere.
    fn status(players: u32, load: f32) -> Message {
        Message::Status { players, load }
    }

    /// A call for the `training` global, with this byte as its data.
    fn global_call(data: u8) -> Message {
        Message::GlobalCall { name: "training".to_string(), data: vec![data] }
    }

    #[test]
    fn placed_client() {

        let listener = listener();
        let draining = base_app(&listener);
        let free = base_app(&listener);
        let mut hub = settled_hub(listener);

        // Both registered before one drains, their links being apart.
        draining.send(&status(1, 0.0)).unwrap();
        free.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);

        draining.send(&Message::Bye).unwrap();
        draining.send(&Message::ClientPlace { request_id: 5, client: client(4), global: None }).unwrap();
        assert_eq!(settle(&mut hub), None);

        // The other base app hosts it, the draining one gets the reply.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        answer(&free, base_app);
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app }));
        let reply = Message::ClientPlaced { request_id: 5, base_app };
        assert_eq!(placed(&draining), Some(reply));

    }


    /// A client placed by a global goes to the base app hosting it, with its state, and
    /// one placed by a global none hosts is placed nowhere.
    #[test]
    fn client_placed_by_global() {

        let listener = listener();
        let placing = base_app(&listener);
        let host = base_app(&listener);
        let mut hub = settled_hub(listener);

        placing.send(&status(1, 0.5)).unwrap();
        host.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let place = Message::GlobalPlace {
            request_id: 1,
            name: "battle:7".to_string(),
            state: Vec::new(),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::GlobalHost { request_id, .. }) = next_message(&host) else { panic!("not asked") };
        host.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&placing), Some(Message::GlobalPlaced { request_id: 1, placed: true }));

        let mut fighter = client(5);
        fighter.app_state = vec![3];
        let place = Message::ClientPlace {
            request_id: 2,
            client: fighter,
            global: Some("battle:7".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::ClientHost { request_id, client: hosted }) = next_message(&host) else { panic!("not asked") };
        assert_eq!(hosted.app_state, [3]);

        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        host.send(&Message::ClientHosted { request_id, base_app }).unwrap();
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app }));
        assert_eq!(placed(&placing), Some(Message::ClientPlaced { request_id: 2, base_app }));

        let place = Message::ClientPlace {
            request_id: 3,
            client: client(6),
            global: Some("battle:8".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app: None }));
        assert_eq!(placed(&placing), Some(Message::ClientPlaced { request_id: 3, base_app: None }));

    }

}
