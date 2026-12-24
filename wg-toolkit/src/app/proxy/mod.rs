//! A special proxy application that can be used to generically forward calls it receives
//! to another application while providing debugging capabilities to inspect the network
//! without being blocking by blowfish cipher.

pub mod capture;
mod event;

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::io::{self, BufReader, BufWriter};
use std::time::Duration;
use std::num::NonZero;
use std::sync::Arc;
use std::fs::File;

use tracing::{error, trace, trace_span, warn};
use mio::{Interest, Registry, Token};
use mio::event::Source;
use blowfish::Blowfish;

use crate::net::socket::{PacketSocket, decrypt_packet, encrypt_packet};
use crate::net::proto::{Channel, ChannelIndex, Protocol};
use crate::util::mio::DeferredRegistration;
use crate::net::bundle::{Bundle, NextElementReader};
use crate::net::element::SimpleElement;
use crate::net::packet::Packet;

use super::base::element::LoginKey;

use capture::{CaptureReader, CaptureWriter};

pub use event::{Event, IoErrorEvent, UnknownPeerEvent, InvalidPacketEncryptionEvent, BundleEvent, CaptureEndEvent};


/// The unspecified address used to let the socket allocate its own address.
pub(super) const UNSPECIFIED_ADDR: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));


/// The generic proxy application.
///
/// Polling it gives the events of the packets it forwards. A packet is held while its
/// events are being polled, and forwarded once they all are, at the next poll: in the
/// meantime [`Self::peer`] gives access to its peer, to change how it is forwarded.
///
/// Every packet it forwards can be recorded to a compressed capture (see
/// [`Self::set_capture`]), which [`Self::replay`] later gives the same events of.
#[derive(Debug)]
pub struct App {
    /// Inner state.
    inner: AppInner,
    /// Each peer connected and forwarded..
    peers: HashMap<SocketAddr, PeerInner>,
    /// Where every received packet is recorded, if enabled.
    capture: Option<CaptureWriter<BufWriter<File>>>,
    /// Where the packets come from.
    source: PacketSource,
    /// Events waiting to be polled.
    events: VecDeque<Event>,
    /// The packet whose events are being polled.
    held: Option<Held>,
    /// The packet of an unknown peer, see [`Event::UnknownPeer`].
    unknown: Option<(Packet, SocketAddr)>,
    /// When the packet last read from a replayed capture was recorded.
    replay_time: Option<Duration>,
    /// How it is registered to be woken, if it is, for its peers' sockets to be too.
    registration: Option<DeferredRegistration>,
}

/// Inner application structure to split from peer.
#[derive(Debug)]
struct AppInner {
    /// The main socket receiving peer packets, none when replaying a capture.
    socket: Option<PacketSocket>,
    /// Channel tracker for out packets.
    out_protocol: Protocol,
    /// Channel tracker for in packets.
    in_protocol: Protocol,
}

/// Where the packets of the app come from.
#[derive(Debug)]
enum PacketSource {
    /// The sockets, of the app and of each peer.
    Live,
    /// A capture being replayed.
    Capture(CaptureReader<BufReader<File>>),
    /// A capture replayed to its end.
    Ended,
}

/// A registered peer that can forward and receive packets from the real application.
#[derive(Debug)]
struct PeerInner {
    /// The socket represent this peer for the real application, none when replaying.
    socket: Option<PacketSocket>,
    /// The address to send packets to the peer when receiving from real application.
    addr: SocketAddr,
    /// Real address of the base server to communicate with.
    real_addr: SocketAddr,
    /// Encryption key for this peer.
    blowfish: Option<Arc<Blowfish>>,
}

/// What one of the app's sockets received.
#[derive(Debug)]
struct Received {
    /// The packet and where it is from, or why receiving it failed.
    res: io::Result<(Packet, SocketAddr)>,
    /// The peer whose socket it is, none for the main one.
    peer: Option<SocketAddr>,
}

