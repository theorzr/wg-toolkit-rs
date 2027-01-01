//! The commands players write in the chats, lines starting with `/`, which each chat has
//! its own of, see [`ChatCommand`].

use std::str::SplitWhitespace;

use wgtk::app::db::AccountPermissions;


/// The name of the command every chat has, listing the others.
const HELP_COMMAND: &str = "help";


/// A command of a chat.
#[derive(Debug)]
pub struct ChatCommand {
    /// Its name, as written after the `/`.
    pub name: &'static str,
    /// What is written after its name, empty if nothing is.
    pub usage: &'static str,
    /// What it does, for `/help`.
    pub help: &'static str,
    /// The permission a player needs to use it, none if every player may.
    pub permission: Option<&'static str>,
}

/// What a player's line asks for.
#[derive(Debug)]
pub enum ChatCommandLine<'a> {
    /// The list of the commands, its text given.
    Help(String),
    /// The command of this name, which the player may use, with the words after it.
    Command(&'static str, SplitWhitespace<'a>),
}

impl ChatCommand {

    /// Read a player's line, without its `/`, in a chat having these commands: what it
    /// asks for, else what is wrong, the player not having its permission say.
    pub fn read<'a>(commands: &[Self], permissions: &AccountPermissions, line: &'a str) -> Result<ChatCommandLine<'a>, String> {

        let mut words = line.split_whitespace();
        let Some(name) = words.next() else {
            return Err("No command after /, see /help".to_string());
        };
        if name == HELP_COMMAND {
            return Ok(ChatCommandLine::Help(Self::list(commands, permissions)));
        }

        let command = commands.iter()
            .find(|command| command.name == name)
            .ok_or_else(|| format!("Unknown command: /{name}, see /help"))?;
        if let Some(permission) = command.permission && !permissions.allows(permission) {
            return Err(format!("You may not use /{name}: it needs the permission {permission}"));
        }

        Ok(ChatCommandLine::Command(command.name, words))

    }

    /// The list of these commands a player with these permissions may use, a line each.
    fn list(commands: &[Self], permissions: &AccountPermissions) -> String {

        let mut list = format!("Commands:\n/{HELP_COMMAND}: this list");
        let allowed = commands.iter()
            .filter(|command| command.permission.is_none_or(|permission| permissions.allows(permission)));

        for command in allowed {
            let space = if command.usage.is_empty() { "" } else { " " };
            list.push_str(&format!("\n/{}{space}{}: {}", command.name, command.usage, command.help));
        }

        list

    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A chat with a command for everyone, and one needing a permission.
    const COMMANDS: [ChatCommand; 2] = [
        ChatCommand {
            name: "wave",
            usage: "<who>",
            help: "wave at someone",
            permission: None,
        },
        ChatCommand {
            name: "fly",
            usage: "",
            help: "fly away",
            permission: Some("sky.fly"),
        },
    ];

    /// A command is read with its words by those having its permission, refused to others.
    #[test]
    fn commands_by_permission() {

        let none = AccountPermissions::default();
        let sky = ["sky.*"].into_iter().collect::<AccountPermissions>();

        let Ok(ChatCommandLine::Command("wave", words)) = ChatCommand::read(&COMMANDS, &none, "wave at  me") else {
            panic!("no command")
        };
        assert_eq!(words.collect::<Vec<_>>(), ["at", "me"]);

        assert!(ChatCommand::read(&COMMANDS, &sky, "fly").is_ok());
        let refused = ChatCommand::read(&COMMANDS, &none, "fly").unwrap_err();
        assert_eq!(refused, "You may not use /fly: it needs the permission sky.fly");

        assert!(ChatCommand::read(&COMMANDS, &sky, "jump").is_err());
        assert!(ChatCommand::read(&COMMANDS, &sky, "").is_err());

    }

    /// The help lists only the commands a player may use.
    #[test]
    fn help_by_permission() {

        let none = AccountPermissions::default();
        let sky = ["sky.*"].into_iter().collect::<AccountPermissions>();

        let Ok(ChatCommandLine::Help(list)) = ChatCommand::read(&COMMANDS, &none, "help") else {
            panic!("no help")
        };
        assert_eq!(list, "Commands:\n/help: this list\n/wave <who>: wave at someone");

        let Ok(ChatCommandLine::Help(list)) = ChatCommand::read(&COMMANDS, &sky, "help") else {
            panic!("no help")
        };
        assert!(list.ends_with("\n/fly: fly away"));

    }

}
