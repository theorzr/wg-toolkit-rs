//! The window showing a cluster, `hub gui`: it links with its hubs as an observer, see
//! [`wgtk::hub`]'s "Observing", asks each what it knows every second, and draws the
//! cluster as the one selected knows it.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use std::net::SocketAddr;

use eframe::egui::epaint::{PathShape, PathStroke};
use eframe::egui::{self, Color32, RichText};

use wgtk::hub::{
    HubAppId, HubAppSnapshot, HubAppState, HubGlobalSnapshot, HubSnapshot, HubStream, HubStreamEvent,
    Message, Role,
};

use crate::{CliResult, HubGuiArgs};


/// How often each hub is asked what it knows. Our choice.
const OBSERVE_PERIOD: Duration = Duration::from_secs(1);
/// How often the window looks at its links. Our choice.
const REFRESH_PERIOD: Duration = Duration::from_millis(100);
/// How old a snapshot is, at most, to be taken as current. Our choice.
const STALE_AGE: Duration = Duration::from_secs(3);
/// How many loads a history keeps: two minutes, one a snapshot. Our choice.
const HISTORY_LEN: usize = 120;
/// The load up to which an app is shown as having plenty of time left. Our choice.
const LOW_LOAD: f32 = 0.5;
/// The load from which an app is shown as having little time left. Our choice.
const HIGH_LOAD: f32 = 0.75;
/// The load from which an app is shown as having no time left: always working, it still
/// spends an instant looking for packets. Our choice.
const FULL_LOAD: f32 = 0.95;
/// The load at the top of the graphs, above a full one so that its line stays clear of the
/// edge. Our choice.
const GRAPH_TOP_LOAD: f32 = 1.1;
/// The size of the graph of a load, in points.
const GRAPH_SIZE: egui::Vec2 = egui::vec2(180.0, 28.0);
/// The size of the dot telling the state of a hub, in points.
const DOT_SIZE: egui::Vec2 = egui::vec2(10.0, 10.0);
/// The space between the cells of the table of apps, in points.
const CELL_SPACING: egui::Vec2 = egui::vec2(24.0, 8.0);
/// The colour of what goes well.
const GOOD_COLOR: Color32 = Color32::from_rgb(64, 170, 90);
/// The colour of what deserves a look.
const WARNING_COLOR: Color32 = Color32::from_rgb(225, 160, 40);
/// The colour of what goes wrong.
const BAD_COLOR: Color32 = Color32::from_rgb(215, 70, 65);
/// The colour of a load of 1 and more.
const OVERLOAD_COLOR: Color32 = Color32::from_rgb(150, 80, 200);
/// The loads having each colour, those between two of them having a blend of theirs. Our
/// choice.
const LOAD_COLORS: [(f32, Color32); 4] = [
    (LOW_LOAD, GOOD_COLOR),
    (HIGH_LOAD, WARNING_COLOR),
    (FULL_LOAD, BAD_COLOR),
    (1.0, OVERLOAD_COLOR),
];


pub fn cmd_hub_gui(args: HubGuiArgs) -> CliResult<()> {

    let hubs = args.hub.iter()
        .map(|&addr| ObservedHub::connect(addr))
        .collect::<CliResult<Vec<_>>>()?;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 720.0]),
        ..Default::default()
    };

    let window = ClusterWindow { hubs, selected: 0 };
    eframe::run_native("wgtk cluster", options, Box::new(|_| Ok(Box::new(window))))
        .map_err(|e| format!("Failed to open the window: {e}"))

}


/// The window showing a cluster.
struct ClusterWindow {
    /// The cluster's hubs.
    hubs: Vec<ObservedHub>,
    /// The index of the hub whose snapshot is shown.
    selected: usize,
}

/// A hub, and what the window last learned from it.
struct ObservedHub {
    /// Where it listens.
    addr: SocketAddr,
    /// The link with it.
    link: HubStream,
    /// Whether it is linked now.
    linked: bool,
    /// When it is next asked what it knows.
    next_observe: Instant,
    /// The last snapshot it answered, none yet.
    snapshot: Option<HubSnapshot>,
    /// When that snapshot came.
    snapshot_at: Instant,
    /// The last loads of each of its apps.
    load_histories: HashMap<HubAppId, LoadHistory>,
}

/// The last loads of an app, oldest first, at most [`HISTORY_LEN`].
#[derive(Default)]
struct LoadHistory(VecDeque<f32>);

impl eframe::App for ClusterWindow {

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for hub in &mut self.hubs {
            hub.poll();
        }
        ctx.request_repaint_after(REFRESH_PERIOD);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {

        egui::Panel::top("hubs").show(ui, |ui| {
            ui.add_space(4.0);
            self.show_hubs(ui);
            ui.add_space(4.0);
        });

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                self.hubs[self.selected].show(ui);
            });
        });

    }

}

impl ClusterWindow {

