//! The managing side of the links with the base apps, a login app's or a manager's: it
//! registers them, has them host the clients logging in, and places the clients a
//! draining one hands over, telling at once when no base app hosts one, for a manager to
//! start one for the next. It routes the calls for clients to the base apps hosting
//! them, see the [`super`] module's "Calls", and hosts the globals, routing their calls
//! too, see its "Globals".

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use std::net::SocketAddrV4;

use tracing::{debug, info, warn};
use rand::seq::SliceRandom;

use super::{ClientHost, LinkEvent, LinkId, LinkListener, Message};


/// How long it waits for a base app to answer a request, before asking another. Our
/// choice: a base app answers within a tick, a manager as soon as one of its own does,
/// leaving time to ask others before a client gives up, about 17 s after its first login
/// request, 10 requests 1 s apart, each waited for 8 s (BigWorld's
/// `LoginRequestProtocol`).
const REPLY_WAIT: Duration = Duration::from_secs(5);

/// The links of a login app or a manager with the base apps below, registered once they
/// tell their status.
#[derive(Debug)]
pub struct ManagerLinkListener {
    /// The links with the base apps below.
    link_listener: LinkListener,
    /// The registered base apps.
    base_apps: HashMap<LinkId, RegisteredBaseApp>,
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
    /// What happened to the clients, for the app owning it to be told, see
    /// [`Self::poll`].
    events: VecDeque<ManagerLinkEvent>,
}

/// A base app registered with a login app or a manager.
#[derive(Debug)]
struct RegisteredBaseApp {
    /// Its number of players.
    players: u32,
    /// How busy it is, see [`Message::Status`].
    load: f32,
    /// Where it is bound, none for a manager.
    bind: Option<SocketAddrV4>,
}

/// A client being hosted.
#[derive(Debug)]
struct ClientHosting {
    /// The client.
    client: ClientHost,
    /// Who wants it hosted.
    origin: ClientHostingOrigin,
    /// The base app asked.
    link: LinkId,
    /// The base apps left to ask if this one does not host the client, the least loaded
    /// last.
    links: Vec<LinkId>,
    /// When to ask the next if this one hasn't answered.
    deadline: Instant,
}

/// Who wants a client hosted.
#[derive(Debug, Clone, Copy)]
enum ClientHostingOrigin {
    /// The login app, the client logging in.
    Login,
    /// A base app placing one of its clients, waiting for the reply to this request.
    Placement {
        /// The base app's link.
        link: LinkId,
        /// The id of its request.
        request_id: u32,
    },
}

/// Where a global is.
#[derive(Debug)]
enum GlobalRoute {
    /// On the base app of this link.
    Hosted(LinkId),
    /// Being hosted, see [`ManagerLinkListener::global_hostings`], with the calls for it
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
    /// A base app placing it, waiting for the reply to this request.
    Placement {
        /// The base app's link.
        link: LinkId,
        /// The id of its request.
        request_id: u32,
    },
}

