use anyhow::{Context, Result, bail, ensure};
use rusty_migration_engine::{
    document::Document,
    files,
    model::{Locations, Package, Preference, Product, Transfer, display},
    settings::{self, Backup, Delta},
    winget::{self, Imported, Inventory},
    work::{Monitor, Record},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::Arc,
    thread::{self, JoinHandle},
};

enum Review {
    Packages(Vec<Package>),
    Preferences(Vec<Delta>),
}

enum Task {
    Inventory(bool),
    Install(Vec<Package>, bool),
    Capture(Vec<Product>),
    Preview(Vec<Preference>, bool),
    Apply(Vec<Delta>),
    Backups,
}

enum Outcome {
    Data(Value),
    Inventory(Inventory),
    Preview(Vec<Delta>, Value),
    Backups(Vec<Backup>, Value),
}

#[derive(Default)]
pub struct Engine {
    review: Option<Review>,
    ticket: u64,
    backups: Vec<Backup>,
    generation: u64,
    detected: BTreeSet<String>,
    comparison: u64,
    saved: Option<PathBuf>,
    worker: Option<(Arc<Monitor>, JoinHandle<Result<Outcome>>)>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some((monitor, job)) = self.worker.take() {
            monitor.stop();
            let _ = job.join();
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    packages: Vec<Package>,
    preferences: Vec<Preference>,
    exact: bool,
}

impl Selection {
    fn plan(self) -> Result<Transfer> {
        let mut plan = Transfer {
            format: Transfer::FORMAT.into(),
            packages: self.packages,
            preferences: self.preferences,
        };
        plan.validate()?;
        if !self.exact {
            for package in &mut plan.packages {
                package.version = None;
            }
        }
        Ok(plan)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Transfer,
    Winget,
    Checklist,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Products,
    Open {
        paths: Vec<PathBuf>,
    },
    Profile {
        path: PathBuf,
        app: Product,
        #[serde(default)]
        reference: bool,
    },
    Review {
        selection: Selection,
    },
    Save {
        selection: Selection,
        format: Format,
        folder: PathBuf,
        name: String,
    },
    Reveal,
    Inventory {
        agree: bool,
        confirmed: bool,
    },
    PrepareInstall {
        selection: Selection,
        comparison: Option<u64>,
    },
    Install {
        ticket: u64,
        reviewed: bool,
        confirmed: bool,
        agree: bool,
    },
    Capture {
        apps: Vec<Product>,
    },
    Preview {
        selection: Selection,
    },
    Backups,
    Undo {
        generation: u64,
        index: usize,
    },
    Apply {
        ticket: u64,
        indices: Vec<usize>,
        reviewed: bool,
        confirmed: bool,
    },
    Cancel,
    Poll,
}

fn inventory(data: Inventory) -> Value {
    json!({"transfer":false,"packages":data.apps,"preferences":[],"skipped":data.skipped,"unknown":data.without_version})
}

fn extract(app: Product, source: String) -> Result<Value> {
    let doc = Document::parse(source)?;
    let mut approved = Vec::new();
    let mut unsupported = Vec::new();
    for key in app.keys() {
        if let Some(value) = doc.data.get(key) {
            if app.accepts(key, Some(value)) {
                approved.push(Preference {
                    app,
                    key: key.to_owned(),
                    value: Some(value.clone()),
                });
            } else {
                unsupported.push(key);
            }
        }
    }
    Ok(json!({"preferences":approved, "unsupported":unsupported}))
}

fn execute(loc: &Locations, task: Task, monitor: &Monitor) -> Result<Outcome> {
    let records =
        |items: Vec<Record>| Outcome::Data(json!({"records":items,"stopped":monitor.stopped()}));
    Ok(match task {
        Task::Inventory(agree) => {
            let _pins = files::pin(&loc.local.join(r"Microsoft\WindowsApps"))?;
            let result = winget::export(loc, agree)?;
            ensure!(!monitor.stopped(), "Cancelled. No selection was replaced.");
            Outcome::Inventory(result)
        }
        Task::Install(packages, agree) => {
            let _pins = files::pin(&loc.local.join(r"Microsoft\WindowsApps"))?;
            records(winget::install(loc, &packages, agree, monitor)?)
        }
        Task::Capture(apps) => {
            let data = settings::capture(loc, &apps, monitor)?;
            ensure!(
                !monitor.stopped(),
                "Cancelled. Previous preferences retained."
            );
            Outcome::Data(json!({"preferences":data.settings, "notices":data.notices}))
        }
        Task::Preview(fields, undo) => {
            let changes = settings::review(loc, &fields, undo, monitor)?;
            let rows: Vec<_> = changes.iter().enumerate().map(|(i,d)| {
                let p = &d.requested;
                json!({"index":i,"app":p.app.name(),"key":p.key,"before":display(&d.before),
                    "after":display(&p.value),"problem":d.problem,"changed":d.changed(),"unset":d.before.is_none(),
                    "creates":d.creates_file(),"target":loc.settings(p.app)})
            }).collect();
            Outcome::Preview(changes, json!({"rows":rows,"undo":undo}))
        }
        Task::Apply(changes) => records(settings::apply(loc, &changes, monitor)?),
        Task::Backups => {
            let list = settings::backups(loc, monitor)?;
            let rows: Vec<_> = list
                .backups
                .iter()
                .enumerate()
                .map(|(index, b)| {
                    let values: Vec<_> = b
                        .previous
                        .iter()
                        .map(|p| format!("{}: {}", p.key, display(&p.value)))
                        .collect();
                    json!({"index":index,"when":b.when,"app":b.app.name(),"values":values})
                })
                .collect();
            Outcome::Backups(list.backups, json!({"rows":rows,"skipped":list.skipped}))
        }
    })
}

fn output_path(folder: PathBuf, name: &str, extension: &str) -> Result<PathBuf> {
    let stem = name.trim();
    ensure!(
        !stem.is_empty()
            && stem.len() <= 96
            && stem
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-')),
        "Use a short file name with letters, numbers, spaces, dashes or underscores."
    );
    let upper = stem.to_uppercase();
    ensure!(
        !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !["LPT", "COM"]
                .iter()
                .any(|prefix| upper
                    .strip_prefix(prefix)
                    .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))),
        "Choose a different file name."
    );
    Ok(folder.join(format!("{stem}.{extension}")))
}

