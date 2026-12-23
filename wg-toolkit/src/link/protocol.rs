//! The protocol of the links: what an app and a hub send each other, see [`Message`]. Our
//! own, not BigWorld's.
//!
//! Over TCP, a frame is its body's length (`u32`) then its body, a message id (`u8`) and
//! the message's fields. Both sides open a link with `Hello`, closing it if of
//! another [`VERSION`], and leave it with `Bye`.
//!
//! | Id | Message         | Direction | Fields                     | Meaning                             |
//! |----|-----------------|-----------|----------------------------|-------------------------------------|
//! | 0  | `Hello`         | both      | version, role, bind, pid   | opens a link                        |
//! | 1  | `Bye`           | to hub    |                            | unregisters a base app              |
//! | 1  | `Bye`           | to app    |                            | exit                                |
//! | 2  | `Status`        | to hub    | players, load              | its load, registering a base app    |
//! | 3  | `ClientHost`    | to app    | request id, client         | host this client                    |
//! | 4  | `ClientHosted`  | to hub    | request id, base app       | hosted there, or refused            |
//! | 5  | `ClientPlace`   | to hub    | request id, client, global | have a base app host it             |
//! | 6  | `ClientPlaced`  | to app    | request id, base app       | placed there, or nowhere            |
//! | 7  | `ClientCall`    | both      | account id, data           | for the base app hosting the client |
//! | 8  | `ClientGone`    | to hub    | account id                 | no longer hosts this client         |
//! | 9  | `GlobalHost`    | to app    | request id, name, state    | host this global                    |
//! | 10 | `GlobalHosted`  | to hub    | request id, hosted         | hosted it, or refused               |
//! | 11 | `GlobalCall`    | both      | name, data                 | for the base app hosting the global |
//! | 12 | `GlobalDropped` | to hub    | name                       | no longer hosts this global         |
//! | 13 | `GlobalPlace`   | to hub    | request id, name, state    | have a base app host this global    |
//! | 14 | `GlobalPlaced`  | to app    | request id, placed         | hosted somewhere, or nowhere        |
//! | 15 | `Snapshot`      | to hub    |                            | asks what the hub knows             |
//! | 16 | `Snapshoted`    | to app    | snapshot                   | what the hub knows                  |
//! | 17 | `ClientHere`    | to hub    | account id                 | hosts this client                   |
//! | 18 | `GlobalHere`    | to hub    | name                       | hosts this global                   |
//!
//! A reply gives its request's id back, ids being local to a link and to the side asking.
//! A base app's address is the one its clients are told, none for a refusal. A link
//! closing is an implicit `Bye`, a base app killed included.

use std::net::{SocketAddr, SocketAddrV4};
use std::io::{self, Read};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::util::io::{WgReadExt, WgWriteExt};

use super::snapshot::HubSnapshot;


/// The version of the protocol, links of other versions are refused.
pub const VERSION: u8 = 5;
/// What stands for the role of a hub, which has none, in its `Hello`.
const NO_ROLE: u8 = 255;

/// What an app of a cluster is, as it introduces itself to its hubs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum Role {
    /// An observer, only asking the hub what it knows.
    Observer = 0,
    /// A login app, logging clients in.
    Login = 1,
    /// A base app, hosting clients and globals.
    Base = 2,
    /// A base proxy, forwarding clients to their real base app.
    BaseProxy = 3,
}

impl Role {

    /// Whether it hosts clients and globals, registering with the hub.
    pub fn hosts_clients(self) -> bool {
        matches!(self, Self::Base | Self::BaseProxy)
    }

    /// The role of this wire value, if any.
    fn from_wire(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Observer),
            1 => Some(Self::Login),
            2 => Some(Self::Base),
            3 => Some(Self::BaseProxy),
            _ => None,
        }
    }

}

/// The error of data that isn't of the protocol.
fn invalid_data(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// A client, as it goes from an app to the base app that will host it: what that one needs
/// to know of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientState {
    /// The key it logs in to its base app with: the one its login app gave it, or its
    /// session key once switched to another base app.
    pub login_key: u32,
    /// Where it is, whose IP its base app login must come from.
    pub addr: SocketAddr,
    /// The key its channel is encrypted with.
    pub blowfish_key: Vec<u8>,
    /// The player's name, which it logged in with, empty for a proxy.
    pub name: String,
    /// The id of the player's account, which the login app gives each name, 0 for a
    /// proxy.
    pub account_id: u64,
    /// The real base app a base proxy should forward the client to.
    pub real_base_app: Option<SocketAddrV4>,
    /// What its base app hands over of it to the next, the apps' own, empty for a client
    /// logging in.
    pub app_state: Vec<u8>,
}

