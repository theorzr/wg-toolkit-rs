//! The tools the client mod's build needs, Python 3 and Python 2.7: how the window finds
//! them, and the steps installing them, with winget on Windows.

use std::process::{Command, Stdio};
use std::ffi::{OsStr, OsString};
use std::path::Path;

use super::console::ConsoleRoute;


/// The commands tried to run Python 3, the first answering with its version kept. Their
/// usual names on each system, the Python launcher first on Windows, as `python` may be
/// the Microsoft Store's stand-in there.
const PYTHON3_CANDIDATES: &[&[&str]] =
    if cfg!(windows) {
        &[&["py", "-3"], &["python"], &["python3"]]
    } else {
        &[&["python3"], &["python"]]
    };

/// The commands tried to run Python 2.7 when none is set, the first answering with its
/// version kept. On Windows, the Python launcher finds the one python.org's installer
/// put, which is otherwise in its default folder, written with slashes as the client
/// mod's `build.py` splits its `WGTK_PY27` the shell's way. Then micromamba's `py27`
/// environment, `build.py`'s default.
const PYTHON27_CANDIDATES: &[&[&str]] =
    if cfg!(windows) {
        &[&["py", "-2"], &["C:/Python27/python.exe"], &["micromamba", "run", "-n", "py27", "python"]]
    } else {
        &[&["python2.7"], &["python2"], &["micromamba", "run", "-n", "py27", "python"]]
    };

/// The client mod's build script, in the sources this program was built from.
pub const MOD_BUILD_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/mod/wgtk/build.py");

/// The winget package of Python 3, as winget names it.
const WINGET_PYTHON3: &str = "Python.Python.3.13";
/// The winget package of Python 2.7, python.org's installer, as winget names it.
const WINGET_PYTHON27: &str = "Python.Python.2";


/// The tools found on this computer.
#[derive(Debug, Clone, Default)]
pub struct GuiTools {
    /// The command running Python 3, if found.
    python3: Option<Vec<String>>,
    /// The command running Python 2.7, if found.
    python27: Option<Vec<String>>,
}

impl GuiTools {

    /// Look for the tools with the PATH the system has now, so that those installed since
    /// this program started are found, Python 2.7 run by this command if set. It runs
    /// each, which takes a moment.
    pub fn find(python27: &str) -> Self {

        let path = system_path();
        let python3 = find_python3(path.as_deref());
        let python27 = find_python27(path.as_deref(), python27);

        Self { python3, python27 }

    }

    /// Whether Python 3 was found.
    pub fn has_python3(&self) -> bool {
        self.python3.is_some()
    }

    /// Whether Python 2.7 was found.
    pub fn has_python27(&self) -> bool {
        self.python27.is_some()
    }

    /// The command running Python 2.7, if found, as typed in a terminal.
    pub fn python27(&self) -> Option<String> {
        self.python27.as_ref().map(|command| command.join(" "))
    }

    /// Whether the client mod can be built.
    pub fn ready(&self) -> bool {
        self.python3.is_some() && self.python27.is_some()
    }

    /// The steps installing what is missing, in order, or why they can't, on a system
    /// without winget.
    pub fn missing_steps(&self) -> Result<Vec<SetupStep>, &'static str> {

        if !cfg!(windows) {
            return Err("Install Python 3 and Python 2.7 with your package manager, then check again.");
        }

        let mut steps = Vec::new();
        if self.python3.is_none() {
            steps.push(SetupStep::Python3);
        }
        if self.python27.is_none() {
            steps.push(SetupStep::Python27);
        }

        Ok(steps)

    }

}

/// A step of the window's setup, run as a process of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    /// Install Python 3, with winget.
    Python3,
    /// Install Python 2.7, with winget.
    Python27,
    /// Build the client mod and install it into the game.
    Mod,
}

impl SetupStep {

