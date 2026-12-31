use crate::{
    document::Document,
    files::{self, SETTINGS_LIMIT},
    model::{Locations, Preference, Product, validate_preferences},
    work::{Monitor, Record},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

type Stamp = Option<[u8; 32]>;

fn stamp(data: Option<&[u8]>) -> Stamp {
    data.map(|bytes| Sha256::digest(bytes).into())
}

fn read(path: &Path) -> Result<(Document, Stamp)> {
    let raw = files::read(path, SETTINGS_LIMIT)?;
    let fingerprint = stamp(raw.as_deref());
    let source = match raw {
        Some(bytes) => {
            String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("Expected UTF-8 JSON settings"))?
        }
        None => "{}\r\n".into(),
    };
    Ok((Document::parse(source)?, fingerprint))
}

pub struct Capture {
    pub settings: Vec<Preference>,
    pub notices: Vec<String>,
}

fn extract(path: &Path, app: Product) -> Result<(Vec<Preference>, usize)> {
    let (doc, fingerprint) = read(path)?;
    ensure!(fingerprint.is_some(), "No settings file yet");
    let mut result = vec![];
    let mut skipped = 0;
    for key in app.keys() {
        if let Some(value) = doc.data.get(key) {
            if app.accepts(key, Some(value)) {
                result.push(Preference {
                    app,
                    key: key.into(),
                    value: Some(value.clone()),
                });
            } else {
                skipped += 1;
            }
        }
    }
    Ok((result, skipped))
}

pub fn capture(loc: &Locations, apps: &[Product], m: &Monitor) -> Result<Capture> {
    let mut settings = vec![];
    let mut notices = vec![];
    for (i, &app) in apps.iter().enumerate() {
        ensure!(!m.stopped(), "Cancelled");
        m.at(app.name(), i, apps.len());
        match extract(&loc.settings(app), app) {
            Ok((values, skipped)) => {
                notices.push(format!(
                    "{}: {} supported values, {skipped} incompatible",
                    app.name(),
                    values.len()
                ));
                settings.extend(values);
            }
            Err(e) => notices.push(format!("{}: {e:#}", app.name())),
        }
    }
    Ok(Capture { settings, notices })
}

#[derive(Clone)]
pub struct Delta {
    pub requested: Preference,
    pub before: Option<Value>,
    fingerprint: Stamp,
    pub problem: Option<String>,
}

impl Delta {
    pub fn changed(&self) -> bool {
        self.problem.is_none() && self.before != self.requested.value
    }
    pub fn creates_file(&self) -> bool {
        self.problem.is_none() && self.fingerprint.is_none()
    }
}

pub fn review(
    loc: &Locations,
    settings: &[Preference],
    undo: bool,
    m: &Monitor,
) -> Result<Vec<Delta>> {
    validate_preferences(settings, undo)?;
    let mut result = Vec::new();
    for app in Product::ALL {
        let fields: Vec<_> = settings.iter().filter(|p| p.app == app).collect();
        if fields.is_empty() {
            continue;
        }
        ensure!(!m.stopped(), "Cancelled");
        m.at(app.name(), result.len(), settings.len());
        let current = read(&loc.settings(app));
        for p in fields {
            let (before, fingerprint, problem) = match &current {
                Ok((doc, fp)) => {
                    let prior = doc.data.get(&p.key);
                    if app.accepts(&p.key, prior) {
                        (prior.cloned(), *fp, None)
                    } else {
                        (None, *fp, Some("Current value is outside the supported set; not changed or backed up".into()))
                    }
                }
                Err(e) => (None, None, Some(format!("{e:#}"))),
            };
            result.push(Delta {
                requested: p.clone(),
                before,
                fingerprint,
                problem,
            });
        }
    }
    Ok(result)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    format: String,
    pub when: i64,
    pub app: Product,
    pub previous: Vec<Preference>,
}

impl Backup {
    const FORMAT: &str = "rusty-preferences-backup-1";

    fn validate(&self) -> Result<()> {
        ensure!(
            self.format == Self::FORMAT
                && !self.previous.is_empty()
                && self.previous.iter().all(|p| p.app == self.app),
            "Unsupported backup"
        );
        validate_preferences(&self.previous, true)
    }