/// A packet held while its events are being polled, and what to forward of it.
#[derive(Debug)]
struct Held {
    /// The peer it's from or to.
    addr: SocketAddr,
    direction: PacketDirection,
    /// The packet as received, encrypted if the peer is.
    cipher: Packet,
    /// The decrypted packet, for [`Peer::patch_raw`] to read from.
    plain: Packet,
    /// Forward the packet as received, see [`Peer::suppress_forward`].
    forward_raw: bool,
    /// Forward this modified packet instead, see [`Peer::patch_raw`].
    patch: Option<Packet>,
}

impl App {

    /// Start a proxy application on this bound socket, where its clients reach it.
    pub fn start(socket: PacketSocket) -> Self {
        Self::with_source(Some(socket), PacketSource::Live)
    }

    /// Replay a capture recorded by [`Self::set_capture`], offline, giving the same
    /// events in the same order as during the live session, with these differences:
    /// no [`Event::UnknownPeer`], peers are created as recorded; nothing is forwarded,
    /// so [`Peer::suppress_forward`] and [`Peer::patch_raw`] have no effect and
    /// [`Peer::send_bundle`] sends nothing; and packets are already decrypted, so peers
    /// have no blowfish key unless one is set. [`Event::CaptureEnd`] comes last.
    pub fn replay(capture: CaptureReader<BufReader<File>>) -> Self {
        Self::with_source(None, PacketSource::Capture(capture))
    }

    fn with_source(socket: Option<PacketSocket>, source: PacketSource) -> Self {
        Self {
            inner: AppInner {
                socket,
                out_protocol: Protocol::new_forwarding(),
                in_protocol: Protocol::new_forwarding(),
            },
            peers: HashMap::new(),
            capture: None,
            source,
            events: VecDeque::new(),
            held: None,
            unknown: None,
            replay_time: None,
            registration: None,
        }
    }

    /// When the packet whose events are being polled was recorded, since the start of
    /// the capture, when replaying one.
    pub fn replay_time(&self) -> Option<Duration> {
        self.replay_time
    }

    /// Get the address this app is bound to.
    pub fn addr(&self) -> io::Result<SocketAddr> {
        self.inner.socket.as_ref().expect("live proxy has a socket").addr()
    }

    /// Record every packet received from now on, in both directions, to the given
    /// capture. Packets are recorded decrypted, before their events, so the capture
    /// holds exactly what [`Self::replay`] needs to reproduce this session.
    pub fn set_capture(&mut self, capture: CaptureWriter<BufWriter<File>>) {
        self.capture = Some(capture);
    }

    /// Accept the unknown peer of an [`Event::UnknownPeer`], before the next poll.
    pub fn accept_peer(&mut self, addr: SocketAddr, config: PeerConfig) -> io::Result<()> {

        if !matches!(self.source, PacketSource::Live) {
            return Ok(());
        }

        let mut socket = PacketSocket::bind(UNSPECIFIED_ADDR)?;
        if let Some(registration) = &self.registration {
            registration.register(&mut socket)?;
        }

        self.peers.insert(addr, PeerInner {
            socket: Some(socket),
            addr,
            real_addr: config.real_addr,
            blowfish: config.blowfish,
        });

        Ok(())

    }

