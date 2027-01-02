//! What is there already: how it is, stopping it, and removing it.

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::config::{Settings, COMPONENTS, GATE, ORDER, PROXY, TEMPLATE, TURNTABLE};
use crate::docker::{starts_with_machine, Docker};
use crate::files;
use crate::generate::project;
use crate::install::Ask;
use crate::platform::{Me, Place};
use crate::proxy;
use crate::station::Web;
use crate::up::{is_the_same, plan};

/// Where the settings are, unless they are named.
const ETC: &str = "/etc/marshalyard";

/// Shows each component, and says whether all is well.
pub async fn status(settings: &Settings, me: &Me) -> Result<bool, String> {
    let (plan, warnings) = plan(settings, me)?;
    let containers = Docker::new(project(&settings.name))?.containers()?;
    let (place, web) = (Place::new(settings), Web::new(settings)?);
    let mut is_well = true;
    let proxy = settings.open.as_ref().map(|open| (PROXY, open.status_port));
    let all = settings.components.iter();
    let all = all.map(|one| (one.name, one.manage_port.unwrap_or(one.port)));
    let turntable = settings.turntable.iter();
    let turntable = turntable.flat_map(|_| [(TURNTABLE, 0), (GATE, 0)]);
    let mut all: Vec<_> = all.chain(turntable).chain(proxy).collect();
    all.sort_by_key(|(name, _)| ORDER.iter().position(|one| one == name));
    for (name, port) in all {
        let there = containers.get(name);
        let state = match there {
            None => "not installed".into(),
            Some(there) if !there.is_running => "does not run".into(),
            Some(_) => match web.is_ready(name, port).await {
                Ok(()) => "ready".into(),
                Err(problem) => format!("not ready: {problem}"),
            },
        };
        is_well &= state == "ready";
        let version = there.map_or("-", |there| &there.version);
        let used = size(used(&place.data(name))?);
        println!("  {name:<14} {version:<8} {used:>9}  {state}");
    }
    println!("\n{} of the disk are free.", size(place.free()?));
    if settings.open.is_some() && has_lid() && sleeps_when_closed(&logind()) {
        eprintln!(
            "warning: this machine sleeps when its lid is closed, and others cannot reach it then; \
             `HandleLidSwitch=ignore` in /etc/systemd/logind.conf changes that"
        );
    }
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
    if !plan.is_empty() {
        println!("Not everything is as the file says: `trainset plan` shows what, and `trainset up` changes it.");
    }
    if !starts_with_machine() {
        eprintln!("warning: Docker does not start with this machine; `systemctl enable docker.service` changes that");
    }
    Ok(is_well)
}

fn has_lid() -> bool {
    Path::new("/proc/acpi/button/lid").exists()
}

/// What systemd's login manager is told, in the order in which it reads it.
fn logind() -> String {
    let main = fs::read_to_string("/etc/systemd/logind.conf").unwrap_or_default();
    let more = fs::read_dir("/etc/systemd/logind.conf.d");
    let mut more: Vec<PathBuf> = more
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    more.sort();
    let more = more
        .iter()
        .map(|path| fs::read_to_string(path).unwrap_or_default());
    std::iter::once(main)
        .chain(more)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether closing the lid stops the machine. The last time a setting is given counts.
pub fn sleeps_when_closed(logind: &str) -> bool {
    let mut given = logind.lines().filter_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == "HandleLidSwitch").then(|| value.trim())
    });
    !matches!(given.next_back(), Some("ignore" | "lock"))
}

/// What a folder takes of the disk.
pub fn used(path: &Path) -> Result<u64, String> {
    let about = match fs::symlink_metadata(path) {
        // Components delete files meanwhile.
        Err(problem) if problem.kind() == ErrorKind::NotFound => return Ok(0),
        about => about.map_err(|problem| files::at(path, &problem))?,
    };
    let mut sum = about.blocks() * 512;
    if about.is_dir() {
        for entry in fs::read_dir(path).map_err(|problem| files::at(path, &problem))? {
            sum += used(&entry.map_err(|problem| files::at(path, &problem))?.path())?;
        }
    }
    Ok(sum)
}

pub fn size(bytes: u64) -> String {
    match bytes >> 20 {
        0 => format!("{} KiB", bytes >> 10),
        mib @ 1..10_240 => format!("{mib} MiB"),
        mib => format!("{} GiB", mib >> 10),
    }
}

/// Stops everything. Those that others need are stopped last.
pub fn down(settings: &Settings) -> Result<(), String> {
    let docker = Docker::new(project(&settings.name))?;
    let place = Place::new(settings);
    let containers = docker.containers()?;
    is_the_same(settings, &containers, &place)?;
    if containers.is_empty() {
        println!("Nothing is installed.");
        return Ok(());
    }
    let _lock = place.lock()?;
    for name in in_reverse(containers.keys()) {
        docker.stop(name)?;
        println!("  {name:<14} stopped");
    }
    // roundhouse ends them as it stops, unless it could not.
    docker.end_functions()?;
    println!("\nIt stays so, also after a restart of the machine, until `trainset up`.");
    Ok(())
}

