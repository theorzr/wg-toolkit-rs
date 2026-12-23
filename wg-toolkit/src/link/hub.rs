//! The hub of a cluster: every app links with it, and it knows where everything is. It
//! registers the base apps, has them host the clients and the globals the apps ask it to
//! place, each on the least loaded, and routes the calls for them, see the [`super`]
//! module. It answers observers with what it knows, see its "Observing".

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use std::net::SocketAddrV4;
use std::mem;

use tracing::{debug, info, warn};
use rand::seq::SliceRandom;

use super::{
    GlobalState, HostedId, HostedState, HubAppSnapshot, HubAppState, HubGlobalSnapshot, HubSnapshot,
    LinkEvent, LinkId, LinkListener, Message, Role, LINK_POLL,
};


/// How long it waits for a base app to answer a request, before asking another. Our
/// choice: a base app answers within a tick, and this leaves time to ask others before a
/// client gives up, about 17 s after its first login request, 10 requests 1 s apart, each
/// waited for 8 s (BigWorld's `LoginRequestProtocol`).
const REPLY_WAIT: Duration = Duration::from_secs(5);

/// How long a hub just started waits before having the globals called hosted, those no
/// base app told it hosts. Our choice: longer than apps take to link again.
const SETTLE_WAIT: Duration = Duration::from_secs(3);

/// How long an app that told its status may stay silent before the hub drops it, taken as
/// frozen. Our choice: apps tell it every second.
const SILENCE_WAIT: Duration = Duration::from_secs(10);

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
    /// What is being hosted, by the id of the request waiting for a reply.
    hostings: HashMap<u32, Hosting>,
    /// Where each client and global is, where its calls go.
    routes: HashMap<HostedId, Route>,
    /// The clients now hosted by another base app that each one hasn't said gone yet, by
    /// account id.
    leaving: HashMap<LinkId, HashSet<u64>>,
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
    /// When it told it.
    told_at: Instant,
}

/// A client or a global being hosted.
#[derive(Debug)]
struct Hosting {
    /// What to host.
    state: HostedState,
    /// Who wants it hosted.
    origin: HostingOrigin,
    /// The base app asked.
    link: LinkId,
    /// The base apps left to ask if this one does not host it, the least loaded last.
    links: Vec<LinkId>,
    /// When to ask the next if this one hasn't answered.
    deadline: Instant,
}

/// Who wants a client or a global hosted.
#[derive(Debug, Clone, Copy)]
enum HostingOrigin {
    /// A call for a global that none hosts.
    Call,
    /// An app placing it, waiting for the reply to its request.
    Placement {
        /// The app's link.
        link: LinkId,
        /// The id of its request.
        request_id: u32,
    },
}

/// Where a client or a global is.
#[derive(Debug)]
enum Route {
    /// On the base app of this link. A client hosted by another keeps this route until it
    /// is.
    Hosted(LinkId),
    /// Nowhere yet, a global being hosted, see [`LinkHub::hostings`], with the calls for it
    /// held until it is, oldest first.
    BeingHosted(Vec<Vec<u8>>),
}

