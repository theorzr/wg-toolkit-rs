//! The links between the apps of a cluster: base apps register with the apps above
//! them, which hand them clients. Our own protocol, not BigWorld's.
//!
//! Links open toward the login apps, which listen and know nobody: base apps link to a
//! login app, or to a manager when there is one. The manager is optional: it listens for
//! base apps and links to every login app, speaking the same protocol on both sides, so
//! that it looks like a base app to the login apps and like a login app to the base apps.
//! It may start its base apps as clients come, when told none hosted one, see
//! [`ManagerLinkEvent`].
//! Once open, a link is two-way. Both sides are event-based, a [`LinkListener`] above and
//! a [`LinkStream`] below, which links again whenever unlinked. Apps of one process link
//! through channels rather than TCP.
//!
//! # Messages
//!
//! Over TCP, a frame is its body's length (`u32`) then its body, a message id (`u8`) and
//! the message's fields. Both sides open a link with `Hello`, closing it if of another
//! [`VERSION`], and leave it with `Bye`.
//!
//! | Id | Message        | Direction | Fields               | Meaning                             |
//! |----|----------------|-----------|----------------------|-------------------------------------|
//! | 0  | `Hello`        | both      | version              | opens a link                        |
//! | 1  | `Bye`          | to login  |                      | unregisters a base app              |
//! | 1  | `Bye`          | to base   |                      | exit                                |
//! | 2  | `BaseStatus`   | to login  | load                 | registers a base app, its players   |
//! | 3  | `ClientHost`   | to base   | request id, client   | host this client                    |
//! | 4  | `ClientHosted` | to login  | request id, base app | hosted there, or refused            |
//! | 5  | `ClientPlace`  | to login  | request id, client   | have another base app host it       |
//! | 6  | `ClientPlaced` | to base   | request id, base app | placed there, or nowhere            |
//!
//! A reply gives its request's id back, ids being local to a link: a manager forwarding a
//! request gives it a new one. A base app's address is the one its clients are told, none
//! for a refusal. A link closing is an implicit `Bye`, a base app killed included, and
//! a manager stopped by a login app stops all of its base apps.
//!
//! # Hosting
//!
//! A login app has one of its base apps host each client logging in, picked at random, a
//! manager forwarding the request to the base app it picks by load. A refusal, or no
//! answer in time, has it ask another, and once none is left, it refuses the client with
//! [`LoginError::NoBaseApp`]. The client then logs in to its base app with the request's
//! login key:
//!
//! ```text
//! ┌────────┐             ┌───────────┐            ┌─────────┐            ┌──────────┐
//! │ Client │             │ Login app │            │ Manager │            │ Base app │
//! └────┬───┘             └─────┬─────┘            └────┬────┘            └─────┬────┘
//!      │ login (UDP)           │                       ┆                       │
//!      ├──────────────────────▶│                       ┆                       │
//!      │                       │ ClientHost {1, …}     ┆                       │
//!      │                       ├──────────────────────▶┆ (picks a base app)    │
//!      │                       │                       ┆ ClientHost {7, …}     │
//!      │                       │                       ├──────────────────────▶│
//!      │                       │                       ┆ ClientHosted {7, addr}│
//!      │                       │                       ┆◀──────────────────────┤
//!      │                       │ ClientHosted {1, addr}┆                       │
//!      │                       │◀──────────────────────┤                       │
//!      │ login ok (addr, key)  │                       ┆                       │
//!      │◀──────────────────────┤                       ┆                       │
//!      │ base app login (key, UDP)                     ┆                       │
//!      ├──────────────────────────────────────────────────────────────────────▶│
//! ```
//!
//! # Draining
//!
//! A draining base app unregisters with `Bye` but keeps its link, refuses the clients it
//! is still asked to host, and places its own on other base apps, each when it sees fit.
//! Each placed client is switched to its new base app, where it logs in with its session
//! key, one placed nowhere being left to its base app, which may kick it. A client
//! placed with its account's state keeps its account, switched without resetting its
//! entities, for the new base app to take the account over; one placed without gets a
//! new account there.
//! Once it has no client left, the base app exits:
//!
//! ```text
//! ┌────────┐         ┌────────────┐       ┌───────────────────┐       ┌────────────┐
//! │ Client │         │ Base app A │       │ Login app/manager │       │ Base app B │
//! └────┬───┘         └──────┬─────┘       └─────────┬─────────┘       └──────┬─────┘
//!      │                    │ Bye                   │                        │
//!      │                    ├──────────────────────▶│                        │
//!      │                    │ ClientPlace {3, …}    │                        │
//!      │                    ├──────────────────────▶│ ClientHost {8, …}      │
//!      │                    │                       ├───────────────────────▶│
//!      │                    │                       │ ClientHosted {8, B}    │
//!      │                    │ ClientPlaced {3, B}   │◀───────────────────────┤
//!      │                    │◀──────────────────────┤                        │
//!      │ SwitchBaseApp (UDP)│                       │                        │
//!      │◀───────────────────┤                       │                        │
//!      │ base app login (session key, UDP)          │                        │
//!      ├────────────────────────────────────────────────────────────────────▶│
//! ```
//!
//! [`LoginError::NoBaseApp`]: crate::app::login::element::LoginError::NoBaseApp

