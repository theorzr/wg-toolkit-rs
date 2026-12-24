//! An app's side of its link with the hub: it places clients and globals, each reply
//! given back with what the app attached to its request. A login app only places the
//! clients logging in. A base app also registers with its status, and is asked to host
//! clients and globals. Draining, it unregisters and refuses what it is still asked to
//! host, see the [`super`] module's "Draining".

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::{SocketAddrV4, ToSocketAddrs};
use std::time::{Duration, Instant};
use std::io;

use mio::{Interest, Registry, Token};
use tracing::{debug, warn};
use mio::event::Source;

use super::{HostedId, HostedState, HubStream, HubStreamEvent, Message, Role};


/// How often the hub is told the app's status, which also tells them it still runs. Our
/// choice, well below the silence after which the hub drops an app.
const STATUS_PERIOD: Duration = Duration::from_secs(1);

/// The link of an app with the hub. Each placement it asks carries what the app attached
/// to it, a `P`, which comes back with its reply.
#[derive(Debug)]
pub struct HubLink<P> {
    /// The link itself.
    hub_stream: HubStream,
    /// Whether it is linked now, as last told by the link.
    linked: bool,
    /// The hub's process id, none until first linked: another one is a hub started again.
    hub_process_id: Option<u32>,
    /// The status last told, none when it should be told again.
    told_status: Option<ToldStatus>,
    /// Whether it drains, unregistered, see [`Self::drain`].
    draining: bool,
    /// The id its next request gets, wrapping around.
    next_request_id: u32,
    /// What it asked the hub to place, by the id of the request waiting for a reply.
    placements: HashMap<u32, Placement<P>>,
    /// The names of the globals it is moving to another base app, until the app is told how
    /// it went, see [`Self::place`].
    moving_globals: HashSet<String>,
    /// How many times it hosts each client or global: twice for a client while it is
    /// replaced by another of the same account, or switched to where it already is, never
    /// more than once for a global.
    hosted: HashMap<HostedId, u32>,
    /// What happened, for the app to be told, see [`Self::next_event`].
    events: VecDeque<HubLinkEvent<P>>,
}

/// What it asked the hub to place, waiting for a reply.
#[derive(Debug)]
struct Placement<P> {
    /// What it places.
    id: HostedId,
    /// What the app attached to it.
    pending: P,
}

/// A status told the hub, see [`Message::Status`].
#[derive(Debug)]
struct ToldStatus {
    /// The number of players told.
    players: u32,
    /// When it was told.
    told_at: Instant,
}

/// What the hub asks or answers a base app, see [`HubLink::next_event`].
#[derive(Debug, Clone, PartialEq)]
pub enum HubLinkEvent<P> {
    /// The hub asks it to host a client or a global, never while it drains: it answers with
    /// [`HubLink::hosted`].
    Host {
        /// The request's id, which the answer gives back.
        request_id: u32,
        /// What to host.
        state: HostedState,
    },
    /// What it asked to place was placed on a base app, or on none, see
    /// [`HubLink::place`].
    Placed {
        /// What it asked to place.
        id: HostedId,
        /// What it attached to the placement.
        pending: P,
        /// The address of the base app hosting it, as its clients are told it, none if
        /// none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call for a client or a global it hosts, never for one moving.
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
}

impl<P> HubLink<P> {

    /// Link an app of this role, bound there, with the hub listening at this address, as
    /// its events are asked for, see [`HubStream::connect`].
    pub fn connect(hub: impl ToSocketAddrs, role: Role, bind: SocketAddrV4) -> io::Result<Self> {
        Ok(Self::new(HubStream::connect(hub, role, Some(bind))?))
    }

    /// The app's side of this link, nothing told yet.
    fn new(hub_stream: HubStream) -> Self {
        Self {
            hub_stream,
            linked: false,
            hub_process_id: None,
            told_status: None,
            draining: false,
            next_request_id: 0,
            placements: HashMap::new(),
            moving_globals: HashSet::new(),
            hosted: HashMap::new(),
            events: VecDeque::new(),
        }
    }

    // -- Its link --

