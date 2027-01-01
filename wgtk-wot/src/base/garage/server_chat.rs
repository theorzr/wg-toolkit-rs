//! The chat each player has with the server in its garage, a channel of its own in the client's old chat, see
//! the `chat` module: it writes commands there, and the server answers.
//!
//! ```text
//!   /help                                  those its permissions allow
//!   /password <current> <new> <new again>  change its password
//!   /email                                 its email
//!   /email <address> <password>            set or change it, not confirmed
//!   /email remove <password>               remove it
//!   /accept <name>                         have a player that asked as a friend
//!   /refuse <name>                         don't
//!   /privacy                               what is kept of it
//!   /give <player> <kind> <amount>         give credits, gold, bonds or freexp to a player, or take some
//!   /vehicle <nation>:<name>               get a vehicle with its crew
//! ```
//!
//! The client doesn't show a line its player writes until the server sends it back, see [`echo`]: the
//! passwords in it are hidden there, and it is never logged, whatever it says.
//!
//! Every message is from the player's own account, those of the server under its name: the client filters the
//! others, hiding emails and what is said twice.

use std::str::SplitWhitespace;
use std::io;

use tracing::info;

use wgtk::app::db::{AccountEmail, AccountId, AccountPermissions};
use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::EntityId;
use wgtk::app::login::Password;

use crate::base::chat_command::{ChatCommand, ChatCommandLine};
use crate::db::WotDatabase;

use super::chat::{ChatActionData, GarageChatAction};
use super::account::Money;
use super::player::Player;


/// The id of the channel, the same for every client, each only knowing its own. Our choice, 0 being none.
pub const SERVER_CHANNEL_ID: EntityId = EntityId(1);
/// The name of the channel, which its button shows, and of the server in it. Our choice.
const SERVER_NAME: &str = "Server";
/// What the channel says first. Our choice.
const GREETING: &str = "Write /help to see what you can ask the server.";
/// The client's `CHAT_CHANNEL_NOT_NOTIFY_MEMBERS_IN_OUT`, with which it shows no list of members.
const CHANNEL_WITHOUT_MEMBERS: i64 = 1;
/// What hides the words after a command in what the player is shown of its line.
const HIDDEN_WORDS: &str = "***";
/// The command changing the password, see [`COMMANDS`].
const PASSWORD_COMMAND: &str = "password";
/// The command showing and changing the email.
const EMAIL_COMMAND: &str = "email";
/// The command accepting a friend.
const ACCEPT_COMMAND: &str = "accept";
/// The command refusing a friend.
const REFUSE_COMMAND: &str = "refuse";
/// The command telling what is kept of the player.
const PRIVACY_COMMAND: &str = "privacy";
/// The command giving money to any player.
const GIVE_COMMAND: &str = "give";
/// The command giving a vehicle.
const VEHICLE_COMMAND: &str = "vehicle";
/// What the server keeps of a player, as `/privacy` tells it. It follows the tables of the database and what the apps log.
const PRIVACY_NOTICE: &str = "What this server keeps of you, only to let you play:\n\
    - your name, your password, hashed, and your email if you gave one\n\
    - your permissions, and when you were last connected\n\
    - your garage: money, vehicles, crews, shells and consumables\n\
    - your game's settings\n\
    - your friends, and the players you ignore\n\
    Its logs have your name and your IP address, not what you write in chats.";
/// The commands, those changing what the player has needing a permission each.
const COMMANDS: [ChatCommand; 7] = [
    ChatCommand {
        name: PASSWORD_COMMAND,
        usage: "<current> <new> <new again>",
        help: "change your password",
        permission: None,
    },
    ChatCommand {
        name: EMAIL_COMMAND,
        usage: "[<address>|remove] [<password>]",
        help: "show your email, else change or remove it, with your password",
        permission: None,
    },
    ChatCommand {
        name: ACCEPT_COMMAND,
        usage: "<name>",
        help: "be the friend of a player that asks you",
        permission: None,
    },
    ChatCommand {
        name: REFUSE_COMMAND,
        usage: "<name>",
        help: "don't be the friend of a player that asks you",
        permission: None,
    },
    ChatCommand {
        name: PRIVACY_COMMAND,
        usage: "",
        help: "what the server keeps of you, and whom to ask about it",
        permission: None,
    },
    ChatCommand {
        name: GIVE_COMMAND,
        usage: "<player> credits|gold|bonds|freexp <amount>",
        help: "give money to a player, or take some with a negative amount",
        permission: Some("garage.give"),
    },
    ChatCommand {
        name: VEHICLE_COMMAND,
        usage: "<nation>:<name>",
        help: "get a vehicle with its crew",
        permission: Some("garage.vehicle"),
    },
];


