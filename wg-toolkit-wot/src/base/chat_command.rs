//! The commands players write in the chats, lines starting with `/`, which each chat has
//! its own of, see [`ChatCommand`].

use std::str::SplitWhitespace;

use wgtk::db::AccountRole;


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
    /// The least role a player needs to use it.
    pub role: AccountRole,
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
    /// asks for, else what is wrong, the player's role not allowing it say.
    pub fn read<'a>(commands: &[Self], role: AccountRole, line: &'a str) -> Result<ChatCommandLine<'a>, String> {

        let mut words = line.split_whitespace();
        let Some(name) = words.next() else {
            return Err("No command after /, see /help".to_string());
        };
        if name == HELP_COMMAND {
            return Ok(ChatCommandLine::Help(Self::list(commands, role)));
        }

        let command = commands.iter()
            .find(|command| command.name == name)
            .ok_or_else(|| format!("Unknown command: /{name}, see /help"))?;
        if role < command.role {
            return Err(format!("You may not use /{name}: it needs the {} role, yours is {role}", command.role));
        }

        Ok(ChatCommandLine::Command(command.name, words))

    }

    /// The list of these commands a player of this role may use, a line each.
    fn list(commands: &[Self], role: AccountRole) -> String {

        let mut list = format!("Commands:\n/{HELP_COMMAND}: this list");
        for command in commands.iter().filter(|command| role >= command.role) {
            let space = if command.usage.is_empty() { "" } else { " " };
            list.push_str(&format!("\n/{}{space}{}: {}", command.name, command.usage, command.help));
        }

        list

    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A chat with a command for each role.
    const COMMANDS: [ChatCommand; 2] = [
        ChatCommand {
            name: "wave",
            usage: "<who>",
            help: "wave at someone",
            role: AccountRole::Default,
        },
        ChatCommand {
            name: "fly",
            usage: "",
            help: "fly away",
            role: AccountRole::Admin,
        },
    ];

    /// A command is read with its words by those having its role, refused to others.
    #[test]
    fn commands_by_role() {

        let Ok(ChatCommandLine::Command("wave", words)) = ChatCommand::read(&COMMANDS, AccountRole::Default, "wave at  me") else {
            panic!("no command")
        };
        assert_eq!(words.collect::<Vec<_>>(), ["at", "me"]);

        assert!(ChatCommand::read(&COMMANDS, AccountRole::Admin, "fly").is_ok());
        let refused = ChatCommand::read(&COMMANDS, AccountRole::Default, "fly").unwrap_err();
        assert_eq!(refused, "You may not use /fly: it needs the admin role, yours is default");

        assert!(ChatCommand::read(&COMMANDS, AccountRole::Admin, "jump").is_err());
        assert!(ChatCommand::read(&COMMANDS, AccountRole::Admin, "").is_err());

    }

    /// The help lists only the commands a player may use.
    #[test]
    fn help_by_role() {

        let Ok(ChatCommandLine::Help(list)) = ChatCommand::read(&COMMANDS, AccountRole::Default, "help") else {
            panic!("no help")
        };
        assert_eq!(list, "Commands:\n/help: this list\n/wave <who>: wave at someone");

        let Ok(ChatCommandLine::Help(list)) = ChatCommand::read(&COMMANDS, AccountRole::Admin, "help") else {
            panic!("no help")
        };
        assert!(list.ends_with("\n/fly: fly away"));

    }

}
