//! Functions in containers, which are off until someone asks for them.

mod common;

use std::fs;

use common::{Machine, ALL};
use serde_json::{json, Value};
use trainset::config::load;
use trainset::files::Owner;
use trainset::generate::{generate, Generated, Keys};

const ON: (&str, &str) = ("turntable", "enabled: true");

fn made(text: &str) -> Generated {
    let keys = Keys {
        stationmaster: "ab12".into(),
        signalbox: "cd34".into(),
    };
    generate(&load(text).unwrap(), &keys, Owner(65532, 65532)).unwrap()
}

fn config(made: &Generated, name: &str) -> Value {
    let part = made.parts.iter().find(|part| part.name == name).unwrap();
    serde_json::from_str(&part.config).unwrap()
}

#[test]
fn nothing_gets_docker_unless_asked() {
    for text in [
        "",
        "components: { turntable: }",
        "components: { turntable: { memory: 64MiB } }",
        "components: { turntable: { enabled: false, config: { limits: { instances: 2 } } } }",
    ] {
        let made = made(text);
        assert_eq!(made.parts.len(), ALL.len(), "{text}");
        for never in ["docker.sock", "turntable", "way-out"] {
            assert!(!made.compose.contains(never), "{never} with {text}");
        }
        assert!(config(&made, "roundhouse")["turntable"].is_null());
        assert!(made.warnings.is_empty());
    }
}

#[test]
fn only_turntable_gets_docker_and_it_gets_nothing_else() {
    let made = made(
        "{ name: shop, folder: '/a$b', open: { address: a.example, components: [gatehouse] },
           components: { goodshed: { port: 9000 }, turntable: { enabled: true, memory: 64MiB } } }",
    );
    let compose: Value = serde_json::from_str(&made.compose).unwrap();
    let services = compose["services"].as_object().unwrap();
    for (name, service) in services {
        let text = service.to_string();
        let has = |what: &str| text.contains(what);
        assert_eq!(has("docker.sock"), name == "turntable", "{name}");
        let calls_functions =
            ["turntable", "turntable-gate", "roundhouse"].contains(&name.as_str());
        assert_eq!(has("/a$$b/run"), calls_functions, "{name}");
        // Whoever is on this network can be called by the gate.
        assert_eq!(has("way-out"), name == "turntable-gate", "{name}");
        assert!(!has("privileged"), "{name}");
    }
    for name in ["turntable", "turntable-gate"] {
        let service = &services[name];
        assert_eq!(service["user"], "65532:65532");
        assert_eq!(service["read_only"], true);
        assert_eq!(service["cap_drop"], json!(["ALL"]));
        assert_eq!(service["security_opt"], json!(["no-new-privileges:true"]));
        assert_eq!(service["volumes"][0]["read_only"], true);
        assert_eq!(service["mem_limit"], "67108864");
        assert!(service["ports"].is_null(), "{name}");
    }
    assert_eq!(services["turntable"]["network_mode"], "none");
    let gate = &services["turntable-gate"];
    assert_eq!(gate["networks"], json!({ "way-out": {} }));
    assert_eq!(gate["sysctls"]["net.ipv4.ip_forward"], "0");
    assert_eq!(gate["container_name"], "marshalyard-shop-turntable-gate");
    let networks = compose["networks"].as_object().unwrap();
    assert!(networks.contains_key("way-out") && networks.contains_key("default"));
    assert_eq!(networks.len(), 3);

    let own = config(&made, "turntable");
    assert_eq!(own["name"], "marshalyard-shop");
    assert_eq!(own["gate"]["container"], gate["container_name"]);
    assert_eq!(
        own["registries"],
        json!({ "goodshed:8070": "127.0.0.1:9000" })
    );
    assert_eq!(config(&made, "roundhouse")["turntable"], json!({}));
    assert!(made.warnings[0].contains("whose code you trust"));
}

#[test]
fn with_gvisor_it_does_not_warn() {
    let with = |engine: &str| {
        made(&format!(
            "components: {{ turntable: {{ enabled: true, config: {{ engine: {engine} }} }} }}"
        ))
    };
    let gvisor = with("{ runtime: runsc }");
    assert!(gvisor.warnings.is_empty(), "{:?}", gvisor.warnings);
    assert_eq!(config(&gvisor, "turntable")["engine"]["runtime"], "runsc");
    assert_eq!(with("{ runtime: runc }").warnings.len(), 1);
    assert_eq!(with("{}").warnings.len(), 1);
}