    /// The next event, if any, those of the link itself handled meanwhile: the calls for a
    /// global moving are sent back to the hub, which makes them where it then is.
    ///
    /// It never blocks, and must be called until it gives none before waiting on the
    /// [`mio::Poll`] the link is registered with, see [`HubStream::next_event`]. The other
    /// methods send without ever blocking either, see [`HubStream::send`].
    pub fn next_event(&mut self) -> Option<HubLinkEvent<P>> {

        while let Some(event) = self.hub_stream.next_event() {
            self.handle(event);
        }

        while let Some(event) = self.events.pop_front() {
            match event {
                HubLinkEvent::Call { id: HostedId::Global(name), data } if self.is_moving(&name) => {
                    if let Err(e) = self.call(HostedId::Global(name), data) {
                        warn!("Failed to send back a call to a global moving: {e}");
                    }
                }
                HubLinkEvent::Placed { id, pending, base_app } => {
                    let moved = matches!(&id, HostedId::Global(name) if self.moving_globals.remove(name));
                    if moved && base_app.is_some() {
                        self.gone(id.clone());
                    }
                    return Some(HubLinkEvent::Placed { id, pending, base_app });
                }
                event => return Some(event),
            }
        }

        None

    }

    /// Handle an event of the link, queuing what the app is to be told.
    fn handle(&mut self, event: HubStreamEvent) {
        match event {
            HubStreamEvent::Linked(()) => {
                self.linked();
            }
            HubStreamEvent::Unlinked(()) => {
                self.unlinked();
            }
            HubStreamEvent::Message((), Message::Hello { process_id, .. }) => {
                if self.hub_process_id.replace(process_id) == Some(process_id) {
                    self.events.push_back(HubLinkEvent::GivenUp);
                }
            }
            HubStreamEvent::Message((), Message::Host { request_id, state }) => {
                self.host(request_id, state);
            }
            HubStreamEvent::Message((), Message::Placed { request_id, base_app }) => {
                if let Some(placement) = self.placements.remove(&request_id) {
                    self.events.push_back(placement.answered(base_app));
                }
            }
            HubStreamEvent::Message((), Message::Call { id, data }) => {
                self.events.push_back(HubLinkEvent::Call { id, data });
            }
            // What it hosts itself isn't lost: the hub may tell late of where it was before.
            HubStreamEvent::Message((), Message::Lost { id }) => {
                if !self.hosted.contains_key(&id) {
                    self.events.push_back(HubLinkEvent::Lost { id });
                }
            }
            HubStreamEvent::Message((), message) => {
                warn!("Ignored an unexpected message from the hub: {message:?}");
            }
        }
    }

    /// The link opened: the hub, knowing nothing of the app, is told everything it hosts,
    /// that it drains if it does, and its status again.
    fn linked(&mut self) {

        self.linked = true;
        self.told_status = None;

        let hosted = self.hosted.keys()
            .map(|id| Message::Here { id: id.clone() });
        let drain = self.draining.then_some(Message::Drain);
        let messages = hosted.chain(drain).collect::<Vec<_>>();

        for message in messages {
            self.tell(&message);
        }

    }

    /// The link closed: the replies to the placements asked never come, each answered at
    /// once, placed nowhere.
    fn unlinked(&mut self) {

        self.linked = false;

        let unanswered = self.placements.drain()
            .map(|(_, placement)| placement.answered(None));
        self.events.extend(unanswered);

    }

    /// Tell the hub this, if linked: otherwise, it is told what is here once linked again.
    fn tell(&mut self, message: &Message) {
        if self.linked {
            if let Err(e) = self.hub_stream.send(message) {
                debug!("Failed to tell the hub: {e}");
            }
        }
    }

    /// The hub asks it to host this, as this request: refused while it drains, the app
    /// answering otherwise.
    fn host(&mut self, request_id: u32, state: HostedState) {

        if !self.draining {
            self.events.push_back(HubLinkEvent::Host { request_id, state });
            return;
        }

        let id = state.id();
        debug!(%id, "Refused to host: draining");
        if let Err(e) = self.hosted(request_id, id, None) {
            warn!("Failed to answer the hub: {e}");
        }

    }

    /// Answer this request to host what has this id: it hosts it, its clients to be told
    /// this address, or it doesn't, see [`HubLinkEvent::Host`]. It then hosts it until
    /// [`Self::gone`].
    pub fn hosted(
        &mut self,
        request_id: u32,
        id: HostedId,
        base_app: Option<SocketAddrV4>,
    ) -> io::Result<()> {

        // A proxy's client has no account, and gets no calls.
        if base_app.is_some() && id != HostedId::Client(0) {
            let is_global = matches!(id, HostedId::Global(_));
            let times = self.hosted.entry(id).or_default();
            *times = if is_global { 1 } else { *times + 1 };
        }

        self.hub_stream.send(&Message::Hosted { request_id, base_app })

    }

    // -- Its status --