/// A message on a link, see the module's documentation.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// Introduces each side of a link to the other, first on it, of the protocol's
    /// [`VERSION`].
    Hello {
        /// What the app is, none for a hub.
        role: Option<Role>,
        /// Where the app is bound, none for an observer or a hub.
        bind: Option<SocketAddrV4>,
        /// The id of its process, by which what started it recognizes it.
        process_id: u32,
    },
    /// Its sender leaves the link: from a base app, it unregisters, taking no more
    /// clients, its link kept for those it has until it exits; to one, it should exit.
    Bye,
    /// How busy an app is, which any may tell. A base app must, to be registered with the
    /// first one, once ready for clients.
    Status {
        /// Its number of players, those logging in for a login app.
        players: u32,
        /// How busy it is: the time its work took, compared to the time it should have
        /// taken at most. It is 0 when the app only waits, and above 1 when it is late.
        load: f32,
    },
    /// A request to a base app to host a client.
    ClientHost {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The client to host.
        client: ClientState,
    },
    /// The reply to a `ClientHost`.
    ClientHosted {
        /// The id of the request it answers.
        request_id: u32,
        /// The address of the base app hosting the client, as the client is told it, none
        /// if it doesn't.
        base_app: Option<SocketAddrV4>,
    },
    /// A request of an app to the hub, to have a base app host a
    /// client: the least loaded, itself included, or the one hosting a global.
    ClientPlace {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The client to place, logging in with its session key.
        client: ClientState,
        /// The name of the global whose base app should host it, a battle's say, none
        /// for the least loaded.
        global: Option<String>,
    },
    /// The reply to a `ClientPlace`.
    ClientPlaced {
        /// The id of the request it answers.
        request_id: u32,
        /// The address of the base app hosting the client, as the client is told it, none
        /// if none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call for the base app hosting a client, routed by the hub.
    ClientCall {
        /// The id of the client's account, as its `ClientHost` gives it.
        account_id: u64,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// A base app no longer hosting a client, which left it.
    ClientGone {
        /// The id of the client's account, as its `ClientHost` gives it.
        account_id: u64,
    },
    /// A request to a base app to host a global.
    GlobalHost {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The global's name.
        name: String,
        /// The state to host it from, the apps' own, empty for a new global.
        state: Vec<u8>,
    },
    /// The reply to a `GlobalHost`.
    GlobalHosted {
        /// The id of the request it answers.
        request_id: u32,
        /// Whether the base app hosts the global.
        hosted: bool,
    },
    /// A call for the base app hosting a global, routed by the hub.
    GlobalCall {
        /// The global's name.
        name: String,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// A base app hosting a client, told the hubs that didn't ask it to.
    ClientHere {
        /// The id of the client's account, as its `ClientHost` gives it.
        account_id: u64,
    },
    /// A base app hosting a global, told the hubs that didn't ask it to.
    GlobalHere {
        /// The global's name.
        name: String,
    },
    /// A base app no longer hosting a global, which it dropped.
    GlobalDropped {
        /// The global's name.
        name: String,
    },
    /// A request of a base app to the hub, to have a base app host a global.
    GlobalPlace {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// The global's name, which no global may have yet.
        name: String,
        /// The state to host it from, the apps' own.
        state: Vec<u8>,
    },
    /// The reply to a `GlobalPlace`.
    GlobalPlaced {
        /// The id of the request it answers.
        request_id: u32,
        /// Whether a base app hosts the global.
        placed: bool,
    },
    /// An observer's request to the hub, for what it knows, see `Snapshoted`.
    Snapshot,
    /// What the hub knows of its cluster, the reply to a `Snapshot`.
    Snapshoted {
        /// What it knows.
        snapshot: HubSnapshot,
    },
}

/// Read a frame's body, after its length.
pub fn read_frame(stream: &mut impl Read) -> io::Result<Vec<u8>> {
    let len = stream.read_u32()?;
    let mut frame = vec![0; len as usize];
    stream.read_exact(&mut frame)?;
    Ok(frame)
}

impl Message {

    /// The message's frame, with its length in front.
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut buf = vec![0; 4];
        self.write(&mut buf).expect("writing to a vec");
        let len = (buf.len() - 4) as u32;
        buf[..4].copy_from_slice(&len.to_le_bytes());
        buf
    }

    /// Write the message's body: its id, then its fields.
    fn write(&self, buf: &mut Vec<u8>) -> io::Result<()> {
        match self {
            Self::Hello { role, bind, process_id } => {
                buf.write_u8(0)?;
                buf.write_u8(VERSION)?;
                buf.write_u8(role.map_or(NO_ROLE, |role| role as u8))?;
                write_addr(buf, *bind)?;
                buf.write_u32(*process_id)?;
            }
            Self::Bye => buf.write_u8(1)?,
            Self::Status { players, load } => {
                buf.write_u8(2)?;
                buf.write_u32(*players)?;
                buf.write_f32(*load)?;
            }
            Self::ClientHost { request_id, client } => {
                buf.write_u8(3)?;
                buf.write_u32(*request_id)?;
                write_client(buf, client)?;
            }
            Self::ClientHosted { request_id, base_app } => {
                buf.write_u8(4)?;
                buf.write_u32(*request_id)?;
                write_addr(buf, *base_app)?;
            }
            Self::ClientPlace { request_id, client, global } => {
                buf.write_u8(5)?;
                buf.write_u32(*request_id)?;
                write_client(buf, client)?;
                buf.write_string_variable(global.as_deref().unwrap_or_default())?;
            }
            Self::ClientPlaced { request_id, base_app } => {
                buf.write_u8(6)?;
                buf.write_u32(*request_id)?;
                write_addr(buf, *base_app)?;
            }
            Self::ClientCall { account_id, data } => {
                buf.write_u8(7)?;
                buf.write_u64(*account_id)?;
                write_data(buf, data)?;
            }
            Self::ClientGone { account_id } => {
                buf.write_u8(8)?;
                buf.write_u64(*account_id)?;
            }
            Self::GlobalHost { request_id, name, state } => {
                buf.write_u8(9)?;
                buf.write_u32(*request_id)?;
                buf.write_string_variable(name)?;
                write_data(buf, state)?;
            }
            Self::GlobalHosted { request_id, hosted } => {
                buf.write_u8(10)?;
                buf.write_u32(*request_id)?;
                buf.write_u8(u8::from(*hosted))?;
            }
            Self::GlobalCall { name, data } => {
                buf.write_u8(11)?;
                buf.write_string_variable(name)?;
                write_data(buf, data)?;
            }
            Self::GlobalDropped { name } => {
                buf.write_u8(12)?;
                buf.write_string_variable(name)?;
            }
            Self::GlobalPlace { request_id, name, state } => {
                buf.write_u8(13)?;
                buf.write_u32(*request_id)?;
                buf.write_string_variable(name)?;
                write_data(buf, state)?;
            }
            Self::GlobalPlaced { request_id, placed } => {
                buf.write_u8(14)?;
                buf.write_u32(*request_id)?;
                buf.write_u8(u8::from(*placed))?;
            }
            Self::Snapshot => buf.write_u8(15)?,
            Self::Snapshoted { snapshot } => {
                buf.write_u8(16)?;
                write_json(buf, snapshot)?;
            }
            Self::ClientHere { account_id } => {
                buf.write_u8(17)?;
                buf.write_u64(*account_id)?;
            }
            Self::GlobalHere { name } => {
                buf.write_u8(18)?;
                buf.write_string_variable(name)?;
            }
        }
        Ok(())
    }

    /// Read a message from a frame's body, see [`Self::write`], failing on trailing
    /// bytes.
    pub(super) fn decode(mut buf: &[u8]) -> io::Result<Self> {
        let message = match buf.read_u8()? {
            // Its version always comes first, whatever follows it.
            0 => match buf.read_u8()? {
                VERSION => Self::Hello {
                    role: read_role(&mut buf)?,
                    bind: read_addr(&mut buf)?,
                    process_id: buf.read_u32()?,
                },
                version => return Err(invalid_data(format!("version {version} instead of {VERSION}"))),
            },
            1 => Self::Bye,
            2 => Self::Status {
                players: buf.read_u32()?,
                load: buf.read_f32()?,
            },
            3 => Self::ClientHost {
                request_id: buf.read_u32()?,
                client: read_client(&mut buf)?,
            },
            4 => Self::ClientHosted {
                request_id: buf.read_u32()?,
                base_app: read_addr(&mut buf)?,
            },
            5 => Self::ClientPlace {
                request_id: buf.read_u32()?,
                client: read_client(&mut buf)?,
                global: Some(buf.read_string_variable()?).filter(|global| !global.is_empty()),
            },
            6 => Self::ClientPlaced {
                request_id: buf.read_u32()?,
                base_app: read_addr(&mut buf)?,
            },
            7 => Self::ClientCall {
                account_id: buf.read_u64()?,
                data: read_data(&mut buf)?,
            },
            8 => Self::ClientGone {
                account_id: buf.read_u64()?,
            },
            9 => Self::GlobalHost {
                request_id: buf.read_u32()?,
                name: buf.read_string_variable()?,
                state: read_data(&mut buf)?,
            },
            10 => Self::GlobalHosted {
                request_id: buf.read_u32()?,
                hosted: buf.read_u8()? != 0,
            },
            11 => Self::GlobalCall {
                name: buf.read_string_variable()?,
                data: read_data(&mut buf)?,
            },
            12 => Self::GlobalDropped {
                name: buf.read_string_variable()?,
            },
            13 => Self::GlobalPlace {
                request_id: buf.read_u32()?,
                name: buf.read_string_variable()?,
                state: read_data(&mut buf)?,
            },
            14 => Self::GlobalPlaced {
                request_id: buf.read_u32()?,
                placed: buf.read_u8()? != 0,
            },
            15 => Self::Snapshot,
            16 => Self::Snapshoted {
                snapshot: read_json(&mut buf)?,
            },
            17 => Self::ClientHere {
                account_id: buf.read_u64()?,
            },
            18 => Self::GlobalHere {
                name: buf.read_string_variable()?,
            },
            id => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown message {id}"))),
        };
        if !buf.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes"));
        }
        Ok(message)
    }

}