/// What a player asks the server.
#[derive(Debug)]
pub enum ServerChatRequest {
    /// The list of the commands, its text given.
    Help(String),
    /// What is kept of it.
    Privacy,
    /// Have a player that asks to be its friend as one, or not.
    AnswerFriend {
        /// The name of the player.
        name: String,
        /// Whether it accepts.
        accepts: bool,
    },
    /// Something of its account itself.
    Account(AccountRequest),
    /// Give money to a player.
    Give {
        /// The name of the player.
        name: String,
        /// How much of it, taken if negative.
        given: Money,
    },
    /// The vehicle of this name, `<nation>:<name>`.
    Vehicle(String),
}

/// What a player asks of its account, each change with its current password.
#[derive(Debug)]
pub enum AccountRequest {
    /// Change its password.
    ChangePassword {
        /// Its current password.
        current: Password,
        /// The new one.
        new: Password,
    },
    /// Show its email.
    ShowEmail,
    /// Give it an email, or another one.
    ChangeEmail {
        /// Its current password.
        password: Password,
        /// The email.
        address: String,
    },
    /// Remove its email.
    RemoveEmail {
        /// Its current password.
        password: Password,
    },
}

impl ServerChatRequest {

    /// Read a line of a player having these permissions: what it asks for, else what is wrong.
    pub fn read(line: &str, permissions: &AccountPermissions) -> Result<Self, String> {

        let Some(line) = line.strip_prefix('/') else {
            return Err("Only commands are read here, see /help".to_string());
        };

        let (name, words) = match ChatCommand::read(&COMMANDS, permissions, line)? {
            ChatCommandLine::Help(list) => return Ok(Self::Help(list)),
            ChatCommandLine::Command(name, words) => (name, words),
        };

        match name {
            PASSWORD_COMMAND => AccountRequest::read_password(words).map(Self::Account),
            EMAIL_COMMAND => AccountRequest::read_email(words).map(Self::Account),
            ACCEPT_COMMAND => Ok(Self::AnswerFriend { name: read_word(words)?, accepts: true }),
            REFUSE_COMMAND => Ok(Self::AnswerFriend { name: read_word(words)?, accepts: false }),
            PRIVACY_COMMAND => Ok(Self::Privacy),
            GIVE_COMMAND => Self::read_give(words),
            VEHICLE_COMMAND => read_word(words).map(Self::Vehicle),
            _ => Err(format!("/{name} does nothing yet")),
        }

    }

    /// Read the words after `/give`.
    fn read_give(words: SplitWhitespace<'_>) -> Result<Self, String> {

        let [name, kind, amount] = words.collect::<Vec<_>>()[..] else {
            return Err("Usage: /give <player> credits|gold|bonds|freexp <amount>".to_string());
        };

        let amount = amount.parse().map_err(|_| format!("Expected an amount, got {amount}"))?;
        let given = match kind {
            "credits" => Money::of_credits(amount),
            "gold" => Money::of_gold(amount),
            "bonds" => Money::of_bonds(amount),
            "freexp" => Money::of_free_xp(amount),
            _ => return Err(format!("Expected credits, gold, bonds or freexp, got {kind}")),
        };

        Ok(Self::Give { name: name.to_string(), given })

    }

}

impl AccountRequest {

