//! Looking at an installation, stopping it and removing it.

mod common;

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;

use common::{Machine, ALL};

/// Every file below a folder, with what it holds.
fn all(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => found.extend(all(&path)),
            false => found.push((path.display().to_string(), fs::read(&path).unwrap())),
        }
    }
    found.sort();
    found
}

#[test]
fn status_tells_how_each_component_is() {
    let machine = Machine::new();
    let said = machine.run("status");
    assert!(!said.ok && said.text.matches("not installed").count() == ALL.len());
    assert!(!machine.path("yard").exists() && !machine.path("home/.config").exists());

    machine.up();
    let said = machine.run("status");
    assert!(said.ok && said.text.matches("  ready").count() == ALL.len());
    assert!(said.text.contains("KiB") && !said.text.contains("trainset plan"));

    machine.is("strangers", true);
    let said = machine.run("status");
    let problem = "not ready: it is not connected to stationmaster";
    assert!(!said.ok && said.text.matches(problem).count() == ALL.len() - 1);
    machine.is("strangers", false);

    machine.kill("goodshed");
    let said = machine.run("status");
    assert!(!said.ok && said.text.matches("does not run").count() == 1);
    assert!(said.text.contains("trainset plan"));
}

#[test]
fn down_stops_everything_until_the_next_up() {
    let machine = Machine::new();
    assert!(machine.run("down").text.contains("Nothing is installed"));
    assert!(!machine.path("yard").exists());
    machine.up();
    let data = all(&machine.path("yard/data"));
    machine.calls();
    assert!(machine.run("down").ok);
    assert!(machine.processes().is_empty());
    // The others may still say something to stationmaster while they stop.
    let calls = machine.calls().into_iter();
    let stopped = calls.filter(|call| call.starts_with("stop "));
    let stopped: Vec<_> = stopped
        .map(|call| call.rsplit('-').next().unwrap().to_string())
        .collect();
    assert_eq!(
        stopped,
        [
            "gatehouse",
            "pointsman",
            "roundhouse",
            "signalbox",
            "logbook",
            "goodshed",
            "stationmaster"
        ]
    );
    assert_eq!(data, all(&machine.path("yard/data")));
    assert!(machine.run("down").ok);
    machine.up();
    assert_eq!(machine.processes().len(), ALL.len());
}

/// Another installation, whose container must not be touched.
fn neighbour(machine: &Machine) -> Machine {
    let path = machine.path("trainset.yaml");
    let other = Machine::new();
    let yaml = fs::read_to_string(other.path("trainset.yaml")).unwrap();
    let mine = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("name: other\n{yaml}")).unwrap();
    machine.up();
    fs::write(&path, mine).unwrap();
    other
}

#[test]
fn remove_keeps_the_data_and_all_that_is_not_its_own() {
    let machine = Machine::new();
    let other = neighbour(&machine);
    let beside = all(&other.path("yard"));
    machine.up();
    assert_eq!(machine.containers().len(), 2 * ALL.len());
    let data = all(&machine.path("yard/data"));
    let said = machine.alone(&["remove"]);
    assert!(said.ok, "{}", said.text);
    assert!(said.text.contains("The data is still in"));
    let left = machine.containers();
    assert!(left.len() == ALL.len() && left.iter().all(|(name, _)| name.contains("-other-")));
    assert_eq!(machine.processes().len(), ALL.len());
    let networks = fs::read_to_string(machine.path("docker/networks.json")).unwrap();
    assert_eq!(networks, "[\"marshalyard-other\"]");
    assert_eq!(beside, all(&other.path("yard")));
    assert_eq!(data, all(&machine.path("yard/data")));
    assert_eq!(fs::read_dir(machine.path("yard")).unwrap().count(), 1);
    // Someone wrote these, so they are not trainset's.
    assert!(machine.path("trainset.yaml").exists());

    machine.up();
    let known = |all: Vec<(String, Vec<u8>)>| {
        let keys = all.into_iter().filter(|(name, _)| name.ends_with(".key"));
        keys.collect::<Vec<_>>()
    };
    assert_eq!(known(data), known(all(&machine.path("yard/data"))));
}

#[test]
fn settings_that_nobody_wrote_are_removed() {
    let machine = Machine::new();
    fs::write(machine.path("trainset.yaml"), trainset::config::TEMPLATE).unwrap();
    // Nothing was ever installed, and this is fine, too. The usual folder must not be there for this.
    if !Path::new("/var/lib/marshalyard").exists() {
        assert!(machine.alone(&["remove"]).ok);
        assert!(!machine.path("trainset.yaml").exists());
    }
}

#[test]
fn data_goes_only_if_someone_types_the_name() {
    let machine = Machine::new();
    machine.up();
    let data = all(&machine.path("yard/data"));
    for said in [
        machine.alone(&["remove", "--data"]),
        machine.typing(&["remove", "--data"], "to go on: ", ""),
        machine.typing(&["remove", "--data"], "to go on: ", "y"),
        machine.typing(&["remove", "--data"], "to go on: ", "Home"),
    ] {
        assert!(!said.ok, "{}", said.text);
        assert_eq!(data, all(&machine.path("yard/data")));
        assert_eq!(machine.processes().len(), ALL.len());
    }
    let said = machine.typing(&["remove", "--data"], "to go on: ", "home");
    assert!(said.ok, "{}", said.text);
    assert!(machine.containers().is_empty());
    assert!(!machine.path("yard").exists() && !machine.path("trainset.yaml").exists());
    // It may be the key to another installation, too.
    assert!(machine
        .path("home/.config/marshalyard/operator.key")
        .exists());
}

