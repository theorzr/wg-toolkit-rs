//! A window to set everything up and play, for players new to the project: a checklist
//! finding the game, installing the tools the client mod's build needs, the client mod
//! and our server in the game's server list, then a button starting the server and the
//! game. The server's options, the developer's modes and the log are folded below.
//!
//! It runs this program's own commands, `server`, `dev` and `proxy`, in a child process,
//! as they would be typed in a terminal, and the setup's steps, winget and the client
//! mod's `build.py`, each in its own. It keeps its settings between runs.

mod settings;
mod process;
mod tools;
mod game;
mod log;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::process::Command;
use std::{env, io, thread};

use eframe::egui::{self, CentralPanel, CollapsingHeader, ScrollArea, TextEdit, DragValue};
use eframe::egui::{Color32, RichText, Label, TextStyle, Frame, Button, Stroke, Sense, Ui, vec2};

use crate::CliResult;

use self::settings::{GuiSettings, ServerMode};
use self::tools::{GuiTools, SetupStep};
use self::process::GuiProcess;
use self::game::GameStatus;
use self::log::GuiLog;


/// How often it looks at its processes while one runs, to see them exit. Our choice.
const PROCESS_POLL: Duration = Duration::from_millis(250);
/// The window's size when first opened, in points. Our choice.
const WINDOW_SIZE: [f32; 2] = [760.0, 860.0];
/// The window's smallest size, in points. Our choice.
const WINDOW_MIN_SIZE: [f32; 2] = [560.0, 480.0];
/// The width of the window's content, centered, in points. Our choice.
const CONTENT_WIDTH: f32 = 640.0;
/// The size of the Play button, in points. Our choice.
const PLAY_BUTTON_SIZE: [f32; 2] = [220.0, 44.0];
/// The height of the log, in points. Our choice.
const LOG_HEIGHT: f32 = 280.0;
/// The color of what is done. Our choice.
const DONE_COLOR: Color32 = Color32::from_rgb(110, 200, 120);
/// The size of a step's mark, in points. Our choice.
const MARK_SIZE: f32 = 20.0;


/// Open the window, its game's directory this one if given, else the one it kept, else
/// one found where the game is installed by default.
pub fn run(game_dir: Option<&Path>) -> CliResult<()> {

    let exe = env::current_exe()
        .map_err(|e| format!("Failed to find this program's file: {e}"))?;
    let game_dir = game_dir.map(Path::to_path_buf);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("wg-toolkit")
            .with_inner_size(WINDOW_SIZE)
            .with_min_inner_size(WINDOW_MIN_SIZE),
        ..Default::default()
    };

    eframe::run_native("wg-toolkit-wot", options, Box::new(move |cc| {

        set_style(&cc.egui_ctx);
        let settings = cc.storage
            .and_then(|storage| eframe::get_value::<GuiSettings>(storage, eframe::APP_KEY))
            .unwrap_or_default();

        Ok(Box::new(GuiApp::new(exe, settings, game_dir, &cc.egui_ctx)))

    })).map_err(|e| format!("Failed to open the window: {e}"))

}

/// Make the window's text a little larger and its widgets roomier than egui's defaults.
fn set_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|style| {

        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(10.0, 5.0);

        for (text_style, font) in style.text_styles.iter_mut() {
            font.size = match text_style {
                TextStyle::Heading => 20.0,
                TextStyle::Small => 11.5,
                TextStyle::Monospace => 13.0,
                _ => 14.5,
            };
        }

    });
}

/// How far a step of the setup is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepState {
    /// Done.
    Done,
    /// To do, now.
    Todo,
    /// To do, once the steps before are done.
    Waiting,
    /// Being done, or being checked.
    Working,
}

