//! The window showing the database that a cluster shares. It reads it every second, and
//! only writes the names, the emails, the permissions and the new passwords of the accounts, and deletes those picked. It
//! isn't connected to any app.

use std::time::{Duration, Instant, SystemTime};
use std::path::{Path, PathBuf};
use std::collections::HashMap;
use std::io::{self, Write};
use std::fs;

#[cfg(target_os = "linux")]
use winit::{event_loop::EventLoopBuilder, platform::x11::EventLoopBuilderExtX11};
use eframe::egui::epaint::{PathShape, PathStroke};
use eframe::egui::{self, Color32, RichText};

use wgtk::app::db::{
    AccountEmail, AccountId, AccountPermissions, AccountRecord, BaseId, BaseRecord, Database, EntityRecord, LoadRecord,
    LEASE_DURATION,
};
use wgtk::program::ProgramResult;
use wgtk::app::login::Password;


/// A directory that only exists under WSLg, which displays the windows of a Linux running in Windows.
#[cfg(target_os = "linux")]
const WSLG_DIR: &str = "/mnt/wslg";
/// How often the database is read. Our choice.
const READ_PERIOD: Duration = Duration::from_secs(1);
/// How long the graphs of the loads go back. Our choice.
const GRAPH_DURATION: Duration = Duration::from_secs(120);
/// The load up to which a base app is shown as having plenty of time left. Our choice.
const LOW_LOAD: f32 = 0.5;
/// The load from which a base app is shown as having little time left. Our choice.
const HIGH_LOAD: f32 = 0.75;
/// The load from which a base app is shown as having no time left: always working, it still
/// spends an instant looking for packets. Our choice.
const FULL_LOAD: f32 = 0.95;
/// The load at the top of the graphs, above a full one so that its line stays clear of the
/// edge. Our choice.
const GRAPH_TOP_LOAD: f32 = 1.1;
/// The size of the graph of a load, in points.
const GRAPH_SIZE: egui::Vec2 = egui::vec2(180.0, 28.0);
/// A day, in seconds.
const DAY_SECS: u64 = 24 * 60 * 60;
/// The space between the cells of the tables, in points.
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


/// Show this database, in this file, until its window is closed.
pub fn show(file: &Path, database: Box<dyn Database>) -> ProgramResult<()> {

    let window = DatabaseWindow::new(file, database);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 720.0]),
        #[cfg(target_os = "linux")]
        event_loop_builder: Some(Box::new(choose_display)),
        ..Default::default()
    };

    eframe::run_native("wgtk database", options, Box::new(|_| Ok(Box::new(window))))
        .map_err(|e| format!("Failed to open the window: {e}"))

}

/// Have the window displayed through X11 under WSLg, whose Wayland compositor crashes as a window is resized, closing them
/// all. Elsewhere, it is as the desktop has it.
#[cfg(target_os = "linux")]
fn choose_display(event_loop: &mut EventLoopBuilder<eframe::UserEvent>) {
    if Path::new(WSLG_DIR).exists() {
        event_loop.with_x11();
    }
}


/// The window showing a database, and what it last read of it.
struct DatabaseWindow {
    /// Its file, as shown.
    file: PathBuf,
    /// The database.
    database: Box<dyn Database>,
    /// When it is next read.
    next_read: Instant,
    /// What was last read.
    content: DatabaseContent,
    /// Why it couldn't be read since, if so.
    read_error: Option<io::Error>,
    /// Why the last account changed couldn't be, if so.
    change_error: Option<io::Error>,
    /// The last password reset, shown until it is hidden: it can't be read again.
    new_password: Option<NewPassword>,
    /// The name, the email or the permission being written, if any.
    account_edit: Option<AccountEdit>,
    /// What the names or the emails of the accounts shown have in them, whatever its case.
    account_filter: String,
    /// For how many days at least the accounts shown weren't seen, 0 for them all.
    unseen_days: u64,
    /// The file that an account's data was last written to, shown until it is hidden.
    exported_file: Option<PathBuf>,
}

/// The random password that an account was given, to be told to its player.
struct NewPassword {
    /// The account's name.
    account_name: String,
    /// The password.
    password: Password,
}

/// What is changed of an account.
enum AccountChange {
    /// Its password, to a random one.
    ResetPassword,
    /// This permission, taken from it.
    RemovePermission(String),
    /// Its name, its email or one more permission, still to be written.
    Edit(AccountField),
    /// Nothing, all that is kept of it being written to a file.
    Export,
    /// It is deleted, with all that is kept of it.
    Delete,
}

