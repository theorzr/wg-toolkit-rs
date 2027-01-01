//! BigWorld/Core network protocol and applications definition.
//! 
//! # Protocol
//! 
//! The network protocol is quite complex, the API proposed in this modules use following
//! terminology:
//! 
//! - Element: It's the smallest unit of the protocol, it has an ID and a data content
//!   that depends on the ID. A request ID can also be attached to an element, to be
//!   later answered using a (not so) special reply element.
//! 
//! - Bundle: An ordered sequence of elements that should be received in order on the 
//!   client side. A bundle automatically use multiple datagram packets if there are
//!   too much elements.
//! 
//! - Packet: Represents the payload sent in a single UDP datagram, it can be interpreted
//!   as-is because it contains all informations about itself, including its sequence 
//!   number if part of a bundle to be reconstructed.
//!
//! # The engine
//!
//! The engine calls its network layer Mercury. Its elements are the messages of interfaces, one
//! for each application, which both sides have to know alike:
//!
//! ```text
//!   LoginInterface       client to login app   wgtk::app::login::element
//!   BaseAppExtInterface  client to base app    wgtk::app::base::element
//!   ClientInterface      base app to client    wgtk::app::client::element
//!   CellAppInterface     to the cell app       wgtk::app::cell::element
//! ```
//!
//! An interface numbers its messages in the order it declares them, from 0. Each is declared
//! with its length: fixed, and then not on the wire; variable, and then written on so many bytes
//! before its data; or computed by the receiver from the message itself, which the methods and
//! properties of the entities use, their length depending on the definition of the entity. Those take
//! a range of ids each, in which the definition of the entity numbers its own.
//!
//! # When the engine changes
//!
//! Nothing on the wire tells the version of an interface, so what a new version of the game
//! changes shows as elements failing to decode, or decoding to nonsense:
//!
//! - A message added or removed moves the ids of all those after it in its interface, and the
//!   ranges of the methods and properties: see the `id` module of each.
//! - A field added to a message of a fixed length changes that length, so that the next element
//!   of the bundle is read from the wrong place.
//! - The bits of the packed positions and directions may be shared out otherwise, without changing
//!   their length, which moves the entities without any error: see [`crate::app::math`].
//! - The methods, properties and types of the entities are read from the game's own definitions,
//!   so follow them without any change here, see [`crate::script`], as long as they are numbered in
//!   the same way, see [`crate::app::dispatch`].
//!
//! A capture of the new version, decoded offline, tells which of them it is: the first element
//! that fails is after the one that changed, or is that one.
//!
//! The names the engine gives its parts, as the game has them in its messages and its types, say
//! where each is dealt with:
//!
//! ```text
//!   UDPChannel, UDPBundleProcessor           channels, and the bundles received   wgtk::net::proto
//!   OnceOffPacket                            packets out of any channel           wgtk::net::packet
//!   CuckooCycleLoginChallenge                the challenge of a login             wgtk::util::cuckoo
//!   ServerConnection                         what the client knows of its base    wgtk::app::client
//!   CompressionIStream                       elements that may be compressed      wgtk::app::client
//!   PropertyChangeReader                     changes inside of a property         wgtk::app::client
//!   ClientHub, BWEndPoint, ClientNodeFactory the components' replication (NRL)    wgtk::app::client
//!   EntityDescriptionMap                     the ids of the types of entities     wgtk::script
//!   EntityDescription, DataDescription       what an entity has, its properties   wgtk::script
//!   EntityMethodDescriptions                 the ids of the methods               wgtk::app::dispatch
//!   FixedDictDataType                        the dicts, and when they are None    wgtk::script
//! ```

pub mod codec;
pub mod element;

pub mod seq;
pub mod packet;
pub mod bundle;

pub mod filter;

pub mod socket;
pub mod proto;
