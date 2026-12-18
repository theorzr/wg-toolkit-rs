//! The login app's side of its links with the base apps, see the `link` module: it
//! registers them, has them host the clients logging in, and places the clients a
//! draining one hands over. The development manager's side of its links with its base
//! apps too, see the `dev` module, which holds the clients while no base app is
//! registered, for the one it starts.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use std::net::SocketAddrV4;

use tracing::{debug, info, warn};
use rand::seq::SliceRandom;

use crate::link::{ClientHost, LinkEvent, LinkId, LinkListener, Message};


/// How long a login app waits for a base app to answer a request, before asking
/// another: longer than a development manager holds a client while it starts a base app
/// to host it, see the `dev` module. Our choice.
const REPLY_WAIT: Duration = Duration::from_secs(18);

/// The links of a login app with the base apps, registered once they tell their status.
#[derive(Debug)]
pub struct LoginLinkListener {
    link_listener: LinkListener,
    /// The load of every registered base app.
    loads: HashMap<LinkId, u32>,
    next_request_id: u32,
    /// The clients being hosted, by the id of the request waiting for a reply.
    hostings: HashMap<u32, Hosting>,
    /// The clients logging in hosted, or not, by a base app, to be told.
    events: VecDeque<ClientHosted>,
    /// How long it holds a client while no base app is registered to host it, none to
    /// tell at once that none does.
    hold_wait: Option<Duration>,
    /// The clients held while no base app is registered to host them.
    held: Vec<HeldHosting>,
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

/// A client held while no base app is registered to host it.
#[derive(Debug)]
struct HeldHosting {
    /// The client.
    client: ClientHost,
    /// Who wants it hosted.
    origin: HostingOrigin,
    /// When to tell that no base app hosts it, if none registered by then.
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

/// A client logging in hosted by a base app at this address, or by none.
#[derive(Debug)]
pub struct ClientHosted {
    /// The client.
    pub client: ClientHost,
    /// The address of the base app hosting it, as it is told it, none if none does.
    pub base_app: Option<SocketAddrV4>,
}

impl LoginLinkListener {

    /// Its links, of this link listener, with no base app registered yet, telling at once
    /// that no base app hosts a client while none is registered.
    pub fn new(link_listener: LinkListener) -> Self {
        Self::with_hold(link_listener, None)
    }

    /// Its links, of this link listener, with no base app registered yet, holding a client
    /// this long while none is registered.
    pub fn holding(link_listener: LinkListener, hold_wait: Duration) -> Self {
        Self::with_hold(link_listener, Some(hold_wait))
    }

    /// Its links, of this link listener, with no base app registered yet, holding a client
    /// this long, if any, while none is registered.
    fn with_hold(link_listener: LinkListener, hold_wait: Option<Duration>) -> Self {
        Self {
            link_listener,
            loads: HashMap::new(),
            next_request_id: 0,
            hostings: HashMap::new(),
            events: VecDeque::new(),
            hold_wait,
            held: Vec::new(),
        }
    }

    /// Have a base app host this client, asking each in a random order, the result
    /// coming as an event, see [`Self::poll`].
    pub fn host_client(&mut self, client: ClientHost) {

        let hosted = self.hostings.values().any(|hosting| hosting.client.addr == client.addr);
        let held = self.held.iter().any(|held| held.client.addr == client.addr);
        if hosted || held {
            debug!(addr = %client.addr, "Ignored a client already being hosted");
            return;
        }

        self.host(client, HostingOrigin::Login);

    }

    /// Have one of the registered base apps host this client, but the one placing it,
    /// asking each in a random order, see [`Self::ask_next`].
    fn host(&mut self, client: ClientHost, origin: HostingOrigin) {

        let mut links = self.loads.keys()
            .copied()
            .filter(|&link| Some(link) != origin.placing())
            .collect::<Vec<_>>();

        links.shuffle(&mut rand::thread_rng());
        self.ask_next(client, origin, links);

    }

    /// The load of its registered base apps together, their number of players.
    pub fn load(&self) -> u32 {
        self.loads.values().sum()
    }

    /// How many clients it holds while no base app is registered to host them.
    pub fn held(&self) -> usize {
        self.held.len()
    }