    /// Show the hubs, each with its state, to select one.
    fn show_hubs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for (index, hub) in self.hubs.iter().enumerate() {
                let dot = ui.allocate_painter(DOT_SIZE, egui::Sense::hover());
                dot.1.circle_filled(dot.0.rect.center(), DOT_SIZE.x / 2.0, hub.color());
                ui.selectable_value(&mut self.selected, index, format!("Hub {}", hub.addr));
            }
        });
    }

}

impl ObservedHub {

    /// Link with the hub listening there, in the background.
    fn connect(addr: SocketAddr) -> CliResult<Self> {
        let link = HubStream::connect(addr, Role::Observer, None)
            .map_err(|e| format!("Failed to link with the hub at {addr}: {e}"))?;
        Ok(Self {
            addr,
            link,
            linked: false,
            next_observe: Instant::now(),
            snapshot: None,
            snapshot_at: Instant::now(),
            load_histories: HashMap::new(),
        })
    }

    /// Handle what came on its link, and ask it what it knows once due.
    fn poll(&mut self) {

        while let Some(event) = self.link.try_event() {
            match event {
                HubStreamEvent::Linked(()) => {
                    self.linked = true;
                    self.next_observe = Instant::now();
                    // A hub started again gives its apps' ids anew.
                    self.load_histories.clear();
                    self.snapshot = None;
                }
                HubStreamEvent::Unlinked(()) => {
                    self.linked = false;
                }
                HubStreamEvent::Message((), Message::Snapshoted { snapshot }) => {
                    self.learn(snapshot);
                }
                HubStreamEvent::Message((), _) => {}
            }
        }

        // Failing to send, it is unlinked, and asked once it links again.
        if self.linked && self.next_observe <= Instant::now() {
            self.next_observe = Instant::now() + OBSERVE_PERIOD;
            let _ = self.link.send(&Message::Snapshot);
        }

    }

    /// Keep a snapshot it answered, with the loads it tells, those of apps gone forgotten.
    fn learn(&mut self, snapshot: HubSnapshot) {

        self.load_histories.retain(|id, _| snapshot.apps().iter().any(|app| app.id() == *id));

        for app in snapshot.apps() {
            if let Some(load) = app.load() {
                self.load_histories.entry(app.id())
                    .or_default()
                    .push(load);
            }
        }

        self.snapshot = Some(snapshot);
        self.snapshot_at = Instant::now();

    }

    /// Whether its last snapshot tells how the cluster is now.
    fn is_current(&self) -> bool {
        self.linked && self.snapshot.is_some() && self.snapshot_at.elapsed() < STALE_AGE
    }

    /// The colour of its state.
    fn color(&self) -> Color32 {
        if self.is_current() {
            GOOD_COLOR
        } else if self.linked {
            WARNING_COLOR
        } else {
            BAD_COLOR
        }
    }

    /// Show the cluster as it knows it, faded once it no longer tells.
    fn show(&self, ui: &mut egui::Ui) {

        let Some(snapshot) = &self.snapshot else {
            ui.weak(format!("Waiting for the hub at {}", self.addr));
            return;
        };

        if !self.is_current() {
            let age = self.snapshot_at.elapsed().as_secs();
            ui.colored_label(BAD_COLOR, format!("The hub no longer answers: this is from {age} s ago"));
            ui.set_opacity(0.5);
        }

        show_totals(ui, snapshot);

        for global in snapshot.globals().iter().filter(|global| global.host().is_none()) {
            ui.colored_label(WARNING_COLOR, format!("{} is being hosted, {} calls held", global.name(), global.held_calls()));
        }

        ui.separator();

        self.show_apps(ui, snapshot);

    }

    /// Show the apps as a table, one a row: by role, those draining last.
    fn show_apps(&self, ui: &mut egui::Ui, snapshot: &HubSnapshot) {

        let mut apps = snapshot.apps().iter().collect::<Vec<_>>();
        apps.sort_by_key(|app| (app.state() == HubAppState::Draining, app.role() as u8, app.id()));

        egui::Grid::new("apps").striped(true).spacing(CELL_SPACING).show(ui, |ui| {

            for title in ["App", "Address", "State", "Clients", "Load", "Globals"] {
                ui.weak(title);
            }
            ui.end_row();

            for app in apps {
                self.show_app(ui, app, snapshot.globals());
                ui.end_row();
            }

        });

    }

    /// Show an app as the cells of a row, with the globals among these it hosts.
    fn show_app(&self, ui: &mut egui::Ui, app: &HubAppSnapshot, globals: &[HubGlobalSnapshot]) {

        ui.label(RichText::new(role_name(app.role())).strong());
        ui.monospace(app.bind().map(|bind| bind.to_string()).unwrap_or_default());
        show_state(ui, app);
        show_clients(ui, app);

        // One that starts has none yet, its row already as tall as with one.
        if let Some(load) = app.load() {
            self.load_histories[&app.id()].show(ui, load);
        } else {
            ui.allocate_space(egui::vec2(0.0, GRAPH_SIZE.y));
        }

        let globals = globals.iter()
            .filter(|global| global.host() == Some(app.id()))
            .map(HubGlobalSnapshot::name)
            .collect::<Vec<_>>();
        ui.monospace(globals.join("\n"));

    }

}