    /// Read the words after `/password`.
    fn read_password(words: SplitWhitespace<'_>) -> Result<Self, String> {
        match words.collect::<Vec<_>>()[..] {
            [current, new, again] if new == again => {
                Ok(Self::ChangePassword { current: password(current), new: password(new) })
            }
            [_, _, _] => {
                Err("The two new passwords are not the same".to_string())
            }
            _ => {
                Err("Usage: /password <current> <new> <new again>, without spaces in them".to_string())
            }
        }
    }

    /// Read the words after `/email`.
    fn read_email(words: SplitWhitespace<'_>) -> Result<Self, String> {
        match words.collect::<Vec<_>>()[..] {
            [] => Ok(Self::ShowEmail),
            ["remove", current] => Ok(Self::RemoveEmail { password: password(current) }),
            [address, current] => Ok(Self::ChangeEmail { password: password(current), address: address.to_string() }),
            _ => Err("Usage: /email, /email <address> <password> or /email remove <password>".to_string()),
        }
    }

    /// Do it for this account, a new password having this many characters at least: what its player is told, done or
    /// refused. It is slow when it is given a password, on purpose.
    pub fn run(&self, database: &dyn WotDatabase, account_id: AccountId, password_len_min: usize) -> io::Result<String> {

        let Some(account) = database.account_record_by_id(account_id)? else {
            return Ok("Your account is no more".to_string());
        };

        let given_password = match self {
            Self::ShowEmail => None,
            Self::ChangePassword { current, .. } => Some(current),
            Self::ChangeEmail { password, .. } |
            Self::RemoveEmail { password } => Some(password),
        };

        if let Some(password) = given_password && !password.is_of(&account.password_hash)? {
            info!(%account_id, "Refused to change an account: wrong password");
            return Ok("This isn't your current password".to_string());
        }

        match self {
            Self::ShowEmail => {
                Ok(match &account.email {
                    Some(email) if email.confirmed => format!("Your email is {}", email.address),
                    Some(email) => format!("Your email is {}, not confirmed", email.address),
                    None => "You have no email: /email <address> <password> gives you one".to_string(),
                })
            }
            Self::ChangePassword { new, .. } => {
                Self::change_password(database, account_id, new, password_len_min)
            }
            Self::ChangeEmail { address, .. } => {
                Self::change_email(database, account_id, address)
            }
            Self::RemoveEmail { .. } => {
                database.account_set_email(account_id, None)?;
                info!(%account_id, "Removed the email of an account");
                Ok("You have no email anymore".to_string())
            }
        }

    }

    /// Give this account this new password, of this many characters at least. One of asterisks only is none to the
    /// login app.
    fn change_password(
        database: &dyn WotDatabase,
        account_id: AccountId,
        new: &Password,
        password_len_min: usize,
    ) -> io::Result<String> {

        if new.as_str().chars().count() < password_len_min {
            return Ok(format!("Your new password needs at least {password_len_min} characters"));
        } else if new.as_str().chars().all(|character| character == '*') {
            return Ok("Your new password can't be made of * only".to_string());
        }

        database.account_set_password(account_id, &new.hash()?)?;
        info!(%account_id, "Changed the password of an account");
        Ok("Your password is changed: type the new one the next time you log in".to_string())

    }

    /// Give this account this email, which nothing confirms yet.
    fn change_email(database: &dyn WotDatabase, account_id: AccountId, address: &str) -> io::Result<String> {

        if !AccountEmail::is_real(address) {
            return Ok(format!("{address} isn't an email"));
        }

        let email = AccountEmail { address: address.to_string(), confirmed: false };
        if !database.account_set_email(account_id, Some(&email))? {
            return Ok("Another account has this email".to_string());
        }

        info!(%account_id, "Changed the email of an account");
        Ok(format!("Your email is now {address}, not confirmed"))

    }

}

