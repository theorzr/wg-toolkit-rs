//! What happens in a login proxy, given by its work, see [`Event`].

use std::net::{SocketAddr, SocketAddrV4};
use std::time::Duration;
use std::io;

use super::element::LoginError;


/// An event of the login proxy.
#[derive(Debug)]
pub enum Event {
    /// An IO error happened, maybe of a peer.
    IoError(IoErrorEvent),
    /// A peer was answered its ping.
    Ping(PingEvent),
    /// A peer logged into the real login app.
    LoginSuccess(LoginSuccessEvent),
    /// A peer was refused by the real login app.
    LoginError(LoginErrorEvent),
}

/// Some IO error happened internally and optionally related to a peer.
#[derive(Debug)]
pub struct IoErrorEvent {
    /// The IO error.
    pub error: io::Error,
    /// The address of the peer related to it, if any.
    pub addr: Option<SocketAddr>,
}

/// A peer was answered its ping, after this latency from the real login app.
#[derive(Debug)]
pub struct PingEvent {
    /// The address of the peer.
    pub addr: SocketAddr,
    /// How long the real login app took to answer.
    pub latency: Duration,
}

/// A peer successfully logged into the real login app, with everything intercepted.
///
/// The blowfish key is negotiated and must be used on the base app that this peer is
/// expected to connect to, whose address is also given. The first element sent to the
/// base app is not encrypted with the blowfish key and contains the login key. The
/// server message is usually a JSON string.
///
/// The peer is answered once the app is given the base app address to return to it,
/// with [`App::answer_login_success`]: this can be a proxy base app that will forward
/// to the real one.
///
/// [`App::answer_login_success`]: super::App::answer_login_success
#[derive(Debug)]
pub struct LoginSuccessEvent {
    /// The address of the peer.
    pub addr: SocketAddr,
    /// The key encrypting what it exchanges with the base app.
    pub blowfish_key: Vec<u8>,
    /// The real base app it is sent to.
    pub base_app: SocketAddrV4,
    /// The key it logs into the base app with.
    pub login_key: u32,
    /// The message of the real login app, usually JSON.
    pub server_message: String,
}

/// A peer failed to log into the real login app.
#[derive(Debug)]
pub struct LoginErrorEvent {
    /// The address of the peer.
    pub addr: SocketAddr,
    /// Why it was refused.
    pub error: LoginError,
    /// What the real login app says of it.
    pub data: String,
}
