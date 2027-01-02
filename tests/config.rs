//! What `trainset.yaml` can say, and what is made of it.

use std::os::unix::fs::PermissionsExt;

use serde_json::{json, Value};
use trainset::config::{load, Tls, COMPONENTS, TEMPLATE};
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
fn gatehouse_takes_its_routes_from_signalbox_or_from_the_file() {
    let told = made("");
    let there = json!({"url": "http://signalbox:8050", "public_key": "cd34"});
    assert_eq!(config(&told, "gatehouse")["signalbox"], there);

    // yard does not say these, so they leave it told.
    for own in ["domain: yard.example", "defaults: { timeout: 5s }"] {
        let made = made(&format!(
            "{{ components: {{ gatehouse: {{ config: {{ {own} }} }} }} }}"
        ));
        assert_eq!(config(&made, "gatehouse")["signalbox"], there, "{own}");
        assert!(made.warnings.is_empty(), "{own}");
    }

    // Those that someone wrote are still served, also after an upgrade. It refuses both at once.
    for written in [
        "hosts: {}",
        "hosts: { shop.example: { tenant: default } }",
        "tenants: { shop: { routes: {} } }",
    ] {
        let made = made(&format!(
            "{{ components: {{ gatehouse: {{ config: {{ {written} }} }} }} }}"
        ));
        assert!(
            config(&made, "gatehouse")["signalbox"].is_null(),
            "{written}"
        );
        let warnings = made.warnings.join("\n");
        assert!(
            warnings.contains("declared with yard are not served"),
            "{written}: {warnings}"
        );
    }

    let without = made("{ components: { signalbox: { enabled: false } } }");
    assert!(config(&without, "gatehouse")["signalbox"].is_null());
    assert!(without.warnings.is_empty());
    refused(
        "{ components: { gatehouse: { config: { signalbox: { url: 'http://a' } } } } }",
        &["gatehouse.config.signalbox: trainset decides this"],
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
        let mut ports = vec![format!("127.0.0.1:{outside}:{port}")];
        // gatehouse keeps health and metrics apart from what clients reach.
        if name == "gatehouse" {
            ports.push("127.0.0.1:8041:8041".into());
        }
        assert_eq!(service["ports"], json!(ports));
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
    // And the proxy that `open` starts, and turntable.
    assert!(set.contains_key("proxy") && set.contains_key("turntable"));
    assert_eq!(set.len(), COMPONENTS.len() + 2);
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

fn part<'a>(made: &'a Generated, name: &str) -> &'a trainset::generate::Part {
    made.parts.iter().find(|part| part.name == name).unwrap()
}

const OPEN: &str = "open: { address: yard.example }";

#[test]
fn nothing_is_opened_unless_asked() {
    assert!(load("").unwrap().open.is_none());
    let made = made("");
    assert!(made.parts.iter().all(|part| part.name != "proxy"));
    assert!(!made.compose.contains("0.0.0.0") && !made.compose.contains("\"443:443\""));
}

#[test]
fn goodshed_and_pointsman_are_opened_unless_said() {
    let open = load(OPEN).unwrap().open.unwrap();
    assert_eq!(open.address, "yard.example");
    assert_eq!(open.tls, Tls::Own);
    let opened: Vec<_> = open
        .components
        .iter()
        .map(|one| (one.name, one.port))
        .collect();
    assert_eq!(opened, [("goodshed", 8443), ("pointsman", 443)]);

    let text = "open: { address: yard.example, components: [stationmaster], ports: { stationmaster: 9000 } }";
    let open = load(text).unwrap().open.unwrap();
    let opened: Vec<_> = open
        .components
        .iter()
        .map(|one| (one.name, one.port))
        .collect();
    assert_eq!(opened, [("stationmaster", 9000)]);

    // One that is left out is not opened by default.
    let text = format!("{OPEN}\ncomponents: {{ goodshed: {{ enabled: false }} }}");
    assert_eq!(load(&text).unwrap().open.unwrap().components.len(), 1);
}

