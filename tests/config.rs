//! What `trainset.yaml` can say, and what is made of it.

use serde_json::{json, Value};
use trainset::config::{load, COMPONENTS, TEMPLATE};
use trainset::files::Owner;
use trainset::generate::{differences, generate, set, Generated, Keys};
use trainset::platform::home_of;

/// Others than the tested ones.
const VERSIONS: &str = "roundhouse: { version: 1.0.0 }, pointsman: { version: 1.0.0 }";

#[track_caller]
fn refused(text: &str, reasons: &[&str]) {
    let problems = load(text).expect_err(text).to_string();
    for reason in reasons {
        assert!(problems.contains(reason), "{reason} is not in: {problems}");
    }
}

fn made(text: &str) -> Generated {
    generate(&load(text).unwrap(), &keys(), Owner(65532, 65532)).unwrap()
}

fn keys() -> Keys {
    Keys {
        stationmaster: "ab12".into(),
        signalbox: "cd34".into(),
    }
}

fn config(made: &Generated, name: &str) -> Value {
    let part = made.parts.iter().find(|part| part.name == name).unwrap();
    serde_json::from_str(&part.config).unwrap()
}

#[test]
fn an_empty_file_is_a_whole_platform() {
    // The template is one too, as all of it is a comment.
    for text in ["", "# nothing\n", TEMPLATE] {
        let settings = load(text).unwrap();
        assert_eq!(settings.name, "home");
        assert_eq!(settings.folder.to_str(), Some("/var/lib/marshalyard"));
        let ports = settings.components.iter().map(|one| (one.name, one.port));
        assert!(ports.eq(COMPONENTS));
    }
}

#[test]
fn the_examples_in_the_template_work() {
    let text = TEMPLATE
        .lines()
        .skip(3)
        .filter(|line| line.starts_with('#'));
    let text = text.filter(|line| !line.starts_with("# A function"));
    let text: Vec<&str> = text.map(|line| line.strip_prefix("# ").unwrap()).collect();
    let settings = load(&text.join("\n")).unwrap();
    assert_eq!(settings.components[1].memory, Some(1 << 30));
    let functions = &settings.components[4].config["functions"];
    assert_eq!(functions["resize"]["runtime"], "wasm");
    assert!(settings.components[5].config["routes"].is_array());
}

#[test]
fn mistakes_are_named_together() {
    refused(
        "{ name: My home, folder: here, components: { goodshed: { version: 'a@b', memory: much } } }",
        &["name:", "folder:", "goodshed.version", "goodshed.memory"],
    );
    refused("{ nome: a }", &["nome"]);
    refused("{ name: -a }", &["name: must start"]);
    refused("{ folder: / }", &["folder:"]);
    refused(
        "{ components: { siding: {} } }",
        &["siding: there is no such"],
    );
    refused("{ components: { goodshed: { ports: 1 } } }", &["ports"]);
    refused("{ components: { goodshed: { port: 0 } } }", &["from 1"]);
    refused(
        "{ components: { goodshed: { port: 8080 } } }",
        &["8080 already"],
    );
    refused(
        "{ components: { goodshed: { env_file: a.env } } }",
        &["whole path"],
    );
    refused(
        "{ components: { goodshed: { config: [a] } } }",
        &["config: must have"],
    );
    refused(
        "{ components: { stationmaster: { enabled: false } } }",
        &["the others need it"],
    );
    // Better than doing less than it says.
    refused("{ open: { tls: own } }", &["open:"]);
    refused(
        "{ backup: { keep: 0 } }",
        &["backup.keep: must be 1 or more"],
    );
    refused("{ backup: { every: day } }", &["every"]);
    let kept = |yaml| load(yaml).unwrap().keep;
    assert_eq!((kept("{}"), kept("{ backup: { keep: 2 } }")), (5, 2));
}