    fn save(&self, loc: &Locations) -> Result<PathBuf> {
        self.validate()?;
        let dir = loc.data.join("backups");
        let _app = files::pin(&loc.data)?;
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let _pins = files::pin(&dir)?;
        let bytes = serde_json::to_vec_pretty(&self)?;
        let pending = files::stage(&dir, &bytes)?;
        let suffix = pending
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let path = dir.join(format!("undo-{}-{suffix}.json", self.when));
        pending.persist_noclobber(&path)?;
        ensure!(
            files::read(&path, SETTINGS_LIMIT)?.as_ref() == Some(&bytes),
            "Backup verification failed"
        );
        Ok(path)
    }
}

pub struct Archive {
    pub backups: Vec<Backup>,
    pub skipped: usize,
}

pub fn backups(loc: &Locations, m: &Monitor) -> Result<Archive> {
    let mut archive = Archive {
        backups: vec![],
        skipped: 0,
    };
    let dir = loc.data.join("backups");
    let _app = files::pin(&loc.data)?;
    if let Err(e) = fs::symlink_metadata(&dir)
        && e.kind() == std::io::ErrorKind::NotFound
    {
        return Ok(archive);
    }
    let _pins = files::pin(&dir)?;
    let mut bytes = 0;
    for (i, item) in fs::read_dir(dir)?.enumerate() {
        ensure!(!m.stopped(), "Cancelled");
        ensure!(
            i < 10_000 && bytes <= 32 * 1024 * 1024,
            "Too many backups to inspect at once. Archive older ones elsewhere first"
        );
        let path = item?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let mut load = || -> Result<Backup> {
            let raw = files::read(&path, SETTINGS_LIMIT)?.context("Missing backup")?;
            bytes += raw.len();
            let b: Backup = serde_json::from_slice(&raw)?;
            b.validate()?;
            Ok(b)
        };
        match load() {
            Ok(backup) => archive.backups.push(backup),
            Err(_) => archive.skipped += 1,
        }
    }
    archive.backups.sort_by_key(|b| std::cmp::Reverse(b.when));
    Ok(archive)
}

fn apply_one(loc: &Locations, app: Product, group: &[&Delta]) -> Result<()> {
    let path = loc.settings(app);
    let _guard = files::parent(&path)?;
    let (doc, fingerprint) = read(&path)?;
    let mut changes = BTreeMap::new();
    let mut previous = vec![];
    for delta in group {
        let p = &delta.requested;
        ensure!(
            delta.changed()
                && p.app == app
                && delta.fingerprint == fingerprint
                && doc.data.get(&p.key) == delta.before.as_ref(),
            "Settings changed since review. Preview again"
        );
        previous.push(Preference {
            app,
            key: p.key.clone(),
            value: delta.before.clone(),
        });
        changes.insert(p.key.clone(), p.value.clone());
    }
    let result = doc.patched(&changes)?;
    ensure!(
        result.len() <= SETTINGS_LIMIT,
        "Updated file would exceed the 2 MiB safety limit"
    );
    let backup = Backup {
        format: Backup::FORMAT.into(),
        when: chrono::Utc::now().timestamp_millis(),
        app,
        previous,
    };
    backup
        .save(loc)
        .context("Could not verify the undo backup. No change made")?;
    let staged = files::stage(path.parent().unwrap(), result.as_bytes())?;
    let current = files::read(&path, SETTINGS_LIMIT)?;
    ensure!(
        stamp(current.as_deref()) == fingerprint,
        "Another app changed the file. Close it and review again"
    );
    if fingerprint.is_some() {
        staged.persist(&path)?;
    } else {
        staged.persist_noclobber(&path)?;
    }
    ensure!(
        files::read(&path, SETTINGS_LIMIT)?.as_deref() == Some(result.as_bytes()),
        "The file changed after saving. Check the target app and Backups before retrying"
    );
    Ok(())
}

