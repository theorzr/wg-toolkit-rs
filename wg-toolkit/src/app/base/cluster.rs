//! The elements that the bases of a cluster exchange, over their peer sockets: the calls of the
//! globals and of the accounts, and the moves of the globals and of the clients. See the
//! `cluster` parts of [`App`].
//!
//! [`App`]: super::App

use crate::net::element::{ElementLength, SimpleElement};
use crate::net::codec::WgSocketAddrV4;
use crate::db::AccountId;


crate::struct_codec! {
    /// A base calls a global hosted by the one it tells.
    #[derive(Debug)]
    pub struct ClusterCall {
        /// The name of the global.
        pub name: String,
        /// Whether it comes from a base that no longer hosts it, and is not to be sent on again.
        pub forwarded: bool,
        /// The call, encoded.
        pub data: Vec<u8>,
    }
}

impl SimpleElement for ClusterCall {
    const ID: u8 = 0x00;
    const LEN: ElementLength = ElementLength::Variable32;
}


crate::struct_codec! {
    /// A base asks the one it tells to host a global of its own, which keeps it until answered.
    #[derive(Debug)]
    pub struct ClusterMove {
        /// The name of the global.
        pub name: String,
        /// Its state, encoded.
        pub state: Vec<u8>,
    }
}

impl SimpleElement for ClusterMove {
    const ID: u8 = 0x01;
    const LEN: ElementLength = ElementLength::Variable32;
}


crate::struct_codec! {
    /// The answer to a [`ClusterMove`].
    #[derive(Debug, Clone)]
    pub struct ClusterMoveAnswer {
        /// The name of the global.
        pub name: String,
        /// Whether the base answering now hosts it.
        pub moved: bool,
    }
}

impl SimpleElement for ClusterMoveAnswer {
    const ID: u8 = 0x02;
    const LEN: ElementLength = ElementLength::Variable16;
}


crate::struct_codec! {
    /// A base calls an account whose client is on the one it tells.
    #[derive(Debug)]
    pub struct ClusterAccountCall {
        /// The account's id.
        pub account_id: AccountId,
        /// Whether it comes from a base that the client left, and is not to be sent on again.
        pub forwarded: bool,
        /// The call, encoded.
        pub data: Vec<u8>,
    }
}

impl SimpleElement for ClusterAccountCall {
    const ID: u8 = 0x03;
    const LEN: ElementLength = ElementLength::Variable32;
}


crate::struct_codec! {
    /// A base asks the one it tells to take a client of its own, which stays until answered.
    #[derive(Debug)]
    pub struct ClusterClientMove {
        /// The id of its account.
        pub account_id: AccountId,
        /// Where it is.
        pub addr: WgSocketAddrV4,
        /// The key it is to log in with, its session key.
        pub login_key: u32,
        /// The key its channel is encrypted with.
        pub blowfish_key: Vec<u8>,
        /// The name of the global it goes to, if any, to be refused if not hosted there.
        pub global: Option<String>,
        /// Its state, encoded.
        pub state: Vec<u8>,
    }
}

impl SimpleElement for ClusterClientMove {
    const ID: u8 = 0x04;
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
    const ID: u8 = 0x05;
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
    const ID: u8 = 0x06;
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
    const ID: u8 = 0x07;
    const LEN: ElementLength = ElementLength::Fixed(8);
}