mod manager;

use std::net::{SocketAddr, SocketAddrV4, TcpListener, TcpStream, Shutdown};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::io::{self, Read, Write};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::thread;

use crossbeam_channel::{Receiver, Sender};
use tracing::{debug, info, warn};

use crate::util::io::{WgReadExt, WgWriteExt};

pub use manager::{ClientHosted, ManagerLinkEvent, ManagerLinkListener};


/// The version of the protocol, links of other versions are refused.
pub const VERSION: u8 = 3;

/// The `Hello` frame, message 0, introducing both sides of a link with the protocol's
/// version.
const HELLO: [u8; 6] = [2, 0, 0, 0, 0, VERSION];

/// How often an app looks at its links when its socket doesn't wake it up.
pub const LINK_POLL: Duration = Duration::from_millis(20);

/// How long a link stream waits before linking again after failing to, or after
/// being unlinked.
const RELINK_DELAY: Duration = Duration::from_secs(1);

/// A client an app below is asked to host, or a base app asks to place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientHost {
    /// The key it logs in to its base app with: the one its login app gave it, or its
    /// session key once switched to another base app.
    pub login_key: u32,
    /// Where it is, whose IP its base app login must come from.
    pub addr: SocketAddr,
    /// The key its channel is encrypted with.
    pub blowfish_key: Vec<u8>,
    /// The player's name, which it logged in with, empty for a proxy.
    pub name: String,
    /// The id of the player's account, which the login app gives each name, 0 for a
    /// proxy.
    pub account_id: u64,
    /// The account a base app placing the client hands over, as base apps encode it,
    /// for the new one to take over without the client creating it again: none for a
    /// login, or a client leaving its battle.
    pub account_state: Option<Vec<u8>>,
    /// The real base app a base proxy should forward the client to.
    pub real_base_app: Option<SocketAddrV4>,
}

/// A message on a link, see the module's documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Its sender leaves the link: from a base app, it unregisters, taking no more
    /// clients, its link kept for those it has until it exits; to one, it should exit.
    Bye,
    /// A base app's load, registering it with the first one.
    BaseStatus {
        /// Its number of players.
        load: u32,
    },
    /// A request to a base app to host a client.
    ClientHost {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The client to host.
        client: ClientHost,
    },
    /// The reply to a `ClientHost`.
    ClientHosted {
        /// The id of the request it answers.
        request_id: u32,
        /// The address of the base app hosting the client, as the client is told it, none
        /// if it doesn't.
        base_app: Option<SocketAddrV4>,
    },
    /// A request of a base app to the login app, to have another base app host one of its
    /// clients.
    ClientPlace {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The client to place, logging in with its session key.
        client: ClientHost,
    },
    /// The reply to a `ClientPlace`.
    ClientPlaced {
        /// The id of the request it answers.
        request_id: u32,
        /// The address of the base app hosting the client, as the client is told it, none
        /// if none does.
        base_app: Option<SocketAddrV4>,
    },
}

