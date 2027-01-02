//! Setting a machine up and changing it, with the tests' own Docker.

mod common;

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use common::*;

#[test]
fn one_command_sets_everything_up_and_a_second_changes_nothing() {
    let machine = Machine::new();
    let said = machine.up();
    for name in ALL {
        assert!(said.contains(name), "{said}");
    }
    assert!(said.contains("home/.config/marshalyard/operator.key"));
    assert_eq!(machine.processes().len(), ALL.len());

    let calls = machine.calls();
    let first = |text: &str| calls.iter().position(|call| call.contains(text)).unwrap();
    let last = |text: &str| calls.iter().rposition(|call| call.contains(text)).unwrap();
    // All images, then all checks, and only then the first start.
    assert!(last("pull") < first(" check "));
    assert!(last("goodshed check ") < first("operator add"));
    assert!(first("operator add") < first(" up "));

    let before = machine.path("yard/generated/compose.yaml");
    let before = fs::read_to_string(before).unwrap();
    assert_eq!(machine.restarted(|| drop(machine.up())), [""; 0]);
    let calls = machine.calls();
    let changes = |call: &String| !call.starts_with("ps") && !call.starts_with("info");
    let changes: Vec<_> = calls.iter().filter(|call| changes(call)).collect();
    assert_eq!(changes, ["compose version"]);
    let after = fs::read_to_string(machine.path("yard/generated/compose.yaml"));
    assert_eq!(after.unwrap(), before);
    assert!(machine.run("plan").text.starts_with("Everything is as"));
}

#[test]
fn keys_and_settings_are_for_nobody_else() {
    let machine = Machine::new();
    machine.up();
    for name in ALL {
        assert_eq!(machine.mode(&format!("yard/data/{name}")), 0o700);
        let config = match name {
            "gatehouse" => "yard/generated/gatehouse/config.yaml".to_string(),
            name => format!("yard/generated/{name}.yaml"),
        };
        assert_eq!(machine.mode(&config) & 0o007, 0);
    }
    assert_eq!(
        machine.mode("yard/data/stationmaster/stationmaster.key"),
        0o600
    );
    assert_eq!(machine.mode("yard/data/pointsman/identity.key"), 0o600);
    assert_eq!(machine.mode("home/.config/marshalyard/operator.key"), 0o600);
    assert_eq!(machine.mode("yard/generated/compose.yaml") & 0o007, 0);
    assert!(!machine.path("yard/next").exists());
}

#[test]
fn a_plan_changes_nothing() {
    let machine = Machine::new();
    let said = machine.run("plan");
    assert!(said.ok, "{}", said.text);
    assert_eq!(
        said.text.matches("install 0.0.1").count(),
        ALL.len(),
        "{}",
        said.text
    );
    assert!(!machine.path("yard").exists());
    assert!(!machine.path("home/.config").exists());
    let calls = machine.calls();
    let reads = |call: &String| {
        ["info", "compose version", "ps"]
            .iter()
            .any(|r| call.starts_with(r))
    };
    assert!(calls.iter().all(reads), "{calls:?}");
}

#[test]
fn one_setting_restarts_one_component() {
    let machine = Machine::new();
    machine.up();
    machine.set(&[("goodshed", "config: { limits: { tenant: 20GiB } }")]);
    let plan = machine.run("plan").text;
    assert!(
        plan.contains("goodshed       restart with a change of limits"),
        "{plan}"
    );
    assert!(
        !plan.contains("20GiB") && !plan.contains("roundhouse     "),
        "{plan}"
    );
    let restarted = machine.restarted(|| drop(machine.up()));
    assert_eq!(restarted, ["goodshed"]);
    let limits = &machine.generated("goodshed.yaml")["limits"];
    assert_eq!(limits["tenant"], "20GiB");

    machine.set(&[("goodshed", "memory: 1GiB")]);
    assert_eq!(machine.restarted(|| drop(machine.up())), ["goodshed"]);
    machine.set(&[("goodshed", "memory: 2GiB")]);
    let plan = machine.run("plan").text;
    assert!(plan.contains("other settings of its container"), "{plan}");
}