/// What is written of an account in the window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AccountField {
    /// Its name.
    Name,
    /// Its email.
    Email,
    /// One more permission.
    Permission,
}

/// A new name, email or permission of an account, being written.
struct AccountEdit {
    /// The account, as it was.
    account: AccountRecord,
    /// What is written of it.
    field: AccountField,
    /// The text written.
    text: String,
}

/// What is read of a database.
#[derive(Default)]
struct DatabaseContent {
    /// The bases alive, by id.
    bases: Vec<BaseRecord>,
    /// The loads that the bases told for [`GRAPH_DURATION`], the oldest first.
    loads: Vec<LoadRecord>,
    /// The entities they host that are the only ones of their type, by type.
    entities: Vec<EntityRecord>,
    /// The accounts, by id.
    accounts: Vec<AccountRecord>,
    /// The base that the client of each account is on, those without one left out.
    client_bases: HashMap<AccountId, BaseId>,
}

impl eframe::App for DatabaseWindow {

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.next_read <= Instant::now() {
            self.next_read = Instant::now() + READ_PERIOD;
            self.read();
        }
        ctx.request_repaint_after(self.next_read.saturating_duration_since(Instant::now()));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.show(ui));
        });
    }

}

impl DatabaseWindow {

    /// The window of this database, in this file, not read yet.
    fn new(file: &Path, database: Box<dyn Database>) -> Self {
        Self {
            file: file.to_path_buf(),
            database,
            next_read: Instant::now(),
            content: DatabaseContent::default(),
            read_error: None,
            change_error: None,
            new_password: None,
            account_edit: None,
            account_filter: String::new(),
            unseen_days: 0,
            exported_file: None,
        }
    }

    /// Read the database, keeping what was read before if it fails.
    fn read(&mut self) {
        match DatabaseContent::read(&*self.database) {
            Ok(content) => {
                self.content = content;
                self.read_error = None;
            }
            Err(e) => self.read_error = Some(e),
        }
    }

    /// Show the database as last read, then change the account picked, if any.
    fn show(&mut self, ui: &mut egui::Ui) {

        ui.weak(self.file.display().to_string());
        if let Some(e) = &self.read_error {
            ui.colored_label(BAD_COLOR, format!("Failed to read the database, shown as it was: {e}"));
        }
        if let Some(e) = &self.change_error {
            ui.colored_label(BAD_COLOR, format!("Failed to change an account: {e}"));
        }

        self.content.show_totals(ui);
        ui.separator();
        self.content.show_bases(ui);
        ui.separator();

        ui.horizontal(|ui| {
            ui.label("Accounts of name or email");
            ui.text_edit_singleline(&mut self.account_filter);
            ui.label("not seen for");
            ui.add(egui::DragValue::new(&mut self.unseen_days).suffix(" days"));
        });
        self.show_new_password(ui);
        self.show_exported_file(ui);
        self.show_account_edit(ui);

        if let Some((account, change)) = self.content.show_accounts(ui, &self.account_filter, self.unseen_days) {
            self.change_error = self.change_account(&account, change).err();
            self.next_read = Instant::now();
        }

    }

    /// Show the last password reset, if any, to be copied then hidden.
    fn show_new_password(&mut self, ui: &mut egui::Ui) {

        let Some(new_password) = &self.new_password else { return };
        let mut hidden = false;

        ui.horizontal(|ui| {
            ui.label(format!("New password of {}:", new_password.account_name));
            ui.monospace(RichText::new(new_password.password.as_str()).strong());
            if ui.button("Copy").clicked() {
                ui.ctx().copy_text(new_password.password.as_str().to_string());
            }
            hidden = ui.button("Hide").on_hover_text("It can't be shown again").clicked();
        });

        if hidden {
            self.new_password = None;
        }

    }

    /// Show the file that an account's data was last written to, if any, to be hidden.
    fn show_exported_file(&mut self, ui: &mut egui::Ui) {

        let Some(file) = &self.exported_file else { return };
        let mut hidden = false;

        ui.horizontal(|ui| {
            ui.label("Data written to:");
            ui.monospace(file.display().to_string());
            hidden = ui.button("Hide").clicked();
        });

        if hidden {
            self.exported_file = None;
        }

    }

