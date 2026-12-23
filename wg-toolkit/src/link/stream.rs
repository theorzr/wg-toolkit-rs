//! An app's side of its link with a hub, over TCP: a [`LinkStream`], linking again whenever
//! unlinked. What both sides of a link share is here too: its opening, and receiving its
//! messages.

use std::net::{SocketAddr, SocketAddrV4, TcpStream, Shutdown};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::io::{self, Write};
use std::time::Duration;
use std::{process, thread};

use crossbeam_channel::{Receiver, Sender};
use tracing::{debug, info, warn};

use super::protocol::{read_frame, Message, Role};


/// How often an app looks at its links when its socket doesn't wake it up.
pub const LINK_POLL: Duration = Duration::from_millis(20);

/// How long a link stream waits before linking again after failing to, or after
/// being unlinked.
pub const RELINK_DELAY: Duration = Duration::from_secs(1);

/// An event of a link, of this id on the listener's side, of none on the stream's.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkEvent<L = ()> {
    /// The link opened, or opened again.
    Linked(L),
    /// A message came on the link, the first being the other side's `Hello`.
    Message(L, Message),
    /// The link closed, an implicit `Bye`.
    Unlinked(L),
}

/// Where a link stream sends, shared with its thread, which sets it once linked.
type SharedStream = Arc<Mutex<Option<TcpStream>>>;

/// The link to the hub, linking again whenever unlinked, until dropped.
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

    /// Link an app of this role, bound there if it is, with the hub listening at this
    /// address, in the background.
    pub fn connect(up_link: SocketAddr, role: Role, bind: Option<SocketAddrV4>) -> io::Result<Self> {

        let app_hello = Message::Hello { role: Some(role), bind, process_id: process::id() };
        let stopped = Arc::new(AtomicBool::new(false));
        let stream = Arc::new(Mutex::new(None));
        let (sender, events) = crossbeam_channel::unbounded();
        info!("Linking to the hub: {up_link}");

        let thread_stopped = Arc::clone(&stopped);
        let thread_stream = Arc::clone(&stream);
        thread::Builder::new()
            .name(format!("link-to-{}", up_link.port()))
            .spawn(move || link_thread(up_link, app_hello, thread_stopped, thread_stream, sender))?;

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

/// The thread of a link stream, linking with the hub and again whenever
/// unlinked, until stopped.
fn link_thread(
    up_link: SocketAddr,
    app_hello: Message,
    stopped: Arc<AtomicBool>,
    shared: SharedStream,
    sender: Sender<LinkEvent>,
) {
    while !stopped.load(Ordering::Relaxed) {

        'link: {

            let mut stream = match TcpStream::connect(up_link) {
                Ok(stream) => stream,
                Err(e) => {
                    debug!(%up_link, "Failed to link with the hub: {e}");
                    break 'link;
                }
            };

            let Some(hub_hello) = hello(&mut stream, &app_hello) else { break 'link };
            let Ok(write_stream) = stream.try_clone() else { break 'link };

            *shared.lock().unwrap() = Some(write_stream);
            info!(%up_link, "Linked with the hub");

            // Events fail to send once the link stream is dropped, then stopped.
            let _ = sender.send(LinkEvent::Linked(()));
            let _ = sender.send(LinkEvent::Message((), hub_hello));
            receive(&mut stream, up_link, |message| {
                sender.send(LinkEvent::Message((), message)).is_ok()
            });
            let _ = sender.send(LinkEvent::Unlinked(()));

            shared.lock().unwrap().take();
            info!(%up_link, "Unlinked from the hub");

        }

        thread::sleep(RELINK_DELAY);

    }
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

    use crate::link::{ClientState, HostedState, LinkListener};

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
    fn link_events() {
        let listener = LinkListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let stream = LinkStream::connect(listener.addr(), Role::Base, None).unwrap();
        events(listener, stream);
    }

    /// Both sides get the events of the link and the messages of the other.
    fn events(listener: LinkListener, stream: LinkStream) {

        const WAIT: Duration = Duration::from_secs(5);

        let Some(LinkEvent::Linked(id)) = listener.event_timeout(WAIT) else { panic!("not linked") };
        let hello = Message::Hello { role: Some(Role::Base), bind: None, process_id: process::id() };
        assert_eq!(listener.event_timeout(WAIT), Some(LinkEvent::Message(id, hello)));
        assert_eq!(stream.event_timeout(WAIT), Some(LinkEvent::Linked(())));
        let hello = Message::Hello { role: None, bind: None, process_id: process::id() };
        assert_eq!(stream.event_timeout(WAIT), Some(LinkEvent::Message((), hello)));

        let status = Message::Status { players: 1, load: 0.5 };
        stream.send(&status).unwrap();
        assert_eq!(listener.event_timeout(WAIT), Some(LinkEvent::Message(id, status)));

        let host = Message::Host { request_id: 3, state: HostedState::Client(client(1)) };
        listener.send(id, &host).unwrap();
        assert_eq!(stream.event_timeout(WAIT), Some(LinkEvent::Message((), host)));

        drop(stream);
        assert_eq!(listener.event_timeout(WAIT), Some(LinkEvent::Unlinked(id)));
        assert!(listener.send(id, &Message::Bye).is_err());

    }

}
