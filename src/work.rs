use crate::{
    files,
    model::{Locations, Package, Preference, Product, Transfer},
    settings::{self, Archive, Capture, Delta},
    winget::{self, Imported, Inventory},
};
use anyhow::{Context, Result, ensure};
use pulse_ui::egui;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Clone, Default)]
pub struct Monitor {
    stop: Arc<AtomicBool>,
    pub progress: Arc<Mutex<(String, usize, usize)>>,
}

impl Monitor {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    pub fn at(&self, name: &str, done: usize, total: usize) {
        *self.progress.lock().unwrap() = (name.to_owned(), done, total);
    }
}

pub struct Record {
    pub package: bool,
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Copy)]
pub enum Save {
    Transfer,
    Winget,
    Checklist,
}

pub enum Job {
    Open(PathBuf),
    Save(PathBuf, Save, Transfer),
    Inventory { compare: bool, agree: bool },
    Capture(Vec<Product>),
    Install(Vec<Package>, bool),
    Review(Vec<Preference>, bool),
    Apply(Vec<Delta>),
    Backups,
}

pub enum Output {
    Open(Imported),
    Saved(PathBuf),
    Compare(Inventory),
    Capture(Capture),
    Records(Vec<Record>, bool, bool),
    Review(Vec<Delta>, bool),
    Backups(Archive),
}

impl Job {
    fn name(&self) -> &'static str {
        match self {
            Self::Open(_) => "Validating transfer",
            Self::Save(..) => "Writing selection",
            Self::Inventory { .. } => "Waiting for WinGet export",
            Self::Capture(_) => "Reading local preferences",
            Self::Install(..) => "Waiting for WinGet import",
            Self::Review(..) => "Comparing target files",
            Self::Apply(_) => "Backing up and verifying changes",
            Self::Backups => "Checking local backups",
        }
    }

    fn run(self, loc: &Locations, m: &Monitor) -> Result<Output> {
        Ok(match self {
            Self::Open(path) => Output::Open(winget::load(&path)?),
            Self::Save(path, kind, plan) => {
                plan.validate()?;
                let (suffix, data) = match kind {
                    Save::Transfer => ("json", serde_json::to_vec_pretty(&plan)?),
                    Save::Checklist => ("txt", plan.checklist()?.into_bytes()),
                    Save::Winget => ("json", winget::encode(&plan.packages)?),
                };
                ensure!(
                    path.extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(suffix)),
                    "Choose a new .{suffix} file"
                );
                files::save_new(&path, &data)?;
                Output::Saved(path)
            }
            Self::Inventory { compare, agree } => {
                let list = winget::export(loc, agree)?;
                ensure!(!m.stopped(), "Cancelled");
                if compare {
                    Output::Compare(list)
                } else {
                    Output::Open(Imported::Inventory(list))
                }
            }
            Self::Capture(apps) => Output::Capture(settings::capture(loc, &apps, m)?),
            Self::Install(apps, agree) => {
                let records = winget::install(loc, &apps, agree, m)?;
                Output::Records(records, true, m.stopped())
            }
            Self::Review(fields, undo) => {
                Output::Review(settings::review(loc, &fields, undo, m)?, undo)
            }
            Self::Apply(deltas) => {
                let records = settings::apply(loc, &deltas, m)?;
                Output::Records(records, false, m.stopped())
            }
            Self::Backups => Output::Backups(settings::backups(loc, m)?),
        })
    }
}

pub struct Task {
    pub name: &'static str,
    pub monitor: Monitor,
    rx: mpsc::Receiver<Result<Output>>,
    join: Option<thread::JoinHandle<()>>,
}

impl Task {
    pub fn start(ctx: egui::Context, loc: Locations, job: Job) -> Result<Self> {
        let monitor = Monitor::default();
        let m = monitor.clone();
        let name = job.name();
        let (tx, rx) = mpsc::sync_channel(1);
        let join = thread::Builder::new()
            .name("Migration transfer".into())
            .spawn(move || {
                let _ = tx.send(job.run(&loc, &m));
                ctx.request_repaint();
            })
            .context("Cannot start worker")?;
        Ok(Self {
            name,
            monitor,
            rx,
            join: Some(join),
        })
    }

    pub fn poll(&self) -> Option<Result<Output>> {
        match self.rx.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(Err(anyhow::anyhow!(
                "Worker stopped. Reopen the plan and review before retrying"
            ))),
        }
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.monitor.stop();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Product::Code;
    use serde_json::json;

    #[test]
    fn selected_plan_round_trip_and_checklist_are_inert_and_no_clobber() {
        let (tmp, loc) = crate::fixture();
        let m = Monitor::default();
        let mut plan = Transfer {
            format: Transfer::FORMAT.into(),
            packages: vec![Package {
                id: "Vendor.Editor".into(),
                version: None,
            }],
            preferences: vec![Preference {
                app: Code,
                key: "editor.tabSize".into(),
                value: Some(json!(2)),
            }],
        };
        let path = tmp.path().join("plan.json");
        Job::Save(path.clone(), Save::Transfer, plan.clone())
            .run(&loc, &m)
            .unwrap();
        assert!(
            Job::Save(path.clone(), Save::Transfer, plan.clone())
                .run(&loc, &m)
                .is_err()
        );
        let Imported::Transfer(loaded) = winget::load(&path).unwrap() else {
            panic!()
        };
        assert_eq!(loaded.packages, plan.packages);
        assert!(loaded.checklist().unwrap().contains("editor.tabSize"));
        plan.packages[0].id = "invalid; extra".into();
        assert!(plan.validate().is_err());
        assert!(std::fs::read_dir(&loc.data).unwrap().next().is_none());
    }
}
