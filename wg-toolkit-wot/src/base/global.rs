//! The globals a base app hosts: what lives once in the cluster, apart from the
//! players, on the least loaded base app. Each has its name, see [`GlobalName`], by which the
//! other base apps call it, each kind with calls of its own. Their players stay on their
//! own base app, and are reached by account id, see the `courier` module:
//!
//! ```text
//!   random_queue     the players waiting for a random battle
//!   training         the training prebattles' list, and their ids
//!   prebattle:<id>   a prebattle, created by the first call to it, of `training`
//!   battle:<id>      a battle, placed by its queue or its prebattle, see `battle`
//! ```
//!
//! The base apps host them among themselves, see [`App::call_global`], but for the battles,
//! which the hub places, see `Message::Host`.
//!
//! Each kind is a module of the base app, `random_queue`, `training`, `prebattle` and
//! `battle`, kept in a field of its own, a name only meeting the link or the app.
//! A draining base app moves its `random_queue`, its `training` and its prebattles to
//! other ones, their state whole, see `BaseServer::move_globals`: found by name, they are called the same.
//! A battle takes no calls: its fighters are switched to its base app, which they then
//! talk to as avatars, see `Message::Place`. It ends where it was placed.
//!
//! A global tells the base app of each of its players that it joined or left it, see
//! [`AccountCluster::Joined`], so that the base app knows which globals to tell when the
//! player goes, and whom to keep while draining. It also follows them, see
//! [`App::follow_global`]: the players here in one that is lost are out of it.
//!
//! [`AccountCluster::Joined`]: crate::game::schema::AccountCluster::Joined
//! [`App::call_global`]: wgtk::app::base::App::call_global
//! [`App::follow_global`]: wgtk::app::base::App::follow_global

use std::io::{self, Read, Write};
use std::fmt;

use serde::{Deserialize, Serialize};

use wgtk::net::codec::SimpleCodec;
use wgtk::app::entity::EntityId;

use super::invalid_data;


/// What separates the kind of a global from its id in its name, as the hub and the app know
/// it: `prebattle:12`. Our choice.
const ID_SEPARATOR: char = ':';
/// The kind of the [`GlobalName::RandomQueue`] global, its whole name.
const RANDOM_QUEUE_KIND: &str = "random_queue";
/// The kind of the [`GlobalName::Training`] global, its whole name.
const TRAINING_KIND: &str = "training";
/// The kind of the [`GlobalName::Prebattle`] globals, before their id.
const PREBATTLE_KIND: &str = "prebattle";
/// The kind of the [`GlobalName::Battle`] globals, before their id.
const BATTLE_KIND: &str = "battle";


/// The name of a global, see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GlobalName {
    /// The players waiting for a random battle, see [`RandomQueue`].
    ///
    /// [`RandomQueue`]: super::random_queue::RandomQueue
    RandomQueue,
    /// The training prebattles' list, and their ids, see [`Training`].
    ///
    /// [`Training`]: super::training::Training
    Training,
    /// The prebattle of this id, see [`Prebattle`].
    ///
    /// [`Prebattle`]: super::prebattle::Prebattle
    Prebattle(EntityId),
    /// The battle of this id.
    Battle(u32),
}

impl GlobalName {

    /// The global of this name, as the hub and the app know it, if one of ours: its kind,
    /// then its id after [`ID_SEPARATOR`] for the kinds that have one.
    pub fn from_hub_name(name: &str) -> Option<Self> {

        let id_start = name.find(ID_SEPARATOR);
        let kind = &name[..id_start.unwrap_or(name.len())];
        let id = match id_start {
            Some(start) => Some(name[start + ID_SEPARATOR.len_utf8()..].parse::<u32>().ok()?),
            None => None,
        };

        match kind {
            RANDOM_QUEUE_KIND => id.is_none().then_some(Self::RandomQueue),
            TRAINING_KIND => id.is_none().then_some(Self::Training),
            PREBATTLE_KIND => id.map(|id| Self::Prebattle(EntityId(id))),
            BATTLE_KIND => id.map(Self::Battle),
            _ => None,
        }

    }

    /// Its name as the hub and the app know it, see [`Self::from_hub_name`].
    pub fn hub_name(self) -> String {
        match self.id() {
            Some(id) => format!("{}{ID_SEPARATOR}{id}", self.kind()),
            None => self.kind().to_string(),
        }
    }

    /// Its kind, the start of its name.
    fn kind(self) -> &'static str {
        match self {
            Self::RandomQueue => RANDOM_QUEUE_KIND,
            Self::Training => TRAINING_KIND,
            Self::Prebattle(_) => PREBATTLE_KIND,
            Self::Battle(_) => BATTLE_KIND,
        }
    }

    /// Its id, the end of its name, for the kinds that have one.
    fn id(self) -> Option<u32> {
        match self {
            Self::RandomQueue |
            Self::Training => None,
            Self::Prebattle(id) => Some(id.0),
            Self::Battle(id) => Some(id),
        }
    }

}

impl fmt::Display for GlobalName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hub_name())
    }
}

/// As its name, see [`GlobalName::hub_name`].
impl SimpleCodec for GlobalName {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        SimpleCodec::write(&self.hub_name(), write)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        Self::from_hub_name(&<String as SimpleCodec>::read(read)?).ok_or_else(|| invalid_data("Not the name of a global of ours"))
    }

}



#[cfg(test)]
mod tests {

    use crate::game::schema;

    use super::*;

    /// The names in calls to accounts read back as written, and no other name is.
    #[test]
    fn names_in_calls_round_trip() {

        let mut data = Vec::new();
        for global in [GlobalName::RandomQueue, GlobalName::Prebattle(EntityId(7))] {
            schema::AccountCluster::Joined { global }.write(&mut data).unwrap();
            let read = schema::AccountCluster::read(&mut &data[..]).unwrap();
            assert!(matches!(read, schema::AccountCluster::Joined { global: read } if read == global));
            data.clear();
        }

        SimpleCodec::write(&"other:7".to_string(), &mut data).unwrap();
        assert!(GlobalName::read(&mut &data[..]).is_err());

    }

    /// A name reads back as it was written, and others aren't ours.
    #[test]
    fn names_round_trip() {

        let names = [
            GlobalName::RandomQueue,
            GlobalName::Training,
            GlobalName::Prebattle(EntityId(12)),
            GlobalName::Battle(3),
        ];
        for name in names {
            assert_eq!(GlobalName::from_hub_name(&name.hub_name()), Some(name));
        }

        assert_eq!(GlobalName::from_hub_name("prebattle:"), None);
        assert_eq!(GlobalName::from_hub_name("prebattle"), None);
        assert_eq!(GlobalName::from_hub_name("training:1"), None);
        assert_eq!(GlobalName::from_hub_name("battle"), None);
        assert_eq!(GlobalName::from_hub_name("random_queue:3"), None);

    }

}