pub fn apply(loc: &Locations, deltas: &[Delta], m: &Monitor) -> Result<Vec<Record>> {
    ensure!(!deltas.is_empty(), "Select changes to apply");
    validate_preferences(
        &deltas
            .iter()
            .map(|d| d.requested.clone())
            .collect::<Vec<_>>(),
        true,
    )?;
    let mut groups: BTreeMap<Product, Vec<&Delta>> = BTreeMap::new();
    for d in deltas {
        groups.entry(d.requested.app).or_default().push(d);
    }
    let mut records = Vec::new();
    for (i, (&app, group)) in groups.iter().enumerate() {
        if m.stopped() {
            break;
        }
        m.at(app.name(), i, groups.len());
        let result = apply_one(loc, app, group);
        records.push(Record {
            name: app.name().into(),
            package: false,
            ok: result.is_ok(),
            detail: match result {
                Ok(()) => format!(
                    "{} settings verified. Undo values saved in Backups.",
                    group.len()
                ),
                Err(e) => format!("{e:#}"),
            },
        });
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Transfer;
    use serde_json::json;

    #[test]
    fn capture_only_allowed_fields_review_apply_and_undo_without_copying_private_values() {
        let (_temp, loc) = crate::fixture();
        let path = loc.settings(Product::Code);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"editor.fontSize":18,"workbench.colorTheme":"private-data","ignored":"private-data","editor.minimap.enabled":false}"#).unwrap();
        let m = Monitor::default();
        let capture = capture(&loc, &[Product::Code], &m).unwrap();
        assert_eq!(capture.settings.len(), 2);
        let transfer = Transfer {
            format: Transfer::FORMAT.into(),
            preferences: capture.settings,
            packages: vec![],
        };
        transfer.validate().unwrap();
        assert!(
            !serde_json::to_string(&transfer)
                .unwrap()
                .contains("private-data")
        );
        let initial = "{\r\n// custom\r\n\"editor.fontSize\": 12, \"ignored\": \"target-private\"}";
        fs::write(&path, initial).unwrap();
        let edits = review(&loc, &transfer.preferences, false, &m).unwrap();
        assert!(apply(&loc, &edits, &m).unwrap()[0].ok);
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("// custom") && saved.contains("target-private"));
        assert_eq!(Document::parse(saved).unwrap().data["editor.fontSize"], 18);
        let archive = backups(&loc, &m).unwrap();
        assert_eq!(archive.backups.len(), 1);
        let b = &archive.backups[0];
        assert!(!serde_json::to_string(b).unwrap().contains("target-private"));
        let undo = review(&loc, &b.previous, true, &m).unwrap();
        assert!(apply(&loc, &undo, &m).unwrap()[0].ok);
        assert_eq!(
            read(&path).unwrap().0.data,
            Document::parse(initial.into()).unwrap().data
        );
        assert_eq!(backups(&loc, &m).unwrap().backups.len(), 2);
    }

    #[test]
    fn detects_changed_targets_and_backs_up_before_create() {
        let (_temp, loc) = crate::fixture();
        let m = Monitor::default();
        let prefs = [Preference {
            app: Product::Terminal,
            key: "theme".into(),
            value: Some(json!("dark")),
        }];
        let path = loc.settings(Product::Terminal);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let edits = review(&loc, &prefs, false, &m).unwrap();
        assert!(edits[0].creates_file());
        fs::write(&path, "{\"theme\":\"light\"}").unwrap();
        assert!(!apply(&loc, &edits, &m).unwrap()[0].ok);
        assert_eq!(read(&path).unwrap().0.data["theme"], "light");
        let edits = review(&loc, &prefs, false, &m).unwrap();
        fs::write(loc.data.join("backups"), b"block").unwrap();
        assert!(!apply(&loc, &edits, &m).unwrap()[0].ok);
        assert_eq!(read(&path).unwrap().0.data["theme"], "light");
    }

    #[test]
    fn rejects_unapproved_values_and_suppresses_unsupported_existing_data() {
        let (_temp, loc) = crate::fixture();
        let mut p = Preference {
            app: Product::Code,
            key: "editor.fontSize".into(),
            value: Some(json!(9999)),
        };
        assert!(validate_preferences(&[p.clone()], false).is_err());
        p.value = Some(json!(12));
        let path = loc.settings(p.app);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, r#"{"editor.fontSize":"custom-private"}"#).unwrap();
        let changes = review(&loc, &[p.clone()], false, &Monitor::default()).unwrap();
        assert!(!changes[0].changed() && changes[0].before.is_none());
        p.key = "arbitrary.command".into();
        assert!(validate_preferences(&[p], true).is_err());
    }
}
