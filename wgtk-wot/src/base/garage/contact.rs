//! A player's contacts, its friends and those it ignores, kept in the database, which its client shows in
//! its contacts window.
//!
//! ```text
//!   client                         account
//!   requestUsersRoster ──▶         all its contacts, then where each friend is
//!   addFriend, addIgnored… ──▶     changed in the database, then told back
//!                         ◀──      a player asks to be a friend
//!                         ◀──      a friend accepts, comes online, leaves, or goes to a battle or back
//! ```
//!
//! A friendship is of two players. The first to add the other asks it: until that one adds it back, or accepts in the
//! notification that our mod shows, or with `/accept` in its chat with the server, neither is told where the other is. Nor
//! are they once either of them ends it: the other still has it in its contacts, as one that has yet to accept, until it
//! removes it too.
//!
//! Ignoring a player is of one side only, and hides what it asks. A player is either a friend or ignored, not both. The
//! client itself hides what those it ignores say. It holds back every chat message it gets until it has its contacts, so
//! they are always answered, even with none.

use wgtk::pickle::Value as PickleValue;
use wgtk::app::db::AccountId;

use super::chat::{ChatActionData, GarageChatAction, GarageChatResponse};


/// How many contacts an account may have. Our choice.
pub const CONTACTS_MAX: usize = 500;
/// The flag of a [`GarageChatAction::FriendStatusUpdate`] whose friend is in a battle. Our choice: the client itself
/// makes nothing of this action's flags, but our mod then shows the friend as busy, see its `contacts` part.
const IN_BATTLE_FLAG: u8 = 1;
/// The flag of one whose friend doesn't have the player as its own, for our mod too.
const AWAITED_FLAG: u8 = 2;
/// The flag of a player asking to be a friend, which isn't one yet, for our mod too: it shows the client's notification.
const REQUEST_FLAG: u8 = 4;


/// What a contact is to a player, by the client's `USERS_ROSTER_…`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactKind {
    /// A friend, or a player it asks to be one.
    Friend = 1,
    /// A player whose messages it doesn't see.
    Ignored = 2,
}

/// Where a friend is, as far as the player is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactPresence {
    /// It has yet to accept to be a friend, or refused, or is no longer one: where it is isn't told.
    Awaited,
    /// It isn't played.
    Offline,
    /// It is in its garage.
    InGarage,
    /// It is in a battle, or may return to it after it lost its client.
    InBattle,
}

/// A contact of a player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    /// Its account.
    pub id: AccountId,
    /// Its name.
    pub name: String,
    /// What it is to the player.
    pub kind: ContactKind,
    /// Where it is, if a friend: [`ContactPresence::Awaited`] for one it ignores.
    pub presence: ContactPresence,
}

/// Why a player can't have a contact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactRefusal {
    /// There is no such account, or it is its own.
    NoPlayer,
    /// It has [`CONTACTS_MAX`] of them.
    Full,
}

impl ContactKind {

    /// The kind of this number.
    pub fn from_wire(kind: u8) -> Option<Self> {
        [Self::Friend, Self::Ignored].into_iter().find(|&known| known as u8 == kind)
    }

    /// The action adding a contact of this kind.
    pub fn add_action(self) -> GarageChatAction {
        match self {
            Self::Friend => GarageChatAction::AddFriend,
            Self::Ignored => GarageChatAction::AddIgnored,
        }
    }

    /// The action removing a contact of this kind.
    pub fn remove_action(self) -> GarageChatAction {
        match self {
            Self::Friend => GarageChatAction::RemoveFriend,
            Self::Ignored => GarageChatAction::RemoveIgnored,
        }
    }

}

impl Contact {

    /// The answer to the client's request of this id for all its contacts, these.
    pub fn roster(request_id: i64, contacts: &[Self]) -> ChatActionData {
        let entries = contacts.iter()
            .map(|contact| PickleValue::Tuple(vec![
                account_value(contact.id),
                PickleValue::from(contact.name.as_str()),
                PickleValue::from(contact.kind as u32),
            ]))
            .collect();

        ChatActionData::answer(request_id, GarageChatAction::RequestUsersRoster, PickleValue::List(entries))
    }

