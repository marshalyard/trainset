//! Files with the right owner, replaced as a whole.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{chown, DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use sha2::{Digest, Sha256};

/// A user and a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owner(pub u32, pub u32);

/// Replaces a file. `owner` is none where files simply belong to whoever runs this.
pub fn write(path: &Path, content: &str, mode: u32, owner: Option<Owner>) -> Result<(), String> {
    let mut new = path.as_os_str().to_owned();
    new.push(".new");
    let new = Path::new(&new);
    let written = || -> io::Result<()> {
        match fs::remove_file(new) {
            Err(problem) if problem.kind() != io::ErrorKind::NotFound => return Err(problem),
            _ => {}
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(new)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        give(new, owner)?;
        fs::rename(new, path)
    };
    written().map_err(|problem| at(path, &problem))
}

/// Makes a folder, unless it is there. Those that it is in may be seen by everyone.
pub fn folder(path: &Path, mode: u32, owner: Option<Owner>) -> Result<(), String> {
    let made = || -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        match DirBuilder::new().mode(mode).create(path) {
            Err(problem) if problem.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
            made => made?,
        }
        give(path, owner)
    };
    made().map_err(|problem| at(path, &problem))
}

pub fn give(path: &Path, owner: Option<Owner>) -> io::Result<()> {
    match owner {
        Some(Owner(user, group)) => chown(path, Some(user), Some(group)),
        None => Ok(()),
    }
}

/// Keeps others out of a folder.
pub fn only_mine(path: &Path) -> Result<(), String> {
    let set = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    set.map_err(|problem| at(path, &problem))
}

/// What a file holds, or nothing if there is none.
pub fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(problem) if problem.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(problem) => Err(at(path, &problem)),
    }
}

/// A problem with its file, and with what usually helps.
pub fn at(path: &Path, problem: &io::Error) -> String {
    let help = match problem.kind() {
        io::ErrorKind::PermissionDenied => "; run trainset with `sudo`",
        _ => "",
    };
    format!("{}: {problem}{help}", path.display())
}

pub fn sha256(text: impl AsRef<[u8]>) -> String {
    let digits = Sha256::digest(text.as_ref());
    digits.iter().map(|byte| format!("{byte:02x}")).collect()
}