#[test]
fn what_cannot_be_opened_is_refused() {
    refused("open: {}", &["open.address"]);
    for address in [
        "192.168.1.2",
        "https://yard.example",
        "yard.example:443",
        "a b",
        "::1",
    ] {
        let text = format!("open: {{ address: '{address}' }}");
        refused(&text, &["open.address: must be a name"]);
    }
    refused(
        "open: { address: yard.example, components: [] }",
        &["open.components"],
    );
    refused(
        "open: { address: yard.example, components: [roundhouse, signalbox, logbook] }",
        &[
            "roundhouse cannot be opened",
            "signalbox cannot be opened",
            "logbook cannot be opened",
        ],
    );
    refused(
        "open: { address: yard.example, components: [goodshed] }\ncomponents: { goodshed: { enabled: false } }",
        &["goodshed is left out"],
    );
    refused(
        "open: { address: yard.example, ports: { pointsman: 8443 } }",
        &["8443 already"],
    );
    // A port of this machine alone cannot be open to all, too.
    refused(
        "open: { address: yard.example, ports: { pointsman: 8080 } }",
        &["8080 already"],
    );
    refused(
        "open: { address: yard.example, ports: { pointsman: 0 } }",
        &["open.ports.pointsman"],
    );
    refused(
        "open: { address: yard.example, ports: { logbook: 9000 } }",
        &["open.ports.logbook"],
    );
    refused("open: { address: yard.example, tls: none }", &["tls"]);
    refused(
        "open: { address: yard.example, tls: { cert: a.pem, key: /k.pem } }",
        &["open.tls.cert"],
    );
    refused(
        "open: { address: yard.example, nonsense: 1 }",
        &["nonsense"],
    );
}

#[test]
fn a_certificate_from_the_internet_needs_a_public_name_and_port_443() {
    assert!(load("open: { address: yard.example.com, tls: acme }").is_ok());
    for address in [
        "yard",
        "yard.internal",
        "yard.local",
        "yard.home.arpa",
        "x.localhost",
    ] {
        let text = format!("open: {{ address: {address}, tls: acme }}");
        refused(&text, &["open.address: nobody gives a certificate"]);
    }
    let text = "open: { address: yard.example.com, tls: acme, components: [goodshed] }";
    refused(text, &["port 443"]);
}

#[test]
fn the_proxy_passes_on_only_what_is_meant_for_others() {
    let text = "open: { address: yard.example, components: [stationmaster, goodshed, pointsman] }";
    let made = made(text);
    let proxy = part(&made, "proxy");
    let caddy = &proxy.config;
    for said in [
        "yard.example:443",
        "yard.example:8443",
        "yard.example:8444",
        "tls internal",
        "admin off",
        "protocols h1 h2",
        "reverse_proxy pointsman:8080",
        "reverse_proxy goodshed:8070",
        "reverse_proxy stationmaster:8060",
        "path /events /tenants/*/events",
        "path /v2/*",
        "path /v1/*",
        "respond 404",
    ] {
        assert!(caddy.contains(said), "{said} is not in:\n{caddy}");
    }
    for never in ["roundhouse", "logbook", "signalbox", "metrics"] {
        assert!(!caddy.contains(never), "{caddy}");
    }
    assert!(
        proxy.image.starts_with("docker.io/library/caddy:") && proxy.image.contains("@sha256:")
    );

    let compose: Value = serde_json::from_str(&made.compose).unwrap();
    let service = &compose["services"]["proxy"];
    assert_eq!(
        service["ports"],
        json!(["127.0.0.1:8020:8020", "8444:8444", "8443:8443", "443:443"])
    );
    assert_eq!(service["cap_drop"], json!(["ALL"]));
    assert_eq!(service["cap_add"], json!(["NET_BIND_SERVICE"]));
    assert_eq!(service["read_only"], true);
    assert_eq!(service["user"], "65532:65532");
    // Every other port stays on this machine.
    for (name, service) in compose["services"].as_object().unwrap() {
        for port in service["ports"].as_array().unwrap() {
            let port = port.as_str().unwrap();
            assert!(
                name == "proxy" || port.starts_with("127.0.0.1:"),
                "{name} {port}"
            );
        }
    }
}