#[test]
fn the_gate_is_told_only_what_it_needs() {
    let before = made("components: { turntable: { enabled: true } }");
    let after =
        made("components: { turntable: { enabled: true, config: { limits: { instances: 2 } } } }");
    let hash = |made: &Generated, name: &str| {
        let part = made.parts.iter().find(|part| part.name == name);
        part.unwrap().hash.clone()
    };
    assert_ne!(hash(&before, "turntable"), hash(&after, "turntable"));
    assert_eq!(
        hash(&before, "turntable-gate"),
        hash(&after, "turntable-gate")
    );
    let both = made(
        "components: { turntable: { enabled: true, config: {
           networks: 10.9.0.0/16, gate: { allow_internal: ['http://a:1'] } } } }",
    );
    for name in ["turntable", "turntable-gate"] {
        let config = config(&both, name);
        assert_eq!(config["networks"], "10.9.0.0/16");
        assert_eq!(config["gate"]["allow_internal"], json!(["http://a:1"]));
        assert_eq!(
            config["gate"]["container"],
            "marshalyard-home-turntable-gate"
        );
    }
}

#[test]
fn what_would_open_it_to_others_is_refused() {
    for (settings, problem) in [
        ("port: 1", "turntable.port: it has none"),
        ("manage_port: 1", "turntable.manage_port"),
        ("env_file: /a", "turntable.env_file: it takes none"),
        ("config: { name: a }", "config.name: trainset decides"),
        ("config: { listen: /a }", "config.listen: trainset decides"),
        (
            "config: { engine: { socket: /a } }",
            "config.engine.socket: trainset",
        ),
        ("config: { engine: }", "config.engine: must have"),
        (
            "config: { gate: { container: a } }",
            "gate.container: trainset",
        ),
        ("config: { gate: { listen: /a } }", "gate.listen: trainset"),
        ("config: { gate: }", "config.gate: must have"),
    ] {
        let text = format!("components: {{ turntable: {{ enabled: true, {settings} }} }}");
        let problems = load(&text).expect_err(&text).to_string();
        assert!(
            problems.contains(problem),
            "{problem} is not in: {problems}"
        );
    }
    let refused = |text: &str| load(text).expect_err(text).to_string();
    let alone = "components: { turntable: { enabled: true }, roundhouse: { enabled: false } }";
    assert!(refused(alone).contains("for roundhouse, which is left out"));
    let own = "components: { roundhouse: { config: { turntable: { socket: /a } } } }";
    assert!(refused(own).contains("config.turntable: trainset decides"));
    let on = "open: { address: a.example, components: [turntable] }\ncomponents: { turntable: { enabled: true } }";
    assert!(refused(on).contains("turntable cannot be opened"));
    let long = "a".repeat(100);
    let long = format!("{{ folder: /{long}, components: {{ turntable: {{ enabled: true }} }} }}");
    assert!(refused(&long).contains("folder: its path is too long"));
}

#[test]
fn it_comes_and_goes_and_takes_what_functions_left_with_it() {
    let machine = Machine::new();
    machine.up();
    machine.set(&[ON]);
    let plan = machine.run("plan").text;
    assert!(plan.contains("turntable-gate install"), "{plan}");
    machine.calls();
    // Nothing else is started again.
    let restarted = machine.restarted(|| drop(machine.up()));
    assert_eq!(restarted, ["roundhouse", "turntable", "gate"]);
    let calls = machine.calls();
    let at = |text: &str| calls.iter().position(|call| call.contains(text)).unwrap();
    assert!(at("turntable check") < at("--force-recreate turntable"));
    assert!(at("--force-recreate turntable-gate") < at("--force-recreate roundhouse"));
    assert_eq!(machine.mode("yard/run"), 0o700);
    let plan = machine.run("plan").text;
    assert!(plan.contains("Everything is as the file says"), "{plan}");
    let said = machine.run("status");
    assert!(
        said.ok && said.text.matches("  ready").count() == ALL.len() + 2,
        "{}",
        said.text
    );

    leave_functions(&machine);
    machine.set(&[]);
    machine.up();
    assert_eq!(machine.processes().len(), ALL.len());
    assert_no_functions(&machine);
}

/// A container and a network, as if roundhouse had been killed.
fn leave_functions(machine: &Machine) {
    let path = machine.path("docker/containers.json");
    let mut all: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    // No system has as many, and 0 would be the tests themselves when the machine is cleared.
    let nobody = 99_999_999;
    for name in ["marshalyard-home", "marshalyard-other"] {
        all[format!("function of {name}")] = json!({
            "state": "exited", "pid": nobody, "labels": { "marshalyard.turntable": name },
        });
    }
    fs::write(&path, all.to_string()).unwrap();
    let path = machine.path("docker/networks.json");
    let mut all: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let all = all.as_array_mut().unwrap();
    all.push(json!("functions of marshalyard-home"));
    all.push(json!("functions of marshalyard-other"));
    fs::write(&path, json!(all).to_string()).unwrap();
}

/// None but those of another installation.
#[track_caller]
fn assert_no_functions(machine: &Machine) {
    let left = machine.containers().into_iter().map(|(name, _)| name);
    let left: Vec<_> = left.filter(|name| name.starts_with("function")).collect();
    assert_eq!(left, ["function of marshalyard-other"]);
    let networks = fs::read_to_string(machine.path("docker/networks.json")).unwrap();
    assert!(
        !networks.contains("functions of marshalyard-home"),
        "{networks}"
    );
    assert!(
        networks.contains("functions of marshalyard-other"),
        "{networks}"
    );
}

