//! Backups, and what comes back from them.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use common::{Machine, Said, ALL};

fn backups(machine: &Machine) -> Vec<PathBuf> {
    let Ok(all) = fs::read_dir(machine.path("yard/backups")) else {
        return Vec::new();
    };
    let mut all: Vec<_> = all.map(|entry| entry.unwrap().path()).collect();
    all.sort();
    all
}

#[track_caller]
fn backup(machine: &Machine) -> PathBuf {
    let said = machine.alone(&["backup"]);
    assert!(said.ok, "{}", said.text);
    // Its name says which it is.
    let ours = |path: &PathBuf| {
        let name = path.file_name().unwrap().to_str().unwrap();
        name.starts_with("home-2") && name.ends_with(".tar")
    };
    let last = backups(machine).into_iter().rfind(ours).unwrap();
    assert!(said.text.contains(&last.display().to_string()));
    last
}

fn restore(machine: &Machine, file: &std::path::Path) -> Said {
    machine.alone(&["restore", &file.display().to_string()])
}

#[test]
fn what_was_removed_comes_back() {
    let machine = Machine::new();
    machine.up();
    let push = machine.path("yard/data/goodshed/tenants");
    fs::create_dir(&push).unwrap();
    fs::write(push.join("pushed"), "code").unwrap();
    let compiled = machine.path("yard/data/roundhouse/compiled");
    fs::write(&compiled, "for this processor").unwrap();
    let read = |name: &str| fs::read(machine.path(name)).unwrap();
    let kept = [
        "trainset.yaml",
        "yard/data/stationmaster/stationmaster.key",
        "yard/data/stationmaster/stationmaster.db",
        "yard/data/goodshed/identity.key",
        "yard/data/goodshed/tenants/pushed",
        "yard/data/roundhouse/identity.key",
        "yard/data/pointsman/identity.key",
    ];
    let before = kept.map(read);

    assert_eq!(
        machine.restarted(|| drop(backup(&machine))).len(),
        ALL.len()
    );
    let file = backups(&machine).pop().unwrap();
    // It holds private keys.
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(backups(&machine).len(), 1);
    fs::write(push.join("later"), "after the backup").unwrap();

    let said = machine.typing(&["remove", "--data"], "to go on: ", "home");
    assert!(
        said.ok && said.text.contains("Your backups are still in"),
        "{}",
        said.text
    );
    assert!(!machine.path("yard/data").exists() && !machine.path("trainset.yaml").exists());

    let said = restore(&machine, &file);
    assert!(said.ok, "{}", said.text);
    assert_eq!(machine.processes().len(), ALL.len());
    assert_eq!(kept.map(read), before);
    assert!(!compiled.exists() && !push.join("later").exists());
    for name in ALL {
        assert_eq!(machine.mode(&format!("yard/data/{name}")), 0o700);
    }
    assert!(machine.run("plan").text.starts_with("Everything"));
}

#[test]
fn logs_come_back_only_if_the_backup_was_asked_for_them() {
    for asked in [false, true] {
        let machine = Machine::new();
        if asked {
            let yaml = fs::read_to_string(machine.path("trainset.yaml")).unwrap();
            let yaml = format!("backup: {{ logs: true }}\n{yaml}");
            fs::write(machine.path("trainset.yaml"), yaml).unwrap();
        }
        machine.up();
        let lines = machine.path("yard/data/logbook/tenants");
        fs::create_dir(&lines).unwrap();
        fs::write(lines.join("line"), "printed").unwrap();
        let key = machine.path("yard/data/logbook/identity.key");
        let before = fs::read(&key).unwrap();

        let file = backup(&machine);
        let said = machine.typing(&["remove", "--data"], "to go on: ", "home");
        assert!(said.ok, "{}", said.text);
        let said = restore(&machine, &file);
        assert!(said.ok, "{}", said.text);
        // logbook is who it was, either way.
        assert_eq!(fs::read(&key).unwrap(), before);
        assert_eq!(lines.join("line").exists(), asked);
    }
}

