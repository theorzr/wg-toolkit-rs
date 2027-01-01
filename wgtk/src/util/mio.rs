//! How a source registers the sockets it opens once it is itself registered, see
//! [`DeferredRegistration`].

use std::io;

use mio::{Interest, Registry, Token};
use mio::event::Source;


/// What a [`Source`] keeps of its own registration, to register the sockets it opens later
/// with the same [`mio::Poll`], which only lends its registry while registering.
#[derive(Debug)]
pub struct DeferredRegistration {
    /// Where it is registered.
    registry: Registry,
    /// The token it is registered with.
    token: Token,
    /// What it is registered for.
    interests: Interest,
}

impl DeferredRegistration {

    /// The registration of a source there, with this token, for this.
    pub fn new(registry: &Registry, token: Token, interests: Interest) -> io::Result<Self> {
        Ok(Self {
            registry: registry.try_clone()?,
            token,
            interests,
        })
    }

    /// Register a socket of the source as it is. The socket is no longer once dropped.
    pub fn register(&self, socket: &mut impl Source) -> io::Result<()> {
        self.registry.register(socket, self.token, self.interests)
    }

    /// Same as [`Self::register`], told when more can be sent on it too.
    pub fn register_writing(&self, socket: &mut impl Source) -> io::Result<()> {
        self.registry.register(socket, self.token, self.interests | Interest::WRITABLE)
    }

}