    /// The peer at this address, if any, to change how it and the packet held, if
    /// it's its, are forwarded.
    pub fn peer(&mut self, addr: SocketAddr) -> Option<Peer<'_>> {
        let peer = self.peers.get_mut(&addr)?;
        Some(Peer {
            app: &mut self.inner,
            peer,
            held: self.held.as_mut().filter(|held| held.addr == addr),
        })
    }

    /// The next event of this app, none once every packet received is read. To be called now and then anyway,
    /// for the capture to be flushed. Replaying a capture, it always gives one.
    ///
    /// It reads and sends on the app's sockets without ever blocking. It must be called until it
    /// gives none before waiting on the [`mio::Poll`] the app is registered with, which only
    /// tells of packets coming, not of those left unread.
    pub fn work(&mut self) -> Option<Event> {
        loop {

            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }

            // Every event of the held packet polled.
            if let Some(held) = self.held.take() {
                self.forward(held);
                continue;
            }

            // The unknown peer accepted, or not.
            if let Some((cipher_packet, addr)) = self.unknown.take() {
                if self.peers.contains_key(&addr) {
                    self.receive(cipher_packet, addr, PacketDirection::Out);
                }
                continue;
            }

            match &mut self.source {
                PacketSource::Live => {

                    let Some(received) = self.receive_packet() else {
                        self.flush_capture();
                        return None;
                    };

                    let (cipher_packet, addr) = match received.res {
                        Ok(ret) => ret,
                        Err(error) => return Some(Event::IoError(IoErrorEvent { error, addr: received.peer })),
                    };

                    match received.peer {
                        // The packet has been received from the real application and
                        // should be forwarded to the peer, if still existing.
                        Some(peer_addr) => {
                            if self.peers.contains_key(&peer_addr) {
                                self.receive(cipher_packet, peer_addr, PacketDirection::In);
                            }
                        }
                        // The packet has been received from the peer and should be
                        // forwarded to the real application, once accepted if unknown.
                        None => {
                            if self.peers.contains_key(&addr) {
                                self.receive(cipher_packet, addr, PacketDirection::Out);
                            } else {
                                let login_key = packet_login_key(cipher_packet.clone(), addr);
                                self.unknown = Some((cipher_packet, addr));
                                return Some(Event::UnknownPeer(UnknownPeerEvent { addr, login_key }));
                            }
                        }
                    }

                }
                PacketSource::Capture(capture) => {

                    let record = match capture.next() {
                        Some(Ok(record)) => record,
                        Some(Err(error)) => return Some(Event::IoError(IoErrorEvent { error, addr: None })),
                        None => {
                            let truncated = capture.truncated();
                            self.source = PacketSource::Ended;
                            return Some(Event::CaptureEnd(CaptureEndEvent { truncated }));
                        }
                    };

                    let peer = self.peers.entry(record.peer_addr).or_insert_with(|| PeerInner {
                        socket: None,
                        addr: record.peer_addr,
                        real_addr: record.real_addr,
                        blowfish: None,
                    });

                    // It may have been changed already, but the record is what was live.
                    peer.real_addr = record.real_addr;
                    self.replay_time = Some(record.time);

                    let packet = if record.undecryptable { Err(record.packet) } else { Ok(record.packet) };
                    self.handle(record.peer_addr, packet.clone().unwrap_or_else(|p| p), packet, record.direction);

                }
                PacketSource::Ended => {
                    return Some(Event::CaptureEnd(CaptureEndEvent { truncated: false }));
                }
            }

        }
    }

    /// Receive a packet from any of the app's sockets, none once they have none left.
    fn receive_packet(&self) -> Option<Received> {

        let main = self.inner.socket.iter()
            .map(|socket| (None, socket));
        let peers = self.peers.iter()
            .filter_map(|(&addr, peer)| Some((Some(addr), peer.socket.as_ref()?)));

        main.chain(peers)
            .find_map(|(peer, socket)| match socket.recv_without_encryption() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => None,
                res => Some(Received { res, peer }),
            })

    }

    /// A packet received live from or to this peer.
    fn receive(&mut self, cipher_packet: Packet, addr: SocketAddr, direction: PacketDirection) {

        let peer = self.peers.get(&addr).expect("receiving for a known peer");

        // Now decrypt packet if the peer has symmetric encryption, otherwise use as-is.
        // A packet that fails to decrypt is still forwarded as received.
        let packet = match peer.blowfish.as_deref() {
            Some(blowfish) => decrypt_packet(cipher_packet.clone(), blowfish),
            None => Ok(cipher_packet.clone()),
        };

        // A capture that fails to be written is dropped: like decoding, capturing must
        // never get in the way of forwarding.
        if let Some(capture) = &mut self.capture {
            let (packet, undecryptable) = match &packet {
                Ok(packet) => (packet, false),
                Err(packet) => (packet, true),
            };
            if let Err(e) = capture.write(direction, peer.addr, peer.real_addr, packet, undecryptable) {
                error!("Packet capture stopped, failed to write it: {e}");
                self.capture = None;
            }
        }

        self.handle(addr, cipher_packet, packet, direction);

    }

    /// Hold a received packet, giving the events of its bundles: the decrypted packet
    /// goes through the protocol and each bundle it completes is an event, or, if it
    /// could not be decrypted, the packet as received is an event.
    fn handle(&mut self,
        addr: SocketAddr,
        cipher_packet: Packet,
        packet: Result<Packet, Packet>,
        direction: PacketDirection,
    ) {

        let plain = match &packet {
            Ok(packet) => packet.clone(),
            Err(packet) => packet.clone(),
        };

        self.held = Some(Held {
            addr,
            direction,
            cipher: cipher_packet,
            plain,
            forward_raw: true,
            patch: None,
        });

        let packet = match packet {
            Ok(packet) => packet,
            Err(packet) => {
                self.events.push_back(Event::InvalidPacketEncryption(InvalidPacketEncryptionEvent {
                    addr,
                    packet,
                    direction,
                }));
                return;
            }
        };

        let peer = self.peers.get(&addr).expect("handling for a known peer");
        let app = &mut self.inner;

        let (
            accept_protocol,
            accept_protocol_span,
            accept_out_protocol,
            accept_out_protocol_span,
        ) = match direction {
            PacketDirection::Out => (
                &mut app.out_protocol, trace_span!("out"),
                &mut app.in_protocol, trace_span!("in"),
            ),
            PacketDirection::In => (
                &mut app.in_protocol, trace_span!("in"),
                &mut app.out_protocol, trace_span!("out"),
            ),
        };

        {
            let _span = accept_protocol_span.enter();
            trace!(real_addr = %peer.real_addr, "{:width$?}", packet, width = 0);
        }

        let accept_out_ok = {
            let _span = accept_out_protocol_span.enter();
            accept_out_protocol.accept_out(&packet, peer.addr)
        };

        if !accept_out_ok {
            return;
        }

        let _span = accept_protocol_span.enter();

        let (bundles, channel) = match accept_protocol.accept(packet, peer.addr) {
            Ok(mut channel) => {
                let packet_channel = channel.is_on().then(|| PacketChannel {
                    index: channel.index(),
                });
                (channel.pop_bundles(), packet_channel)
            }
            Err(_) => return,
        };

        for bundle in bundles {
            self.events.push_back(Event::Bundle(BundleEvent {
                addr,
                bundle,
                direction,
                channel: channel.clone(),
            }));
        }

    }

    /// Forward the held packet whose events were all polled.
    fn forward(&mut self, held: Held) {

        // Nothing is forwarded when replaying.
        let Some(peer) = self.peers.get(&held.addr) else { return };
        let (Some(socket), Some(peer_socket)) = (&self.inner.socket, &peer.socket) else { return };

        let to_send = match held.patch {
            Some(patched) => match peer.blowfish.as_deref() {
                Some(blowfish) => encrypt_packet(patched, blowfish),
                None => patched,
            },
            None if held.forward_raw => held.cipher,
            None => return,
        };

        let res = match held.direction {
            PacketDirection::Out => peer_socket.send_without_encryption(&to_send, peer.real_addr),
            PacketDirection::In => socket.send_without_encryption(&to_send, peer.addr),
        };

        match res {
            Ok(_len) => {}
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {
                // When forwarding to a local peer, this means that the local client no
                // longer has a listening socket to send to! Ignore this peer.
                trace!("Dropped peer due to connection reset: {}", held.addr);
                self.peers.remove(&held.addr);
            }
            // A `real_addr` that the OS rejects outright (e.g. port 0, from an address
            // patched in off a desynced upstream element) does not resolve by dropping
            // the peer's socket either, and the peer is unsalvageable: drop just this
            // peer and keep serving everyone else.
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
                warn!("Dropped peer due to an invalid destination address ({:?}): {}", match held.direction {
                    PacketDirection::Out => peer.real_addr,
                    PacketDirection::In => peer.addr,
                }, held.addr);
                self.peers.remove(&held.addr);
            }
            Err(error) => {
                self.events.push_back(Event::IoError(IoErrorEvent { error, addr: Some(held.addr) }));
            }
        }

    }

    /// Its sockets, its peers' included, none when replaying.
    fn sockets_mut(&mut self) -> impl Iterator<Item = &mut PacketSocket> {
        self.inner.socket.iter_mut()
            .chain(self.peers.values_mut().filter_map(|peer| peer.socket.as_mut()))
    }

    /// Make the capture's tail readable, since it is otherwise only flushed as packets
    /// arrive: done once they are all read, if due.
    fn flush_capture(&mut self) {
        if let Some(Err(e)) = self.capture.as_mut().map(CaptureWriter::flush_due) {
            error!("Packet capture stopped, failed to write it: {e}");
            self.capture = None;
        }
    }

}