    /// The answer to the client's request of this id to have this contact: it has it.
    pub fn added(&self, request_id: i64) -> ChatActionData {
        let data = PickleValue::Tuple(vec![account_value(self.id), PickleValue::from(self.name.as_str())]);
        ChatActionData::answer(request_id, self.kind.add_action(), data)
    }

    /// The answer to the client's request of this id to have no more this contact of this kind: it doesn't.
    pub fn removed(request_id: i64, contact_id: AccountId, kind: ContactKind) -> ChatActionData {
        ChatActionData::answer(request_id, kind.remove_action(), account_value(contact_id))
    }

    /// Where this friend is: whether it is online, and what our mod shows besides by the flags.
    pub fn friend_status(friend_id: AccountId, presence: ContactPresence) -> ChatActionData {

        let (is_online, flags) = match presence {
            ContactPresence::Awaited => (false, AWAITED_FLAG),
            ContactPresence::Offline => (false, 0),
            ContactPresence::InGarage => (true, 0),
            ContactPresence::InBattle => (true, IN_BATTLE_FLAG),
        };

        let status = [(account_value(friend_id), PickleValue::from(is_online))];
        let data = PickleValue::Dict(status.into_iter().collect());

        ChatActionData { flags, ..ChatActionData::new(GarageChatAction::FriendStatusUpdate, data) }

    }

    /// This player of this name asks to be a friend. Without our mod, the client makes nothing of it. The next
    /// [`Self::friend_status`] of that player is the end of it.
    pub fn friend_request(asking_id: AccountId, name: &str) -> ChatActionData {
        ChatActionData {
            originatorNickName: name.to_string(),
            flags: REQUEST_FLAG,
            ..Self::friend_status(asking_id, ContactPresence::Offline)
        }
    }

}

impl ContactRefusal {

    /// How the client is told of it.
    pub fn response(self) -> GarageChatResponse {
        match self {
            Self::NoPlayer => GarageChatResponse::UserNotExists,
            Self::Full => GarageChatResponse::UsersRosterLimitReached,
        }
    }

}

/// An account's id, as the client's `databaseID`.
fn account_value(account_id: AccountId) -> PickleValue {
    PickleValue::from(account_id.0 as i64)
}


#[cfg(test)]
mod tests {

    use super::*;

    /// The contacts are as the client's `UsersManager` reads them: an id, a name and what it is, in the
    /// answer to its very request.
    #[test]
    fn roster_data() {

        let friend = Contact {
            id: AccountId(7),
            name: "Friend".to_string(),
            kind: ContactKind::Friend,
            presence: ContactPresence::InGarage,
        };

        let roster = Contact::roster(12, &[friend.clone()]);
        assert_eq!((roster.requestID, roster.action, roster.actionResponse), (12, 13, 0));
        assert_eq!(roster.data.0, PickleValue::List(vec![PickleValue::Tuple(vec![
            PickleValue::from(7),
            PickleValue::from("Friend"),
            PickleValue::from(1),
        ])]));

        assert_eq!(friend.added(13).action, 15);
        assert_eq!(Contact::removed(14, AccountId(7), ContactKind::Ignored).action, 16);

        let in_garage = Contact::friend_status(AccountId(7), ContactPresence::InGarage);
        let in_battle = Contact::friend_status(AccountId(7), ContactPresence::InBattle);
        assert_eq!((in_garage.requestID, in_garage.flags, in_battle.flags), (-1, 0, 1));
        assert_eq!(in_garage.data.0, in_battle.data.0);

        let awaited = Contact::friend_status(AccountId(7), ContactPresence::Awaited);
        let offline = Contact::friend_status(AccountId(7), ContactPresence::Offline);
        assert_eq!((awaited.flags, offline.flags), (2, 0));
        assert_eq!(awaited.data.0, offline.data.0);

        let request = Contact::friend_request(AccountId(7), "Friend");
        assert_eq!((request.flags, request.originatorNickName.as_str()), (4, "Friend"));
        assert_eq!(request.data.0, offline.data.0);

    }

}
