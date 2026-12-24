//! The hub of a cluster: every app links with it, and it knows where everything is. It
//! registers the base apps, has them host the clients and the globals the apps ask it to
//! place, each on the least loaded, and routes the calls for them, see the [`super`]
//! module. It answers observers with what it knows, see its "Observing".

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use std::net::SocketAddrV4;
use std::{io, mem};

use mio::{Events, Interest, Poll, Registry, Token};
use tracing::{debug, info, warn};
use rand::seq::SliceRandom;
use mio::event::Source;

use super::{
    GlobalState, HostedId, HostedState, HubAppId, HubAppSnapshot, HubAppState, HubGlobalSnapshot,
    HubListener, HubSnapshot, HubStreamEvent, Message, Role, HUB_POLL,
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
/// [`Self::run`]; one doing more besides, starting base apps say, registers it with its own
/// [`Poll`] and calls [`Self::next_event`].
#[derive(Debug)]
pub struct Hub {
    /// The links with the apps.
    hub_listener: HubListener,
    /// The apps linked with it.
    apps: HashMap<HubAppId, LinkedApp>,
    /// The registered base apps.
    base_apps: HashMap<HubAppId, AppStatus>,
    /// The base apps that unregistered but keep their link while they drain, as they
    /// last told their status.
    draining: HashMap<HubAppId, AppStatus>,
    /// The id the next request to a base app gets, wrapping around.
    next_request_id: u32,
    /// What is being hosted, by the id of the request waiting for a reply.
    hostings: HashMap<u32, Hosting>,
    /// Where each client and global is, where its calls go.
    routes: HashMap<HostedId, Route>,
    /// The clients now hosted by another base app that each one hasn't said gone yet, by
    /// account id.
    leaving: HashMap<HubAppId, HashSet<u64>>,
    /// Until when it learns what the base apps host already, see [`SETTLE_WAIT`].
    settling_until: Instant,
    /// The calls held meanwhile for the globals it doesn't know, oldest first.
    settling_calls: Vec<SettlingCall>,
    /// What happened to the clients, see [`Self::poll`].
    events: VecDeque<HubEvent>,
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
    app_id: HubAppId,
    /// The base apps left to ask if this one does not host it, the least loaded last.
    app_ids: Vec<HubAppId>,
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
        /// The app.
        app_id: HubAppId,
        /// The id of its request.
        request_id: u32,
    },
}

/// Where a client or a global is.
#[derive(Debug)]
enum Route {
    /// On this base app. A client hosted by another keeps this route until it
    /// is.
    Hosted(HubAppId),
    /// Nowhere yet, a global being hosted, see [`Hub::hostings`].
    BeingHosted {
        /// The calls for it, held until it is, oldest first.
        calls: Vec<Vec<u8>>,
        /// The base app moving it to another one, which keeps it if none takes it, none
        /// for a global that isn't hosted yet.
        from: Option<HubAppId>,
    },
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
/// [`Hub::next_event`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HubEvent {
    /// A client was placed on a base app, or on none, the app placing it told so.
    ClientPlaced {
        /// The address of the base app hosting it, as it is told it, none if none does.
        base_app: Option<SocketAddrV4>,
    },
}

impl Hub {

