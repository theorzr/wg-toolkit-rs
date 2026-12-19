//! The window's consoles: one for the window itself, one per setup step it runs, one for
//! the server, and one per app the server runs, its login app and its base apps, told
//! apart by the name each app writes before its lines, see `AppLogFormat`.

use std::time::{SystemTime, UNIX_EPOCH};
use std::collections::VecDeque;
use std::sync::Mutex;


/// How many lines a console keeps, the oldest going first. Our choice.
const CONSOLE_LINES: usize = 5000;
/// The key of the window's own console.
pub const LAUNCHER_CONSOLE: &str = "launcher";
/// The key of the server's console, its apps' consoles under it, `server/<name>`.
pub const SERVER_CONSOLE: &str = "server";
/// The name the server's own lines are written after, as `cluster::run` names them.
const CLUSTER_NAME: &str = "cluster";
/// The name the development manager's lines are written after, as `cluster::dev` names
/// them.
const DEV_MANAGER_NAME: &str = "dev";


/// The level of a line, as tracing writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    /// `TRACE`.
    Trace,
    /// `DEBUG`.
    Debug,
    /// `INFO`.
    Info,
    /// `WARN`.
    Warn,
    /// `ERROR`.
    Error,
}

impl LogLevel {

    /// The level written as this word, if any.
    fn from_word(word: &str) -> Option<Self> {
        match word {
            "TRACE" => Some(Self::Trace),
            "DEBUG" => Some(Self::Debug),
            "INFO" => Some(Self::Info),
            "WARN" => Some(Self::Warn),
            "ERROR" => Some(Self::Error),
            _ => None,
        }
    }

    /// The level as the console writes it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }

}

/// A line of a console.
#[derive(Debug, Clone)]
pub struct ConsoleLine {
    /// When it was written, `HH:MM:SS` in UTC, if it says.
    time: Option<String>,
    /// Its level, if it has one.
    level: Option<LogLevel>,
    /// Where it was written from, its module and its spans, if it says.
    target: String,
    /// What it says.
    message: String,
    /// Whether it separates two runs of the console's process.
    separator: bool,
}

impl ConsoleLine {

    /// A line read from a process, without its app's name, as tracing's default format
    /// writes it, `2026-12-19T18:30:07.132715Z  INFO wot::login: Running on: …`, or any
    /// other text. One without a level is an error if this says so.
    fn parse(text: &str, unleveled_error: bool) -> Self {

        let mut words = text.split_whitespace();
        let time = words.next()
            .filter(|word| word.len() >= 19 && word.as_bytes()[10] == b'T' && word.ends_with('Z'))
            .map(|word| word[11..19].to_string());
        let level = time.as_ref().and_then(|_| words.next()).and_then(LogLevel::from_word);

        let Some(level) = level else {
            let level = if unleveled_error { Some(LogLevel::Error) } else { None };
            return Self { time: None, level, target: String::new(), message: text.to_string(), separator: false };
        };

        // The rest is its targets, words without spaces, each before ": ", then its message.
        let rest = text.split_once(level.label()).map_or("", |split| split.1).trim_start();
        let mut target_len = 0;
        while let Some(colon) = rest[target_len..].find(": ") {
            let head = &rest[target_len..target_len + colon];
            if head.is_empty() || head.contains(' ') {
                break;
            }
            target_len += colon + 2;
        }

        Self {
            time,
            level: Some(level),
            target: rest[..target_len].trim_end_matches([':', ' ']).to_string(),
            message: rest[target_len..].to_string(),
            separator: false,
        }

    }

    /// A line of the window's own, at this level.
    fn launcher(level: LogLevel, message: &str) -> Self {
        Self {
            time: Some(utc_clock()),
            level: Some(level),
            target: String::new(),
            message: message.to_string(),
            separator: false,
        }
    }

    /// A line separating two runs of a console's process.
    fn run_separator(message: String) -> Self {
        Self { time: Some(utc_clock()), level: None, target: String::new(), message, separator: true }
    }

    /// When it was written, `HH:MM:SS` in UTC, if it says.
    pub fn time(&self) -> Option<&str> {
        self.time.as_deref()
    }