    /// Show the name, the email or the permission being written, if any, to be saved or not. It stays there if it can't be
    /// saved.
    fn show_account_edit(&mut self, ui: &mut egui::Ui) {

        let Some(account_edit) = &mut self.account_edit else { return };
        let mut saved = false;
        let mut cancelled = false;

        ui.horizontal(|ui| {

            let account_name = &account_edit.account.name;
            let (label, effect) = match account_edit.field {
                AccountField::Name => {
                    (format!("New name of {account_name}:"), "The player logs in with it from then on")
                }
                AccountField::Email => {
                    (format!("New email of {account_name}, empty for none:"), "It is taken as confirmed, its player not being asked")
                }
                AccountField::Permission => {
                    (
                        format!("New permission of {account_name}:"),
                        "As the game names it, `battle.debug` say, `battle.*` for all those of battles, or `*` for all. \
                        It counts from the player's next login",
                    )
                }
            };

            ui.label(label);
            ui.text_edit_singleline(&mut account_edit.text);
            saved = ui.button("Save").on_hover_text(effect).clicked();
            cancelled = ui.button("Cancel").clicked();

        });

        if saved {
            self.change_error = account_edit.save(&*self.database).err();
            self.next_read = Instant::now();
        }

        if cancelled || (saved && self.change_error.is_none()) {
            self.account_edit = None;
        }

    }

    /// Make this change to an account.
    fn change_account(&mut self, account: &AccountRecord, change: AccountChange) -> io::Result<()> {

        let changed = match change {
            AccountChange::ResetPassword => {
                let password = Password::random();
                let changed = self.database.account_set_password(account.id, &password.hash()?)?;
                if changed {
                    self.new_password = Some(NewPassword { account_name: account.name.clone(), password });
                }
                changed
            }
            AccountChange::RemovePermission(permission) => {
                self.database.account_remove_permission(account.id, &permission)?
            }
            AccountChange::Edit(field) => {
                self.account_edit = Some(AccountEdit::new(account.clone(), field));
                true
            }
            AccountChange::Export => {
                let data = self.database.account_export(account.id)?;
                if let Some(data) = &data {
                    let file = std::path::absolute(format!("{}-data.json", account.name))?;
                    write_private(&file, &format!("{data:#}\n"))?;
                    self.exported_file = Some(file);
                }
                data.is_some()
            }
            AccountChange::Delete => {
                self.database.account_delete(account.id)?
            }
        };

        if changed { Ok(()) } else { Err(io::Error::other("it is gone")) }

    }

}

impl AccountEdit {

    /// Write this of an account, from what it is.
    fn new(account: AccountRecord, field: AccountField) -> Self {

        let text = match field {
            AccountField::Name => account.name.clone(),
            AccountField::Email => account.email.as_ref().map(|email| email.address.clone()).unwrap_or_default(),
            AccountField::Permission => String::new(),
        };

        Self { account, field, text }

    }

    /// Give the account what is written.
    fn save(&self, database: &dyn Database) -> io::Result<()> {

        let text = self.text.trim();
        let changed = match self.field {
            AccountField::Name => {
                if !AccountRecord::is_name_allowed(text) {
                    return Err(io::Error::other("a name has 3 to 24 letters, digits, `_`, `-` or `.`"));
                }
                database.account_set_name(self.account.id, text)?
            }
            AccountField::Email => {
                if !text.is_empty() && !AccountEmail::is_real(text) {
                    return Err(io::Error::other(format!("{text} isn't an email")));
                }
                let email = AccountEmail { address: text.to_string(), confirmed: true };
                database.account_set_email(self.account.id, Some(&email).filter(|_| !text.is_empty()))?
            }
            AccountField::Permission => {
                if !AccountPermissions::is_name_allowed(text) {
                    return Err(io::Error::other(
                        "a permission is of words of lower case letters, digits, `_` or `-`, separated by dots, the last may be `*`",
                    ));
                }
                if !database.account_add_permission(self.account.id, text)? {
                    return Err(io::Error::other("it is gone"));
                }
                true
            }
        };

        if changed { Ok(()) } else { Err(io::Error::other(format!("another account has {text}, or this one is gone"))) }

    }

}

impl DatabaseContent {

    /// Read all of it.
    fn read(database: &dyn Database) -> io::Result<Self> {

        let accounts = database.account_records()?;
        let account_ids = accounts.iter().map(|account| account.id).collect::<Vec<_>>();

        Ok(Self {
            bases: database.base_records()?,
            loads: database.base_loads(GRAPH_DURATION)?,
            entities: database.entity_records()?,
            client_bases: database.client_bases_of(&account_ids)?,
            accounts,
        })

    }

    /// Show what the cluster has in all.
    fn show_totals(&self, ui: &mut egui::Ui) {

        let players = self.bases.iter()
            .map(|base| base.status.players)
            .sum::<u32>();

        let draining = self.bases.iter()
            .filter(|base| base.status.draining)
            .count();

        ui.horizontal(|ui| {
            ui.heading(format!("Players: {players}"));
            ui.label(format!("Bases: {} taking clients, {draining} draining", self.bases.len() - draining));
            ui.label(format!("Entities: {}", self.entities.len()));
            ui.label(format!("Accounts: {}", self.accounts.len()));
        });

    }