/// The actions opening the channel in a client. One that it kept from before its battle is replaced.
pub fn open_channel() -> [ChatActionData; 3] {

    let channel = wgtk::pickle!({
        "id": (i64::from(SERVER_CHANNEL_ID.0)),
        "channelName": SERVER_NAME,
        "owner": (-1),
        "ownerName": "",
        "isReadOnly": false,
        "isSystem": true,
        "isSecured": false,
        "greeting": GREETING,
        "flags": 0,
        "notifyFlags": CHANNEL_WITHOUT_MEMBERS,
    });

    [
        in_channel(ChatActionData::new(GarageChatAction::ChannelDestroyed, PickleValue::None)),
        ChatActionData::new(GarageChatAction::RequestChannels, PickleValue::List(vec![channel])),
        in_channel(ChatActionData::new(GarageChatAction::SelfEnter, PickleValue::None)),
    ]

}

/// What this player is shown of a line it wrote, the words after its command hidden if they may have a password in
/// them, those of an unknown command included, as it may be mistyped.
pub fn echo(player: &Player, line: &str) -> ChatActionData {

    let (name, words) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let has_secret = name.strip_prefix('/').is_some_and(|name| {
        name == PASSWORD_COMMAND
            || name == EMAIL_COMMAND
            || COMMANDS.iter().all(|command| command.name != name)
    });

    if has_secret && !words.is_empty() {
        message(player.id, &player.name, &format!("{name} {HIDDEN_WORDS}"))
    } else {
        message(player.id, &player.name, line)
    }

}

/// What a player is told of what is kept of it, and whom to ask about it, if known.
pub fn privacy_notice(contact: Option<&str>) -> String {
    let contact = contact.unwrap_or("who runs this server");
    format!("{PRIVACY_NOTICE}\nTo get a copy of it, or to have it deleted, ask {contact}.")
}

/// What the server answers this player, in a single message. Its lines are broken by plain `\n`, as the client's window breaks
/// them between its messages: it escapes the HTML of those it gets.
pub fn answer(player: &Player, text: &str) -> ChatActionData {
    message(player.id, SERVER_NAME, text)
}

/// A message in the channel of the client of this account, from it, under this name.
fn message(account_id: AccountId, name: &str, text: &str) -> ChatActionData {
    in_channel(ChatActionData {
        originator: account_id.0 as i64,
        originatorNickName: name.to_string(),
        ..ChatActionData::new(GarageChatAction::Broadcast, PickleValue::from(text))
    })
}

/// This action, in the channel.
fn in_channel(action: ChatActionData) -> ChatActionData {
    ChatActionData { channel: SERVER_CHANNEL_ID, ..action }
}

/// The only word after a command.
fn read_word(mut words: SplitWhitespace<'_>) -> Result<String, String> {
    match (words.next(), words.next()) {
        (Some(word), None) => Ok(word.to_string()),
        _ => Err("Expected one word after this command, see /help".to_string()),
    }
}

/// The password that this word is.
fn password(word: &str) -> Password {
    Password::new(word.to_string())
}


#[cfg(test)]
mod tests {

    use std::path::Path;

    use crate::db;

    use super::*;

    /// The text of a message.
    fn text(message: &ChatActionData) -> String {
        match &message.data.0 {
            PickleValue::Bytes(text) => String::from_utf8(text.clone()).unwrap(),
            other => panic!("not a text: {other:?}"),
        }
    }

    /// What the server answers to a line of this account, about itself.
    fn run(database: &dyn WotDatabase, account_id: AccountId, line: &str) -> String {
        match ServerChatRequest::read(line, &AccountPermissions::default()) {
            Ok(ServerChatRequest::Account(request)) => request.run(database, account_id, 8).unwrap(),
            other => panic!("no account request: {other:?}"),
        }
    }

    /// No password typed is sent back, even after a mistyped command, and nothing else is hidden.
    #[test]
    fn hidden_passwords() {

        let player = Player::new(AccountId(3), "Theo", AccountPermissions::default());
        let shown = [
            ("/password old new new", "/password ***"),
            ("/pasword old new new", "/pasword ***"),
            ("/email me@example.org old", "/email ***"),
            ("/email", "/email"),
            ("/give Theo credits 100", "/give Theo credits 100"),
            ("hello you", "hello you"),
        ];

        for (line, expected) in shown {
            let echo = echo(&player, line);
            assert_eq!(text(&echo), expected);
            assert_eq!((echo.originator, echo.channel), (3, SERVER_CHANNEL_ID));
        }

    }