impl Engine {
    fn start(&mut self, task: Task) -> Result<Value> {
        let loc = Locations {
            local: std::env::var_os("LOCALAPPDATA")
                .context("Local app data is unavailable.")?
                .into(),
            roaming: std::env::var_os("APPDATA")
                .context("Roaming app data is unavailable.")?
                .into(),
            data: crate::data_dir()?,
        };
        self.review = None;
        let monitor = Arc::<Monitor>::default();
        let progress = monitor.clone();
        let worker = thread::Builder::new().spawn(move || {
            use std::os::windows::fs::OpenOptionsExt;
            let _pins = files::pin(&loc.data)?;
            let _exclusive = std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .share_mode(0)
                .open(loc.data.join("migration.lock"))
                .context("Another Migration window may be busy.")?;
            execute(&loc, task, &progress)
        })?;
        self.worker = Some((monitor, worker));
        Ok(json!({"pending":true}))
    }

    fn poll(&mut self) -> Result<Value> {
        let (monitor, worker) = self.worker.as_ref().context("No operation in progress.")?;
        if !worker.is_finished() {
            let (label, done, total) = monitor.progress.lock().unwrap().clone();
            return Ok(
                json!({"pending":true,"label":label,"done":done,"total":total,"stopping":monitor.stopped()}),
            );
        }
        let (_, worker) = self.worker.take().unwrap();
        self.finish(worker.join().map_err(|_| {
            anyhow::anyhow!("Operation stopped unexpectedly. Review before retrying.")
        })??)
    }

    fn finish(&mut self, outcome: Outcome) -> Result<Value> {
        Ok(match outcome {
            Outcome::Data(data) => data,
            Outcome::Inventory(result) => {
                self.comparison += 1;
                self.detected = result
                    .apps
                    .iter()
                    .map(|p| p.id.to_ascii_lowercase())
                    .collect();
                let mut data = inventory(result);
                data["comparison"] = json!(self.comparison);
                data
            }
            Outcome::Preview(changes, mut data) => {
                self.ticket += 1;
                self.review = Some(Review::Preferences(changes));
                data["ticket"] = json!(self.ticket);
                data
            }
            Outcome::Backups(records, mut data) => {
                self.generation += 1;
                self.backups = records;
                data["generation"] = json!(self.generation);
                data
            }
        })
    }