/// A call for a global held while the hub settles.
#[derive(Debug)]
struct SettlingCall {
    /// The global it is for.
    id: HostedId,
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
            hostings: HashMap::new(),
            routes: HashMap::new(),
            leaving: HashMap::new(),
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
                self.call(call.id, call.data);
            }
        }

        let expired = self.hostings.iter()
            .filter(|(_, hosting)| hosting.deadline <= now)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in expired {
            let hosting = self.hostings.remove(&request_id).unwrap();
            debug!(link = ?hosting.link, id = %hosting.state.id(), "Failed to host: no answer in time");
            self.ask_next_host(hosting.state, hosting.origin, hosting.links);
        }

        self.drop_silent_apps(now);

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
                self.learn_status(link, AppStatus { players, load, told_at: Instant::now() });
            }
            // A base app stopping may keep its link while it drains, but is no longer
            // picked, keeping its clients.
            LinkEvent::Message(link, Message::Bye) => {
                self.unregister(link);
                self.start_draining(link);
            }
            LinkEvent::Unlinked(link) => {
                self.unlinked(link);
            }
            LinkEvent::Message(link, Message::Place { request_id, state, beside }) => {
                self.place(link, request_id, state, beside);
            }
            LinkEvent::Message(_, Message::Hosted { request_id, base_app }) => {
                if let Some(hosting) = self.hostings.remove(&request_id) {
                    match base_app {
                        Some(base_app) => self.hosted(&hosting, base_app),
                        None => self.ask_next_host(hosting.state, hosting.origin, hosting.links),
                    }
                }
            }
            LinkEvent::Message(_, Message::Call { id, data }) => {
                self.call(id, data);
            }
            LinkEvent::Message(link, Message::Here { id }) => {
                self.here(link, id);
            }
            LinkEvent::Message(link, Message::Gone { id }) => {
                self.gone(link, id);
            }
            LinkEvent::Message(link, Message::Snapshot) => {
                self.answer_observer(link);
            }
            LinkEvent::Message(link, message) => {
                warn!(?link, "Received an unexpected message from an app: {message:?}");
            }
        }
    }

    /// Keep the status of this app, registering it if it is a base app that wasn't, unless
    /// it drains.
    fn learn_status(&mut self, link: LinkId, status: AppStatus) {

        let Some(app) = self.apps.get_mut(&link) else { return };
        if !app.role.hosts_clients() {
            app.status = Some(status);
            return;
        }

        if let Some(draining) = self.draining.get_mut(&link) {
            *draining = status;
            return;
        }

        if !self.base_apps.contains_key(&link) {
            info!(?link, players = status.players, load = status.load, "Registered a base app");
        }

        self.base_apps.insert(link, status);

    }

    /// Unregister this base app, draining while it keeps its link, asking the next base
    /// app for what it was asked to host.
    fn unregister(&mut self, link: LinkId) {

        if let Some(base_app) = self.base_apps.remove(&link) {
            info!(?link, "Unregistered a base app");
            self.draining.insert(link, base_app);
        }

        let request_ids = self.hostings.iter()
            .filter(|(_, hosting)| hosting.link == link)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in request_ids {
            let hosting = self.hostings.remove(&request_id).unwrap();
            self.ask_next_host(hosting.state, hosting.origin, hosting.links);
        }

    }

    /// This base app drains, even if it never registered with this hub, started since say.
    fn start_draining(&mut self, link: LinkId) {
        if self.apps.get(&link).is_some_and(|app| app.role.hosts_clients()) {
            self.draining.entry(link).or_insert_with(|| AppStatus {
                players: 0,
                load: 0.0,
                told_at: Instant::now(),
            });
        }
    }

    /// The link of this app closed: it is forgotten, with all it hosted, which every other
    /// base app is told is lost, draining ones too.
    fn unlinked(&mut self, link: LinkId) {

        self.unregister(link);
        self.apps.remove(&link);
        self.draining.remove(&link);
        self.leaving.remove(&link);

        let mut lost = self.routes
            .extract_if(|_, route| matches!(route, Route::Hosted(host) if *host == link))
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        lost.sort();

        for id in lost {

            if let HostedId::Global(name) = &id {
                warn!(?link, name, "Lost a global: its base app unlinked");
            }

            let message = Message::Lost { id };
            for &other in self.base_apps.keys().chain(self.draining.keys()) {
                if let Err(e) = self.link_listener.send(other, &message) {
                    debug!(link = ?other, "Failed to tell a base app what is lost: {e}");
                }
            }

        }

    }

    /// Drop the apps silent for [`SILENCE_WAIT`], closing their link: one that wasn't
    /// frozen for good links again. Those that never told their status, starting say, or
    /// observers, may stay silent.
    fn drop_silent_apps(&mut self, now: Instant) {

        let silent = self.apps.iter()
            .filter(|(link, app)| self.status(**link, app)
                .is_some_and(|status| now.saturating_duration_since(status.told_at) >= SILENCE_WAIT))
            .map(|(&link, _)| link)
            .collect::<Vec<_>>();

        for link in silent {
            warn!(?link, "Dropped an app: silent for too long");
            self.link_listener.unlink(link);
            self.unlinked(link);
        }

    }

    /// The status this app last told, if any.
    fn status<'a>(&'a self, link: LinkId, app: &'a LinkedApp) -> Option<&'a AppStatus> {
        self.base_apps.get(&link)
            .or_else(|| self.draining.get(&link))
            .or(app.status.as_ref())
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

    // -- Clients and globals --

    /// An app places a client or a global, as its request of this id: on the base app
    /// hosting the global of the name it goes beside, else on the least loaded registered
    /// base app, a draining one, unregistered, never on itself. A global whose name is
    /// taken is placed nowhere.
    fn place(&mut self, link: LinkId, request_id: u32, state: HostedState, beside: Option<String>) {

        let origin = HostingOrigin::Placement { link, request_id };
        let id = state.id();

        if matches!(id, HostedId::Global(_)) {
            if self.routes.contains_key(&id) {
                debug!(?link, %id, "Refused to place a global: one has its name");
                self.answer_placement(origin, None);
                return;
            }
            self.routes.insert(id, Route::BeingHosted(Vec::new()));
        }

        let links = match beside {
            Some(name) => self.host_link(&HostedId::Global(name)).into_iter().collect(),
            None => self.links_by_load(),
        };
        self.ask_next_host(state, origin, links);

    }

    /// The link of the base app hosting this, if one does.
    fn host_link(&self, id: &HostedId) -> Option<LinkId> {
        match self.routes.get(id)? {
            Route::Hosted(link) => Some(*link),
            Route::BeingHosted(_) => None,
        }
    }

    /// Ask the next of these base apps to host this, or once none is left, give up, see
    /// [`Self::unhosted`]. A base app it fails to send to is unregistered, its link closed.
    fn ask_next_host(&mut self, state: HostedState, origin: HostingOrigin, mut links: Vec<LinkId>) {

        while let Some(link) = links.pop() {

            let request_id = self.next_request_id;
            self.next_request_id = self.next_request_id.wrapping_add(1);

            let message = Message::Host { request_id, state: state.clone() };
            if let Err(e) = self.link_listener.send(link, &message) {
                debug!(?link, id = %state.id(), "Failed to ask a base app to host: {e}");
                if self.base_apps.remove(&link).is_some() {
                    info!(?link, "Unregistered a base app: unlinked");
                }
                continue;
            }

            let deadline = Instant::now() + REPLY_WAIT;
            self.hostings.insert(request_id, Hosting {
                state,
                origin,
                link,
                links,
                deadline,
            });
            return;

        }

        self.unhosted(state.id(), origin);

    }

    /// This was hosted, by the base app at this address: its calls go there from now on,
    /// those held first, and who placed it is told.
    fn hosted(&mut self, hosting: &Hosting, base_app: SocketAddrV4) {

        let link = hosting.link;
        let id = hosting.state.id();

        // A proxy's client has no account, and gets no calls.
        let route =
            if id == HostedId::Client(0) {
                None
            } else {
                self.route(link, id.clone())
            };

        if let Some(Route::BeingHosted(calls)) = route {
            info!(?link, %id, "Hosted a global");
            for data in calls {
                self.send_call(link, id.clone(), data);
            }
        }

        if let HostedState::Client(client) = &hosting.state {
            debug!(?link, addr = %client.addr, %base_app, "Placed a client");
            self.events.push_back(LinkHubEvent::ClientPlaced { base_app: Some(base_app) });
        }

        self.answer_placement(hosting.origin, Some(base_app));

    }

    /// This is on this base app from now on: a client that was on another is leaving it.
    /// Where it was, if anywhere.
    fn route(&mut self, link: LinkId, id: HostedId) -> Option<Route> {

        let before = self.routes.insert(id.clone(), Route::Hosted(link));

        if let HostedId::Client(account_id) = id {
            if let Some(Route::Hosted(host)) = before {
                self.leaving.entry(host).or_default().insert(account_id);
            }
            if let Some(leaving) = self.leaving.get_mut(&link) {
                leaving.remove(&account_id);
            }
        }

        before

    }

    /// No base app hosts this: a global is dropped with the calls held for it, a client
    /// stays where it was, and who placed it is told.
    fn unhosted(&mut self, id: HostedId, origin: HostingOrigin) {

        match &id {
            HostedId::Client(_) => {
                debug!(%id, "Failed to place a client: no base app hosts it");
                self.events.push_back(LinkHubEvent::ClientPlaced { base_app: None });
            }
            HostedId::Global(name) => {
                let calls = match self.routes.remove(&id) {
                    Some(Route::BeingHosted(calls)) => calls.len(),
                    Some(Route::Hosted(_)) |
                    None => 0,
                };
                warn!(name, calls, "Dropped a global: no base app hosts it");
            }
        }

        self.answer_placement(origin, None);

    }

    /// Answer the app that placed something, if one did: hosted by the base app at this
    /// address, or by none.
    fn answer_placement(&self, origin: HostingOrigin, base_app: Option<SocketAddrV4>) {
        if let HostingOrigin::Placement { link, request_id } = origin {
            if let Err(e) = self.link_listener.send(link, &Message::Placed { request_id, base_app }) {
                debug!(?link, "Failed to answer an app placing something: {e}");
            }
        }
    }

    /// Send a call to the base app hosting what it is for. If none does, a client's is
    /// dropped, and a global is hosted from no state, once settled, its calls held until
    /// it is.
    fn call(&mut self, id: HostedId, data: Vec<u8>) {

        match self.routes.get_mut(&id) {
            Some(Route::Hosted(link)) => {
                let link = *link;
                self.send_call(link, id, data);
                return;
            }
            Some(Route::BeingHosted(calls)) => {
                calls.push(data);
                return;
            }
            None => {}
        }

        match &id {
            HostedId::Client(_) => {
                debug!(%id, "Dropped a call: no base app hosts its client");
            }
            HostedId::Global(_) if Instant::now() < self.settling_until => {
                self.settling_calls.push(SettlingCall { id, data });
            }
            HostedId::Global(name) => {
                let state = HostedState::Global(GlobalState { name: name.clone(), app_state: Vec::new() });
                let links = self.links_by_load();
                self.routes.insert(id, Route::BeingHosted(vec![data]));
                self.ask_next_host(state, HostingOrigin::Call, links);
            }
        }

    }

    /// Send a call to this base app, hosting what it is for.
    fn send_call(&self, link: LinkId, id: HostedId, data: Vec<u8>) {
        if let Err(e) = self.link_listener.send(link, &Message::Call { id, data }) {
            debug!(?link, "Failed to send a call to a base app: {e}");
        }
    }

    /// This base app hosts this, for another hub or since before it linked. A client is
    /// where it was hosted last, but a global stays where it is known, or being hosted.
    fn here(&mut self, link: LinkId, id: HostedId) {

        if let HostedId::Global(name) = &id {
            if let Some(route) = self.routes.get(&id) {
                if !matches!(route, Route::Hosted(host) if *host == link) {
                    warn!(?link, name, "Ignored a global: another base app hosts it");
                }
                return;
            }
            info!(?link, name, "Learned of a global");
        }

        self.route(link, id);

    }

    /// This base app no longer hosts this: forgotten if it was there, a client maybe gone
    /// elsewhere already. The next call for a global hosts it again.
    fn gone(&mut self, link: LinkId, id: HostedId) {

        if self.host_link(&id) == Some(link) {
            self.routes.remove(&id);
            if let HostedId::Global(name) = &id {
                info!(?link, name, "Dropped a global");
            }
        }

        if let HostedId::Client(account_id) = id {
            if let Some(leaving) = self.leaving.get_mut(&link) {
                leaving.remove(&account_id);
            }
        }

    }

    // -- Observing --

    /// Answer the observer of this link with what it knows.
    fn answer_observer(&self, link: LinkId) {
        if let Err(e) = self.link_listener.send(link, &Message::Snapshoted { snapshot: self.snapshot() }) {
            debug!(?link, "Failed to answer an observer: {e}");
        }
    }

    /// What it knows: its apps by link, but the observers, its globals by name, and how
    /// many clients it routes calls to.
    pub fn snapshot(&self) -> HubSnapshot {

        let mut apps = self.apps.iter()
            .filter(|(_, app)| app.role != Role::Observer)
            .map(|(&link, app)| self.app_snapshot(link, app))
            .collect::<Vec<_>>();

        apps.sort_by_key(HubAppSnapshot::link);

        let mut globals = self.routes.iter()
            .filter_map(|(id, route)| match (id, route) {
                (HostedId::Global(name), Route::Hosted(link)) => {
                    Some(HubGlobalSnapshot::new(name.clone(), Some(*link), 0))
                }
                (HostedId::Global(name), Route::BeingHosted(calls)) => {
                    Some(HubGlobalSnapshot::new(name.clone(), None, calls.len() as u32))
                }
                (HostedId::Client(_), _) => None,
            })
            .collect::<Vec<_>>();

        globals.sort_by(|a, b| a.name().cmp(b.name()));

        let routed_clients = self.routes.len() - globals.len();
        HubSnapshot::new(self.link_listener.addr(), apps, globals, routed_clients as u32)

    }

    /// This app on this link, with the status it last told, if any.
    fn app_snapshot(&self, link: LinkId, app: &LinkedApp) -> HubAppSnapshot {

        let status = self.status(link, app);
        let state =
            if self.base_apps.contains_key(&link) {
                HubAppState::Registered
            } else if self.draining.contains_key(&link) {
                HubAppState::Draining
            } else {
                HubAppState::Linked
            };

        let players = status.map_or(0, |status| status.players);
        let routed_clients = self.routes.iter()
            .filter(|(id, _)| matches!(id, HostedId::Client(_)))
            .filter(|(_, route)| matches!(route, Route::Hosted(host) if *host == link))
            .count() as u32;
        let left_clients = self.leaving.get(&link).map_or(0, HashSet::len) as u32;

        // The clients asked to be hosted, by this base app, and by another than this one,
        // where they still are.
        let asked_here = self.hostings.values()
            .filter(|hosting| hosting.link == link && matches!(hosting.state, HostedState::Client(_)))
            .count() as u32;
        let asked_elsewhere = self.hostings.values()
            .filter(|hosting| hosting.link != link && matches!(hosting.state, HostedState::Client(_)))
            .filter(|hosting| self.host_link(&hosting.state.id()) == Some(link))
            .count() as u32;

        // Its players are those routed to it that logged in, and those routed elsewhere
        // that haven't left yet.
        let logged_in_clients = players.saturating_sub(left_clients);

        HubAppSnapshot::new(
            link,
            app.role,
            app.bind,
            state,
            players,
            routed_clients.saturating_sub(logged_in_clients) + asked_here,
            left_clients + asked_elsewhere,
            status.map(|status| status.load),
        )

    }

}


