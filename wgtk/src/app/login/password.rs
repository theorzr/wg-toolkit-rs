//! The hashing of the passwords, on a thread of its own: it is slow on purpose, and the app
//! answers others meanwhile. See [`PasswordHasher`].

use std::{fmt, io, thread};
use std::net::SocketAddr;
use std::sync::mpsc;

use argon2::password_hash::{self, PasswordHash, PasswordHasher as _, PasswordVerifier, SaltString};
use rand::seq::SliceRandom;
use zeroize::Zeroizing;
use rand::rngs::OsRng;
use argon2::Argon2;
use tracing::warn;
use mio::Waker;


/// The characters of a random password: no two that look alike, to be read or told without a mistake.
/// Our choice.
const RANDOM_CHARACTERS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
/// How many characters a random password has, enough not to be guessed. Our choice.
const RANDOM_LENGTH: usize = 12;


/// A password, kept out of the logs, and wiped from the memory once dropped. What it was read from, a packet say,
/// isn't.
#[derive(Clone, Default)]
pub struct Password(Zeroizing<String>);

/// The thread hashing the passwords, which stops once this is dropped.
#[derive(Debug)]
pub struct PasswordHasher {
    /// What it is asked, in order.
    requests: mpsc::Sender<PasswordRequest>,
    /// What it answers, in the same order.
    answers: mpsc::Receiver<PasswordAnswer>,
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

impl Password {

    /// The password that this text is.
    pub fn new(password: String) -> Self {
        Self(Zeroizing::new(password))
    }

    /// A random one, to be given to a player.
    pub fn random() -> Self {
        Self::new((0..RANDOM_LENGTH)
            .filter_map(|_| RANDOM_CHARACTERS.choose(&mut OsRng))
            .map(|&character| char::from(character))
            .collect())
    }

    /// Its text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Its hash, with its salt and how it was made, in PHC format. It is slow on purpose.
    pub fn hash(&self) -> io::Result<String> {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default().hash_password(self.0.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(hash_error)
    }

    /// Whether it is that of this hash. It is as slow as [`Self::hash`].
    pub fn is_of(&self, hash: &str) -> io::Result<bool> {
        let hash = PasswordHash::new(hash).map_err(hash_error)?;
        match Argon2::default().verify_password(self.0.as_bytes(), &hash) {
            Ok(()) => Ok(true),
            Err(password_hash::Error::Password) => Ok(false),
            Err(e) => Err(hash_error(e)),
        }
    }

}

impl PasswordHasher {

    /// Start the thread, waking the app after each answer.
    pub fn start(waker: Waker) -> io::Result<Self> {

        let (requests, requests_receiver) = mpsc::channel();
        let (answers_sender, answers) = mpsc::channel();
        thread::Builder::new()
            .name("password-hasher".to_string())
            .spawn(move || Self::run(requests_receiver, answers_sender, waker))?;

        Ok(Self { requests, answers })

    }

    /// Answer every request until the app is dropped, waking it after each.
    fn run(requests: mpsc::Receiver<PasswordRequest>, answers: mpsc::Sender<PasswordAnswer>, waker: Waker) {
        for request in requests {

            let outcome = request.outcome();
            if answers.send(PasswordAnswer { addr: request.addr, outcome }).is_err() {
                return;
            }

            if let Err(e) = waker.wake() {
                warn!("Failed to wake the login app for a password: {e}");
            }

        }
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
    fn outcome(&self) -> io::Result<PasswordOutcome> {
        match &self.hash {
            None => self.password.hash().map(PasswordOutcome::Hashed),
            Some(hash) => self.password.is_of(hash).map(|right| if right { PasswordOutcome::Right } else { PasswordOutcome::Wrong }),
        }
    }

}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password")
    }
}

/// The error of a password that can't be hashed or checked.
fn hash_error(e: password_hash::Error) -> io::Error {
    io::Error::other(format!("failed to hash a password: {e}"))
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A random password is the only one of its hash.
    #[test]
    fn random_passwords() {

        let password = Password::random();
        let other = Password::random();
        assert_eq!(password.0.len(), RANDOM_LENGTH);
        assert_ne!(password.0, other.0);

        let hash = password.hash().unwrap();
        assert!(password.is_of(&hash).unwrap());
        assert!(!other.is_of(&hash).unwrap());
        assert!(password.is_of("hash").is_err());

    }

}