#[test]
fn what_trainset_decides_cannot_be_set() {
    for (config, field) in [
        ("server: { listen: '0.0.0.0:1' }", "server.listen"),
        ("storage: { path: /tmp }", "storage.path"),
        ("stationmaster: { url: 'http://a' }", "stationmaster.url"),
        (
            "stationmaster: { max_age: 1d, public_key: a }",
            "stationmaster.public_key",
        ),
        // These would remove the section, and what trainset sets in it.
        ("server:", "server"),
        ("storage: none", "storage"),
        ("stationmaster:", "stationmaster"),
    ] {
        let text = format!("components:\n  goodshed:\n    config:\n      {config}\n");
        refused(&text, &[&format!("components.goodshed.config.{field}: ")]);
    }
}

#[test]
fn sections_are_merged_and_anything_else_is_replaced() {
    let made = made(
        "components:
  goodshed: { config: { server: { x: 1 }, limits: { tenant: 20GiB } } }
  roundhouse:
    version: 1.0.0
    config: { registries: { other: {} }, functions: { f: { runtime: wasm } } }
  pointsman: { version: 1.0.0, config: { routes: [{ match: {}, to: [a] }] } }
",
    );
    let goodshed = config(&made, "goodshed");
    assert_eq!(
        goodshed["server"],
        json!({"listen": "0.0.0.0:8070", "x": 1})
    );
    assert_eq!(goodshed["limits"], json!({"tenant": "20GiB"}));
    let there = json!({"url": "http://stationmaster:8060", "public_key": "ab12"});
    assert_eq!(goodshed["stationmaster"], there);
    let roundhouse = config(&made, "roundhouse");
    let registries = roundhouse["registries"].as_object().unwrap();
    assert!(registries.keys().eq(["goodshed:8070", "other"]));
    assert_eq!(config(&made, "pointsman")["routes"][0]["to"], json!(["a"]));
    assert!(config(&made, "stationmaster")["stationmaster"].is_null());
}

#[test]
fn how_old_the_policies_may_be_can_be_set() {
    let made = made("{ components: { goodshed: { config: { stationmaster: { max_age: 1d } } } } }");
    let there = json!({"url": "http://stationmaster:8060", "public_key": "ab12", "max_age": "1d"});
    assert_eq!(config(&made, "goodshed")["stationmaster"], there);
}

#[test]
fn roundhouse_takes_its_functions_from_signalbox_or_from_the_file() {
    let told = made("");
    let roundhouse = config(&told, "roundhouse");
    let there = json!({"url": "http://signalbox:8050", "public_key": "cd34"});
    assert_eq!(roundhouse["signalbox"], there);
    // It refuses both at once.
    assert!(roundhouse["functions"].is_null());
    assert_eq!(
        config(&told, "signalbox")["stationmaster"]["public_key"],
        "ab12"
    );

    // Those that someone wrote go on running, also after an upgrade.
    for written in [
        "functions: {}",
        "functions: { f: { runtime: wasm } }",
        "tenants: { shop: { functions: {} } }",
    ] {
        let made = made(&format!(
            "{{ components: {{ roundhouse: {{ config: {{ {written} }} }} }} }}"
        ));
        let roundhouse = config(&made, "roundhouse");
        assert!(roundhouse["signalbox"].is_null(), "{written}");
        assert!(roundhouse["functions"].is_object(), "{written}");
        let warnings = made.warnings.join("\n");
        assert!(
            warnings.contains("declared with yard do not run"),
            "{written}"
        );
    }

    let without = made("{ components: { signalbox: { enabled: false } } }");
    let roundhouse = config(&without, "roundhouse");
    assert!(roundhouse["signalbox"].is_null());
    assert_eq!(roundhouse["functions"], json!({}));
    assert!(without.warnings.is_empty());
    refused(
        "{ components: { roundhouse: { config: { signalbox: { url: 'http://a' } } } } }",
        &["roundhouse.config.signalbox: trainset decides this"],
    );
}

