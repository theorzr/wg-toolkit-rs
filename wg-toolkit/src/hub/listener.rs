//! The hub's side of the links, over TCP: a [`HubListener`] accepts them, their events
//! coming all together.

use std::collections::{BTreeMap, VecDeque};
use std::{fmt, io, process};
use std::net::SocketAddr;

use mio::{Interest, Registry, Token};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};
use mio::net::TcpListener;
use mio::event::Source;

use crate::util::mio::DeferredRegistration;

use super::protocol::{Message, Role};
use super::stream::HubStreamEvent;
use super::framed::FramedStream;


/// Listening for the links of the apps. It never blocks: all it does is done as its events
/// are asked for, see [`Self::next_event`].
#[derive(Debug)]
pub struct HubListener {
    /// Where it listens.
    addr: SocketAddr,
    /// What accepts the links.
    listener: TcpListener,
    /// The id the next link gets.
    next_id: u64,
    /// Every link, by its id.
    links: BTreeMap<HubAppId, AppLink>,
    /// What happened, not told yet.
    events: VecDeque<HubStreamEvent<HubAppId>>,
    /// How it is registered to be woken, if it is, for its links to be too.
    registration: Option<DeferredRegistration>,
}

/// A link accepted by a hub listener.
#[derive(Debug)]
struct AppLink {
    /// Where the app links from.
    addr: SocketAddr,
    /// Its messages.
    stream: FramedStream,
    /// The app's role, none until it introduced itself.
    role: Option<Role>,
}

/// The id of an app linked with a hub, another each time it links, see [`HubListener`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct HubAppId(pub(super) u64);

impl fmt::Display for HubAppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl HubListener {

    /// Listen at this address for the apps to link with, on the port it is given
    /// if it is 0.
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {

        let listener = TcpListener::bind(addr)?;
        let addr = listener.local_addr()?;
        info!("Listening for apps on: {addr}");

        Ok(Self {
            addr,
            listener,
            next_id: 0,
            links: BTreeMap::new(),
            events: VecDeque::new(),
            registration: None,
        })

    }

    /// Where it listens, on the port it was given.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Send a message on this link, which closes if the app doesn't read what it is sent.
    ///
    /// It never blocks: what can't be sent now is by [`Self::next_event`], once the
    /// [`mio::Poll`] the hub listener is registered with tells that more can be.
    pub fn send(&mut self, link: HubAppId, message: &Message) -> io::Result<()> {
        match self.links.get_mut(&link) {
            Some(link) if link.role.is_some() => link.stream.send(message),
            _ => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Close this link.
    pub fn unlink(&mut self, link: HubAppId) {
        if let Some(link) = self.links.get_mut(&link) {
            link.stream.close();
        }
    }

    /// The next event, none once all that came is read.
    ///
    /// It accepts links, reads, and sends what waits to be, without ever blocking. It must be
    /// called until it gives none before waiting on the [`mio::Poll`] the hub listener is
    /// registered with, which only tells of what comes, not of what is left unread.
    pub fn next_event(&mut self) -> Option<HubStreamEvent<HubAppId>> {
        if self.events.is_empty() {
            self.look();
        }
        self.events.pop_front()
    }

    /// Accept the new links, and look at each, without waiting.
    pub(super) fn look(&mut self) {
        self.accept();
        let events = &mut self.events;
        self.links.retain(|&id, link| link.look(id, events));
    }

    /// Accept every new link.
    fn accept(&mut self) {
        loop {

            let accepted = match self.listener.accept() {
                Ok((stream, addr)) => {
                    FramedStream::new(stream).and_then(|stream| self.introduce(stream, addr))
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    warn!("Failed to accept a link: {e}");
                    return;
                }
            };

            if let Err(e) = accepted {
                warn!("Failed to introduce a link: {e}");
            }

        }
    }

    /// Introduce the hub on a link from there, kept until it closes.
    fn introduce(&mut self, mut stream: FramedStream, addr: SocketAddr) -> io::Result<()> {

        if let Some(registration) = &self.registration {
            registration.register(&mut stream)?;
        }
        stream.send(&Message::Hello { role: None, bind: None, process_id: process::id() })?;

        let id = HubAppId(self.next_id);
        self.next_id += 1;
        self.links.insert(id, AppLink { addr, stream, role: None });

        Ok(())

    }

    /// The next event, waited for no longer than this.
    #[cfg(test)]
    pub fn event_timeout(&mut self, timeout: std::time::Duration) -> Option<HubStreamEvent<HubAppId>> {
        super::tests::wait_some(timeout, || self.next_event())
    }

}

impl Source for HubListener {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.listener.register(registry, token, interests)?;
        for link in self.links.values_mut() {
            link.stream.register(registry, token, interests)?;
        }
        self.registration = Some(DeferredRegistration::new(registry, token, interests)?);
        Ok(())
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.listener.reregister(registry, token, interests)?;
        for link in self.links.values_mut() {
            link.stream.reregister(registry, token, interests)?;
        }
        self.registration = Some(DeferredRegistration::new(registry, token, interests)?);
        Ok(())
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.registration = None;
        self.listener.deregister(registry)?;
        for link in self.links.values_mut() {
            link.stream.deregister(registry)?;
        }
        Ok(())
    }

}

impl AppLink {

