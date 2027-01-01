//! Opening the platform to other machines, with the tests' own Docker.

mod common;

use std::fs;

use common::*;

const OPEN: &str = "open:\n  address: yard.example\n";

impl Machine {
    /// With ports that nothing else has.
    fn open(&self, more: &str) {
        let open = format!(
            "folder: '{}'\n{OPEN}  status_port: {}\n  ports: {{ goodshed: {}, pointsman: {} }}\n{more}",
            self.path("yard").display(),
            self.free(0),
            self.free(1),
            self.free(2),
        );
        self.write(&open, &[]);
    }
}

#[test]
fn opening_starts_a_proxy_and_says_how_to_trust_it() {
    let machine = Machine::new();
    machine.up();
    assert!(!machine.path("yard/ca.crt").exists());

    machine.open("");
    let plan = machine.run("plan").text;
    assert!(plan.contains("proxy          install 2."), "{plan}");
    let restarted = machine.restarted(|| {
        let said = machine.up();
        assert!(said.contains("https://yard.example:"), "{said}");
        assert!(said.contains("/etc/docker/certs.d/yard.example:"), "{said}");
        assert!(said.contains("ca.crt"), "{said}");
        assert!(!said.contains("Only this machine"), "{said}");
    });
    assert_eq!(restarted, ["proxy"]);
    assert_eq!(
        fs::read_to_string(machine.path("yard/ca.crt")).unwrap(),
        "-----BEGIN CERTIFICATE-----\nof yard.example\n-----END CERTIFICATE-----\n"
    );
    assert_eq!(machine.mode("yard/ca.crt"), 0o644);
    assert_eq!(machine.mode("yard/data/proxy"), 0o700);
    assert_eq!(machine.mode("yard/generated/Caddyfile") & 0o007, 0);
    assert!(machine.run("status").text.contains("proxy"));
    assert_eq!(machine.restarted(|| drop(machine.up())), [""; 0]);

    // The proxy stops first, as requests should not reach what is not there any more.
    machine.calls();
    assert!(machine.run("down").ok);
    let stops: Vec<_> = machine
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("stop "))
        .collect();
    assert!(stops[0].ends_with("-proxy"), "{stops:?}");
}

#[test]
fn closing_removes_the_proxy_and_keeps_its_certificates() {
    let machine = Machine::new();
    machine.open("");
    machine.up();
    machine.set(&[]);
    let plan = machine.run("plan").text;
    assert!(plan.contains("proxy          stop and remove"), "{plan}");
    let said = machine.up();
    assert!(said.contains("Only this machine"), "{said}");
    assert!(machine
        .containers()
        .iter()
        .all(|(name, _)| !name.ends_with("-proxy")));
    assert!(machine.path("yard/data/proxy/data").exists());
    assert!(!machine.path("yard/ca.crt").exists());
    assert!(!machine.path("yard/generated/Caddyfile").exists());
}

#[test]
fn a_proxy_that_refuses_its_file_changes_nothing() {
    let machine = Machine::new();
    machine.up();
    machine.is("refused-caddyfile", true);
    machine.open("");
    machine.refuses("proxy refuses its settings");
    assert!(!machine.path("yard/generated/Caddyfile").exists());
    assert!(machine
        .containers()
        .iter()
        .all(|(name, _)| !name.ends_with("-proxy")));
}

#[test]
fn a_taken_port_is_found_before_anything_starts() {
    let machine = Machine::new();
    machine.open("");
    let taken = std::net::TcpListener::bind(("0.0.0.0", machine.free(2))).unwrap();
    machine.refuses("is taken by another program; choose one with open.ports.pointsman");
    assert!(machine.processes().is_empty());
    drop(taken);
    machine.up();
}

#[test]
fn an_up_that_is_cut_off_anywhere_is_finished_by_the_next_one() {
    let mut after = 1;
    loop {
        let machine = Machine::new();
        machine.open("");
        fs::write(machine.path("docker/kill-after"), after.to_string()).unwrap();
        let cut = !machine.run("up").ok;
        fs::remove_file(machine.path("docker/kill-after")).unwrap();
        if !cut {
            break;
        }
        machine.up();
        assert_eq!(
            machine.processes().len(),
            ALL.len() + 1,
            "cut after call {after}"
        );
        assert!(
            machine.path("yard/ca.crt").exists(),
            "cut after call {after}"
        );
        after += 1;
    }
    assert!(after > 20, "{after}");
}