    /// Its level, if it has one.
    pub fn level(&self) -> Option<LogLevel> {
        self.level
    }

    /// Where it was written from, empty if it doesn't say.
    pub fn target(&self) -> &str {
        &self.target
    }

    /// What it says.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether it separates two runs of the console's process.
    pub fn is_separator(&self) -> bool {
        self.separator
    }

    /// The line as one text.
    pub fn text(&self) -> String {
        [
            self.time.as_deref().unwrap_or_default(),
            self.level.map_or("", LogLevel::label),
            &self.target,
            &self.message,
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
    }

}

/// What a console's process is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsoleState {
    /// Nothing ran in it yet, or it is the window's own.
    Idle,
    /// Its process runs, with this id, since this time, `HH:MM:SS` in UTC.
    Running { pid: Option<u32>, since: String },
    /// Its process exited, successfully or not, as said, at this time.
    Exited { success: bool, status: String, at: String },
    /// Its process was stopped by the window, at this time.
    Stopped { at: String },
}

/// A console.
#[derive(Debug)]
pub struct Console {
    /// Its key, `server/20017` say.
    key: String,
    /// Its title.
    title: String,
    /// What its process is, in a sentence.
    description: String,
    /// The command its process runs, if known.
    command: Option<String>,
    /// What its process is doing.
    state: ConsoleState,
    /// Its lines, the oldest first.
    lines: VecDeque<ConsoleLine>,
    /// How many of its lines are errors.
    errors: usize,
    /// How many of its lines are warnings.
    warnings: usize,
}

impl Console {

    /// An empty console.
    fn new(key: &str, title: &str, description: &str) -> Self {
        Self {
            key: key.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            command: None,
            state: ConsoleState::Idle,
            lines: VecDeque::new(),
            errors: 0,
            warnings: 0,
        }
    }

    /// Its key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Its title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// What its process is, in a sentence.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The command its process runs, if known.
    pub fn command(&self) -> Option<&str> {
        self.command.as_deref()
    }

    /// What its process is doing.
    pub fn state(&self) -> &ConsoleState {
        &self.state
    }

    /// Its lines, the oldest first.
    pub fn lines(&self) -> &VecDeque<ConsoleLine> {
        &self.lines
    }

    /// How many of its lines are errors.
    pub fn errors(&self) -> usize {
        self.errors
    }

    /// How many of its lines are warnings.
    pub fn warnings(&self) -> usize {
        self.warnings
    }

    /// Add a line, the oldest going if it has too many.
    fn push(&mut self, line: ConsoleLine) {

        if self.lines.len() == CONSOLE_LINES {
            self.lines.pop_front();
        }

        match line.level {
            Some(LogLevel::Error) => self.errors += 1,
            Some(LogLevel::Warn) => self.warnings += 1,
            _ => {}
        }

        self.lines.push_back(line);

    }

}

/// Where the lines of a process go: its console, and for the server, the console of the
/// app each line is written by.
#[derive(Debug, Clone)]
pub struct ConsoleRoute {
    /// The process's console's key.
    key: String,
    /// The process's console's title.
    title: String,
    /// What the process is, in a sentence.
    description: String,
    /// The server's apps, if the process is the server.
    server: Option<ServerApps>,
}

/// How the server's apps are named, to title their consoles.
#[derive(Debug, Clone)]
struct ServerApps {
    /// The login app's name, its port.
    login_name: String,
    /// What the apps below the login app are, `Base app` say.
    below_title: &'static str,
    /// What the apps below the login app do, in a sentence.
    below_description: &'static str,
}

/// A line routed to its console.
struct RoutedLine<'a> {
    /// The console's key.
    key: String,
    /// The console's title.
    title: String,
    /// What the console's process is, in a sentence.
    description: String,
    /// The line, without its app's name.
    text: &'a str,
}

impl ConsoleRoute {

    /// Every line to this console.
    pub fn single(key: &str, title: &str, description: &str) -> Self {
        Self { key: key.to_string(), title: title.to_string(), description: description.to_string(), server: None }
    }