impl Source for App {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        for socket in self.sockets_mut() {
            socket.register(registry, token, interests)?;
        }
        self.registration = Some(DeferredRegistration::new(registry, token, interests)?);
        Ok(())
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        for socket in self.sockets_mut() {
            socket.reregister(registry, token, interests)?;
        }
        self.registration = Some(DeferredRegistration::new(registry, token, interests)?);
        Ok(())
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.registration = None;
        for socket in self.sockets_mut() {
            socket.deregister(registry)?;
        }
        Ok(())
    }

}


/// The configuration of an accepted peer, see [`App::accept_peer`].
#[derive(Debug)]
pub struct PeerConfig {
    /// The real server address to forward the packets to after being received by proxy.
    pub real_addr: SocketAddr, 
    /// If this peer should use symmetric blowfish encryption for its packets, this will
    /// be used to intercept and read the clear packets before building the bundles.
    pub blowfish: Option<Arc<Blowfish>>,
}

/// A reference to an internal peer that allows its owner to enable or disable the
/// encryption, modify the real address and send bundles, and to change how the packet
/// held is forwarded, if it's its.
#[derive(Debug)]
pub struct Peer<'a> {
    app: &'a mut AppInner,
    peer: &'a mut PeerInner,
    /// The packet held, if it's this peer's.
    held: Option<&'a mut Held>,
}