#[test]
fn pointsman_takes_its_destinations_from_signalbox_or_from_the_file() {
    let told = made("");
    let pointsman = config(&told, "pointsman");
    let there = json!({"url": "http://signalbox:8050", "public_key": "cd34"});
    assert_eq!(pointsman["signalbox"], there);
    // It refuses both at once.
    assert!(pointsman["destinations"].is_null());
    assert!(pointsman["routes"].is_null());
    assert!(told.warnings.is_empty());

    // Limits are not said by yard, so they leave it told.
    let limited = made("{ components: { pointsman: { config: { limits: {} } } } }");
    assert_eq!(config(&limited, "pointsman")["signalbox"], there);

    // Those that someone wrote go on being delivered to, also after an upgrade.
    for written in [
        "destinations: {}",
        "routes: []",
        "destinations: { a: { url: 'http://a' } }, routes: [{ match: { type: t }, to: [a] }]",
        "tenants: { shop: { destinations: {}, routes: [] } }",
    ] {
        let made = made(&format!(
            "{{ components: {{ pointsman: {{ config: {{ {written} }} }} }} }}"
        ));
        let pointsman = config(&made, "pointsman");
        assert!(pointsman["signalbox"].is_null(), "{written}");
        // It refuses a file that only forgot them.
        assert!(pointsman["destinations"].is_object(), "{written}");
        assert!(pointsman["routes"].is_array(), "{written}");
        let warnings = made.warnings.join("\n");
        assert!(
            warnings.contains("subscriptions that are declared with yard do not"),
            "{written}: {warnings}"
        );
    }

    let without = made("{ components: { signalbox: { enabled: false } } }");
    let pointsman = config(&without, "pointsman");
    assert!(pointsman["signalbox"].is_null());
    assert_eq!(pointsman["destinations"], json!({}));
    assert_eq!(pointsman["routes"], json!([]));
    assert!(without.warnings.is_empty());
    refused(
        "{ components: { pointsman: { config: { signalbox: { url: 'http://a' } } } } }",
        &["pointsman.config.signalbox: trainset decides this"],
    );
}

#[test]
fn containers_are_shut_in() {
    let made = made(&format!(
        "{{ folder: '/a$b', components: {{ goodshed: {{ port: 9000, memory: 1GiB }}, {VERSIONS} }} }}"
    ));
    let compose: Value = serde_json::from_str(&made.compose).unwrap();
    assert_eq!(compose["name"], "marshalyard-home");
    for (name, port) in COMPONENTS {
        let service = &compose["services"][name];
        let outside = if name == "goodshed" { 9000 } else { port };
        assert_eq!(
            service["ports"],
            json!([format!("127.0.0.1:{outside}:{port}")])
        );
        assert_eq!(service["user"], "65532:65532");
        assert_eq!(service["read_only"], true);
        assert_eq!(service["cap_drop"], json!(["ALL"]));
        assert_eq!(service["logging"]["driver"], "local");
        // Docker's usual 1024 would let pointsman serve only 480 connections at once.
        assert_eq!(service["ulimits"]["nofile"], 65536);
        assert_eq!(service["volumes"][0]["read_only"], true);
        // Compose would take `$b` for a variable.
        let data = format!("/a$$b/data/{name}");
        assert_eq!(service["volumes"][1]["source"], json!(data));
    }
    assert_eq!(compose["services"]["goodshed"]["mem_limit"], "1073741824");
}

