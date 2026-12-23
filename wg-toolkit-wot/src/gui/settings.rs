//! What the window keeps between runs: the game's directory and how the server is run,
//! and the arguments of this program it makes of them.

use std::path::{Path, PathBuf};
use std::ffi::OsString;
use std::iter;

use serde::{Deserialize, Serialize};
use clap::Parser;

use crate::Cli;


/// The game's directories tried when none is set, from each drive's root on Windows, from
/// the home directory elsewhere. Our choice, where its installer and the Game Center put
/// it by default.
const GAME_DIR_CANDIDATES: &[&str] = &[
    "Games/World_of_Tanks_EU",
    "Games/World_of_Tanks_NA",
    "Games/World_of_Tanks_ASIA",
    "Games/World_of_Tanks",
    "World_of_Tanks_EU",
    "World_of_Tanks",
];

/// The port of the login app, its default bind's, kept when open to the local network.
pub const LOGIN_PORT: u16 = 20016;

/// Where the apps are bound when open to the local network: every interface, on the ports
/// they default to. Our choice.
const LAN_LOGIN_APP: &str = "0.0.0.0:20016";
/// Where the base app is bound when open to the local network, as `LAN_LOGIN_APP`.
const LAN_BASE_APP: &str = "0.0.0.0:20017";
/// Where the development base apps are bound when open to the local network, as
/// `LAN_LOGIN_APP`, one port each.
const LAN_DEV_BASE_APPS: &str = "0.0.0.0:20017-20020";


/// How the window runs the server, a command of this program's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ServerMode {
    /// `server`: a login app and a base app.
    #[default]
    Server,
    /// `dev`: a login app, and base apps from every new build.
    Dev,
    /// `proxy`: a proxy of the real server.
    Proxy,
}

impl ServerMode {

    /// Every mode, in the order the window lists them.
    pub const ALL: [Self; 3] = [Self::Server, Self::Dev, Self::Proxy];

    /// The mode's name in the window.
    pub fn label(self) -> &'static str {
        match self {
            Self::Server => "Server",
            Self::Dev => "Dev",
            Self::Proxy => "Proxy",
        }
    }

    /// What the mode runs, in a sentence.
    pub fn description(self) -> &'static str {
        match self {
            Self::Server => "A login app and a base app, to play on.",
            Self::Dev => "A login app, and a new base app from every new build of this program.",
            Self::Proxy => "A proxy of the real server, logging what the client and the server exchange.",
        }
    }

}

/// The window's settings, kept between runs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiSettings {
    /// The game's directory.
    pub game_dir: String,
    /// How the server is run.
    pub mode: ServerMode,
    /// The vehicles given to the account, `--give-vehicle`, one per line or comma.
    pub vehicles: String,
    /// The maps of random battles, `--map`, one per line or comma, every map if none.
    pub maps: String,
    /// How many vehicles each team has, `--team-size`.
    pub team_size: u32,
    /// Put the players in the first team, `--same-team`.
    pub same_team: bool,
    /// Start battles with every gun loaded, `--start-loaded`.
    pub start_loaded: bool,
    /// Bind the apps to every interface, so that the local network's clients reach them.
    pub lan: bool,
    /// The real login app the proxy forwards to, `--real-login-app`.
    pub real_login_app: String,
    /// Where the proxy records its capture, `--capture`, none if empty.
    pub capture: String,
    /// How the client mod's build runs Python 2.7, its `WGTK_PY27`, its default if empty.
    pub python27: String,
    /// The login app's private key, `--priv-key-path`, none if empty: the login requests
    /// are then not encrypted. Set from the key pair the window found as it opened.
    #[serde(skip)]
    pub priv_key_path: String,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            game_dir: String::new(),
            mode: ServerMode::Server,
            vehicles: String::new(),
            maps: String::new(),
            team_size: 1,
            same_team: false,
            start_loaded: false,
            lan: false,
            real_login_app: String::new(),
            capture: String::new(),
            python27: String::new(),
            priv_key_path: String::new(),
        }
    }
}

impl GuiSettings {

    /// What is wrong with the game's directory, if anything.
    pub fn game_dir_problem(&self) -> Option<&'static str> {

        if self.game_dir.trim().is_empty() {
            return Some("No game directory: set it, or detect it.");
        }