impl LoadHistory {

    /// Add a load, forgetting the oldest one once full.
    fn push(&mut self, load: f32) {
        self.0.push_back(load);
        if self.0.len() > HISTORY_LEN {
            self.0.pop_front();
        }
    }

    /// Show the current load, then this history as a graph. The curve's colour
    /// follows its height. Loads above [`GRAPH_TOP_LOAD`] stay at the top.
    fn show(&self, ui: &mut egui::Ui, current_load: f32) {

        // As tall as the graph from the start, for the cell to be centred in its row.
        let size = egui::vec2(ui.available_width(), GRAPH_SIZE.y);
        let layout = egui::Layout::left_to_right(egui::Align::Center);

        ui.allocate_ui_with_layout(size, layout, |ui| {

            let text = format!("{:>6.2} %", current_load * 100.0);
            ui.label(RichText::new(text).monospace().color(load_color(current_load)));

            let area = ui.allocate_painter(GRAPH_SIZE, egui::Sense::hover());
            let rect = area.0.rect;
            let painter = area.1;
            painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);

            let step = rect.width() / (HISTORY_LEN - 1) as f32;
            let load_height = rect.height() / GRAPH_TOP_LOAD;
            let points = self.0.iter()
                .rev()
                .enumerate()
                .map(|(age, load)| egui::pos2(
                    rect.right() - age as f32 * step,
                    rect.bottom() - load.min(GRAPH_TOP_LOAD) * load_height,
                ))
                .collect::<Vec<_>>();

            let stroke = PathStroke::new_uv(1.5, move |_, point| {
                load_color((rect.bottom() - point.y) / load_height)
            });
            painter.add(PathShape::line(points, stroke));

        });

    }

}

/// Show what the cluster has in all, as a hub knows it.
fn show_totals(ui: &mut egui::Ui, snapshot: &HubSnapshot) {

    let players = snapshot.apps().iter()
        .filter(|app| app.role().hosts_clients())
        .map(HubAppSnapshot::players)
        .sum::<u32>();

    let registered = snapshot.apps().iter()
        .filter(|app| app.state() == HubAppState::Registered)
        .count();
    let draining = snapshot.apps().iter()
        .filter(|app| app.state() == HubAppState::Draining)
        .count();

    ui.horizontal(|ui| {
        ui.heading(format!("{players} players"));
        ui.label(format!("{registered} base apps taking clients, {draining} draining"));
        ui.label(format!("{} globals", snapshot.globals().len()));
        ui.label(format!("{} clients routed", snapshot.routed_clients()));
    });

}

/// Show the clients of an app, then those on their way to it and from it, if any.
fn show_clients(ui: &mut egui::Ui, app: &HubAppSnapshot) {
    ui.horizontal(|ui| {
        ui.monospace(format!("{:>7}", app.players()));
        if app.arriving_clients() != 0 {
            let arriving = RichText::new(format!("+{}", app.arriving_clients())).monospace();
            ui.colored_label(WARNING_COLOR, arriving)
                .on_hover_text("Arriving: on their way here, not logged in yet");
        }
        if app.leaving_clients() != 0 {
            let leaving = RichText::new(format!("-{}", app.leaving_clients())).monospace();
            ui.colored_label(WARNING_COLOR, leaving)
                .on_hover_text("Leaving: on their way to another base app");
        }
    });
}

/// The name of a role, for the user.
fn role_name(role: Role) -> &'static str {
    match role {
        Role::Observer => "Observer",
        Role::Login => "Login app",
        Role::Base => "Base app",
        Role::BaseProxy => "Base proxy",
    }
}

/// Show whether an app takes clients: it does once started, telling its load, until it
/// drains.
fn show_state(ui: &mut egui::Ui, app: &HubAppSnapshot) {
    match app.state() {
        HubAppState::Linked if app.load().is_none() => ui.colored_label(WARNING_COLOR, "starting"),
        HubAppState::Linked |
        HubAppState::Registered => ui.colored_label(GOOD_COLOR, "running"),
        HubAppState::Draining => ui.colored_label(WARNING_COLOR, "draining"),
    };
}

/// The colour of a load, see [`LOAD_COLORS`].
fn load_color(load: f32) -> Color32 {

    let next = LOAD_COLORS.partition_point(|stop| stop.0 <= load);
    if next == 0 {
        return LOAD_COLORS[0].1;
    } else if next == LOAD_COLORS.len() {
        return LOAD_COLORS[next - 1].1;
    }

    let below = LOAD_COLORS[next - 1];
    let above = LOAD_COLORS[next];
    below.1.lerp_to_gamma(above.1, (load - below.0) / (above.0 - below.0))

}