#[test]
fn the_order_of_settings_changes_nothing() {
    let machine = Machine::new();
    machine.up();
    let config = "config: { limits: { tenant: 20GiB, layer: 1GiB }, log: { b: 1, a: 2 } }";
    machine.set(&[("goodshed", config)]);
    assert_eq!(machine.restarted(|| drop(machine.up())), ["goodshed"]);
    let config = "config: { log: { a: 2, b: 1 }, limits: { layer: 1GiB, tenant: 20GiB } }";
    machine.set(&[("goodshed", config)]);
    assert_eq!(machine.restarted(|| drop(machine.up())), [""; 0]);
    let plan = machine.run("plan").text;
    assert!(plan.starts_with("Everything is as"), "{plan}");
}

#[test]
fn if_one_refuses_its_settings_nothing_is_changed() {
    let machine = Machine::new();
    machine.up();
    let before = fs::read_to_string(machine.path("yard/generated/compose.yaml")).unwrap();
    machine.set(&[
        ("goodshed", "config: { limits: { tenant: 20GiB } }"),
        ("pointsman", "config: { nonsense: 1 }"),
    ]);
    let restarted = machine.restarted(|| {
        machine.refuses("pointsman refuses its settings");
        machine.refuses("nonsense");
    });
    assert!(restarted.is_empty());
    let after = fs::read_to_string(machine.path("yard/generated/compose.yaml"));
    assert_eq!(after.unwrap(), before);
    assert!(machine.generated("goodshed.yaml")["limits"].is_null());
    assert!(!machine.path("yard/next").exists());
}

#[test]
fn without_a_network_nothing_stops() {
    let machine = Machine::new();
    machine.up();
    machine.is("offline", true);
    let yaml = fs::read_to_string(machine.path("trainset.yaml")).unwrap();
    fs::write(
        machine.path("trainset.yaml"),
        yaml.replace("0.0.1", "0.0.2"),
    )
    .unwrap();
    assert!(machine
        .run("plan")
        .text
        .contains("restart with 0.0.2 instead of 0.0.1"));
    let restarted = machine.restarted(|| {
        machine.refuses("cannot fetch ghcr.io/marshalyard/stationmaster:0.0.2");
    });
    assert!(restarted.is_empty());
    machine.is("offline", false);
    assert_eq!(machine.restarted(|| drop(machine.up())).len(), ALL.len());
    // Images that are there need no network.
    machine.is("offline", true);
    machine.kill("goodshed");
    machine.up();
}

#[test]
fn what_is_broken_is_repaired() {
    let machine = Machine::new();
    machine.up();
    machine.kill("roundhouse");
    assert!(machine.run("plan").text.contains("roundhouse     start"));
    assert_eq!(machine.restarted(|| drop(machine.up())), ["roundhouse"]);

    let file = machine.path("yard/generated/goodshed.yaml");
    fs::write(&file, "{}").unwrap();
    assert!(machine.run("plan").text.contains("changed by hand"));
    assert_eq!(machine.restarted(|| drop(machine.up())), ["goodshed"]);
    fs::remove_file(&file).unwrap();
    assert_eq!(machine.restarted(|| drop(machine.up())), ["goodshed"]);

    // A new key of the owner, who is then unknown.
    let key = machine.path("home/.config/marshalyard/operator.key");
    fs::remove_file(key).unwrap();
    assert_eq!(machine.restarted(|| drop(machine.up())), ["stationmaster"]);
    // A component with a new key is told to stationmaster.
    fs::remove_file(machine.path("yard/data/pointsman/identity.key")).unwrap();
    machine.kill("pointsman");
    machine.up();
    // All that stationmaster knew.
    machine.kill("stationmaster");
    for file in fs::read_dir(machine.path("yard/data/stationmaster")).unwrap() {
        let path = file.unwrap().path();
        if path.to_str().unwrap().contains(".db") {
            fs::remove_file(path).unwrap();
        }
    }
    if ALL.iter().all(|name| !is_real(name)) {
        // The real ones rightly keep their copy, and wait for `stationmaster accept`.
        machine.up();
    }
}

