//! What happens in a login app, given by its work, see [`Event`].

use std::net::SocketAddr;
use std::time::Duration;
use std::io;

use crate::db::AccountRecord;

use super::element::LoginRequest;


/// An event that happened in the login app regarding the login process.
#[derive(Debug)]
pub enum Event {
    /// An IO error happened, maybe of a client.
    IoError(IoErrorEvent),
    /// A client pinged the app.
    Ping(PingEvent),
    /// A client asks to log in.
    Login(LoginEvent),
    /// A client answered its challenge.
    Challenge(ChallengeEvent),
    /// The account of a client is checked.
    AccountChecked(AccountCheckedEvent),
}

/// Some IO error happened internally and optionally related to a client.
#[derive(Debug)]
pub struct IoErrorEvent {
    /// The IO error.
    pub error: io::Error,
    /// An optional client address related to the error.
    pub addr: Option<SocketAddr>,
}

/// A client has pinged the login app.
#[derive(Debug)]
pub struct PingEvent {
    /// The address of the client that pinged the login app.
    pub addr: SocketAddr,
    /// Duration between reception of the ping packet to it being fully sent, this is
    /// the internal latency, not representing the real latency to the client.
    pub latency: Duration,
}

/// A client has made a request to login, this request can be answered with the app using:
/// - [`App::answer_login_success`]
/// - [`App::answer_login_error`]
/// - [`App::answer_login_challenge`]
///
/// [`App::answer_login_success`]: super::App::answer_login_success
/// [`App::answer_login_error`]: super::App::answer_login_error
/// [`App::answer_login_challenge`]: super::App::answer_login_challenge
#[derive(Debug)]
pub struct LoginEvent {
    /// The address of the client that request a login.
    pub addr: SocketAddr,
    /// The request received.
    pub request: LoginRequest,
}

/// A challenge has been answered by the client, this will usually followed by another
/// [`LoginEvent`] to request again.
#[derive(Debug)]
pub struct ChallengeEvent {
    /// The address of the client that request a login.
    pub addr: SocketAddr,
}

/// The account that a client logs in to is checked, see [`App::check_account`]. The client still
/// waits for its answer, [`App::hand_over`] or [`App::answer_login_error`].
///
/// [`App::check_account`]: super::App::check_account
/// [`App::hand_over`]: super::App::hand_over
/// [`App::answer_login_error`]: super::App::answer_login_error
#[derive(Debug)]
pub struct AccountCheckedEvent {
    /// The address of the client.
    pub addr: SocketAddr,
    /// Its account, or why it can't log in to it.
    pub account: Result<AccountRecord, AccountError>,
}

/// Why a client can't log in to an account.
#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    /// The account has another password.
    #[error("wrong password")]
    WrongPassword,
    /// The database failed, or the hashing of the password.
    #[error("{0}")]
    Failed(#[from] io::Error),
}
