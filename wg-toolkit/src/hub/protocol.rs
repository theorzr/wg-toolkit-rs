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
//! | 3  | `Host`          | to app    | request id, state          | host this                           |
//! | 4  | `Hosted`        | to hub    | request id, base app       | hosted there, or refused            |
//! | 5  | `Place`         | to hub    | request id, state, beside  | have a base app host this           |
//! | 6  | `Placed`        | to app    | request id, base app       | placed there, or nowhere            |
//! | 7  | `Call`          | both      | id, data                   | for the base app hosting it         |
//! | 8  | `Here`          | to hub    | id                         | hosts it, told as it links          |
//! | 9  | `Gone`          | to hub    | id                         | no longer hosts it                  |
//! | 10 | `Lost`          | to app    | id                         | its base app is gone, with it       |
//! | 11 | `Snapshot`      | to hub    |                            | asks what the hub knows             |
//! | 12 | `Snapshoted`    | to app    | snapshot                   | what the hub knows                  |
//!
//! What a base app hosts, `Host` to `Lost`, is a client or a global. Its id is a kind
//! (`u8`), 0 for a client or 1 for a global, then the client's account id or the global's
//! name, see [`HostedId`]. Its state, which it is hosted from, is the same kind then the
//! client, or the global's name and state, see [`HostedState`].
//!
//! A reply gives its request's id back, ids being local to a link and to the side asking.
//! A base app's address is the one its clients are told, none for a refusal. A link
//! closing is an implicit `Bye`, a base app killed included.

use std::net::{SocketAddr, SocketAddrV4};
use std::io::{self, Read};
use std::fmt;

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::util::io::{WgReadExt, WgWriteExt};

use super::snapshot::HubSnapshot;


/// The version of the protocol, links of other versions are refused.
pub const VERSION: u8 = 5;
/// What stands for the role of a hub, which has none, in its `Hello`.
const NO_ROLE: u8 = 255;
/// What stands for a client in what is hosted, before its id or its state.
const CLIENT_KIND: u8 = 0;
/// What stands for a global in what is hosted, before its id or its state.
const GLOBAL_KIND: u8 = 1;

/// What an app of a cluster is, as it introduces itself to the hub.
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

/// A global a base app is to host, with all it needs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalState {
    /// Its name, unique in the cluster.
    pub name: String,
    /// The state to host it from, the apps' own, empty for a global with none.
    pub app_state: Vec<u8>,
}

/// What a base app hosts, by its id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HostedId {
    /// The client of the player of this account id, see [`ClientState::account_id`].
    Client(u64),
    /// The global of this name.
    Global(String),
}

/// What a base app is to host, with all it needs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostedState {
    /// A client.
    Client(ClientState),
    /// A global.
    Global(GlobalState),
}

impl fmt::Display for HostedId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Client(account_id) => write!(f, "client:{account_id}"),
            Self::Global(name) => f.write_str(name),
        }
    }
}

impl HostedState {

    /// The id of what is to be hosted.
    pub fn id(&self) -> HostedId {
        match self {
            Self::Client(client) => HostedId::Client(client.account_id),
            Self::Global(global) => HostedId::Global(global.name.clone()),
        }
    }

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
    /// How busy an app is, which any may tell, then regularly, to show it still runs. A base
    /// app must, to be registered with the first one, once ready for clients.
    Status {
        /// Its number of players, those logging in for a login app.
        players: u32,
        /// How busy it is: the time its work took, compared to the time it should have
        /// taken at most. It is 0 when the app only waits, and above 1 when it is late.
        load: f32,
    },
    /// A request of the hub to a base app, to host a client or a global.
    Host {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// What to host.
        state: HostedState,
    },
    /// The reply to a `Host`.
    Hosted {
        /// The id of the request it answers.
        request_id: u32,
        /// The address of the base app hosting it, as its clients are told it, none if it
        /// refuses to.
        base_app: Option<SocketAddrV4>,
    },
    /// A request of an app to the hub, to have a base app host a client or a global: the
    /// least loaded, itself included, or the one hosting another global.
    Place {
        /// The request's id, which its reply gives back.
        request_id: u32,
        /// What to place. No other global may have the name of a global placed: placed by
        /// the base app hosting it, it moves to another one.
        state: HostedState,
        /// The name of the global whose base app should host it, a battle's say, none for
        /// the least loaded.
        beside: Option<String>,
    },
    /// The reply to a `Place`.
    Placed {
        /// The id of the request it answers.
        request_id: u32,
        /// The address of the base app hosting it, as its clients are told it, none if
        /// none does.
        base_app: Option<SocketAddrV4>,
    },
    /// A call for a client or a global, which the hub sends to the base app hosting it.
    Call {
        /// What it is for.
        id: HostedId,
        /// What the call says, the apps' own.
        data: Vec<u8>,
    },
    /// A base app hosting a client or a global, told the hub as it links, not having
    /// asked for it this time.
    Here {
        /// What it hosts.
        id: HostedId,
    },
    /// A base app no longer hosting a client, which left it, or a global, which it dropped.
    Gone {
        /// What it hosted.
        id: HostedId,
    },
    /// A client or a global gone with the base app hosting it, told every other base app.
    Lost {
        /// What is lost.
        id: HostedId,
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
            Self::Host { request_id, state } => {
                buf.write_u8(3)?;
                buf.write_u32(*request_id)?;
                write_state(buf, state)?;
            }
            Self::Hosted { request_id, base_app } => {
                buf.write_u8(4)?;
                buf.write_u32(*request_id)?;
                write_addr(buf, *base_app)?;
            }
            Self::Place { request_id, state, beside } => {
                buf.write_u8(5)?;
                buf.write_u32(*request_id)?;
                write_state(buf, state)?;
                buf.write_string_variable(beside.as_deref().unwrap_or_default())?;
            }
            Self::Placed { request_id, base_app } => {
                buf.write_u8(6)?;
                buf.write_u32(*request_id)?;
                write_addr(buf, *base_app)?;
            }
            Self::Call { id, data } => {
                buf.write_u8(7)?;
                write_id(buf, id)?;
                write_data(buf, data)?;
            }
            Self::Here { id } => {
                buf.write_u8(8)?;
                write_id(buf, id)?;
            }
            Self::Gone { id } => {
                buf.write_u8(9)?;
                write_id(buf, id)?;
            }
            Self::Lost { id } => {
                buf.write_u8(10)?;
                write_id(buf, id)?;
            }
            Self::Snapshot => buf.write_u8(11)?,
            Self::Snapshoted { snapshot } => {
                buf.write_u8(12)?;
                write_json(buf, snapshot)?;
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
            3 => Self::Host {
                request_id: buf.read_u32()?,
                state: read_state(&mut buf)?,
            },
            4 => Self::Hosted {
                request_id: buf.read_u32()?,
                base_app: read_addr(&mut buf)?,
            },
            5 => Self::Place {
                request_id: buf.read_u32()?,
                state: read_state(&mut buf)?,
                beside: Some(buf.read_string_variable()?).filter(|name| !name.is_empty()),
            },
            6 => Self::Placed {
                request_id: buf.read_u32()?,
                base_app: read_addr(&mut buf)?,
            },
            7 => Self::Call {
                id: read_id(&mut buf)?,
                data: read_data(&mut buf)?,
            },
            8 => Self::Here { id: read_id(&mut buf)? },
            9 => Self::Gone { id: read_id(&mut buf)? },
            10 => Self::Lost { id: read_id(&mut buf)? },
            11 => Self::Snapshot,
            12 => Self::Snapshoted {
                snapshot: read_json(&mut buf)?,
            },
            id => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown message {id}"))),
        };
        if !buf.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes"));
        }
        Ok(message)
    }

}