#[test]
fn a_backup_keeps_the_certificates_so_that_nobody_has_to_trust_anew() {
    let machine = Machine::new();
    machine.open("");
    machine.up();
    let root = "yard/data/proxy/data/caddy/pki/authorities/local/root.crt";
    let first = "-----BEGIN CERTIFICATE-----\nthe first one\n-----END CERTIFICATE-----\n";
    fs::write(machine.path(root), first).unwrap();
    assert!(machine.run("backup").ok);
    let backups = fs::read_dir(machine.path("yard/backups")).unwrap();
    let backup = backups.map(|one| one.unwrap().path()).next().unwrap();

    let removed = machine.typing(&["remove", "--data"], ": ", "home");
    assert!(removed.ok, "{}", removed.text);
    assert!(!machine.path("yard/data").exists() && !machine.path("yard/ca.crt").exists());

    let restored: Said = machine
        .command("restore")
        .arg(backup)
        .output()
        .unwrap()
        .into();
    assert!(restored.ok, "{}", restored.text);
    assert_eq!(
        fs::read_to_string(machine.path("yard/ca.crt")).unwrap(),
        first
    );
}

/// `up` runs as root and reads from a folder that the proxy can write. A proxy that was broken into must not get
/// it to hand out something else, such as the file with the passwords.
#[test]
fn only_a_certificate_is_ever_offered_to_others() {
    let machine = Machine::new();
    machine.open("");
    machine.up();
    let root = machine.path("yard/data/proxy/data/caddy/pki/authorities/local/root.crt");
    let secret = machine.path("secret");
    let key = "-----BEGIN PRIVATE KEY-----\nc2VjcmV0\n-----END PRIVATE KEY-----\n";
    let both = format!("{}{key}", fs::read_to_string(&root).unwrap());
    for content in ["root:secret:0:0\n", key, both.as_str()] {
        fs::write(&secret, content).unwrap();
        fs::remove_file(&root).unwrap();
        std::os::unix::fs::symlink(&secret, &root).unwrap();
        machine.refuses("is not a certificate");
        let offered = fs::read_to_string(machine.path("yard/ca.crt")).unwrap();
        assert!(
            !offered.contains("secret") && !offered.contains("PRIVATE"),
            "{offered}"
        );
    }
}

#[test]
fn gatehouse_behind_the_proxy_gets_a_network_that_goes_with_it() {
    let machine = Machine::new();
    let open = format!(
        "folder: '{}'\n{OPEN}  status_port: {}\n  components: [pointsman, gatehouse]\n  \
         ports: {{ pointsman: {2}, gatehouse: {2} }}\n",
        machine.path("yard").display(),
        machine.free(0),
        machine.free(1),
    );
    machine.write(&open, &[]);
    let said = machine.up();
    assert!(said.contains("https://<a name in `hosts`>:"), "{said}");
    let config = machine.generated("gatehouse/config.yaml");
    assert_eq!(config["server"]["behind"][0], "172.30.213.2/32");
    assert!(machine.run("plan").text.starts_with("Everything is as"));

    // A later change of either is checked in a container of its own, while they run.
    let more =
        format!("{open}  address: other.example\n").replacen("  address: yard.example\n", "", 1);
    machine.write(
        &more,
        &[(
            "gatehouse",
            "config: { server: { max_request_size: 2MiB } }",
        )],
    );
    assert_eq!(
        machine.restarted(|| drop(machine.up())),
        ["gatehouse", "proxy"]
    );

    // Closing it takes the proxy away, and what it was told to believe.
    machine.set(&[]);
    let plan = machine.run("plan").text;
    assert!(
        plan.contains("gatehouse      restart with a change of server.behind"),
        "{plan}"
    );
    machine.up();
    assert!(machine.generated("gatehouse/config.yaml")["server"]["behind"].is_null());
}
