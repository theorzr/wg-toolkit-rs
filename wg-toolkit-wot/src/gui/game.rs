//! What the window reads and writes in the game's directory: its version, whether the
//! client mod is installed, and our server in the mod's server list.

use std::path::{Path, PathBuf};
use std::{fs, io};

use serde_json::{json, Value};


/// The client mod's id, its files named `<id>_<version>.wotmod`, as its `build.py` has
/// it.
const MOD_ID: &str = "wgtk";
/// The client mod's server list, in the game's directory, as its `servers.py` has it.
const SERVERS_FILE: &str = "res_mods/wgtk/servers.json";
/// The address of the server running on this computer, the login app's default bind.
const LOCAL_SERVER: &str = "127.0.0.1:20016";
/// The name of the server running on this computer in the game's server list. Our
/// choice.
const LOCAL_SERVER_NAME: &str = "Local";
/// The game's program, in its directory.
const GAME_EXE: &str = "WorldOfTanks.exe";


/// What the window knows of the game's directory.
#[derive(Debug, Clone, Default)]
pub struct GameStatus {
    /// The game's version, as its `mods` folders are named, if read.
    version: Option<String>,
    /// Whether the client mod is installed for this version.
    mod_installed: bool,
    /// Whether the server running on this computer is in the client mod's server list,
    /// with the login app's public key.
    server_listed: bool,
}

impl GameStatus {

    /// Read what the window knows of the game in this directory, the login app having
    /// this public key, if any.
    pub fn read(game_dir: &Path, public_key: Option<&str>) -> Self {

        let version = game_version(game_dir);
        let mod_installed = version.as_deref()
            .is_some_and(|version| mod_installed(&game_dir.join("mods").join(version)));
        let server_listed = read_servers(game_dir)
            .and_then(|servers| servers.into_iter().find(|server| server["address"].as_str() == Some(LOCAL_SERVER)))
            .is_some_and(|server| same_key(server["public_key"].as_str(), public_key));

        Self { version, mod_installed, server_listed }

    }

    /// The game's version, if read.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// Whether the client mod is installed for the game's version.
    pub fn mod_installed(&self) -> bool {
        self.mod_installed
    }

    /// Whether the server running on this computer is in the client mod's server list,
    /// with the login app's public key.
    pub fn server_listed(&self) -> bool {
        self.server_listed
    }

}

/// The name of the server running on this computer in the game's server list.
pub fn local_server_name() -> &'static str {
    LOCAL_SERVER_NAME
}

/// Add the server running on this computer to the client mod's server list in this
/// game's directory, with the login app's public key if any, keeping the servers it has,
/// or give it this key if it is there.
pub fn add_local_server(game_dir: &Path, public_key: Option<&str>) -> io::Result<()> {

    let path = game_dir.join(SERVERS_FILE);
    let mut servers = read_servers(game_dir).unwrap_or_default();
    let listed = servers.iter_mut().find(|server| server["address"].as_str() == Some(LOCAL_SERVER));

    match listed {
        Some(Value::Object(server)) => {
            match public_key {
                Some(public_key) => server.insert(String::from("public_key"), Value::from(public_key)),
                None => server.remove("public_key"),
            };
        }
        Some(_) |
        None => {
            servers.retain(|server| server["address"].as_str() != Some(LOCAL_SERVER));
            let mut server = json!({
                "short_name": LOCAL_SERVER_NAME,
                "name": "Local (wg-toolkit)",
                "address": LOCAL_SERVER,
            });
            if let Some(public_key) = public_key {
                server["public_key"] = Value::from(public_key);
            }
            servers.push(server);
        }
    }

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }

    let text = serde_json::to_string_pretty(&json!({ "servers": servers }))
        .map_err(io::Error::other)?;
    fs::write(path, text)

}

/// The game's program in this directory, if there.
pub fn game_exe(game_dir: &Path) -> Option<PathBuf> {
    Some(game_dir.join(GAME_EXE)).filter(|exe| exe.is_file())
}

/// Whether these public keys are the same, both PEM however their lines are laid out, or
/// both none.
fn same_key(listed: Option<&str>, public_key: Option<&str>) -> bool {

    let listed = listed.map(|key| key.split_whitespace().collect::<String>()).filter(|key| !key.is_empty());
    let public_key = public_key.map(|key| key.split_whitespace().collect::<String>());

    listed == public_key

}

/// The game's version in this directory, `2.4.1.1` say, from its `version.xml`'s
/// `<version> v.2.4.1.1 #1018 </version>`, as the client mod's `build.py` reads it.
fn game_version(game_dir: &Path) -> Option<String> {

    let text = fs::read(game_dir.join("version.xml")).ok()?;
    let text = String::from_utf8_lossy(&text);
    let after = text.split_once("<version>")?.1.trim_start().strip_prefix("v.")?;
    let version = after.chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>();

    Some(version).filter(|version| !version.is_empty())

}

/// Whether this mods folder has a build of the client mod, `wgtk_<version>.wotmod`.
fn mod_installed(mods_dir: &Path) -> bool {

    let Ok(entries) = fs::read_dir(mods_dir) else { return false };
    entries
        .filter_map(Result::ok)
        .any(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            name.strip_prefix(MOD_ID)
                .and_then(|rest| rest.strip_prefix('_'))
                .and_then(|rest| rest.strip_suffix(".wotmod"))
                .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
        })

}

/// The servers of the client mod's server list in this game's directory, if it can be
/// read.
fn read_servers(game_dir: &Path) -> Option<Vec<Value>> {

    let text = fs::read_to_string(game_dir.join(SERVERS_FILE)).ok()?;
    let config = serde_json::from_str::<Value>(&text).ok()?;

    config["servers"].as_array().cloned()

}


#[cfg(test)]
mod tests {

    use std::env;

    use super::*;

    #[test]
    fn local_server_added_once() {

        let game_dir = env::temp_dir().join(format!("wgtk-gui-test-{}", std::process::id()));
        fs::create_dir_all(game_dir.join("mods/2.4.2.2")).unwrap();
        fs::write(game_dir.join("version.xml"), "<version.xml>\n\t<version> v.2.4.2.2 #1018 </version>\n</version.xml>").unwrap();
        fs::write(game_dir.join("mods/2.4.2.2/wgtk_0.5.0.wotmod"), "").unwrap();

        let status = GameStatus::read(&game_dir, None);
        assert_eq!(status.version(), Some("2.4.2.2"));
        assert!(status.mod_installed());
        assert!(!status.server_listed());

        add_local_server(&game_dir, None).unwrap();
        add_local_server(&game_dir, None).unwrap();
        assert!(GameStatus::read(&game_dir, None).server_listed());
        assert_eq!(read_servers(&game_dir).unwrap().len(), 1);

        let key = "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n";
        assert!(!GameStatus::read(&game_dir, Some(key)).server_listed());
        add_local_server(&game_dir, Some(key)).unwrap();
        assert!(GameStatus::read(&game_dir, Some("-----BEGIN PUBLIC KEY----- AAAA -----END PUBLIC KEY-----")).server_listed());
        assert!(!GameStatus::read(&game_dir, None).server_listed());
        assert_eq!(read_servers(&game_dir).unwrap().len(), 1);

        fs::remove_dir_all(&game_dir).unwrap();

    }

}