    fn consume(&mut self, ticket: u64, reviewed: bool, confirmed: bool) -> Result<Review> {
        let plan = self
            .review
            .take()
            .context("Prepare and review a current plan first.")?;
        ensure!(
            ticket == self.ticket && reviewed && confirmed,
            "Review and confirm a current plan."
        );
        Ok(plan)
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        let command: Request = serde_json::from_value(request.clone())?;
        match command {
            Request::Cancel => {
                if let Some((m, _)) = &self.worker {
                    m.stop();
                }
                return Ok(json!({}));
            }
            Request::Poll => return self.poll(),
            _ => ensure!(self.worker.is_none(), "Wait for the current operation."),
        }
        match command {
            Request::Products => {
                let aliases = Locations {
                    roaming: "%APPDATA%".into(),
                    local: "%LOCALAPPDATA%".into(),
                    data: PathBuf::new(),
                };
                Ok(json!(Product::ALL.map(|app| json!({
                    "id":app,"name":app.name(),"path":aliases.settings(app)
                }))))
            }
            Request::Open { paths } => {
                let [path]: [PathBuf; 1] = paths
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("Choose one transfer or WinGet export."))?;
                ensure!(
                    path.as_os_str().len() <= 4096
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("json")),
                    "Choose a single JSON file."
                );
                let opened = match winget::load(&path)? {
                    Imported::Transfer(plan) => {
                        json!({"transfer":true,"packages":plan.packages,"preferences":plan.preferences,"skipped":0})
                    }
                    Imported::Inventory(data) => {
                        ensure!(
                            !data.apps.is_empty(),
                            "No supported WinGet packages. {} skipped. Your selection was kept.",
                            data.skipped
                        );
                        inventory(data)
                    }
                };
                self.review = None;
                Ok(opened)
            }
            Request::Profile {
                app,
                path,
                reference,
            } => {
                ensure!(
                    path.as_os_str().len() <= 4096
                        && path
                            .extension()
                            .is_some_and(|e| ["json", "jsonc", "sublime-settings"]
                                .iter()
                                .any(|suffix| e.eq_ignore_ascii_case(suffix))),
                    "Select a JSON, JSONC or Sublime settings file."
                );
                let bytes =
                    files::read(&path, files::SETTINGS_LIMIT)?.context("Profile not found.")?;
                let profile = extract(
                    app,
                    String::from_utf8(bytes).context("Choose a UTF-8 profile.")?,
                )?;
                ensure!(
                    reference
                        || profile["preferences"]
                            .as_array()
                            .is_some_and(|v| !v.is_empty()),
                    "No supported preferences in this profile. Your selection was kept."
                );
                self.review = None;
                Ok(profile)
            }
            Request::Review { selection } => {
                let plan = selection.plan()?;
                let fixed = plan.packages.iter().filter(|p| p.version.is_some()).count();
                Ok(json!({"checklist":plan.checklist()?, "versions":fixed}))
            }
            Request::Save {
                selection,
                format,
                folder,
                name,
            } => {
                let plan = selection.plan()?;
                let (suffix, content) = match format {
                    Format::Transfer => ("json", serde_json::to_vec_pretty(&plan)?),
                    Format::Winget => ("json", winget::encode(&plan.packages)?),
                    Format::Checklist => ("txt", plan.checklist()?.into_bytes()),
                };
                let path = output_path(folder, &name, suffix)?;
                files::save_new(&path, &content)?;
                self.saved = Some(path);
                Ok(json!({"path":self.saved}))
            }
            Request::Reveal => {
                let path = self.saved.as_deref().context("Save a plan first.")?;
                files::check_saved(path)?;
                Ok(json!({"path":path}))
            }
            Request::Inventory { agree, confirmed } => {
                ensure!(confirmed, "Confirm the WinGet export before continuing.");
                self.start(Task::Inventory(agree))
            }
            Request::PrepareInstall {
                selection,
                comparison,
            } => {
                self.review = None;
                let mut packages = selection.plan()?.packages;
                ensure!(
                    !packages.is_empty(),
                    "Select applications before reviewing imports."
                );
                let total = packages.len();
                if let Some(version) = comparison {
                    ensure!(
                        version != 0 && version == self.comparison,
                        "Compare this PC again before reviewing imports."
                    );
                    packages.retain(|p| !self.detected.contains(&p.id.to_ascii_lowercase()));
                    ensure!(
                        !packages.is_empty(),
                        "All selected packages were detected on this PC. No imports are needed."
                    );
                }
                self.ticket += 1;
                let data = json!({"ticket":self.ticket,"packages":packages,"skipped":total-packages.len()});
                self.review = Some(Review::Packages(packages));
                Ok(data)
            }
            Request::Install {
                ticket,
                reviewed,
                confirmed,
                agree,
            } => {
                let Review::Packages(packages) = self.consume(ticket, reviewed, confirmed)? else {
                    bail!("Review the application list before installing.")
                };
                self.comparison += 1;
                self.detected.clear();
                self.start(Task::Install(packages, agree))
            }
            Request::Capture { apps } => {
                ensure!(
                    !apps.is_empty()
                        && apps.len() <= Product::ALL.len()
                        && apps.iter().collect::<BTreeSet<_>>().len() == apps.len(),
                    "Select distinct supported profiles."
                );
                self.start(Task::Capture(apps))
            }
            Request::Preview { selection } => {
                let prefs = selection.plan()?.preferences;
                ensure!(!prefs.is_empty(), "Select preferences to preview.");
                self.start(Task::Preview(prefs, false))
            }
            Request::Backups => self.start(Task::Backups),
            Request::Undo { generation, index } => {
                ensure!(generation == self.generation, "Refresh backups.");
                let backup = self
                    .backups
                    .get(index)
                    .context("Select a current backup.")?;
                self.start(Task::Preview(backup.previous.clone(), true))
            }
            Request::Apply {
                ticket,
                indices,
                reviewed,
                confirmed,
            } => {
                let Review::Preferences(deltas) = self.consume(ticket, reviewed, confirmed)? else {
                    bail!("Preview preferences before applying.")
                };
                ensure!(
                    !indices.is_empty()
                        && indices.len() <= deltas.len()
                        && indices.iter().collect::<BTreeSet<_>>().len() == indices.len(),
                    "Select distinct reviewed changes."
                );
                let changes = indices
                    .into_iter()
                    .map(|i| {
                        deltas
                            .get(i)
                            .filter(|d| d.changed())
                            .cloned()
                            .context("Choose only available changes from the current preview.")
                    })
                    .collect::<Result<_>>()?;
                self.start(Task::Apply(changes))
            }
            Request::Cancel | Request::Poll => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_require_the_exact_latest_review_without_replay() {
        let mut engine = Engine::default();
        let request = json!({"op":"prepare_install","selection":{
            "packages":[{"id":"Vendor.App","version":"2.0"}],"exact":false,"preferences":[]
        }});
        let reviewed = engine.handle(&request).unwrap();
        assert_eq!(
            reviewed["packages"],
            json!([{"id":"Vendor.App","version":null}])
        );
        engine.handle(&request).unwrap();
        assert!(
            engine
                .consume(reviewed["ticket"].as_u64().unwrap(), true, true)
                .is_err()
        );
        let current = engine.handle(&request).unwrap()["ticket"].as_u64().unwrap();
        assert!(engine.consume(current, false, true).is_err());
        assert!(engine.consume(current, true, true).is_err());
        assert!(
            engine
                .handle(&json!({"op":"inventory","agree":true,"confirmed":false}))
                .is_err()
        );
        assert!(
            engine
                .handle(&json!({"op":"open","paths":["example.ps1"]}))
                .is_err()
        );
    }

