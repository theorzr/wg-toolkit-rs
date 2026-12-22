//! The managing side of the links with the base apps, a login app's or a manager's: it
//! registers them, has them host the clients logging in, and places the clients a
//! draining one hands over, telling at once when no base app hosts one, for a manager to
//! start one for the next. It routes the calls for clients to the base apps hosting
//! them, see the [`super`] module's "Calls".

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
    hostings: HashMap<u32, Hosting>,
    /// The base app hosting each client, by its account id, the last one that hosted it.
    routes: HashMap<u64, LinkId>,
    /// The clients hosted, or not, by a base app, to be told.
    events: VecDeque<ManagerLinkEvent>,
}

/// A base app registered with a login app or a manager.
#[derive(Debug)]
struct RegisteredBaseApp {
    /// Its number of players.
    load: u32,
    /// Where it is bound, none for a manager.
    bind: Option<SocketAddrV4>,
}

/// A client being hosted.
#[derive(Debug)]
struct Hosting {
    /// The client.
    client: ClientHost,
    /// Who wants it hosted.
    origin: HostingOrigin,
    /// The base app asked.
    link: LinkId,
    /// The base apps left to ask if this one does not host the client.
    links: Vec<LinkId>,
    /// When to ask the next if this one hasn't answered.
    deadline: Instant,
}

/// Who wants a client hosted.
#[derive(Debug, Clone, Copy)]
enum HostingOrigin {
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

impl HostingOrigin {

    /// The base app placing the client, if any.
    fn placing(&self) -> Option<LinkId> {
        match *self {
            Self::Login => None,
            Self::Placement { link, .. } => Some(link),
        }
    }

}

/// What happened to a client a login app or a manager had hosted, see
/// [`ManagerLinkListener::poll`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagerLinkEvent {
    /// A client logging in hosted by a base app, or by none.
    Hosted(ClientHosted),
    /// A client a draining base app placed hosted by another base app, or by none, the
    /// draining one told so.
    Placed {
        /// The address of the base app hosting it, as it is told it, none if none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call of a base app for a client none of them hosts, for the app above, if any.
    Call {
        /// The id of the client's account.
        account_id: u64,
        /// What the call says.
        data: Vec<u8>,
    },
    /// A client none of its base apps hosts any longer, for the app above, if any.
    Gone {
        /// The id of the client's account.
        account_id: u64,
    },
}

/// A client logging in hosted by a base app at this address, or by none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHosted {
    /// The client.
    pub client: ClientHost,
    /// The address of the base app hosting it, as it is told it, none if none does.
    pub base_app: Option<SocketAddrV4>,
}

impl ManagerLinkListener {

    /// Its links, of this link listener, with no base app registered yet.
    pub fn new(link_listener: LinkListener) -> Self {
        Self {
            link_listener,
            base_apps: HashMap::new(),
            next_request_id: 0,
            hostings: HashMap::new(),
            routes: HashMap::new(),
            events: VecDeque::new(),
        }
    }

    /// Have a base app host this client, asking each in a random order, the result
    /// coming as an event, see [`Self::poll`].
    pub fn host_client(&mut self, client: ClientHost) {

        if self.hostings.values().any(|hosting| hosting.client.addr == client.addr) {
            debug!(addr = %client.addr, "Ignored a client already being hosted");
            return;
        }

        self.host(client, HostingOrigin::Login);

    }

    /// Have one of the registered base apps host this client, but the one placing it,
    /// asking each in a random order, see [`Self::ask_next`].
    fn host(&mut self, client: ClientHost, origin: HostingOrigin) {

        let mut links = self.base_apps.keys()
            .copied()
            .filter(|&link| Some(link) != origin.placing())
            .collect::<Vec<_>>();

        links.shuffle(&mut rand::thread_rng());
        self.ask_next(client, origin, links);

    }

    /// Send a call to the base app hosting this client, dropping it if none does: a call
    /// from the app above, or of this app.
    pub fn call_client(&mut self, account_id: u64, data: Vec<u8>) {
        match self.routes.get(&account_id) {
            Some(&link) => self.send_call(link, account_id, data),
            None => debug!(account_id, "Dropped a call: no base app hosts its client"),
        }
    }