#[test]
fn a_change_of_what_is_open_restarts_the_proxy_alone() {
    let before = made(OPEN);
    let after = made("open: { address: other.example }");
    for (old, new) in before.parts.iter().zip(&after.parts) {
        assert_eq!(old.hash != new.hash, old.name == "proxy", "{}", old.name);
    }
}

#[test]
fn certificates_from_elsewhere_are_given_to_the_proxy() {
    let folder = tempfile::tempdir().unwrap();
    let (cert, key) = (
        folder.path().join("cert.pem"),
        folder.path().join("key.pem"),
    );
    std::fs::write(&cert, "the certificate").unwrap();
    std::fs::write(&key, "the key").unwrap();
    let text = format!(
        "open: {{ address: yard.example, tls: {{ cert: '{}', key: '{}' }} }}",
        cert.display(),
        key.display()
    );
    let mode = |mode| std::fs::set_permissions(&key, std::fs::Permissions::from_mode(mode));
    mode(0o644).unwrap();
    let problem = generate(&load(&text).unwrap(), &keys(), Owner(65532, 65532)).unwrap_err();
    assert!(
        problem.contains("open.tls.key") && problem.contains("others can read"),
        "{problem}"
    );
    mode(0o600).unwrap();

    let first = made(&text);
    let proxy = part(&first, "proxy");
    assert!(proxy
        .config
        .contains("tls /etc/caddy/cert.pem /etc/caddy/key.pem"));
    assert_eq!(
        proxy.extra,
        [
            ("cert.pem".to_string(), "the certificate".to_string()),
            ("key.pem".to_string(), "the key".to_string())
        ]
    );
    assert!(!first.compose.contains("the key"));

    std::fs::write(&cert, "a renewed certificate").unwrap();
    assert_ne!(part(&made(&text), "proxy").hash, proxy.hash);
}

#[test]
fn gatehouse_is_part_of_it_and_answers_trainset_on_its_own_port() {
    let made = made("");
    let gatehouse = config(&made, "gatehouse");
    assert_eq!(gatehouse["server"]["listen"], "0.0.0.0:8040");
    assert_eq!(gatehouse["server"]["manage"], "0.0.0.0:8041");
    assert_eq!(gatehouse["roundhouse"]["url"], "http://roundhouse:8090");
    assert_eq!(gatehouse["logbook"]["url"], "http://logbook:8030");
    assert_eq!(gatehouse["stationmaster"]["public_key"], "ab12");
    // Not open, so nobody is believed about where a request came from.
    assert!(gatehouse["server"].get("behind").is_none());
    let compose: Value = serde_json::from_str(&made.compose).unwrap();
    assert_eq!(
        compose["services"]["gatehouse"]["ports"],
        json!(["127.0.0.1:8040:8040", "127.0.0.1:8041:8041"])
    );
    assert!(compose.get("networks").is_none());
    // What it passes to a function and back has to fit there.
    let roundhouse = config(&made, "roundhouse");
    assert_eq!(roundhouse["server"]["max_request_size"], "1MiB");
    assert_eq!(roundhouse["server"]["max_response_size"], "10MiB");

    // Nor may pointsman refuse what it is handed.
    assert_eq!(gatehouse["pointsman"]["url"], "http://pointsman:8080");
    assert_eq!(
        config(&made, "pointsman")["server"]["max_event_size"],
        "1MiB"
    );

    let without = self::made("components: { gatehouse: { enabled: false } }");
    for (name, size) in [
        ("roundhouse", "max_request_size"),
        ("pointsman", "max_event_size"),
    ] {
        assert!(config(&without, name)["server"].get(size).is_none());
    }
    let without = self::made("components: { pointsman: { enabled: false } }");
    assert!(config(&without, "gatehouse")["pointsman"].is_null());
    let own =
        self::made("components: { pointsman: { config: { server: { max_event_size: 128KiB } } } }");
    assert_eq!(
        config(&own, "pointsman")["server"]["max_event_size"],
        "128KiB"
    );
}

