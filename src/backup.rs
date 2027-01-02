//! Everything that the components store in one file, and back from it.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{lchown, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::config::{self, Settings, TEMPLATE};
use crate::docker::{self, Docker};
use crate::files::{self, folder, Owner};
use crate::generate::{generate, project, Keys};
use crate::manage::{delete, in_reverse, size, used, with_proxy};
use crate::platform::{Me, Place};
use crate::station::Web;
use crate::up::{is_the_same, LEAST_FREE};
use crate::update::number;

/// Of the file. Another one could mean something that this version does not know.
const FORMAT: u32 = 1;
const ABOUT: &str = "backup.json";
const SETTINGS: &str = "trainset.yaml";

/// The first file in a backup, which says what the rest is.
#[derive(Deserialize)]
struct About {
    format: u32,
    /// Those that wrote the data.
    versions: std::collections::BTreeMap<String, String>,
}

/// Stops what runs, copies it, starts it again, and waits until it is ready. Gives the file.
pub async fn backup(
    settings: &Settings,
    file: &Path,
    patience: Duration,
) -> Result<PathBuf, String> {
    let (done, stopped) = copy(settings, file)?;
    let web = Web::new(settings)?;
    for component in &settings.components {
        if stopped.iter().any(|name| name == component.name) {
            let port = component.manage_port.unwrap_or(component.port);
            web.ready(component.name, port, patience).await?;
        }
    }
    Ok(done)
}

/// The same without the wait, for whoever starts them anew anyway. Also gives which were stopped for the copy.
pub fn copy(settings: &Settings, file: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let docker = Docker::new(project(&settings.name))?;
    let place = Place::new(settings);
    let containers = docker.containers()?;
    is_the_same(settings, &containers, &place)?;
    if !settings.folder.join("data").exists() {
        return Err("there is nothing to back up yet".into());
    }
    let _lock = place.lock()?;
    let mut needed = used(&settings.folder.join("data"))?;
    if !settings.backs_up_logs {
        needed = needed.saturating_sub(used(&place.data("logbook"))?);
    }
    let free = place.free()?;
    if free < needed + LEAST_FREE {
        return Err(format!(
            "a backup needs up to {}, and {} of the disk have to stay free, but only {} are",
            size(needed),
            size(LEAST_FREE),
            size(free)
        ));
    }

    let backups = place.backups();
    folder(&backups, 0o700, None)?;
    let stage = backups.join("next");
    delete(&stage)?;
    folder(&stage, 0o700, None)?;
    let versions = containers
        .iter()
        .map(|(name, there)| (name, &there.version));
    let versions: Map<String, Value> = versions
        .map(|(name, version)| (name.clone(), json!(version)))
        .collect();
    let about = json!({ "format": FORMAT, "name": settings.name, "versions": versions });
    files::write(&stage.join(ABOUT), &format!("{about:#}\n"), 0o600, None)?;
    let text = files::read(file)?.unwrap_or_default();
    files::write(&stage.join(SETTINGS), &text, 0o600, None)?;

    let running = containers.iter().filter(|(_, there)| there.is_running);
    let running = in_reverse(running.map(|(name, _)| name));
    if !running.is_empty() {
        println!("Stopping the components for the copy. If this is cut off, `trainset up` starts them again.");
    }
    let new = stage.join("backup.tar");
    // Those that others need are stopped last, so no copy of the policies is newer than stationmaster's.
    let stopped = running.iter().try_for_each(|name| docker.stop(name));
    let copied = stopped.and_then(|()| pack(settings, &stage, &new));
    // Whatever came of it.
    let started: Vec<_> = running
        .iter()
        .rev()
        .map(|name| docker.go_on(name))
        .collect();
    copied?;
    started.into_iter().collect::<Result<(), String>>()?;

    let done = backups.join(format!("{}-{}.tar", settings.name, now()?));
    fs::rename(&new, &done).map_err(|problem| files::at(&done, &problem))?;
    delete(&stage)?;
    prune(&backups, &settings.name, settings.keep)?;
    let running = running.into_iter().map(|name| name.to_string()).collect();
    Ok((done, running))
}

