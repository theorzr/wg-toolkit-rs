//! The base app's side of its link with the app above, a login app or a manager: it
//! registers with its status, is asked to host clients and globals, and places its own,
//! each reply given back with what the base app attached to its request. Draining, it
//! unregisters and refuses what it is still asked to host, see the [`super`] module's
//! "Draining".

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddrV4;
use std::io;

use tracing::{debug, warn};

use super::{ClientHost, LinkEvent, LinkStream, Message};


/// How much the load changes before the app above is told it again. Our choice.
const NOTICEABLE_LOAD_CHANGE: f32 = 0.05;

/// The link of a base app with the app above. Each placement it asks carries what the
/// base app attached to it, `C` for a client's and `G` for a global's, which comes back
/// with its reply.
#[derive(Debug)]
pub struct BaseLinkStream<C, G> {
    /// The link with the app above.
    link_stream: LinkStream,
    /// The status last told the app above, none when it should be told again.
    told_status: Option<ToldStatus>,
    /// Whether it drains, unregistered, see [`Self::drain`].
    draining: bool,
    /// The id its next request gets, wrapping around.
    next_request_id: u32,
    /// The clients being placed, by the id of the request waiting for a reply.
    client_placements: HashMap<u32, C>,
    /// The globals being placed, by the id of the request waiting for a reply.
    global_placements: HashMap<u32, G>,
    /// What happened, for the base app to be told, see [`Self::poll`].
    events: VecDeque<BaseLinkEvent<C, G>>,
}

/// A status told the app above, see [`Message::Status`].
#[derive(Debug)]
struct ToldStatus {
    /// The number of players told.
    players: u32,
    /// The load told.
    load: f32,
}

/// What the app above asks or answers a base app, see [`BaseLinkStream::poll`].
#[derive(Debug, Clone, PartialEq)]
pub enum BaseLinkEvent<C, G> {
    /// The app above asks it to host a client, never while it drains: it answers with
    /// [`BaseLinkStream::client_hosted`].
    HostClient {
        /// The request's id, which the answer gives back.
        request_id: u32,
        /// The client to host.
        client: ClientHost,
    },
    /// One of its clients was placed on a base app, or on none, see
    /// [`BaseLinkStream::place_client`].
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
    /// The app above asks it to host a global, never while it drains: it answers with
    /// [`BaseLinkStream::global_hosted`].
    HostGlobal {
        /// The request's id, which the answer gives back.
        request_id: u32,
        /// The global's name.
        name: String,
        /// The state to host it from, the apps' own, empty for a new global.
        state: Vec<u8>,
    },
    /// One of its globals was placed on a base app, or on none, see
    /// [`BaseLinkStream::place_global`].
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
    /// The app above tells it to exit.
    Bye,
}

impl<C, G> BaseLinkStream<C, G> {

    /// The base app's side of this link, its status not told yet.
    pub fn new(link_stream: LinkStream) -> Self {
        Self {
            link_stream,
            told_status: None,
            draining: false,
            next_request_id: 0,
            client_placements: HashMap::new(),
            global_placements: HashMap::new(),
            events: VecDeque::new(),
        }
    }

    // -- Its link --

