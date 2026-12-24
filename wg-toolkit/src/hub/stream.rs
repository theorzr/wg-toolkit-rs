//! An app's side of its link with a hub, over TCP: a [`HubStream`], linking again whenever
//! unlinked.

use std::net::{SocketAddr, SocketAddrV4, ToSocketAddrs};
use std::time::{Duration, Instant};
use std::collections::VecDeque;
use std::{io, mem, process};

use mio::{Interest, Registry, Token};
use tracing::{debug, info, warn};
use mio::event::Source;
use mio::net::TcpStream;

use crate::util::mio::DeferredRegistration;

use super::protocol::{Message, Role};
use super::framed::FramedStream;


/// How long a hub waits at most for its links' events before looking at the rest. Our
/// choice.
pub const HUB_POLL: Duration = Duration::from_millis(20);

/// How long a hub stream waits before linking again after failing to, or after
/// being unlinked.
pub const RELINK_DELAY: Duration = Duration::from_secs(1);

/// An event of a link, of this id on the listener's side, of none on the stream's.
#[derive(Debug, Clone, PartialEq)]
pub enum HubStreamEvent<L = ()> {
    /// The link opened, or opened again.
    Linked(L),
    /// A message came on the link, the first being the other side's `Hello`.
    Message(L, Message),
    /// The link closed, its other side gone.
    Unlinked(L),
}

/// The link to the hub, linking again whenever unlinked, until dropped. It never blocks:
/// all it does is done as its events are asked for, see [`Self::next_event`].
#[derive(Debug)]
pub struct HubStream {
    /// The addresses of the hub, each tried in turn.
    hub_addrs: Vec<SocketAddr>,
    /// What introduces it to the hub.
    app_hello: Message,
    /// Where the link is at.
    state: LinkState,
    /// What happened, not told yet.
    events: VecDeque<HubStreamEvent>,
    /// How it is registered to be woken, if it is, for the stream of each link to be too.
    registration: Option<DeferredRegistration>,
}

/// Where the link of a hub stream is at.
#[derive(Debug)]
enum LinkState {
    /// Not linked, until it tries again then.
    Waiting(Instant),
    /// Connecting to the hub.
    Connecting {
        /// The stream connecting.
        stream: TcpStream,
        /// The index of the address it connects to.
        addr_index: usize,
    },
    /// Connected, its `Hello` sent, waiting for the hub's.
    Introducing(FramedStream),
    /// Linked.
    Linked(FramedStream),
}

impl HubStream {

    /// Link an app of this role, bound there if it is, with the hub listening at this
    /// address, as its events are asked for: nothing is connected yet. If it stands for several, a host name's say,
    /// each is tried in turn. A name is only looked up now.
    pub fn connect(hub: impl ToSocketAddrs, role: Role, bind: Option<SocketAddrV4>) -> io::Result<Self> {

        let hub_addrs = hub.to_socket_addrs()?.collect::<Vec<_>>();
        let Some(&hub) = hub_addrs.first() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no address for the hub"));
        };

        info!("Linking to the hub: {hub}");

