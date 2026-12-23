//! An app's side of its links with the hubs: it places clients and globals, each reply
//! given back with what the app attached to its request. A login app only places the
//! clients logging in. A base app also registers with its status, and is asked to host
//! clients and globals. Draining, it unregisters and refuses what it is still asked to
//! host, see the [`super`] module's "Draining".
//!
//! It asks one hub at a time, and the next once that one fails, but tells them all what it
//! is and what it hosts, see the [`super`] module's "Hubs".

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{SocketAddr, SocketAddrV4};
use std::cell::Cell;
use std::io;

use tracing::{debug, info, warn};

use super::{ClientState, LinkEvent, LinkStream, Message, Role};


/// How much the load changes before the hub is told it again. Our choice.
const NOTICEABLE_LOAD_CHANGE: f32 = 0.0001;

/// The links of an app with the hubs. Each placement it asks carries what the app
/// attached to it, `C` for a client's and `G` for a global's, which comes back with its
/// reply.
#[derive(Debug)]
pub struct AppLinkStream<C, G> {
    /// Its links, one with each hub.
    hubs: Vec<HubLink>,
    /// The index of the hub it asks, kept until it fails, which only sending tells.
    hub: Cell<usize>,
    /// Whether it drains, unregistered, see [`Self::drain`].
    draining: bool,
    /// The id its next request gets, wrapping around.
    next_request_id: u32,
    /// The clients being placed, by the id of the request waiting for a reply.
    client_placements: HashMap<u32, Placement<C>>,
    /// The globals being placed, by the id of the request waiting for a reply.
    global_placements: HashMap<u32, Placement<G>>,
    /// How many times it hosts each client, by account id: twice while a client is
    /// replaced by another of the same account, or switched to where it already is.
    hosted_clients: HashMap<u64, u32>,
    /// The names of the globals it hosts.
    hosted_globals: HashSet<String>,
    /// What happened, for the app to be told, see [`Self::poll`].
    events: VecDeque<AppLinkEvent<C, G>>,
}

/// The link of an app with a hub.
#[derive(Debug)]
struct HubLink {
    /// The link.
    link_stream: LinkStream,
    /// Whether it is linked now.
    linked: bool,
    /// The status last told it, none when it should be told again.
    told_status: Option<ToldStatus>,
}

/// A placement asked, waiting for its reply.
#[derive(Debug)]
struct Placement<T> {
    /// The index of the hub asked.
    hub: usize,
    /// What the app attached to it.
    pending: T,
}

/// The id of a hub's request to host something, which the answer gives back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubRequestId {
    /// The index of the hub asking.
    hub: usize,
    /// The request's id, local to that hub.
    id: u32,
}

/// A status told a hub, see [`Message::Status`].
#[derive(Debug)]
struct ToldStatus {
    /// The number of players told.
    players: u32,
    /// The load told.
    load: f32,
}