/// Deletes all but the newest backups of this installation. Other files stay.
fn prune(backups: &Path, name: &str, keep: usize) -> Result<(), String> {
    let wrong = |problem| files::at(backups, &problem);
    let mut old = Vec::new();
    for entry in fs::read_dir(backups).map_err(wrong)? {
        let path = entry.map_err(wrong)?.path();
        let time = path.file_name().and_then(|file| file.to_str());
        let time = time.and_then(|file| file.strip_prefix(name)?.strip_prefix('-'));
        if time
            .and_then(|time| time.strip_suffix(".tar"))
            .is_some_and(is_time)
        {
            old.push(path);
        }
    }
    // Their names are in the order of their times.
    old.sort();
    for path in old.iter().rev().skip(keep) {
        delete(path)?;
        println!("  removed the older backup {}", path.display());
    }
    Ok(())
}

/// Whether this is a time as [`now`] writes it, such as `20261228T170000Z`.
fn is_time(text: &str) -> bool {
    let is = |at: usize, byte: u8| match at {
        8 => byte == b'T',
        15 => byte == b'Z',
        _ => byte.is_ascii_digit(),
    };
    text.len() == 16 && text.bytes().enumerate().all(|(at, byte)| is(at, byte))
}

fn now() -> Result<String, String> {
    let date = Command::new("date")
        .args(["-u", "+%Y%m%dT%H%M%SZ"])
        .output();
    let date = date.map_err(|problem| format!("date: {problem}"))?;
    Ok(String::from_utf8_lossy(&date.stdout).trim().into())
}

/// Copies what cannot be made again. Nobody else can read the file, as it holds private keys.
fn pack(settings: &Settings, stage: &Path, to: &Path) -> Result<(), String> {
    let from = &settings.folder;
    let wrong = |problem| files::at(to, &problem);
    let mut file = OpenOptions::new();
    let file = file.write(true).create_new(true).mode(0o600).open(to);
    let file = file.map_err(wrong)?;
    let mut tar = Command::new("tar");
    tar.args(["-cf", "-", "-C"])
        .arg(stage)
        .args([ABOUT, SETTINGS]);
    tar.arg("-C").arg(from);
    for component in with_proxy() {
        // The rest of roundhouse's is code that it fetches and compiles again, for the processor that it then has.
        // With `/.`, a folder that is a link is followed.
        // logbook's lines are only there if someone asked for them.
        let only_key =
            component == "roundhouse" || component == "logbook" && !settings.backs_up_logs;
        let what = match only_key {
            true => format!("data/{component}/identity.key"),
            false => format!("data/{component}/."),
        };
        if from.join(&what).exists() {
            tar.arg(what);
        }
    }
    let output = tar.stdout(file.try_clone().map_err(wrong)?).output();
    said(output, "the copy failed")?;
    file.sync_all().map_err(wrong)
}

fn said(output: std::io::Result<std::process::Output>, what: &str) -> Result<(), String> {
    let output = output.map_err(|problem| format!("tar: {problem}"))?;
    match output.status.success() {
        true => Ok(()),
        false => {
            let said = String::from_utf8_lossy(&output.stderr);
            Err(format!("{what}: {}", said.trim()))
        }
    }
}