    /// The hub of the apps linking with this listener, none yet.
    pub fn new(hub_listener: HubListener) -> Self {
        Self {
            hub_listener,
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

    /// Run the hub alone, until it fails to wait on its links.
    pub fn run(mut self) -> io::Result<()> {

        let mut poll = Poll::new()?;
        let mut poll_events = Events::with_capacity(64);
        poll.registry().register(&mut self, Token(0), Interest::READABLE)?;

        loop {

            while let Some(event) = self.next_event() {
                debug!("Placed a client: {event:?}");
            }

            match poll.poll(&mut poll_events, Some(HUB_POLL)) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => {}
            }

        }

    }

    // -- Base apps --

    /// Whether the base app of this process is registered: it runs, and doesn't drain.
    pub fn is_registered(&self, process_id: u32) -> bool {
        self.base_apps.keys()
            .filter_map(|app_id| self.apps.get(app_id))
            .any(|app| app.process_id == process_id)
    }

    /// The next event, if any.
    ///
    /// It never blocks, and must be called until it gives none before waiting on the
    /// [`Poll`] the hub is registered with, see [`HubListener::next_event`], and again every
    /// [`HUB_POLL`], for what it waits for no longer.
    pub fn next_event(&mut self) -> Option<HubEvent> {

        while let Some(event) = self.hub_listener.next_event() {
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
            debug!(app_id = ?hosting.app_id, id = %hosting.state.id(), "Failed to host: no answer in time");
            self.ask_next_host(hosting.state, hosting.origin, hosting.app_ids);
        }

        self.drop_silent_apps(now);

        self.events.pop_front()

    }

    /// Handle an event of its links: registering, unregistering, and the replies and
    /// requests of the base apps.
    fn handle(&mut self, event: HubStreamEvent<HubAppId>) {
        match event {
            HubStreamEvent::Linked(_) => {}
            HubStreamEvent::Message(app_id, Message::Hello { role: Some(role), bind, process_id }) => {
                self.apps.insert(app_id, LinkedApp {
                    role,
                    bind,
                    process_id,
                    status: None,
                });
            }
            HubStreamEvent::Message(app_id, Message::Status { players, load }) => {
                self.learn_status(app_id, AppStatus { players, load, told_at: Instant::now() });
            }
            // No longer picked, it keeps its link and its clients.
            HubStreamEvent::Message(app_id, Message::Drain) => {
                self.unregister(app_id);
                self.start_draining(app_id);
            }
            HubStreamEvent::Unlinked(app_id) => {
                self.unlinked(app_id);
            }
            HubStreamEvent::Message(app_id, Message::Place { request_id, state, beside }) => {
                self.place(app_id, request_id, state, beside);
            }
            HubStreamEvent::Message(_, Message::Hosted { request_id, base_app }) => {
                if let Some(hosting) = self.hostings.remove(&request_id) {
                    match base_app {
                        Some(base_app) => self.hosted(&hosting, base_app),
                        None => self.ask_next_host(hosting.state, hosting.origin, hosting.app_ids),
                    }
                }
            }
            HubStreamEvent::Message(_, Message::Call { id, data }) => {
                self.call(id, data);
            }
            HubStreamEvent::Message(app_id, Message::Here { id }) => {
                self.here(app_id, id);
            }
            HubStreamEvent::Message(app_id, Message::Gone { id }) => {
                self.gone(app_id, id);
            }
            HubStreamEvent::Message(app_id, Message::Snapshot) => {
                self.answer_observer(app_id);
            }
            HubStreamEvent::Message(app_id, message) => {
                warn!(?app_id, "Received an unexpected message from an app: {message:?}");
            }
        }
    }

    /// Keep the status of this app, registering it if it is a base app that wasn't, unless
    /// it drains.
    fn learn_status(&mut self, app_id: HubAppId, status: AppStatus) {

        let Some(app) = self.apps.get_mut(&app_id) else { return };
        if !app.role.hosts_clients() {
            app.status = Some(status);
            return;
        }

        if let Some(draining) = self.draining.get_mut(&app_id) {
            *draining = status;
            return;
        }

        if !self.base_apps.contains_key(&app_id) {
            info!(?app_id, players = status.players, load = status.load, "Registered a base app");
        }

        self.base_apps.insert(app_id, status);

    }

    /// Unregister this base app, draining while it keeps its link, asking the next base
    /// app for what it was asked to host.
    fn unregister(&mut self, app_id: HubAppId) {

        if let Some(base_app) = self.base_apps.remove(&app_id) {
            info!(?app_id, "Unregistered a base app");
            self.draining.insert(app_id, base_app);
        }

        let request_ids = self.hostings.iter()
            .filter(|(_, hosting)| hosting.app_id == app_id)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in request_ids {
            let hosting = self.hostings.remove(&request_id).unwrap();
            self.ask_next_host(hosting.state, hosting.origin, hosting.app_ids);
        }

    }

    /// This base app drains, even if it never registered with this hub, started since say.
    fn start_draining(&mut self, app_id: HubAppId) {
        if self.apps.get(&app_id).is_some_and(|app| app.role.hosts_clients()) {
            self.draining.entry(app_id).or_insert_with(|| AppStatus {
                players: 0,
                load: 0.0,
                told_at: Instant::now(),
            });
        }
    }

    /// The link of this app closed: it is forgotten, with all it hosted, which every other
    /// base app is told is lost, draining ones too.
    fn unlinked(&mut self, app_id: HubAppId) {

        self.unregister(app_id);
        self.apps.remove(&app_id);
        self.draining.remove(&app_id);
        self.leaving.remove(&app_id);

        let mut lost = self.routes
            .extract_if(|_, route| matches!(route, Route::Hosted(host) if *host == app_id))
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        lost.sort();

        for id in lost {
            self.lost(app_id, id);
        }

    }

    /// This is gone with this base app, unlinked: every other one is told, draining ones
    /// too.
    fn lost(&mut self, app_id: HubAppId, id: HostedId) {

        if let HostedId::Global(name) = &id {
            warn!(?app_id, name, "Lost a global: its base app unlinked");
        }

        let message = Message::Lost { id };
        for &other in self.base_apps.keys().chain(self.draining.keys()) {
            if let Err(e) = self.hub_listener.send(other, &message) {
                debug!(app_id = ?other, "Failed to tell a base app what is lost: {e}");
            }
        }

    }

    /// Drop the apps silent for [`SILENCE_WAIT`], closing their link: one that wasn't
    /// frozen for good links again. Those that never told their status, starting say, or
    /// observers, may stay silent.
    fn drop_silent_apps(&mut self, now: Instant) {

        let silent = self.apps.iter()
            .filter(|(app_id, app)| self.status(**app_id, app)
                .is_some_and(|status| now.saturating_duration_since(status.told_at) >= SILENCE_WAIT))
            .map(|(&app_id, _)| app_id)
            .collect::<Vec<_>>();

        for app_id in silent {
            warn!(?app_id, "Dropped an app: silent for too long");
            self.hub_listener.unlink(app_id);
            self.unlinked(app_id);
        }

    }

    /// The status this app last told, if any.
    fn status<'a>(&'a self, app_id: HubAppId, app: &'a LinkedApp) -> Option<&'a AppStatus> {
        self.base_apps.get(&app_id)
            .or_else(|| self.draining.get(&app_id))
            .or(app.status.as_ref())
    }

    /// Its registered base apps, the most loaded first, to be asked from the
    /// last: by load, then by players, those alike in a random order.
    fn base_apps_by_load(&self) -> Vec<HubAppId> {

        let mut app_ids = self.base_apps.keys().copied().collect::<Vec<_>>();
        app_ids.shuffle(&mut rand::thread_rng());
        app_ids.sort_by(|a, b| {
            let a = &self.base_apps[a];
            let b = &self.base_apps[b];
            b.load.total_cmp(&a.load).then(b.players.cmp(&a.players))
        });

        app_ids

    }

    // -- Clients and globals --

    /// An app places a client or a global, as its request of this id: on the base app
    /// hosting the global of the name it goes beside, else on the least loaded registered
    /// base app, a draining one, unregistered, never on itself. A global may only have the
    /// name of another if its own base app places it, which moves it to another one: a
    /// name taken otherwise is placed nowhere.
    fn place(&mut self, app_id: HubAppId, request_id: u32, state: HostedState, beside: Option<String>) {

        let origin = HostingOrigin::Placement { app_id, request_id };
        let id = state.id();
        let mut app_ids = match beside {
            Some(name) => self.host_app(&HostedId::Global(name)).into_iter().collect(),
            None => self.base_apps_by_load(),
        };

        if matches!(id, HostedId::Global(_)) {

            let from = self.host_app(&id);
            if self.routes.contains_key(&id) && from != Some(app_id) {
                debug!(?app_id, %id, "Refused to place a global: one has its name");
                self.answer_placement(origin, None);
                return;
            }

            if from.is_some() {
                app_ids.retain(|&other| other != app_id);
            }
            self.routes.insert(id, Route::BeingHosted { calls: Vec::new(), from });

        }

        self.ask_next_host(state, origin, app_ids);

    }

    /// The base app hosting this, if one does.
    fn host_app(&self, id: &HostedId) -> Option<HubAppId> {
        match self.routes.get(id)? {
            Route::Hosted(app_id) => Some(*app_id),
            Route::BeingHosted { .. } => None,
        }
    }

    /// Ask the next of these base apps to host this, or once none is left, give up, see
    /// [`Self::unhosted`]. A base app it fails to send to is unregistered, its link closed.
    fn ask_next_host(&mut self, state: HostedState, origin: HostingOrigin, mut app_ids: Vec<HubAppId>) {

        while let Some(app_id) = app_ids.pop() {

            let request_id = self.next_request_id;
            self.next_request_id = self.next_request_id.wrapping_add(1);

            let message = Message::Host { request_id, state: state.clone() };
            if let Err(e) = self.hub_listener.send(app_id, &message) {
                debug!(?app_id, id = %state.id(), "Failed to ask a base app to host: {e}");
                if self.base_apps.remove(&app_id).is_some() {
                    info!(?app_id, "Unregistered a base app: unlinked");
                }
                continue;
            }

            let deadline = Instant::now() + REPLY_WAIT;
            self.hostings.insert(request_id, Hosting {
                state,
                origin,
                app_id,
                app_ids,
                deadline,
            });
            return;

        }

        self.unhosted(state.id(), origin);

    }

    /// This was hosted, by the base app at this address: its calls go there from now on,
    /// those held first, and who placed it is told.
    fn hosted(&mut self, hosting: &Hosting, base_app: SocketAddrV4) {

        let app_id = hosting.app_id;
        let id = hosting.state.id();

        // A proxy's client has no account, and gets no calls.
        let route =
            if id == HostedId::Client(0) {
                None
            } else {
                self.route(app_id, id.clone())
            };

        if let Some(Route::BeingHosted { calls, from }) = route {
            info!(?app_id, ?from, %id, "Hosted a global");
            for data in calls {
                self.send_call(app_id, id.clone(), data);
            }
        }

        if let HostedState::Client(client) = &hosting.state {
            debug!(?app_id, addr = %client.addr, %base_app, "Placed a client");
            self.events.push_back(HubEvent::ClientPlaced { base_app: Some(base_app) });
        }

        self.answer_placement(hosting.origin, Some(base_app));

    }

    /// This is on this base app from now on: a client that was on another is leaving it.
    /// Where it was, if anywhere.
    fn route(&mut self, app_id: HubAppId, id: HostedId) -> Option<Route> {

        let before = self.routes.insert(id.clone(), Route::Hosted(app_id));

        if let HostedId::Client(account_id) = id {
            if let Some(Route::Hosted(host)) = before {
                self.leaving.entry(host).or_default().insert(account_id);
            }
            if let Some(leaving) = self.leaving.get_mut(&app_id) {
                leaving.remove(&account_id);
            }
        }

        before

    }

    /// No base app hosts this: a client stays where it was, a global too if its base app was
    /// moving it, see [`Self::kept`], else it is dropped with the calls held for it. Who
    /// placed it is told, before the calls held come to the base app keeping it.
    fn unhosted(&mut self, id: HostedId, origin: HostingOrigin) {

        self.answer_placement(origin, None);

        match &id {
            HostedId::Client(_) => {
                debug!(%id, "Failed to place a client: no base app hosts it");
                self.events.push_back(HubEvent::ClientPlaced { base_app: None });
            }
            HostedId::Global(name) => {
                match self.routes.remove(&id) {
                    Some(Route::BeingHosted { calls, from: Some(from) }) => {
                        self.kept(from, id, calls);
                    }
                    Some(Route::BeingHosted { calls, from: None }) => {
                        warn!(name, calls = calls.len(), "Dropped a global: no base app hosts it");
                    }
                    Some(Route::Hosted(_)) |
                    None => {}
                }
            }
        }

    }

    /// No other base app took the global this one was moving: it still hosts it, and gets
    /// the calls held meanwhile. It is lost if it unlinked since.
    fn kept(&mut self, app_id: HubAppId, id: HostedId, calls: Vec<Vec<u8>>) {

        if !self.apps.contains_key(&app_id) {
            self.lost(app_id, id);
            return;
        }

        debug!(?app_id, %id, "Failed to move a global: no other base app hosts it");
        self.routes.insert(id.clone(), Route::Hosted(app_id));
        for data in calls {
            self.send_call(app_id, id.clone(), data);
        }

    }

    /// Answer the app that placed something, if one did: hosted by the base app at this
    /// address, or by none.
    fn answer_placement(&mut self, origin: HostingOrigin, base_app: Option<SocketAddrV4>) {
        if let HostingOrigin::Placement { app_id, request_id } = origin {
            if let Err(e) = self.hub_listener.send(app_id, &Message::Placed { request_id, base_app }) {
                debug!(?app_id, "Failed to answer an app placing something: {e}");
            }
        }
    }

    /// Send a call to the base app hosting what it is for. If none does, a client's is
    /// dropped, and a global is hosted from no state, once settled, its calls held until
    /// it is.
    fn call(&mut self, id: HostedId, data: Vec<u8>) {

        match self.routes.get_mut(&id) {
            Some(Route::Hosted(app_id)) => {
                let app_id = *app_id;
                self.send_call(app_id, id, data);
                return;
            }
            Some(Route::BeingHosted { calls, .. }) => {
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
                let app_ids = self.base_apps_by_load();
                self.routes.insert(id, Route::BeingHosted { calls: vec![data], from: None });
                self.ask_next_host(state, HostingOrigin::Call, app_ids);
            }
        }

    }

    /// Send a call to this base app, hosting what it is for.
    fn send_call(&mut self, app_id: HubAppId, id: HostedId, data: Vec<u8>) {
        if let Err(e) = self.hub_listener.send(app_id, &Message::Call { id, data }) {
            debug!(?app_id, "Failed to send a call to a base app: {e}");
        }
    }

    /// This base app hosts this, for another hub or since before it linked. A client is
    /// where it was hosted last, but a global stays where it is known, or being hosted.
    fn here(&mut self, app_id: HubAppId, id: HostedId) {

        if let HostedId::Global(name) = &id {
            if let Some(route) = self.routes.get(&id) {
                if !matches!(route, Route::Hosted(host) if *host == app_id) {
                    warn!(?app_id, name, "Ignored a global: another base app hosts it");
                }
                return;
            }
            info!(?app_id, name, "Learned of a global");
        }

        self.route(app_id, id);

    }

    /// This base app no longer hosts this: forgotten if it was there, a client maybe gone
    /// elsewhere already. The next call for a global hosts it again.
    fn gone(&mut self, app_id: HubAppId, id: HostedId) {

        if self.host_app(&id) == Some(app_id) {
            self.routes.remove(&id);
            if let HostedId::Global(name) = &id {
                info!(?app_id, name, "Dropped a global");
            }
        }

        if let HostedId::Client(account_id) = id {
            if let Some(leaving) = self.leaving.get_mut(&app_id) {
                leaving.remove(&account_id);
            }
        }

    }

    // -- Observing --

    /// Answer this observer with what it knows.
    fn answer_observer(&mut self, app_id: HubAppId) {
        if let Err(e) = self.hub_listener.send(app_id, &Message::Snapshoted { snapshot: self.snapshot() }) {
            debug!(?app_id, "Failed to answer an observer: {e}");
        }
    }

    /// What it knows: its apps by id, but the observers, its globals by name, and how
    /// many clients it routes calls to.
    pub fn snapshot(&self) -> HubSnapshot {

        let mut apps = self.apps.iter()
            .filter(|(_, app)| app.role != Role::Observer)
            .map(|(&app_id, app)| self.app_snapshot(app_id, app))
            .collect::<Vec<_>>();

        apps.sort_by_key(HubAppSnapshot::id);

        let mut globals = self.routes.iter()
            .filter_map(|(id, route)| match (id, route) {
                (HostedId::Global(name), Route::Hosted(app_id)) => {
                    Some(HubGlobalSnapshot::new(name.clone(), Some(*app_id), 0))
                }
                (HostedId::Global(name), Route::BeingHosted { calls, .. }) => {
                    Some(HubGlobalSnapshot::new(name.clone(), None, calls.len() as u32))
                }
                (HostedId::Client(_), _) => None,
            })
            .collect::<Vec<_>>();

        globals.sort_by(|a, b| a.name().cmp(b.name()));

        let routed_clients = self.routes.len() - globals.len();
        HubSnapshot::new(self.hub_listener.addr(), apps, globals, routed_clients as u32)

    }

    /// This app, of this id, with the status it last told, if any.
    fn app_snapshot(&self, app_id: HubAppId, app: &LinkedApp) -> HubAppSnapshot {

        let status = self.status(app_id, app);
        let state =
            if self.base_apps.contains_key(&app_id) {
                HubAppState::Registered
            } else if self.draining.contains_key(&app_id) {
                HubAppState::Draining
            } else {
                HubAppState::Linked
            };

        let players = status.map_or(0, |status| status.players);
        let routed_clients = self.routes.iter()
            .filter(|(id, _)| matches!(id, HostedId::Client(_)))
            .filter(|(_, route)| matches!(route, Route::Hosted(host) if *host == app_id))
            .count() as u32;
        let left_clients = self.leaving.get(&app_id).map_or(0, HashSet::len) as u32;

        // The clients asked to be hosted, by this base app, and by another than this one,
        // where they still are.
        let asked_here = self.hostings.values()
            .filter(|hosting| hosting.app_id == app_id && matches!(hosting.state, HostedState::Client(_)))
            .count() as u32;
        let asked_elsewhere = self.hostings.values()
            .filter(|hosting| hosting.app_id != app_id && matches!(hosting.state, HostedState::Client(_)))
            .filter(|hosting| self.host_app(&hosting.state.id()) == Some(app_id))
            .count() as u32;

        // Its players are those routed to it that logged in, and those routed elsewhere
        // that haven't left yet.
        let logged_in_clients = players.saturating_sub(left_clients);

        HubAppSnapshot::new(
            app_id,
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

impl Source for Hub {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.hub_listener.register(registry, token, interests)
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.hub_listener.reregister(registry, token, interests)
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.hub_listener.deregister(registry)
    }

}


#[cfg(test)]
mod tests {

    use crate::hub::{ClientState, HubStream};
    use crate::hub::tests::link;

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

    /// How many clients the app of this id has, arriving and leaving, in the hub's
    /// snapshot.
    fn moving(hub: &Hub, app_id: u64) -> (u32, u32, u32) {
        let snapshot = hub.snapshot();
        let app = snapshot.apps().iter().find(|app| app.id() == HubAppId(app_id)).unwrap();
        (app.players(), app.arriving_clients(), app.leaving_clients())
    }

    /// A client placed on another base app is leaving the first and arriving at the other,
    /// from the hub asking it until each says otherwise.
    #[test]
    fn moving_client() {

        let mut listener = listener();
        let mut from = base_app(&mut listener);
        let mut to = base_app(&mut listener);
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
        answer(&mut to, base_app);
        assert_eq!(settle(&mut hub), Some(HubEvent::ClientPlaced { base_app }));
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((1, 0, 1), (0, 1, 0)));

        from.send(&Message::Gone { id: HostedId::Client(1) }).unwrap();
        from.send(&status(0, 0.5)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((0, 0, 0), (0, 1, 0)));

        to.send(&status(1, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!((moving(&hub, 0), moving(&hub, 1)), ((0, 0, 0), (1, 0, 0)));

    }

    /// A hub listener on the loopback, on any free port.
    fn listener() -> HubListener {
        HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap()
    }

    /// The hub of this hub listener, settled already.
    fn settled_hub(listener: HubListener) -> Hub {
        let mut hub = Hub::new(listener);
        hub.settling_until = Instant::now();
        hub
    }

    /// A base app linked with this hub listener.
    fn base_app(listener: &mut HubListener) -> HubStream {
        app(listener, Role::Base)
    }

    /// Where the apps are bound.
    fn bind() -> SocketAddrV4 {
        "127.0.0.1:20016".parse().unwrap()
    }

    /// An app of this role linked with this hub listener.
    fn app(listener: &mut HubListener, role: Role) -> HubStream {
        let mut stream = HubStream::connect(listener.addr(), role, Some(bind())).unwrap();
        link(listener, &mut stream);
        assert_eq!(stream.event_timeout(SETTLE * 10), Some(HubStreamEvent::Linked(())));
        assert!(matches!(next_message(&mut stream), Some(Message::Hello { .. })));
        stream
    }

    /// The hub's next event, waited for no longer than [`SETTLE`].
    fn settle(hub: &mut Hub) -> Option<HubEvent> {

        let deadline = Instant::now() + SETTLE;
        while Instant::now() < deadline {
            if let Some(event) = hub.next_event() {
                return Some(event);
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        None

    }

    /// The next message this base app receives, waited for no longer than [`SETTLE`].
    fn next_message(stream: &mut HubStream) -> Option<Message> {
        match stream.event_timeout(SETTLE)? {
            HubStreamEvent::Message((), message) => Some(message),
            _ => None,
        }
    }

    /// Answer every `Host` of this base app, hosting the client if it's the given
    /// answer.
    fn answer(stream: &mut HubStream, base_app: Option<SocketAddrV4>) {
        while let Some(message) = next_message(stream) {
            if let Message::Host { request_id, .. } = message {
                stream.send(&Message::Hosted { request_id, base_app }).unwrap();
            }
        }
    }

    /// The reply this base app gets to its `Place`.
    fn placed(stream: &mut HubStream) -> Option<Message> {
        std::iter::from_fn(|| next_message(stream))
            .find(|message| matches!(message, Message::Placed { .. }))
    }

    /// A base app that goes silent is dropped with its globals, one that never told its
    /// status is kept, and a draining one telling its status isn't registered again.
    #[test]
    fn silent_apps() {

        let mut listener = listener();
        let mut base = base_app(&mut listener);
        let mut starting = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        base.send(&status(1, 0.5)).unwrap();
        base.send(&Message::Here { id: training() }).unwrap();
        base.send(&Message::Drain).unwrap();
        base.send(&status(2, 0.25)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert!(hub.base_apps.is_empty());
        assert_eq!((hub.apps.len(), hub.routes.len()), (2, 1));

        let status = hub.draining.values_mut().next().unwrap();
        assert_eq!(status.players, 2);
        status.told_at -= SILENCE_WAIT;
        assert_eq!(settle(&mut hub), None);
        assert_eq!((hub.apps.len(), hub.routes.len()), (1, 0));
        assert_eq!(base.event_timeout(SETTLE), Some(HubStreamEvent::Unlinked(())));
        assert_eq!(starting.event_timeout(SETTLE), None);

    }

    /// What a base app hosted when its link closes is lost, the others being told, but not
    /// what it dropped.
    #[test]
    fn lost_with_base_app() {

        let mut listener = listener();
        let mut lost = base_app(&mut listener);
        let mut other = base_app(&mut listener);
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
        assert_eq!(next_message(&mut other), Some(Message::Lost { id: HostedId::Client(1) }));
        assert_eq!(next_message(&mut other), Some(Message::Lost { id: training() }));
        assert_eq!(next_message(&mut other), None);

    }

    /// A client placed by a login app is hosted by the base app taking it, whichever is
    /// asked first, and by none before any registered.
    #[test]
    fn login_client() {

        let mut listener = listener();
        let mut login = base_app(&mut listener);
        let mut full = base_app(&mut listener);
        let mut free = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        login.send(&place(1, client(1))).unwrap();
        assert_eq!(settle(&mut hub), Some(HubEvent::ClientPlaced { base_app: None }));
        assert_eq!(placed(&mut login), Some(Message::Placed { request_id: 1, base_app: None }));

        full.send(&status(0, 0.0)).unwrap();
        free.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        login.send(&place(2, client(2))).unwrap();
        let mut event = settle(&mut hub);
        for _ in 0..2 {
            if event.is_none() {
                answer(&mut full, None);
                answer(&mut free, base_app);
                event = settle(&mut hub);
            }
        }
        assert_eq!(event, Some(HubEvent::ClientPlaced { base_app }));
        assert_eq!(placed(&mut login), Some(Message::Placed { request_id: 2, base_app }));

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

        let mut listener = listener();
        let mut caller = base_app(&mut listener);
        let mut host = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        host.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        caller.send(&place(1, client(5))).unwrap();
        assert_eq!(settle(&mut hub), None);
        answer(&mut host, base_app);
        assert_eq!(settle(&mut hub), Some(HubEvent::ClientPlaced { base_app }));

        let call = Message::Call { id: HostedId::Client(1), data: vec![7, 8] };
        caller.send(&Message::Gone { id: HostedId::Client(1) }).unwrap();
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut host), Some(call.clone()));

        host.send(&Message::Gone { id: HostedId::Client(1) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut host), None);

    }

    /// An observer gets the apps by id, a login app that never registered and a base
    /// app kept as it drains, and the globals with their hosts, but not itself.
    #[test]
    fn observed() {

        let mut listener = listener();
        let mut login = app(&mut listener, Role::Login);
        let mut draining = base_app(&mut listener);
        let mut observer = app(&mut listener, Role::Observer);
        let mut hub = settled_hub(listener);
        assert!(hub.snapshot().apps().iter().all(|app| app.load().is_none()));

        login.send(&status(3, 0.5)).unwrap();
        draining.send(&status(1, 0.25)).unwrap();
        for account_id in 1..=3 {
            draining.send(&Message::Here { id: HostedId::Client(account_id) }).unwrap();
        }
        draining.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);

        let Some(Message::Host { request_id, .. }) = next_message(&mut draining) else { panic!("not asked") };
        draining.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        draining.send(&Message::Drain).unwrap();
        assert_eq!(settle(&mut hub), None);

        observer.send(&Message::Snapshot).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Snapshoted { snapshot }) = next_message(&mut observer) else { panic!("not answered") };
        assert_eq!(snapshot.listen(), hub.hub_listener.addr());

        let apps = snapshot.apps();
        assert_eq!(apps.len(), 2);
        let login_snapshot = apps.iter().find(|app| app.state() == HubAppState::Linked).unwrap();
        assert_eq!(login_snapshot.role(), Role::Login);
        assert_eq!(login_snapshot.bind(), Some(bind()));
        assert_eq!((login_snapshot.players(), login_snapshot.load()), (3, Some(0.5)));
        let draining_snapshot = apps.iter().find(|app| app.state() == HubAppState::Draining).unwrap();
        assert_eq!((draining_snapshot.players(), draining_snapshot.load()), (1, Some(0.25)));
        assert_eq!((draining_snapshot.arriving_clients(), snapshot.routed_clients()), (2, 3));

        let global = HubGlobalSnapshot::new("training".to_string(), Some(draining_snapshot.id()), 0);
        assert_eq!(snapshot.globals(), [global]);

        // Once unlinked, the draining one is gone, its global with it.
        drop(draining);
        assert_eq!(settle(&mut hub), None);
        assert_eq!(hub.snapshot().apps().len(), 1);
        assert!(hub.snapshot().globals().is_empty());

    }

    #[test]
    fn unplaced_client() {

        let mut listener = listener();
        let mut draining = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        draining.send(&status(1, 0.0)).unwrap();
        draining.send(&Message::Drain).unwrap();
        draining.send(&place(7, client(2))).unwrap();

        // No other base app registered: told at once, the draining one too.
        assert_eq!(settle(&mut hub), Some(HubEvent::ClientPlaced { base_app: None }));
        let reply = Message::Placed { request_id: 7, base_app: None };
        assert_eq!(placed(&mut draining), Some(reply));

    }

    /// A global's calls, held while the least loaded base app hosts it, which a busier
    /// one refusing to doesn't change: given in order once hosted, then right away.
    #[test]
    fn held_global_calls() {

        let mut listener = listener();
        let mut busy = base_app(&mut listener);
        let mut idle = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        busy.send(&status(5, 0.5)).unwrap();
        idle.send(&status(1, 0.1)).unwrap();
        assert_eq!(settle(&mut hub), None);

        busy.send(&global_call(1)).unwrap();
        busy.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut busy), None);

        let Some(Message::Host { request_id, state: HostedState::Global(global) }) = next_message(&mut idle) else {
            panic!("not asked to host");
        };
        assert_eq!((global.name.as_str(), global.app_state.len()), ("training", 0));
        idle.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut idle), Some(global_call(1)));
        assert_eq!(next_message(&mut idle), Some(global_call(2)));