/// What the hub asks or answers a base app, see [`AppLinkStream::poll`].
#[derive(Debug, Clone, PartialEq)]
pub enum AppLinkEvent<C, G> {
    /// The hub asks it to host a client, never while it drains: it answers with
    /// [`AppLinkStream::client_hosted`].
    HostClient {
        /// The request's id, which the answer gives back.
        request_id: HubRequestId,
        /// The client to host.
        client: ClientState,
    },
    /// One of its clients was placed on a base app, or on none, see
    /// [`AppLinkStream::place_client`].
    ClientPlaced {
        /// What it attached to the placement.
        pending: C,
        /// The address of the base app hosting the client, as the client is told it, none
        /// if none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call for one of its clients.
    ClientCall {
        /// The id of the client's account.
        account_id: u64,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// The hub asks it to host a global, never while it drains: it answers with
    /// [`AppLinkStream::global_hosted`].
    HostGlobal {
        /// The request's id, which the answer gives back.
        request_id: HubRequestId,
        /// The global's name.
        name: String,
        /// The state to host it from, the apps' own, empty for a new global.
        state: Vec<u8>,
    },
    /// One of its globals was placed on a base app, or on none, see
    /// [`AppLinkStream::place_global`].
    GlobalPlaced {
        /// What it attached to the placement.
        pending: G,
        /// Whether a base app hosts the global.
        placed: bool,
    },
    /// A call for one of its globals.
    GlobalCall {
        /// The global's name.
        name: String,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// The hub tells it to exit.
    Bye,
}

impl<C, G> AppLinkStream<C, G> {

    /// The app's side of these links, one with each hub, the first asked first, nothing
    /// told yet.
    pub fn new(link_streams: Vec<LinkStream>) -> Self {
        let hubs = link_streams.into_iter()
            .map(|link_stream| HubLink {
                link_stream,
                linked: false,
                told_status: None,
            })
            .collect();
        Self {
            hubs,
            hub: Cell::new(0),
            draining: false,
            next_request_id: 0,
            client_placements: HashMap::new(),
            global_placements: HashMap::new(),
            hosted_clients: HashMap::new(),
            hosted_globals: HashSet::new(),
            events: VecDeque::new(),
        }
    }

    /// Link an app of this role, bound there, with the hubs listening at these addresses,
    /// in the background.
    pub fn connect(hub_links: &[SocketAddr], role: Role, bind: SocketAddrV4) -> io::Result<Self> {
        let link_streams = hub_links.iter()
            .map(|&hub_link| LinkStream::connect(hub_link, role, Some(bind)))
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self::new(link_streams))
    }

    // -- Its links --

    /// The next event, if any, those of the links themselves handled meanwhile.
    pub fn poll(&mut self) -> Option<AppLinkEvent<C, G>> {

        for hub in 0..self.hubs.len() {
            while let Some(event) = self.hubs[hub].link_stream.try_event() {
                self.handle(hub, event);
            }
        }

        self.events.pop_front()

    }

    /// Handle an event of the link with this hub, queuing what the app is to be told.
    fn handle(&mut self, hub: usize, event: LinkEvent) {
        match event {
            LinkEvent::Linked(()) => {
                self.linked(hub);
            }
            LinkEvent::Unlinked(()) => {
                self.unlinked(hub);
            }
            LinkEvent::Message((), Message::Bye) => {
                self.events.push_back(AppLinkEvent::Bye);
            }
            LinkEvent::Message((), Message::ClientHost { request_id, client }) => {
                self.host_client(HubRequestId { hub, id: request_id }, client);
            }
            LinkEvent::Message((), Message::ClientPlaced { request_id, base_app }) => {
                if let Some(placement) = self.client_placements.remove(&request_id) {
                    self.events.push_back(AppLinkEvent::ClientPlaced { pending: placement.pending, base_app });
                }
            }
            LinkEvent::Message((), Message::ClientCall { account_id, data }) => {
                self.events.push_back(AppLinkEvent::ClientCall { account_id, data });
            }
            LinkEvent::Message((), Message::GlobalHost { request_id, name, state }) => {
                self.host_global(HubRequestId { hub, id: request_id }, name, state);
            }
            LinkEvent::Message((), Message::GlobalPlaced { request_id, placed }) => {
                if let Some(placement) = self.global_placements.remove(&request_id) {
                    self.events.push_back(AppLinkEvent::GlobalPlaced { pending: placement.pending, placed });
                }
            }
            LinkEvent::Message((), Message::GlobalCall { name, data }) => {
                self.events.push_back(AppLinkEvent::GlobalCall { name, data });
            }
            LinkEvent::Message((), message) => {
                warn!("Ignored an unexpected message from a hub: {message:?}");
            }
        }
    }

    /// The link with this hub opened: it is told everything the app hosts, knowing
    /// nothing of it, and its status again.
    fn linked(&mut self, hub: usize) {

        let hub_link = &mut self.hubs[hub];
        hub_link.linked = true;
        hub_link.told_status = None;

        let clients = self.hosted_clients.keys()
            .map(|&account_id| Message::ClientHere { account_id });
        let globals = self.hosted_globals.iter()
            .map(|name| Message::GlobalHere { name: name.clone() });

        for message in clients.chain(globals) {
            if let Err(e) = hub_link.link_stream.send(&message) {
                debug!(hub, "Failed to tell a hub what is here: {e}");
                return;
            }
        }

    }

    /// The link with this hub closed: the replies to the placements it was asked never
    /// come, each answered at once, placed nowhere.
    fn unlinked(&mut self, hub: usize) {

        self.hubs[hub].linked = false;

        let clients = self.client_placements
            .extract_if(|_, placement| placement.hub == hub)
            .map(|(_, placement)| AppLinkEvent::ClientPlaced { pending: placement.pending, base_app: None });
        self.events.extend(clients);

        let globals = self.global_placements
            .extract_if(|_, placement| placement.hub == hub)
            .map(|(_, placement)| AppLinkEvent::GlobalPlaced { pending: placement.pending, placed: false });
        self.events.extend(globals);

    }

    /// Send a message to the hub it asks, or to the next that can be sent to, asked from
    /// then on. The index of the hub it was sent to.
    fn send(&self, message: &Message) -> io::Result<usize> {

        let mut error = io::ErrorKind::NotConnected.into();
        for offset in 0..self.hubs.len() {

            let hub = (self.hub.get() + offset) % self.hubs.len();
            match self.hubs[hub].link_stream.send(message) {
                Ok(()) => {
                    if hub != self.hub.get() {
                        info!(hub, "Asking another hub");
                        self.hub.set(hub);
                    }
                    return Ok(hub);
                }
                Err(e) => error = e,
            }

        }

        Err(error)

    }

    /// Tell every hub this, but one, if any. One it fails to tell is unlinked, and told
    /// what is here once it links again.
    fn tell_all(&self, message: &Message, except: Option<usize>) {
        for (hub, hub_link) in self.hubs.iter().enumerate() {
            if hub_link.linked && Some(hub) != except {
                if let Err(e) = hub_link.link_stream.send(message) {
                    debug!(hub, "Failed to tell a hub: {e}");
                }
            }
        }
    }

    /// A hub asks it to host a client, as this request: refused while it drains, the app
    /// answering otherwise.
    fn host_client(&mut self, request_id: HubRequestId, client: ClientState) {

        if !self.draining {
            self.events.push_back(AppLinkEvent::HostClient { request_id, client });
            return;
        }

        debug!(addr = %client.addr, "Refused to host a client: draining");
        if let Err(e) = self.client_hosted(request_id, client.account_id, None) {
            warn!(addr = %client.addr, "Failed to answer a hub: {e}");
        }

    }

    /// Answer this request to host the client of this account id: it hosts it, the client
    /// to be told this address, or it doesn't, see [`AppLinkEvent::HostClient`]. It then
    /// hosts it until [`Self::client_gone`].
    pub fn client_hosted(
        &mut self,
        request_id: HubRequestId,
        account_id: u64,
        base_app: Option<SocketAddrV4>,
    ) -> io::Result<()> {

        // A proxy's client has no account, and gets no calls.
        if base_app.is_some() && account_id != 0 {
            *self.hosted_clients.entry(account_id).or_default() += 1;
            self.tell_all(&Message::ClientHere { account_id }, Some(request_id.hub));
        }

        self.hubs[request_id.hub].link_stream.send(&Message::ClientHosted { request_id: request_id.id, base_app })

    }

    /// A hub asks it to host a global, as this request: refused while it drains, the app
    /// answering otherwise.
    fn host_global(&mut self, request_id: HubRequestId, name: String, state: Vec<u8>) {

        if !self.draining {
            self.events.push_back(AppLinkEvent::HostGlobal { request_id, name, state });
            return;
        }

        debug!(name, "Refused to host a global: draining");
        if let Err(e) = self.global_hosted(request_id, &name, false) {
            warn!(name, "Failed to answer a hub: {e}");
        }

    }

    /// Answer this request to host the global of this name, whether it hosts it, see
    /// [`AppLinkEvent::HostGlobal`]. It then hosts it until [`Self::global_dropped`].
    pub fn global_hosted(&mut self, request_id: HubRequestId, name: &str, hosted: bool) -> io::Result<()> {

        if hosted {
            self.hosted_globals.insert(name.to_string());
            self.tell_all(&Message::GlobalHere { name: name.to_string() }, Some(request_id.hub));
        }

        self.hubs[request_id.hub].link_stream.send(&Message::GlobalHosted { request_id: request_id.id, hosted })

    }

    // -- Its status --

    /// Tell the hubs its number of players and its load, see [`Message::Status`]. Each hub
    /// is told if they changed since the last time, or if its link came back since.
    /// Draining, it no longer tells them, which would register it again.
    pub fn tell_status(&mut self, players: u32, load: f32) {

        if self.draining {
            return;
        }

        for hub_link in self.hubs.iter_mut().filter(|hub_link| hub_link.linked) {

            let told = hub_link.told_status.as_ref()
                .is_some_and(|told| told.players == players && (load - told.load).abs() < NOTICEABLE_LOAD_CHANGE);
            if told {
                continue;
            }

            if hub_link.link_stream.send(&Message::Status { players, load }).is_ok() {
                hub_link.told_status = Some(ToldStatus { players, load });
            }

        }

    }

    /// Whether it drains, see [`Self::drain`].
    pub fn draining(&self) -> bool {
        self.draining
    }

    /// Unregister from the hubs, which then hand it no more clients nor globals: it
    /// refuses those it is still asked to host, and keeps its links for those it has.
    pub fn drain(&mut self) {
        self.draining = true;
        self.tell_all(&Message::Bye, None);
    }

    // -- Its clients --

    /// Have a base app host this client: the least loaded, this one maybe, or the one
    /// hosting this global. Its reply comes with what is attached, see
    /// [`AppLinkEvent::ClientPlaced`], at once if no hub could be asked.
    pub fn place_client(&mut self, client: ClientState, global: Option<String>, pending: C) {

        let addr = client.addr;
        let request_id = self.new_request_id();
        match self.send(&Message::ClientPlace { request_id, client, global }) {
            Ok(hub) => {
                self.client_placements.insert(request_id, Placement { hub, pending });
            }
            Err(e) => {
                warn!(%addr, "Failed to place a client: {e}");
                self.events.push_back(AppLinkEvent::ClientPlaced { pending, base_app: None });
            }
        }

    }

    /// The id of a new request to a hub.
    fn new_request_id(&mut self) -> u32 {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1);
        request_id
    }

    /// How many clients it is placing.
    pub fn placing_clients_count(&self) -> usize {
        self.client_placements.len()
    }

    /// Whether it is placing a client whose attachment is as told.
    pub fn is_placing_client(&self, mut matches: impl FnMut(&C) -> bool) -> bool {
        self.client_placements.values().any(|placement| matches(&placement.pending))
    }

    /// Send a call for the client of this account id, wherever it is.
    pub fn call_client(&self, account_id: u64, data: Vec<u8>) -> io::Result<()> {
        self.send(&Message::ClientCall { account_id, data }).map(|_| ())
    }

    /// It no longer hosts the client of this account id, once for each time it did, see
    /// [`Self::client_hosted`]: the hubs are told once it doesn't at all.
    pub fn client_gone(&mut self, account_id: u64) {

        let Some(times) = self.hosted_clients.get_mut(&account_id) else { return };
        *times -= 1;

        if *times == 0 {
            self.hosted_clients.remove(&account_id);
            self.tell_all(&Message::ClientGone { account_id }, None);
        }

    }

    // -- Its globals --

    /// Have a base app host a global of this name from this state, the least loaded.
    /// Its reply comes with what is attached, see [`AppLinkEvent::GlobalPlaced`], at
    /// once if no hub could be asked.
    pub fn place_global(&mut self, name: String, state: Vec<u8>, pending: G) {

        let request_id = self.new_request_id();
        match self.send(&Message::GlobalPlace { request_id, name, state }) {
            Ok(hub) => {
                self.global_placements.insert(request_id, Placement { hub, pending });
            }
            Err(e) => {
                warn!("Failed to place a global: {e}");
                self.events.push_back(AppLinkEvent::GlobalPlaced { pending, placed: false });
            }
        }

    }

    /// Send a call for the global of this name, wherever it is.
    pub fn call_global(&self, name: String, data: Vec<u8>) -> io::Result<()> {
        self.send(&Message::GlobalCall { name, data }).map(|_| ())
    }

    /// It no longer hosts the global of this name, which the hubs are told.
    pub fn global_dropped(&mut self, name: String) {
        self.hosted_globals.remove(&name);
        self.tell_all(&Message::GlobalDropped { name }, None);
    }

}


#[cfg(test)]
mod tests {