#[test]
fn an_up_that_was_cut_off_anywhere_is_finished_by_the_next() {
    let whole = Machine::new();
    whole.up();
    let calls = whole.calls().len();
    assert!(calls > 15, "{calls}");
    std::thread::scope(|scope| {
        for first in 1..=3 {
            scope.spawn(move || {
                for call in (first..=calls).step_by(3) {
                    let machine = Machine::new();
                    let kill = machine.path("docker/kill-after");
                    fs::write(&kill, call.to_string()).unwrap();
                    assert!(!machine.run("up").ok, "it was not cut off after {call}");
                    fs::remove_file(kill).unwrap();
                    let said = machine.run("up");
                    assert!(said.ok, "after {call}: {}", said.text);
                    assert_eq!(machine.processes().len(), ALL.len(), "after {call}");
                    assert!(machine.run("plan").text.starts_with("Everything"));
                }
            });
        }
    });
}

#[test]
fn a_component_can_be_left_out_and_come_back_with_its_data() {
    let machine = Machine::new();
    machine.up();
    machine.set(&[("goodshed", "enabled: false")]);
    let plan = machine.run("plan").text;
    assert!(
        plan.contains("goodshed       stop and remove; its data stays"),
        "{plan}"
    );
    machine.up();
    assert_eq!(machine.processes().len(), ALL.len() - 1);
    // roundhouse is not told of a registry that is not there.
    assert!(machine.generated("roundhouse.yaml")["registries"].is_null());
    assert!(machine.path("yard/data/goodshed/identity.key").exists());
    machine.set(&[]);
    machine.up();
    assert_eq!(machine.processes().len(), ALL.len());
}

#[test]
fn functions_are_checked_once_goodshed_can_hand_them_out() {
    if is_real("roundhouse") {
        // It would really fetch the code.
        return;
    }
    let with_function = (
        "roundhouse",
        "config: { functions: { f: { runtime: wasm } } }",
    );
    let machine = Machine::new();
    machine.set(&[with_function]);
    machine.up();
    let calls = machine.calls();
    let at = |text: &str| calls.iter().position(|call| call.contains(text)).unwrap();
    assert!(at("--force-recreate goodshed") < at("roundhouse check"));

    // goodshed runs already, and has never heard of this roundhouse.
    let machine = Machine::new();
    machine.set(&[("roundhouse", "enabled: false")]);
    machine.up();
    machine.set(&[with_function]);
    machine.up();
    assert_eq!(machine.processes().len(), ALL.len());
}

#[test]
fn a_component_that_is_not_ready_stops_it_there() {
    if is_real("goodshed") {
        return;
    }
    let machine = Machine::new();
    machine.set(&[("goodshed", "config: { tracing: { never_ready: 1 } }")]);
    let said = machine
        .command("up")
        .env("TRAINSET_PATIENCE", "1s")
        .output();
    let said = Said::from(said.unwrap());
    assert!(!said.ok);
    assert!(said
        .text
        .contains("goodshed is not ready after 1 s: it answers 503"));
    assert!(
        said.text.contains("goodshed plays"),
        "its log: {}",
        said.text
    );
    let names = machine.processes().into_iter().map(|(name, _)| name);
    assert!(names.eq(["stationmaster", "goodshed"]));
}

#[test]
fn a_component_that_cannot_reach_stationmaster_is_not_ready() {
    if is_real("goodshed") {
        return;
    }
    let machine = Machine::new();
    machine.is("strangers", true);
    let up = machine
        .command("up")
        .env("TRAINSET_PATIENCE", "1s")
        .output();
    let said = Said::from(up.unwrap());
    let problem = "goodshed is not ready after 1 s: it is not connected to stationmaster";
    assert!(!said.ok && said.text.contains(problem), "{}", said.text);
    machine.is("strangers", false);
    machine.up();
}