        busy.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut idle), Some(global_call(3)));

    }

    /// A hub just started holds the calls for a global it doesn't know, then sends them
    /// to the base app that told it hosts it, a client's call going the same way.
    #[test]
    fn started_again() {

        let mut listener = listener();
        let mut caller = base_app(&mut listener);
        let mut host = base_app(&mut listener);
        let mut hub = Hub::new(listener);

        caller.send(&status(0, 0.0)).unwrap();
        caller.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut caller), None);

        host.send(&Message::Here { id: training() }).unwrap();
        host.send(&Message::Here { id: HostedId::Client(1) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        hub.settling_until = Instant::now();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut host), Some(global_call(1)));

        let call = Message::Call { id: HostedId::Client(1), data: vec![7] };
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut host), Some(call));

    }

    /// A global refused by every base app is dropped with its calls, the next call
    /// asking again. Dropped by its base app, the next call hosts it again.
    #[test]
    fn dropped_global() {

        let mut listener = listener();
        let mut base = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        base.send(&status(0, 0.0)).unwrap();
        base.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Host { request_id, .. }) = next_message(&mut base) else { panic!("not asked") };
        base.send(&Message::Hosted { request_id, base_app: None }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut base), None);

        base.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Host { request_id, .. }) = next_message(&mut base) else { panic!("not asked") };
        base.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut base), Some(global_call(2)));

        base.send(&Message::Gone { id: training() }).unwrap();
        base.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert!(matches!(next_message(&mut base), Some(Message::Host { .. })));

    }

    /// A placed global is hosted from its state, the placing base app told, and one of
    /// a name taken is refused.
    #[test]
    fn placed_global() {

        let mut listener = listener();
        let mut base = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        base.send(&status(0, 0.0)).unwrap();
        let place = Message::Place {
            request_id: 4,
            state: HostedState::Global(GlobalState { name: "battle".to_string(), app_state: vec![9] }),
            beside: None,
        };
        base.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);

        let Some(Message::Host { request_id, state: HostedState::Global(global) }) = next_message(&mut base) else {
            panic!("not asked");
        };
        assert_eq!(global.app_state, [9]);
        base.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut base), Some(Message::Placed { request_id: 4, base_app: Some(bind()) }));

        base.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut base), Some(Message::Placed { request_id: 4, base_app: None }));

    }

    /// A draining base app moves its global to another one, its calls held meanwhile. If
    /// none takes it, it keeps it and gets them, told so first, and if it is gone by then,
    /// the global is lost.
    #[test]
    fn moved_global() {

        let mut listener = listener();
        let mut from = base_app(&mut listener);
        let mut to = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        from.send(&Message::Here { id: training() }).unwrap();
        from.send(&status(1, 0.0)).unwrap();
        from.send(&Message::Drain).unwrap();
        to.send(&status(0, 0.5)).unwrap();
        assert_eq!(settle(&mut hub), None);

        // Refused.
        from.send(&move_training(1)).unwrap();
        from.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let request_id = asked_to_move(&mut to);
        to.send(&Message::Hosted { request_id, base_app: None }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut from), Some(Message::Placed { request_id: 1, base_app: None }));
        assert_eq!(next_message(&mut from), Some(global_call(1)));

        // Taken, its former base app no longer hosting it changing nothing.
        from.send(&move_training(2)).unwrap();
        from.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let request_id = asked_to_move(&mut to);
        to.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut from), Some(Message::Placed { request_id: 2, base_app: Some(bind()) }));
        assert_eq!(next_message(&mut to), Some(global_call(2)));
        from.send(&Message::Gone { id: training() }).unwrap();
        from.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut to), Some(global_call(3)));

        // Not its own to move, then moved by one gone before the answer.
        from.send(&move_training(3)).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut from), Some(Message::Placed { request_id: 3, base_app: None }));
        let mut last = base_app(&mut hub.hub_listener);
        last.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);
        to.send(&move_training(4)).unwrap();
        assert_eq!(settle(&mut hub), None);
        let request_id = asked_to_move(&mut last);
        drop(to);
        assert_eq!(settle(&mut hub), None);
        last.send(&Message::Hosted { request_id, base_app: None }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut last), Some(Message::Lost { id: training() }));
        assert!(hub.routes.is_empty());

    }

    /// The request of this id moving the `training` global, with its state.
    fn move_training(request_id: u32) -> Message {
        Message::Place {
            request_id,
            state: HostedState::Global(GlobalState { name: "training".to_string(), app_state: vec![9] }),
            beside: None,
        }
    }

    /// The id of the request this base app gets to host the global moved, with its state.
    fn asked_to_move(stream: &mut HubStream) -> u32 {
        let Some(Message::Host { request_id, state: HostedState::Global(global) }) = next_message(stream) else {
            panic!("not asked");
        };
        assert_eq!(global.app_state, [9]);
        request_id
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

        let mut listener = listener();
        let mut draining = base_app(&mut listener);
        let mut free = base_app(&mut listener);
        let mut hub = settled_hub(listener);

        // Both registered before one drains, their links being apart.
        draining.send(&status(1, 0.0)).unwrap();
        free.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut hub), None);

        draining.send(&Message::Drain).unwrap();
        draining.send(&place(5, client(4))).unwrap();
        assert_eq!(settle(&mut hub), None);

        // The other base app hosts it, the draining one gets the reply.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        answer(&mut free, base_app);
        assert_eq!(settle(&mut hub), Some(HubEvent::ClientPlaced { base_app }));
        let reply = Message::Placed { request_id: 5, base_app };
        assert_eq!(placed(&mut draining), Some(reply));

    }


    /// A client placed by a global goes to the base app hosting it, with its state, and
    /// one placed by a global none hosts is placed nowhere.
    #[test]
    fn client_placed_by_global() {

        let mut listener = listener();
        let mut placing = base_app(&mut listener);
        let mut host = base_app(&mut listener);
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
        let Some(Message::Host { request_id, .. }) = next_message(&mut host) else { panic!("not asked") };
        host.send(&Message::Hosted { request_id, base_app: Some(bind()) }).unwrap();
        assert_eq!(settle(&mut hub), None);
        assert_eq!(next_message(&mut placing), Some(Message::Placed { request_id: 1, base_app: Some(bind()) }));

        let mut fighter = client(5);
        fighter.app_state = vec![3];
        let place = Message::Place {
            request_id: 2,
            state: HostedState::Client(fighter),
            beside: Some("battle:7".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), None);
        let Some(Message::Host { request_id, state: HostedState::Client(hosted) }) = next_message(&mut host) else {
            panic!("not asked");
        };
        assert_eq!(hosted.app_state, [3]);

        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        host.send(&Message::Hosted { request_id, base_app }).unwrap();
        assert_eq!(settle(&mut hub), Some(HubEvent::ClientPlaced { base_app }));
        assert_eq!(placed(&mut placing), Some(Message::Placed { request_id: 2, base_app }));

        let place = Message::Place {
            request_id: 3,
            state: HostedState::Client(client(6)),
            beside: Some("battle:8".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut hub), Some(HubEvent::ClientPlaced { base_app: None }));
        assert_eq!(placed(&mut placing), Some(Message::Placed { request_id: 3, base_app: None }));

    }

}