        Ok(Self {
            hub_addrs,
            app_hello: Message::Hello { role: Some(role), bind, process_id: process::id() },
            state: LinkState::Waiting(Instant::now()),
            events: VecDeque::new(),
            registration: None,
        })

    }

    /// The next event, none once all that came is read.
    ///
    /// It connects, reads, and sends what waits to be, without ever blocking. It must be
    /// called until it gives none before waiting on the [`mio::Poll`] the link is registered
    /// with, which only tells of what comes, not of what is left unread, and again from
    /// [`Self::next_try`].
    pub fn next_event(&mut self) -> Option<HubStreamEvent> {
        if self.events.is_empty() {
            self.look();
        }
        self.events.pop_front()
    }

    /// When it next tries to link, if it waits to.
    pub fn next_try(&self) -> Option<Instant> {
        match self.state {
            LinkState::Waiting(until) => Some(until),
            _ => None,
        }
    }

    /// Get as far as it can without waiting: linking, sending what waits to be, receiving.
    pub(super) fn look(&mut self) {

        let state = mem::replace(&mut self.state, LinkState::Waiting(Instant::now()));
        self.state = match state {
            LinkState::Waiting(until) if until > Instant::now() => LinkState::Waiting(until),
            LinkState::Waiting(_) => self.link(0),
            LinkState::Connecting { stream, addr_index } => self.connecting(stream, addr_index),
            LinkState::Introducing(stream) => self.introducing(stream),
            LinkState::Linked(stream) => self.linked(stream),
        };

    }

    /// Link from the address of this index, the next ones tried if it fails at once.
    fn link(&mut self, addr_index: usize) -> LinkState {

        let Some(&hub) = self.hub_addrs.get(addr_index) else {
            return LinkState::Waiting(Instant::now() + RELINK_DELAY);
        };

        let connected = TcpStream::connect(hub)
            .and_then(|mut stream| {
                if let Some(registration) = &self.registration {
                    registration.register_writing(&mut stream)?;
                }
                Ok(stream)
            });

        match connected {
            Ok(stream) => self.connecting(stream, addr_index),
            Err(e) => {
                debug!(%hub, "Failed to link with the hub: {e}");
                self.link(addr_index + 1)
            }
        }

    }

    /// Introduce itself once this stream is connected to the address of this index, or try
    /// the next one if it failed.
    fn connecting(&mut self, stream: TcpStream, addr_index: usize) -> LinkState {

        let error = match (stream.take_error(), stream.peer_addr()) {
            (Ok(Some(e)) | Err(e), _) => Some(e),
            (Ok(None), Ok(_)) => None,
            (Ok(None), Err(e)) if is_connecting(&e) => {
                return LinkState::Connecting { stream, addr_index };
            }
            (Ok(None), Err(e)) => Some(e),
        };

        if let Some(e) = error {
            debug!(hub = %self.hub_addrs[addr_index], "Failed to link with the hub: {e}");
            return self.link(addr_index + 1);
        }

        let introduced = FramedStream::new(stream)
            .and_then(|mut stream| {
                stream.send(&self.app_hello)?;
                Ok(stream)
            });

        match introduced {
            Ok(stream) => self.introducing(stream),
            Err(e) => {
                warn!(hub = %self.hub_addrs[addr_index], "Failed to introduce a link: {e}");
                LinkState::Waiting(Instant::now() + RELINK_DELAY)
            }
        }

    }

    /// Be linked once the hub introduced itself on this stream.
    fn introducing(&mut self, mut stream: FramedStream) -> LinkState {
        match stream.receive() {
            Ok(None) => LinkState::Introducing(stream),
            Ok(Some(hub_hello @ Message::Hello { .. })) => {
                info!("Linked with the hub");
                self.events.push_back(HubStreamEvent::Linked(()));
                self.events.push_back(HubStreamEvent::Message((), hub_hello));
                self.linked(stream)
            }
            Ok(Some(message)) => {
                warn!("Refused a link: introduced by {message:?}");
                LinkState::Waiting(Instant::now() + RELINK_DELAY)
            }
            Err(e) => {
                warn!("Failed to introduce a link: {e}");
                LinkState::Waiting(Instant::now() + RELINK_DELAY)
            }
        }
    }

    /// Send what waits to be on this stream, and receive what came.
    fn linked(&mut self, mut stream: FramedStream) -> LinkState {

        // Failing closes it, which receiving tells once all that came is read.
        if let Err(e) = stream.flush() {
            debug!("Failed to send to the hub: {e}");
        }

        loop {
            match stream.receive() {
                Ok(None) => return LinkState::Linked(stream),
                Ok(Some(message)) => self.events.push_back(HubStreamEvent::Message((), message)),
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    warn!("Received an invalid message from the hub: {e}");
                }
                Err(e) => {
                    info!("Unlinked from the hub: {e}");
                    self.events.push_back(HubStreamEvent::Unlinked(()));
                    return LinkState::Waiting(Instant::now() + RELINK_DELAY);
                }
            }
        }

    }

    /// Send a message on the link, failing if unlinked. Failing otherwise closes the link.
    ///
    /// It never blocks: what can't be sent now is by [`Self::next_event`], once the
    /// [`mio::Poll`] the link is registered with tells that more can be.
    pub fn send(&mut self, message: &Message) -> io::Result<()> {
        match &mut self.state {
            LinkState::Linked(stream) => stream.send(message),
            _ => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Whether it is linked.
    #[cfg(test)]
    pub fn is_linked(&self) -> bool {
        matches!(self.state, LinkState::Linked(_))
    }

    /// What to register of it, if anything is open.
    fn source_mut(&mut self) -> Option<&mut dyn Source> {
        match &mut self.state {
            LinkState::Waiting(_) => None,
            LinkState::Connecting { stream, .. } => Some(stream),
            LinkState::Introducing(stream) |
            LinkState::Linked(stream) => Some(stream),
        }
    }

    /// The next event, waited for no longer than this.
    #[cfg(test)]
    pub fn event_timeout(&mut self, timeout: Duration) -> Option<HubStreamEvent> {
        super::tests::wait_some(timeout, || self.next_event())
    }

}

/// It is registered to be told when more can be sent too, as it is once connected.
impl Source for HubStream {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.registration = Some(DeferredRegistration::new(registry, token, interests)?);
        match self.source_mut() {
            Some(source) => source.register(registry, token, interests | Interest::WRITABLE),
            None => Ok(()),
        }
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.registration = Some(DeferredRegistration::new(registry, token, interests)?);
        match self.source_mut() {
            Some(source) => source.reregister(registry, token, interests | Interest::WRITABLE),
            None => Ok(()),
        }
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.registration = None;
        match self.source_mut() {
            Some(source) => source.deregister(registry),
            None => Ok(()),
        }
    }

}