    /// What the step does, as the window says it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Python3 => "Installing Python 3",
            Self::Python27 => "Installing Python 2.7",
            Self::Mod => "Installing the client mod",
        }
    }

    /// The step's console: its own, by its key, titled and described.
    pub fn console_route(self) -> ConsoleRoute {
        match self {
            Self::Python3 => ConsoleRoute::single("step/python3", "Python 3 install", "winget installing Python 3, which runs the client mod's build."),
            Self::Python27 => ConsoleRoute::single("step/python27", "Python 2.7 install", "winget installing Python 2.7, which compiles the client mod's scripts for the game."),
            Self::Mod => ConsoleRoute::single("step/mod", "Client mod build", "The client mod's build.py, building the mod and copying it into the game's mods folder."),
        }
    }

    /// The step's command, with the PATH the system has now, so that what the steps
    /// before installed is found, the client mod installed into this game's directory
    /// and built with Python 2.7 run by this command if set, else the one found.
    pub fn command(self, game_dir: &Path, python27: &str) -> Command {

        let path = system_path();
        let mut command = match self {
            Self::Python3 => winget_install(WINGET_PYTHON3),
            Self::Python27 => winget_install(WINGET_PYTHON27),
            Self::Mod => {
                let python3 = find_python3(path.as_deref())
                    .unwrap_or_else(|| vec![PYTHON3_CANDIDATES[0][0].to_string()]);
                let script = Path::new(MOD_BUILD_SCRIPT);
                let mut command = Command::new(&python3[0]);
                command
                    .args(&python3[1..])
                    .arg(script)
                    .arg("--install")
                    .arg(game_dir);

                if let Some(dir) = script.parent() {
                    command.current_dir(dir);
                }
                if let Some(python27) = find_python27(path.as_deref(), python27) {
                    command.env("WGTK_PY27", python27.join(" "));
                }

                command
            }
        };

        if let Some(path) = &path {
            command.env("PATH", path);
        }

        command

    }

}

/// The command running Python 3 with this PATH, if any.
fn find_python3(path: Option<&OsStr>) -> Option<Vec<String>> {
    PYTHON3_CANDIDATES.iter()
        .find(|candidate| version(path, candidate).is_some_and(|version| version.starts_with("Python 3")))
        .map(|candidate| candidate.iter().map(|arg| arg.to_string()).collect())
}

/// The command running Python 2.7 with this PATH, if any: this one if set, else the
/// first candidate answering.
fn find_python27(path: Option<&OsStr>, python27: &str) -> Option<Vec<String>> {

    if !python27.trim().is_empty() {
        let command = python27.split_whitespace().collect::<Vec<_>>();
        let runs = version(path, &command).is_some_and(|version| version.contains("Python 2.7"));
        return Some(command.iter().map(|arg| arg.to_string()).collect()).filter(|_| runs);
    }

    PYTHON27_CANDIDATES.iter()
        .find(|candidate| version(path, candidate).is_some_and(|version| version.contains("Python 2.7")))
        .map(|candidate| candidate.iter().map(|arg| arg.to_string()).collect())

}

/// What this command answers to `--version`, with this PATH, if it runs and succeeds.
/// Python 2 answers on the standard error, so both outputs are read.
fn version(path: Option<&OsStr>, command: &[&str]) -> Option<String> {

    let program_args = command.split_first()?;
    let mut command = Command::new(program_args.0);
    command
        .args(program_args.1)
        .arg("--version")
        .stdin(Stdio::null());

    if let Some(path) = path {
        command.env("PATH", path);
    }

    let output = command.output().ok().filter(|output| output.status.success())?;
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));

    Some(text.trim().to_string())

}

/// A winget command installing this package, without asking anything but the system's
/// permission, for installers that need it.
fn winget_install(package: &str) -> Command {

    let mut command = Command::new("winget");
    command.args([
        "install",
        "--id",
        package,
        "--exact",
        "--silent",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
    ]);

    command

}

/// The PATH as the system has it now, the machine's then the user's, read again so that
/// the tools installed since this program started are found.
#[cfg(windows)]
fn system_path() -> Option<OsString> {

    let script = "[Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')";
    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())?;

    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.trim_matches(';').is_empty() { None } else { Some(OsString::from(path)) }

}

/// The PATH as the system has it now: this program's, elsewhere.
#[cfg(not(windows))]
fn system_path() -> Option<OsString> {
    None
}
