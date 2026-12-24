//! The roles of the players, which say the chat commands each may use, see
//! [`PlayerRole`]: each account has its own, in
//! the database.

use std::fmt;

use serde::{Deserialize, Serialize};
use clap::ValueEnum;

use wgtk::enum_codec;


enum_codec! {
    /// What a player is on the server, each role being allowed all that those before it are.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ValueEnum)]
    pub enum PlayerRole {
        /// Plays, with no command changing how battles go.
        Player,
        /// Tests the server: orders bots, draws what the server computes, changes what its
        /// vehicle can do.
        Dev,
    }
}

impl fmt::Display for PlayerRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Player => "player",
            Self::Dev => "dev",
        })
    }
}