        if is_game_dir(Path::new(self.game_dir.trim())) {
            None
        } else {
            Some("Not the game's directory: it has no `res` folder.")
        }

    }

    /// The arguments of this program, after its name, running the server.
    pub fn server_args(&self) -> Vec<OsString> {

        let mut args = vec![
            OsString::from("--game-dir"),
            OsString::from(self.game_dir.trim()),
        ];

        match self.mode {
            ServerMode::Server => {
                args.push(OsString::from("server"));
                args.extend(self.login_args());
                if self.lan {
                    args.extend([
                        "--bind-login-app",
                        LAN_LOGIN_APP,
                        "--bind-base-app",
                        LAN_BASE_APP,
                    ].map(OsString::from));
                }
                args.push(OsString::from("--"));
                args.extend(self.base_args());
            }
            ServerMode::Dev => {
                args.push(OsString::from("dev"));
                args.extend(self.login_args());
                if self.lan {
                    args.extend([
                        "--bind-login-app",
                        LAN_LOGIN_APP,
                        "--bind-base-app",
                        LAN_DEV_BASE_APPS,
                    ].map(OsString::from));
                }
                args.push(OsString::from("--"));
                args.extend(self.base_args());
            }
            ServerMode::Proxy => {
                args.push(OsString::from("proxy"));
                args.extend(self.login_args());
                args.push(OsString::from("--real-login-app"));
                args.push(OsString::from(self.real_login_app.trim()));
                if !self.capture.trim().is_empty() {
                    args.extend([OsString::from("--capture"), OsString::from(self.capture.trim())]);
                }
            }
        }

        args

    }

    /// Why this program would refuse the server's arguments, if it would.
    pub fn server_args_problem(&self) -> Option<String> {
        Cli::try_parse_from(iter::once(OsString::from("wot")).chain(self.server_args()))
            .err()
            .map(|e| e.render().to_string().lines().next().unwrap_or_default().to_string())
    }

    /// The command running the server, as typed in a terminal.
    pub fn server_command(&self) -> String {
        iter::once(String::from("wot"))
            .chain(self.server_args().iter().map(|arg| shell_word(&arg.to_string_lossy())))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The login app's arguments: its private key, if any.
    fn login_args(&self) -> Vec<OsString> {
        if self.priv_key_path.is_empty() {
            Vec::new()
        } else {
            vec![OsString::from("--priv-key-path"), OsString::from(&self.priv_key_path)]
        }
    }

    /// The arguments of the base apps, after `--`.
    fn base_args(&self) -> Vec<OsString> {

        let mut args = Vec::new();
        for vehicle in entries(&self.vehicles) {
            args.extend([OsString::from("--give-vehicle"), OsString::from(vehicle)]);
        }
        for map in entries(&self.maps) {
            args.extend([OsString::from("--map"), OsString::from(map)]);
        }

        args.extend([OsString::from("--team-size"), OsString::from(self.team_size.to_string())]);
        if self.same_team {
            args.push(OsString::from("--same-team"));
        }
        if self.start_loaded {
            args.push(OsString::from("--start-loaded"));
        }

        args

    }

}

/// The game's directory found where it is installed by default, if any.
pub fn detect_game_dir() -> Option<PathBuf> {
    game_dir_roots()
        .flat_map(|root| {
            GAME_DIR_CANDIDATES.iter()
                .map(move |candidate| candidate.split('/').fold(root.clone(), |dir, name| dir.join(name)))
        })
        .find(|dir| is_game_dir(dir))
}

/// The directories the game's default directories are under.
#[cfg(windows)]
fn game_dir_roots() -> impl Iterator<Item = PathBuf> {
    (b'C'..=b'Z').map(|drive| PathBuf::from(format!("{}:\\", drive as char)))
}

/// The directories the game's default directories are under.
#[cfg(not(windows))]
fn game_dir_roots() -> impl Iterator<Item = PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).into_iter()
}

/// Whether this directory is the game's, its resources in its `res` folder.
fn is_game_dir(dir: &Path) -> bool {
    dir.join("res").is_dir()
}

/// The entries of a list, one per line or comma.
fn entries(list: &str) -> impl Iterator<Item = &str> {
    list.split(['\n', ','])
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
}

/// An argument as typed in a terminal, quoted if it has spaces.
fn shell_word(arg: &str) -> String {
    if arg.is_empty() || arg.contains(' ') { format!("\"{arg}\"") } else { arg.to_string() }
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn server_args_parse() {

        let mut settings = GuiSettings {
            game_dir: String::from("C:\\Games\\World_of_Tanks_EU"),
            vehicles: String::from("uk:GB98_T95_FV4201_Chieftain,\nfrance:F18_Bat_Chatillon25t"),
            maps: String::from("02_malinovka"),
            team_size: 3,
            lan: true,
            ..GuiSettings::default()
        };
        assert_eq!(settings.server_args_problem(), None);
        assert!(settings.server_command().contains("--give-vehicle france:F18_Bat_Chatillon25t"));

        settings.mode = ServerMode::Dev;
        settings.priv_key_path = String::from("C:\\Users\\Player\\loginapp.key");
        assert_eq!(settings.server_args_problem(), None);
        assert!(settings.server_command().contains("dev --priv-key-path"));

        settings.mode = ServerMode::Proxy;
        assert!(settings.server_args_problem().is_some());
        settings.real_login_app = String::from("127.0.0.1:20016");
        assert_eq!(settings.server_args_problem(), None);

    }

}
