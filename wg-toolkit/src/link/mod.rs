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
//! a [`LinkStream`] below, which links again whenever unlinked, over TCP, apps of one
//! machine through its loopback. On top of them, a [`ManagerLinkListener`] manages the
//! base apps below, and a [`BaseLinkStream`] is a base app's side.
//!
//! # Messages
//!
//! Over TCP, a frame is its body's length (`u32`) then its body, a message id (`u8`) and
//! the message's fields. Both sides open a link with `Hello`, closing it if of another
//! [`VERSION`], and leave it with `Bye`.
//!
//! | Id | Message         | Direction | Fields                     | Meaning                             |
//! |----|-----------------|-----------|----------------------------|-------------------------------------|
//! | 0  | `Hello`         | both      | version                    | opens a link                        |
//! | 1  | `Bye`           | to login  |                            | unregisters a base app              |
//! | 1  | `Bye`           | to base   |                            | exit                                |
//! | 2  | `Status`        | to login  | players, load, bind        | registers a base app, its load      |
//! | 3  | `ClientHost`    | to base   | request id, client         | host this client                    |
//! | 4  | `ClientHosted`  | to login  | request id, base app       | hosted there, or refused            |
//! | 5  | `ClientPlace`   | to login  | request id, client, global | have a base app host it             |
//! | 6  | `ClientPlaced`  | to base   | request id, base app       | placed there, or nowhere            |
//! | 7  | `ClientCall`    | both      | account id, data           | for the base app hosting the client |
//! | 8  | `ClientGone`    | to login  | account id                 | no longer hosts this client         |
//! | 9  | `GlobalHost`    | to base   | request id, name, state    | host this global                    |
//! | 10 | `GlobalHosted`  | to login  | request id, hosted         | hosted it, or refused               |
//! | 11 | `GlobalCall`    | both      | name, data                 | for the base app hosting the global |
//! | 12 | `GlobalDropped` | to login  | name                       | no longer hosts this global         |
//! | 13 | `GlobalPlace`   | to login  | request id, name, state    | have a base app host this global    |
//! | 14 | `GlobalPlaced`  | to base   | request id, placed         | hosted somewhere, or nowhere        |
//!
//! A reply gives its request's id back, ids being local to a link: a manager forwarding a
//! request gives it a new one. A base app's address is the one its clients are told, none
//! for a refusal. A link closing is an implicit `Bye`, a base app killed included, and
//! a manager stopped by a login app stops all of its base apps.
//!
//! # Hosting
//!
//! Each base app tells the app above its players and its load in `Status`: the time its
//! ticks take to run over the time they last, above 1 when it falls behind. For each
//! client logging in, the login app asks its least loaded base app first, a manager
//! doing the same with its own. On a refusal, or no answer in time, it asks the next one,
//! and once none is left, it refuses the client with [`LoginError::NoBaseApp`]. The
//! client then logs in to its base app with the request's login key:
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
//! # Placing
//!
//! A base app has a base app host one of its clients with `ClientPlace`: the least
//! loaded, itself included, or the one hosting the global it names, a battle's, whose
//! clients fight there. The client's state goes with it, the apps' own, which its new
//! base app gets in its `ClientHost`. The placing base app then switches the client
//! there, where it logs in with its session key.
//!
//! # Draining
//!
//! A draining base app unregisters with `Bye` but keeps its link, refuses the clients it
//! is still asked to host, and places its own on other base apps, each when it sees fit.
//! Each placed client is switched to its new base app, where it logs in with its session
//! key, one placed nowhere being left to its base app, which may kick it.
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
//! # Calls
//!
//! An app reaches a client of another base app with `ClientCall`, by its account id,
//! the one its `ClientHost` gives, which follows it from base app to base app. Its data
//! is the apps' own, which the link doesn't read: a client method call encoded apart
//! from its entity, an [`EncodedCall`], say. The apps above route it down to the
//! base app hosting that client, as they last had one host it, a manager sending up what
//! none of its own hosts, the app at the top dropping it. A base app tells it no longer
//! hosts a client with `ClientGone`, which only forgets the route if it was the one
//! hosting it, the client gone elsewhere being routed there already. A link closing
//! forgets its routes:
//!
//! ```text
//! ┌────────────┐               ┌───────────────────┐               ┌────────────┐
//! │ Base app A │               │ Login app/manager │               │ Base app B │
//! └──────┬─────┘               └─────────┬─────────┘               └──────┬─────┘
//!        │                               │ ClientHosted {8, B}            │
//!        │                               │◀───────────────────────────────┤
//!        │                               │ (routes account 42 to B)       │
//!        │ ClientCall {42, data}         │                                │
//!        ├──────────────────────────────▶│ ClientCall {42, data}          │
//!        │                               ├───────────────────────────────▶│
//!        │                               │ ClientGone {42}                │
//!        │                               │◀───────────────────────────────┤
//! ```
//!
//! # Globals
//!
//! A global exists once for the whole cluster, such as the training rooms or a battle.
//! The app above hosts it on its least loaded base app, and forwards the `GlobalCall`s
//! sent up for it, asking a base app to host it first if none does. A base app starts
//! one with a state of its own, a battle say, by `GlobalPlace`. A draining base app
//! keeps its globals until it drops them with `GlobalDropped`:
//!
//! ```text
//! ┌────────────┐               ┌───────────────────┐               ┌────────────┐
//! │ Base app A │               │ Login app/manager │               │ Base app B │
//! └──────┬─────┘               └─────────┬─────────┘               └──────┬─────┘
//!        │ GlobalCall {"training", data} │ (B least loaded)               │
//!        ├──────────────────────────────▶│ GlobalHost {3, "training", []} │
//!        │                               ├───────────────────────────────▶│
//!        │                               │ GlobalHosted {3, true}         │
//!        │                               │◀───────────────────────────────┤
//!        │                               │ GlobalCall {"training", data}  │
//!        │                               ├───────────────────────────────▶│
//!        │ GlobalPlace {4, "battle", state}                               │
//!        ├──────────────────────────────▶│ GlobalHost {5, "battle", state}│
//!        │                               ├───────────────────────────────▶│
//!        │                               │ GlobalHosted {5, true}         │
//!        │ GlobalPlaced {4, true}        │◀───────────────────────────────┤
//!        │◀──────────────────────────────┤                                │
//! ```
//!
//! Each app above only knows the globals of its own base apps: a login app doesn't see
//! those of a manager's.
//!
//! [`LoginError::NoBaseApp`]: crate::app::login::element::LoginError::NoBaseApp
//! [`EncodedCall`]: crate::app::entity::EncodedCall