impl<'a> Peer<'a> {

    /// Get the address of this peer.
    #[inline]
    pub fn addr(&self) -> SocketAddr {
        self.peer.addr
    }

    /// Get the real address this peer is currently being forwarded to and from.
    #[inline]
    pub fn real_addr(&self) -> SocketAddr {
        self.peer.real_addr
    }

    /// Set the real address this peer will be forwarded to and from.
    #[inline]
    pub fn set_real_addr(&mut self, real_addr: SocketAddr) {
        self.peer.real_addr = real_addr;
    }

    /// Prevent the raw packet currently being processed from being forwarded verbatim
    /// to its destination once handling of it completes. Use this when substituting a
    /// packet of your own instead (e.g. rewriting an in-flight SwitchBaseApp so the
    /// client stays pointed at the proxy instead of the real address it names).
    #[inline]
    pub fn suppress_forward(&mut self) {
        if let Some(held) = self.held.as_deref_mut() {
            held.forward_raw = false;
        }
    }

    /// Replace the first occurrence of `find` with `replace` (which must be the same
    /// length) within the packet currently being processed, and arrange for this
    /// modified copy — re-encrypted if this peer uses encryption — to be forwarded in
    /// place of the original, keeping the original framing (prefix, flags, sequence
    /// number, channel) completely untouched.
    ///
    /// Useful when a message needs to be forwarded as-is from the real application's
    /// point of view (so it gets acknowledged normally, retransmitted normally, etc.)
    /// but a specific field within it (e.g. an embedded address) needs to be rewritten
    /// before the local peer sees it.
    ///
    /// Returns `false` (leaving any previous patch untouched) if `find` could not be
    /// located in the packet's content, or if no packet of this peer is held.
    pub fn patch_raw(&mut self, find: &[u8], replace: &[u8]) -> bool {

        assert_eq!(find.len(), replace.len(), "patch_raw: find and replace must have the same length");

        let Some(held) = self.held.as_deref_mut() else {
            return false;
        };

        let mut patched = held.plain.clone();
        let slice = patched.slice_mut();

        if let Some(pos) = slice.windows(find.len().max(1)).position(|w| w == find) {
            slice[pos..pos + find.len()].copy_from_slice(replace);
            held.patch = Some(patched);
            true
        } else {
            false
        }

    }

