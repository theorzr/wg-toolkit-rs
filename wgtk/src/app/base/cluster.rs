//! The elements that the bases of a cluster exchange, over their peer sockets: the calls of the entities, their creations,
//! who watches them, and the moves of the clients. An entity there is always of the base told, or of the one telling, as said:
//! its id is enough. See the `cluster` parts of [`App`].
//!
//! [`App`]: super::App

use crate::net::element::{ElementLength, SimpleElement};
use crate::app::entity::{EncodedCall, EntityId};
use crate::net::codec::WgSocketAddrV4;
use crate::app::db::AccountId;


crate::struct_codec! {
    /// A base calls an entity hosted by the one it tells.
    #[derive(Debug)]
    pub struct ClusterCall {
        /// The entity.
        pub entity: EntityId,
        /// The name of the method.
        pub method: String,
        /// The arguments, encoded.
        pub args: Vec<u8>,
    }
}

impl SimpleElement for ClusterCall {
    const ID: u8 = 0x00;
    const LEN: ElementLength = ElementLength::Variable32;
}


crate::struct_codec! {
    /// A base calls the client of an entity hosted by the one it tells.
    #[derive(Debug)]
    pub struct ClusterClientCall {
        /// The entity.
        pub entity: EntityId,
        /// The call.
        pub call: EncodedCall,
    }
}

impl SimpleElement for ClusterClientCall {
    const ID: u8 = 0x01;
    const LEN: ElementLength = ElementLength::Variable32;
}


crate::struct_codec! {
    /// A base has the one it tells make an entity, which others may have called already.
    #[derive(Debug)]
    pub struct ClusterCreate {
        /// The entity.
        pub entity: EntityId,
        /// The name of its type.
        pub type_name: String,
        /// What it is made from, encoded.
        pub data: Vec<u8>,
    }
}

impl SimpleElement for ClusterCreate {
    const ID: u8 = 0x02;
    const LEN: ElementLength = ElementLength::Variable32;
}


crate::struct_codec! {
    /// A base asks the one it tells to be told once an entity hosted there is gone, or no longer needs to be.
    #[derive(Debug)]
    pub struct ClusterWatch {
        /// The entity.
        pub entity: EntityId,
        /// Whether it now watches.
        pub watching: bool,
    }
}

impl SimpleElement for ClusterWatch {
    const ID: u8 = 0x03;
    const LEN: ElementLength = ElementLength::Fixed(5);
}


crate::struct_codec! {
    /// An entity that the base told watches was destroyed.
    #[derive(Debug)]
    pub struct ClusterGone {
        /// The entity.
        pub entity: EntityId,
    }
}

impl SimpleElement for ClusterGone {
    const ID: u8 = 0x04;
    const LEN: ElementLength = ElementLength::Fixed(4);
}


crate::enum_codec! {
    /// Where a client goes.
    #[derive(Debug, Clone)]
    pub enum ClientDestination {
        /// To play this entity.
        Entity {
            /// The entity.
            entity: EntityId,
        },
        /// To its account, logged in to again.
        Account {
            /// The name of a method that the entity of the account is called with as it is made.
            method: String,
            /// The arguments of that call, encoded.
            args: Vec<u8>,
        },
    }
}


crate::struct_codec! {
    /// A base asks the one it tells to take a client of its own, which stays until answered.
    #[derive(Debug)]
    pub struct ClusterClientMove {
        /// Where it is to go there.
        pub to: ClientDestination,
        /// The id of its account.
        pub account_id: AccountId,
        /// Where it is.
        pub addr: WgSocketAddrV4,
        /// The key it is to log in with, its session key.
        pub login_key: u32,
        /// The key its channel is encrypted with.
        pub blowfish_key: Vec<u8>,
    }
}

impl SimpleElement for ClusterClientMove {
    const ID: u8 = 0x05;
    const LEN: ElementLength = ElementLength::Variable32;
}


crate::struct_codec! {
    /// The answer to a [`ClusterClientMove`].
    #[derive(Debug)]
    pub struct ClusterClientMoveAnswer {
        /// The key the client is to log in with.
        pub login_key: u32,
        /// The address to tell the client to go to, none if refused.
        pub base_addr: Option<WgSocketAddrV4>,
    }
}

impl SimpleElement for ClusterClientMoveAnswer {
    const ID: u8 = 0x06;
    const LEN: ElementLength = ElementLength::Variable16;
}


crate::struct_codec! {
    /// A base now has an account of the one it tells, which is to answer once done with it.
    #[derive(Debug)]
    pub struct ClusterAccountLeave {
        /// The account's id.
        pub account_id: AccountId,
    }
}

impl SimpleElement for ClusterAccountLeave {
    const ID: u8 = 0x07;
    const LEN: ElementLength = ElementLength::Fixed(8);
}


crate::struct_codec! {
    /// The answer to a [`ClusterAccountLeave`].
    #[derive(Debug)]
    pub struct ClusterAccountLeft {
        /// The account's id.
        pub account_id: AccountId,
    }
}

impl SimpleElement for ClusterAccountLeft {
    const ID: u8 = 0x08;
    const LEN: ElementLength = ElementLength::Fixed(8);
}
