//! `trainset update`: a newer program, a backup, and then `up`.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use common::{Machine, Said, ALL};

/// A copy of the program, as `update` replaces the one that it runs as, and the files of a release.
struct Installed {
    machine: Machine,
    program: PathBuf,
}

impl Installed {
    fn new() -> Self {
        let machine = Machine::new();
        let program = machine.path("trainset");
        // Not copied by this process: a test that starts a program meanwhile would keep the copy busy.
        let copied = Command::new("cp")
            .arg(env!("CARGO_BIN_EXE_trainset"))
            .arg(&program)
            .status();
        assert!(copied.unwrap().success());
        fs::create_dir(machine.path("release")).unwrap();
        let installed = Self { machine, program };
        // As this one is, unless a test says otherwise.
        installed.releases("0.0.0", &says("0.0.0"));
        installed
    }

    /// The newest release has this program.
    fn releases(&self, version: &str, program: &str) {
        let release = self.machine.path("release");
        let name = format!("trainset-{version}-{}-linux", std::env::consts::ARCH);
        let folder = release.join(&name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("trainset"), program).unwrap();
        fs::set_permissions(folder.join("trainset"), fs::Permissions::from_mode(0o755)).unwrap();
        let file = format!("{name}.tar.gz");
        let tar = Command::new("tar")
            .args(["-czf", &file, &name])
            .current_dir(&release)
            .status();
        assert!(tar.unwrap().success());
        let sum = trainset::files::sha256(fs::read(release.join(&file)).unwrap());
        fs::write(release.join("SHA256SUMS"), format!("{sum}  {file}\n")).unwrap();
    }

    fn update(&self) -> Said {
        let from = format!("file://{}", self.machine.path("release").display());
        let mut command = Command::new(&self.program);
        command.arg("update").env("TRAINSET_DOWNLOAD", from);
        for (name, value) in self.machine.command("").get_envs() {
            command.env(name, value.unwrap());
        }
        command.output().unwrap().into()
    }

    #[track_caller]
    fn updates(&self) -> String {
        let said = self.update();
        assert!(said.ok, "{}", said.text);
        said.text
    }

    /// Fails for this reason, and changes neither the program nor what runs.
    #[track_caller]
    fn refuses(&self, reason: &str) {
        let before = fs::read(&self.program).unwrap();
        let restarted = self.machine.restarted(|| {
            let said = self.update();
            assert!(!said.ok, "it did it: {}", said.text);
            assert!(said.text.contains(reason), "{}", said.text);
        });
        assert!(restarted.is_empty(), "{restarted:?}");
        assert!(fs::read(&self.program).unwrap() == before);
        assert!(self.backups().is_empty());
    }

    fn backups(&self) -> Vec<PathBuf> {
        let Ok(all) = fs::read_dir(self.machine.path("yard/backups")) else {
            return Vec::new();
        };
        all.map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|end| end == "tar"))
            .collect()
    }

    /// The set of a newer trainset has other versions, which these tests say in the file.
    fn newer_set(&self) {
        let file = self.machine.path("trainset.yaml");
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace("version: 0.0.1", "version: 0.0.2")).unwrap();
    }
}

fn says(version: &str) -> String {
    format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 'trainset {version}' && exit\necho \"the new one ran $*\"\n"
    )
}

#[test]
fn a_newer_program_takes_its_place_and_goes_on() {
    let installed = Installed::new();
    installed.machine.up();
    installed.releases("9.9.9", &says("9.9.9"));
    let said = installed.updates();
    assert!(said.contains("trainset 0.0.0 -> 9.9.9"), "{said}");
    assert!(said.contains("the new one ran update"), "{said}");
    assert_eq!(
        fs::read_to_string(&installed.program).unwrap(),
        says("9.9.9")
    );
    let mode = fs::metadata(&installed.program)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    // The backup is made by the new one, which knows what it brings.
    assert!(installed.backups().is_empty());
}

