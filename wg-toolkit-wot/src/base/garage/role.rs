//! The roles of the players, which say the chat commands each may use, see
//! [`PlayerRole`]: each account has its own.

use std::str::FromStr;
use std::fmt;

use serde::{Deserialize, Serialize};
use clap::ValueEnum;


/// What a player is on the server, each role being allowed all that those before it are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ValueEnum)]
pub enum PlayerRole {
    /// Plays, with no command changing how battles go.
    Player,
    /// Tests the server: orders bots, draws what the server computes, changes what its
    /// vehicle can do.
    Dev,
}

impl fmt::Display for PlayerRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Player => "player",
            Self::Dev => "dev",
        })
    }
}

/// The role of one player, given as `<name>=<role>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerRoleRule {
    /// The player's name.
    name: String,
    /// Its role.
    role: PlayerRole,
}

impl PlayerRoleRule {

    /// The player's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Its role.
    pub fn role(&self) -> PlayerRole {
        self.role
    }

}

impl FromStr for PlayerRoleRule {

    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {

        let (name, role) = value.rsplit_once('=')
            .ok_or_else(|| format!("Expected <name>=<role>, got {value}"))?;
        if name.is_empty() {
            return Err(format!("Expected a name before the role, got {value}"));
        }

        Ok(Self {
            name: name.to_string(),
            role: PlayerRole::from_str(role, true).map_err(|_| format!("Unknown role: {role}"))?,
        })

    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A rule gives its role to its name.
    #[test]
    fn rule() {
        let rule = "Theo=dev".parse::<PlayerRoleRule>().unwrap();
        assert_eq!((rule.name(), rule.role()), ("Theo", PlayerRole::Dev));
    }

    /// A rule needs a name and a role that exists.
    #[test]
    fn invalid_rules() {
        assert!("Theo".parse::<PlayerRoleRule>().is_err());
        assert!("=dev".parse::<PlayerRoleRule>().is_err());
        assert!("Theo=king".parse::<PlayerRoleRule>().is_err());
    }

}
