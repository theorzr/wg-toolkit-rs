//! The elements that the bases of a cluster exchange, over their peer sockets: the calls of the
//! globals and of the accounts, and the moves of the globals. See the `cluster` parts of [`App`].
//!
//! [`App`]: super::App

use crate::net::element::{ElementLength, SimpleElement};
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
