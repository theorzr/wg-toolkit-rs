//! What happens in a proxy, given by its work, see [`Event`].

use std::net::SocketAddr;
use std::io;

use crate::net::packet::Packet;
use crate::net::bundle::Bundle;

use super::{PacketChannel, PacketDirection};


/// An event of the proxy app.
#[derive(Debug)]
pub enum Event {
    /// An IO error happened, maybe of a peer.
    IoError(IoErrorEvent),
    /// A packet came from an unknown peer.
    UnknownPeer(UnknownPeerEvent),
    /// A packet couldn't be decrypted.
    InvalidPacketEncryption(InvalidPacketEncryptionEvent),
    /// A bundle went through.
    Bundle(BundleEvent),
    /// The capture replayed ended.
    CaptureEnd(CaptureEndEvent),
}

/// Some IO error happened internally and optionally related to a peer.
#[derive(Debug)]
pub struct IoErrorEvent {
    /// The IO error.
    pub error: io::Error,
    /// The address of the peer related to it, if any.
    pub addr: Option<SocketAddr>,
}

/// A packet came from an unknown peer: it is forwarded if the peer is accepted with
/// [`App::accept_peer`] before the next poll, dropped otherwise.
///
/// [`App::accept_peer`]: super::App::accept_peer
#[derive(Debug)]
pub struct UnknownPeerEvent {
    /// The address of the peer.
    pub addr: SocketAddr,
    /// The key it logs in to the base app with, if its packet is such a login.
    pub login_key: Option<u32>,
}

/// The given peer has received or sent a packet with invalid encryption, and so it
/// cannot be handled by protocol to be made into a bundle.
#[derive(Debug)]
pub struct InvalidPacketEncryptionEvent {
    /// The address of the peer.
    pub addr: SocketAddr,
    /// The packet, as it was received.
    pub packet: Packet,
    /// Which way it goes.
    pub direction: PacketDirection,
}

/// A bundle of elements has been transferred to or from the given peer.
#[derive(Debug)]
pub struct BundleEvent {
    /// The address of the peer.
    pub addr: SocketAddr,
    /// The bundle.
    pub bundle: Bundle,
    /// Which way it goes.
    pub direction: PacketDirection,
    /// The channel it is on, if any.
    pub channel: Option<PacketChannel>,
}

/// The capture replayed ended, see [`App::replay`], truncated if it ends on an
/// incomplete record, see [`CaptureReader::truncated`].
///
/// [`App::replay`]: super::App::replay
/// [`CaptureReader::truncated`]: super::capture::CaptureReader::truncated
#[derive(Debug)]
pub struct CaptureEndEvent {
    /// Whether its last record is incomplete.
    pub truncated: bool,
}
