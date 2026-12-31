#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod document;
mod files;
mod model;
mod settings;
mod winget;
mod work;

use chrono::{Local, TimeZone};
use model::{Locations, Package, Preference, Product, Transfer, display};
use pulse_ui::{self as kit, Shell, eframe, egui::*};
use settings::{Archive, Delta};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::Duration,
};
use winget::{Imported, Inventory};
use work::{Job, Output, Record, Save, Task};

fn main() {
    kit::run("Migration", |_, shell| App::new(shell));
}

#[derive(Default)]
struct Selection {
    apps: Vec<Package>,
    prefs: Vec<Preference>,
    packages: BTreeSet<usize>,
    settings: BTreeSet<usize>,
    exact: bool,
}

impl Selection {
    fn transfer(&self) -> Transfer {
        let packages = self
            .packages
            .iter()
            .map(|&i| {
                let mut p = self.apps[i].clone();
                if !self.exact {
                    p.version = None;
                }
                p
            })
            .collect();
        let preferences = self
            .settings
            .iter()
            .map(|&i| self.prefs[i].clone())
            .collect();
        Transfer {
            format: Transfer::FORMAT.into(),
            packages,
            preferences,
        }
    }

    fn chosen(&self) -> bool {
        !self.packages.is_empty() || !self.settings.is_empty()
    }
    fn empty(&self) -> bool {
        self.apps.is_empty() && self.prefs.is_empty()
    }
}

struct Review {
    changes: Vec<Delta>,
    selected: BTreeSet<usize>,
    undo: bool,
}

impl Review {
    fn chosen(&self) -> Vec<Delta> {
        self.selected
            .iter()
            .map(|&i| self.changes[i].clone())
            .collect()
    }
}

enum Dialog {
    Replace(PathBuf),
    Inventory {
        compare: bool,
        agreements: bool,
    },
    Capture(BTreeSet<Product>),
    Install {
        apps: Vec<Package>,
        agreements: bool,
        reviewed: bool,
    },
    Apply {
        changes: Vec<Delta>,
        reviewed: bool,
    },
    Reset,
}

struct App {
    shell: Shell,
    loc: Locations,
    page: usize,
    data: Selection,
    inventory_note: String,
    prefs_note: Vec<String>,
    installed: Option<BTreeMap<String, Option<String>>>,
    app_filter: String,
    pref_filter: String,
    app_mode: usize,
    pref_selection: bool,
    job: Option<Job>,
    active: Option<Task>,
    closing: bool,
    dialog: Option<Dialog>,
    review: Option<Review>,
    archive: Option<Archive>,
    activity: Vec<Record>,
    saved: Option<PathBuf>,
    error: Option<String>,
}

fn choose(set: &mut BTreeSet<usize>, index: usize, checked: bool) {
    if checked {
        set.insert(index);
    } else {
        set.remove(&index);
    }
}

fn save(kind: Save, data: &Selection) -> Option<Job> {
    let (name, ext) = match kind {
        Save::Transfer => ("Migration.json", "json"),
        Save::Winget => ("WinGet-selection.json", "json"),
        Save::Checklist => ("Migration-checklist.txt", "txt"),
    };
    let path = rfd::FileDialog::new()
        .set_file_name(name)
        .add_filter("Plan", &[ext])
        .save_file()?;
    Some(Job::Save(path, kind, data.transfer()))
}

fn inventory_note(inv: &Inventory) -> String {
    format!(
        "{} supported  ·  {} skipped  ·  {} without a usable version",
        inv.apps.len(),
        inv.skipped,
        inv.without_version
    )
}

fn toggle_row(ui: &mut Ui, t: kit::Palette, title: &str, detail: &str, checked: bool) -> bool {
    let mut value = checked;
    ui.horizontal(|ui| {
        ui.checkbox(&mut value, "").on_hover_text(title);
        if kit::item(ui, t, title, detail, value)
            .on_hover_text(format!("{title}\n{detail}"))
            .clicked()
        {
            value = !value;
        }
    });
    value
}

impl App {
    fn new(shell: Shell) -> Self {
        let loc = Locations {
            roaming: std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_default(),
            local: std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_default(),
            data: shell.dir.clone(),
        };
        Self {
            shell,
            loc,
            page: 0,
            data: Selection::default(),
            inventory_note: String::new(),
            prefs_note: vec![],
            installed: None,
            app_filter: String::new(),
            pref_filter: String::new(),
            app_mode: 0,
            pref_selection: false,
            job: None,
            active: None,
            closing: false,
            dialog: None,
            review: None,
            archive: None,
            activity: vec![],
            saved: None,
            error: None,
        }
    }

