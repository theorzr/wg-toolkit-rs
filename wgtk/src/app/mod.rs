//! The applications of a server, each on its own socket, and what they share.
//!
//! A client logs in to the login app, which hands it over to a base app through their database. It
//! then stays with a base app, all it plays being entities there, and may be moved to another one:
//!
//! ```text
//!   client ── login request ──▶ login ── its login key ──▶ db ◀── entities, clients ── base, base…
//!     │                                                                                  ▲
//!     └────────────────── login key, then its calls and what it is told ─────────────────┘
//! ```
//!
//! The applications:
//!
//! ```text
//!   login        checks who a client is, and sends it to a base app
//!   base         holds the entities of a program, and calls them for their clients
//!   login_proxy  forwards the logins to another login app, to see them
//!   proxy        forwards all between clients and another base app, to see it
//! ```
//!
//! The elements of the protocol between them:
//!
//! ```text
//!   client       what a client is told
//!   cell         what the cell app is sent: ours is a part of the base app
//! ```
//!
//! What they are made of:
//!
//! ```text
//!   db           what the login and base apps share: accounts, bases, entities, clients
//!   entity       an entity's methods and properties, typed, and the references to entities
//!   dispatch     the same as a loaded script has them, by the ids that the protocol uses
//!   nrl          a client's side of the tree replicating the components of entities
//!   math         packed positions and directions
//!   bit          the bits these are packed in
//!   outbox       what waits to be sent to each client
//!   slot         values known by keys that outlive them safely
//! ```

pub mod login;
pub mod base;
pub mod login_proxy;
pub mod proxy;

pub mod client;
pub mod cell;

pub mod db;
pub mod entity;
pub mod dispatch;
pub mod nrl;
pub mod math;
mod bit;
mod outbox;
pub mod slot;

use std::fmt;
use std::io;


/// An error of invalid data, saying this.
fn io_invalid_data(message: fmt::Arguments<'_>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}
