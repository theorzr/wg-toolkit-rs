//! An app's side of its link with a hub, over TCP: a [`HubStream`], linking again whenever
//! unlinked. What both sides of a link share is here too: its opening, and receiving its
//! messages.

use std::net::{Shutdown, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::io::{self, Write};
use std::{process, thread};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use tracing::{debug, info, warn};

use super::protocol::{read_frame, Message, Role};


/// How often an app looks at its links when its socket doesn't wake it up.
pub const HUB_POLL: Duration = Duration::from_millis(20);

/// How long a hub stream waits before linking again after failing to, or after
/// being unlinked.
pub const RELINK_DELAY: Duration = Duration::from_secs(1);
/// How long sending a message on a link may take, the other side no longer reading what it
/// is sent, before the link is closed. Our choice: long for the systems' buffers to stay
/// full, but short for a hub to be held up, every other app waiting meanwhile.
const SEND_WAIT: Duration = Duration::from_millis(500);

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

/// Where a hub stream sends, shared with its thread, which sets it once linked.
type SharedStream = Arc<Mutex<Option<TcpStream>>>;

/// The link to the hub, linking again whenever unlinked, until dropped.
#[derive(Debug)]
pub struct HubStream {
    /// Whether it no longer links again, dropped.
    stopped: Arc<AtomicBool>,
    /// Where to send to the hub listener, while linked.
    stream: SharedStream,
    /// Its link's events.
    events: Receiver<HubStreamEvent>,
}

impl HubStream {

    /// Link an app of this role, bound there if it is, with the hub listening at this
    /// address, in the background. If it stands for several, a host name's say, each is
    /// tried in turn, as [`TcpStream::connect`] does. A name is only looked up now.
    pub fn connect(hub: impl ToSocketAddrs, role: Role, bind: Option<SocketAddrV4>) -> io::Result<Self> {

        let hub_addrs = hub.to_socket_addrs()?.collect::<Vec<_>>();
        let Some(&hub) = hub_addrs.first() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no address for the hub"));
        };

        let app_hello = Message::Hello { role: Some(role), bind, process_id: process::id() };
        let stopped = Arc::new(AtomicBool::new(false));
        let stream = Arc::new(Mutex::new(None));
        let (sender, events) = crossbeam_channel::unbounded();
        info!("Linking to the hub: {hub}");

        let thread_stopped = Arc::clone(&stopped);
        let thread_stream = Arc::clone(&stream);
        thread::Builder::new()
            .name(format!("link-to-{}", hub.port()))
            .spawn(move || link_thread(hub_addrs, app_hello, thread_stopped, thread_stream, sender))?;

        Ok(Self { stopped, stream, events })

    }

    /// Send a message on the link, failing if unlinked, see [`send`].
    pub fn send(&self, message: &Message) -> io::Result<()> {
        match self.stream.lock().unwrap().as_mut() {
            Some(stream) => send(stream, message),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// The next event, if any.
    pub fn try_event(&self) -> Option<HubStreamEvent> {
        self.events.try_recv().ok()
    }

    /// The next event, waiting for it no longer than this.
    #[cfg(test)]
    pub fn event_timeout(&self, timeout: Duration) -> Option<HubStreamEvent> {
        self.events.recv_timeout(timeout).ok()
    }

}

impl Drop for HubStream {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(stream) = self.stream.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

/// The thread of a hub stream, linking with the hub and again whenever
/// unlinked, until stopped.
fn link_thread(
    hub_addrs: Vec<SocketAddr>,
    app_hello: Message,
    stopped: Arc<AtomicBool>,
    shared: SharedStream,
    sender: Sender<HubStreamEvent>,
) {
    while !stopped.load(Ordering::Relaxed) {

        'link: {

            let mut stream = match TcpStream::connect(&hub_addrs[..]) {
                Ok(stream) => stream,
                Err(e) => {
                    debug!(?hub_addrs, "Failed to link with the hub: {e}");
                    break 'link;
                }
            };

            let Ok(hub) = stream.peer_addr() else { break 'link };
            let Some(hub_hello) = hello(&mut stream, &app_hello) else { break 'link };
            let Ok(write_stream) = stream.try_clone() else { break 'link };

            *shared.lock().unwrap() = Some(write_stream);
            info!(%hub, "Linked with the hub");

            // Events fail to send once the hub stream is dropped, then stopped.
            let _ = sender.send(HubStreamEvent::Linked(()));
            let _ = sender.send(HubStreamEvent::Message((), hub_hello));
            receive(&mut stream, hub, |message| {
                sender.send(HubStreamEvent::Message((), message)).is_ok()
            });
            let _ = sender.send(HubStreamEvent::Unlinked(()));

            shared.lock().unwrap().take();
            info!(%hub, "Unlinked from the hub");

        }

        thread::sleep(RELINK_DELAY);

    }
}

/// Send a message on a link. Failing to, for longer than [`SEND_WAIT`] say, closes the link,
/// as part of the message may have been sent.
pub fn send(stream: &mut TcpStream, message: &Message) -> io::Result<()> {
    stream.write_all(&message.encode())
        .inspect_err(|_| {
            let _ = stream.shutdown(Shutdown::Both);
        })
}

/// Give every message received on the link to `message` until the link closes, or
/// until `message` returns false.
pub fn receive(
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

/// Exchange `Hello` on a new link, sending this one, returning the other side's if it
/// speaks this protocol's version.
pub fn hello(stream: &mut TcpStream, own_hello: &Message) -> Option<Message> {

    let addr = stream.peer_addr().ok()?;
    let res = stream.set_nodelay(true)
        .and_then(|()| stream.set_write_timeout(Some(SEND_WAIT)))
        .and_then(|()| stream.write_all(&own_hello.encode()))
        .and_then(|()| read_frame(stream))
        .and_then(|frame| Message::decode(&frame));

    match res {
        Ok(hello @ Message::Hello { .. }) => Some(hello),
        Ok(message) => {
            warn!(%addr, "Refused a link: introduced by {message:?}");
            None
        }
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            warn!(%addr, "Refused a link: {e}");
            None
        }
        Err(e) => {
            warn!(%addr, "Failed to introduce a link: {e}");
            None
        }
    }

}


#[cfg(test)]
mod tests {

    use std::time::Instant;

    use crate::hub::{ClientState, HostedId, HostedState, HubListener};

    use super::*;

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

    #[test]
    fn hub_events() {
        let listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let stream = HubStream::connect(listener.addr(), Role::Base, None).unwrap();
        events(listener, stream);
    }

    /// Both sides get the events of the link and the messages of the other.
    fn events(listener: HubListener, stream: HubStream) {

        const WAIT: Duration = Duration::from_secs(5);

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

    /// An app no longer reading is unlinked, holding up the hub no longer than
    /// [`SEND_WAIT`], once.
    #[test]
    fn unread_link() {

        let listener = HubListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut app = TcpStream::connect(listener.addr()).unwrap();
        let app_hello = Message::Hello { role: Some(Role::Base), bind: None, process_id: 1 };
        assert!(hello(&mut app, &app_hello).is_some());

        let wait = Duration::from_secs(5);
        let Some(HubStreamEvent::Linked(id)) = listener.event_timeout(wait) else { panic!("not linked") };
        assert!(matches!(listener.event_timeout(wait), Some(HubStreamEvent::Message(..))));

        let call = Message::Call { id: HostedId::Client(1), data: vec![0; 1 << 20] };
        let start = Instant::now();
        assert!((0..100).any(|_| listener.send(id, &call).is_err()));
        assert!(start.elapsed() < SEND_WAIT * 4);
        assert_eq!(listener.event_timeout(wait), Some(HubStreamEvent::Unlinked(id)));

    }

}
