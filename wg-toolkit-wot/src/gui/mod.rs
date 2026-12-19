//! A window to set the server up and run it: the game's directory, the client mod's
//! build and install, then the server, the development server or the proxy, its log
//! shown below.
//!
//! It runs this program's own commands, `server`, `dev` and `proxy`, in a child process
//! each, as they would be typed in a terminal, and the client mod's `build.py`, and keeps
//! its settings between runs.

mod settings;
mod process;
mod log;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::sync::Arc;
use std::{env, io};

use eframe::egui::{self, Panel, CentralPanel, ScrollArea, TextEdit, DragValue, RichText, Label, TextStyle};

use crate::CliResult;

use self::settings::{GuiSettings, ServerMode};
use self::process::GuiProcess;
use self::log::GuiLog;


/// The client mod's build script, in the sources this program was built from.
const MOD_BUILD_SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/mod/wgtk/build.py");
/// The Python 3 the client mod's build script runs with. Its usual name on each system.
const PYTHON3: &str = if cfg!(windows) { "python" } else { "python3" };
/// How often it looks at its processes while one runs, to see them exit. Our choice.
const PROCESS_POLL: Duration = Duration::from_millis(250);
/// The window's size when first opened, in points. Our choice.
const WINDOW_SIZE: [f32; 2] = [1100.0, 720.0];
/// The window's smallest size, in points. Our choice.
const WINDOW_MIN_SIZE: [f32; 2] = [760.0, 480.0];
/// The width of the settings' panel, left of the log, in points. Our choice.
const SETTINGS_WIDTH: f32 = 420.0;


/// Open the window, its game's directory this one if given, else the one it kept, else
/// one found where the game is installed by default.
pub fn run(game_dir: Option<&Path>) -> CliResult<()> {

    let exe = env::current_exe()
        .map_err(|e| format!("Failed to find this program's file: {e}"))?;
    let game_dir = game_dir.map(Path::to_path_buf);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("wg-toolkit WoT")
            .with_inner_size(WINDOW_SIZE)
            .with_min_inner_size(WINDOW_MIN_SIZE),
        ..Default::default()
    };

    eframe::run_native("wg-toolkit-wot", options, Box::new(move |cc| {
        let settings = cc.storage
            .and_then(|storage| eframe::get_value::<GuiSettings>(storage, eframe::APP_KEY))
            .unwrap_or_default();
        Ok(Box::new(GuiApp::new(exe, settings, game_dir)))
    })).map_err(|e| format!("Failed to open the window: {e}"))

}

/// The window's state.
struct GuiApp {
    /// This program's file, which runs the server.
    exe: PathBuf,
    /// Its settings, kept between runs.
    settings: GuiSettings,
    /// Its log.
    log: Arc<GuiLog>,
    /// The server it runs, if any.
    server: Option<GuiProcess>,
    /// The other process it runs, the client mod's build or Python's install, if any.
    job: Option<GuiProcess>,
}

impl GuiApp {

    /// The window's state, its game's directory this one if given, else the one these
    /// settings kept, else one found.
    fn new(exe: PathBuf, mut settings: GuiSettings, game_dir: Option<PathBuf>) -> Self {

        let log = Arc::new(GuiLog::default());
        if let Some(game_dir) = game_dir {
            settings.game_dir = game_dir.display().to_string();
        } else if settings.game_dir.is_empty() {
            if let Some(found) = settings::detect_game_dir() {
                log.push(&format!("[gui] Found the game: {}", found.display()));
                settings.game_dir = found.display().to_string();
            }
        }

        Self { exe, settings, log, server: None, job: None }

    }

    // -- Its processes --

    /// See whether its processes exited, logging how.
    fn poll_processes(&mut self) {

        if let Some(status) = self.server.as_mut().and_then(GuiProcess::exited) {
            self.log.push(&format!("[gui] The server exited: {status}"));
            self.server = None;
        }

        if let Some(job) = &mut self.job {
            if let Some(status) = job.exited() {
                self.log.push(&format!("[gui] The {} exited: {status}", job.name()));
                self.job = None;
            }
        }

    }

    /// Start the server as its settings say.
    fn start_server(&mut self, ctx: &egui::Context) {

        self.log.push(&format!("[gui] Running: {}", self.settings.server_command()));

        let mut command = Command::new(&self.exe);
        command.args(self.settings.server_args());

        match GuiProcess::start(command, "server", &self.log, ctx) {
            Ok(server) => self.server = Some(server),
            Err(e) => self.log.push(&format!("[gui] Failed to start the server: {e}")),
        }

    }