    /// Tell the hub it hosts what has this id, though the hub didn't ask, until [`Self::gone`]: a
    /// client that another base app gave it, say.
    pub fn here(&mut self, id: HostedId) {
        *self.hosted.entry(id.clone()).or_default() += 1;
        self.tell(&Message::Here { id });
    }

    /// Tell the hub its number of players and its load, see [`Message::Status`]. To be
    /// called often: the hub is told every [`STATUS_PERIOD`], and at once when the number of
    /// players changes or the link comes back.
    pub fn tell_status(&mut self, players: u32, load: f32) {

        let told = self.told_status.as_ref()
            .is_some_and(|told| told.players == players && told.told_at.elapsed() < STATUS_PERIOD);

        if self.linked && !told {
            self.tell(&Message::Status { players, load });
            self.told_status = Some(ToldStatus { players, told_at: Instant::now() });
        }

    }

    /// When it next has something to do without anything coming, telling its status or
    /// linking again: the app waits no longer.
    pub fn next_deadline(&self) -> Instant {

        let next_status = self.told_status.as_ref()
            .filter(|_| self.linked)
            .map(|told| told.told_at + STATUS_PERIOD);

        self.hub_stream.next_try()
            .or(next_status)
            .unwrap_or_else(|| Instant::now() + STATUS_PERIOD)

    }

    /// Whether it drains, see [`Self::drain`].
    pub fn draining(&self) -> bool {
        self.draining
    }

    /// Unregister from the hub, which then hands it no more clients nor globals: it refuses
    /// those it is still asked to host, and keeps its link for those it has.
    pub fn drain(&mut self) {
        self.draining = true;
        self.tell(&Message::Drain);
    }

    // -- Its clients and globals --

    /// Have a base app host this: the least loaded, this one maybe, or the one hosting the
    /// global of the name it goes beside. Its reply comes with what is attached, see
    /// [`HubLinkEvent::Placed`], at once if the hub can't be asked.
    ///
    /// Placing a global it hosts moves it to another base app, from its whole state, which
    /// must not change until the reply: the app gets no call for it meanwhile. It is then
    /// gone from here, or stays if no base app takes it.
    pub fn place(&mut self, state: HostedState, beside: Option<String>, pending: P) {

        let id = state.id();
        if let HostedId::Global(name) = &id {
            if self.hosted.contains_key(&id) {
                self.moving_globals.insert(name.clone());
            }
        }

        let placement = Placement { id: id.clone(), pending };
        let request_id = self.next_request_id;
        self.next_request_id = self.next_request_id.wrapping_add(1);

        match self.hub_stream.send(&Message::Place { request_id, state, beside }) {
            Ok(()) => {
                self.placements.insert(request_id, placement);
            }
            Err(e) => {
                warn!(%id, "Failed to place: {e}");
                self.events.push_back(placement.answered(None));
            }
        }

    }

    /// Whether it is moving the global of this name, see [`Self::place`].
    pub fn is_moving(&self, name: &str) -> bool {
        self.moving_globals.contains(name)
    }

    /// How many clients and globals it is placing, those moving included.
    pub fn placing_count(&self) -> usize {
        self.placements.len()
    }

    /// Whether it is placing something whose attachment is as told.
    pub fn is_placing(&self, mut matches: impl FnMut(&P) -> bool) -> bool {
        self.placements.values().any(|placement| matches(&placement.pending))
    }

    /// Send a call for the client or the global of this id, wherever it is.
    pub fn call(&mut self, id: HostedId, data: Vec<u8>) -> io::Result<()> {
        self.hub_stream.send(&Message::Call { id, data })
    }

    /// It no longer hosts what has this id, once for each time it did, see
    /// [`Self::hosted`]: the hub is told once it doesn't at all.
    pub fn gone(&mut self, id: HostedId) {

        let Some(times) = self.hosted.get_mut(&id) else { return };
        *times -= 1;

        if *times == 0 {
            self.hosted.remove(&id);
            self.tell(&Message::Gone { id });
        }

    }

}

impl<P> Placement<P> {

    /// What the app is told once the hub answers it, placed on this base app or on none.
    fn answered(self, base_app: Option<SocketAddrV4>) -> HubLinkEvent<P> {
        HubLinkEvent::Placed { id: self.id, pending: self.pending, base_app }
    }

}

impl<P> Source for HubLink<P> {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.hub_stream.register(registry, token, interests)
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.hub_stream.reregister(registry, token, interests)
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.hub_stream.deregister(registry)
    }

}


#[cfg(test)]
mod tests {

    use std::process;
    use std::time::{Duration, Instant};
    use std::net::TcpListener;

    use mio::{Events, Poll};