/// The window's state.
struct GuiApp {
    /// This program's file, which runs the server.
    exe: PathBuf,
    /// Its settings, kept between runs.
    settings: GuiSettings,
    /// Its log.
    log: Arc<GuiLog>,
    /// What it knows of the game's directory.
    game: GameStatus,
    /// The tools found, none while they are being looked for.
    tools: Arc<Mutex<Option<GuiTools>>>,
    /// The server it runs, if any.
    server: Option<GuiProcess>,
    /// The setup's step it runs, if any.
    job: Option<GuiProcess>,
    /// The setup's step being run, if any.
    job_step: Option<SetupStep>,
    /// The setup's steps to run after it.
    next_steps: VecDeque<SetupStep>,
    /// The setup's step that failed last, until another starts.
    failed_step: Option<SetupStep>,
    /// The last failure of the window's own, to show under the setup.
    error: Option<String>,
}

impl GuiApp {

    /// The window's state, its game's directory this one if given, else the one these
    /// settings kept, else one found, then the tools looked for.
    fn new(exe: PathBuf, mut settings: GuiSettings, game_dir: Option<PathBuf>, ctx: &egui::Context) -> Self {

        let log = Arc::new(GuiLog::default());
        if cfg!(windows) {
            settings.game_dir = settings.game_dir.replace('/', "\\");
        }

        if let Some(game_dir) = game_dir {
            settings.game_dir = game_dir.display().to_string();
        } else if settings.game_dir.is_empty() {
            if let Some(found) = settings::detect_game_dir() {
                log.push(&format!("[gui] Found the game: {}", found.display()));
                settings.game_dir = found.display().to_string();
            }
        }

        let mut app = Self {
            exe,
            settings,
            log,
            game: GameStatus::default(),
            tools: Arc::new(Mutex::new(None)),
            server: None,
            job: None,
            job_step: None,
            next_steps: VecDeque::new(),
            failed_step: None,
            error: None,
        };

        app.read_game();
        app.find_tools(ctx);
        app

    }

    /// The game's directory, as set.
    fn game_dir(&self) -> &Path {
        Path::new(self.settings.game_dir.trim())
    }

    /// Whether the game's directory is the game's.
    fn game_found(&self) -> bool {
        self.settings.game_dir_problem().is_none()
    }

    /// Read again what it knows of the game's directory.
    fn read_game(&mut self) {
        self.game = if self.game_found() { GameStatus::read(self.game_dir()) } else { GameStatus::default() };
    }