#[cfg(test)]
mod tests {

    use crate::link::{ClientState, LinkStream};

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

    /// The id of the `training` global.
    fn training() -> HostedId {
        HostedId::Global("training".to_string())
    }

    /// How many clients the app of this link has, arriving and leaving, in the hub's
    /// snapshot.
    fn moving(hub: &LinkHub, link: u64) -> (u32, u32, u32) {
        let snapshot = hub.snapshot();
        let app = snapshot.apps().iter().find(|app| app.link() == LinkId(link)).unwrap();
        (app.players(), app.arriving_clients(), app.leaving_clients())
    }

    /// A client placed on another base app is leaving the first and arriving at the other,
    /// from the hub asking it until each says otherwise.
    #[test]
    fn moving_client() {

        let listener = listener();
        let from = base_app(&listener);
        let to = base_app(&listener);
        let mut hub = settled_hub(listener);

        from.send(&Message::Here { id: HostedId::Client(1) }).unwrap();
        from.send(&status(1, 0.5)).unwrap();
        to.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((1, 0, 0), (0, 0, 0)));

        from.send(&place(1, client(5))).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((1, 0, 1), (0, 1, 0)));

        let base_app = Some(bind());
        answer(&to, base_app);
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app }));
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((1, 0, 1), (0, 1, 0)));

        from.send(&Message::Gone { id: HostedId::Client(1) }).unwrap();
        from.send(&status(0, 0.5)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((0, 0, 0), (0, 1, 0)));

        to.send(&status(1, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((0, 0, 0), (1, 0, 0)));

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
        assert!(matches!(next_message(&stream), Some(Message::Hello { .. })));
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

    /// Answer every `Host` of this base app, hosting the client if it's the given
    /// answer.
    fn answer(stream: &LinkStream, base_app: Option<SocketAddrV4>) {
        while let Some(message) = next_message(stream) {
            if let Message::Host { request_id, .. } = message {
                stream.send(&Message::Hosted { request_id, base_app }).unwrap();
            }
        }
    }

    /// The reply this base app gets to its `Place`.
    fn placed(stream: &LinkStream) -> Option<Message> {
        std::iter::from_fn(|| next_message(stream))
            .find(|message| matches!(message, Message::Placed { .. }))
    }

    /// A base app that goes silent is dropped with its globals, one that never told its
    /// status is kept, and a draining one telling its status isn't registered again.
    #[test]
    fn silent_apps() {

        let listener = listener();
        let base = base_app(&listener);
        let starting = base_app(&listener);
        let mut hub = settled_hub(listener);

        base.send(&status(1, 0.5)).unwrap();
        base.send(&Message::Here { id: training() }).unwrap();
        base.send(&Message::Bye).unwrap();
        base.send(&status(2, 0.25)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert!(hub.base_apps.is_empty());
        assert_eq!((hub.apps.len(), hub.routes.len()), (2, 1));

        let status = hub.draining.values_mut().next().unwrap();
        assert_eq!(status.players, 2);
        status.told_at -= SILENCE_WAIT;
        assert_eq!(settle(&mut hub), None);
        assert_eq!((hub.apps.len(), hub.routes.len()), (1, 0));
        assert_eq!(base.event_timeout(SETTLE), Some(LinkEvent::Unlinked(())));
        assert_eq!(starting.event_timeout(SETTLE), None);

    }

    /// What a base app hosted when its link closes is lost, the others being told, but not
    /// what it dropped.
    #[test]
    fn lost_with_base_app() {

        let listener = listener();
        let lost = base_app(&listener);
        let other = base_app(&listener);
        let mut hub = settled_hub(listener);

        other.send(&status(0, 0.0)).unwrap();
        lost.send(&status(1, 0.5)).unwrap();
        for account_id in [1, 2] {
            lost.send(&Message::Here { id: HostedId::Client(account_id) }).unwrap();
        }
        for name in ["training", "battle:3"] {
            lost.send(&Message::Here { id: HostedId::Global(name.to_string()) }).unwrap();
        }
        lost.send(&Message::Gone { id: HostedId::Client(2) }).unwrap();
        lost.send(&Message::Gone { id: HostedId::Global("battle:3".to_string()) }).unwrap();
        assert_eq!(settle(&mut hub), None);

        drop(lost);
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&other), Some(Message::Lost { id: HostedId::Client(1) }));
        assert_eq!(next_message(&other), Some(Message::Lost { id: training() }));
        assert_eq!(next_message(&other), None);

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
        assert_eq!(placed(&login), Some(Message::Placed { request_id: 1, base_app: None }));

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
        assert_eq!(placed(&login), Some(Message::Placed { request_id: 2, base_app }));

    }

    /// The request of this id placing this client on the least loaded base app.
    fn place(request_id: u32, client: ClientState) -> Message {
        Message::Place {
            request_id,
            state: HostedState::Client(client),
            beside: None,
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

        let call = Message::Call { id: HostedId::Client(1), data: vec![7, 8] };
        caller.send(&Message::Gone { id: HostedId::Client(1) }).unwrap();
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&host), Some(call.clone()));

        host.send(&Message::Gone { id: HostedId::Client(1) }).unwrap();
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
        assert!(hub.snapshot().apps().iter().all(|app| app.load().is_none()));

        login.send(&status(3, 0.5)).unwrap();
        draining.send(&status(1, 0.25)).unwrap();
        for account_id in 1..=3 {
            draining.send(&Message::Here { id: HostedId::Client(account_id) }).unwrap();
        }
        draining.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let Some(Message::Host { request_id, .. }) = next_message(&draining) else { panic!("not asked") };
        draining.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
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
        assert_eq!((login_snapshot.players(), login_snapshot.load()), (3, Some(0.5)));
        let draining_snapshot = apps.iter().find(|app| app.state() == HubAppState::Draining).unwrap();
        assert_eq!((draining_snapshot.players(), draining_snapshot.load()), (1, Some(0.25)));
        assert_eq!((draining_snapshot.arriving_clients(), snapshot.routed_clients()), (2, 3));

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
        draining.send(&place(7, client(2))).unwrap();

        // No other base app registered: told at once, the draining one too.
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app: None }));
        let reply = Message::Placed { request_id: 7, base_app: None };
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

        let Some(Message::Host { request_id, state: HostedState::Global(global) }) = next_message(&idle) else {
            panic!("not asked to host");
        };
        assert_eq!((global.name.as_str(), global.app_state.len()), ("training", 0));
        idle.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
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

        host.send(&Message::Here { id: training() }).unwrap();
        host.send(&Message::Here { id: HostedId::Client(1) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        hub.settling_until = Instant::now();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&host), Some(global_call(1)));

        let call = Message::Call { id: HostedId::Client(1), data: vec![7] };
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
        let Some(Message::Host { request_id, .. }) = next_message(&base) else { panic!("not asked") };
        base.send(&Message::Hosted { request_id, base_app: None }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), None);

        base.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Host { request_id, .. }) = next_message(&base) else { panic!("not asked") };
        base.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), Some(global_call(2)));

        base.send(&Message::Gone { id: training() }).unwrap();
        base.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert!(matches!(next_message(&base), Some(Message::Host { .. })));

    }

    /// A placed global is hosted from its state, the placing base app told, and one of
    /// a name taken is refused.
    #[test]
    fn placed_global() {

        let listener = listener();
        let base = base_app(&listener);
        let mut hub = settled_hub(listener);

        base.send(&status(0, 0.0)).unwrap();
        let place = Message::Place {
            request_id: 4,
            state: HostedState::Global(GlobalState { name: "battle".to_string(), app_state: vec![9] }),
            beside: None,
        };
        base.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);

        let Some(Message::Host { request_id, state: HostedState::Global(global) }) = next_message(&base) else {
            panic!("not asked");
        };
        assert_eq!(global.app_state, [9]);
        base.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), Some(Message::Placed { request_id: 4, base_app: Some(bind()) }));

        base.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&base), Some(Message::Placed { request_id: 4, base_app: None }));

    }

    /// A base app's status, of this many players and this load, bound nowhere.
    fn status(players: u32, load: f32) -> Message {
        Message::Status { players, load }
    }

    /// A call for the `training` global, with this byte as its data.
    fn global_call(data: u8) -> Message {
        Message::Call { id: training(), data: vec![data] }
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
        draining.send(&place(5, client(4))).unwrap();
        assert_eq!(settle(&mut hub), None);

        // The other base app hosts it, the draining one gets the reply.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        answer(&free, base_app);
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app }));
        let reply = Message::Placed { request_id: 5, base_app };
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

        let place = Message::Place {
            request_id: 1,
            state: HostedState::Global(GlobalState { name: "battle:7".to_string(), app_state: Vec::new() }),
            beside: None,
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Host { request_id, .. }) = next_message(&host) else { panic!("not asked") };
        host.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&placing), Some(Message::Placed { request_id: 1, base_app: Some(bind()) }));

        let mut fighter = client(5);
        fighter.app_state = vec![3];
        let place = Message::Place {
            request_id: 2,
            state: HostedState::Client(fighter),
            beside: Some("battle:7".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Host { request_id, state: HostedState::Client(hosted) }) = next_message(&host) else {
            panic!("not asked");
        };
        assert_eq!(hosted.app_state, [3]);

        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        host.send(&Message::Hosted { request_id, base_app }).unwrap();
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app }));
        assert_eq!(placed(&placing), Some(Message::Placed { request_id: 2, base_app }));

        let place = Message::Place {
            request_id: 3,
            state: HostedState::Client(client(6)),
            beside: Some("battle:8".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), Some(LinkHubEvent::ClientPlaced { base_app: None }));
        assert_eq!(placed(&placing), Some(Message::Placed { request_id: 3, base_app: None }));

    }

}