/// Write a client: its login key, address, blowfish key, name, real base app, account id
/// and state.
fn write_client(buf: &mut Vec<u8>, client: &ClientState) -> io::Result<()> {
    buf.write_u32(client.login_key)?;
    buf.write_string_variable(&client.addr.to_string())?;
    buf.write_blob_variable(&client.blowfish_key)?;
    buf.write_string_variable(&client.name)?;
    write_addr(buf, client.real_base_app)?;
    buf.write_u64(client.account_id)?;
    write_data(buf, &client.app_state)
}

/// Read a client, see [`write_client`].
fn read_client(buf: &mut &[u8]) -> io::Result<ClientState> {
    Ok(ClientState {
        login_key: buf.read_u32()?,
        addr: parse(&buf.read_string_variable()?)?,
        blowfish_key: buf.read_blob_variable()?,
        name: buf.read_string_variable()?,
        real_base_app: read_addr(buf)?,
        account_id: buf.read_u64()?,
        app_state: read_data(buf)?,
    })
}

/// Write a call's data or a state, its length (`u32`) then its bytes.
fn write_data(buf: &mut Vec<u8>, data: &[u8]) -> io::Result<()> {
    buf.write_u32(data.len() as u32)?;
    buf.write_blob(data)
}

/// Read a call's data or a state, see [`write_data`].
fn read_data(buf: &mut &[u8]) -> io::Result<Vec<u8>> {
    let len = buf.read_u32()?;
    buf.read_blob(len as usize)
}

