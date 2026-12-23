//! An app's side of its links with the hubs: it places clients and globals, each reply
//! given back with what the app attached to its request. A login app only places the
//! clients logging in. A base app also registers with its status, and is asked to host
//! clients and globals. Draining, it unregisters and refuses what it is still asked to
//! host, see the [`super`] module's "Draining".
//!
//! It asks one hub at a time, and the next once that one fails, but tells them all what it
//! is and what it hosts, see the [`super`] module's "Hubs".

use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};
use std::cell::Cell;
use std::io;

use tracing::{debug, info, warn};

use super::{HostedId, HostedState, LinkEvent, LinkStream, Message, Role};


/// How often the hubs are told the app's status, which also tells them it still runs. Our
/// choice, well below the silence after which a hub drops an app.
const STATUS_PERIOD: Duration = Duration::from_secs(1);

/// The links of an app with the hubs. Each placement it asks carries what the app attached
/// to it, a `P`, which comes back with its reply.
#[derive(Debug)]
pub struct AppLinkStream<P> {
    /// Its links, one with each hub.
    hubs: Vec<HubLink>,
    /// The index of the hub it asks, kept until it fails, which only sending tells.
    hub: Cell<usize>,
    /// Whether it drains, unregistered, see [`Self::drain`].
    draining: bool,
    /// The id its next request gets, wrapping around.
    next_request_id: u32,
    /// What is being placed, by the id of the request waiting for a reply.
    placements: HashMap<u32, Placement<P>>,
    /// How many times it hosts each client or global: twice for a client while it is
    /// replaced by another of the same account, or switched to where it already is, never
    /// more than once for a global.
    hosted: HashMap<HostedId, u32>,
    /// What happened, for the app to be told, see [`Self::poll`].
    events: VecDeque<AppLinkEvent<P>>,
}

/// The link of an app with a hub.
#[derive(Debug)]
struct HubLink {
    /// The link.
    link_stream: LinkStream,
    /// Whether it is linked now.
    linked: bool,
    /// The hub's process id, none until first linked: another one is a hub started again.
    process_id: Option<u32>,
    /// The status last told it, none when it should be told again.
    told_status: Option<ToldStatus>,
}

/// A placement asked, waiting for its reply.
#[derive(Debug)]
struct Placement<P> {
    /// The index of the hub asked.
    hub: usize,
    /// What the app attached to it.
    pending: P,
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
    /// When it was told.
    told_at: Instant,
}