    /// The next event, if any.
    pub fn poll(&mut self) -> Option<ClientHosted> {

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

        while let Some(index) = self.held.iter().position(|held| held.deadline <= now) {
            let held = self.held.swap_remove(index);
            debug!(addr = %held.client.addr, "Failed to host a client: no base app registered in time");
            self.hosted(held.client, held.origin, None);
        }

        self.events.pop_front()

    }

    /// Ask the next of these base apps to host the client, or once none is left, hold it
    /// if no base app is registered to host it any more and it holds clients, or tell who
    /// wants it hosted that none does. A base app it fails to send to is unregistered, its
    /// link closed.
    fn ask_next(&mut self, client: ClientHost, origin: HostingOrigin, mut links: Vec<LinkId>) {

        while let Some(link) = links.pop() {

            let request_id = self.next_request_id;
            self.next_request_id = self.next_request_id.wrapping_add(1);

            let message = Message::ClientHost { request_id, client: client.clone() };
            if let Err(e) = self.link_listener.send(link, &message) {
                debug!(?link, "Failed to ask a base app to host a client: {e}");
                if self.loads.remove(&link).is_some() {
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

        let registered = self.loads.keys().any(|&link| Some(link) != origin.placing());
        if let Some(hold_wait) = self.hold_wait.filter(|_| !registered) {
            debug!(addr = %client.addr, "Held a client: no base app registered");
            let deadline = Instant::now() + hold_wait;
            self.held.push(HeldHosting { client, origin, deadline });
        } else {
            self.hosted(client, origin, None);
        }

    }

    /// Tell who wants the client hosted where it is: the login app with an event, a base
    /// app with the reply to its request.
    fn hosted(&mut self, client: ClientHost, origin: HostingOrigin, base_app: Option<SocketAddrV4>) {
        match origin {
            HostingOrigin::Login => {
                self.events.push_back(ClientHosted { client, base_app });
            }
            HostingOrigin::Placement { link, request_id } => {
                debug!(?link, addr = %client.addr, ?base_app, "Placed a client");

                if let Err(e) = self.link_listener.send(link, &Message::ClientPlaced { request_id, base_app }) {
                    debug!(?link, "Failed to answer a base app placing a client: {e}");
                }
            }
        }
    }

    fn handle(&mut self, event: LinkEvent<LinkId>) {
        match event {
            LinkEvent::Linked(_) => {}
            LinkEvent::Message(link, Message::BaseStatus { load }) => {
                if self.loads.insert(link, load).is_none() {
                    info!(?link, load, "Registered a base app");
                    self.host_held();
                }
            }
            // A base app stopping may keep its link while it drains, but is no longer
            // picked.
            LinkEvent::Message(link, Message::Bye) |
            LinkEvent::Unlinked(link) => {
                self.unregister(link);
            }
            LinkEvent::Message(_, Message::ClientHosted { request_id, base_app }) => {
                if let Some(hosting) = self.hostings.remove(&request_id) {
                    match base_app {
                        Some(_) => self.hosted(hosting.client, hosting.origin, base_app),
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

    /// Have the base apps host the clients held, now that one registered.
    fn host_held(&mut self) {
        for held in std::mem::take(&mut self.held) {
            self.host(held.client, held.origin);
        }
    }

    /// Unregister this base app, asking the next base app for the clients it was
    /// asked to host.
    fn unregister(&mut self, link: LinkId) {

        if self.loads.remove(&link).is_some() {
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

    fn client(port: u16) -> ClientHost {
        ClientHost {
            login_key: 1,
            addr: format!("127.0.0.1:{port}").parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: None,
        }
    }

    /// Answer every `ClientHost` of this base app, hosting the client if it's the given
    /// answer.
    fn answer(stream: &LinkStream, base_app: Option<SocketAddrV4>) {
        while let Some(event) = stream.try_event() {
            if let LinkEvent::Message((), Message::ClientHost { request_id, .. }) = event {
                stream.send(&Message::ClientHosted { request_id, base_app }).unwrap();
            }
        }
    }

    #[test]
    fn host_client() {

        let listener = LinkListener::local();
        let full = LinkStream::connect_local(&listener);
        let free = LinkStream::connect_local(&listener);
        let mut login = LoginLinkListener::new(listener);

        // No base app registered yet.
        login.host_client(client(1));
        let hosted = login.poll().unwrap();
        assert_eq!((hosted.client, hosted.base_app), (client(1), None));

        full.send(&Message::BaseStatus { load: 0 }).unwrap();
        free.send(&Message::BaseStatus { load: 0 }).unwrap();
        assert!(login.poll().is_none());

        // Whichever is asked first, the full one refuses and the other hosts.
        let base_app = Some("127.0.0.1:20017".parse().unwrap());
        login.host_client(client(2));
        login.host_client(client(2));
        let mut hosted = None;
        for _ in 0..2 {
            answer(&full, None);
            answer(&free, base_app);
            hosted = login.poll();
            if hosted.is_some() {
                break;
            }
        }
        let hosted = hosted.unwrap();
        assert_eq!((hosted.client, hosted.base_app), (client(2), base_app));
        assert!(login.poll().is_none());

    }

    #[test]
    fn held_client() {

        let listener = LinkListener::local();
        let draining = LinkStream::connect_local(&listener);
        let started = LinkStream::connect_local(&listener);
        let mut manager = LoginLinkListener::holding(listener, Duration::from_secs(60));

        // A client logging in and one a draining base app places, held while no base app
        // is registered.
        manager.host_client(client(1));
        draining.send(&Message::ClientPlace { request_id: 7, client: client(2) }).unwrap();
        assert!(manager.poll().is_none());
        assert_eq!(manager.held(), 2);

        // Both hosted by the base app registering.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        started.send(&Message::BaseStatus { load: 0 }).unwrap();
        assert!(manager.poll().is_none());
        assert_eq!(manager.held(), 0);
        answer(&started, base_app);

        let hosted = manager.poll().unwrap();
        assert_eq!((hosted.client, hosted.base_app), (client(1), base_app));
        let placed = std::iter::from_fn(|| draining.try_event())
            .find(|event| matches!(event, LinkEvent::Message((), Message::ClientPlaced { .. })));
        assert_eq!(placed, Some(LinkEvent::Message((), Message::ClientPlaced { request_id: 7, base_app })));

    }

    #[test]
    fn held_client_of_gone_base_app() {

        let listener = LinkListener::local();
        let gone = LinkStream::connect_local(&listener);
        let mut manager = LoginLinkListener::holding(listener, Duration::from_secs(60));

        gone.send(&Message::BaseStatus { load: 0 }).unwrap();
        assert!(manager.poll().is_none());

        // Its link closed, which the manager hasn't seen yet: held all the same.
        drop(gone);
        manager.host_client(client(1));
        assert_eq!(manager.held(), 1);
        assert!(manager.poll().is_none());

    }

    #[test]
    fn drained_base_app() {

        let listener = LinkListener::local();
        let draining = LinkStream::connect_local(&listener);
        let free = LinkStream::connect_local(&listener);
        let mut login = LoginLinkListener::new(listener);

        draining.send(&Message::BaseStatus { load: 0 }).unwrap();
        free.send(&Message::BaseStatus { load: 0 }).unwrap();
        draining.send(&Message::Bye).unwrap();
        assert!(login.poll().is_none());

        // Only the other one is asked, the draining one would answer any request.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        login.host_client(client(3));
        answer(&draining, Some("127.0.0.1:20017".parse().unwrap()));
        answer(&free, base_app);
        let hosted = login.poll().unwrap();
        assert_eq!((hosted.client, hosted.base_app), (client(3), base_app));

    }

    #[test]
    fn placed_client() {

        let listener = LinkListener::local();
        let draining = LinkStream::connect_local(&listener);
        let free = LinkStream::connect_local(&listener);
        let mut login = LoginLinkListener::new(listener);

        draining.send(&Message::BaseStatus { load: 1 }).unwrap();
        free.send(&Message::BaseStatus { load: 0 }).unwrap();
        draining.send(&Message::Bye).unwrap();
        draining.send(&Message::ClientPlace { request_id: 5, client: client(4) }).unwrap();
        assert!(login.poll().is_none());

        // The other base app hosts it, the draining one gets the reply.
        let base_app = Some("127.0.0.1:20018".parse().unwrap());
        answer(&free, base_app);
        assert!(login.poll().is_none());
        let placed = std::iter::from_fn(|| draining.try_event())
            .find(|event| matches!(event, LinkEvent::Message((), Message::ClientPlaced { .. })));
        assert_eq!(placed, Some(LinkEvent::Message((), Message::ClientPlaced { request_id: 5, base_app })));

    }

}
