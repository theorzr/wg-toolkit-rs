//! The roles of the players, which say the chat commands each may use, see
//! [`PlayerRole`], as the server is launched with, see [`PlayerRoles`].

use std::collections::HashMap;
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

/// The role of every player, by name.
#[derive(Debug)]
pub struct PlayerRoles {
    /// The role of the players given none of their own.
    default_role: PlayerRole,
    /// The players' own roles, by name.
    roles: HashMap<String, PlayerRole>,
}

impl PlayerRoles {

    /// The roles these rules give, the last one counting for a name given several, and
    /// this one for the other players.
    pub fn new(default_role: PlayerRole, rules: &[PlayerRoleRule]) -> Self {
        Self {
            default_role,
            roles: rules.iter()
                .map(|rule| (rule.name.clone(), rule.role))
                .collect(),
        }
    }

    /// The role of the player of this name.
    pub fn role(&self, name: &str) -> PlayerRole {
        self.roles.get(name).copied().unwrap_or(self.default_role)
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// Named players have their own role, the others the default one.
    #[test]
    fn roles_by_name() {
        let roles = PlayerRoles::new(PlayerRole::Player, &["Theo=dev".parse().unwrap()]);
        assert_eq!(roles.role("Theo"), PlayerRole::Dev);
        assert_eq!(roles.role("theo"), PlayerRole::Player);
    }

    /// A rule needs a name and a role that exists.
    #[test]
    fn invalid_rules() {
        assert!("Theo".parse::<PlayerRoleRule>().is_err());
        assert!("=dev".parse::<PlayerRoleRule>().is_err());
        assert!("Theo=king".parse::<PlayerRoleRule>().is_err());
    }

}