    #[test]
    fn current_pc_inventory_excludes_present_ids_and_never_runs_an_import() {
        let mut engine = Engine::default();
        let pc = Inventory {
            apps: vec![Package {
                id: "Vendor.One".into(),
                version: None,
            }],
            ..Default::default()
        };
        let version = engine.finish(Outcome::Inventory(pc)).unwrap()["comparison"].clone();
        let request = json!({"op":"prepare_install", "comparison":version, "selection":{
            "packages":[{"id":"vendor.one","version":"1.0"},{"id":"Vendor.Two","version":"2.0"}],"exact":true,"preferences":[]
        }});
        let result = engine.handle(&request).unwrap();
        assert_eq!(result["skipped"], 1);
        assert_eq!(
            result["packages"],
            json!([{"id":"Vendor.Two","version":"2.0"}])
        );
        engine
            .finish(Outcome::Inventory(Inventory::default()))
            .unwrap();
        assert!(engine.handle(&request).is_err());
        assert!(engine.worker.is_none());
    }

    #[test]
    fn incompatible_profile_values_and_unknown_keys_stay_private() {
        let profile = extract(Product::Code, r#"{/* settings */ "editor.tabSize":2, "workbench.colorTheme":"private", "ignored":"private",}"#.into()).unwrap();
        assert_eq!(profile["preferences"].as_array().unwrap().len(), 1);
        assert!(!profile.to_string().contains("private"));
        assert_eq!(profile["unsupported"], json!(["workbench.colorTheme"]));
        assert!(
            Engine::default()
                .handle(
                    &json!({"op":"preview","selection":{"exact":true,"packages":[],
            "preferences":[{"app":"code","key":"ignored","value":true}]}})
                )
                .is_err()
        );
    }

    #[test]
    fn save_guard_preserves_existing_file_and_only_selected_version_policy() {
        let folder = tempfile::Builder::new()
            .prefix("migration-fixture-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let save = json!({"op":"save","folder":folder.path(),"name":"Transfer","format":"transfer","selection":{
            "packages":[{"id":"Vendor.Tool","version":"1.2"}],"preferences":[],"exact":false
        }});
        let mut engine = Engine::default();
        let path = engine.handle(&save).unwrap()["path"]
            .as_str()
            .unwrap()
            .to_owned();
        let bytes = std::fs::read(&path).unwrap();
        let review = engine
            .handle(&json!({"op":"prepare_install","selection":save["selection"]}))
            .unwrap();
        assert_eq!(
            engine.handle(&json!({"op":"reveal"})).unwrap()["path"],
            path
        );
        assert!(
            engine
                .handle(&json!({"op":"open","paths":[path,path]}))
                .is_err()
        );
        assert!(engine.review.is_some());
        assert_eq!(
            engine.handle(&json!({"op":"open","paths":[path]})).unwrap()["packages"][0]["version"],
            Value::Null
        );
        assert!(
            engine
                .consume(review["ticket"].as_u64().unwrap(), true, true)
                .is_err()
        );
        assert!(engine.handle(&save).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::rename(&path, folder.path().join("moved.json")).unwrap();
        assert!(engine.handle(&json!({"op":"reveal"})).is_err());
        for name in ["AUX", "COM1", "..\\outside", "file:stream"] {
            assert!(output_path(folder.path().into(), name, "json").is_err());
        }
    }