    fn import(&mut self, path: PathBuf) {
        if self.data.empty() {
            self.job = Some(Job::Open(path));
        } else {
            self.dialog = Some(Dialog::Replace(path));
        }
    }

    fn pick(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open a Migration plan or WinGet export")
            .add_filter("JSON transfer", &["json"])
            .pick_file()
        {
            self.import(path);
        }
    }

    fn inventory(&mut self, compare: bool) {
        self.dialog = Some(Dialog::Inventory {
            compare,
            agreements: false,
        });
    }

    fn profiles(&mut self) {
        self.dialog = Some(Dialog::Capture(BTreeSet::new()));
    }

    fn reset(&mut self) {
        self.data = Selection::default();
        self.inventory_note.clear();
        self.prefs_note.clear();
        self.installed = None;
        self.review = None;
        self.app_filter.clear();
        self.app_mode = 0;
        self.pref_filter.clear();
        self.pref_selection = false;
        self.saved = None;
        self.page = 0;
    }

    fn complete(&mut self, result: anyhow::Result<Output>) {
        let output = match result {
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                return;
            }
            Ok(value) => value,
        };
        match output {
            Output::Saved(path) => self.saved = Some(path),
            Output::Open(Imported::Transfer(plan)) => {
                self.reset();
                self.data = Selection {
                    exact: plan.packages.iter().any(|p| p.version.is_some()),
                    packages: (0..plan.packages.len()).collect(),
                    settings: (0..plan.preferences.len()).collect(),
                    apps: plan.packages,
                    prefs: plan.preferences,
                };
                self.inventory_note =
                    "Loaded from a Migration transfer. Review before installing.".into();
                self.page = 3;
                self.shell
                    .notice("Transfer opened. Nothing installed or changed.");
            }
            Output::Open(Imported::Inventory(inv)) => {
                self.inventory_note = inventory_note(&inv);
                if inv.apps.is_empty() {
                    self.error = Some(format!(
                        "No supported WinGet packages. {}. The previous selection is unchanged.",
                        self.inventory_note
                    ));
                    return;
                }
                self.data.apps = inv.apps;
                self.data.packages.clear();
                self.data.exact = false;
                self.app_filter.clear();
                self.app_mode = 0;
                self.installed = None;
                self.review = None;
                self.page = 1;
            }
            Output::Compare(inv) => {
                let detail = inventory_note(&inv);
                self.installed = Some(
                    inv.apps
                        .into_iter()
                        .map(|p| (p.id.to_ascii_lowercase(), p.version))
                        .collect(),
                );
                if self.page == 5 {
                    self.app_filter.clear();
                    self.app_mode = 1;
                    self.page = 1;
                }
                self.shell.notice(format!("This PC: {detail}"));
            }
            Output::Capture(capture) => {
                self.prefs_note = capture.notices;
                self.page = 2;
                if capture.settings.is_empty() {
                    self.error = Some("No supported preferences found. Previous selections were kept. Check the profile notes below.".into());
                } else {
                    self.data.prefs = capture.settings;
                    self.data.settings.clear();
                    self.pref_filter.clear();
                    self.pref_selection = false;
                    self.review = None;
                }
            }
            Output::Review(changes, undo) => {
                self.review = Some(Review {
                    changes,
                    selected: BTreeSet::new(),
                    undo,
                });
                self.page = 3;
            }
            Output::Records(records, packages, cancelled) => {
                let ok = records.iter().filter(|r| r.ok).count();
                let total = records.len();
                let mut current = records;
                current.append(&mut self.activity);
                current.truncate(10_000);
                self.activity = current;
                self.page = 5;
                self.review = None;
                if packages {
                    self.installed = None;
                } else {
                    self.archive = None;
                }
                let suffix = if cancelled {
                    " · stopped after current operation"
                } else {
                    ""
                };
                self.shell
                    .notice(format!("Completed {ok} of {total} attempted{suffix}"));
            }
            Output::Backups(archive) => {
                self.archive = Some(archive);
                self.page = 4;
            }
        }
    }

    fn saves(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(self.data.chosen(), |ui| {
                if kit::primary(ui, t, "Save transfer…")
                    .on_hover_text("Ctrl+S · selected apps and preferences")
                    .clicked()
                {
                    self.job = save(Save::Transfer, &self.data);
                }
                if ui.button("Save checklist…").clicked() {
                    self.job = save(Save::Checklist, &self.data);
                }
            });
            if ui
                .add_enabled(!self.data.packages.is_empty(), Button::new("WinGet JSON…"))
                .on_hover_text("Selected applications only")
                .clicked()
            {
                self.job = save(Save::Winget, &self.data);
            }
        });
    }

    fn overview(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        kit::header(ui, "Move to a new PC", |ui| {
            if !self.data.empty() && ui.button("Start over…").clicked() {
                self.dialog = Some(Dialog::Reset);
            }
        });
        kit::panel(ui, t, |ui| {
            ui.label(kit::section("1   ·   Collect on the old PC"));
            ui.label("Choose applications from WinGet and individual preferences from supported profiles. Save only your selection to a JSON file.");
            ui.horizontal_wrapped(|ui| {
                if kit::primary(ui, t, "Read WinGet…").clicked() {
                    self.inventory(false);
                }
                if ui.button("Read preferences…").clicked() {
                    self.profiles();
                }
            });
        });
        kit::panel(ui, t, |ui| {
            ui.label(kit::section("2   ·   Review on the new PC"));
            ui.label("Drop a Migration or WinGet JSON here. Compare installed apps, install missing packages, then preview settings. Opening a file never applies it.");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open file…").on_hover_text("Ctrl+O").clicked() {
                    self.pick();
                }
                if ui
                    .add_enabled(self.data.chosen(), Button::new("Review plan"))
                    .clicked()
                {
                    self.page = 3;
                }
            });
        });
        if !self.data.empty() {
            kit::panel(ui, t, |ui| {
                ui.label(kit::section(format!(
                    "{} applications   ·   {} preferences chosen",
                    self.data.packages.len(),
                    self.data.settings.len()
                )));
                self.saves(ui);
            });
        }
        ui.label(kit::small(t, "Transfers are unencrypted. Keep them private. No license keys, accounts, cookies, full profiles or executable commands are transferred."));
    }

    fn apps(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        kit::header(ui, "Applications", |ui| {
            if ui.button("Read WinGet…").clicked() {
                self.inventory(false);
            }
            if ui.button("Open JSON…").clicked() {
                self.pick();
            }
        });
        if self.data.apps.is_empty() {
            kit::empty(
                ui,
                t,
                "\u{e71d}",
                "Choose which apps to move",
                "Read this PC with WinGet or open a saved export. Only packages from the built-in winget community source are included.",
            );
            return;
        }
        ui.label(kit::small(t, self.inventory_note.clone()));
        kit::filter_bar(
            ui,
            t,
            &mut self.app_filter,
            "Search package IDs",
            &format!("{} chosen", self.data.packages.len()),
        );
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.app_mode, 0, "All");
            ui.selectable_value(&mut self.app_mode, 1, "Chosen");
            if self.installed.is_some() {
                ui.selectable_value(&mut self.app_mode, 2, "Not detected");
                ui.selectable_value(&mut self.app_mode, 3, "Installed");
            } else if self.app_mode > 1 {
                self.app_mode = 0;
            }
            if ui.button("Compare PC…").clicked() {
                self.inventory(true);
            }
        });
        let mut filter = kit::TextFilter::new(&self.app_filter);
        let present = |id: &str| {
            self.installed
                .as_ref()
                .and_then(|m| m.get(&id.to_ascii_lowercase()))
        };
        let shown: Vec<_> = self
            .data
            .apps
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let ok = match self.app_mode {
                    1 => self.data.packages.contains(&i),
                    2 => present(&p.id).is_none(),
                    3 => present(&p.id).is_some(),
                    _ => true,
                };
                (ok && filter.matches(&p.id)).then_some(i)
            })
            .collect();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(format!("Select shown ({})", shown.len()))
                .clicked()
            {
                self.data.packages.extend(&shown);
            }
            if ui.button("Clear all").clicked() {
                self.data.packages.clear();
            }
            ui.checkbox(&mut self.data.exact, "Keep known versions")
                .on_hover_text("Otherwise WinGet chooses the latest available versions.");
            if ui.button("Plan →").clicked() {
                self.page = 3;
            }
        });
        if shown.is_empty() {
            ui.label("No matches. Clear the search or switch to All.");
        }
        ScrollArea::vertical()
            .id_salt("apps")
            .max_height(ui.available_height().max(210.))
            .show_rows(ui, 64., shown.len(), |ui, range| {
                for index in range {
                    let i = shown[index];
                    let pkg = &self.data.apps[i];
                    let mut detail = format!(
                        "Source: {}",
                        pkg.version.as_deref().unwrap_or("Version not recorded")
                    );
                    if let Some(installed) = present(&pkg.id) {
                        detail.push_str(&format!(
                            "   ·   Installed: {}",
                            installed.as_deref().unwrap_or("version unknown")
                        ));
                    } else if self.installed.is_some() {
                        detail.push_str("   ·   Not detected");
                    }
                    ui.push_id(i, |ui| {
                        let checked =
                            toggle_row(ui, t, &pkg.id, &detail, self.data.packages.contains(&i));
                        choose(&mut self.data.packages, i, checked);
                    });
                }
            });
    }

    fn prefs(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        kit::header(ui, "Preferences", |ui| {
            if ui.button("Read profiles…").clicked() {
                self.profiles();
            }
        });
        if !self.prefs_note.is_empty() {
            CollapsingHeader::new("Profile notes")
                .default_open(self.data.prefs.is_empty())
                .show(ui, |ui| {
                    for note in &self.prefs_note {
                        ui.label(kit::small(t, note));
                    }
                });
        }
        if self.data.prefs.is_empty() {
            kit::empty(
                ui,
                t,
                "\u{e713}",
                "Carry only approved values",
                "Select local editor or Windows Terminal profiles. Review supported display, layout and editing options; custom strings, paths, commands and private fields are excluded.",
            );
            return;
        }
        kit::filter_bar(
            ui,
            t,
            &mut self.pref_filter,
            "Filter by product or setting",
            &format!("{} chosen", self.data.settings.len()),
        );
        let mut filter = kit::TextFilter::new(&self.pref_filter);
        let shown: Vec<_> = self
            .data
            .prefs
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                ((!self.pref_selection || self.data.settings.contains(&i))
                    && (filter.matches(p.app.name()) || filter.matches(&p.key)))
                .then_some(i)
            })
            .collect();
        let before = self.data.settings.clone();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(format!("Select shown ({})", shown.len()))
                .clicked()
            {
                self.data.settings.extend(&shown);
            }
            if ui.button("Clear all").clicked() {
                self.data.settings.clear();
            }
            ui.checkbox(&mut self.pref_selection, "Chosen only");
            if ui.button("Plan →").clicked() {
                self.page = 3;
            }
        });
        if shown.is_empty() {
            ui.label("No matches. Clear the search or uncheck Chosen only.");
        }
        ScrollArea::vertical()
            .id_salt("prefs")
            .max_height(ui.available_height().max(225.))
            .show_rows(ui, 64., shown.len(), |ui, range| {
                for idx in range {
                    let i = shown[idx];
                    let p = &self.data.prefs[i];
                    ui.push_id(i, |ui| {
                        let check = toggle_row(
                            ui,
                            t,
                            &format!("{}   ·   {}", p.app.name(), p.key),
                            &display(&p.value),
                            self.data.settings.contains(&i),
                        );
                        choose(&mut self.data.settings, i, check);
                    });
                }
            });
        if before != self.data.settings && self.review.as_ref().is_some_and(|r| !r.undo) {
            self.review = None;
        }
    }

    fn plan(&mut self, ui: &mut Ui) {
        if self.review.is_some() {
            self.changes(ui);
            return;
        }
        let t = self.shell.t;
        kit::header(ui, "Migration plan", |ui| {
            if ui.button("Open file…").clicked() {
                self.pick();
            }
        });
        if !self.data.chosen() {
            kit::empty(
                ui,
                t,
                "\u{e9d5}",
                "Your plan is empty",
                "Open a Migration transfer or select applications and preferences. Saving a checklist or transfer leaves this PC unchanged.",
            );
            ui.horizontal_wrapped(|ui| {
                if ui.button("Choose apps").clicked() {
                    self.page = 1;
                }
                if ui.button("Choose preferences").clicked() {
                    self.page = 2;
                }
            });
            return;
        }
        self.saves(ui);
        let transfer = self.data.transfer();
        if !transfer.packages.is_empty() {
            kit::panel(ui, t, |ui| {
                let queue: Vec<_> = transfer
                    .packages
                    .iter()
                    .filter(|p| {
                        !self
                            .installed
                            .as_ref()
                            .is_some_and(|m| m.contains_key(&p.id.to_ascii_lowercase()))
                    })
                    .cloned()
                    .collect();
                ui.label(kit::section(format!(
                    "1   ·   {} applications",
                    transfer.packages.len()
                )));
                if self.installed.is_some() {
                    ui.label(format!(
                        "{} not detected  ·  {} already present, skipped",
                        queue.len(),
                        transfer.packages.len() - queue.len()
                    ));
                } else {
                    ui.label("Compare this PC to skip detected applications. WinGet will not upgrade existing installations.");
                }
                let known = queue.iter().filter(|p| p.version.is_some()).count();
                ui.label(kit::small(t, format!("Install requests: {known} specified versions, {} latest available. Review individual IDs before continuing.", queue.len()-known)));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Edit apps").clicked() {
                        self.page = 1;
                    }
                    if ui.button("Compare PC…").clicked() {
                        self.inventory(true);
                    }
                    if ui
                        .add_enabled(
                            !queue.is_empty(),
                            Button::new(format!("Review {} installs…", queue.len())),
                        )
                        .clicked()
                    {
                        self.dialog = Some(Dialog::Install {
                            apps: queue,
                            agreements: false,
                            reviewed: false,
                        });
                    }
                });
            });
        }
        if !transfer.preferences.is_empty() {
            kit::panel(ui, t, |ui| {
                ui.label(kit::section(format!(
                    "2   ·   {} preferences",
                    transfer.preferences.len()
                )));
                ui.label("Install and open the target apps once, then close them. Preview shows the actual file, each old value and each proposed change.");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Edit preferences").clicked() {
                        self.page = 2;
                    }
                    if kit::primary(ui, t, "Preview on this PC").clicked() {
                        self.job = Some(Job::Review(transfer.preferences.clone(), false));
                    }
                });
            });
        }
        ui.label(kit::small(t, "3   ·   Check Activity, reopen the apps and sign in separately. Use Backups to review and reverse supported preference changes."));
    }

    fn changes(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let r = self.review.as_mut().unwrap();
        let mut back = false;
        kit::header(
            ui,
            if r.undo {
                "Review backup"
            } else {
                "Review settings"
            },
            |ui| {
                if ui.button("Back").clicked() {
                    back = true;
                }
            },
        );
        if back {
            if r.undo {
                self.page = 4;
            }
            self.review = None;
            return;
        }
        let ready = r.changes.iter().filter(|d| d.changed()).count();
        let blocked = r.changes.iter().filter(|d| d.problem.is_some()).count();
        ui.label(format!(
            "{ready} changes available  ·  {} unchanged  ·  {blocked} blocked",
            r.changes.len() - ready - blocked
        ));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Select ready").clicked() {
                r.selected = r
                    .changes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, d)| d.changed().then_some(i))
                    .collect();
            }
            if ui.button("Only unset").clicked() {
                r.selected = r
                    .changes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, d)| (d.changed() && d.before.is_none()).then_some(i))
                    .collect();
            }
            if ui.button("Clear").clicked() {
                r.selected.clear();
            }
            ui.add_enabled_ui(!r.selected.is_empty(), |ui| {
                if kit::primary(ui, t, &format!("Apply {}…", r.selected.len())).clicked() {
                    self.dialog = Some(Dialog::Apply {
                        changes: r.chosen(),
                        reviewed: false,
                    });
                }
            });
        });
        ui.label(kit::small(t, "Current → requested. “Not set” in an undo removes only that setting. Hover for the full destination."));
        ScrollArea::vertical()
            .id_salt("changes")
            .max_height(ui.available_height().max(230.))
            .show_rows(ui, 64., r.changes.len(), |ui, range| {
                for i in range {
                    let d = &r.changes[i];
                    let p = &d.requested;
                    let title = format!("{}   ·   {}", p.app.name(), p.key);
                    let detail = d.problem.clone().unwrap_or_else(|| {
                        format!(
                            "{}{}  →  {}{}",
                            if d.creates_file() {
                                "New file   ·   "
                            } else {
                                ""
                            },
                            display(&d.before),
                            display(&p.value),
                            if d.changed() { "" } else { "   ·   Same" }
                        )
                    });
                    ui.push_id(i, |ui| {
                        ui.add_enabled_ui(d.changed(), |ui| {
                            let checked =
                                toggle_row(ui, t, &title, &detail, r.selected.contains(&i));
                            choose(&mut r.selected, i, checked && d.changed());
                        })
                        .response
                        .on_hover_text(self.loc.settings(p.app).display().to_string());
                    });
                }
            });
    }

    fn backups(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        kit::header(ui, "Preference backups", |ui| {
            if ui.button("Read backups").clicked() {
                self.job = Some(Job::Backups);
            }
        });
        ui.label("Before changing an app's file, Migration saves only its approved prior values. Reversing a change also creates a backup.");
        let Some(archive) = &self.archive else {
            kit::empty(
                ui,
                t,
                "\u{e81c}",
                "Review an earlier change",
                "Choose Read backups to inspect local restore points. This does not uninstall packages.",
            );
            return;
        };
        ui.label(kit::small(
            t,
            format!(
                "{} local backups   ·   {} invalid files ignored",
                archive.backups.len(),
                archive.skipped
            ),
        ));
        if archive.backups.is_empty() {
            ui.label("No preference changes backed up on this PC yet.");
        }
        ScrollArea::vertical()
            .id_salt("backups")
            .max_height(ui.available_height().max(225.))
            .show_rows(ui, 64., archive.backups.len(), |ui, range| {
                for i in range {
                    let b = &archive.backups[i];
                    let when = Local.timestamp_millis_opt(b.when).single().map_or_else(
                        || "Unknown date".into(),
                        |d| d.format("%d %b %Y  %H:%M:%S").to_string(),
                    );
                    if kit::item(
                        ui,
                        t,
                        &format!("{}   ·   {when}", b.app.name()),
                        &format!("{} prior values   ·   Preview undo", b.previous.len()),
                        false,
                    )
                    .clicked()
                    {
                        self.job = Some(Job::Review(b.previous.clone(), true));
                    }
                }
            });
    }

    fn history(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        kit::header(ui, "Activity", |ui| {
            if ui.button("Back to plan").clicked() {
                self.page = 3;
            }
        });
        if self.activity.is_empty() {
            kit::empty(
                ui,
                t,
                "\u{e9d5}",
                "No changes this session",
                "Package imports and preference writes report individual results here. Local preference undo records are available under Backups.",
            );
            return;
        }
        let failures = self.activity.iter().filter(|r| !r.ok).count();
        ui.label(format!(
            "{} operations this session  ·  {failures} reported a problem",
            self.activity.len()
        ));
        ui.horizontal_wrapped(|ui| {
            if !self.data.apps.is_empty() && ui.button("Compare PC…").clicked() {
                self.inventory(true);
            }
            if ui
                .button("Select failed apps")
                .on_hover_text("Use latest results in the current application selection")
                .clicked()
            {
                let mut latest = BTreeMap::new();
                for row in self.activity.iter().filter(|r| r.package) {
                    latest
                        .entry(row.name.to_ascii_lowercase())
                        .or_insert(row.ok);
                }
                let indices: BTreeSet<_> = self
                    .data
                    .apps
                    .iter()
                    .enumerate()
                    .filter_map(|(i, p)| {
                        (latest.get(&p.id.to_ascii_lowercase()) == Some(&false)).then_some(i)
                    })
                    .collect();
                if indices.is_empty() {
                    self.shell.notice("No failed packages in the current list");
                } else {
                    self.data.packages = indices;
                    self.app_mode = 1;
                    self.app_filter.clear();
                    self.page = 1;
                }
            }
            if ui.button("Backups").clicked() {
                self.job = Some(Job::Backups);
            }
        });
        ScrollArea::vertical()
            .id_salt("activity")
            .max_height(ui.available_height().max(225.))
            .show_rows(ui, 64., self.activity.len(), |ui, range| {
                for idx in range {
                    let r = &self.activity[idx];
                    let title = format!(
                        "{}   ·   {}",
                        if r.ok { "Completed" } else { "Needs attention" },
                        r.name
                    );
                    if kit::item(ui, t, &title, &r.detail, false)
                        .on_hover_text(format!("{}\nClick to copy result", r.detail))
                        .clicked()
                    {
                        ui.ctx().copy_text(format!("{title}\n{}", r.detail));
                        self.shell.notice("Result copied");
                    }
                }
            });
    }

    fn confirm(&mut self, ctx: &Context) {
        let Some(mut prompt) = self.dialog.take() else {
            return;
        };
        let title = match &prompt {
            Dialog::Replace(_) => "Open another file?",
            Dialog::Inventory { compare: true, .. } => "Compare with this PC?",
            Dialog::Inventory { .. } => "Read applications?",
            Dialog::Capture(_) => "Read supported preferences",
            Dialog::Install { .. } => "Install with WinGet?",
            Dialog::Apply { .. } => "Apply reviewed settings?",
            Dialog::Reset => "Clear this plan?",
        };
        let t = self.shell.t;
        let dismiss = kit::dialog(ctx, t, title, |ui| {
            let mut enabled = true;
            let max = (ctx.content_rect().height() - 345.).clamp(115., 320.);
            let action = match &mut prompt {
                Dialog::Replace(path) => {
                    ui.add(Label::new(path.display().to_string()).truncate());
                    ui.label("A transfer replaces your current plan. A WinGet export replaces the app selection only. Unsaved choices may be lost.");
                    "Open file"
                }
                Dialog::Inventory {
                    compare,
                    agreements,
                } => {
                    ui.label("Run WinGet export for the community source. WinGet may update its catalog online. Unrecognized or Store-only applications may be absent.");
                    if !*compare && !self.data.apps.is_empty() {
                        ui.colored_label(t.warning, "This replaces the current app selection.");
                    }
                    ui.checkbox(
                        agreements,
                        "Accept WinGet source agreements for this operation",
                    );
                    "Run export"
                }
                Dialog::Capture(apps) => {
                    ui.label("Read only the selected JSON settings files. A successful collection replaces your preference list.");
                    ui.horizontal(|ui| {
                        if ui.small_button("All supported").clicked() {
                            apps.extend(Product::ALL);
                        }
                        if ui.small_button("None").clicked() {
                            apps.clear();
                        }
                    });
                    ScrollArea::vertical()
                        .id_salt("products")
                        .max_height(max)
                        .show(ui, |ui| {
                            for app in Product::ALL {
                                let mut checked = apps.contains(&app);
                                if ui
                                    .checkbox(&mut checked, app.name())
                                    .on_hover_text(self.loc.settings(app).display().to_string())
                                    .changed()
                                {
                                    if checked {
                                        apps.insert(app);
                                    } else {
                                        apps.remove(&app);
                                    }
                                }
                            }
                        });
                    enabled = !apps.is_empty();
                    "Read profiles"
                }
                Dialog::Install {
                    apps,
                    agreements,
                    reviewed,
                } => {
                    ui.label(format!("{} requests to the community source. Installers may download dependencies or ask Windows for permission. No upgrades requested.", apps.len()));
                    ScrollArea::vertical()
                        .id_salt("install")
                        .max_height(max)
                        .show_rows(ui, 24., apps.len(), |ui, range| {
                            for i in range {
                                let app = &apps[i];
                                ui.add(
                                    Label::new(format!(
                                        "{}   ·   {}",
                                        app.id,
                                        app.version.as_deref().unwrap_or("Latest available")
                                    ))
                                    .truncate(),
                                )
                                .on_hover_text(&app.id);
                            }
                        });
                    ui.checkbox(
                        agreements,
                        "Accept source and package agreements for this run",
                    );
                    ui.checkbox(reviewed, "I reviewed and trust these package IDs");
                    enabled = *reviewed;
                    "Start imports"
                }
                Dialog::Apply { changes, reviewed } => {
                    ui.label(format!("{} changes. Close the target apps. An undo backup is written before each file is replaced.", changes.len()));
                    ScrollArea::vertical()
                        .id_salt("apply")
                        .max_height(max)
                        .show(ui, |ui| {
                            let mut last = None;
                            for d in changes {
                                let p = &d.requested;
                                if last != Some(p.app) {
                                    ui.label(kit::section(p.app.name()));
                                    ui.add(
                                        Label::new(kit::small(
                                            t,
                                            self.loc.settings(p.app).display().to_string(),
                                        ))
                                        .wrap(),
                                    );
                                    if d.creates_file() {
                                        ui.colored_label(
                                            t.warning,
                                            "A new settings file will be created",
                                        );
                                    }
                                    last = Some(p.app);
                                }
                                ui.label(format!(
                                    "{}: {} → {}",
                                    p.key,
                                    display(&d.before),
                                    display(&p.value)
                                ));
                            }
                        });
                    ui.checkbox(
                        reviewed,
                        "I reviewed these changes and closed the target apps",
                    );
                    enabled = *reviewed;
                    "Back up & apply"
                }
                Dialog::Reset => {
                    ui.label("Clear the in-memory application and preference lists? Saved files, installed software and backups won't change.");
                    "Clear plan"
                }
            };
            ui.horizontal_wrapped(|ui| {
                if ui.button("Cancel").clicked() {
                    return true;
                }
                if !ui
                    .add_enabled_ui(enabled, |ui| kit::primary(ui, t, action))
                    .inner
                    .clicked()
                {
                    return false;
                }
                self.job = match &prompt {
                    Dialog::Replace(path) => Some(Job::Open(path.clone())),
                    Dialog::Inventory {
                        compare,
                        agreements,
                    } => Some(Job::Inventory {
                        compare: *compare,
                        agree: *agreements,
                    }),
                    Dialog::Capture(apps) => Some(Job::Capture(apps.iter().copied().collect())),
                    Dialog::Install {
                        apps, agreements, ..
                    } => Some(Job::Install(apps.clone(), *agreements)),
                    Dialog::Apply { changes, .. } => Some(Job::Apply(changes.clone())),
                    Dialog::Reset => {
                        self.reset();
                        None
                    }
                };
                true
            })
            .inner
        });
        if !dismiss {
            self.dialog = Some(prompt);
        }
    }

    fn status(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if let Some(task) = &self.active {
            ui.ctx().request_repaint_after(Duration::from_millis(140));
            let (label, done, total) = task.monitor.progress.lock().unwrap().clone();
            kit::panel(ui, t, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label(task.name);
                    if task.monitor.stopped() {
                        ui.label("Stopping after current operation…");
                    } else if ui.button("Stop after current").clicked()
                        || ui.input(|i| i.key_pressed(Key::Escape))
                    {
                        task.monitor.stop();
                    }
                });
                if total != 0 {
                    ui.add(Label::new(format!("{} of {total}   ·   {label}", done + 1)).truncate());
                    kit::meter(ui, t, done as f32 / total as f32, t.accent);
                }
            });
        } else if let Some(error) = self.error.clone() {
            kit::panel(ui, t, |ui| {
                ui.colored_label(t.danger, error);
                if ui.button("Dismiss").clicked() {
                    self.error = None;
                }
            });
        } else if let Some(path) = self.saved.clone() {
            kit::panel(ui, t, |ui| {
                ui.add(Label::new(format!("Saved {}", path.display())).truncate())
                    .on_hover_text(path.display().to_string());
                ui.horizontal(|ui| {
                    if ui.button("Show file").clicked()
                        && let Err(e) = kit::native::reveal(&path)
                    {
                        self.error = Some(e.to_string());
                    }
                    if ui.button("Dismiss").clicked() {
                        self.saved = None;
                    }
                });
            });
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if let Some(done) = self.active.as_ref().and_then(Task::poll) {
            self.active = None;
            self.complete(done);
            if self.closing {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
        }
        if let Some(task) = &self.active
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            task.monitor.stop();
            self.closing = true;
        }
        if self.active.is_none() && self.dialog.is_none() {
            let paths = kit::dropped(ctx);
            if paths.len() == 1 {
                self.import(paths[0].clone());
            } else if !paths.is_empty() {
                self.shell.notice("Open one JSON file at a time");
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::O)) {
                self.pick();
            }
            if ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::S)) {
                if self.data.chosen() {
                    self.job = save(Save::Transfer, &self.data);
                } else {
                    self.shell.notice("Choose apps or preferences first");
                }
            }
            for (page, key) in [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
            ]
            .into_iter()
            .enumerate()
            {
                if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, key)) {
                    self.page = page;
                }
            }
        }
        self.shell.nav(
            ctx,
            &mut self.page,
            &[
                ("\u{e8ab}", "Transfer"),
                ("\u{e71d}", "Applications"),
                ("\u{e713}", "Preferences"),
                ("\u{e9d5}", "Run plan"),
                ("\u{e81c}", "Backups"),
                ("\u{e9f9}", "Activity"),
            ],
            "Ctrl+O   Open plan\nCtrl+S   Save transfer",
        );
        let t = self.shell.t;
        kit::body(t).show(ctx, |ui| {
            self.status(ui);
            ui.add_enabled_ui(self.active.is_none(), |ui| {
                ScrollArea::vertical()
                    .id_salt(("page", self.page, self.review.is_some()))
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.page {
                        0 => self.overview(ui),
                        1 => self.apps(ui),
                        2 => self.prefs(ui),
                        3 => self.plan(ui),
                        4 => self.backups(ui),
                        _ => self.history(ui),
                    });
            });
        });
        self.confirm(ctx);
        if let Some(job) = self.job.take() {
            self.error = None;
            self.saved = None;
            match Task::start(ctx.clone(), self.loc.clone(), job) {
                Ok(task) => {
                    self.active = Some(task);
                    ctx.request_repaint();
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        self.shell.finish(ctx);
    }
}

#[cfg(test)]
fn fixture() -> (tempfile::TempDir, Locations) {
    let dir = tempfile::Builder::new()
        .prefix("migration-test-")
        .tempdir_in(std::env::current_dir().unwrap())
        .unwrap();
    let loc = Locations {
        local: dir.path().join("local"),
        roaming: dir.path().join("roaming"),
        data: dir.path().join("Migration"),
    };
    std::fs::create_dir(&loc.data).unwrap();
    (dir, loc)
}
