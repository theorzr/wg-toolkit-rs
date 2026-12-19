//! The tools the client mod's build needs, Python 3 and Python 2.7: how the window finds
//! them, and the steps installing them.

use std::process::{Command, Stdio};
use std::ffi::{OsStr, OsString};
use std::path::Path;


/// The commands tried to run Python 3, the first answering with its version kept. Their
/// usual names on each system, the Python launcher first on Windows, as `python` may be
/// the Microsoft Store's stand-in there.
const PYTHON3_CANDIDATES: &[&[&str]] =
    if cfg!(windows) {
        &[&["py", "-3"], &["python"], &["python3"]]
    } else {
        &[&["python3"], &["python"]]
    };

/// The command running Python 2.7 when none is set: the `py27` environment of
/// micromamba, as the client mod's `build.py` runs it by default.
pub const DEFAULT_PYTHON27: &str = "micromamba run -n py27 python";

/// The client mod's build script, in the sources this program was built from.
pub const MOD_BUILD_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/mod/wgtk/build.py");

/// The winget package of Python 3, as winget names it.
const WINGET_PYTHON3: &str = "Python.Python.3.13";
/// The winget package of micromamba, as winget names it.
const WINGET_MICROMAMBA: &str = "Mamba.Micromamba";


/// The tools found on this computer.
#[derive(Debug, Clone, Default)]
pub struct GuiTools {
    /// The command running Python 3, if found.
    python3: Option<Vec<String>>,
    /// Whether micromamba was found.
    micromamba: bool,
    /// Whether Python 2.7 runs, by the command given.
    python27: bool,
}

impl GuiTools {

    /// Look for the tools with the PATH the system has now, so that those installed since
    /// this program started are found, Python 2.7 run by this command, its default if
    /// empty. It runs each, which takes a moment.
    pub fn find(python27: &str) -> Self {

        let path = system_path();
        let python3 = find_python3(path.as_deref());
        let micromamba = version(path.as_deref(), &["micromamba"]).is_some();
        let python27 = version(path.as_deref(), &python27_command(python27))
            .is_some_and(|version| version.contains("Python 2.7"));

        Self { python3, micromamba, python27 }

    }

    /// Whether Python 3 was found.
    pub fn has_python3(&self) -> bool {
        self.python3.is_some()
    }

    /// Whether micromamba was found.
    pub fn has_micromamba(&self) -> bool {
        self.micromamba
    }

    /// Whether Python 2.7 runs.
    pub fn has_python27(&self) -> bool {
        self.python27
    }

    /// Whether the client mod can be built.
    pub fn ready(&self) -> bool {
        self.python3.is_some() && self.python27
    }

    /// The steps installing what is missing, in order, or why they can't, on a system
    /// without winget.
    pub fn missing_steps(&self) -> Result<Vec<SetupStep>, &'static str> {

        let mut steps = Vec::new();
        if self.python3.is_none() {
            steps.push(SetupStep::Python3);
        }
        if !self.python27 && !self.micromamba {
            steps.push(SetupStep::Micromamba);
        }
        if !self.python27 {
            steps.push(SetupStep::Python27);
        }

        let needs_winget = steps.iter().any(|step| matches!(step, SetupStep::Python3 | SetupStep::Micromamba));
        if needs_winget && !cfg!(windows) {
            Err("Install Python 3 and micromamba with your package manager, then check again.")
        } else {
            Ok(steps)
        }

    }

}

/// A step of the window's setup, run as a process of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    /// Install Python 3, with winget.
    Python3,
    /// Install micromamba, with winget.
    Micromamba,
    /// Create micromamba's `py27` environment, Python 2.7 in it.
    Python27,
    /// Build the client mod and install it into the game.
    Mod,
}

impl SetupStep {

    /// What the step does, as the window says it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Python3 => "Installing Python 3",
            Self::Micromamba => "Installing micromamba",
            Self::Python27 => "Installing Python 2.7",
            Self::Mod => "Installing the client mod",
        }
    }

    /// The step's command, with the PATH the system has now, so that what the steps
    /// before installed is found, the client mod installed into this game's directory
    /// and built with this Python 2.7 command, its default if empty.
    pub fn command(self, game_dir: &Path, python27: &str) -> Command {

        let path = system_path();
        let mut command = match self {
            Self::Python3 => winget_install(WINGET_PYTHON3),
            Self::Micromamba => winget_install(WINGET_MICROMAMBA),
            Self::Python27 => {
                let mut command = Command::new("micromamba");
                command.args(["create", "--yes", "--name", "py27", "--channel", "conda-forge", "python=2.7"]);
                command
            }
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
                if !python27.trim().is_empty() {
                    command.env("WGTK_PY27", python27.trim());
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

/// The command running Python 2.7, its program then its arguments: this one, its
/// default if empty.
fn python27_command(python27: &str) -> Vec<&str> {
    let command = if python27.trim().is_empty() { DEFAULT_PYTHON27 } else { python27 };
    command.split_whitespace().collect()
}

/// The command running Python 3 with this PATH, if any.
fn find_python3(path: Option<&OsStr>) -> Option<Vec<String>> {
    PYTHON3_CANDIDATES.iter()
        .find(|candidate| version(path, candidate).is_some_and(|version| version.starts_with("Python 3")))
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

/// A winget command installing this package, without asking anything.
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