/// Write the id of what a base app hosts, its kind then its account id or its name.
fn write_id(buf: &mut Vec<u8>, id: &HostedId) -> io::Result<()> {
    match id {
        HostedId::Client(account_id) => {
            buf.write_u8(CLIENT_KIND)?;
            buf.write_u64(*account_id)
        }
        HostedId::Global(name) => {
            buf.write_u8(GLOBAL_KIND)?;
            buf.write_string_variable(name)
        }
    }
}

/// Read the id of what a base app hosts, see [`write_id`].
fn read_id(buf: &mut &[u8]) -> io::Result<HostedId> {
    match buf.read_u8()? {
        CLIENT_KIND => Ok(HostedId::Client(buf.read_u64()?)),
        GLOBAL_KIND => Ok(HostedId::Global(buf.read_string_variable()?)),
        kind => Err(invalid_data(format!("unknown kind {kind} of what is hosted"))),
    }
}

/// Write what a base app is to host, its kind then what it is hosted from.
fn write_state(buf: &mut Vec<u8>, state: &HostedState) -> io::Result<()> {
    match state {
        HostedState::Client(client) => {
            buf.write_u8(CLIENT_KIND)?;
            write_client(buf, client)
        }
        HostedState::Global(global) => {
            buf.write_u8(GLOBAL_KIND)?;
            buf.write_string_variable(&global.name)?;
            write_data(buf, &global.app_state)
        }
    }
}

/// Read what a base app is to host, see [`write_state`].
fn read_state(buf: &mut &[u8]) -> io::Result<HostedState> {
    match buf.read_u8()? {
        CLIENT_KIND => Ok(HostedState::Client(read_client(buf)?)),
        GLOBAL_KIND => Ok(HostedState::Global(GlobalState {
            name: buf.read_string_variable()?,
            app_state: read_data(buf)?,
        })),
        kind => Err(invalid_data(format!("unknown kind {kind} of what to host"))),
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

    use crate::hub::{HubAppId, HubAppSnapshot, HubAppState, HubGlobalSnapshot};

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

    /// A global of a test.
    fn global() -> HostedState {
        HostedState::Global(GlobalState { name: "training".to_string(), app_state: vec![6] })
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
            Message::Host { request_id: 7, state: HostedState::Client(client(0xDEADBEEF)) },
            Message::Host { request_id: 7, state: global() },
            Message::Hosted { request_id: 7, base_app: None },
            Message::Hosted {
                request_id: 7,
                base_app: Some("127.0.0.1:20017".parse().unwrap()),
            },
            Message::Place {
                request_id: 8,
                state: HostedState::Client(client(0xCAFE)),
                beside: Some("battle:3".to_string()),
            },
            Message::Place {
                request_id: 8,
                state: global(),
                beside: None,
            },
            Message::Placed {
                request_id: 8,
                base_app: Some("127.0.0.1:20018".parse().unwrap()),
            },
            Message::Call { id: HostedId::Client(42), data: vec![1, 2, 3] },
            Message::Call { id: global().id(), data: Vec::new() },
            Message::Here { id: HostedId::Client(42) },
            Message::Gone { id: global().id() },
            Message::Lost { id: HostedId::Client(42) },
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
            vec![HubAppSnapshot::new(
                HubAppId(3),
                Role::Base,
                Some("127.0.0.1:20017".parse().unwrap()),
                HubAppState::Registered,
                2,
                1,
                1,
                Some(0.25),
            )],
            vec![HubGlobalSnapshot::new("training".to_string(), Some(HubAppId(3)), 0)],
            1,
        )
    }

}