    use std::process;
    use std::time::{Duration, Instant};
    use std::net::TcpListener;

    use crate::link::{LinkId, LinkListener};
    use crate::link::stream::RELINK_DELAY;

    use super::*;

    /// How long a test waits for what goes over its links, on the loopback.
    const SETTLE: Duration = Duration::from_millis(200);

    /// The client of a test.
    fn client() -> ClientState {
        ClientState {
            login_key: 1,
            addr: "127.0.0.1:5000".parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: None,
            account_id: 1,
            app_state: Vec::new(),
        }
    }

    /// A base app linked with the hub of a test.
    struct TestLink {
        /// The hub's listener, on the loopback.
        listener: LinkListener,
        /// The base app's link, on the listener's side.
        link: LinkId,
        /// The base app's side.
        base: AppLinkStream<u8, u8>,
    }

    /// Where the base apps are bound.
    fn bind() -> SocketAddrV4 {
        "127.0.0.1:20017".parse().unwrap()
    }

    /// A link listener on the loopback, and a base app linked with it.
    fn linked() -> TestLink {

        let listener = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let stream = LinkStream::connect(listener.addr(), Role::Base, Some(bind())).unwrap();
        assert_eq!(stream.event_timeout(SETTLE * 10), Some(LinkEvent::Linked(())));

        let link = accept(&listener);

        let mut base = AppLinkStream::new(vec![stream]);
        base.linked(0);

        TestLink { listener, link, base }

    }

