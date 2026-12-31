use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, Prefix},
};
use tempfile::NamedTempFile;
use windows_sys::Win32::Storage::FileSystem::*;

const READ_FLAGS: u32 = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL;
const UNSAFE: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
pub const SETTINGS_LIMIT: usize = 2 * 1024 * 1024;
pub const PLAN_LIMIT: usize = 8 * 1024 * 1024;

fn check(meta: Metadata) -> Result<Metadata> {
    ensure!(
        meta.file_attributes() & UNSAFE == 0,
        "Use a local file, not a junction, link or cloud placeholder"
    );
    Ok(meta)
}

fn metadata(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => check(meta).map(Some),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn local(path: &Path) -> Result<()> {
    let mut parts = path.components();
    let drive = parts
        .next()
        .and_then(|c| match c {
            Component::Prefix(p) => {
                if let Prefix::Disk(letter) = p.kind() {
                    Some(letter)
                } else {
                    None
                }
            }
            _ => None,
        })
        .context("Select a local drive path")?;
    ensure!(
        parts.next() == Some(Component::RootDir),
        "Choose an absolute path"
    );
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    ensure!(
        matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6),
        "Choose a local disk or USB drive"
    );
    for part in parts {
        let Component::Normal(component) = part else {
            anyhow::bail!("Unsafe path")
        };
        let s = component.to_str().context("Choose a Unicode path")?;
        ensure!(
            !s.contains(':') && !s.ends_with(['.', ' ']) && !s.chars().any(char::is_control),
            "Unsafe path"
        );
    }
    Ok(())
}

pub fn pin(dir: &Path) -> Result<Vec<File>> {
    local(dir)?;
    let mut chain: Vec<_> = dir.ancestors().collect();
    chain.reverse();
    let mut guards = vec![];
    for folder in chain {
        ensure!(
            metadata(folder)?.is_some_and(|m| m.is_dir()),
            "Folder not found. Install and open the app once, or choose an existing location"
        );
        let handle = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(READ_FLAGS | FILE_FLAG_BACKUP_SEMANTICS)
            .open(folder)?;
        ensure!(check(handle.metadata()?)?.is_dir(), "Not a folder");
        guards.push(handle);
    }
    Ok(guards)
}

pub fn parent(path: &Path) -> Result<Vec<File>> {
    local(path)?;
    pin(path.parent().context("Choose a file inside a folder")?)
}

pub fn read(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    let _guard = parent(path)?;
    if metadata(path)?.is_none() {
        return Ok(None);
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(READ_FLAGS)
        .open(path)?;
    let meta = check(file.metadata()?)?;
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        "File is not regular or exceeds the {} MiB limit",
        limit >> 20
    );
    let mut bytes = vec![];
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "File changed while reading");
    Ok(Some(bytes))
}

pub fn stage(dir: &Path, contents: &[u8]) -> Result<NamedTempFile> {
    let mut pending = NamedTempFile::new_in(dir)?;
    pending.write_all(contents)?;
    pending.as_file().sync_all()?;
    Ok(pending)
}

pub fn save_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let _guard = parent(path)?;
    ensure!(
        metadata(path)?.is_none(),
        "This file already exists. Choose a new name to keep both copies"
    );
    stage(path.parent().unwrap(), bytes)?.persist_noclobber(path)?;
    Ok(())
}

// Keep the exact reviewed import request read-only until WinGet returns.
pub fn lock_request(path: &Path, expected: &[u8]) -> Result<File> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(READ_FLAGS)
        .open(path)?;
    let meta = check(file.metadata()?)?;
    ensure!(
        meta.is_file() && meta.len() == expected.len() as u64,
        "WinGet request changed"
    );
    let mut bytes = vec![0; expected.len()];
    file.read_exact(&mut bytes)?;
    ensure!(bytes == expected, "WinGet request failed verification");
    Ok(file)
}