/// Puts the data of a backup where there is none yet, so that the next `up` finds it. Nothing is ever replaced.
pub fn restore(archive: &Path, file: &Path, me: &Me) -> Result<(), String> {
    let no_backup = |_| format!("{} is not a backup made by trainset", archive.display());
    let about = one(archive, ABOUT)?;
    let about: About = serde_json::from_str(&about).map_err(no_backup)?;
    if about.format != FORMAT {
        return Err("a newer trainset made this backup; restore it with that one".into());
    }
    let there = files::read(file)?.filter(|text| text != TEMPLATE);
    let text = match &there {
        Some(text) => text.clone(),
        None => one(archive, SETTINGS)?,
    };
    let settings = config::load(&text).map_err(|problems| format!("the settings:\n{problems}"))?;
    let place = Place::new(&settings);
    if docker::is_there() {
        let containers = Docker::new(project(&settings.name))?.containers()?;
        if !containers.is_empty() {
            return Err(in_the_way("The platform is installed already"));
        }
    }
    let data = settings.folder.join("data");
    if data.exists() {
        return Err(in_the_way(&format!("There is data in {}", data.display())));
    }
    for part in generate(&settings, &Keys::default(), me.containers)?.parts {
        if let Some(old) = about.versions.get(part.name) {
            if number(old) > number(&part.version) {
                return Err(format!(
                    "{} {old} wrote this backup, and {} may not read it; get a newer trainset",
                    part.name, part.version
                ));
            }
        }
    }
    let needed = fs::metadata(archive).map_err(|problem| files::at(archive, &problem))?;
    if place.free()? < needed.len() + LEAST_FREE {
        return Err("there is not enough space on the disk for the data".into());
    }

    let _lock = place.lock()?;
    if there.is_none() {
        if let Some(parent) = file.parent() {
            folder(parent, 0o755, None)?;
        }
        files::write(file, &text, 0o644, None)?;
    } else if one(archive, SETTINGS)? != text {
        println!(
            "{} stays as it is; the one in the backup differs.",
            file.display()
        );
    }
    // Beside its place first, so that half of it is never taken for all.
    let new = settings.folder.join("restoring");
    delete(&new)?;
    folder(&new, 0o700, None)?;
    let input = File::open(archive).map_err(|problem| files::at(archive, &problem))?;
    let mut tar = Command::new("tar");
    tar.args(["-xpf", "-", "-C"]).arg(&new).arg("data");
    said(tar.stdin(input).output(), "the backup cannot be read")?;
    for component in with_proxy() {
        let own = new.join("data").join(component);
        if own.exists() {
            belongs(&own, me.component())?;
            files::only_mine(&own)?;
        }
    }
    fs::rename(new.join("data"), &data).map_err(|problem| files::at(&data, &problem))?;
    delete(&new)
}

fn in_the_way(what: &str) -> String {
    format!(
        "{what}, and a restore replaces nothing. `trainset backup` keeps what is there, and `trainset remove \
         --data` then makes room"
    )
}

/// One of the small files in a backup.
fn one(archive: &Path, name: &str) -> Result<String, String> {
    let mut input = File::open(archive).map_err(|problem| files::at(archive, &problem))?;
    // `tar` reads an empty file without a complaint.
    let mut first = [0; 1];
    let is_empty = input
        .read(&mut first)
        .map_err(|problem| files::at(archive, &problem))?
        == 0;
    let output = Command::new("tar")
        .arg("-xOf")
        .arg(archive)
        .arg(name)
        .stdin(Stdio::null())
        .output();
    let output = output.map_err(|problem| format!("tar: {problem}"))?;
    if is_empty || !output.status.success() {
        return Err(format!(
            "{} is not a backup made by trainset",
            archive.display()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Gives all below a path to a component, which can have another user here than where the backup was made.
fn belongs(path: &Path, owner: Option<Owner>) -> Result<(), String> {
    let Some(Owner(user, group)) = owner else {
        return Ok(());
    };
    let wrong = |problem| files::at(path, &problem);
    lchown(path, Some(user), Some(group)).map_err(wrong)?;
    if fs::symlink_metadata(path).map_err(wrong)?.is_dir() {
        for entry in fs::read_dir(path).map_err(wrong)? {
            belongs(&entry.map_err(wrong)?.path(), owner)?;
        }
    }
    Ok(())
}
