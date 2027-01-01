//! APIs of gatehouse, whose documents are files of this machine.

mod common;

use std::fs;

use common::*;

/// A `config` of gatehouse with one API, whose document is at `spec`.
fn with_api(name: &str, spec: &str) -> String {
    format!(
        "config: {{ hosts: {{ shop.example: {{ tenant: shop }} }}, tenants: {{ shop: {{ apis: \
         {{ '{name}': {{ host: shop.example, spec: '{spec}' }} }} }} }} }}"
    )
}

/// One that the real gatehouse takes, which differs by `note`.
fn text(note: &str) -> String {
    format!("openapi: 3.1.0\ninfo: {{ title: Catalog, version: '1' }}\npaths: {{}}\n# {note}\n")
}

fn document(machine: &Machine, note: &str) -> String {
    let path = machine.path("catalog.yaml");
    fs::write(&path, text(note)).unwrap();
    path.display().to_string()
}

#[test]
fn gatehouse_gets_a_copy_of_the_document_of_an_api() {
    let machine = Machine::new();
    let spec = document(&machine, "one");
    machine.set(&[("gatehouse", &with_api("catalog", &spec))]);
    machine.up();

    let config = machine.generated("gatehouse/config.yaml");
    let inside = &config["tenants"]["shop"]["apis"]["catalog"]["spec"];
    assert_eq!(inside, "/etc/gatehouse/api-shop.catalog.yaml");
    let copy = machine.path("yard/generated/gatehouse/api-shop.catalog.yaml");
    assert_eq!(fs::read_to_string(&copy).unwrap(), text("one"));
    assert!(machine.run("plan").text.starts_with("Everything is as"));

    // A change of the document alone is a change, for which nothing stops.
    document(&machine, "two");
    let plan = machine.run("plan").text;
    assert!(
        plan.contains("gatehouse      read its settings again, with a change of API documents"),
        "{plan}"
    );
    let said = machine.run("up");
    assert!(said.ok, "{}", said.text);
    assert!(machine.restarted(|| drop(machine.up())).is_empty());
    assert!(machine.run("plan").text.starts_with("Everything is as"));
    assert_eq!(fs::read_to_string(&copy).unwrap(), text("two"));

    // As with any generated file.
    fs::write(&copy, "by hand").unwrap();
    let plan = machine.run("plan").text;
    assert!(plan.contains("changed by hand"), "{plan}");
    machine.up();
    assert_eq!(fs::read_to_string(&copy).unwrap(), text("two"));
}

/// One tenant's change is not to be felt by the others.
#[test]
fn routes_hosts_and_documents_change_without_a_restart() {
    let machine = Machine::new();
    let spec = document(&machine, "first");
    machine.set(&[("gatehouse", &with_api("catalog", &spec))]);
    machine.up();
    let all = with_api("catalog", &spec);
    let more = all.replace(
        "shop.example: {",
        "other.example: { tenant: other }, shop.example: {",
    );
    let steps = [
        more.replace("hosts:", "domain: apps.example, hosts:"),
        more.replace("hosts:", "defaults: { timeout: 9s }, hosts:"),
        with_api("renamed", &spec),
        "config: { hosts: {} }".to_string(),
    ];
    for step in steps {
        machine.set(&[("gatehouse", &step)]);
        assert!(machine.run("plan").text.contains("read its settings again"));
        assert!(
            machine.restarted(|| drop(machine.up())).is_empty(),
            "{step}"
        );
        assert!(machine.run("plan").text.starts_with("Everything is as"));
    }
    // A document that no API has any more does not stay.
    assert!(!machine
        .path("yard/generated/gatehouse/api-shop.renamed.yaml")
        .exists());

    // From then on signalbox says what is served, which takes one restart.
    machine.set(&[("gatehouse", "config: {}")]);
    let plan = machine.run("plan").text;
    assert!(plan.contains("restart with a change of"), "{plan}");
    assert!(plan.contains("signalbox"), "{plan}");
    assert_eq!(machine.restarted(|| drop(machine.up())), ["gatehouse"]);

    // What gatehouse reads only when it starts, also together with the others.
    let both = more.replace("config: {", "config: { server: { max_request_size: 2MiB },");
    machine.set(&[("gatehouse", &both)]);
    assert_eq!(machine.restarted(|| drop(machine.up())), ["gatehouse"]);
    assert!(machine.run("plan").text.starts_with("Everything is as"));
}

#[test]
fn a_reload_that_was_cut_off_or_refused_is_done_by_the_next_up() {
    let machine = Machine::new();
    let spec = document(&machine, "first");
    machine.set(&[("gatehouse", &with_api("catalog", &spec))]);
    machine.up();
    machine.calls();
    document(&machine, "0");
    machine.up();
    let calls = machine.calls();
    assert!(calls
        .iter()
        .any(|call| call.starts_with("kill --signal HUP")));
    for call in 1..=calls.len() {
        document(&machine, &call.to_string());
        machine.calls();
        let kill = machine.path("docker/kill-after");
        fs::write(&kill, call.to_string()).unwrap();
        assert!(!machine.run("up").ok, "it was not cut off after {call}");
        fs::remove_file(kill).unwrap();
        assert!(
            !machine.run("plan").text.starts_with("Everything"),
            "{call}"
        );
        machine.up();
        assert!(machine.run("plan").text.starts_with("Everything"), "{call}");
    }

    if is_real("gatehouse") {
        return;
    }
    document(&machine, "new");
    machine.is("refuses-reload", true);
    let said = machine.run("up");
    assert!(
        !said.ok && said.text.contains("did not take"),
        "{}",
        said.text
    );
    machine.is("refuses-reload", false);
    assert!(!machine.run("plan").text.starts_with("Everything"));
    assert!(machine.restarted(|| drop(machine.up())).is_empty());
    assert!(machine.run("plan").text.starts_with("Everything"));
}

/// Up to 0.17.0 each file was given to it alone.
#[test]
fn files_of_an_older_trainset_do_not_stay() {
    let machine = Machine::new();
    fs::create_dir_all(machine.path("yard/generated")).unwrap();
    let old = ["gatehouse.yaml", "api-shop.catalog.yaml"];
    let old = old.map(|name| machine.path("yard/generated").join(name));
    for file in &old {
        fs::write(file, "{}").unwrap();
    }
    machine.up();
    assert!(!old.iter().any(|file| file.exists()));
}

#[test]
fn documents_that_cannot_be_taken() {
    let machine = Machine::new();
    let spec = document(&machine, "first");
    let large = machine.path("large.yaml");
    fs::write(&large, "#".repeat(600 << 10)).unwrap();
    for (name, spec, says) in [
        ("catalog", "catalog.yaml", "whole path"),
        ("catalog", "/no/such/file.yaml", "/no/such/file.yaml"),
        ("catalog", large.to_str().unwrap(), "512 KiB"),
        // The name becomes part of a file name, which root writes.
        ("../../escape", spec.as_str(), "not a name"),
    ] {
        machine.set(&[("gatehouse", &with_api(name, spec))]);
        let said = machine.run("up");
        assert!(!said.ok, "{name} {spec}");
        let field = format!("components.gatehouse.config.tenants.shop.apis.{name}");
        assert!(said.text.contains(&field), "{}", said.text);
        assert!(said.text.contains(says), "{}", said.text);
    }
}