    /// Get the currently configured blowfish encryption key for this peer, none if no
    /// encryption is currently used.
    #[inline]
    pub fn blowfish(&self) -> Option<&Blowfish> {
        self.peer.blowfish.as_deref()
    }

    /// Get the currently configured blowfish encryption key for this peer as a cloned
    /// `Arc`, none if no encryption is currently used. Useful to carry the key forward
    /// for a peer that isn't registered yet (e.g. pre-registering an expected future
    /// reconnection from the same logical session under a new local port/address).
    #[inline]
    pub fn blowfish_arc(&self) -> Option<Arc<Blowfish>> {
        self.peer.blowfish.clone()
    }

    /// Set the blowfish encryption key to be used for this peer, none if encryption
    /// should be disabled.
    #[inline]
    pub fn set_blowfish(&mut self, blowfish: Option<Arc<Blowfish>>) {
        self.peer.blowfish = blowfish;
    }

    /// Get the protocol off-channel.
    pub fn off_channel(&mut self, direction: PacketDirection) -> Channel<'_> {
        match direction {
            PacketDirection::Out => self.app.out_protocol.off_channel(self.peer.addr),
            PacketDirection::In => self.app.in_protocol.off_channel(self.peer.addr),
        }
    }

    /// Get the protocol channel.
    pub fn channel(&mut self, direction: PacketDirection, index: Option<NonZero<u32>>) -> Channel<'_> {
        match direction {
            PacketDirection::Out => self.app.out_protocol.channel(self.peer.addr, index),
            PacketDirection::In => self.app.in_protocol.channel(self.peer.addr, index),
        }
    }

    /// Immediately send a bundle to the given direction, without ever blocking, see
    /// [`PacketSocket::send_without_encryption`].
    ///
    /// Nothing is sent when replaying a capture, and this returns 0.
    pub fn send_bundle(&self, direction: PacketDirection, bundle: &Bundle) -> io::Result<usize> {

        let (socket, addr) = match direction {
            PacketDirection::Out => (&self.peer.socket, self.peer.real_addr),
            PacketDirection::In => (&self.app.socket, self.peer.addr),
        };

        let Some(socket) = socket else {
            return Ok(0);
        };

        if let Some(blowfish) = self.peer.blowfish.as_deref() {
            socket.send_bundle_with_encryption(bundle, addr, blowfish)
        } else {
            socket.send_bundle_without_encryption(bundle, addr)
        }

    }

}

/// Represent the forwarding direction of a packet or bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketDirection {
    /// From the peer to the real application.
    Out,
    /// From the real application to the peer.
    In,
}

/// Represent the optional channel used by a packet.
#[derive(Debug, Clone)]
pub struct PacketChannel {
    /// If the channel is indexed, this represent the index and the version of it.
    pub index: Option<ChannelIndex>,
}