/// Write what is for humans to look at, as JSON in a call's data, see [`write_data`].
fn write_json(buf: &mut Vec<u8>, value: &impl Serialize) -> io::Result<()> {
    let json = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_data(buf, &json)
}

/// Read what is for humans to look at, see [`write_json`].
fn read_json<T: DeserializeOwned>(buf: &mut &[u8]) -> io::Result<T> {
    let json = read_data(buf)?;
    serde_json::from_slice(&json).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write an address, as a string, empty for none.
fn write_addr(buf: &mut Vec<u8>, addr: Option<SocketAddrV4>) -> io::Result<()> {
    buf.write_string_variable(&addr.map(|addr| addr.to_string()).unwrap_or_default())
}

/// Read the role of an app, [`NO_ROLE`] for none, a hub.
fn read_role(buf: &mut &[u8]) -> io::Result<Option<Role>> {
    match buf.read_u8()? {
        NO_ROLE => Ok(None),
        role => match Role::from_wire(role) {
            Some(role) => Ok(Some(role)),
            None => Err(invalid_data(format!("unknown app role {role}"))),
        },
    }
}

/// Read an address, see [`write_addr`].
fn read_addr(buf: &mut &[u8]) -> io::Result<Option<SocketAddrV4>> {
    let addr = buf.read_string_variable()?;
    if addr.is_empty() { Ok(None) } else { parse(&addr).map(Some) }
}

/// Parse an address read from a link.
fn parse<T: std::str::FromStr>(addr: &str) -> io::Result<T> {
    addr.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("invalid address {addr:?}")))
}