    /// The link this listener gets, of a base app introducing itself.
    fn accept(listener: &LinkListener) -> LinkId {

        let Some(LinkEvent::Linked(link)) = listener.event_timeout(SETTLE) else { panic!("not linked") };
        let hello = Message::Hello {
            role: Some(Role::Base),
            bind: Some(bind()),
            process_id: process::id(),
        };
        assert_eq!(next_message(listener), Some(hello));

        link

    }

    /// The next message the listener receives, waited for no longer than [`SETTLE`].
    fn next_message(listener: &LinkListener) -> Option<Message> {
        match listener.event_timeout(SETTLE)? {
            LinkEvent::Message(_, message) => Some(message),
            _ => None,
        }
    }

    /// The base app's next event, waited for no longer than [`SETTLE`].
    fn settle(base: &mut AppLinkStream<u8, u8>) -> Option<AppLinkEvent<u8, u8>> {

        let deadline = Instant::now() + SETTLE;
        while Instant::now() < deadline {
            if let Some(event) = base.poll() {
                return Some(event);
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        None

    }

    /// A placement's reply comes with what was attached to it.
    #[test]
    fn placed_client() {

        let mut linked = linked();
        linked.base.place_client(client(), Some("battle:3".to_string()), 7);

        let request_id = match next_message(&linked.listener) {
            Some(Message::ClientPlace { request_id, global, .. }) => {
                assert_eq!(global.as_deref(), Some("battle:3"));
                request_id
            }
            message => panic!("not a placement: {message:?}"),
        };

        let base_app = Some("127.0.0.1:20020".parse().unwrap());
        linked.listener.send(linked.link, &Message::ClientPlaced { request_id, base_app }).unwrap();
        assert_eq!(settle(&mut linked.base), Some(AppLinkEvent::ClientPlaced { pending: 7, base_app }));

    }

    /// It asks the next hub once the first fails, and keeps to it once the first comes
    /// back, which is told all it hosts, as the next was at once.
    #[test]
    fn failing_hub() {

        let first = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let second = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut base = AppLinkStream::<u8, u8>::connect(&[first.addr(), second.addr()], Role::Base, bind()).unwrap();
        let first_link = accept(&first);
        accept(&second);
        assert_eq!(settle(&mut base), None);

        // Hosting for the first is told the second.
        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        first.send(first_link, &Message::ClientHost { request_id: 4, client: client() }).unwrap();
        let Some(AppLinkEvent::HostClient { request_id, client: hosted }) = settle(&mut base) else {
            panic!("not asked to host");
        };
        base.client_hosted(request_id, hosted.account_id, base_app).unwrap();
        assert_eq!(next_message(&first), Some(Message::ClientHosted { request_id: 4, base_app }));
        assert_eq!(next_message(&second), Some(Message::ClientHere { account_id: 1 }));

        // The first unlinks it: what it was asked is answered, the second asked next.
        base.place_client(client(), None, 7);
        assert!(matches!(next_message(&first), Some(Message::ClientPlace { .. })));
        first.unlink(first_link);
        assert_eq!(settle(&mut base), Some(AppLinkEvent::ClientPlaced { pending: 7, base_app: None }));
        base.place_client(client(), None, 8);
        assert!(matches!(next_message(&second), Some(Message::ClientPlace { .. })));

        // The first comes back, told what is here, but the second is still asked.
        std::thread::sleep(RELINK_DELAY);
        assert_eq!(settle(&mut base), None);
        let told = std::iter::from_fn(|| first.event_timeout(SETTLE))
            .filter(|event| matches!(event, LinkEvent::Message(_, Message::ClientHere { account_id: 1 })))
            .count();
        assert_eq!(told, 1);
        base.call_global("training".to_string(), Vec::new()).unwrap();
        assert!(matches!(next_message(&second), Some(Message::GlobalCall { .. })));

    }

    /// A client hosted twice, its second replacing the first, is gone once both are.
    #[test]
    fn client_hosted_twice() {

        let mut linked = linked();
        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        for id in 0..2 {
            linked.base.client_hosted(HubRequestId { hub: 0, id }, 1, base_app).unwrap();
            assert_eq!(next_message(&linked.listener), Some(Message::ClientHosted { request_id: id, base_app }));
        }

        linked.base.client_gone(1);
        assert_eq!(next_message(&linked.listener), None);
        linked.base.client_gone(1);
        assert_eq!(next_message(&linked.listener), Some(Message::ClientGone { account_id: 1 }));

    }

    /// A placement that can't be asked is answered at once, placed nowhere.
    #[test]
    fn unsent_placement() {

        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut base = AppLinkStream::<u8, u8>::connect(&[nobody], Role::Base, bind()).unwrap();

        base.place_global("battle:3".to_string(), Vec::new(), 4);
        assert_eq!(base.poll(), Some(AppLinkEvent::GlobalPlaced { pending: 4, placed: false }));

    }

    /// The status is told again only once it changed noticeably.
    #[test]
    fn status_told_on_change() {

        let mut linked = linked();

        linked.base.tell_status(1, 0.5);
        linked.base.tell_status(1, 0.50004);
        linked.base.tell_status(2, 0.50004);
        linked.base.tell_status(2, 0.5002);

        assert_eq!(next_message(&linked.listener), status(1, 0.5));
        assert_eq!(next_message(&linked.listener), status(2, 0.50004));
        assert_eq!(next_message(&linked.listener), status(2, 0.5002));
        assert_eq!(next_message(&linked.listener), None);

    }

    /// The status message of these players and this load, of a base app bound nowhere.
    fn status(players: u32, load: f32) -> Option<Message> {
        Some(Message::Status { players, load })
    }

    /// Draining, it unregisters, tells no status, and refuses what it is asked to host.
    #[test]
    fn draining_refuses() {

        let mut linked = linked();

        linked.base.drain();
        linked.base.tell_status(1, 0.5);
        assert_eq!(next_message(&linked.listener), Some(Message::Bye));

        let host_client = Message::ClientHost { request_id: 2, client: client() };
        let host_global = Message::GlobalHost {
            request_id: 3,
            name: "training".to_string(),
            state: Vec::new(),
        };
        linked.listener.send(linked.link, &host_client).unwrap();
        linked.listener.send(linked.link, &host_global).unwrap();

        assert_eq!(settle(&mut linked.base), None);
        assert_eq!(next_message(&linked.listener), Some(Message::ClientHosted { request_id: 2, base_app: None }));
        assert_eq!(next_message(&linked.listener), Some(Message::GlobalHosted { request_id: 3, hosted: false }));

    }

}
