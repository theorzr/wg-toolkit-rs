//! The hashing of the passwords, on a thread of its own: it is slow on purpose, and the app
//! answers others meanwhile. See [`PasswordHasher`].

use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::{fmt, io, thread};
use std::net::SocketAddr;

use argon2::password_hash::{self, PasswordHash, PasswordHasher as _, PasswordVerifier, SaltString};
use rand::rngs::OsRng;
use argon2::Argon2;
use tracing::warn;
use mio::Waker;


/// A password, kept out of the logs.
#[derive(Clone)]
pub struct Password(pub String);

/// The thread hashing the passwords, which stops once this is dropped.
#[derive(Debug)]
pub struct PasswordHasher {
    /// What it is asked, in order.
    requests: mpsc::Sender<PasswordRequest>,
    /// What it answers, in the same order.
    answers: mpsc::Receiver<PasswordAnswer>,
    /// What it wakes after each answer, once the app is on a poll.
    waker: Arc<Mutex<Option<Waker>>>,
}

/// A password to hash, or to check.
#[derive(Debug)]
struct PasswordRequest {
    /// Where the client giving it is.
    addr: SocketAddr,
    /// The password.
    password: Password,
    /// The hash it is to be checked against, none to have its hash.
    hash: Option<String>,
}

/// The answer to a request.
#[derive(Debug)]
pub struct PasswordAnswer {
    /// Where the client giving the password is.
    pub addr: SocketAddr,
    /// What came out of it.
    pub outcome: io::Result<PasswordOutcome>,
}

/// What came out of hashing a password.
#[derive(Debug, PartialEq, Eq)]
pub enum PasswordOutcome {
    /// Its hash, with its salt and how it was made, in PHC format.
    Hashed(String),
    /// It is that of the hash.
    Right,
    /// It isn't that of the hash.
    Wrong,
}

impl PasswordHasher {

    /// Start the thread.
    pub fn start() -> io::Result<Self> {

        let (requests, requests_receiver) = mpsc::channel();
        let (answers_sender, answers) = mpsc::channel();
        let waker = Arc::new(Mutex::new(None));

        let thread_waker = Arc::clone(&waker);
        thread::Builder::new()
            .name("password-hasher".to_string())
            .spawn(move || Self::run(requests_receiver, answers_sender, thread_waker))?;

        Ok(Self { requests, answers, waker })

    }

    /// Answer every request until the app is dropped, waking it after each.
    fn run(requests: mpsc::Receiver<PasswordRequest>, answers: mpsc::Sender<PasswordAnswer>, waker: Arc<Mutex<Option<Waker>>>) {
        for request in requests {

            let outcome = request.outcome()
                .map_err(|e| io::Error::other(format!("failed to hash a password: {e}")));
            if answers.send(PasswordAnswer { addr: request.addr, outcome }).is_err() {
                return;
            }

            let waker = waker.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(Err(e)) = waker.as_ref().map(Waker::wake) {
                warn!("Failed to wake the login app for a password: {e}");
            }

        }
    }

    /// Wake this after each answer from now on, or nothing.
    pub fn set_waker(&self, waker: Option<Waker>) {
        *self.waker.lock().unwrap_or_else(PoisonError::into_inner) = waker;
    }

    /// Ask to check a password that a client gives against this hash, or to hash it without one,
    /// see [`Self::answer`].
    pub fn ask(&self, addr: SocketAddr, password: Password, hash: Option<String>) -> io::Result<()> {
        self.requests.send(PasswordRequest { addr, password, hash })
            .map_err(|_| io::Error::other("the thread hashing the passwords stopped"))
    }

    /// The next answer, if there is one yet, without blocking.
    pub fn answer(&self) -> Option<PasswordAnswer> {
        self.answers.try_recv().ok()
    }

}

impl PasswordRequest {

    /// Do what it asks.
    fn outcome(&self) -> password_hash::Result<PasswordOutcome> {

        let password = self.password.0.as_bytes();
        let Some(hash) = &self.hash else {
            let salt = SaltString::generate(&mut OsRng);
            let hash = Argon2::default().hash_password(password, &salt)?;
            return Ok(PasswordOutcome::Hashed(hash.to_string()));
        };

        match Argon2::default().verify_password(password, &PasswordHash::new(hash)?) {
            Ok(()) => Ok(PasswordOutcome::Right),
            Err(password_hash::Error::Password) => Ok(PasswordOutcome::Wrong),
            Err(e) => Err(e),
        }

    }

}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password")
    }
}