    /// The debug text of a request has no password.
    #[test]
    fn undebugged_passwords() {
        let request = ServerChatRequest::read("/password secret1 secret2 secret2", &AccountPermissions::default()).unwrap();
        assert!(!format!("{request:?}").contains("secret"));
    }

    /// Everyone changes its password and email, the rest needing a permission.
    #[test]
    fn read_requests() {

        let none = AccountPermissions::default();
        let garage = ["garage.*"].into_iter().collect::<AccountPermissions>();

        assert!(matches!(ServerChatRequest::read("/email", &none), Ok(ServerChatRequest::Account(AccountRequest::ShowEmail))));
        assert!(ServerChatRequest::read("/password old new other", &none).is_err());
        assert!(ServerChatRequest::read("/password old new", &none).is_err());
        assert!(ServerChatRequest::read("hello", &none).is_err());
        assert!(matches!(ServerChatRequest::read("/privacy", &none), Ok(ServerChatRequest::Privacy)));
        assert!(matches!(
            ServerChatRequest::read("/refuse Other", &none),
            Ok(ServerChatRequest::AnswerFriend { name, accepts: false }) if name == "Other",
        ));
        assert!(ServerChatRequest::read("/accept", &none).is_err());

        assert!(ServerChatRequest::read("/give Theo credits 5", &none).is_err());
        for line in ["/give Theo credits", "/give Theo silver 5", "/give Theo credits many", "/give Theo credits 5 6"] {
            assert!(ServerChatRequest::read(line, &garage).is_err(), "{line}");
        }
        for (line, expected) in [
            ("/give Theo credits -5", Money::of_credits(-5)),
            ("/give Theo gold 6", Money::of_gold(6)),
            ("/give Theo bonds 7", Money::of_bonds(7)),
            ("/give Theo freexp 8", Money::of_free_xp(8)),
        ] {
            let request = ServerChatRequest::read(line, &garage).unwrap();
            assert!(matches!(request, ServerChatRequest::Give { name, given } if name == "Theo" && given == expected), "{line}");
        }
        assert!(matches!(ServerChatRequest::read("/vehicle uk:GB98", &garage), Ok(ServerChatRequest::Vehicle(name)) if name == "uk:GB98"));

    }

    /// An account is only changed with its password, and as the rules say.
    #[test]
    fn changed_account() {

        let database = db::open(Path::new(":memory:")).unwrap();
        let hash = password("old-password").hash().unwrap();
        let account_id = database.account_create("Theo", &hash, None).unwrap().unwrap().id;
        database.account_create("Other", &hash, Some("other@example.org")).unwrap().unwrap();

        assert_eq!(run(&*database, account_id, "/email me@example.org wrong"), "This isn't your current password");
        assert_eq!(run(&*database, account_id, "/email other@example.org old-password"), "Another account has this email");
        assert_eq!(run(&*database, account_id, "/email nothing old-password"), "nothing isn't an email");
        assert_eq!(run(&*database, account_id, "/email me@example.org old-password"), "Your email is now me@example.org, not confirmed");
        assert_eq!(run(&*database, account_id, "/email"), "Your email is me@example.org, not confirmed");
        assert_eq!(run(&*database, account_id, "/email remove old-password"), "You have no email anymore");
        assert_eq!(database.account_record_by_id(account_id).unwrap().unwrap().email, None);

        assert_eq!(run(&*database, account_id, "/password wrong new-password new-password"), "This isn't your current password");
        assert_eq!(run(&*database, account_id, "/password old-password short short"), "Your new password needs at least 8 characters");
        assert_eq!(run(&*database, account_id, "/password old-password ******** ********"), "Your new password can't be made of * only");
        assert!(run(&*database, account_id, "/password old-password new-password new-password").starts_with("Your password is changed"));
        let changed = database.account_record_by_id(account_id).unwrap().unwrap();
        assert!(password("new-password").is_of(&changed.password_hash).unwrap());

    }

}