    /// The server's lines, its login app's bound on this port, the apps below it these.
    pub fn server(login_port: u16, below_title: &'static str, below_description: &'static str) -> Self {
        Self {
            key: SERVER_CONSOLE.to_string(),
            title: String::from("Server"),
            description: String::from("Starts the login app and the apps below it, and stops them with it."),
            server: Some(ServerApps {
                login_name: login_port.to_string(),
                below_title,
                below_description,
            }),
        }
    }

    /// The process's console's key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The console of a line, and the line without its app's name.
    fn route<'a>(&self, line: &'a str) -> RoutedLine<'a> {

        let own = RoutedLine {
            key: self.key.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            text: line,
        };

        let Some(server) = &self.server else { return own };
        let Some(name_text) = line.strip_prefix('[').and_then(|rest| rest.split_once("] ")) else { return own };
        let name = name_text.0;
        if name == CLUSTER_NAME {
            return RoutedLine { text: name_text.1, ..own };
        }

        let title =
            if name == server.login_name {
                format!("Login app :{name}")
            } else if name == DEV_MANAGER_NAME {
                String::from("Dev manager")
            } else {
                format!("{} :{name}", server.below_title)
            };
        let description =
            if name == server.login_name {
                "Where the game logs in, before handing the player over to a base app."
            } else if name == DEV_MANAGER_NAME {
                "Starts a base app from every new build of this program, as players come."
            } else {
                server.below_description
            };

        RoutedLine {
            key: format!("{}/{name}", self.key),
            title,
            description: description.to_string(),
            text: name_text.1,
        }

    }

}

/// The window's consoles, shared with the threads reading its processes' output.
#[derive(Debug)]
pub struct GuiConsoles {
    /// The consoles, in the order they were opened, the window's own first.
    consoles: Mutex<Vec<Console>>,
}

impl Default for GuiConsoles {
    fn default() -> Self {
        let launcher = Console::new(LAUNCHER_CONSOLE, "Launcher", "What this window did, and why it failed when it did.");
        Self { consoles: Mutex::new(vec![launcher]) }
    }
}

impl GuiConsoles {

    /// Write a line of the window's own, at this level.
    pub fn launcher(&self, level: LogLevel, message: &str) {
        let mut consoles = self.consoles.lock().unwrap();
        console_mut(&mut consoles, LAUNCHER_CONSOLE, "Launcher", "").push(ConsoleLine::launcher(level, message));
    }

    /// Mark the console of this route as running this command, as this process.
    pub fn started(&self, route: &ConsoleRoute, command: &str, pid: u32) {

        let mut consoles = self.consoles.lock().unwrap();
        let console = console_mut(&mut consoles, &route.key, &route.title, &route.description);
        let since = utc_clock();

        if !console.lines.is_empty() {
            console.push(ConsoleLine::run_separator(format!("Started again, as process {pid}")));
        }

        console.command = Some(command.to_string());
        console.state = ConsoleState::Running { pid: Some(pid), since };

    }

    /// Write a line read from the process of this route, on its standard error if this
    /// says so, into its console, or its app's.
    pub fn push(&self, route: &ConsoleRoute, line: &str, from_stderr: bool) {

        let line = clean_line(line);
        let routed = route.route(&line);
        let unleveled_error = from_stderr && route.server.is_some();
        let mut consoles = self.consoles.lock().unwrap();
        let console = console_mut(&mut consoles, &routed.key, &routed.title, &routed.description);

        if console.state == ConsoleState::Idle && routed.key != route.key {
            console.state = ConsoleState::Running { pid: None, since: utc_clock() };
        }

        console.push(ConsoleLine::parse(routed.text, unleveled_error));

    }

    /// Mark the console of this route, and its apps', as exited, successfully or not, as
    /// said, unless the window stopped it, as this says.
    pub fn exited(&self, route: &ConsoleRoute, success: bool, status: &str, stopped: bool) {

        let at = utc_clock();
        let apps_prefix = format!("{}/", route.key);
        let mut consoles = self.consoles.lock().unwrap();
        for console in consoles.iter_mut() {
            let of_route = console.key == route.key || console.key.starts_with(&apps_prefix);
            if of_route && matches!(console.state, ConsoleState::Running { .. }) {
                console.state =
                    if stopped {
                        ConsoleState::Stopped { at: at.clone() }
                    } else {
                        ConsoleState::Exited { success, status: status.to_string(), at: at.clone() }
                    };
            }
        }

    }