    #[test]
    fn transfer_input_rejects_wrong_format_extra_fields_and_oversized_documents() {
        let dir = tempfile::Builder::new()
            .prefix("migration-handoff-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let path = dir.path().join("input.json");
        let mut engine = Engine::default();
        let open = json!({"op":"open","paths":[path]});
        for data in [
            json!({"unrelated":true}),
            json!({"Sources":[]}),
            json!({"format":Transfer::FORMAT,"preferences":[],"packages":[{"id":"Example.App"}],"extra":"unsupported"}),
            json!({"format":Transfer::FORMAT,"preferences":[],"packages":[{"id":"Example.App"},{"id":"example.app"}]}),
        ] {
            std::fs::write(&path, data.to_string()).unwrap();
            assert!(engine.handle(&open).is_err());
        }
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(files::PLAN_LIMIT as u64 + 1)
            .unwrap();
        assert!(engine.handle(&open).is_err());
        assert!(engine.worker.is_none());
    }

    #[test]
    fn rejected_profiles_preserve_review_and_only_explicit_comparisons_accept_empty_values() {
        let dir = tempfile::Builder::new()
            .prefix("migration-profile-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let path = dir.path().join("profile.jsonc");
        std::fs::write(&path, "{ // synthetic\n\"unrelated\": true }").unwrap();
        let mut engine = Engine::default();
        engine
            .handle(&json!({"op":"prepare_install","selection":{
                "packages":[{"id":"Vendor.App"}],"preferences":[],"exact":false
            }}))
            .unwrap();
        let mut request = json!({"op":"profile", "path":path, "app":"code", "reference":false});
        assert!(engine.handle(&request).is_err());
        assert!(engine.review.is_some());
        request["reference"] = json!(true);
        assert_eq!(engine.handle(&request).unwrap()["preferences"], json!([]));
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_len(files::SETTINGS_LIMIT as u64 + 1)
            .unwrap();
        assert!(engine.handle(&request).is_err());
        assert!(engine.worker.is_none());
    }

    #[test]
    fn reviewed_settings_cannot_apply_unknown_or_unavailable_indices() {
        let dir = tempfile::Builder::new()
            .prefix("preview-target-")
            .tempdir_in(std::env::current_dir().unwrap())
            .unwrap();
        let loc = Locations {
            roaming: dir.path().join("roaming"),
            local: dir.path().join("local"),
            data: dir.path().join("data"),
        };
        let prefs = vec![Preference {
            app: Product::Code,
            key: "editor.tabSize".into(),
            value: Some(json!(2)),
        }];
        let mut engine = Engine::default();
        let output = execute(&loc, Task::Preview(prefs, false), &Monitor::default()).unwrap();
        let data = engine.finish(output).unwrap();
        assert_eq!(data["rows"][0]["changed"], false);
        assert!(engine.handle(&json!({"op":"apply","ticket":data["ticket"],"indices":[0],"reviewed":true,"confirmed":true})).is_err());
        assert!(
            engine
                .handle(&json!({"op":"undo","index":0,"generation":0}))
                .is_err()
        );
        assert!(!loc.settings(Product::Code).exists());
    }
}