/// What a link listener shares with its threads and its local link streams.
#[derive(Debug)]
struct ListenerShared {
    /// The id the next link gets.
    next_id: AtomicU64,
    /// Where to send to every link.
    links: Mutex<HashMap<LinkId, ListenerLink>>,
    /// Where its links' events go, to the link listener.
    sender: Sender<LinkEvent<LinkId>>,
}

/// Where a link listener sends to a link.
#[derive(Debug)]
enum ListenerLink {
    /// A link over TCP, written to directly.
    Tcp(TcpStream),
    /// A link stream of this process, given its events directly.
    Local(Sender<LinkEvent>),
}

/// The id of a link accepted by a [`LinkListener`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkId(u64);

/// An event of a link, of this id on the listener's side, of none on the stream's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkEvent<L = ()> {
    /// The link opened, or opened again.
    Linked(L),
    /// A message came on the link.
    Message(L, Message),
    /// The link closed, an implicit `Bye`.
    Unlinked(L),
}

/// Listening for the links of the apps below.
#[derive(Debug)]
pub struct LinkListener {
    /// Where it listens, none for the apps of this process only.
    addr: Option<SocketAddr>,
    /// What it shares with its threads and the local link streams.
    shared: Arc<ListenerShared>,
    /// Its links' events.
    events: Receiver<LinkEvent<LinkId>>,
}

impl LinkListener {

    /// Listen at this address for the apps below to link with, those of this process
    /// can also link with [`LinkStream::connect_local`].
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {

        let listener = TcpListener::bind(addr)?;
        let addr = listener.local_addr()?;
        let link_listener = Self::new(Some(addr));
        info!("Linked on: {addr}");

        let shared = Arc::clone(&link_listener.shared);
        thread::Builder::new()
            .name(format!("link-on-{}", addr.port()))
            .spawn(move || listener_thread(listener, shared))?;

        Ok(link_listener)

    }

    /// Listen for the apps below of this process only, see
    /// [`LinkStream::connect_local`].
    pub fn local() -> Self {
        info!("Linked on: process");
        Self::new(None)
    }

    /// A link listener listening there, with no link yet.
    fn new(addr: Option<SocketAddr>) -> Self {
        let (sender, events) = crossbeam_channel::unbounded();
        let shared = Arc::new(ListenerShared {
            next_id: AtomicU64::new(0),
            links: Mutex::new(HashMap::new()),
            sender,
        });
        Self { addr, shared, events }
    }

    /// Where it listens, the port it was given if any, none for the apps of this process
    /// only.
    pub fn addr(&self) -> Option<SocketAddr> {
        self.addr
    }