#[test]
fn down_ends_functions_and_remove_leaves_none() {
    let machine = Machine::new();
    machine.set(&[ON]);
    machine.up();
    leave_functions(&machine);
    machine.calls();
    assert!(machine.run("down").ok);
    let calls = machine.calls();
    let at = |text: &str| calls.iter().position(|call| call.contains(text)).unwrap();
    // It is what ends them, so it has to be there until roundhouse has stopped.
    assert!(at("stop marshalyard-home-roundhouse") < at("stop marshalyard-home-turntable"));
    let ours = "function of marshalyard-home";
    assert!(machine.containers().iter().all(|(name, _)| name != ours));
    machine.up();
    let said = machine.alone(&["remove"]);
    assert!(said.ok, "{}", said.text);
    assert_no_functions(&machine);
    assert!(!machine.path("yard/run").exists());
}

#[test]
fn a_docker_that_is_not_fit_is_named() {
    let machine = Machine::new();
    machine.is("unfit", true);
    machine.set(&[ON]);
    let mut up = machine.command("up");
    let said = up.env("TRAINSET_PATIENCE", "1s").output().unwrap();
    let said = String::from_utf8_lossy(&said.stderr).into_owned();
    assert!(
        said.contains("turntable is not ready after 1 s: Docker 26 is too old"),
        "{said}"
    );
}

#[test]
fn without_gvisor_nothing_is_changed_if_functions_are_to_run_behind_it() {
    let machine = Machine::new();
    machine.up();
    let behind = "enabled: true\n    config: { engine: { runtime: runsc } }";
    machine.set(&[("turntable", behind)]);
    let plan = machine.run("plan").text;
    assert!(plan.contains("gVisor is missing"), "{plan}");
    // Nobody is there to be asked, so it shows what to do.
    let restarted = machine.restarted(|| {
        let said = machine.alone(&["up"]);
        assert!(
            !said.ok && said.text.contains("runsc install"),
            "{}",
            said.text
        );
    });
    assert_eq!(restarted, [""; 0]);
    assert_eq!(machine.processes().len(), ALL.len());

    // One from a package is its owner's.
    let runtimes = json!({ "runsc": { "path": "/usr/bin/runsc" } });
    fs::write(machine.path("docker/runtimes.json"), runtimes.to_string()).unwrap();
    let said = machine.up();
    assert!(!said.contains("gVisor"), "{said}");
    assert_eq!(machine.processes().len(), ALL.len() + 2);
}

#[test]
fn a_mistake_in_its_settings_changes_nothing() {
    let machine = Machine::new();
    machine.up();
    machine.set(&[("turntable", "{ enabled: true, config: { nonsense: 1 } }")]);
    // It is written as a line of its own there.
    let yaml = fs::read_to_string(machine.path("trainset.yaml")).unwrap();
    let yaml = yaml.replace(
        "    version: 0.0.1\n    { enabled: true, config: { nonsense: 1 } }",
        "    enabled: true\n    config: { nonsense: 1 }",
    );
    fs::write(machine.path("trainset.yaml"), yaml).unwrap();
    let before = machine.processes();
    machine.refuses("turntable refuses its settings");
    assert_eq!(machine.processes(), before);
}

#[test]
fn an_up_that_adds_it_and_was_cut_off_anywhere_is_finished_by_the_next() {
    cut_off(&[], &[ON], 2);
}

#[test]
fn an_up_that_removes_it_and_was_cut_off_anywhere_is_finished_by_the_next() {
    cut_off(&[ON], &[], 0);
}

/// From an installation that is there. `count` more than usual run in the end.
fn cut_off(from: &[(&str, &str)], to: &[(&str, &str)], count: usize) {
    let whole = Machine::new();
    whole.set(from);
    whole.up();
    whole.calls();
    whole.set(to);
    whole.up();
    let calls = whole.calls().len();
    assert!(calls > 8, "{calls}");
    std::thread::scope(|scope| {
        for first in 1..=3 {
            scope.spawn(move || {
                for call in (first..=calls).step_by(3) {
                    let machine = Machine::new();
                    machine.set(from);
                    machine.up();
                    if !from.is_empty() {
                        leave_functions(&machine);
                    }
                    machine.calls();
                    machine.set(to);
                    let kill = machine.path("docker/kill-after");
                    fs::write(&kill, call.to_string()).unwrap();
                    assert!(!machine.run("up").ok, "it was not cut off after {call}");
                    fs::remove_file(kill).unwrap();
                    let said = machine.run("up");
                    assert!(said.ok, "after {call}: {}", said.text);
                    assert_eq!(machine.processes().len(), ALL.len() + count, "{call}");
                    if !from.is_empty() {
                        assert_no_functions(&machine);
                    }
                    assert!(machine.run("plan").text.contains("Everything"));
                }
            });
        }
    });
}