/// What the hub asks or answers a base app, see [`AppLinkStream::poll`].
#[derive(Debug, Clone, PartialEq)]
pub enum AppLinkEvent<P> {
    /// The hub asks it to host a client or a global, never while it drains: it answers with
    /// [`AppLinkStream::hosted`].
    Host {
        /// The request's id, which the answer gives back.
        request_id: HubRequestId,
        /// What to host.
        state: HostedState,
    },
    /// What it asked to place was placed on a base app, or on none, see
    /// [`AppLinkStream::place`].
    Placed {
        /// What it attached to the placement.
        pending: P,
        /// The address of the base app hosting it, as its clients are told it, none if
        /// none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call for a client or a global it hosts.
    Call {
        /// What it is for.
        id: HostedId,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// A client or a global of another base app is gone with it.
    Lost {
        /// What is lost.
        id: HostedId,
    },
    /// The hub had dropped it, for its silence say, and told every other base app that all
    /// it hosts is lost. Linked again, it is to give up what the others already did: its
    /// globals, and its clients' places in those of the others.
    GivenUp,
    /// The hub tells it to exit.
    Bye,
}

impl<P> AppLinkStream<P> {

    /// The app's side of these links, one with each hub, the first asked first, nothing
    /// told yet.
    pub fn new(link_streams: Vec<LinkStream>) -> Self {
        let hubs = link_streams.into_iter()
            .map(|link_stream| HubLink {
                link_stream,
                linked: false,
                process_id: None,
                told_status: None,
            })
            .collect();
        Self {
            hubs,
            hub: Cell::new(0),
            draining: false,
            next_request_id: 0,
            placements: HashMap::new(),
            hosted: HashMap::new(),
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
    pub fn poll(&mut self) -> Option<AppLinkEvent<P>> {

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
            LinkEvent::Message((), Message::Hello { process_id, .. }) => {
                if self.hubs[hub].process_id.replace(process_id) == Some(process_id) {
                    self.events.push_back(AppLinkEvent::GivenUp);
                }
            }
            LinkEvent::Message((), Message::Bye) => {
                self.events.push_back(AppLinkEvent::Bye);
            }
            LinkEvent::Message((), Message::Host { request_id, state }) => {
                self.host(HubRequestId { hub, id: request_id }, state);
            }
            LinkEvent::Message((), Message::Placed { request_id, base_app }) => {
                if let Some(placement) = self.placements.remove(&request_id) {
                    self.events.push_back(AppLinkEvent::Placed { pending: placement.pending, base_app });
                }
            }
            LinkEvent::Message((), Message::Call { id, data }) => {
                self.events.push_back(AppLinkEvent::Call { id, data });
            }
            // What it hosts itself isn't lost: a hub may tell late of where it was before.
            LinkEvent::Message((), Message::Lost { id }) => {
                if !self.hosted.contains_key(&id) {
                    self.events.push_back(AppLinkEvent::Lost { id });
                }
            }
            LinkEvent::Message((), message) => {
                warn!("Ignored an unexpected message from a hub: {message:?}");
            }
        }
    }

    /// The link with this hub opened: it is told everything the app hosts, knowing
    /// nothing of it, that the app drains if it does, and its status again.
    fn linked(&mut self, hub: usize) {

        let hub_link = &mut self.hubs[hub];
        hub_link.linked = true;
        hub_link.told_status = None;

        let hosted = self.hosted.keys()
            .map(|id| Message::Here { id: id.clone() });
        let bye = self.draining.then_some(Message::Bye);

        for message in hosted.chain(bye) {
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

        let unanswered = self.placements
            .extract_if(|_, placement| placement.hub == hub)
            .map(|(_, placement)| AppLinkEvent::Placed { pending: placement.pending, base_app: None });
        self.events.extend(unanswered);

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

    /// A hub asks it to host this, as this request: refused while it drains, the app
    /// answering otherwise.
    fn host(&mut self, request_id: HubRequestId, state: HostedState) {

        if !self.draining {
            self.events.push_back(AppLinkEvent::Host { request_id, state });
            return;
        }

        let id = state.id();
        debug!(%id, "Refused to host: draining");
        if let Err(e) = self.hosted(request_id, id, None) {
            warn!("Failed to answer a hub: {e}");
        }

    }

    /// Answer this request to host what has this id: it hosts it, its clients to be told
    /// this address, or it doesn't, see [`AppLinkEvent::Host`]. It then hosts it until
    /// [`Self::gone`].
    pub fn hosted(
        &mut self,
        request_id: HubRequestId,
        id: HostedId,
        base_app: Option<SocketAddrV4>,
    ) -> io::Result<()> {

        // A proxy's client has no account, and gets no calls.
        if base_app.is_some() && id != HostedId::Client(0) {
            let times = self.hosted.entry(id.clone()).or_default();
            match id {
                HostedId::Client(_) => *times += 1,
                HostedId::Global(_) => *times = 1,
            }
            self.tell_all(&Message::Here { id }, Some(request_id.hub));
        }

        self.hubs[request_id.hub].link_stream.send(&Message::Hosted { request_id: request_id.id, base_app })

    }

    // -- Its status --

    /// Tell the hubs its number of players and its load, see [`Message::Status`]. To be
    /// called often: each hub is told every [`STATUS_PERIOD`], and at once when the number
    /// of players changes or its link comes back.
    pub fn tell_status(&mut self, players: u32, load: f32) {

        for hub_link in self.hubs.iter_mut().filter(|hub_link| hub_link.linked) {

            let told = hub_link.told_status.as_ref()
                .is_some_and(|told| told.players == players && told.told_at.elapsed() < STATUS_PERIOD);
            if told {
                continue;
            }

            if hub_link.link_stream.send(&Message::Status { players, load }).is_ok() {
                hub_link.told_status = Some(ToldStatus { players, told_at: Instant::now() });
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

    // -- Its clients and globals --

    /// Have a base app host this: the least loaded, this one maybe, or the one hosting the
    /// global of the name it goes beside. Its reply comes with what is attached, see
    /// [`AppLinkEvent::Placed`], at once if no hub could be asked.
    pub fn place(&mut self, state: HostedState, beside: Option<String>, pending: P) {

        let id = state.id();
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1);

        match self.send(&Message::Place { request_id, state, beside }) {
            Ok(hub) => {
                self.placements.insert(request_id, Placement { hub, pending });
            }
            Err(e) => {
                warn!(%id, "Failed to place: {e}");
                self.events.push_back(AppLinkEvent::Placed { pending, base_app: None });
            }
        }

    }

    /// How many clients and globals it is placing.
    pub fn placing_count(&self) -> usize {
        self.placements.len()
    }

    /// Whether it is placing something whose attachment is as told.
    pub fn is_placing(&self, mut matches: impl FnMut(&P) -> bool) -> bool {
        self.placements.values().any(|placement| matches(&placement.pending))
    }

    /// Send a call for the client or the global of this id, wherever it is.
    pub fn call(&self, id: HostedId, data: Vec<u8>) -> io::Result<()> {
        self.send(&Message::Call { id, data }).map(|_| ())
    }

    /// It no longer hosts what has this id, once for each time it did, see
    /// [`Self::hosted`]: the hubs are told once it doesn't at all.
    pub fn gone(&mut self, id: HostedId) {

        let Some(times) = self.hosted.get_mut(&id) else { return };
        *times -= 1;

        if *times == 0 {
            self.hosted.remove(&id);
            self.tell_all(&Message::Gone { id }, None);
        }

    }

}


#[cfg(test)]
mod tests {

    use std::process;
    use std::time::{Duration, Instant};
    use std::net::TcpListener;

    use crate::link::{ClientState, GlobalState, LinkId, LinkListener};
    use crate::link::stream::RELINK_DELAY;

    use super::*;

    /// How long a test waits for what goes over its links, on the loopback.
    const SETTLE: Duration = Duration::from_millis(200);

    /// The client of a test.
    fn client() -> HostedState {
        HostedState::Client(ClientState {
            login_key: 1,
            addr: "127.0.0.1:5000".parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: None,
            account_id: 1,
            app_state: Vec::new(),
        })
    }

    /// The global of a test.
    fn global() -> HostedState {
        HostedState::Global(GlobalState { name: "training".to_string(), app_state: Vec::new() })
    }

    /// A base app linked with the hub of a test.
    struct TestLink {
        /// The hub's listener, on the loopback.
        listener: LinkListener,
        /// The base app's link, on the listener's side.
        link: LinkId,
        /// The base app's side.
        base: AppLinkStream<u8>,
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
    fn settle(base: &mut AppLinkStream<u8>) -> Option<AppLinkEvent<u8>> {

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
        linked.base.place(client(), Some("battle:3".to_string()), 7);

        let request_id = match next_message(&linked.listener) {
            Some(Message::Place { request_id, beside, .. }) => {
                assert_eq!(beside.as_deref(), Some("battle:3"));
                request_id
            }
            message => panic!("not a placement: {message:?}"),
        };

        let base_app = Some("127.0.0.1:20020".parse().unwrap());
        linked.listener.send(linked.link, &Message::Placed { request_id, base_app }).unwrap();
        assert_eq!(settle(&mut linked.base), Some(AppLinkEvent::Placed { pending: 7, base_app }));

    }

    /// It asks the next hub once the first fails, and keeps to it once the first comes
    /// back, which is told all it hosts, as the next was at once.
    #[test]
    fn failing_hub() {

        let first = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let second = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut base = AppLinkStream::<u8>::connect(&[first.addr(), second.addr()], Role::Base, bind()).unwrap();
        let first_link = accept(&first);
        accept(&second);
        assert_eq!(settle(&mut base), None);

        // Hosting for the first is told the second.
        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        first.send(first_link, &Message::Host { request_id: 4, state: client() }).unwrap();
        let Some(AppLinkEvent::Host { request_id, state }) = settle(&mut base) else {
            panic!("not asked to host");
        };
        base.hosted(request_id, state.id(), base_app).unwrap();
        assert_eq!(next_message(&first), Some(Message::Hosted { request_id: 4, base_app }));
        assert_eq!(next_message(&second), Some(Message::Here { id: HostedId::Client(1) }));

        // The first unlinks it: what it was asked is answered, the second asked next.
        base.place(client(), None, 7);
        assert!(matches!(next_message(&first), Some(Message::Place { .. })));
        first.unlink(first_link);
        assert_eq!(settle(&mut base), Some(AppLinkEvent::Placed { pending: 7, base_app: None }));
        base.place(client(), None, 8);
        assert!(matches!(next_message(&second), Some(Message::Place { .. })));

        // The first comes back, told what is here, but the second is still asked. It is the
        // same one, which had told the others that all here is lost.
        std::thread::sleep(RELINK_DELAY);
        assert_eq!(settle(&mut base), Some(AppLinkEvent::GivenUp));
        assert_eq!(settle(&mut base), None);
        let told = std::iter::from_fn(|| first.event_timeout(SETTLE))
            .filter(|event| matches!(event, LinkEvent::Message(_, Message::Here { id: HostedId::Client(1) })))
            .count();
        assert_eq!(told, 1);
        base.call(global().id(), Vec::new()).unwrap();
        assert!(matches!(next_message(&second), Some(Message::Call { .. })));

    }

    /// A client hosted twice, its second replacing the first, is gone once both are.
    #[test]
    fn client_hosted_twice() {

        let mut linked = linked();
        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        for id in 0..2 {
            linked.base.hosted(HubRequestId { hub: 0, id }, HostedId::Client(1), base_app).unwrap();
            assert_eq!(next_message(&linked.listener), Some(Message::Hosted { request_id: id, base_app }));
        }

        linked.base.gone(HostedId::Client(1));
        assert_eq!(next_message(&linked.listener), None);
        linked.base.gone(HostedId::Client(1));
        assert_eq!(next_message(&linked.listener), Some(Message::Gone { id: HostedId::Client(1) }));

    }

    /// A placement that can't be asked is answered at once, placed nowhere.
    #[test]
    fn unsent_placement() {

        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut base = AppLinkStream::<u8>::connect(&[nobody], Role::Base, bind()).unwrap();

        base.place(global(), None, 4);
        assert_eq!(base.poll(), Some(AppLinkEvent::Placed { pending: 4, base_app: None }));

    }

    /// The status is told at once when the players change, and otherwise every
    /// [`STATUS_PERIOD`], even draining.
    #[test]
    fn status_told_regularly() {

        let mut linked = linked();

        linked.base.tell_status(1, 0.5);
        linked.base.tell_status(1, 0.6);
        linked.base.tell_status(2, 0.7);
        assert_eq!(next_message(&linked.listener), status(1, 0.5));
        assert_eq!(next_message(&linked.listener), status(2, 0.7));
        assert_eq!(next_message(&linked.listener), None);

        linked.base.drain();
        linked.base.hubs[0].told_status.as_mut().unwrap().told_at -= STATUS_PERIOD;
        linked.base.tell_status(2, 0.8);
        assert_eq!(next_message(&linked.listener), Some(Message::Bye));
        assert_eq!(next_message(&linked.listener), status(2, 0.8));

    }

    /// The status message of these players and this load, of a base app bound nowhere.
    fn status(players: u32, load: f32) -> Option<Message> {
        Some(Message::Status { players, load })
    }

    /// Draining, it unregisters, still tells its status, and refuses what it is asked to host.
    #[test]
    fn draining_refuses() {

        let mut linked = linked();

        linked.base.drain();
        linked.base.tell_status(1, 0.5);
        assert_eq!(next_message(&linked.listener), Some(Message::Bye));
        assert_eq!(next_message(&linked.listener), status(1, 0.5));

        let host_client = Message::Host { request_id: 2, state: client() };
        let host_global = Message::Host { request_id: 3, state: global() };
        linked.listener.send(linked.link, &host_client).unwrap();
        linked.listener.send(linked.link, &host_global).unwrap();

        assert_eq!(settle(&mut linked.base), None);
        assert_eq!(next_message(&linked.listener), Some(Message::Hosted { request_id: 2, base_app: None }));
        assert_eq!(next_message(&linked.listener), Some(Message::Hosted { request_id: 3, base_app: None }));

    }

}