    /// Send a message on this link.
    pub fn send(&self, link: LinkId, message: &Message) -> io::Result<()> {
        match self.shared.links.lock().unwrap().get_mut(&link) {
            Some(ListenerLink::Tcp(stream)) => 
                stream.write_all(&message.encode()),
            Some(ListenerLink::Local(sender)) => 
                sender.send(LinkEvent::Message((), message.clone()))
                    .map_err(|_| io::ErrorKind::NotConnected.into()),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// The next event, if any.
    pub fn try_event(&self) -> Option<LinkEvent<LinkId>> {
        self.events.try_recv().ok()
    }

    /// The next event, waiting for it no longer than this.
    #[cfg(test)]
    pub fn event_timeout(&self, timeout: Duration) -> Option<LinkEvent<LinkId>> {
        match self.events.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(_) => None,
        }
    }

}

/// The thread of a link listener, accepting links and starting a thread for each.
fn listener_thread(listener: TcpListener, shared: Arc<ListenerShared>) {
    for stream in listener.incoming() {

        let stream = match stream {
            Ok(stream) => stream,
            Err(e) => {
                warn!("Failed to accept a link: {e}");
                continue;
            }
        };

        let id = LinkId(shared.next_id.fetch_add(1, Ordering::Relaxed));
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

/// The thread of a link accepted by a link listener, until it closes.
fn listener_link_thread(mut stream: TcpStream, id: LinkId, shared: Arc<ListenerShared>) {

    let Some(addr) = hello(&mut stream) else { return };
    let Ok(write_stream) = stream.try_clone() else { return };

    shared.links.lock().unwrap().insert(id, ListenerLink::Tcp(write_stream));
    info!(%addr, ?id, "Linked with an app below");

    // Events fail to send once the link listener is dropped.
    let _ = shared.sender.send(LinkEvent::Linked(id));
    receive(&mut stream, addr, |message| {
        shared.sender.send(LinkEvent::Message(id, message)).is_ok()
    });
    let _ = shared.sender.send(LinkEvent::Unlinked(id));

    shared.links.lock().unwrap().remove(&id);
    let _ = stream.shutdown(Shutdown::Both);
    info!(%addr, ?id, "Unlinked from an app below");

}

/// Where a link stream sends to its link listener, while linked.
#[derive(Debug)]
enum StreamLink {
    /// A link over TCP, written to directly.
    Tcp(TcpStream),
    /// A link listener of this process, given its events directly.
    Local {
        /// The id of the link, on the listener's side.
        id: LinkId,
        /// What the link listener shares with its links.
        listener: Arc<ListenerShared>,
    },
}

/// Where a link stream sends, shared with its thread, which sets it once linked.
type SharedStream = Arc<Mutex<Option<StreamLink>>>;

/// The link to the app above, linking again whenever unlinked, until dropped.
#[derive(Debug)]
pub struct LinkStream {
    /// Whether it no longer links again: dropped, or local.
    stopped: Arc<AtomicBool>,
    /// Where to send to the link listener, while linked.
    stream: SharedStream,
    /// Its link's events.
    events: Receiver<LinkEvent>,
}

impl LinkStream {

    /// Link with the app above listening at this address, in the background.
    pub fn connect(up_link: SocketAddr) -> io::Result<Self> {

        let stopped = Arc::new(AtomicBool::new(false));
        let stream = Arc::new(Mutex::new(None));
        let (sender, events) = crossbeam_channel::unbounded();
        info!("Linked to: {up_link}");

        let thread_stopped = Arc::clone(&stopped);
        let thread_stream = Arc::clone(&stream);
        thread::Builder::new()
            .name(format!("link-to-{}", up_link.port()))
            .spawn(move || link_thread(up_link, thread_stopped, thread_stream, sender))?;

        Ok(Self { stopped, stream, events })

    }

    /// Link with this link listener of this process, through channels: linked right
    /// away, never linking again.
    pub fn connect_local(listener: &LinkListener) -> Self {

        let shared = &listener.shared;
        let id = LinkId(shared.next_id.fetch_add(1, Ordering::Relaxed));
        let (sender, events) = crossbeam_channel::unbounded();
        info!(?id, "Linked to: process");

        shared.links.lock().unwrap().insert(id, ListenerLink::Local(sender.clone()));
        let _ = sender.send(LinkEvent::Linked(()));
        let _ = shared.sender.send(LinkEvent::Linked(id));

        let stream = StreamLink::Local { id, listener: Arc::clone(shared) };
        Self {
            stopped: Arc::new(AtomicBool::new(true)),
            stream: Arc::new(Mutex::new(Some(stream))),
            events,
        }

    }

    /// Send a message on the link, failing if unlinked.
    pub fn send(&self, message: &Message) -> io::Result<()> {
        match self.stream.lock().unwrap().as_mut() {
            Some(StreamLink::Tcp(stream)) => stream.write_all(&message.encode()),
            Some(StreamLink::Local { id, listener }) => listener.sender.send(LinkEvent::Message(*id, message.clone()))
                .map_err(|_| io::ErrorKind::NotConnected.into()),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// The next event, if any.
    pub fn try_event(&self) -> Option<LinkEvent> {
        self.events.try_recv().ok()
    }

    /// The next event, waiting for it.
    #[cfg(test)]
    pub fn event(&self) -> Option<LinkEvent> {
        self.events.recv().ok()
    }

}

impl Drop for LinkStream {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        match self.stream.lock().unwrap().take() {
            Some(StreamLink::Tcp(stream)) => {
                let _ = stream.shutdown(Shutdown::Both);
            }
            Some(StreamLink::Local { id, listener }) => {
                listener.links.lock().unwrap().remove(&id);
                let _ = listener.sender.send(LinkEvent::Unlinked(id));
            }
            None => {}
        }
    }
}

/// The thread of a link stream, linking with the app above and again whenever
/// unlinked, until stopped.
fn link_thread(
    up_link: SocketAddr,
    stopped: Arc<AtomicBool>,
    shared: SharedStream,
    sender: Sender<LinkEvent>,
) {
    while !stopped.load(Ordering::Relaxed) {

        'link: {

            let mut stream = match TcpStream::connect(up_link) {
                Ok(stream) => stream,
                Err(e) => {
                    debug!(%up_link, "Failed to link with the app above: {e}");
                    break 'link;
                }
            };

            let Some(_) = hello(&mut stream) else { break 'link };
            let Ok(write_stream) = stream.try_clone() else { break 'link };

            *shared.lock().unwrap() = Some(StreamLink::Tcp(write_stream));
            info!(%up_link, "Linked with the app above");

            // Events fail to send once the link stream is dropped, then stopped.
            let _ = sender.send(LinkEvent::Linked(()));
            receive(&mut stream, up_link, |message| {
                sender.send(LinkEvent::Message((), message)).is_ok()
            });
            let _ = sender.send(LinkEvent::Unlinked(()));

            shared.lock().unwrap().take();
            info!(%up_link, "Unlinked from the app above");

        }

        thread::sleep(RELINK_DELAY);

    }
}

/// Give every message received on the link to `message` until the link closes, or
/// until `message` returns false.
fn receive(
    stream: &mut TcpStream,
    addr: SocketAddr,
    mut message: impl FnMut(Message) -> bool,
) {
    loop {

        let error = match read_frame(stream).and_then(|frame| Message::decode(&frame)) {
            Ok(received) => {
                if message(received) {
                    continue;
                }
                return;
            }
            Err(e) => e,
        };

        match error.kind() {
            io::ErrorKind::InvalidData => {
                warn!(%addr, "Received an invalid message: {error}");
            }
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset => return,
            _ => {
                debug!(%addr, "Failed to read from a link: {error}");
                return;
            }
        }

    }
}

/// Exchange `Hello` on a new link, returning the other side's address if it speaks
/// this protocol's version.
fn hello(stream: &mut TcpStream) -> Option<SocketAddr> {
    let addr = stream.peer_addr().ok()?;
    let res = stream.set_nodelay(true)
        .and_then(|()| stream.write_all(&HELLO))
        .and_then(|()| read_frame(stream));
    match res {
        Ok(frame) if frame == HELLO[4..] => Some(addr),
        Ok(frame) => {
            warn!(%addr, "Refused a link with an invalid hello: {frame:?}");
            None
        }
        Err(e) => {
            warn!(%addr, "Failed to introduce a link: {e}");
            None
        }
    }
}

/// Read a frame's body, after its length.
fn read_frame(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let len = stream.read_u32()?;
    let mut frame = vec![0; len as usize];
    stream.read_exact(&mut frame)?;
    Ok(frame)
}

impl Message {

    /// The message's frame, with its length in front.
    fn encode(&self) -> Vec<u8> {
        let mut buf = vec![0; 4];
        self.write(&mut buf).expect("writing to a vec");
        let len = (buf.len() - 4) as u32;
        buf[..4].copy_from_slice(&len.to_le_bytes());
        buf
    }

    /// Write the message's body: its id, then its fields.
    fn write(&self, buf: &mut Vec<u8>) -> io::Result<()> {
        match self {
            Self::Bye => buf.write_u8(1)?,
            Self::BaseStatus { load } => {
                buf.write_u8(2)?;
                buf.write_u32(*load)?;
            }
            Self::ClientHost { request_id, client } => {
                buf.write_u8(3)?;
                buf.write_u32(*request_id)?;
                write_client(buf, client)?;
            }
            Self::ClientHosted { request_id, base_app } => {
                buf.write_u8(4)?;
                buf.write_u32(*request_id)?;
                write_addr(buf, *base_app)?;
            }
            Self::ClientPlace { request_id, client } => {
                buf.write_u8(5)?;
                buf.write_u32(*request_id)?;
                write_client(buf, client)?;
            }
            Self::ClientPlaced { request_id, base_app } => {
                buf.write_u8(6)?;
                buf.write_u32(*request_id)?;
                write_addr(buf, *base_app)?;
            }
        }
        Ok(())
    }

    /// Read a message from a frame's body, see [`Self::write`], failing on trailing
    /// bytes.
    fn decode(mut buf: &[u8]) -> io::Result<Self> {
        let message = match buf.read_u8()? {
            1 => Self::Bye,
            2 => Self::BaseStatus { load: buf.read_u32()? },
            3 => Self::ClientHost {
                request_id: buf.read_u32()?,
                client: read_client(&mut buf)?,
            },
            4 => Self::ClientHosted {
                request_id: buf.read_u32()?,
                base_app: read_addr(&mut buf)?,
            },
            5 => Self::ClientPlace {
                request_id: buf.read_u32()?,
                client: read_client(&mut buf)?,
            },
            6 => Self::ClientPlaced {
                request_id: buf.read_u32()?,
                base_app: read_addr(&mut buf)?,
            },
            id => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown message {id}"))),
        };
        if !buf.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes"));
        }
        Ok(message)
    }

}

/// Write a client: its login key, address, blowfish key, name, real base app, account
/// id and account state.
fn write_client(buf: &mut Vec<u8>, client: &ClientHost) -> io::Result<()> {
    buf.write_u32(client.login_key)?;
    buf.write_string_variable(&client.addr.to_string())?;
    buf.write_blob_variable(&client.blowfish_key)?;
    buf.write_string_variable(&client.name)?;
    write_addr(buf, client.real_base_app)?;
    buf.write_u64(client.account_id)?;
    write_state(buf, client.account_state.as_deref())
}

/// Read a client, see [`write_client`].
fn read_client(buf: &mut &[u8]) -> io::Result<ClientHost> {
    Ok(ClientHost {
        login_key: buf.read_u32()?,
        addr: parse(&buf.read_string_variable()?)?,
        blowfish_key: buf.read_blob_variable()?,
        name: buf.read_string_variable()?,
        real_base_app: read_addr(buf)?,
        account_id: buf.read_u64()?,
        account_state: read_state(buf)?,
    })
}

/// Write a state handed over between base apps, opaque to the link: whether there is
/// one, then its length (`u32`) and bytes.
fn write_state(buf: &mut Vec<u8>, state: Option<&[u8]>) -> io::Result<()> {
    buf.write_bool(state.is_some())?;
    if let Some(state) = state {
        buf.write_u32(state.len() as u32)?;
        buf.write_blob(state)?;
    }
    Ok(())
}

/// Read a state, see [`write_state`].
fn read_state(buf: &mut &[u8]) -> io::Result<Option<Vec<u8>>> {
    if !buf.read_bool()? {
        return Ok(None);
    }
    let len = buf.read_u32()? as usize;
    Ok(Some(buf.read_blob(len)?))
}

/// Write an address, as a string, empty for none.
fn write_addr(buf: &mut Vec<u8>, addr: Option<SocketAddrV4>) -> io::Result<()> {
    buf.write_string_variable(&addr.map(|addr| addr.to_string()).unwrap_or_default())
}

/// Read an address, see [`write_addr`].
fn read_addr(buf: &mut &[u8]) -> io::Result<Option<SocketAddrV4>> {
    let addr = buf.read_string_variable()?;
    if addr.is_empty() { Ok(None) } else { parse(&addr).map(Some) }
}

/// Parse an address read from a link.
fn parse<T: std::str::FromStr>(addr: &str) -> io::Result<T> {
    addr.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("invalid address {addr:?}")))
}


#[cfg(test)]
mod tests {

    use super::*;

    fn client(login_key: u32) -> ClientHost {
        ClientHost {
            login_key,
            addr: "127.0.0.1:51234".parse().unwrap(),
            blowfish_key: vec![1; 16],
            name: "Player".to_string(),
            real_base_app: Some("92.223.1.1:20017".parse().unwrap()),
            account_id: u64::from(login_key),
            account_state: Some(vec![7; 300]),
        }
    }

    #[test]
    fn message_round_trip() {
        for message in [
            Message::BaseStatus { load: 3 },
            Message::Bye,
            Message::ClientHost {
                request_id: 7,
                client: client(0xDEADBEEF),
            },
            Message::ClientHosted { request_id: 7, base_app: None },
            Message::ClientHosted {
                request_id: 7,
                base_app: Some("127.0.0.1:20017".parse().unwrap()),
            },
            Message::ClientPlace {
                request_id: 8,
                client: client(0xCAFE),
            },
            Message::ClientPlaced {
                request_id: 8,
                base_app: Some("127.0.0.1:20018".parse().unwrap()),
            },
        ] {
            let frame = message.encode();
            assert_eq!(u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize, frame.len() - 4);
            assert_eq!(Message::decode(&frame[4..]).unwrap(), message);
        }
    }

    #[test]
    fn tcp_events() {
        // A free port, the listener doesn't tell the one it is given.
        let addr = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let listener = LinkListener::bind(addr).unwrap();
        let stream = LinkStream::connect(addr).unwrap();
        events(listener, stream);
    }

    #[test]
    fn local_events() {
        let listener = LinkListener::local();
        let stream = LinkStream::connect_local(&listener);
        events(listener, stream);
    }

    /// Both sides get the events of the link and the messages of the other.
    fn events(listener: LinkListener, stream: LinkStream) {

        const WAIT: Duration = Duration::from_secs(5);

        let Some(LinkEvent::Linked(id)) = listener.event_timeout(WAIT) else { panic!("not linked") };
        assert_eq!(stream.event(), Some(LinkEvent::Linked(())));

        stream.send(&Message::BaseStatus { load: 1 }).unwrap();
        assert_eq!(listener.event_timeout(WAIT), Some(LinkEvent::Message(id, Message::BaseStatus { load: 1 })));

        let host = Message::ClientHost { request_id: 3, client: client(1) };
        listener.send(id, &host).unwrap();
        assert_eq!(stream.event(), Some(LinkEvent::Message((), host)));

        drop(stream);
        assert_eq!(listener.event_timeout(WAIT), Some(LinkEvent::Unlinked(id)));
        assert!(listener.send(id, &Message::Bye).is_err());

    }

}