    /// Look for the tools again, on a thread of its own, the window repainted once found.
    fn find_tools(&mut self, ctx: &egui::Context) {

        *self.tools.lock().unwrap() = None;

        let tools = Arc::clone(&self.tools);
        let python27 = self.settings.python27.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let found = GuiTools::find(&python27);
            *tools.lock().unwrap() = Some(found);
            ctx.request_repaint();
        });

    }

    /// The tools found, if looked for.
    fn tools(&self) -> Option<GuiTools> {
        self.tools.lock().unwrap().clone()
    }

    // -- Its processes --

    /// See whether its processes exited, logging how, the setup going on with its next
    /// step once one succeeded.
    fn poll_processes(&mut self, ctx: &egui::Context) {

        if let Some(status) = self.server.as_mut().and_then(GuiProcess::exited) {
            self.log.push(&format!("[gui] The server exited: {status}"));
            self.server = None;
        }

        let Some(status) = self.job.as_mut().and_then(GuiProcess::exited) else { return };
        self.job = None;
        let step = self.job_step.take();

        if status.success() {
            self.start_next_step(ctx);
        } else {
            self.log.push(&format!("[gui] A step of the setup failed: {status}"));
            self.failed_step = step;
            self.next_steps.clear();
        }

        if self.job.is_none() {
            self.read_game();
            self.find_tools(ctx);
        }

    }

    /// Run these steps of the setup, one after the other.
    fn start_steps(&mut self, steps: impl IntoIterator<Item = SetupStep>, ctx: &egui::Context) {

        self.failed_step = None;
        self.error = None;
        self.next_steps = steps.into_iter().collect();

        self.start_next_step(ctx);

    }

    /// Start the next step of the setup, if any.
    fn start_next_step(&mut self, ctx: &egui::Context) {

        let Some(step) = self.next_steps.pop_front() else { return };
        let command = step.command(self.game_dir(), &self.settings.python27);
        let program = command.get_program().to_string_lossy().to_string();

        match GuiProcess::start(command, step.label(), &self.log, ctx) {
            Ok(job) => {
                self.job = Some(job);
                self.job_step = Some(step);
            }
            Err(e) => {
                if e.kind() == io::ErrorKind::NotFound {
                    self.log.push(&format!("[gui] Failed to start {program}: not installed, or not in the PATH"));
                } else {
                    self.log.push(&format!("[gui] Failed to start {program}: {e}"));
                }
                self.failed_step = Some(step);
                self.next_steps.clear();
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
            Err(e) => self.error = Some(format!("Failed to start the server: {e}")),
        }

    }

    /// Start the game, on its own: the window doesn't stop it.
    fn start_game(&mut self) {

        let Some(exe) = game::game_exe(self.game_dir()) else {
            self.error = Some(String::from("Failed to start the game: WorldOfTanks.exe is not in its directory."));
            return;
        };

        match Command::new(&exe).current_dir(self.game_dir()).spawn() {
            Ok(_) => self.log.push(&format!("[gui] Started the game: {}", exe.display())),
            Err(e) => self.error = Some(format!("Failed to start the game: {e}")),
        }

    }

    // -- Its page --

    /// The page, centered in the window.
    fn page_ui(&mut self, ui: &mut Ui) {

        let margin = ((ui.available_width() - CONTENT_WIDTH) / 2.0).max(0.0);
        ui.horizontal(|ui| {

            ui.add_space(margin);
            ui.vertical(|ui| {

                ui.set_max_width(CONTENT_WIDTH);
                ui.add_space(12.0);
                ui.label(RichText::new("wg-toolkit").size(28.0).strong());
                ui.weak("Play World of Tanks on a server running on this computer.");
                ui.add_space(12.0);

                card(ui, "1  Set up", |ui| self.setup_ui(ui));
                ui.add_space(10.0);
                card(ui, "2  Play", |ui| self.play_ui(ui));
                ui.add_space(10.0);

                CollapsingHeader::new("Game options").show(ui, |ui| self.options_ui(ui));
                CollapsingHeader::new("Developer").show(ui, |ui| self.developer_ui(ui));
                CollapsingHeader::new("Details").show(ui, |ui| self.log_ui(ui));
                ui.add_space(12.0);

            });

        });

    }

    /// The setup's checklist.
    fn setup_ui(&mut self, ui: &mut Ui) {

        let tools = self.tools();
        let busy = self.job.is_some();
        let game_found = self.game_found();

        // The game.
        let game_detail = match self.game.version() {
            Some(version) if game_found => format!("{}  (version {version})", self.settings.game_dir.trim()),
            _ if game_found => self.settings.game_dir.trim().to_string(),
            _ => String::from("Choose the folder World of Tanks is installed in."),
        };
        let game_state = if game_found { StepState::Done } else { StepState::Todo };
        step_row(ui, game_state, "World of Tanks", &game_detail, |ui| {

            if ui.button(if game_found { "Change..." } else { "Choose..." }).clicked() {
                self.choose_game_dir();
            }

            if !game_found && ui.button("Detect").clicked() {
                self.detect_game_dir();
            }

        });

        // The tools.
        let tools_state = match &tools {
            None => StepState::Working,
            Some(_) if self.running_tool_step() => StepState::Working,
            Some(tools) if tools.ready() => StepState::Done,
            Some(_) => StepState::Todo,
        };
        let tools_detail = match &tools {
            None => String::from("Checking..."),
            Some(tools) if tools.ready() => String::from("Python 3 and Python 2.7 are installed."),
            Some(tools) => tools_missing(tools),
        };
        step_row(ui, tools_state, "Mod tools", &tools_detail, |ui| {
            let Some(tools) = &tools else { return };
            if tools.ready() {
                return;
            }
            match tools.missing_steps() {
                Ok(steps) => {
                    if ui.add_enabled(!busy, Button::new("Install")).clicked() {
                        self.start_steps(steps, ui.ctx());
                    }
                }
                Err(why) => {
                    ui.weak(why);
                }
            }
        });

        // The client mod.
        let tools_ready = tools.as_ref().is_some_and(GuiTools::ready);
        let mod_state =
            if self.job_step == Some(SetupStep::Mod) {
                StepState::Working
            } else if self.game.mod_installed() {
                StepState::Done
            } else if game_found && tools_ready {
                StepState::Todo
            } else {
                StepState::Waiting
            };
        let mod_detail =
            if self.game.mod_installed() {
                "Installed in the game."
            } else {
                "Lets the game list and join your server."
            };
        step_row(ui, mod_state, "Client mod", mod_detail, |ui| {
            let label = if self.game.mod_installed() { "Reinstall" } else { "Install" };
            let can_install = !busy && game_found && tools_ready && Path::new(tools::MOD_BUILD_SCRIPT).is_file();
            if ui.add_enabled(can_install, Button::new(label)).clicked() {
                self.start_steps([SetupStep::Mod], ui.ctx());
            }
        });

        // Our server in the game's server list.
        let server_name = game::local_server_name();
        let listed_state =
            if self.game.server_listed() {
                StepState::Done
            } else if game_found {
                StepState::Todo
            } else {
                StepState::Waiting
            };
        let listed_detail =
            if self.game.server_listed() {
                format!("{server_name} is in the game's server list.")
            } else {
                format!("Adds {server_name} to the game's server list.")
            };
        step_row(ui, listed_state, "Server list", &listed_detail, |ui| {
            if !self.game.server_listed() && ui.add_enabled(game_found, Button::new("Add")).clicked() {
                self.add_local_server();
            }
        });

        self.setup_status_ui(ui);

    }

    /// What the setup is doing, or why it stopped.
    fn setup_status_ui(&mut self, ui: &mut Ui) {

        if let Some(step) = self.job_step {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("{}... This can take a few minutes.", step.label()));
            });
        }

        if let Some(step) = self.failed_step {
            ui.add_space(4.0);
            ui.colored_label(ui.visuals().error_fg_color, format!("{} failed. Open Details below to see why.", step.label()));
        }

        if let Some(error) = &self.error {
            ui.add_space(4.0);
            ui.colored_label(ui.visuals().error_fg_color, error);
        }

    }

    /// Whether the setup's step running installs a tool.
    fn running_tool_step(&self) -> bool {
        matches!(self.job_step, Some(SetupStep::Python3 | SetupStep::Python27))
    }

    /// Ask for the game's directory in the system's folder picker.
    fn choose_game_dir(&mut self) {

        let mut dialog = rfd::FileDialog::new().set_title("Choose the World of Tanks folder");
        if self.game_found() {
            dialog = dialog.set_directory(self.game_dir());
        }

        if let Some(dir) = dialog.pick_folder() {
            self.settings.game_dir = dir.display().to_string();
            self.error = self.settings.game_dir_problem().map(str::to_string);
            self.read_game();
        }

    }

    /// Look for the game where it is installed by default.
    fn detect_game_dir(&mut self) {

        match settings::detect_game_dir() {
            Some(found) => {
                self.settings.game_dir = found.display().to_string();
                self.error = None;
            }
            None => self.error = Some(String::from("World of Tanks was not found: choose its folder.")),
        }

        self.read_game();

    }

    /// Add our server to the game's server list.
    fn add_local_server(&mut self) {

        match game::add_local_server(self.game_dir()) {
            Ok(()) => self.log.push("[gui] Added the server to the game's server list"),
            Err(e) => self.error = Some(format!("Failed to add the server to the game's server list: {e}")),
        }

        self.read_game();

    }

    /// The Play button, or the running server's state and its Stop button.
    fn play_ui(&mut self, ui: &mut Ui) {

        let Some(server) = &mut self.server else {

            let problem = self.settings.server_args_problem();
            let ready = self.game_found() && self.game.mod_installed() && self.game.server_listed();
            let can_start = self.game_found() && problem.is_none();

            let play = Button::new(RichText::new("Play").size(18.0).strong())
                .min_size(vec2(PLAY_BUTTON_SIZE[0], PLAY_BUTTON_SIZE[1]));
            if ui.add_enabled(ready && can_start, play).clicked() {
                self.start_server(ui.ctx());
                self.start_game();
            }

            if !ready {
                ui.weak("Finish the setup above first.");
            } else {
                ui.weak("Starts the server, then the game.");
            }

            if let Some(problem) = problem.filter(|_| self.game_found()) {
                ui.colored_label(ui.visuals().error_fg_color, format!("Check the options: {problem}"));
            }

            if ui.add_enabled(can_start, Button::new("Start the server only")).clicked() {
                self.start_server(ui.ctx());
            }

            return;

        };

        let stopping = server.stop_requested();
        ui.horizontal(|ui| {
            ui.spinner();
            let state = if stopping { "Server stopping..." } else { "Server running" };
            ui.label(RichText::new(state).strong().color(DONE_COLOR));
        });

        let server_name = game::local_server_name();
        ui.label(format!("In the game's login screen, choose the {server_name} server, then log in with any name."));

        let mut start_game = false;
        ui.horizontal(|ui| {

            start_game = ui.button("Start the game").clicked();

            if !stopping {
                if ui.button("Stop the server").clicked() {
                    if let Err(e) = server.stop() {
                        self.log.push(&format!("[gui] Failed to stop the server: {e}"));
                    }
                }
            } else if ui.button("Force stop").clicked() {
                if let Err(e) = server.kill() {
                    self.log.push(&format!("[gui] Failed to kill the server: {e}"));
                }
            }

        });

        if start_game {
            self.start_game();
        }

    }

    /// The server's options, for its battles.
    fn options_ui(&mut self, ui: &mut Ui) {

        let running = self.server.is_some();
        ui.add_enabled_ui(!running, |ui| {

            if running {
                ui.weak("Stop the server to change its options.");
            }

            ui.label("Vehicles added to your garage, one per line, as nation:name");
            ui.add(TextEdit::multiline(&mut self.settings.vehicles)
                .hint_text("uk:GB98_T95_FV4201_Chieftain")
                .desired_rows(3)
                .desired_width(f32::INFINITY));

            ui.label("Maps of random battles, one per line, every map if none");
            ui.add(TextEdit::multiline(&mut self.settings.maps)
                .hint_text("02_malinovka")
                .desired_rows(2)
                .desired_width(f32::INFINITY));

            ui.horizontal(|ui| {
                ui.label("Vehicles per team");
                ui.add(DragValue::new(&mut self.settings.team_size).range(1..=15));
            });

            ui.checkbox(&mut self.settings.same_team, "Put the players in the same team");
            ui.checkbox(&mut self.settings.start_loaded, "Start battles with guns loaded");
            ui.checkbox(&mut self.settings.lan, "Let other computers on my network join");

        });

    }

    /// The developer's settings: the server's mode, its command, and Python 2.7's.
    fn developer_ui(&mut self, ui: &mut Ui) {

        let running = self.server.is_some();
        ui.add_enabled_ui(!running, |ui| {

            ui.horizontal(|ui| {
                ui.label("Mode");
                for mode in ServerMode::ALL {
                    ui.radio_value(&mut self.settings.mode, mode, mode.label());
                }
            });
            ui.weak(self.settings.mode.description());

            if self.settings.mode == ServerMode::Proxy {

                ui.label("Real login app, as ip:port");
                ui.add(TextEdit::singleline(&mut self.settings.real_login_app)
                    .hint_text("203.0.113.7:20016")
                    .desired_width(f32::INFINITY));

                ui.label("Capture file, none if empty");
                ui.add(TextEdit::singleline(&mut self.settings.capture)
                    .hint_text("proxy-dump.gz")
                    .desired_width(f32::INFINITY));

            }

        });

        ui.add_space(4.0);
        ui.label("Command line");
        ui.add(Label::new(RichText::new(self.settings.server_command()).monospace().small()).wrap());

        ui.add_space(4.0);
        ui.label("Python 2.7 command of the client mod's build, found if empty");
        let found_python27 = self.tools()
            .and_then(|tools| tools.python27())
            .unwrap_or_else(|| String::from("py -2"));

        ui.horizontal(|ui| {

            ui.add(TextEdit::singleline(&mut self.settings.python27)
                .hint_text(found_python27)
                .desired_width(ui.available_width() - 110.0));

            if ui.button("Check again").clicked() {
                self.find_tools(ui.ctx());
                self.read_game();
            }

        });

    }

    /// The log of the processes it runs.
    fn log_ui(&mut self, ui: &mut Ui) {

        ui.horizontal(|ui| {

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
                .id_salt("log")
                .max_height(LOG_HEIGHT)
                .auto_shrink([false, true])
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

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {

        self.poll_processes(ui.ctx());
        if self.server.is_some() || self.job.is_some() {
            ui.ctx().request_repaint_after(PROCESS_POLL);
        }

        CentralPanel::default().show(ui, |ui| {
            ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| self.page_ui(ui));
        });

    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

}

impl Drop for GuiApp {

    /// Kill its processes with the window, so that none outlives it, but the game.
    fn drop(&mut self) {

        if let Some(server) = &mut self.server {
            let _ = server.kill();
        }

        if let Some(job) = &mut self.job {
            let _ = job.kill();
        }

    }

}

/// A card of the page, framed, with this title.
fn card(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui)) {
    Frame::group(ui.style())
        .inner_margin(14.0)
        .corner_radius(8.0)
        .show(ui, |ui| {

            ui.set_width(ui.available_width());
            ui.heading(title);
            ui.add_space(6.0);

            add_contents(ui);

        });
}

/// A step of the setup: its state's mark, its title and what it is, then its buttons.
fn step_row(ui: &mut Ui, state: StepState, title: &str, detail: &str, add_buttons: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {

        step_mark(ui, state);

        ui.vertical(|ui| {
            ui.set_width((ui.available_width() - 170.0).max(160.0));
            let title = RichText::new(title).strong();
            ui.label(if state == StepState::Waiting { title.weak() } else { title });
            ui.add(Label::new(RichText::new(detail).weak()).wrap());
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add_buttons);

    });
    ui.add_space(4.0);
}

/// A step's mark: a check in a green disc once done, a spinner while being done, else a
/// circle, faint while waiting. Drawn rather than written, as egui's fonts lack these
/// symbols.
fn step_mark(ui: &mut Ui, state: StepState) {

    if state == StepState::Working {
        ui.add_sized(vec2(MARK_SIZE, MARK_SIZE), egui::Spinner::new());
        return;
    }

    let rect = ui.allocate_exact_size(vec2(MARK_SIZE, MARK_SIZE), Sense::hover()).0;
    let center = rect.center();
    let radius = MARK_SIZE / 2.0 - 1.0;
    let painter = ui.painter();

    match state {
        StepState::Done => {
            let check = Stroke::new(2.0, Color32::BLACK);
            let corner = center + vec2(-1.5, 4.0);
            painter.circle_filled(center, radius, DONE_COLOR);
            painter.line_segment([center + vec2(-5.0, 0.0), corner], check);
            painter.line_segment([corner, center + vec2(5.0, -4.5)], check);
        }
        StepState::Todo => {
            painter.circle_stroke(center, radius, Stroke::new(1.5, ui.visuals().text_color()));
        }
        StepState::Waiting |
        StepState::Working => {
            painter.circle_stroke(center, radius, Stroke::new(1.5, ui.visuals().weak_text_color()));
        }
    }

}

/// What the client mod's build misses of the tools, in a sentence.
fn tools_missing(tools: &GuiTools) -> String {

    let missing = [
        (!tools.has_python3()).then_some("Python 3"),
        (!tools.has_python27()).then_some("Python 2.7"),
    ];
    let missing = missing.into_iter().flatten().collect::<Vec<_>>().join(" and ");

    if cfg!(windows) {
        format!("Missing {missing}, needed to build the client mod. Install sets it up for you, with winget.")
    } else {
        format!("Missing {missing}, needed to build the client mod.")
    }

}