    /// Start the client mod's build, installing it into the game.
    fn start_mod_build(&mut self, ctx: &egui::Context) {

        let script = Path::new(MOD_BUILD_SCRIPT);
        let mut command = Command::new(PYTHON3);
        command
            .arg(script)
            .arg("--install")
            .arg(self.settings.game_dir.trim());

        if let Some(dir) = script.parent() {
            command.current_dir(dir);
        }
        if !self.settings.python27.trim().is_empty() {
            command.env("WGTK_PY27", self.settings.python27.trim());
        }

        self.start_job(command, "client mod's build", ctx);

    }

    /// Start installing the Python 2.7 the client mod's build runs by default, with
    /// micromamba.
    fn start_python27_install(&mut self, ctx: &egui::Context) {

        let mut command = Command::new("micromamba");
        command.args(["create", "--yes", "--name", "py27", "--channel", "conda-forge", "python=2.7"]);

        self.start_job(command, "Python 2.7 install", ctx);

    }

    /// Start this command as its job.
    fn start_job(&mut self, command: Command, name: &str, ctx: &egui::Context) {

        let program = command.get_program().to_string_lossy().to_string();
        match GuiProcess::start(command, name, &self.log, ctx) {
            Ok(job) => self.job = Some(job),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.log.push(&format!("[gui] Failed to start the {name}: {program} is not installed, or not in the PATH"));
            }
            Err(e) => self.log.push(&format!("[gui] Failed to start the {name}: {e}")),
        }

    }

    // -- Its panels --

    /// The game's directory, at the top.
    fn game_ui(&mut self, ui: &mut egui::Ui) {

        ui.add_space(6.0);
        ui.horizontal(|ui| {

            ui.label("Game directory");
            ui.add(TextEdit::singleline(&mut self.settings.game_dir)
                .hint_text("C:\\Games\\World_of_Tanks_EU")
                .desired_width(ui.available_width() - 80.0));

            if ui.button("Detect").clicked() {
                match settings::detect_game_dir() {
                    Some(found) => self.settings.game_dir = found.display().to_string(),
                    None => self.log.push("[gui] Found no game where it is installed by default: set its directory"),
                }
            }

        });

        match self.settings.game_dir_problem() {
            Some(problem) => ui.colored_label(ui.visuals().error_fg_color, problem),
            None => ui.weak("Game found."),
        };
        ui.add_space(6.0);

    }

    /// The server's settings and the client mod's, on the left.
    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ScrollArea::vertical().show(ui, |ui| {

            ui.set_min_width(SETTINGS_WIDTH);
            self.server_ui(ui);

            ui.add_space(8.0);
            ui.separator();

            self.mod_ui(ui);

        });
    }

    /// The server's settings, and its start and stop buttons.
    fn server_ui(&mut self, ui: &mut egui::Ui) {

        ui.heading("Server");
        let running = self.server.is_some();
        ui.add_enabled_ui(!running, |ui| {

            ui.horizontal(|ui| {
                for mode in ServerMode::ALL {
                    ui.radio_value(&mut self.settings.mode, mode, mode.label());
                }
            });
            ui.weak(self.settings.mode.description());
            ui.add_space(4.0);

            match self.settings.mode {
                ServerMode::Server |
                ServerMode::Dev => self.battle_ui(ui),
                ServerMode::Proxy => self.proxy_ui(ui),
            }

        });

        ui.add_space(4.0);
        ui.label("Command");
        ui.add(Label::new(RichText::new(self.settings.server_command()).monospace().small()).wrap());

        let problem = self.settings.game_dir_problem()
            .map(str::to_string)
            .or_else(|| self.settings.server_args_problem());
        if let Some(problem) = &problem {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| self.server_buttons_ui(ui, problem.is_none()));

    }

    /// The settings of the server's battles, and of its base apps.
    fn battle_ui(&mut self, ui: &mut egui::Ui) {

        ui.label("Vehicles given to the account, one per line, as <nation>:<name>");
        ui.add(TextEdit::multiline(&mut self.settings.vehicles)
            .hint_text("uk:GB98_T95_FV4201_Chieftain")
            .desired_rows(3)
            .desired_width(f32::INFINITY));

        ui.label("Maps of random battles, one per line, every standard map if none");
        ui.add(TextEdit::multiline(&mut self.settings.maps)
            .hint_text("02_malinovka")
            .desired_rows(2)
            .desired_width(f32::INFINITY));

        ui.horizontal(|ui| {
            ui.label("Vehicles per team");
            ui.add(DragValue::new(&mut self.settings.team_size).range(1..=15));
        });

        ui.checkbox(&mut self.settings.same_team, "Players in the same team");
        ui.checkbox(&mut self.settings.start_loaded, "Start battles with guns loaded");
        ui.checkbox(&mut self.settings.lan, "Open to the local network")
            .on_hover_text("Bind the apps to every interface, 0.0.0.0, instead of the loopback.");

    }

    /// The proxy's settings.
    fn proxy_ui(&mut self, ui: &mut egui::Ui) {

        ui.label("Real login app, as <ip>:<port>");
        ui.add(TextEdit::singleline(&mut self.settings.real_login_app)
            .hint_text("203.0.113.7:20016")
            .desired_width(f32::INFINITY));

        ui.label("Capture file, none if empty");
        ui.add(TextEdit::singleline(&mut self.settings.capture)
            .hint_text("proxy-dump.gz")
            .desired_width(f32::INFINITY));

    }

    /// The server's start and stop buttons, starting it only if it can be.
    fn server_buttons_ui(&mut self, ui: &mut egui::Ui, can_start: bool) {

        let Some(server) = &mut self.server else {
            if ui.add_enabled(can_start, egui::Button::new("Start")).clicked() {
                self.start_server(ui.ctx());
            }
            return;
        };

        if !server.stop_requested() {
            if ui.button("Stop").clicked() {
                if let Err(e) = server.stop() {
                    self.log.push(&format!("[gui] Failed to stop the server: {e}"));
                }
            }
        } else if ui.button("Force stop").clicked() {
            if let Err(e) = server.kill() {
                self.log.push(&format!("[gui] Failed to kill the server: {e}"));
            }
        }

        ui.spinner();
        ui.label(if server.stop_requested() { "Stopping..." } else { "Running" });

    }

    /// The client mod's build and install.
    fn mod_ui(&mut self, ui: &mut egui::Ui) {

        ui.heading("Client mod");
        ui.label("The client needs the wgtk mod to list our servers and log into them. \
            Its build compiles its scripts with Python 2.7, then installs it into the game.");

        let script_found = Path::new(MOD_BUILD_SCRIPT).is_file();
        if !script_found {
            ui.colored_label(ui.visuals().warn_fg_color, "The client mod's sources are not where this program was built.");
        }

        ui.label("Python 2.7 command, micromamba's py27 environment if empty");
        ui.add(TextEdit::singleline(&mut self.settings.python27)
            .hint_text("micromamba run -n py27 python")
            .desired_width(f32::INFINITY));

        let idle = self.job.is_none();
        let can_build = idle && script_found && self.settings.game_dir_problem().is_none();
        ui.horizontal(|ui| {

            if ui.add_enabled(can_build, egui::Button::new("Build and install")).clicked() {
                self.start_mod_build(ui.ctx());
            }

            if ui.add_enabled(idle, egui::Button::new("Install Python 2.7"))
                .on_hover_text("Create micromamba's py27 environment, micromamba installed.")
                .clicked()
            {
                self.start_python27_install(ui.ctx());
            }

            if let Some(job) = &self.job {
                ui.spinner();
                ui.label(job.name());
            }

        });

    }

    /// The log, in the middle.
    fn log_ui(&mut self, ui: &mut egui::Ui) {

        ui.horizontal(|ui| {

            ui.heading("Log");

            if ui.button("Clear").clicked() {
                self.log.clear();
            }
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(self.log.text());
            }

        });

        let row_height = ui.text_style_height(&TextStyle::Monospace);
        self.log.with_lines(|lines| {
            ScrollArea::both()
                .auto_shrink(false)
                .stick_to_bottom(true)
                .show_rows(ui, row_height, lines.len(), |ui, rows| {
                    for line in lines.range(rows) {
                        ui.add(Label::new(RichText::new(line).monospace()).extend());
                    }
                });
        });

    }

}

impl eframe::App for GuiApp {

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {

        self.poll_processes();
        if self.server.is_some() || self.job.is_some() {
            ui.ctx().request_repaint_after(PROCESS_POLL);
        }

        Panel::top("game").show(ui, |ui| self.game_ui(ui));
        Panel::left("settings").resizable(true).show(ui, |ui| self.settings_ui(ui));
        CentralPanel::default().show(ui, |ui| self.log_ui(ui));

    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

}

impl Drop for GuiApp {

    /// Kill its processes with the window, so that none outlives it.
    fn drop(&mut self) {

        if let Some(server) = &mut self.server {
            let _ = server.kill();
        }

        if let Some(job) = &mut self.job {
            let _ = job.kill();
        }

    }

}