    use crate::hub::{ClientState, GlobalState, HubAppId, HubListener};
    use crate::hub::stream::RELINK_DELAY;

    use crate::hub::tests::link;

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
        listener: HubListener,
        /// The base app's link, on the listener's side.
        link: HubAppId,
        /// The base app's side.
        base: HubLink<u8>,
    }

    /// Where the base apps are bound.
    fn bind() -> SocketAddrV4 {
        "127.0.0.1:20017".parse().unwrap()
    }

    /// A hub listener on the loopback, and a base app linked with it.
    fn linked() -> TestLink {

        let mut listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut stream = HubStream::connect(listener.addr(), Role::Base, Some(bind())).unwrap();
        link(&mut listener, &mut stream);
        assert_eq!(stream.event_timeout(SETTLE * 10), Some(HubStreamEvent::Linked(())));

        let link = accept(&mut listener);

        let mut base = HubLink::new(stream);
        base.linked();

        TestLink { listener, link, base }

    }

    /// The link wakes the loop waiting for its events, long before its deadline.
    #[test]
    fn wakes() {

        let mut listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut poll = Poll::new().unwrap();
        let mut base = HubLink::<u8>::connect(listener.addr(), Role::Base, bind()).unwrap();
        poll.registry().register(&mut base, Token(0), Interest::READABLE).unwrap();
        poll.registry().register(&mut listener, Token(1), Interest::READABLE).unwrap();

        let start = Instant::now();
        while !base.linked && start.elapsed() < SETTLE {
            while listener.next_event().is_some() {}
            assert_eq!(base.next_event(), None);
            if !base.linked {
                poll.poll(&mut Events::with_capacity(8), Some(SETTLE)).unwrap();
            }
        }

        assert!(base.linked);
        assert!(start.elapsed() < SETTLE / 2);

    }

    /// The link this listener gets, of a base app introducing itself.
    fn accept(listener: &mut HubListener) -> HubAppId {

        let Some(HubStreamEvent::Linked(link)) = listener.event_timeout(SETTLE) else { panic!("not linked") };
        let hello = Message::Hello {
            role: Some(Role::Base),
            bind: Some(bind()),
            process_id: process::id(),
        };
        assert_eq!(next_message(listener), Some(hello));

        link

    }

    /// The next message the listener receives, waited for no longer than [`SETTLE`].
    fn next_message(listener: &mut HubListener) -> Option<Message> {
        match listener.event_timeout(SETTLE)? {
            HubStreamEvent::Message(_, message) => Some(message),
            _ => None,
        }
    }

    /// The base app's next event, waited for no longer than [`SETTLE`].
    fn settle(base: &mut HubLink<u8>) -> Option<HubLinkEvent<u8>> {

        let deadline = Instant::now() + SETTLE;
        while Instant::now() < deadline {
            if let Some(event) = base.next_event() {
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

        let request_id = match next_message(&mut linked.listener) {
            Some(Message::Place { request_id, beside, .. }) => {
                assert_eq!(beside.as_deref(), Some("battle:3"));
                request_id
            }
            message => panic!("not a placement: {message:?}"),
        };

        let base_app = Some("127.0.0.1:20020".parse().unwrap());
        linked.listener.send(linked.link, &Message::Placed { request_id, base_app }).unwrap();
        assert_eq!(settle(&mut linked.base), Some(HubLinkEvent::Placed { id: client().id(), pending: 7, base_app }));

    }

    /// Unlinked by the hub, what it asked is answered. Linked again with the same one, it
    /// tells what is here, and gives up what the hub told the others is lost.
    #[test]
    fn linked_again() {

        let mut listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut base = HubLink::<u8>::connect(listener.addr(), Role::Base, bind()).unwrap();
        self::link(&mut listener, &mut base.hub_stream);
        let link = accept(&mut listener);
        assert_eq!(settle(&mut base), None);

        listener.send(link, &Message::Host { request_id: 4, state: client() }).unwrap();
        assert_eq!(settle(&mut base), Some(HubLinkEvent::Host { request_id: 4, state: client() }));
        base.hosted(4, client().id(), Some(bind())).unwrap();
        assert_eq!(next_message(&mut listener), Some(Message::Hosted { request_id: 4, base_app: Some(bind()) }));

        base.place(client(), None, 7);
        assert!(matches!(next_message(&mut listener), Some(Message::Place { .. })));
        listener.unlink(link);
        assert_eq!(settle(&mut base), Some(HubLinkEvent::Placed { id: client().id(), pending: 7, base_app: None }));
        assert_eq!(listener.event_timeout(SETTLE), Some(HubStreamEvent::Unlinked(link)));

        std::thread::sleep(RELINK_DELAY);
        self::link(&mut listener, &mut base.hub_stream);
        accept(&mut listener);
        assert_eq!(settle(&mut base), Some(HubLinkEvent::GivenUp));
        assert_eq!(settle(&mut base), None);
        assert_eq!(next_message(&mut listener), Some(Message::Here { id: client().id() }));

    }

    /// The calls for a global moving are sent back, even once the hub answered, until the
    /// app is told. It is then gone from here, or stays and gets its calls if none took it.
    #[test]
    fn moved_global() {

        let mut linked = linked();
        let call = Message::Call { id: global().id(), data: vec![1] };
        linked.base.hosted(0, global().id(), Some(bind())).unwrap();
        assert!(matches!(next_message(&mut linked.listener), Some(Message::Hosted { .. })));

        for base_app in [None, Some("127.0.0.1:20020".parse().unwrap())] {

            linked.base.place(global(), None, 3);
            assert!(linked.base.is_moving("training"));
            let Some(Message::Place { request_id, .. }) = next_message(&mut linked.listener) else { panic!("not placed") };

            linked.listener.send(linked.link, &call).unwrap();
            linked.listener.send(linked.link, &Message::Placed { request_id, base_app }).unwrap();
            assert_eq!(settle(&mut linked.base), Some(HubLinkEvent::Placed { id: global().id(), pending: 3, base_app }));
            assert_eq!(next_message(&mut linked.listener), Some(call.clone()));
            assert!(!linked.base.is_moving("training"));

            if base_app.is_none() {
                linked.listener.send(linked.link, &call).unwrap();
                assert_eq!(settle(&mut linked.base), Some(HubLinkEvent::Call { id: global().id(), data: vec![1] }));
            }

        }

        assert_eq!(next_message(&mut linked.listener), Some(Message::Gone { id: global().id() }));

    }

    /// A client hosted twice, its second replacing the first, is gone once both are.
    #[test]
    fn client_hosted_twice() {

        let mut linked = linked();
        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        for id in 0..2 {
            linked.base.hosted(id, HostedId::Client(1), base_app).unwrap();
            assert_eq!(next_message(&mut linked.listener), Some(Message::Hosted { request_id: id, base_app }));
        }

        linked.base.gone(HostedId::Client(1));
        assert_eq!(next_message(&mut linked.listener), None);
        linked.base.gone(HostedId::Client(1));
        assert_eq!(next_message(&mut linked.listener), Some(Message::Gone { id: HostedId::Client(1) }));

    }

    /// A placement that can't be asked is answered at once, placed nowhere.
    #[test]
    fn unsent_placement() {

        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut base = HubLink::<u8>::connect(nobody, Role::Base, bind()).unwrap();

        base.place(global(), None, 4);
        assert_eq!(base.next_event(), Some(HubLinkEvent::Placed { id: global().id(), pending: 4, base_app: None }));

    }

    /// The status is told at once when the players change, and otherwise every
    /// [`STATUS_PERIOD`], even draining.
    #[test]
    fn status_told_regularly() {

        let mut linked = linked();

        linked.base.tell_status(1, 0.5);
        linked.base.tell_status(1, 0.6);
        linked.base.tell_status(2, 0.7);
        assert_eq!(next_message(&mut linked.listener), status(1, 0.5));
        assert_eq!(next_message(&mut linked.listener), status(2, 0.7));
        assert_eq!(next_message(&mut linked.listener), None);

        linked.base.drain();
        linked.base.told_status.as_mut().unwrap().told_at -= STATUS_PERIOD;
        linked.base.tell_status(2, 0.8);
        assert_eq!(next_message(&mut linked.listener), Some(Message::Drain));
        assert_eq!(next_message(&mut linked.listener), status(2, 0.8));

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
        assert_eq!(next_message(&mut linked.listener), Some(Message::Drain));
        assert_eq!(next_message(&mut linked.listener), status(1, 0.5));

        let host_client = Message::Host { request_id: 2, state: client() };
        let host_global = Message::Host { request_id: 3, state: global() };
        linked.listener.send(linked.link, &host_client).unwrap();
        linked.listener.send(linked.link, &host_global).unwrap();

        assert_eq!(settle(&mut linked.base), None);
        assert_eq!(next_message(&mut linked.listener), Some(Message::Hosted { request_id: 2, base_app: None }));
        assert_eq!(next_message(&mut linked.listener), Some(Message::Hosted { request_id: 3, base_app: None }));

    }

}