#[test]
fn only_the_newest_backups_are_kept() {
    let machine = Machine::new();
    machine.up();
    let yaml = fs::read_to_string(machine.path("trainset.yaml")).unwrap();
    fs::write(
        machine.path("trainset.yaml"),
        format!("backup: {{ keep: 2 }}\n{yaml}"),
    )
    .unwrap();
    let folder = machine.path("yard/backups");
    fs::create_dir(&folder).unwrap();
    let old = |name: &str| folder.join(name);
    let ours = ["home-20200101T000000Z.tar", "home-20210101T000000Z.tar"];
    // Named by someone else, or of another installation.
    let others = [
        "home-before-the-move.tar",
        "work-20200101T000000Z.tar",
        "note",
    ];
    for name in ours.iter().chain(&others) {
        fs::write(old(name), "x").unwrap();
    }
    let new = backup(&machine);
    assert!(!old(ours[0]).exists(), "the oldest stayed");
    assert!(old(ours[1]).exists() && new.exists());
    for name in others {
        assert!(old(name).exists(), "{name} is gone");
    }
}

#[test]
fn a_restore_replaces_nothing() {
    let machine = Machine::new();
    let said = machine.alone(&["backup"]);
    assert!(!said.ok && said.text.contains("nothing to back up"));
    machine.up();
    let file = backup(&machine);
    let said = restore(&machine, &file);
    assert!(
        !said.ok && said.text.contains("installed already"),
        "{}",
        said.text
    );
    assert_eq!(machine.processes().len(), ALL.len());
    assert!(machine.alone(&["remove"]).ok);
    let said = restore(&machine, &file);
    assert!(
        !said.ok && said.text.contains("There is data in"),
        "{}",
        said.text
    );
    assert!(machine
        .path("yard/data/stationmaster/stationmaster.db")
        .exists());
}

#[test]
fn a_file_that_does_not_fit_changes_nothing() {
    let machine = Machine::new();
    machine.up();
    let file = backup(&machine);
    assert!(
        machine
            .typing(&["remove", "--data"], "to go on: ", "home")
            .ok
    );
    let other = machine.path("other.tar");
    for content in ["", "not a backup"] {
        fs::write(&other, content).unwrap();
        let said = restore(&machine, &other);
        assert!(said.text.contains("is not a backup"), "{}", said.text);
    }
    // Older components may not read what newer ones wrote.
    machine.set(&[]);
    let yaml = fs::read_to_string(machine.path("trainset.yaml")).unwrap();
    fs::write(
        machine.path("trainset.yaml"),
        yaml.replace("0.0.1", "0.0.0"),
    )
    .unwrap();
    let said = restore(&machine, &file);
    assert!(said.text.contains("may not read it"), "{}", said.text);
    assert!(!machine.path("yard/data").exists() && machine.containers().is_empty());
}

#[test]
fn a_copy_that_fails_leaves_everything_running() {
    let machine = Machine::new();
    machine.up();
    let bin = machine.path("home/bin");
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("tar"), "#!/bin/sh\necho no space >&2\nexit 1\n").unwrap();
    fs::set_permissions(bin.join("tar"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut command = machine.command("backup");
    let old = command.get_envs().find(|(name, _)| *name == "PATH");
    let old = old.unwrap().1.unwrap().to_str().unwrap().to_string();
    command.env("PATH", format!("{}:{old}", bin.display()));
    let said = Said::from(command.output().unwrap());
    assert!(!said.ok && said.text.contains("no space"), "{}", said.text);
    assert_eq!(machine.processes().len(), ALL.len());
    let is_backup = |path: &PathBuf| path.extension().is_some_and(|end| end == "tar");
    assert!(!backups(&machine).iter().any(is_backup));
}

#[test]
fn a_backup_that_was_cut_off_anywhere_is_no_backup() {
    let machine = Machine::new();
    machine.up();
    machine.calls();
    backup(&machine);
    let calls = machine.calls().len();
    assert!(calls > 12, "{calls}");
    for call in 1..=calls {
        for old in backups(&machine) {
            if old.is_file() {
                fs::remove_file(old).unwrap();
            }
        }
        machine.calls();
        let kill = machine.path("docker/kill-after");
        fs::write(&kill, call.to_string()).unwrap();
        assert!(!machine.alone(&["backup"]).ok, "not cut off after {call}");
        fs::remove_file(kill).unwrap();
        assert!(!backups(&machine).iter().any(|path| path.is_file()));
        machine.up();
        assert_eq!(machine.processes().len(), ALL.len(), "after {call}");
    }
    backup(&machine);
}
