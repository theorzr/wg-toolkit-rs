//! The hub's side of the links, over TCP: a [`HubListener`] accepts them, each received by
//! a thread of its own, their events coming all together.

use std::net::{SocketAddr, TcpListener, TcpStream, Shutdown};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fmt, process, thread};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::io;

use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

use super::stream::{hello, receive, send, HubStreamEvent};
use super::protocol::Message;


/// Listening for the links of the apps.
#[derive(Debug)]
pub struct HubListener {
    /// Where it listens.
    addr: SocketAddr,
    /// What it shares with its threads.
    shared: Arc<ListenerShared>,
    /// Its links' events.
    events: Receiver<HubStreamEvent<HubAppId>>,
}

/// What a hub listener shares with its threads.
#[derive(Debug)]
struct ListenerShared {
    /// The id the next link gets.
    next_id: AtomicU64,
    /// Where to send to every link.
    links: Mutex<HashMap<HubAppId, TcpStream>>,
    /// Where its links' events go, to the hub listener.
    sender: Sender<HubStreamEvent<HubAppId>>,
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
        let hub_listener = Self::new(addr);
        info!("Listening for apps on: {addr}");

        let shared = Arc::clone(&hub_listener.shared);
        thread::Builder::new()
            .name(format!("link-{}", addr.port()))
            .spawn(move || listener_thread(listener, shared))?;

        Ok(hub_listener)

    }

    /// A hub listener listening there, with no link yet.
    fn new(addr: SocketAddr) -> Self {
        let (sender, events) = crossbeam_channel::unbounded();
        let shared = Arc::new(ListenerShared {
            next_id: AtomicU64::new(0),
            links: Mutex::new(HashMap::new()),
            sender,
        });
        Self { addr, shared, events }
    }

    /// Where it listens, on the port it was given.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Send a message on this link, which closes if it takes too long, see [`send`].
    pub fn send(&self, link: HubAppId, message: &Message) -> io::Result<()> {
        match self.shared.links.lock().unwrap().get_mut(&link) {
            Some(stream) => send(stream, message),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Close this link.
    pub fn unlink(&self, link: HubAppId) {
        if let Some(stream) = self.shared.links.lock().unwrap().get(&link) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// The next event, if any.
    pub fn try_event(&self) -> Option<HubStreamEvent<HubAppId>> {
        self.events.try_recv().ok()
    }

    /// The next event, waiting for it no longer than this.
    pub fn event_timeout(&self, timeout: Duration) -> Option<HubStreamEvent<HubAppId>> {
        self.events.recv_timeout(timeout).ok()
    }

}

/// The thread of a hub listener, accepting links and starting a thread for each.
fn listener_thread(listener: TcpListener, shared: Arc<ListenerShared>) {
    for stream in listener.incoming() {

        let stream = match stream {
            Ok(stream) => stream,
            Err(e) => {
                warn!("Failed to accept a link: {e}");
                continue;
            }
        };

        let id = HubAppId(shared.next_id.fetch_add(1, Ordering::Relaxed));
        let name = match stream.peer_addr() {
            Ok(addr) => format!("link-from-{}", addr.port()),
            Err(_) => "link-from-?".to_string(),
        };

        let shared = Arc::clone(&shared);
        let res = thread::Builder::new()
            .name(name)
            .spawn(move || listener_link_thread(stream, id, shared));

        if let Err(e) = res {
            warn!("Failed to start a link: {e}");
        }

    }
}

/// The thread of a link accepted by a hub listener, until it closes.
fn listener_link_thread(mut stream: TcpStream, id: HubAppId, shared: Arc<ListenerShared>) {

    let Ok(addr) = stream.peer_addr() else { return };
    let hub_hello = Message::Hello { role: None, bind: None, process_id: process::id() };
    let Some(app_hello) = hello(&mut stream, &hub_hello) else { return };
    let Message::Hello { role: Some(role), process_id, .. } = app_hello else {
        warn!(%addr, "Refused a link: from another hub");
        return;
    };

    let Ok(write_stream) = stream.try_clone() else { return };

    shared.links.lock().unwrap().insert(id, write_stream);
    info!(%addr, ?id, ?role, process_id, "Linked with an app");

    // Events fail to send once the hub listener is dropped.
    let _ = shared.sender.send(HubStreamEvent::Linked(id));
    let _ = shared.sender.send(HubStreamEvent::Message(id, app_hello));
    receive(&mut stream, addr, |message| {
        shared.sender.send(HubStreamEvent::Message(id, message)).is_ok()
    });

    // Removed before telling, so that nothing is sent to it once unlinked.
    shared.links.lock().unwrap().remove(&id);
    let _ = shared.sender.send(HubStreamEvent::Unlinked(id));
    let _ = stream.shutdown(Shutdown::Both);
    info!(%addr, ?id, ?role, "Unlinked from an app");

}