    /// Give the consoles to this function.
    pub fn with_consoles<R>(&self, f: impl FnOnce(&[Console]) -> R) -> R {
        f(&self.consoles.lock().unwrap())
    }

    /// The lines of this console in one text, one per line.
    pub fn text(&self, key: &str) -> String {
        self.with_consoles(|consoles| {
            consoles.iter()
                .find(|console| console.key == key)
                .map(|console| console.lines.iter().map(ConsoleLine::text).collect::<Vec<_>>().join("\n"))
                .unwrap_or_default()
        })
    }

    /// Remove every line of this console.
    pub fn clear(&self, key: &str) {

        let mut consoles = self.consoles.lock().unwrap();
        if let Some(console) = consoles.iter_mut().find(|console| console.key == key) {
            console.lines.clear();
            console.errors = 0;
            console.warnings = 0;
        }

    }

}

/// The console of this key, opened with this title and description if missing.
fn console_mut<'a>(consoles: &'a mut Vec<Console>, key: &str, title: &str, description: &str) -> &'a mut Console {

    let index = match consoles.iter().position(|console| console.key == key) {
        Some(index) => index,
        None => {
            consoles.push(Console::new(key, title, description));
            consoles.len() - 1
        }
    };

    &mut consoles[index]

}

/// A line read from a process without its terminal's colors, and only its last state when
/// it was redrawn in place, as progress bars are, after carriage returns.
fn clean_line(line: &str) -> String {

    let last_state = line.trim_end_matches(['\r', '\n']).rsplit('\r').next().unwrap_or_default();
    let mut cleaned = String::with_capacity(last_state.len());
    let mut chars = last_state.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            cleaned.push(c);
        } else if chars.next() == Some('[') {
            // A control sequence ends with its first byte in `@`..=`~`.
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }

    cleaned

}

/// The time now, `HH:MM:SS` in UTC, as tracing writes it.
fn utc_clock() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs()) % 86_400;
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn server_lines_routed_to_their_app() {

        let consoles = GuiConsoles::default();
        let route = ConsoleRoute::server(20016, "Base app", "Your garage and battles.");
        consoles.started(&route, "wot server", 42);
        consoles.push(&route, "[cluster] 2026-12-19T18:30:07.132715Z  INFO wot::child: Started an app name=\"20016\" pid=31016", false);
        consoles.push(&route, "[20016] 2026-12-19T18:30:07.171342Z  INFO login: wot::login::server: Running on: 127.0.0.1:20016", false);
        consoles.push(&route, "[20017] 2026-12-19T18:30:08.100642Z ERROR wgtk::script::load: Failed to read: x", false);
        consoles.push(&route, "The game's directory is required", true);


        consoles.with_consoles(|consoles| {

            let titles = consoles.iter().map(Console::title).collect::<Vec<_>>();
            assert_eq!(titles, ["Launcher", "Server", "Login app :20016", "Base app :20017"]);

            let login = &consoles[2].lines()[0];
            assert_eq!(login.time(), Some("18:30:07"));
            assert_eq!(login.level(), Some(LogLevel::Info));
            assert_eq!(login.target(), "login: wot::login::server");
            assert_eq!(login.message(), "Running on: 127.0.0.1:20016");

            assert_eq!(consoles[1].errors(), 1);
            assert_eq!(consoles[3].errors(), 1);

        });

        let step = ConsoleRoute::single("step", "Step", "A step.");
        consoles.push(&step, "\x1b[32mprogress 10%\rprogress 100%\x1b[0m\r\n", false);
        assert_eq!(consoles.text("step"), "progress 100%");

        consoles.exited(&route, false, "exit code: 1", false);
        consoles.with_consoles(|consoles| {
            assert!(consoles[1..4].iter().all(|console| matches!(console.state(), ConsoleState::Exited { success: false, .. })));
            assert_eq!(consoles[4].state(), &ConsoleState::Idle);
        });

    }

}