    /// The next event, if any, those of the link itself handled meanwhile.
    pub fn poll(&mut self) -> Option<BaseLinkEvent<C, G>> {
        loop {

            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }

            let event = self.link_stream.try_event()?;
            self.handle(event);

        }
    }

    /// Handle an event of the link, queuing what the base app is to be told.
    fn handle(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Linked(()) => {
                self.told_status = None;
            }
            LinkEvent::Unlinked(()) => {
                self.unlinked();
            }
            LinkEvent::Message((), Message::Bye) => {
                self.events.push_back(BaseLinkEvent::Bye);
            }
            LinkEvent::Message((), Message::ClientHost { request_id, client }) => {
                self.host_client(request_id, client);
            }
            LinkEvent::Message((), Message::ClientPlaced { request_id, base_app }) => {
                if let Some(pending) = self.client_placements.remove(&request_id) {
                    self.events.push_back(BaseLinkEvent::ClientPlaced { pending, base_app });
                }
            }
            LinkEvent::Message((), Message::ClientCall { account_id, data }) => {
                self.events.push_back(BaseLinkEvent::ClientCall { account_id, data });
            }
            LinkEvent::Message((), Message::GlobalHost { request_id, name, state }) => {
                self.host_global(request_id, name, state);
            }
            LinkEvent::Message((), Message::GlobalPlaced { request_id, placed }) => {
                if let Some(pending) = self.global_placements.remove(&request_id) {
                    self.events.push_back(BaseLinkEvent::GlobalPlaced { pending, placed });
                }
            }
            LinkEvent::Message((), Message::GlobalCall { name, data }) => {
                self.events.push_back(BaseLinkEvent::GlobalCall { name, data });
            }
            LinkEvent::Message((), message) => {
                warn!("Ignored an unexpected message from the app above: {message:?}");
            }
        }
    }

    /// The link closed: the replies to its placements never come, each answered at once,
    /// placed nowhere, and its status is told again once it links again.
    fn unlinked(&mut self) {

        self.told_status = None;

        let clients = self.client_placements.drain()
            .map(|(_, pending)| BaseLinkEvent::ClientPlaced { pending, base_app: None });
        self.events.extend(clients);

        let globals = self.global_placements.drain()
            .map(|(_, pending)| BaseLinkEvent::GlobalPlaced { pending, placed: false });
        self.events.extend(globals);

    }

    /// The app above asks it to host a client, as its request of this id: refused while
    /// it drains, the base app answering otherwise.
    fn host_client(&mut self, request_id: u32, client: ClientHost) {

        if !self.draining {
            self.events.push_back(BaseLinkEvent::HostClient { request_id, client });
            return;
        }

        debug!(addr = %client.addr, "Refused to host a client: draining");
        if let Err(e) = self.client_hosted(request_id, None) {
            warn!(addr = %client.addr, "Failed to answer the app above: {e}");
        }

    }

    /// Answer the request of this id to host a client: it hosts it, the client to be
    /// told this address, or it doesn't, see [`BaseLinkEvent::HostClient`].
    pub fn client_hosted(&self, request_id: u32, base_app: Option<SocketAddrV4>) -> io::Result<()> {
        self.link_stream.send(&Message::ClientHosted { request_id, base_app })
    }

    /// The app above asks it to host a global, as its request of this id: refused while
    /// it drains, the base app answering otherwise.
    fn host_global(&mut self, request_id: u32, name: String, state: Vec<u8>) {

        if !self.draining {
            self.events.push_back(BaseLinkEvent::HostGlobal { request_id, name, state });
            return;
        }

        debug!(name, "Refused to host a global: draining");
        if let Err(e) = self.global_hosted(request_id, false) {
            warn!(name, "Failed to answer the app above: {e}");
        }

    }

    /// Answer the request of this id to host a global, whether it hosts it, see
    /// [`BaseLinkEvent::HostGlobal`].
    pub fn global_hosted(&self, request_id: u32, hosted: bool) -> io::Result<()> {
        self.link_stream.send(&Message::GlobalHosted { request_id, hosted })
    }

    // -- Its status --

    /// Tell the app above its number of players, its load and where it is bound, if
    /// they changed since it last told them, or if the link came back since. Draining,
    /// it no longer tells them, which would register it again.
    pub fn tell_status(&mut self, players: u32, load: f32, bind: Option<SocketAddrV4>) {

        let told = self.told_status.as_ref()
            .is_some_and(|told| told.players == players && (load - told.load).abs() < NOTICEABLE_LOAD_CHANGE);
        if self.draining || told {
            return;
        }

        if self.link_stream.send(&Message::Status { players, load, bind }).is_ok() {
            self.told_status = Some(ToldStatus { players, load });
        }

    }

    /// Whether it drains, see [`Self::drain`].
    pub fn draining(&self) -> bool {
        self.draining
    }

    /// Unregister from the app above, which then hands it no more clients nor globals:
    /// it refuses those it is still asked to host, and keeps its link for those it has.
    pub fn drain(&mut self) -> io::Result<()> {
        self.draining = true;
        self.link_stream.send(&Message::Bye)
    }

    // -- Its clients --

    /// Have a base app host this client: the least loaded, this one maybe, or the one
    /// hosting this global. Its reply comes with what is attached, see
    /// [`BaseLinkEvent::ClientPlaced`], at once if it couldn't be asked.
    pub fn place_client(&mut self, client: ClientHost, global: Option<String>, pending: C) {

        let addr = client.addr;
        let request_id = self.new_request_id();
        let message = Message::ClientPlace { request_id, client, global };

        if let Err(e) = self.link_stream.send(&message) {
            warn!(%addr, "Failed to place a client: {e}");
            self.events.push_back(BaseLinkEvent::ClientPlaced { pending, base_app: None });
            return;
        }

        self.client_placements.insert(request_id, pending);

    }

    /// The id of a new request to the app above.
    fn new_request_id(&mut self) -> u32 {
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1);
        request_id
    }

    /// Send a call for the client of this account id, wherever it is.
    pub fn call_client(&self, account_id: u64, data: Vec<u8>) -> io::Result<()> {
        self.link_stream.send(&Message::ClientCall { account_id, data })
    }

    /// Tell the app above it no longer hosts the client of this account id.
    pub fn client_gone(&self, account_id: u64) -> io::Result<()> {
        self.link_stream.send(&Message::ClientGone { account_id })
    }

    // -- Its globals --

    /// Have a base app host a global of this name from this state, the least loaded.
    /// Its reply comes with what is attached, see [`BaseLinkEvent::GlobalPlaced`], at
    /// once if it couldn't be asked.
    pub fn place_global(&mut self, name: String, state: Vec<u8>, pending: G) {

        let request_id = self.new_request_id();
        let message = Message::GlobalPlace {
            request_id,
            name,
            state,
        };

        if let Err(e) = self.link_stream.send(&message) {
            warn!("Failed to place a global: {e}");
            self.events.push_back(BaseLinkEvent::GlobalPlaced { pending, placed: false });
            return;
        }

        self.global_placements.insert(request_id, pending);

    }

    /// Send a call for the global of this name, wherever it is.
    pub fn call_global(&self, name: String, data: Vec<u8>) -> io::Result<()> {
        self.link_stream.send(&Message::GlobalCall { name, data })
    }

    /// Tell the app above it no longer hosts the global of this name.
    pub fn global_dropped(&self, name: String) -> io::Result<()> {
        self.link_stream.send(&Message::GlobalDropped { name })
    }

}