#[test]
fn tested_versions_are_named_by_digest_and_others_come_with_a_warning() {
    let made = made(&format!("{{ components: {{ {VERSIONS} }} }}"));
    let tested = set().unwrap()["goodshed"].clone();
    let image = format!(
        "ghcr.io/marshalyard/goodshed:{}@{}",
        tested.version, tested.digest
    );
    assert_eq!(made.parts[1].image, image);
    assert_eq!(made.parts[4].image, "ghcr.io/marshalyard/roundhouse:1.0.0");
    assert_eq!(made.warnings.len(), 2, "{:?}", made.warnings);
    // Naming the tested one changes nothing.
    let same = load(&format!(
        "{{ components: {{ goodshed: {{ version: {} }}, {VERSIONS} }} }}",
        tested.version
    ));
    let same = generate(&same.unwrap(), &keys(), Owner(65532, 65532)).unwrap();
    assert_eq!(same.compose, made.compose);
}

#[test]
fn the_set_has_every_component_with_a_digest() {
    let set = set().unwrap();
    assert!(COMPONENTS.iter().all(|(name, _)| set.contains_key(*name)));
    assert_eq!(set.len(), COMPONENTS.len());
    for (name, tested) in set {
        let digits = tested.digest.strip_prefix("sha256:").unwrap();
        assert!(digits.len() == 64 && !tested.version.is_empty(), "{name}");
    }
}

#[test]
fn a_difference_is_named_without_its_value() {
    let old = r#"{"a": {"token": "secret", "b": 1}, "c": [1]}"#;
    let new = r#"{"a": {"token": "other", "b": 1}, "c": [2], "d": 1}"#;
    assert_eq!(differences(old, new), ["a.token", "c", "d"]);
    assert!(differences(old, old).is_empty());
}

#[test]
fn the_home_of_whoever_used_sudo_is_found() {
    let accounts = "root:x:0:0::/root:/bin/sh\nmira:x:1000:1000:Mira:/home/mira:/bin/sh\n";
    assert_eq!(home_of(accounts, 1000), Some("/home/mira".into()));
    assert_eq!(home_of(accounts, 1001), None);
}

/// Those that send their lines to logbook. signalbox is told differently, and logbook knows.
const SENDERS: [&str; 4] = ["stationmaster", "goodshed", "roundhouse", "pointsman"];

#[test]
fn every_component_sends_its_lines_to_logbook() {
    let told = made("");
    let there = json!({"url": "http://logbook:8030"});
    for name in SENDERS {
        assert_eq!(config(&told, name)["logbook"], there, "{name}");
    }
    let logbook = config(&told, "logbook");
    assert_eq!(logbook["server"]["listen"], "0.0.0.0:8030");
    assert_eq!(logbook["storage"]["path"], "/var/lib/logbook");
    assert_eq!(logbook["stationmaster"]["public_key"], "ab12");

    let without = made("{ components: { logbook: { enabled: false } } }");
    for name in SENDERS {
        assert!(config(&without, name)["logbook"].is_null(), "{name}");
    }
    assert!(without.parts.iter().all(|part| part.name != "logbook"));
}

#[test]
fn where_a_component_sends_lines_cannot_be_set() {
    // With or without a logbook, as trainset connects the two.
    for (logbook, name) in ["", "logbook: { enabled: false }, "]
        .into_iter()
        .flat_map(|logbook| SENDERS.map(|name| (logbook, name)))
    {
        refused(
            &format!(
                "{{ components: {{ {logbook}{name}: {{ config: {{ logbook: {{ url: 'http://a' }} }} }} }} }}"
            ),
            &[&format!("{name}.config.logbook: trainset decides this")],
        );
    }
}

#[test]
fn backups_leave_the_logs_out_unless_asked() {
    assert!(!load("").unwrap().backs_up_logs);
    assert!(load("{ backup: { logs: true } }").unwrap().backs_up_logs);
}

#[test]
fn signalbox_is_told_where_logbook_is_to_ask_how_it_is() {
    let there = json!("http://logbook:8030");
    assert_eq!(config(&made(""), "signalbox")["logbook"], there);
    // One that is left out would never be ready, so it is not named.
    let without = made("{ components: { logbook: { enabled: false } } }");
    assert!(config(&without, "signalbox")["logbook"].is_null());
}