    /// Show the bases as a table, one a row, those draining last.
    fn show_bases(&self, ui: &mut egui::Ui) {

        let mut bases = self.bases.iter().collect::<Vec<_>>();
        bases.sort_by_key(|base| (base.status.draining, base.id));

        egui::Grid::new("bases").striped(true).spacing(CELL_SPACING).show(ui, |ui| {

            for title in ["Base", "Address", "State", "Players", "Load", "Entities"] {
                ui.weak(title);
            }
            ui.end_row();

            for base in bases {
                self.show_base(ui, base);
                ui.end_row();
            }

        });

    }

    /// Show a base as the cells of a row, with the entities that it hosts, the only ones of their type.
    fn show_base(&self, ui: &mut egui::Ui, base: &BaseRecord) {

        ui.label(RichText::new(base.id.to_string()).strong());

        let publish_addrs = base.publish_addrs.iter()
            .map(|publish_addr| publish_addr.to_string())
            .collect::<Vec<_>>();

        ui.monospace(publish_addrs.join("\n"))
            .on_hover_text(format!("Reached by the other bases on {}", base.peer_addr));

        if base.status.draining {
            ui.colored_label(WARNING_COLOR, "draining");
        } else {
            ui.colored_label(GOOD_COLOR, "running");
        }

        ui.monospace(format!("{:>7}", base.status.players));

        self.show_load(ui, base);

        let entities = self.entities.iter()
            .filter(|entity| entity.base_id == base.id)
            .map(|entity| entity.type_name.as_str())
            .collect::<Vec<_>>();

        ui.monospace(entities.join("\n"));

    }

    /// Show the load of a base, then the last ones it told as a graph, over [`GRAPH_DURATION`]. The curve's
    /// colour follows its height. Loads above [`GRAPH_TOP_LOAD`] stay at the top. It stops where the base's
    /// lease ended, until it told another.
    fn show_load(&self, ui: &mut egui::Ui, base: &BaseRecord) {

        // As tall as the graph from the start, for the cell to be centred in its row.
        let size = egui::vec2(ui.available_width(), GRAPH_SIZE.y);
        let layout = egui::Layout::left_to_right(egui::Align::Center);

        ui.allocate_ui_with_layout(size, layout, |ui| {

            let text = format!("{:>6.2} %", base.status.load * 100.0);
            ui.label(RichText::new(text).monospace().color(load_color(base.status.load)));

            let area = ui.allocate_painter(GRAPH_SIZE, egui::Sense::hover());
            let rect = area.0.rect;
            let painter = area.1;
            painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);

            let now = SystemTime::now();
            let second_width = rect.width() / GRAPH_DURATION.as_secs_f32();
            let load_height = rect.height() / GRAPH_TOP_LOAD;
            let points = self.loads.iter()
                .filter(|record| record.base_id == base.id)
                .map(|record| egui::pos2(
                    rect.right() - now.duration_since(record.at).unwrap_or_default().as_secs_f32() * second_width,
                    rect.bottom() - record.load.min(GRAPH_TOP_LOAD) * load_height,
                ))
                .filter(|point| point.x >= rect.left())
                .collect::<Vec<_>>();

            let stroke = PathStroke::new_uv(1.5, move |_, point| {
                load_color((rect.bottom() - point.y) / load_height)
            });
            let gap_width = LEASE_DURATION.as_secs_f32() * second_width;
            for line in points.chunk_by(|before, after| after.x - before.x <= gap_width) {
                painter.add(PathShape::line(line.to_vec(), stroke.clone()));
            }

        });

    }

    /// Show the accounts whose name or email has this in it, not seen for this many days at least, as a table, one a
    /// row. The account to change, and how, if any is.
    fn show_accounts(&self, ui: &mut egui::Ui, account_filter: &str, unseen_days: u64) -> Option<(AccountRecord, AccountChange)> {

        let account_filter = account_filter.trim().to_lowercase();
        let mut picked = None;

        egui::Grid::new("accounts").striped(true).spacing(CELL_SPACING).show(ui, |ui| {

            for title in ["Account", "Name", "Email", "Permissions", "Password", "Last seen", "Data"] {
                ui.weak(title);
            }
            ui.end_row();

            let accounts = self.accounts.iter()
                .filter(|account| {
                    account.name.to_lowercase().contains(&account_filter)
                        || account.email.as_ref().is_some_and(|email| email.address.to_lowercase().contains(&account_filter))
                })
                .filter(|account| {
                    unseen_days == 0
                        || !self.client_bases.contains_key(&account.id) && days_unseen(account).is_none_or(|days| days >= unseen_days)
                });
            for account in accounts {

                ui.monospace(account.id.to_string());
                if show_edited(ui, RichText::new(&account.name).strong()) {
                    picked = Some((account.clone(), AccountChange::Edit(AccountField::Name)));
                }
                if show_edited(ui, email_text(account)) {
                    picked = Some((account.clone(), AccountChange::Edit(AccountField::Email)));
                }
                if let Some(change) = show_permissions(ui, account) {
                    picked = Some((account.clone(), change));
                }
                if show_password_reset(ui) {
                    picked = Some((account.clone(), AccountChange::ResetPassword));
                }

                let client_base = self.client_bases.get(&account.id);
                if let Some(base) = client_base {
                    ui.label(format!("now, on base {base}"));
                } else {
                    ui.label(last_seen_text(account));
                }
                if let Some(change) = show_data(ui, client_base.is_some()) {
                    picked = Some((account.clone(), change));
                }
                ui.end_row();

            }

        });

        picked

    }

}

