//! How the client knows a battle's kind: its bonus type, what it rewards and allows,
//! and its GUI type, how it shows it, see [`ArenaBonusType`] and [`ArenaGuiType`].

use wgtk::enum_codec;


enum_codec! {
    /// The bonus type of a battle, numbered as the client's `ARENA_BONUS_TYPE`: what it
    /// rewards and allows, by its caps in the client's `bonus_caps_config.xml`. A training
    /// battle has all-chat (`COMMON_CHAT`), a random one doesn't.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ArenaBonusType {
        /// A random battle, of the random queue.
        Regular = 1,
        /// A training battle, of a training room.
        Training = 2,
    }
}

impl ArenaBonusType {

    /// Whether its battles have all-chat, their common channel.
    pub fn has_common_chat(self) -> bool {
        matches!(self, Self::Training)
    }

}

enum_codec! {
    /// How the client shows a battle, numbered as its `ARENA_GUI_TYPE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ArenaGuiType {
        /// As a random battle.
        Random = 1,
        /// As a training battle.
        Training = 2,
    }
}