#[test]
fn a_download_that_is_not_right_is_not_used() {
    let installed = Installed::new();
    installed.machine.up();
    let release = installed.machine.path("release");

    installed.releases("9.9.9", &says("9.9.9"));
    let file = format!("trainset-9.9.9-{}-linux.tar.gz", std::env::consts::ARCH);
    let mut bytes = fs::read(release.join(&file)).unwrap();
    bytes.push(0);
    fs::write(release.join(&file), bytes).unwrap();
    installed.refuses("checksum");

    // Its checksum is right, but it is another program than it is called.
    installed.releases("9.9.9", &says("1.2.3"));
    installed.refuses("is not trainset 9.9.9");

    // A name that would lead elsewhere is no trainset.
    let sum = "0".repeat(64);
    let outside = format!(
        "{sum}  trainset-../../{}-linux.tar.gz\n",
        std::env::consts::ARCH
    );
    fs::write(release.join("SHA256SUMS"), outside).unwrap();
    installed.refuses("has no trainset");

    fs::remove_file(release.join("SHA256SUMS")).unwrap();
    installed.refuses("cannot be downloaded");
}

#[test]
fn an_older_release_stays_where_it_is() {
    let installed = Installed::new();
    installed.machine.up();
    installed.releases("0.0.0", &says("0.0.0"));
    let before = fs::read(&installed.program).unwrap();
    let said = installed.updates();
    assert!(said.contains("Everything is up to date"), "{said}");
    assert!(fs::read(&installed.program).unwrap() == before);
    assert!(installed.backups().is_empty());
}

#[test]
fn newer_components_are_started_after_a_backup() {
    let installed = Installed::new();
    installed.machine.up();
    installed.newer_set();
    let mut said = String::new();
    let restarted = installed.machine.restarted(|| said = installed.updates());
    assert_eq!(restarted.len(), ALL.len(), "{said}");
    assert!(said.contains("0.0.2 instead of 0.0.1"), "{said}");
    let backups = installed.backups();
    assert_eq!(backups.len(), 1);
    assert!(said.contains(&backups[0].display().to_string()), "{said}");
    // It holds what the old ones wrote, and says which they were.
    let about = Command::new("tar")
        .arg("-xOf")
        .arg(&backups[0])
        .arg("backup.json")
        .output()
        .unwrap();
    let about = String::from_utf8(about.stdout).unwrap();
    assert!(
        about.contains("0.0.1") && !about.contains("0.0.2"),
        "{about}"
    );

    // Done once, there is nothing left to do.
    let said = installed.updates();
    assert!(said.contains("Everything is up to date"), "{said}");
    assert_eq!(installed.backups().len(), 1);
}

#[test]
fn one_that_does_not_become_ready_stops_the_update() {
    let installed = Installed::new();
    installed.machine.up();
    let never = [("pointsman", "config: { tracing: { never_ready: x } }")];
    installed.machine.set(&never);
    installed.newer_set();
    let said = installed.update();
    assert!(!said.ok, "{}", said.text);
    let backups = installed.backups();
    assert_eq!(backups.len(), 1, "{}", said.text);
    let kept = format!(
        "The data from before the update is in {}",
        backups[0].display()
    );
    assert!(said.text.contains(&kept), "{}", said.text);
}

#[test]
fn a_component_that_is_not_ready_can_be_updated() {
    let installed = Installed::new();
    let never = [("pointsman", "config: { tracing: { never_ready: x } }")];
    installed.machine.set(&never);
    assert!(!installed.machine.run("up").ok);
    // The newer version is the cure.
    installed.machine.set(&[]);
    installed.newer_set();
    installed.updates();
}

#[test]
fn where_nothing_is_installed_there_is_nothing_to_update() {
    let installed = Installed::new();
    installed.releases("9.9.9", &says("9.9.9"));
    installed.refuses("`trainset up` installs it");
}