#[test]
fn removing_data_names_the_secrets_that_stay() {
    let machine = Machine::new();
    let secrets = machine.path("goodshed.env");
    fs::write(&secrets, "WORD=hush\n").unwrap();
    fs::set_permissions(&secrets, fs::Permissions::from_mode(0o600)).unwrap();
    let named = format!("env_file: '{}'", secrets.display());
    machine.set(&[("goodshed", &named)]);
    machine.up();
    let said = machine.typing(&["remove", "--data"], "to go on: ", "home");
    assert!(said.ok, "{}", said.text);
    assert!(secrets.exists() && !machine.path("trainset.yaml").exists());
    let told = format!("{} is still there", secrets.display());
    assert!(said.text.contains(&told), "{}", said.text);
    assert!(!said.text.contains("hush"));
}

#[test]
fn removing_data_leaves_what_others_put_there() {
    let machine = Machine::new();
    machine.up();
    let yard = machine.path("yard");
    fs::write(yard.join("notes.txt"), "mine").unwrap();
    fs::create_dir(yard.join("data/photos")).unwrap();
    fs::write(yard.join("data/photos/a.jpg"), "mine").unwrap();
    // Someone moved goodshed's files to another disk.
    machine.kill("goodshed");
    let disk = machine.path("disk");
    fs::rename(yard.join("data/goodshed"), &disk).unwrap();
    symlink(&disk, yard.join("data/goodshed")).unwrap();
    machine.up();
    let there = all(&disk);
    let said = machine.typing(&["remove", "--data"], "to go on: ", "home");
    assert!(said.ok, "{}", said.text);
    assert!(said.text.contains(&disk.display().to_string()));
    assert_eq!(all(&disk), there);
    let names = all(&yard).into_iter().map(|(name, _)| name);
    let names: Vec<_> = names
        .map(|name| name.rsplit('/').next().unwrap().to_string())
        .collect();
    assert_eq!(names, ["a.jpg", "notes.txt"]);
}

#[test]
fn a_remove_that_was_cut_off_anywhere_is_finished_by_the_next() {
    let machine = Machine::new();
    machine.up();
    machine.calls();
    assert!(machine.alone(&["remove"]).ok);
    let calls = machine.calls().len();
    assert!(calls > 12, "{calls}");
    for call in 1..=calls {
        machine.up();
        machine.calls();
        let kill = machine.path("docker/kill-after");
        fs::write(&kill, call.to_string()).unwrap();
        assert!(!machine.alone(&["remove"]).ok, "not cut off after {call}");
        fs::remove_file(kill).unwrap();
        let said = machine.alone(&["remove"]);
        assert!(said.ok, "after {call}: {}", said.text);
        assert!(machine.containers().is_empty());
    }
}

#[test]
fn a_token_is_the_owners_and_for_one_component() {
    let machine = Machine::new();
    let said = machine.alone(&["token", "--for", "goodshed"]);
    assert!(!said.ok && said.text.contains("there is no key"));
    assert!(!machine.path("home/.config").exists());
    machine.up();
    assert!(!machine.alone(&["token", "--for", "siding"]).ok);
    for (component, seconds) in [("goodshed", 3600), ("pointsman", 60)] {
        let said = machine.alone(&["token", "--for", component]);
        let read = "import base64, json, sys; print(json.dumps(json.loads(base64.urlsafe_b64decode(sys.argv[1].split('.')[1] + '=='))))";
        let read = Command::new("python3")
            .args(["-c", read, said.text.trim()])
            .output();
        let claims: serde_json::Value = serde_json::from_slice(&read.unwrap().stdout).unwrap();
        assert_eq!(claims["sub"], "stationmaster::account/owner");
        assert!(claims["aud"].to_string().contains(component));
        let (from, to) = (claims["iat"].as_u64(), claims["exp"].as_u64());
        assert_eq!(to.unwrap() - from.unwrap(), seconds);
    }
}

#[test]
fn a_laptop_that_sleeps_when_closed_is_noticed() {
    let sleeps = |files: &[&str]| trainset::manage::sleeps_when_closed(&files.join("\n"));
    // What systemd does if nothing is said.
    assert!(sleeps(&[]));
    assert!(sleeps(&["[Login]", "#HandleLidSwitch=ignore"]));
    assert!(!sleeps(&["[Login]", "HandleLidSwitch=ignore"]));
    assert!(!sleeps(&[
        "HandleLidSwitch=suspend",
        " HandleLidSwitch = lock "
    ]));
    assert!(sleeps(&[
        "HandleLidSwitch=ignore",
        "HandleLidSwitch=hibernate"
    ]));
    // Another setting, for a laptop with a power cable, does not decide alone.
    assert!(sleeps(&["HandleLidSwitchExternalPower=ignore"]));
}
