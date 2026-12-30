use crate::{
    files,
    model::{Locations, Package, Transfer, valid_id, valid_version},
    work::{Monitor, Record},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const SOURCE: &str = "Microsoft.Winget.Source_8wekyb3d8bbwe";
const FEED: &str = "https://cdn.winget.microsoft.com/cache";

#[derive(Default)]
pub struct Inventory {
    pub apps: Vec<Package>,
    pub skipped: usize,
    pub without_version: usize,
}

pub enum Imported {
    Transfer(Transfer),
    Inventory(Inventory),
}

pub fn load(path: &Path) -> Result<Imported> {
    let bytes = files::read(path, files::PLAN_LIMIT)?.context("File not found")?;
    let raw: Value =
        serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
            .map_err(|_| anyhow::anyhow!("Choose a valid UTF-8 Migration or WinGet JSON file"))?;
    if raw.get("format").is_some() {
        let plan: Transfer = serde_json::from_value(raw).map_err(|_| {
            anyhow::anyhow!("Invalid Migration file. No custom fields or commands are accepted")
        })?;
        plan.validate()?;
        Ok(Imported::Transfer(plan))
    } else {
        Ok(Imported::Inventory(parse(&raw)?))
    }
}

fn parse(raw: &Value) -> Result<Inventory> {
    let mut inventory = Inventory::default();
    let mut found = BTreeSet::new();
    let sources = raw
        .get("Sources")
        .and_then(Value::as_array)
        .context("Expected a WinGet export with a Sources list")?;
    ensure!(sources.len() <= 100, "Too many sources");
    for source in sources {
        let details = &source["SourceDetails"];
        let apps = source["Packages"]
            .as_array()
            .context("Expected package list")?;
        if !details["Identifier"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(SOURCE))
            || details["Name"] != "winget"
            || details["Type"] != "Microsoft.PreIndexed.Package"
        {
            inventory.skipped += apps.len();
            continue;
        }
        for app in apps {
            let id = app["PackageIdentifier"].as_str().unwrap_or_default();
            if !valid_id(id) || !found.insert(id.to_ascii_lowercase()) {
                inventory.skipped += 1;
                continue;
            }
            let version = app["Version"]
                .as_str()
                .filter(|s| valid_version(s))
                .map(str::to_owned);
            inventory.without_version += usize::from(version.is_none());
            inventory.apps.push(Package {
                id: id.to_owned(),
                version,
            });
            ensure!(inventory.apps.len() <= 5000, "Too many applications");
        }
    }
    inventory
        .apps
        .sort_by_cached_key(|p| p.id.to_ascii_lowercase());
    Ok(inventory)
}

// Rebuild rather than forward imported arguments, source endpoints or unknown fields.
pub fn encode(packages: &[Package]) -> Result<Vec<u8>> {
    Transfer {
        format: Transfer::FORMAT.into(),
        packages: packages.to_vec(),
        preferences: vec![],
    }
    .validate()?;
    let entries: Vec<_> = packages
        .iter()
        .map(|pkg| {
            let mut item = json!({"PackageIdentifier": pkg.id});
            if let Some(v) = &pkg.version {
                item["Version"] = json!(v);
            }
            item
        })
        .collect();
    Ok(serde_json::to_vec_pretty(&json!({
        "$schema": "https://aka.ms/winget-packages.schema.2.0.json",
        "CreationDate": chrono::Utc::now().to_rfc3339(),
        "Sources": [{
            "SourceDetails": { "Name": "winget", "Type": "Microsoft.PreIndexed.Package",
                "Argument": FEED, "Identifier": SOURCE },
            "Packages": entries
        }]
    }))?)
}

fn execute(paths: &Locations, command: &str, path: &Path, accept: bool) -> Result<()> {
    let exe = paths.local.join(r"Microsoft\WindowsApps\winget.exe");
    let mut args: Vec<OsString> = match command {
        "export" => vec![
            "export".into(),
            "--output".into(),
            path.into(),
            "--include-versions".into(),
            "--source".into(),
            "winget".into(),
        ],
        "import" => vec![
            "import".into(),
            "--import-file".into(),
            path.into(),
            "--no-upgrade".into(),
        ],
        _ => bail!("Unsupported operation"),
    };
    args.push("--disable-interactivity".into());
    if accept {
        args.push("--accept-source-agreements".into());
        if command == "import" {
            args.push("--accept-package-agreements".into());
        }
    }
    let status = Command::new(exe)
        .args(args)
        .current_dir(&paths.data)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context(
            "Cannot start WinGet. Install Microsoft App Installer and enable its winget.exe alias",
        )?;
    if !status.success() {
        let code = status.code().unwrap_or(-1) as u32;
        let hint = match code {
            0x8a150014 => "No matching package. Check the ID or try the latest version.",
            _ if !accept => "Check source and package agreements in WinGet, then retry.",
            _ => {
                "Check connectivity, App Installer updates and WinGet logs. Try the latest version."
            }
        };
        bail!("WinGet {command} returned 0x{code:08X}. {hint}");
    }
    Ok(())
}

pub fn export(paths: &Locations, accept: bool) -> Result<Inventory> {
    let _guards = files::pin(&paths.data)?;
    let dir = tempfile::Builder::new()
        .prefix("inspect-")
        .tempdir_in(&paths.data)?;
    let path = dir.path().join("inventory.json");
    execute(paths, "export", &path, accept)?;
    match load(&path)? {
        Imported::Inventory(i) => Ok(i),
        _ => bail!("Unexpected response from WinGet"),
    }
}

pub fn install(
    paths: &Locations,
    packages: &[Package],
    accept: bool,
    m: &Monitor,
) -> Result<Vec<Record>> {
    install_using(paths, packages, m, |path| {
        execute(paths, "import", path, accept)
    })
}

fn install_using(
    paths: &Locations,
    packages: &[Package],
    m: &Monitor,
    mut run: impl FnMut(&Path) -> Result<()>,
) -> Result<Vec<Record>> {
    Transfer {
        format: Transfer::FORMAT.into(),
        packages: packages.to_vec(),
        preferences: vec![],
    }
    .validate()?;
    let _guards = files::pin(&paths.data)?;
    let dir = tempfile::Builder::new()
        .prefix("install-")
        .tempdir_in(&paths.data)?;
    let _work = files::pin(dir.path())?;
    let mut records = vec![];
    for (i, package) in packages.iter().enumerate() {
        if m.stopped() {
            break;
        }
        m.at(&package.id, i, packages.len());
        let input = dir.path().join(format!("selected-{i}.json"));
        let result = encode(std::slice::from_ref(package)).and_then(|bytes| {
            files::save_new(&input, &bytes)?;
            let _lock = files::lock_request(&input, &bytes)?;
            run(&input)
        });
        let unavailable = result
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<std::io::Error>())
            .is_some_and(|error| {
                matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                )
            });
        records.push(Record {
            name: package.id.clone(),
            package: true,
            ok: result.is_ok(),
            detail: match result {
                Ok(_) => {
                    "WinGet import completed (no upgrades). Compare this PC to confirm.".into()
                }
                Err(e) if unavailable => format!("{e:#}. Remaining imports were stopped."),
                Err(e) => format!("{e:#}"),
            },
        });
        if unavailable {
            break;
        }
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vetted_source_only_and_generated_subset_round_trips() {
        let raw = json!({"Sources":[
            {"SourceDetails":{"Name":"other"},"Packages":[{"PackageIdentifier":"Other.Feed"}]},
            {"SourceDetails":{"Name":"winget","Type":"Microsoft.PreIndexed.Package","Identifier":SOURCE,"Argument":"ignored"},
             "Packages":[{"PackageIdentifier":"Vendor.Tool","Version":"1.2","Override":"ignored"},
             {"PackageIdentifier":"vendor.tool"},{"PackageIdentifier":"--option"},
             {"PackageIdentifier":"Notepad++.Notepad++","Version":"1;extra"}]}]});
        let list = parse(&raw).unwrap();
        assert_eq!(
            (list.apps.len(), list.skipped, list.without_version),
            (2, 3, 1)
        );
        let clean = encode(&list.apps[1..]).unwrap();
        assert!(!String::from_utf8_lossy(&clean).contains("ignored"));
        assert_eq!(
            parse(&serde_json::from_slice(&clean).unwrap())
                .unwrap()
                .apps,
            list.apps[1..]
        );
    }

    #[test]
    fn per_package_import_is_scoped_and_stops_between_items() {
        let (_dir, loc) = crate::fixture();
        let packages = ["Co.First", "Co.Second", "Co.Third"].map(|id| Package {
            id: id.into(),
            version: None,
        });
        let m = Monitor::default();
        let mut calls = 0;
        let records = install_using(&loc, &packages, &m, |path| {
            let Imported::Inventory(inv) = load(path)? else {
                bail!("Invalid import request")
            };
            assert_eq!(inv.apps, packages[calls..=calls]);
            assert!(std::fs::write(path, b"changed").is_err());
            calls += 1;
            if calls == 2 {
                m.stop();
                bail!("Synthetic failure");
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 2);
        assert!(records[0].ok && !records[1].ok);
        assert_eq!(std::fs::read_dir(&loc.data).unwrap().count(), 0);
    }
}