/// The components, from the last that starts to the first.
pub fn in_reverse<'a>(names: impl Iterator<Item = &'a String>) -> Vec<&'a str> {
    let at = |name: &str| ORDER.iter().position(|known| *known == name);
    let mut names: Vec<&str> = names.map(String::as_str).collect();
    names.sort_by_key(|name| std::cmp::Reverse(at(name)));
    names
}

/// Removes what trainset made, at `file` too. The data only if its owner types the name of the installation.
pub fn remove(
    settings: &Settings,
    file: &Path,
    with_data: bool,
    ask: Ask<'_>,
) -> Result<(), String> {
    let docker = Docker::new(project(&settings.name))?;
    let place = Place::new(settings);
    let containers = docker.containers()?;
    is_the_same(settings, &containers, &place)?;
    let is_there = settings.folder.exists();
    let _lock = is_there.then(|| place.lock()).transpose()?;
    if with_data {
        let question = format!(
            "This deletes everything that the components store in {}, and their keys. Nothing brings it back.\n\
             Type the name of the installation, {}, to go on: ",
            settings.folder.display(),
            settings.name
        );
        match ask(&question) {
            None => return Err("data is only removed if someone types the installation's name, and there is no terminal".into()),
            Some(typed) if typed != settings.name => {
                return Err("That is not its name, so nothing was removed.".into())
            }
            Some(_) => {}
        }
    }
    for name in in_reverse(containers.keys()) {
        docker.remove(name)?;
        println!("  {name:<14} removed");
    }
    docker.remove_functions()?;
    docker.remove_rest()?;
    if with_data {
        // One by one, as the folder could have something else in it.
        for component in with_proxy() {
            let data = place.data(component);
            if let Ok(target) = fs::read_link(&data) {
                println!(
                    "  {} was a link; what it led to is still there: {}",
                    data.display(),
                    target.display()
                );
            }
            delete(&data)?;
        }
        let _ = fs::remove_dir(settings.folder.join("data"));
    }
    for made in ["generated", "next", "restoring", "run", "lock", proxy::ROOT] {
        delete(&settings.folder.join(made))?;
    }
    // These go only if nothing is left in them.
    let _ = fs::remove_dir(&settings.folder);
    // Settings that someone wrote are worth as much as the data.
    let is_written = files::read(file)?.is_some_and(|text| text != TEMPLATE);
    if with_data || !is_written {
        delete(file)?;
        let _ = fs::remove_dir(ETC);
    }
    println!();
    let backups = place.backups();
    if backups.exists() {
        println!("Your backups are still in {}.", backups.display());
    }
    if settings.folder.join("data").exists() && !with_data {
        println!("The data is still in {}.", settings.folder.display());
    } else if others(&settings.folder)? {
        println!(
            "Something that is not trainset's is still in {}.",
            settings.folder.display()
        );
    }
    if file.exists() {
        println!("Your settings are still in {}.", file.display());
    }
    if !file.exists() {
        for path in beside(settings)? {
            println!(
                "{} is still there; trainset did not make it.",
                path.display()
            );
        }
    }
    println!("Docker, the images it fetched, and your key are still there, too.");
    Ok(())
}

/// All that has data of its own.
pub fn with_proxy() -> impl Iterator<Item = &'static str> {
    COMPONENTS.into_iter().map(|(name, _)| name).chain([PROXY])
}

/// Whether there is anything but backups.
fn others(folder: &Path) -> Result<bool, String> {
    if !folder.exists() {
        return Ok(false);
    }
    let entries = fs::read_dir(folder).map_err(|problem| files::at(folder, &problem))?;
    Ok(entries
        .flatten()
        .any(|entry| entry.file_name() != "backups"))
}

/// What someone put next to the settings, or named in them, such as files with secrets.
fn beside(settings: &Settings) -> Result<BTreeSet<PathBuf>, String> {
    let named = settings.components.iter();
    let named = named.filter_map(|component| component.env_file.clone());
    let mut found: BTreeSet<_> = named.filter(|path| path.exists()).collect();
    if Path::new(ETC).exists() {
        let wrong = |problem| files::at(Path::new(ETC), &problem);
        for entry in fs::read_dir(ETC).map_err(wrong)? {
            found.insert(entry.map_err(wrong)?.path());
        }
    }
    Ok(found)
}

/// Deletes a file or a folder. Of a link, only the link.
pub fn delete(path: &Path) -> Result<(), String> {
    let deleted = match fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(problem) => Err(problem),
    };
    match deleted {
        Err(problem) if problem.kind() != ErrorKind::NotFound => Err(files::at(path, &problem)),
        _ => Ok(()),
    }
}
