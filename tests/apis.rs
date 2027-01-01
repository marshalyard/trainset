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

fn document(machine: &Machine, text: &str) -> String {
    let path = machine.path("catalog.yaml");
    fs::write(&path, text).unwrap();
    path.display().to_string()
}

#[test]
fn gatehouse_gets_a_copy_of_the_document_of_an_api() {
    let machine = Machine::new();
    let spec = document(&machine, "openapi: 3.1.0\n# one\n");
    machine.set(&[("gatehouse", &with_api("catalog", &spec))]);
    machine.up();

    let config = machine.generated("gatehouse.yaml");
    let inside = &config["tenants"]["shop"]["apis"]["catalog"]["spec"];
    assert_eq!(inside, "/etc/gatehouse/api-shop.catalog.yaml");
    let copy = machine.path("yard/generated/api-shop.catalog.yaml");
    assert_eq!(
        fs::read_to_string(&copy).unwrap(),
        "openapi: 3.1.0\n# one\n"
    );
    let compose = fs::read_to_string(machine.path("yard/generated/compose.yaml")).unwrap();
    assert!(
        compose.contains("\"/etc/gatehouse/api-shop.catalog.yaml\""),
        "{compose}"
    );
    assert!(machine.run("plan").text.starts_with("Everything is as"));

    // A change of the document alone is a change, and of gatehouse alone.
    document(&machine, "openapi: 3.1.0\n# two\n");
    let plan = machine.run("plan").text;
    assert!(
        plan.contains("gatehouse      restart with a change of API documents"),
        "{plan}"
    );
    assert_eq!(machine.restarted(|| drop(machine.up())), ["gatehouse"]);
    assert_eq!(
        fs::read_to_string(&copy).unwrap(),
        "openapi: 3.1.0\n# two\n"
    );

    // As with any generated file.
    fs::write(&copy, "by hand").unwrap();
    let plan = machine.run("plan").text;
    assert!(plan.contains("changed by hand"), "{plan}");
    machine.up();
    assert_eq!(
        fs::read_to_string(&copy).unwrap(),
        "openapi: 3.1.0\n# two\n"
    );
}

#[test]
fn documents_that_cannot_be_taken() {
    let machine = Machine::new();
    let spec = document(&machine, "openapi: 3.1.0\n");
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
