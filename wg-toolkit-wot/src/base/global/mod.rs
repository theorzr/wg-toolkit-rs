//! The globals a base app hosts: what lives once in the cluster, apart from the
//! players, on the base app the login app picks by load, see `Message::GlobalHost`.
//! Each has its name, see [`GlobalName`], by which the other base apps call it, see
//! `Message::GlobalCall`, each kind with calls of its own. Their players stay on their
//! own base app, and are reached by account id, see the `courier` module:
//!
//! ```text
//!   training         the training prebattles' list, and their ids
//!   prebattle:<id>   a prebattle, placed by `training` as it is created
//! ```
//!
//! Each global is a module of its own directory, with its calls in its `call` module.
//!
//! A global tells the base app of each of its players that it joined or left it, see
//! [`AccountMail::Joined`], so that the base app knows which globals to tell when the
//! player goes, and whom to keep while draining.

pub mod prebattle;
pub mod training;

use wgtk::app::entity::EntityId;

use prebattle::Prebattle;
use training::Training;

#[cfg(doc)]
use super::courier::AccountMail;


/// What separates the kind of a global from its id in its name, as the login app knows
/// it: `prebattle:12`. Our choice.
const ID_SEPARATOR: char = ':';
/// The kind of the [`GlobalName::Training`] global, its whole name.
const TRAINING_KIND: &str = "training";
/// The kind of the [`GlobalName::Prebattle`] globals, before their id.
const PREBATTLE_KIND: &str = "prebattle";


/// The name of a global, see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlobalName {
    /// The training prebattles' list, and their ids, see [`Training`].
    Training,
    /// The prebattle of this id, see [`Prebattle`].
    Prebattle(EntityId),
}

/// A global a base app hosts, of each kind.
#[derive(Debug)]
pub enum Global {
    /// The training prebattles' list, see [`GlobalName::Training`].
    Training(Training),
    /// A prebattle, see [`GlobalName::Prebattle`].
    Prebattle(Prebattle),
}

impl GlobalName {

    /// The global of this name, as the login app knows it, if one of ours: its kind,
    /// then its id after [`ID_SEPARATOR`] for the kinds that have one.
    pub fn from_link(name: &str) -> Option<Self> {

        let id_start = name.find(ID_SEPARATOR);
        let kind = &name[..id_start.unwrap_or(name.len())];
        let id = match id_start {
            Some(start) => Some(name[start + ID_SEPARATOR.len_utf8()..].parse::<u32>().ok()?),
            None => None,
        };

        match kind {
            TRAINING_KIND => id.is_none().then_some(Self::Training),
            PREBATTLE_KIND => id.map(|id| Self::Prebattle(EntityId(id))),
            _ => None,
        }

    }

    /// Its name as the login app knows it, see [`Self::from_link`].
    pub fn to_link(self) -> String {
        match self.id() {
            Some(id) => format!("{}{ID_SEPARATOR}{id}", self.kind()),
            None => self.kind().to_string(),
        }
    }

    /// Its kind, the start of its name.
    fn kind(self) -> &'static str {
        match self {
            Self::Training => TRAINING_KIND,
            Self::Prebattle(_) => PREBATTLE_KIND,
        }
    }

    /// Its id, the end of its name, for the kinds that have one.
    fn id(self) -> Option<u32> {
        match self {
            Self::Training => None,
            Self::Prebattle(id) => Some(id.0),
        }
    }

}

impl Global {

    /// The training prebattles' list, if this global is it.
    pub fn training(&self) -> Option<&Training> {
        match self {
            Self::Training(training) => Some(training),
            Self::Prebattle(_) => None,
        }
    }

    /// The training prebattles' list, if this global is it.
    pub fn training_mut(&mut self) -> Option<&mut Training> {
        match self {
            Self::Training(training) => Some(training),
            Self::Prebattle(_) => None,
        }
    }

    /// The prebattle, if this global is one.
    pub fn prebattle(&self) -> Option<&Prebattle> {
        match self {
            Self::Training(_) => None,
            Self::Prebattle(prebattle) => Some(prebattle),
        }
    }

    /// The prebattle, if this global is one.
    pub fn prebattle_mut(&mut self) -> Option<&mut Prebattle> {
        match self {
            Self::Training(_) => None,
            Self::Prebattle(prebattle) => Some(prebattle),
        }
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A name reads back as it was written, and others aren't ours.
    #[test]
    fn names_round_trip() {

        for name in [GlobalName::Training, GlobalName::Prebattle(EntityId(12))] {
            assert_eq!(GlobalName::from_link(&name.to_link()), Some(name));
        }

        assert_eq!(GlobalName::from_link("prebattle:"), None);
        assert_eq!(GlobalName::from_link("prebattle"), None);
        assert_eq!(GlobalName::from_link("training:1"), None);
        assert_eq!(GlobalName::from_link("battle:3"), None);

    }

}