    /// Send a call to this base app, hosting its client.
    fn send_call(&mut self, link: LinkId, account_id: u64, data: Vec<u8>) {
        if let Err(e) = self.link_listener.send(link, &Message::ClientCall { account_id, data }) {
            debug!(?link, account_id, "Failed to send a call to a base app: {e}");
        }
    }

    /// The load of its registered base apps together, their number of players.
    pub fn load(&self) -> u32 {
        self.base_apps.values().map(|base_app| base_app.load).sum()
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
        let expired = self.hostings.iter()
            .filter(|(_, hosting)| hosting.deadline <= now)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in expired {
            let hosting = self.hostings.remove(&request_id).unwrap();
            debug!(link = ?hosting.link, addr = %hosting.client.addr, "Failed to host a client: no answer in time");
            self.ask_next(hosting.client, hosting.origin, hosting.links);
        }

        self.events.pop_front()

    }

    /// Ask the next of these base apps to host the client, or once none is left, tell who
    /// wants it hosted that none does. A base app it fails to send to is unregistered, its
    /// link closed.
    fn ask_next(&mut self, client: ClientHost, origin: HostingOrigin, mut links: Vec<LinkId>) {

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
            self.hostings.insert(request_id, Hosting {
                client,
                origin,
                link,
                links,
                deadline,
            });
            return;

        }