#[test]
fn what_connects_gatehouse_cannot_be_set() {
    for (text, field) in [
        (
            "config: { server: { manage: '0.0.0.0:1' } }",
            "config.server.manage",
        ),
        (
            "config: { server: { listen: '0.0.0.0:1' } }",
            "config.server.listen",
        ),
        (
            "config: { roundhouse: { url: 'http://elsewhere' } }",
            "config.roundhouse.url",
        ),
        (
            "config: { pointsman: { url: 'http://elsewhere' } }",
            "config.pointsman.url",
        ),
        (
            "config: { logbook: { url: 'http://elsewhere' } }",
            "config.logbook",
        ),
        ("manage_port: 0", "manage_port"),
        ("manage_port: 8040", "8040 already"),
    ] {
        refused(
            &format!("components: {{ gatehouse: {{ {text} }} }}"),
            &[field],
        );
    }
    refused(
        "components: { goodshed: { manage_port: 9000 } }",
        &["goodshed.manage_port"],
    );
    // Its routes are its owner's to write.
    let routes =
        "components: { gatehouse: { config: { hosts: { shop.example: { tenant: default } } } } }";
    assert_eq!(
        config(&made(routes), "gatehouse")["hosts"]["shop.example"]["tenant"],
        "default"
    );
}

#[test]
fn gatehouse_is_opened_only_by_name_and_believes_the_proxy_alone() {
    let text = "open: { address: yard.example }";
    assert!(!part(&made(text), "proxy").config.contains("gatehouse"));

    let text = "open: { address: yard.example, components: [goodshed, pointsman, gatehouse] }";
    let made = made(text);
    let compose: Value = serde_json::from_str(&made.compose).unwrap();
    let services = &compose["services"];
    // It shares port 443 with pointsman, which keeps the installation's own name there.
    assert_eq!(
        services["proxy"]["ports"],
        json!(["127.0.0.1:8020:8020", "8443:8443", "443:443"])
    );
    let subnet = &compose["networks"]["front-172-30-213-0-29"]["ipam"]["config"][0]["subnet"];
    assert_eq!(subnet, "172.30.213.0/29");
    assert_eq!(
        services["proxy"]["networks"]["front-172-30-213-0-29"]["ipv4_address"],
        "172.30.213.2"
    );
    assert_eq!(
        services["gatehouse"]["networks"]["front-172-30-213-0-29"]["ipv4_address"],
        "172.30.213.3"
    );
    assert!(services["gatehouse"]["networks"].get("default").is_some());
    assert!(services["proxy"]["networks"].get("default").is_some());
    assert!(services["pointsman"].get("networks").is_none());
    assert_eq!(
        config(&made, "gatehouse")["server"]["behind"],
        json!(["172.30.213.2/32"])
    );

    let caddy = &part(&made, "proxy").config;
    for said in [
        "ask http://gatehouse-front:8041/hosts",
        "https://:443 {",
        "on_demand",
        "reverse_proxy gatehouse-front:8040",
        "yard.example:443 {",
    ] {
        assert!(caddy.contains(said), "{said} is not in:\n{caddy}");
    }

    let text = "open: { address: yard.example, components: [gatehouse], subnet: 10.9.8.0/24 }";
    let other = self::made(text);
    assert_eq!(
        config(&other, "gatehouse")["server"]["behind"],
        json!(["10.9.8.2/32"])
    );
    // Docker does not change a network that is there, so another range is another network.
    let compose: Value = serde_json::from_str(&other.compose).unwrap();
    assert!(compose["networks"].get("front-10-9-8-0-24").is_some());
    assert!(compose["networks"].get("front-172-30-213-0-29").is_none());
}

#[test]
fn a_subnet_or_port_that_cannot_be_used_for_gatehouse_is_refused() {
    let open = "address: yard.example, components: [goodshed, gatehouse]";
    for subnet in [
        "8.8.8.0/24",
        "10.0.0.0/30",
        "10.0.0.5/29",
        "ten",
        "10.0.0.0",
    ] {
        refused(
            &format!("open: {{ {open}, subnet: '{subnet}' }}"),
            &["open.subnet"],
        );
    }
    // Only pointsman can share its port, by having a name of its own.
    refused(
        &format!("open: {{ {open}, ports: {{ gatehouse: 8443 }} }}"),
        &["8443 already"],
    );
}
