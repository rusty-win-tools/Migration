#[path = r"..\..\..\src\document.rs"]
pub mod document;
pub mod files {
    include!(r"..\..\..\src\files.rs");

    pub fn check_saved(path: &Path) -> Result<()> {
        let _pins = parent(path)?;
        ensure!(
            metadata(path)?.is_some_and(|m| m.is_file()),
            "The last saved file is no longer available."
        );
        Ok(())
    }
}
#[path = r"..\..\..\src\model.rs"]
pub mod model;
#[path = r"..\..\..\src\settings.rs"]
pub mod settings;
#[path = r"..\..\..\src\winget.rs"]
pub mod winget;
pub mod work;

#[cfg(test)]
fn fixture() -> (tempfile::TempDir, model::Locations) {
    let dir = tempfile::Builder::new()
        .prefix("migration-test-")
        .tempdir_in(std::env::current_dir().unwrap())
        .unwrap();
    let loc = model::Locations {
        local: dir.path().join("local"),
        roaming: dir.path().join("roaming"),
        data: dir.path().join("Migration"),
    };
    std::fs::create_dir(&loc.data).unwrap();
    (dir, loc)
}