    /// Send what waits to be on this link, of this id, and receive what came, its events
    /// told there. False once it closed.
    fn look(&mut self, id: HubAppId, events: &mut VecDeque<HubStreamEvent<HubAppId>>) -> bool {

        let addr = self.addr;

        // Failing closes it, which receiving tells once all that came is read.
        if let Err(e) = self.stream.flush() {
            debug!(%addr, ?id, "Failed to send to an app: {e}");
        }

        loop {
            match (self.stream.receive(), self.role) {
                (Ok(None), _) => return true,
                (Ok(Some(message)), Some(_)) => {
                    events.push_back(HubStreamEvent::Message(id, message));
                }
                (Ok(Some(message)), None) => {
                    let Message::Hello { role: Some(role), process_id, .. } = message else {
                        warn!(%addr, "Refused a link: introduced by {message:?}");
                        return false;
                    };
                    info!(%addr, ?id, ?role, process_id, "Linked with an app");
                    self.role = Some(role);
                    events.push_back(HubStreamEvent::Linked(id));
                    events.push_back(HubStreamEvent::Message(id, message));
                }
                (Err(e), Some(_)) if e.kind() == io::ErrorKind::InvalidData => {
                    warn!(%addr, ?id, "Received an invalid message: {e}");
                }
                (Err(e), Some(role)) => {
                    info!(%addr, ?id, ?role, "Unlinked from an app: {e}");
                    events.push_back(HubStreamEvent::Unlinked(id));
                    return false;
                }
                (Err(e), None) => {
                    warn!(%addr, "Refused a link: {e}");
                    return false;
                }
            }
        }

    }

}


#[cfg(test)]
mod tests {

    use std::time::{Duration, Instant};

    use crate::hub::{HostedId, HubStream};
    use crate::hub::tests::link;

    use super::*;

    /// An app no longer reading is unlinked, never holding up the hub.
    #[test]
    fn unread_link() {

        let wait = Duration::from_secs(5);
        let mut listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut app = HubStream::connect(listener.addr(), Role::Base, None).unwrap();
        link(&mut listener, &mut app);

        let Some(HubStreamEvent::Linked(id)) = listener.event_timeout(wait) else { panic!("not linked") };
        assert!(matches!(listener.event_timeout(wait), Some(HubStreamEvent::Message(..))));

        let call = Message::Call { id: HostedId::Client(1), data: vec![0; 1 << 20] };
        let start = Instant::now();
        assert!((0..100).any(|_| listener.send(id, &call).is_err()));
        assert!(start.elapsed() < wait / 2);
        assert_eq!(listener.event_timeout(wait), Some(HubStreamEvent::Unlinked(id)));

    }

}