#[test]
fn a_taken_port_is_noticed_before_anything_starts() {
    let machine = Machine::new();
    let port = machine.port("pointsman");
    let _other = TcpListener::bind(("127.0.0.1", port)).unwrap();
    machine.refuses(&format!("port {port} is taken"));
    machine.refuses("components.pointsman.port");
    assert!(machine.processes().is_empty());
}

#[test]
fn data_is_not_left_behind_by_accident() {
    let machine = Machine::new();
    machine.up();
    let elsewhere = format!("folder: '{}'\n", machine.path("other").display());
    machine.write(&elsewhere, &[]);
    machine.refuses("folder: the components that run have their data in");
    assert!(!machine.path("other/data").exists());
    let renamed = format!("name: work\nfolder: '{}'\n", machine.path("yard").display());
    machine.write(&renamed, &[]);
    machine.refuses("name: this folder belongs to the installation home");
}

#[test]
fn secrets_stay_in_their_file() {
    let machine = Machine::new();
    let file = machine.path("a.env");
    let set = |mode| {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    };
    let setting = format!("env_file: '{}'", file.display());
    machine.set(&[("goodshed", &setting)]);
    machine.refuses("a.env");
    fs::write(&file, "WORD=hush\n").unwrap();
    set(0o640);
    machine.refuses("others can read");
    set(0o600);
    machine.up();
    fs::write(&file, "WORD=whisper\n").unwrap();
    let said = machine.run("plan").text;
    assert!(
        said.contains("goodshed") && !said.contains("whisper"),
        "{said}"
    );
    assert_eq!(machine.restarted(|| drop(machine.up())), ["goodshed"]);
    let calls = machine.calls().join("\n");
    assert!(!calls.contains("hush") && !calls.contains("whisper"));
    for file in ["compose.yaml", "goodshed.yaml"] {
        let text = machine.generated(file).to_string();
        assert!(!text.contains("whisper"), "{text}");
    }
}

#[test]
fn only_one_can_change_it_at_a_time() {
    let machine = Machine::new();
    machine.up();
    let lock = fs::File::open(machine.path("yard/lock")).unwrap();
    lock.lock().unwrap();
    machine.refuses("another trainset is changing this");
    drop(lock);
    machine.up();
}

#[test]
fn a_docker_that_is_missing_or_silent_is_named() {
    let machine = Machine::new();
    machine.is("down", true);
    machine.refuses("Docker does not answer");
    machine.refuses("Cannot connect to the Docker daemon");
    let said = machine.command("up").env("PATH", "/nowhere").output();
    assert!(Said::from(said.unwrap()).text.contains("Docker is missing"));
    assert!(!machine.path("yard").exists());
}

#[test]
fn it_warns_if_docker_does_not_start_with_the_machine() {
    let machine = Machine::new();
    let folder = machine.path("home/bin");
    fs::create_dir(&folder).unwrap();
    let path = folder.join("systemctl");
    fs::write(&path, "#!/bin/sh\n[ -e \"$HOME/enabled\" ]\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let run = || {
        let mut command: Command = machine.command("up");
        let old = command.get_envs().find(|(name, _)| *name == "PATH");
        let old = old.unwrap().1.unwrap().to_str().unwrap().to_string();
        command.env("PATH", format!("{}:{old}", folder.display()));
        Said::from(command.output().unwrap()).text
    };
    assert!(run().contains("Docker does not start with this machine"));
    fs::write(machine.path("home/enabled"), "").unwrap();
    assert!(!run().contains("Docker does not start"));
}

#[test]
fn it_is_used_right_or_says_how() {
    let machine = Machine::new();
    let said = machine.run("upp");
    assert!(!said.ok && said.text.contains("usage:"));
    assert!(machine.run("--version").text.starts_with("trainset "));
}