/// The email of an account as shown, with whether it is confirmed.
fn email_text(account: &AccountRecord) -> RichText {
    match &account.email {
        Some(email) if email.confirmed => RichText::new(&email.address),
        Some(email) => RichText::new(format!("{} (not confirmed)", email.address)).color(WARNING_COLOR),
        None => RichText::new("none").weak(),
    }
}

/// Show this text and the button to change it. Whether that one is clicked.
fn show_edited(ui: &mut egui::Ui, text: RichText) -> bool {
    ui.horizontal(|ui| {
        ui.label(text);
        ui.small_button("Edit").clicked()
    }).inner
}

/// Show the permissions of an account, each with the button to take it, then the one to give it another. What to
/// change, if one is clicked.
fn show_permissions(ui: &mut egui::Ui, account: &AccountRecord) -> Option<AccountChange> {

    let mut change = None;
    ui.vertical(|ui| {

        for permission in account.permissions.names() {
            ui.horizontal(|ui| {
                ui.monospace(permission);
                if ui.small_button("Remove").on_hover_text("It counts from the player's next login").clicked() {
                    change = Some(AccountChange::RemovePermission(permission.to_string()));
                }
            });
        }

        if ui.small_button("Add").clicked() {
            change = Some(AccountChange::Edit(AccountField::Permission));
        }

    });

    change

}

/// Show the button resetting a password, which opens another one, to confirm. Whether that one is clicked.
fn show_password_reset(ui: &mut egui::Ui) -> bool {

    let mut confirmed = false;
    ui.menu_button("Reset", |ui| {
        confirmed = ui.button("Give a random password")
            .on_hover_text("The current one won't work anymore, from the player's next login")
            .clicked();
    });

    confirmed

}

/// Show the buttons for the data of an account: one writes it to a file, the other opens a third one, deleting the account,
/// unless it is being played. What to do, if one is clicked.
fn show_data(ui: &mut egui::Ui, is_played: bool) -> Option<AccountChange> {

    let mut change = None;
    ui.horizontal(|ui| {

        if ui.small_button("Export").on_hover_text("Write all that is kept of it to a file here, to give its player").clicked() {
            change = Some(AccountChange::Export);
        }

        ui.add_enabled_ui(!is_played, |ui| {
            ui.menu_button("Delete", |ui| {
                let button = ui.button("Delete for good")
                    .on_hover_text("With its garage, its settings and its friendships: it can't be undone");
                if button.clicked() {
                    change = Some(AccountChange::Delete);
                }
            });
        });

    });

    change

}

/// For how many whole days an account wasn't seen, none if it never was.
fn days_unseen(account: &AccountRecord) -> Option<u64> {
    let unseen = SystemTime::now().duration_since(account.last_seen_at?).unwrap_or_default();
    Some(unseen.as_secs() / DAY_SECS)
}

/// When an account was last seen, as shown.
fn last_seen_text(account: &AccountRecord) -> RichText {
    match days_unseen(account) {
        None => RichText::new("never").weak(),
        Some(0) => RichText::new("less than a day ago"),
        Some(1) => RichText::new("a day ago"),
        Some(days) => RichText::new(format!("{days} days ago")),
    }
}

/// Write this text to a new file that only its user may read, on Unix. It fails if there is one already: it may be that of
/// another account that had this name.
fn write_private(file: &Path, text: &str) -> io::Result<()> {

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    options.open(file)?.write_all(text.as_bytes())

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