#[cfg(test)]
mod tests {

    use crate::link::{HubAppSnapshot, HubAppState, HubGlobalSnapshot, LinkId};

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

    /// Each message reads back as it was written.
    #[test]
    fn message_round_trip() {
        for message in [
            Message::Hello {
                role: None,
                bind: None,
                process_id: 1,
            },
            Message::Hello {
                role: Some(Role::Login),
                bind: Some("0.0.0.0:20016".parse().unwrap()),
                process_id: 4242,
            },
            Message::Status {
                players: 3,
                load: 0.25,
            },
            Message::Bye,
            Message::ClientHost {
                request_id: 7,
                client: client(0xDEADBEEF),
            },
            Message::ClientHosted { request_id: 7, base_app: None },
            Message::ClientHosted {
                request_id: 7,
                base_app: Some("127.0.0.1:20017".parse().unwrap()),
            },
            Message::ClientPlace {
                request_id: 8,
                client: client(0xCAFE),
                global: None,
            },
            Message::ClientPlace {
                request_id: 8,
                client: client(0xCAFE),
                global: Some("battle:3".to_string()),
            },
            Message::ClientPlaced {
                request_id: 8,
                base_app: Some("127.0.0.1:20018".parse().unwrap()),
            },
            Message::ClientCall { account_id: 42, data: vec![1, 2, 3] },
            Message::ClientCall { account_id: 42, data: Vec::new() },
            Message::ClientGone { account_id: 42 },
            Message::GlobalHost {
                request_id: 9,
                name: "training".to_string(),
                state: Vec::new(),
            },
            Message::GlobalHosted { request_id: 9, hosted: true },
            Message::GlobalCall { name: "training".to_string(), data: vec![4, 5] },
            Message::GlobalDropped { name: "training".to_string() },
            Message::GlobalPlace {
                request_id: 10,
                name: "battle".to_string(),
                state: vec![6],
            },
            Message::GlobalPlaced { request_id: 10, placed: false },
            Message::ClientHere { account_id: 42 },
            Message::GlobalHere { name: "training".to_string() },
            Message::Snapshot,
            Message::Snapshoted { snapshot: snapshot() },
        ] {
            let frame = message.encode();
            assert_eq!(u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize, frame.len() - 4);
            assert_eq!(Message::decode(&frame[4..]).unwrap(), message);
        }
    }

    /// A link of another version, or of an unknown role, is refused.
    #[test]
    fn invalid_hello() {
        assert!(Message::decode(&[0, VERSION, NO_ROLE, 0, 1, 0, 0, 0]).is_ok());
        assert!(Message::decode(&[0, VERSION, 200, 0, 1, 0, 0, 0]).is_err());
        assert!(Message::decode(&[0, VERSION + 1, 1, 0, 1, 0, 0, 0]).is_err());
        assert!(Message::decode(&[0, VERSION - 1]).is_err());
    }

    /// The snapshot of a hub, a base app linked with it hosting a global.
    fn snapshot() -> HubSnapshot {
        HubSnapshot::new(
            "127.0.0.1:20019".parse().unwrap(),
            vec![HubAppSnapshot::new(LinkId(3), Role::Base, Some("127.0.0.1:20017".parse().unwrap()), HubAppState::Registered, 2, 0.25)],
            vec![HubGlobalSnapshot::new("training".to_string(), Some(LinkId(3)), 0)],
            1,
        )
    }

}