/// Whether this error, asking a stream where it is connected, is that it still connects.
fn is_connecting(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotConnected | io::ErrorKind::WouldBlock)
}


#[cfg(test)]
mod tests {

    use std::net::TcpListener;

    use crate::hub::{ClientState, HostedState, HubListener};
    use crate::hub::tests::link;

    use super::*;

    /// How long a test waits for what goes over its links.
    const WAIT: Duration = Duration::from_secs(5);

    /// A client of this login key.
    fn client(login_key: u32) -> ClientState {
        ClientState {
            login_key,
            addr: "127.0.0.1:51234".parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: Some("92.223.1.1:20017".parse().unwrap()),
            account_id: u64::from(login_key),
            app_state: vec![7, 8],
        }
    }

    /// Both sides get the events of the link and the messages of the other.
    #[test]
    fn hub_events() {

        let mut listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut stream = HubStream::connect(listener.addr(), Role::Base, None).unwrap();
        link(&mut listener, &mut stream);

        let Some(HubStreamEvent::Linked(id)) = listener.event_timeout(WAIT) else { panic!("not linked") };
        let hello = Message::Hello { role: Some(Role::Base), bind: None, process_id: process::id() };
        assert_eq!(listener.event_timeout(WAIT), Some(HubStreamEvent::Message(id, hello)));
        assert_eq!(stream.event_timeout(WAIT), Some(HubStreamEvent::Linked(())));
        let hello = Message::Hello { role: None, bind: None, process_id: process::id() };
        assert_eq!(stream.event_timeout(WAIT), Some(HubStreamEvent::Message((), hello)));

        let status = Message::Status { players: 1, load: 0.5 };
        stream.send(&status).unwrap();
        assert_eq!(listener.event_timeout(WAIT), Some(HubStreamEvent::Message(id, status)));

        let host = Message::Host { request_id: 3, state: HostedState::Client(client(1)) };
        listener.send(id, &host).unwrap();
        assert_eq!(stream.event_timeout(WAIT), Some(HubStreamEvent::Message((), host)));

        drop(stream);
        assert_eq!(listener.event_timeout(WAIT), Some(HubStreamEvent::Unlinked(id)));
        assert!(listener.send(id, &Message::Drain).is_err());

    }

    /// The addresses of the hub are tried in turn, then again later.
    #[test]
    fn several_addrs() {

        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut stream = HubStream::connect(&[nobody, listener.addr()][..], Role::Base, None).unwrap();
        link(&mut listener, &mut stream);

        let mut stream = HubStream::connect(nobody, Role::Base, None).unwrap();
        assert_eq!(stream.event_timeout(Duration::from_millis(100)), None);
        assert!(stream.next_try().is_some_and(|next_try| next_try > Instant::now()));
        assert!(stream.send(&Message::Drain).is_err());

    }

}