#[cfg(test)]
mod tests {

    use std::time::{Duration, Instant};
    use std::net::TcpListener;

    use crate::link::{LinkId, LinkListener};

    use super::*;

    /// How long a test waits for what goes over its links, on the loopback.
    const SETTLE: Duration = Duration::from_millis(200);

    /// The client of a test.
    fn client() -> ClientHost {
        ClientHost {
            login_key: 1,
            addr: "127.0.0.1:5000".parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: None,
            account_id: 1,
            state: Vec::new(),
        }
    }

    /// A base app linked with the app above of a test.
    struct TestLink {
        /// The app above's listener, on the loopback.
        listener: LinkListener,
        /// The base app's link, on the listener's side.
        link: LinkId,
        /// The base app's side.
        base: BaseLinkStream<u8, u8>,
    }

    /// A link listener on the loopback, and a base app linked with it.
    fn linked() -> TestLink {

        let listener = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let stream = LinkStream::connect(listener.addr()).unwrap();
        assert_eq!(stream.event_timeout(SETTLE * 10), Some(LinkEvent::Linked(())));

        let link = match listener.event_timeout(SETTLE) {
            Some(LinkEvent::Linked(link)) => link,
            event => panic!("not linked: {event:?}"),
        };

        TestLink { listener, link, base: BaseLinkStream::new(stream) }

    }

    /// The next message the listener receives, waited for no longer than [`SETTLE`].
    fn next_message(listener: &LinkListener) -> Option<Message> {
        match listener.event_timeout(SETTLE)? {
            LinkEvent::Message(_, message) => Some(message),
            _ => None,
        }
    }

    /// The base app's next event, waited for no longer than [`SETTLE`].
    fn settle(base: &mut BaseLinkStream<u8, u8>) -> Option<BaseLinkEvent<u8, u8>> {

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
        assert_eq!(settle(&mut linked.base), Some(BaseLinkEvent::ClientPlaced { pending: 7, base_app }));

    }

    /// A placement that can't be asked is answered at once, placed nowhere.
    #[test]
    fn unsent_placement() {

        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut base = BaseLinkStream::<u8, u8>::new(LinkStream::connect(nobody).unwrap());

        base.place_global("battle:3".to_string(), Vec::new(), 4);
        assert_eq!(base.poll(), Some(BaseLinkEvent::GlobalPlaced { pending: 4, placed: false }));

    }

    /// The status is told again only once it changed noticeably.
    #[test]
    fn status_told_on_change() {

        let mut linked = linked();

        linked.base.tell_status(1, 0.5, None);
        linked.base.tell_status(1, 0.52, None);
        linked.base.tell_status(2, 0.52, None);

        assert_eq!(next_message(&linked.listener), status(1, 0.5));
        assert_eq!(next_message(&linked.listener), status(2, 0.52));
        assert_eq!(next_message(&linked.listener), None);

    }

    /// The status message of these players and this load, of a base app bound nowhere.
    fn status(players: u32, load: f32) -> Option<Message> {
        Some(Message::Status { players, load, bind: None })
    }

    /// Draining, it unregisters, tells no status, and refuses what it is asked to host.
    #[test]
    fn draining_refuses() {

        let mut linked = linked();

        linked.base.drain().unwrap();
        linked.base.tell_status(1, 0.5, None);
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