mod manager;
mod base;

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

pub use manager::{ManagerLinkEvent, ManagerLinkListener};
pub use base::{BaseLinkEvent, BaseLinkStream};


/// The version of the protocol, links of other versions are refused.
pub const VERSION: u8 = 5;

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
    /// The real base app a base proxy should forward the client to.
    pub real_base_app: Option<SocketAddrV4>,
    /// What its base app hands over of it to the next, the apps' own, empty for a client
    /// logging in.
    pub state: Vec<u8>,
}

/// A message on a link, see the module's documentation.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Its sender leaves the link: from a base app, it unregisters, taking no more
    /// clients, its link kept for those it has until it exits; to one, it should exit.
    Bye,
    /// A base app's load, registering it with the first one.
    Status {
        /// Its number of players.
        players: u32,
        /// How busy it is: the time its ticks take to run over the time they last, above
        /// 1 when it can't keep its tick rate.
        load: f32,
        /// Where it is bound, as its `--bind` says, none for a manager.
        bind: Option<SocketAddrV4>,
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
    /// A request of a base app to the login app, to have a base app host one of its
    /// clients: the least loaded, itself included, or the one hosting a global.
    ClientPlace {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The client to place, logging in with its session key.
        client: ClientHost,
        /// The name of the global whose base app should host it, a battle's say, none
        /// for the least loaded.
        global: Option<String>,
    },
    /// The reply to a `ClientPlace`.
    ClientPlaced {
        /// The id of the request it answers.
        request_id: u32,
        /// The address of the base app hosting the client, as the client is told it, none
        /// if none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call for the base app hosting a client, routed by the apps above.
    ClientCall {
        /// The id of the client's account, as its `ClientHost` gives it.
        account_id: u64,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// A base app no longer hosting a client, which left it.
    ClientGone {
        /// The id of the client's account, as its `ClientHost` gives it.
        account_id: u64,
    },
    /// A request to a base app to host a global.
    GlobalHost {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The global's name.
        name: String,
        /// The state to host it from, the apps' own, empty for a new global.
        state: Vec<u8>,
    },
    /// The reply to a `GlobalHost`.
    GlobalHosted {
        /// The id of the request it answers.
        request_id: u32,
        /// Whether the base app hosts the global.
        hosted: bool,
    },
    /// A call for the base app hosting a global, routed by the app above.
    GlobalCall {
        /// The global's name.
        name: String,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// A base app no longer hosting a global, which it dropped.
    GlobalDropped {
        /// The global's name.
        name: String,
    },
    /// A request of a base app to the app above, to have a base app host a global.
    GlobalPlace {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The global's name, which no global may have yet.
        name: String,
        /// The state to host it from, the apps' own.
        state: Vec<u8>,
    },
    /// The reply to a `GlobalPlace`.
    GlobalPlaced {
        /// The id of the request it answers.
        request_id: u32,
        /// Whether a base app hosts the global.
        placed: bool,
    },
}

/// What a link listener shares with its threads.
#[derive(Debug)]
struct ListenerShared {
    /// The id the next link gets.
    next_id: AtomicU64,
    /// Where to send to every link.
    links: Mutex<HashMap<LinkId, TcpStream>>,
    /// Where its links' events go, to the link listener.
    sender: Sender<LinkEvent<LinkId>>,
}

/// The id of a link accepted by a [`LinkListener`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkId(u64);

/// An event of a link, of this id on the listener's side, of none on the stream's.
#[derive(Debug, Clone, PartialEq)]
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
    /// Where it listens.
    addr: SocketAddr,
    /// What it shares with its threads.
    shared: Arc<ListenerShared>,
    /// Its links' events.
    events: Receiver<LinkEvent<LinkId>>,
}

impl LinkListener {

    /// Listen at this address for the apps below to link with, on the port it is given
    /// if it is 0.
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {

        let listener = TcpListener::bind(addr)?;
        let addr = listener.local_addr()?;
        let link_listener = Self::new(addr);
        info!("Listening for apps below on: {addr}");

        let shared = Arc::clone(&link_listener.shared);
        thread::Builder::new()
            .name(format!("link-{}", addr.port()))
            .spawn(move || listener_thread(listener, shared))?;

        Ok(link_listener)

    }

    /// A link listener listening there, with no link yet.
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

    /// Send a message on this link.
    pub fn send(&self, link: LinkId, message: &Message) -> io::Result<()> {
        match self.shared.links.lock().unwrap().get_mut(&link) {
            Some(stream) => stream.write_all(&message.encode()),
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

    shared.links.lock().unwrap().insert(id, write_stream);
    info!(%addr, ?id, "Linked with an app below");

    // Events fail to send once the link listener is dropped.
    let _ = shared.sender.send(LinkEvent::Linked(id));
    receive(&mut stream, addr, |message| {
        shared.sender.send(LinkEvent::Message(id, message)).is_ok()
    });

    // Removed before telling, so that nothing is sent to it once unlinked.
    shared.links.lock().unwrap().remove(&id);
    let _ = shared.sender.send(LinkEvent::Unlinked(id));
    let _ = stream.shutdown(Shutdown::Both);
    info!(%addr, ?id, "Unlinked from an app below");

}

/// Where a link stream sends, shared with its thread, which sets it once linked.
type SharedStream = Arc<Mutex<Option<TcpStream>>>;

/// The link to the app above, linking again whenever unlinked, until dropped.
#[derive(Debug)]
pub struct LinkStream {
    /// Whether it no longer links again, dropped.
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
        info!("Linking to the app above: {up_link}");

        let thread_stopped = Arc::clone(&stopped);
        let thread_stream = Arc::clone(&stream);
        thread::Builder::new()
            .name(format!("link-to-{}", up_link.port()))
            .spawn(move || link_thread(up_link, thread_stopped, thread_stream, sender))?;

        Ok(Self { stopped, stream, events })

    }

    /// Send a message on the link, failing if unlinked.
    pub fn send(&self, message: &Message) -> io::Result<()> {
        match self.stream.lock().unwrap().as_mut() {
            Some(stream) => stream.write_all(&message.encode()),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// The next event, if any.
    pub fn try_event(&self) -> Option<LinkEvent> {
        self.events.try_recv().ok()
    }

    /// The next event, waiting for it no longer than this.
    #[cfg(test)]
    pub fn event_timeout(&self, timeout: Duration) -> Option<LinkEvent> {
        self.events.recv_timeout(timeout).ok()
    }

}

impl Drop for LinkStream {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(stream) = self.stream.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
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

            *shared.lock().unwrap() = Some(write_stream);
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
            Self::Status { players, load, bind } => {
                buf.write_u8(2)?;
                buf.write_u32(*players)?;
                buf.write_f32(*load)?;
                write_addr(buf, *bind)?;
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
            Self::ClientPlace { request_id, client, global } => {
                buf.write_u8(5)?;
                buf.write_u32(*request_id)?;
                write_client(buf, client)?;
                buf.write_string_variable(global.as_deref().unwrap_or_default())?;
            }
            Self::ClientPlaced { request_id, base_app } => {
                buf.write_u8(6)?;
                buf.write_u32(*request_id)?;
                write_addr(buf, *base_app)?;
            }
            Self::ClientCall { account_id, data } => {
                buf.write_u8(7)?;
                buf.write_u64(*account_id)?;
                write_data(buf, data)?;
            }
            Self::ClientGone { account_id } => {
                buf.write_u8(8)?;
                buf.write_u64(*account_id)?;
            }
            Self::GlobalHost { request_id, name, state } => {
                buf.write_u8(9)?;
                buf.write_u32(*request_id)?;
                buf.write_string_variable(name)?;
                write_data(buf, state)?;
            }
            Self::GlobalHosted { request_id, hosted } => {
                buf.write_u8(10)?;
                buf.write_u32(*request_id)?;
                buf.write_u8(u8::from(*hosted))?;
            }
            Self::GlobalCall { name, data } => {
                buf.write_u8(11)?;
                buf.write_string_variable(name)?;
                write_data(buf, data)?;
            }
            Self::GlobalDropped { name } => {
                buf.write_u8(12)?;
                buf.write_string_variable(name)?;
            }
            Self::GlobalPlace { request_id, name, state } => {
                buf.write_u8(13)?;
                buf.write_u32(*request_id)?;
                buf.write_string_variable(name)?;
                write_data(buf, state)?;
            }
            Self::GlobalPlaced { request_id, placed } => {
                buf.write_u8(14)?;
                buf.write_u32(*request_id)?;
                buf.write_u8(u8::from(*placed))?;
            }
        }
        Ok(())
    }

    /// Read a message from a frame's body, see [`Self::write`], failing on trailing
    /// bytes.
    fn decode(mut buf: &[u8]) -> io::Result<Self> {
        let message = match buf.read_u8()? {
            1 => Self::Bye,
            2 => Self::Status {
                players: buf.read_u32()?,
                load: buf.read_f32()?,
                bind: read_addr(&mut buf)?,
            },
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
                global: Some(buf.read_string_variable()?).filter(|global| !global.is_empty()),
            },
            6 => Self::ClientPlaced {
                request_id: buf.read_u32()?,
                base_app: read_addr(&mut buf)?,
            },
            7 => Self::ClientCall {
                account_id: buf.read_u64()?,
                data: read_data(&mut buf)?,
            },
            8 => Self::ClientGone {
                account_id: buf.read_u64()?,
            },
            9 => Self::GlobalHost {
                request_id: buf.read_u32()?,
                name: buf.read_string_variable()?,
                state: read_data(&mut buf)?,
            },
            10 => Self::GlobalHosted {
                request_id: buf.read_u32()?,
                hosted: buf.read_u8()? != 0,
            },
            11 => Self::GlobalCall {
                name: buf.read_string_variable()?,
                data: read_data(&mut buf)?,
            },
            12 => Self::GlobalDropped {
                name: buf.read_string_variable()?,
            },
            13 => Self::GlobalPlace {
                request_id: buf.read_u32()?,
                name: buf.read_string_variable()?,
                state: read_data(&mut buf)?,
            },
            14 => Self::GlobalPlaced {
                request_id: buf.read_u32()?,
                placed: buf.read_u8()? != 0,
            },
            id => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown message {id}"))),
        };
        if !buf.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes"));
        }
        Ok(message)
    }

}

/// Write a client: its login key, address, blowfish key, name, real base app, account id
/// and state.
fn write_client(buf: &mut Vec<u8>, client: &ClientHost) -> io::Result<()> {
    buf.write_u32(client.login_key)?;
    buf.write_string_variable(&client.addr.to_string())?;
    buf.write_blob_variable(&client.blowfish_key)?;
    buf.write_string_variable(&client.name)?;
    write_addr(buf, client.real_base_app)?;
    buf.write_u64(client.account_id)?;
    write_data(buf, &client.state)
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
        state: read_data(buf)?,
    })
}