/// The key with which a client logs in to its base app in this packet from an unknown peer, if it
/// does: not encrypted, it is the first one of a client.
fn packet_login_key(packet: Packet, addr: SocketAddr) -> Option<u32> {
    let mut protocol = Protocol::new();
    let bundle = protocol.accept(packet, addr).ok()?.next_bundle()?;
    match bundle.element_reader().next()? {
        NextElementReader::Element(element) if element.id() == LoginKey::ID => {
            element.read_simple::<LoginKey>().ok().map(|login| login.element.login_key)
        }
        _ => None,
    }
}


#[cfg(test)]
mod tests {

    use std::time::Instant;

    use mio::{Events, Poll};

    use super::*;

    /// How long a test waits for a packet, on the loopback.
    const SETTLE: Duration = Duration::from_secs(5);

    /// The next event of the app but the bundles forwarded, waited for no longer than
    /// [`SETTLE`], unless this socket receives a packet before, from there.
    fn settle(poll: &mut Poll, app: &mut App, socket: &PacketSocket) -> Result<Event, SocketAddr> {

        let deadline = Instant::now() + SETTLE;
        while Instant::now() < deadline {
            match app.work() {
                Some(Event::Bundle(_)) => continue,
                Some(event) => return Ok(event),
                None => {}
            }
            if let Ok((_, addr)) = socket.recv() {
                return Err(addr);
            }
            poll.poll(&mut Events::with_capacity(8), Some(Duration::from_millis(10))).unwrap();
        }

        panic!("nothing received")

    }

    /// Packets are forwarded both ways, the socket of a peer accepted once the app is
    /// registered waking its loop too.
    #[test]
    fn forward() {

        let localhost = "127.0.0.1:0";
        let client = PacketSocket::bind(localhost).unwrap();
        let real = PacketSocket::bind(localhost).unwrap();
        let client_addr = client.addr().unwrap();

        let mut poll = Poll::new().unwrap();
        let mut app = App::start(PacketSocket::bind(localhost).unwrap());
        poll.registry().register(&mut app, Token(0), Interest::READABLE).unwrap();

        let mut packet = Packet::new();
        packet.grow(16).fill(1);
        client.send(&packet, app.addr().unwrap()).unwrap();

        match settle(&mut poll, &mut app, &real) {
            Ok(Event::UnknownPeer(unknown)) => assert_eq!((unknown.addr, unknown.login_key), (client_addr, None)),
            other => panic!("not an unknown peer: {other:?}"),
        }
        app.accept_peer(client_addr, PeerConfig { real_addr: real.addr().unwrap(), blowfish: None }).unwrap();
        let peer_addr = settle(&mut poll, &mut app, &real).unwrap_err();

        // Nothing is left but the real app's answer, which ends the wait.
        assert!(app.work().is_none());
        poll.poll(&mut Events::with_capacity(8), Some(Duration::ZERO)).unwrap();
        let peer_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, peer_addr.port()));
        real.send(&packet, peer_addr).unwrap();
        let start = Instant::now();
        poll.poll(&mut Events::with_capacity(8), Some(SETTLE)).unwrap();
        assert!(start.elapsed() < SETTLE / 2);
        assert_eq!(settle(&mut poll, &mut app, &client).unwrap_err(), app.addr().unwrap());

    }

    /// The key an unknown peer logs in with is read from its packet.
    #[test]
    fn login_key() {

        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 1));
        let mut bundle = Bundle::new();
        bundle.element_writer().write_simple_request(LoginKey { login_key: 42, attempt_num: 0, unk: 0 }, 1).unwrap();
        Protocol::new().off_channel(addr).prepare(&mut bundle, false);

        let packet = bundle.iter().next().unwrap().clone();
        assert_eq!(packet_login_key(packet, addr), Some(42));

    }

}