        self.hosted(client, origin, None);

    }

    /// Tell who wants the client hosted where it is: the login app with an event, a base
    /// app with the reply to its request, and an event.
    fn hosted(&mut self, client: ClientHost, origin: HostingOrigin, base_app: Option<SocketAddrV4>) {
        match origin {
            HostingOrigin::Login => {
                self.events.push_back(ManagerLinkEvent::Hosted(ClientHosted { client, base_app }));
            }
            HostingOrigin::Placement { link, request_id } => {
                debug!(?link, addr = %client.addr, ?base_app, "Placed a client");

                if let Err(e) = self.link_listener.send(link, &Message::ClientPlaced { request_id, base_app }) {
                    debug!(?link, "Failed to answer a base app placing a client: {e}");
                }

                self.events.push_back(ManagerLinkEvent::Placed { base_app });
            }
        }
    }

    /// Handle an event of its links: registering, unregistering, and the replies and
    /// requests of the base apps.
    fn handle(&mut self, event: LinkEvent<LinkId>) {
        match event {
            LinkEvent::Linked(_) => {}
            LinkEvent::Message(link, Message::BaseStatus { load, bind }) => {
                let base_app = RegisteredBaseApp { load, bind };
                if self.base_apps.insert(link, base_app).is_none() {
                    info!(?link, load, ?bind, "Registered a base app");
                }
            }
            // A base app stopping may keep its link while it drains, but is no longer
            // picked, keeping its clients.
            LinkEvent::Message(link, Message::Bye) => {
                self.unregister(link);
            }
            LinkEvent::Unlinked(link) => {
                self.unregister(link);
                self.unroute_all(link);
            }
            LinkEvent::Message(_, Message::ClientCall { account_id, data }) => {
                match self.routes.get(&account_id) {
                    Some(&link) => self.send_call(link, account_id, data),
                    None => self.events.push_back(ManagerLinkEvent::Call { account_id, data }),
                }
            }
            LinkEvent::Message(link, Message::ClientGone { account_id }) => {
                self.unroute(link, account_id);
            }
            LinkEvent::Message(_, Message::ClientHosted { request_id, base_app }) => {
                if let Some(hosting) = self.hostings.remove(&request_id) {
                    match base_app {
                        Some(_) => {
                            self.route(hosting.client.account_id, hosting.link);
                            self.hosted(hosting.client, hosting.origin, base_app);
                        }
                        None => self.ask_next(hosting.client, hosting.origin, hosting.links),
                    }
                }
            }
            // Any base app but the asking one, which drains, and so is unregistered.
            LinkEvent::Message(link, Message::ClientPlace { request_id, client }) => {
                self.host(client, HostingOrigin::Placement { link, request_id });
            }
            LinkEvent::Message(link, message) => {
                warn!(?link, "Received an unexpected message from a base app: {message:?}");
            }
        }
    }

    /// Route the calls for this client to this base app, which hosts it now: none for a
    /// proxy's, of no account.
    fn route(&mut self, account_id: u64, link: LinkId) {
        if account_id != 0 {
            self.routes.insert(account_id, link);
        }
    }

    /// Forget the route to this client if this base app hosted it, telling the app above.
    fn unroute(&mut self, link: LinkId, account_id: u64) {
        if self.routes.get(&account_id) == Some(&link) {
            self.routes.remove(&account_id);
            self.events.push_back(ManagerLinkEvent::Gone { account_id });
        }
    }

    /// Forget the routes to every client of this base app, unlinked, telling the app
    /// above.
    fn unroute_all(&mut self, link: LinkId) {

        let account_ids = self.routes.iter()
            .filter(|(_, route)| **route == link)
            .map(|(&account_id, _)| account_id)
            .collect::<Vec<_>>();

        for account_id in account_ids {
            self.unroute(link, account_id);
        }

    }

    /// Unregister this base app, asking the next base app for the clients it was
    /// asked to host.
    fn unregister(&mut self, link: LinkId) {

        if self.base_apps.remove(&link).is_some() {
            info!(?link, "Unregistered a base app");
        }

        let request_ids = self.hostings.iter()
            .filter(|(_, hosting)| hosting.link == link)
            .map(|(&request_id, _)| request_id)
            .collect::<Vec<_>>();

        for request_id in request_ids {
            let hosting = self.hostings.remove(&request_id).unwrap();
            self.ask_next(hosting.client, hosting.origin, hosting.links);
        }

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
        Some(ManagerLinkEvent::Hosted(ClientHosted { client, base_app }))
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

        full.send(&Message::BaseStatus { load: 0, bind: None }).unwrap();
        free.send(&Message::BaseStatus { load: 0, bind: None }).unwrap();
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

        draining.send(&Message::BaseStatus { load: 1, bind: None }).unwrap();
        draining.send(&Message::Bye).unwrap();
        draining.send(&Message::ClientPlace { request_id: 7, client: client(2) }).unwrap();

        // No other base app registered: told at once, the draining one too.
        assert_eq!(settle(&mut manager), Some(ManagerLinkEvent::Placed { base_app: None }));
        let reply = Message::ClientPlaced { request_id: 7, base_app: None };
        assert_eq!(placed(&draining), Some(reply));

    }

    #[test]
    fn drained_base_app() {

        let listener = listener();
        let draining = base_app(&listener);
        let free = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        draining.send(&Message::BaseStatus { load: 0, bind: None }).unwrap();
        free.send(&Message::BaseStatus { load: 0, bind: None }).unwrap();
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

        caller.send(&Message::BaseStatus { load: 0, bind: None }).unwrap();
        host.send(&Message::BaseStatus { load: 0, bind: None }).unwrap();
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
        assert_eq!(settle(&mut login), Some(ManagerLinkEvent::Gone { account_id: 1 }));

        caller.send(&call).unwrap();
        let unrouted = ManagerLinkEvent::Call { account_id: 1, data: vec![7, 8] };
        assert_eq!(settle(&mut login), Some(unrouted));
        login.call_client(1, vec![9]);
        assert_eq!(next_message(&host), None);

    }

    #[test]
    fn placed_client() {

        let listener = listener();
        let draining = base_app(&listener);
        let free = base_app(&listener);
        let mut login = ManagerLinkListener::new(listener);

        // Both registered before one drains, their links being apart.
        draining.send(&Message::BaseStatus { load: 1, bind: None }).unwrap();
        free.send(&Message::BaseStatus { load: 0, bind: None }).unwrap();
        assert_eq!(settle(&mut login), None);

        draining.send(&Message::Bye).unwrap();
        draining.send(&Message::ClientPlace { request_id: 5, client: client(4) }).unwrap();
        assert_eq!(settle(&mut login), None);

        // The other base app hosts it, the draining one gets the reply.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        answer(&free, base_app);
        assert_eq!(settle(&mut login), Some(ManagerLinkEvent::Placed { base_app }));
        let reply = Message::ClientPlaced { request_id: 5, base_app };
        assert_eq!(placed(&draining), Some(reply));

    }

}