/// What happened to a client a login app or a manager had hosted, see
/// [`ManagerLinkListener::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagerLinkEvent {
    /// A client logging in hosted by a base app, or by none.
    ClientHosted {
        /// The client.
        client: ClientHost,
        /// The address of the base app hosting it, as it is told it, none if none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A client a draining base app placed hosted by another base app, or by none, the
    /// draining one told so.
    ClientPlaced {
        /// The address of the base app hosting it, as it is told it, none if none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call of a base app for a client none of them hosts, for the app above, if any.
    ClientCall {
        /// The id of the client's account.
        account_id: u64,
        /// What the call says.
        data: Vec<u8>,
    },
    /// A client none of its base apps hosts any longer, for the app above, if any.
    ClientGone {
        /// The id of the client's account.
        account_id: u64,
    },
}

impl ManagerLinkListener {

    /// Its links, of this link listener, with no base app registered yet.
    pub fn new(link_listener: LinkListener) -> Self {
        Self {
            link_listener,
            base_apps: HashMap::new(),
            next_request_id: 0,
            client_hostings: HashMap::new(),
            client_routes: HashMap::new(),
            global_routes: HashMap::new(),
            global_hostings: HashMap::new(),
            events: VecDeque::new(),
        }
    }

    // -- Base apps --

    /// The number of players of its registered base apps together.
    pub fn players(&self) -> u32 {
        self.base_apps.values().map(|base_app| base_app.players).sum()
    }

    /// The load of its least loaded registered base app, the one next hosting, none
    /// without any.
    pub fn lowest_load(&self) -> Option<f32> {
        self.base_apps.values().map(|base_app| base_app.load).min_by(f32::total_cmp)
    }

    /// Whether a base app bound there is registered: it runs, and doesn't drain.
    pub fn registered(&self, bind: SocketAddrV4) -> bool {
        self.base_apps.values().any(|base_app| base_app.bind == Some(bind))
    }

    /// The next event, if any.
    pub fn poll(&mut self) -> Option<ManagerLinkEvent> {

        while let Some(event) = self.link_listener.try_event() {
            self.handle(event);
        }

        let now = Instant::now();
        let expired = self.client_hostings.iter()
            .filter(|(_, hosting)| hosting.deadline <= now)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in expired {
            let hosting = self.client_hostings.remove(&request_id).unwrap();
            debug!(link = ?hosting.link, addr = %hosting.client.addr, "Failed to host a client: no answer in time");
            self.ask_next_client_host(hosting.client, hosting.origin, hosting.links);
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
            LinkEvent::Message(link, Message::Status { players, load, bind }) => {
                let base_app = RegisteredBaseApp { players, load, bind };
                if self.base_apps.insert(link, base_app).is_none() {
                    info!(?link, players, load, ?bind, "Registered a base app");
                }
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
            }
            LinkEvent::Message(_, Message::ClientCall { account_id, data }) => {
                match self.client_routes.get(&account_id) {
                    Some(&link) => self.send_client_call(link, account_id, data),
                    None => self.events.push_back(ManagerLinkEvent::ClientCall { account_id, data }),
                }
            }
            LinkEvent::Message(link, Message::ClientGone { account_id }) => {
                self.unroute_client(link, account_id);
            }
            LinkEvent::Message(_, Message::ClientHosted { request_id, base_app }) => {
                if let Some(hosting) = self.client_hostings.remove(&request_id) {
                    match base_app {
                        Some(_) => {
                            self.route_client(hosting.client.account_id, hosting.link);
                            self.client_hosted(hosting.client, hosting.origin, base_app);
                        }
                        None => self.ask_next_client_host(hosting.client, hosting.origin, hosting.links),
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
            LinkEvent::Message(link, message) => {
                warn!(?link, "Received an unexpected message from a base app: {message:?}");
            }
        }
    }

    /// Unregister this base app, asking the next base app for the clients it was
    /// asked to host.
    fn unregister(&mut self, link: LinkId) {

        if self.base_apps.remove(&link).is_some() {
            info!(?link, "Unregistered a base app");
        }

        let request_ids = self.client_hostings.iter()
            .filter(|(_, hosting)| hosting.link == link)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in request_ids {
            let hosting = self.client_hostings.remove(&request_id).unwrap();
            self.ask_next_client_host(hosting.client, hosting.origin, hosting.links);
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

    /// Have a base app host this client, asking each in a random order, the result
    /// coming as an event, see [`Self::poll`].
    pub fn host_client(&mut self, client: ClientHost) {

        if self.client_hostings.values().any(|hosting| hosting.client.addr == client.addr) {
            debug!(addr = %client.addr, "Ignored a client already being hosted");
            return;
        }

        self.start_client_hosting(client, ClientHostingOrigin::Login);

    }

    /// Have one of the registered base apps host this client, the least loaded first,
    /// see [`Self::ask_next_client_host`].
    fn start_client_hosting(&mut self, client: ClientHost, origin: ClientHostingOrigin) {
        let links = self.links_by_load();
        self.ask_next_client_host(client, origin, links);
    }

    /// Ask the next of these base apps to host the client, or once none is left, tell who
    /// wants it hosted that none does. A base app it fails to send to is unregistered, its
    /// link closed.
    fn ask_next_client_host(
        &mut self,
        client: ClientHost,
        origin: ClientHostingOrigin,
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
                origin,
                link,
                links,
                deadline,
            });
            return;

        }

        self.client_hosted(client, origin, None);

    }

    /// Tell who wants the client hosted where it is: the login app with an event, a base
    /// app with the reply to its request, and an event.
    fn client_hosted(
        &mut self,
        client: ClientHost,
        origin: ClientHostingOrigin,
        base_app: Option<SocketAddrV4>,
    ) {
        match origin {
            ClientHostingOrigin::Login => {
                self.events.push_back(ManagerLinkEvent::ClientHosted { client, base_app });
            }
            ClientHostingOrigin::Placement { link, request_id } => {
                debug!(?link, addr = %client.addr, ?base_app, "Placed a client");

                if let Err(e) = self.link_listener.send(link, &Message::ClientPlaced { request_id, base_app }) {
                    debug!(?link, "Failed to answer a base app placing a client: {e}");
                }

                self.events.push_back(ManagerLinkEvent::ClientPlaced { base_app });
            }
        }
    }

    /// A base app places one of its clients, as its request of this id: on the base app
    /// hosting the global of this name, else on any registered base app, see
    /// [`Self::start_client_hosting`], a draining one, unregistered, never on itself.
    fn place_client(&mut self, link: LinkId, request_id: u32, client: ClientHost, global: Option<String>) {

        let origin = ClientHostingOrigin::Placement { link, request_id };
        let Some(global) = global else {
            self.start_client_hosting(client, origin);
            return;
        };

        match self.global_routes.get(&global) {
            Some(GlobalRoute::Hosted(host)) => {
                let host = *host;
                self.ask_next_client_host(client, origin, vec![host]);
            }
            Some(GlobalRoute::BeingHosted(_)) |
            None => {
                debug!(?link, global, "Refused to place a client: its global isn't hosted");
                self.client_hosted(client, origin, None);
            }
        }

    }

    /// Send a call to the base app hosting this client, dropping it if none does: a call
    /// from the app above, or of this app.
    pub fn call_client(&mut self, account_id: u64, data: Vec<u8>) {
        match self.client_routes.get(&account_id) {
            Some(&link) => self.send_client_call(link, account_id, data),
            None => debug!(account_id, "Dropped a call: no base app hosts its client"),
        }
    }

    /// Send a call to this base app, hosting its client.
    fn send_client_call(&mut self, link: LinkId, account_id: u64, data: Vec<u8>) {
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

    /// Forget the route to this client if this base app hosted it, telling the app above.
    fn unroute_client(&mut self, link: LinkId, account_id: u64) {
        if self.client_routes.get(&account_id) == Some(&link) {
            self.client_routes.remove(&account_id);
            self.events.push_back(ManagerLinkEvent::ClientGone { account_id });
        }
    }

    /// Forget the routes to every client of this base app, unlinked, telling the app
    /// above.
    fn unroute_clients(&mut self, link: LinkId) {

        let account_ids = self.client_routes.iter()
            .filter(|(_, route)| **route == link)
            .map(|(&account_id, _)| account_id)
            .collect::<Vec<_>>();

        for account_id in account_ids {
            self.unroute_client(link, account_id);
        }

    }

    // -- Globals --

    /// Send a call to the base app hosting this global, holding it while the global is
    /// being hosted, having it hosted from no state if none hosts it.
    fn call_global(&mut self, name: String, data: Vec<u8>) {
        match self.global_routes.get_mut(&name) {
            Some(GlobalRoute::Hosted(link)) => {
                let link = *link;
                self.send_global_call(link, name, data);
            }
            Some(GlobalRoute::BeingHosted(calls)) => calls.push(data),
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
    /// the least loaded first, see [`Self::ask_next_global`].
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

        if let GlobalHostingOrigin::Placement { link: placing, request_id } = origin {
            let placed = Message::GlobalPlaced { request_id, placed: link.is_some() };
            if let Err(e) = self.link_listener.send(placing, &placed) {
                debug!(link = ?placing, "Failed to answer a base app placing a global: {e}");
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
        self.start_global_hosting(name, state, GlobalHostingOrigin::Placement { link, request_id });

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

}


#[cfg(test)]
mod tests {

    use crate::link::LinkStream;

    use super::*;

    /// How long a test waits for what goes over its links, on the loopback.
    const SETTLE: Duration = Duration::from_millis(200);

    fn client(port: u16) -> ClientHost {
        ClientHost {
            login_key: 1,
            addr: format!("127.0.0.1:{port}").parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: None,
            account_id: 1,
            state: Vec::new(),
        }
    }

    /// A link listener on the loopback, on any free port.
    fn listener() -> LinkListener {
        LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap()
    }

    /// A base app linked with this link listener.
    fn base_app(listener: &LinkListener) -> LinkStream {
        let stream = LinkStream::connect(listener.addr()).unwrap();
        assert_eq!(stream.event_timeout(SETTLE * 10), Some(LinkEvent::Linked(())));
        stream
    }

    /// The manager's next event, waited for no longer than [`SETTLE`].
    fn settle(manager: &mut ManagerLinkListener) -> Option<ManagerLinkEvent> {

        let deadline = Instant::now() + SETTLE;
        while Instant::now() < deadline {
            if let Some(event) = manager.poll() {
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

    /// The event of a client logging in hosted by this base app, or by none.
    fn hosted(client: ClientHost, base_app: Option<SocketAddrV4>) -> Option<ManagerLinkEvent> {
        Some(ManagerLinkEvent::ClientHosted { client, base_app })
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

    #[test]
    fn host_client() {

        let listener = listener();
        let full = base_app(&listener);
        let free = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        // No base app registered yet, told at once.
        login.host_client(client(1));
        assert_eq!(settle(&mut login), hosted(client(1), None));

        full.send(&status(0, 0.0)).unwrap();
        free.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut login), None);

        // Whichever is asked first, the full one refuses and the other hosts.
        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        login.host_client(client(2));
        login.host_client(client(2));
        let mut event = None;
        for _ in 0..2 {
            answer(&full, None);
            answer(&free, base_app);
            event = settle(&mut login);
            if event.is_some() {
                break;
            }
        }
        assert_eq!(event, hosted(client(2), base_app));
        assert_eq!(settle(&mut login), None);

    }

    #[test]
    fn unplaced_client() {

        let listener = listener();
        let draining = base_app(&listener);
        let mut manager = ManagerLinkListener::new(listener);

        draining.send(&status(1, 0.0)).unwrap();
        draining.send(&Message::Bye).unwrap();
        draining.send(&Message::ClientPlace { request_id: 7, client: client(2), global: None }).unwrap();

        // No other base app registered: told at once, the draining one too.
        assert_eq!(settle(&mut manager), Some(ManagerLinkEvent::ClientPlaced { base_app: None }));
        let reply = Message::ClientPlaced { request_id: 7, base_app: None };
        assert_eq!(placed(&draining), Some(reply));

    }

    #[test]
    fn drained_base_app() {

        let listener = listener();
        let draining = base_app(&listener);
        let free = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        draining.send(&status(0, 0.0)).unwrap();
        free.send(&status(0, 0.0)).unwrap();
        draining.send(&Message::Bye).unwrap();
        assert_eq!(settle(&mut login), None);

        // Only the other one is asked, the draining one would answer any request.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        login.host_client(client(3));
        answer(&draining, Some("127.0.0.1:20017".parse().unwrap()));
        answer(&free, base_app);
        assert_eq!(settle(&mut login), hosted(client(3), base_app));

    }

    /// A call goes to the base app hosting its client, until it says it no longer does,
    /// a base app that didn't host it saying so changing nothing. Then it goes to the app
    /// above, and one from above is dropped.
    #[test]
    fn routed_call() {

        let listener = listener();
        let caller = base_app(&listener);
        let host = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        caller.send(&status(0, 0.0)).unwrap();
        host.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut login), None);

        // Asked in a random order, the caller refusing.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        login.host_client(client(5));
        let mut event = None;
        for _ in 0..2 {
            answer(&caller, None);
            answer(&host, base_app);
            event = settle(&mut login);
            if event.is_some() {
                break;
            }
        }
        assert_eq!(event, hosted(client(5), base_app));

        let call = Message::ClientCall { account_id: 1, data: vec![7, 8] };
        caller.send(&call).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&host), Some(call.clone()));

        caller.send(&Message::ClientGone { account_id: 1 }).unwrap();
        assert_eq!(settle(&mut login), None);
        login.call_client(1, vec![9]);
        assert_eq!(next_message(&host), Some(Message::ClientCall { account_id: 1, data: vec![9] }));

        host.send(&Message::ClientGone { account_id: 1 }).unwrap();
        assert_eq!(settle(&mut login), Some(ManagerLinkEvent::ClientGone { account_id: 1 }));

        caller.send(&call).unwrap();
        let unrouted = ManagerLinkEvent::ClientCall { account_id: 1, data: vec![7, 8] };
        assert_eq!(settle(&mut login), Some(unrouted));
        login.call_client(1, vec![9]);
        assert_eq!(next_message(&host), None);

    }

    /// A global's calls, held while the least loaded base app hosts it, which a busier
    /// one refusing to doesn't change: given in order once hosted, then right away.
    #[test]
    fn held_global_calls() {

        let listener = listener();
        let busy = base_app(&listener);
        let idle = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        busy.send(&status(5, 0.5)).unwrap();
        idle.send(&status(1, 0.1)).unwrap();
        assert_eq!(settle(&mut login), None);

        busy.send(&global_call(1)).unwrap();
        busy.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&busy), None);

        let Some(Message::GlobalHost { request_id, name, state }) = next_message(&idle) else {
            panic!("not asked to host");
        };
        assert_eq!((name.as_str(), state.len()), ("training", 0));
        idle.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&idle), Some(global_call(1)));
        assert_eq!(next_message(&idle), Some(global_call(2)));

        busy.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&idle), Some(global_call(3)));

    }

    /// A global refused by every base app is dropped with its calls, the next call
    /// asking again. Dropped by its base app, the next call hosts it again.
    #[test]
    fn dropped_global() {

        let listener = listener();
        let base = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        base.send(&status(0, 0.0)).unwrap();
        base.send(&global_call(1)).unwrap();
        assert_eq!(settle(&mut login), None);
        let Some(Message::GlobalHost { request_id, .. }) = next_message(&base) else { panic!("not asked") };
        base.send(&Message::GlobalHosted { request_id, hosted: false }).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&base), None);

        base.send(&global_call(2)).unwrap();
        assert_eq!(settle(&mut login), None);
        let Some(Message::GlobalHost { request_id, .. }) = next_message(&base) else { panic!("not asked") };
        base.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&base), Some(global_call(2)));

        base.send(&Message::GlobalDropped { name: "training".to_string() }).unwrap();
        base.send(&global_call(3)).unwrap();
        assert_eq!(settle(&mut login), None);
        assert!(matches!(next_message(&base), Some(Message::GlobalHost { .. })));

    }

    /// A placed global is hosted from its state, the placing base app told, and one of
    /// a name taken is refused.
    #[test]
    fn placed_global() {

        let listener = listener();
        let base = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        base.send(&status(0, 0.0)).unwrap();
        let place = Message::GlobalPlace {
            request_id: 4,
            name: "battle".to_string(),
            state: vec![9],
        };
        base.send(&place).unwrap();
        assert_eq!(settle(&mut login), None);

        let Some(Message::GlobalHost { request_id, state, .. }) = next_message(&base) else { panic!("not asked") };
        assert_eq!(state, [9]);
        base.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&base), Some(Message::GlobalPlaced { request_id: 4, placed: true }));

        base.send(&place).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&base), Some(Message::GlobalPlaced { request_id: 4, placed: false }));

    }

    /// A base app's status, of this many players and this load, bound nowhere.
    fn status(players: u32, load: f32) -> Message {
        Message::Status { players, load, bind: None }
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
        let mut login = ManagerLinkListener::new(listener);

        // Both registered before one drains, their links being apart.
        draining.send(&status(1, 0.0)).unwrap();
        free.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut login), None);

        draining.send(&Message::Bye).unwrap();
        draining.send(&Message::ClientPlace { request_id: 5, client: client(4), global: None }).unwrap();
        assert_eq!(settle(&mut login), None);

        // The other base app hosts it, the draining one gets the reply.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        answer(&free, base_app);
        assert_eq!(settle(&mut login), Some(ManagerLinkEvent::ClientPlaced { base_app }));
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
        let mut login = ManagerLinkListener::new(listener);

        placing.send(&status(1, 0.5)).unwrap();
        host.send(&status(0, 0.0)).unwrap();
        assert_eq!(settle(&mut login), None);

        let place = Message::GlobalPlace {
            request_id: 1,
            name: "battle:7".to_string(),
            state: Vec::new(),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut login), None);
        let Some(Message::GlobalHost { request_id, .. }) = next_message(&host) else { panic!("not asked") };
        host.send(&Message::GlobalHosted { request_id, hosted: true }).unwrap();
        assert_eq!(settle(&mut login), None);
        assert_eq!(next_message(&placing), Some(Message::GlobalPlaced { request_id: 1, placed: true }));

        let mut fighter = client(5);
        fighter.state = vec![3];
        let place = Message::ClientPlace {
            request_id: 2,
            client: fighter,
            global: Some("battle:7".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut login), None);
        let Some(Message::ClientHost { request_id, client: hosted }) = next_message(&host) else { panic!("not asked") };
        assert_eq!(hosted.state, [3]);

        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        host.send(&Message::ClientHosted { request_id, base_app }).unwrap();
        assert_eq!(settle(&mut login), Some(ManagerLinkEvent::ClientPlaced { base_app }));
        assert_eq!(placed(&placing), Some(Message::ClientPlaced { request_id: 2, base_app }));

        let place = Message::ClientPlace {
            request_id: 3,
            client: client(6),
            global: Some("battle:8".to_string()),
        };
        placing.send(&place).unwrap();
        assert_eq!(settle(&mut login), Some(ManagerLinkEvent::ClientPlaced { base_app: None }));
        assert_eq!(placed(&placing), Some(Message::ClientPlaced { request_id: 3, base_app: None }));

    }

}