/// Write a call's data or a state, its length (`u32`) then its bytes.
fn write_data(buf: &mut Vec<u8>, data: &[u8]) -> io::Result<()> {
    buf.write_u32(data.len() as u32)?;
    buf.write_blob(data)
}

/// Read a call's data or a state, see [`write_data`].
fn read_data(buf: &mut &[u8]) -> io::Result<Vec<u8>> {
    let len = buf.read_u32()?;
    buf.read_blob(len as usize)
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
            state: vec![7, 8],
        }
    }

    #[test]
    fn message_round_trip() {
        for message in [
            Message::Status {
                players: 3,
                load: 0.25,
                bind: Some("0.0.0.0:20017".parse().unwrap()),
            },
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
                global: None,
            },
            Message::ClientPlace {
                request_id: 8,
                client: client(0xCAFE),
                global: Some("battle:3".to_string()),
            },
            Message::ClientPlaced {
                request_id: 8,
                base_app: Some("127.0.0.1:20018".parse().unwrap()),
            },
            Message::ClientCall { account_id: 42, data: vec![1, 2, 3] },
            Message::ClientCall { account_id: 42, data: Vec::new() },
            Message::ClientGone { account_id: 42 },
            Message::GlobalHost {
                request_id: 9,
                name: "training".to_string(),
                state: Vec::new(),
            },
            Message::GlobalHosted { request_id: 9, hosted: true },
            Message::GlobalCall { name: "training".to_string(), data: vec![4, 5] },
            Message::GlobalDropped { name: "training".to_string() },
            Message::GlobalPlace {
                request_id: 10,
                name: "battle".to_string(),
                state: vec![6],
            },
            Message::GlobalPlaced { request_id: 10, placed: false },
        ] {
            let frame = message.encode();
            assert_eq!(u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize, frame.len() - 4);
            assert_eq!(Message::decode(&frame[4..]).unwrap(), message);
        }
    }

    #[test]
    fn link_events() {
        let listener = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let stream = LinkStream::connect(listener.addr()).unwrap();
        events(listener, stream);
    }

    /// Both sides get the events of the link and the messages of the other.
    fn events(listener: LinkListener, stream: LinkStream) {

        const WAIT: Duration = Duration::from_secs(5);

        let Some(LinkEvent::Linked(id)) = listener.event_timeout(WAIT) else { panic!("not linked") };
        assert_eq!(stream.event_timeout(WAIT), Some(LinkEvent::Linked(())));

        let status = Message::Status { players: 1, load: 0.5, bind: None };
        stream.send(&status).unwrap();
        assert_eq!(listener.event_timeout(WAIT), Some(LinkEvent::Message(id, status)));

        let host = Message::ClientHost { request_id: 3, client: client(1) };
        listener.send(id, &host).unwrap();
        assert_eq!(stream.event_timeout(WAIT), Some(LinkEvent::Message((), host)));

        drop(stream);
        assert_eq!(listener.event_timeout(WAIT), Some(LinkEvent::Unlinked(id)));
        assert!(listener.send(id, &Message::Bye).is_err());

    }

}
