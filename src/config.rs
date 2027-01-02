//! `trainset.yaml`: what this installation is like.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Map, Value};
use telegraph::config::{parse, size, Check, Errors};

use crate::generate::{FROM_SIGNALBOX, SENDS_LINES};

/// Each component with its port, in the order in which they start.
pub const COMPONENTS: [(&str, u16); 7] = [
    ("stationmaster", 8060),
    ("goodshed", 8070),
    ("logbook", 8030),
    ("signalbox", 8050),
    ("roundhouse", 8090),
    ("pointsman", 8080),
    ("gatehouse", 8040),
];

/// The proxy that opens the platform, as Docker and the backups know it.
pub const PROXY: &str = "proxy";

/// What starts functions' containers, and alone has Docker.
pub const TURNTABLE: &str = "turntable";
/// The other half of it, which is on functions' networks and does not have Docker.
pub const GATE: &str = "turntable-gate";

/// All that can run, in the order in which it starts.
pub const ORDER: [&str; 10] = [
    "stationmaster",
    "goodshed",
    "logbook",
    "signalbox",
    TURNTABLE,
    GATE,
    "roundhouse",
    "pointsman",
    "gatehouse",
    PROXY,
];

/// The longest path of a socket file that Linux takes.
const SOCKET_PATH: usize = 107;

/// Where gatehouse answers what only this machine, and the proxy, may ask: health, metrics and `/hosts`.
pub const MANAGE_PORT: u16 = 8041;

/// A network of its own between the proxy and gatehouse, on which each has a fixed address.
const SUBNET: &str = "172.30.213.0/29";

/// What can be opened, with the port that others then reach it on.
const OPENABLE: [(&str, u16); 4] = [
    ("stationmaster", 8444),
    ("goodshed", 8443),
    ("pointsman", 443),
    ("gatehouse", 443),
];
/// Opened unless said otherwise.
const OPENED: [&str; 2] = ["goodshed", "pointsman"];
/// Where this machine alone asks the proxy whether it runs.
const STATUS_PORT: u16 = 8020;

/// What the first `up` writes, so that everything that can be set is in sight.
pub const TEMPLATE: &str = include_str!("../trainset.example.yaml");

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub name: String,
    /// Everything that the components store, and what is generated for them.
    pub folder: PathBuf,
    /// How many backups are kept.
    pub keep: usize,
    /// Whether a backup has logbook's lines in it.
    pub backs_up_logs: bool,
    /// None means that only this machine can reach the platform.
    pub open: Option<Open>,
    /// Those that are wanted, in the order of [`COMPONENTS`].
    pub components: Vec<Component>,
    /// None means that no function runs in a container. It is known to no other component than
    /// roundhouse, and has no port.
    pub turntable: Option<Component>,
}

impl Settings {
    /// Where the files are behind which turntable and its gate listen.
    pub fn sockets(&self) -> PathBuf {
        self.folder.join("run")
    }

    /// Whether functions are to run behind gVisor.
    pub fn wants_gvisor(&self) -> bool {
        let engine = self
            .turntable
            .as_ref()
            .and_then(|one| one.config.get("engine"));
        engine.is_some_and(|engine| engine["runtime"] == "runsc")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub name: &'static str,
    /// Another than the tested one.
    pub version: Option<String>,
    /// On this machine. In its container it is always the usual one.
    pub port: u16,
    /// gatehouse's second port, on this machine too.
    pub manage_port: Option<u16>,
    /// The most bytes that its container may use.
    pub memory: Option<u64>,
    pub env_file: Option<PathBuf>,
    /// What goes over the defaults of its own file.
    pub config: Map<String, Value>,
}

/// What other machines can reach, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct Open {
    /// The name that other machines call this one.
    pub address: String,
    pub tls: Tls,
    /// In the order of [`COMPONENTS`].
    pub components: Vec<Opened>,
    /// On this machine alone.
    pub status_port: u16,
    /// Of the network between the proxy and gatehouse.
    pub subnet: Subnet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opened {
    pub name: &'static str,
    /// On all interfaces.
    pub port: u16,
}

/// A private IPv4 network.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subnet {
    first: Ipv4Addr,
    bits: u8,
}

impl Subnet {
    fn parse(text: &str) -> Option<Self> {
        let (first, bits) = text.split_once('/')?;
        let first: Ipv4Addr = first.parse().ok()?;
        let bits: u8 = bits.parse().ok()?;
        // Room for Docker's own address and two of ours.
        if !(16..=29).contains(&bits) || !first.is_private() {
            return None;
        }
        let spare = u32::MAX >> bits;
        (u32::from(first) & spare == 0).then_some(Self { first, bits })
    }

    /// The first is the network, and the next is Docker's.
    fn at(self, place: u32) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.first) + place)
    }

    pub fn proxy(self) -> Ipv4Addr {
        self.at(2)
    }

    pub fn gatehouse(self) -> Ipv4Addr {
        self.at(3)
    }
}

impl std::fmt::Display for Subnet {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(to, "{}/{}", self.first, self.bits)
    }
}

impl Open {
    pub fn has(&self, name: &str) -> bool {
        self.components.iter().any(|one| one.name == name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tls {
    /// Certificates that this installation makes itself.
    Own,
    /// From Let's Encrypt or another that proves the name by asking.
    Acme,
    /// From elsewhere.
    Files { cert: PathBuf, key: PathBuf },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenFile {
    address: Option<String>,
    tls: Option<Value>,
    components: Option<Vec<String>>,
    ports: Option<BTreeMap<String, u16>>,
    status_port: Option<u16>,
    subnet: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: Option<String>,
    folder: Option<PathBuf>,
    open: Option<OpenFile>,
    backup: Option<BackupFile>,
    components: Option<BTreeMap<String, Option<ComponentFile>>>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupFile {
    keep: Option<usize>,
    logs: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ComponentFile {
    enabled: Option<bool>,
    version: Option<String>,
    port: Option<u16>,
    manage_port: Option<u16>,
    memory: Option<String>,
    env_file: Option<PathBuf>,
    config: Option<Value>,
}

/// Backups that are kept if the file does not say.
const KEEP: usize = 5;

pub fn load(text: &str) -> Result<Settings, Errors> {
    let file: File = parse(text)?;
    // Variables belong to the components, which replace them themselves.
    let mut check = Check::new(&|_| None);

    let name = file.name.unwrap_or_else(|| "home".into());
    check.short_name("name", &name);
    if name.starts_with('-') {
        // Docker takes no such name.
        check.fail("name", "must start with a letter or a digit");
    }
    let folder = file.folder.unwrap_or_else(|| "/var/lib/marshalyard".into());
    if !folder.is_absolute() || folder.parent().is_none() {
        check.fail("folder", "must be the whole path of a folder");
    }
    let backup = file.backup.unwrap_or_default();
    let keep = backup.keep.unwrap_or(KEEP);
    let backs_up_logs = backup.logs.unwrap_or(false);
    if keep == 0 {
        check.fail("backup.keep", "must be 1 or more");
    }

    let mut given = file.components.unwrap_or_default();
    let mut components = Vec::new();
    for (name, usual) in COMPONENTS {
        let raw = given.remove(name).flatten().unwrap_or_default();
        let at = format!("components.{name}");
        if raw.enabled == Some(false) {
            if name == "stationmaster" {
                let problem = "the others need it, so it cannot be left out";
                check.fail(&format!("{at}.enabled"), problem);
            }
            continue;
        }
        components.push(component(&mut check, name, usual, &at, raw));
    }
    let turntable = given.remove(TURNTABLE).flatten();
    // Whoever has Docker has the machine, so nobody gets this without asking.
    let turntable = turntable.filter(|raw| raw.enabled == Some(true));
    let turntable = turntable.map(|raw| turntable_of(&mut check, raw, &components, &folder));
    for name in given.keys() {
        check.fail(&format!("components.{name}"), "there is no such component");
    }
    let mut ports = BTreeMap::new();
    for component in &components {
        let second = component.manage_port.map(|port| ("manage_port", port));
        for (field, port) in std::iter::once(("port", component.port)).chain(second) {
            if let Some(other) = ports.insert(port, component.name) {
                let field = format!("components.{}.{field}", component.name);
                check.fail(&field, &format!("{other} has {port} already"));
            }
        }
    }
    let open = file.open.map(|raw| open(&mut check, raw, &components));
    check.finish(Settings {
        name,
        folder,
        keep,
        backs_up_logs,
        open,
        components,
        turntable,
    })
}

fn turntable_of(
    check: &mut Check<'_>,
    raw: ComponentFile,
    components: &[Component],
    folder: &Path,
) -> Component {
    let at = format!("components.{TURNTABLE}");
    if !components.iter().any(|one| one.name == "roundhouse") {
        let problem = "it is for roundhouse, which is left out";
        check.fail(&format!("{at}.enabled"), problem);
    }
    if raw.port.is_some() {
        check.fail(&format!("{at}.port"), "it has none");
    }
    if raw.env_file.is_some() {
        check.fail(&format!("{at}.env_file"), "it takes none");
    }
    let longest = folder.join("run").join("turntable.sock");
    if longest.as_os_str().len() > SOCKET_PATH {
        check.fail("folder", "its path is too long for turntable's files");
    }
    let turntable = component(check, TURNTABLE, 0, &at, raw);
    for (section, keys) in [
        ("name", &[][..]),
        ("listen", &[]),
        ("engine", &["socket"]),
        ("gate", &["container", "listen"]),
    ] {
        let Some(set) = turntable.config.get(section) else {
            continue;
        };
        let field = format!("{at}.config.{section}");
        let problem = "trainset decides this, as it connects the components";
        match set {
            _ if keys.is_empty() => check.fail(&field, problem),
            Value::Object(set) => {
                for key in keys.iter().filter(|key| set.contains_key(**key)) {
                    check.fail(&format!("{field}.{key}"), problem);
                }
            }
            // It would replace the section, and what trainset sets in it.
            _ => check.fail(&field, "must have settings by name"),
        }
    }
    turntable
}

fn open(check: &mut Check<'_>, raw: OpenFile, components: &[Component]) -> Open {
    let address = raw.address.unwrap_or_default();
    if address.is_empty() {
        check.fail(
            "open.address",
            "is needed: the name that other machines call this one",
        );
    } else if !is_name(&address) {
        let problem = "must be a name such as yard.example, without a port; addresses can change";
        check.fail("open.address", problem);
    }
    let tls = tls(check, raw.tls);
    let has = |name: &str| components.iter().any(|one| one.name == name);
    let wanted: Vec<String> = match raw.components {
        Some(named) => named,
        None => OPENED
            .iter()
            .filter(|name| has(name))
            .map(|name| name.to_string())
            .collect(),
    };
    if wanted.is_empty() {
        check.fail(
            "open.components",
            "name what is opened, or leave `open` out",
        );
    }
    for name in &wanted {
        if !OPENABLE.iter().any(|(openable, _)| openable == name) {
            let problem = format!(
                "{name} cannot be opened; stationmaster, goodshed, pointsman and gatehouse can"
            );
            check.fail("open.components", &problem);
        } else if !has(name) {
            check.fail(
                "open.components",
                &format!("{name} is left out, so it cannot be opened"),
            );
        }
    }
    let mut ports = raw.ports.unwrap_or_default();
    let status_port = raw.status_port.unwrap_or(STATUS_PORT);
    // Every port that is taken on this machine, and by what.
    let mut taken: BTreeMap<u16, String> = components
        .iter()
        .flat_map(|one| [Some(one.port), one.manage_port].map(|port| (port, one.name)))
        .filter_map(|(port, name)| Some((port?, name.into())))
        .collect();
    if status_port == 0 || taken.insert(status_port, PROXY.into()).is_some() {
        check.fail("open.status_port", "must be a port that nothing else has");
    }
    let mut opened = Vec::new();
    for (name, usual) in OPENABLE {
        let port = ports.remove(name);
        let field = format!("open.ports.{name}");
        if port == Some(0) {
            check.fail(&field, "must be from 1 to 65535");
        }
        if !wanted.iter().any(|one| one == name) {
            continue;
        }
        let port = port.unwrap_or(usual);
        // Each has a name of its own there: pointsman the installation's, gatehouse all others.
        let shared = name == "gatehouse"
            && taken
                .get(&port)
                .is_some_and(|other| other == "open pointsman");
        if let Some(other) = taken
            .insert(port, format!("open {name}"))
            .filter(|_| !shared)
        {
            check.fail(&field, &format!("{other} has {port} already"));
        }
        opened.push(Opened { name, port });
    }
    for name in ports.keys() {
        check.fail(&format!("open.ports.{name}"), "it cannot be opened");
    }
    if tls == Tls::Acme {
        let private = [".internal", ".local", ".localhost", ".home.arpa", ".test"];
        if !address.contains('.') || private.iter().any(|end| address.ends_with(end)) {
            let problem =
                "nobody gives a certificate for this name; use `tls: own`, or a name that \
                           the internet knows";
            check.fail("open.address", problem);
        }
        if !opened.iter().any(|one| one.port == 443) {
            let problem = "`acme` proves the name over port 443, so one of them needs that port";
            check.fail("open.tls", problem);
        }
    }
    let subnet = raw.subnet.as_deref().unwrap_or(SUBNET);
    let subnet = Subnet::parse(subnet).unwrap_or_else(|| {
        let problem = "must be a private network from /16 to /29, such as 172.30.213.0/29";
        check.fail("open.subnet", problem);
        Subnet {
            first: Ipv4Addr::UNSPECIFIED,
            bits: 29,
        }
    });
    Open {
        subnet,
        address,
        tls,
        components: opened,
        status_port,
    }
}

/// A host name, and not an address of IPv4 or IPv6.
fn is_name(text: &str) -> bool {
    let is_label = |label: &str| {
        let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        !label.is_empty()
            && label.len() <= 63
            && label.chars().all(allowed)
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    let mut labels = text.split('.');
    let last = labels.clone().next_back().unwrap_or_default();
    text.len() <= 253 && labels.all(is_label) && !last.chars().all(|c| c.is_ascii_digit())
}

fn tls(check: &mut Check<'_>, raw: Option<Value>) -> Tls {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Files {
        cert: PathBuf,
        key: PathBuf,
    }
    match raw {
        None => Tls::Own,
        Some(Value::String(word)) if word == "own" => Tls::Own,
        Some(Value::String(word)) if word == "acme" => Tls::Acme,
        Some(value) => match serde_json::from_value::<Files>(value) {
            Ok(Files { cert, key }) => {
                for (field, path) in [("cert", &cert), ("key", &key)] {
                    if !path.is_absolute() {
                        check.fail(&format!("open.tls.{field}"), "must be a whole path");
                    }
                }
                Tls::Files { cert, key }
            }
            Err(_) => {
                check.fail(
                    "open.tls",
                    "must be `own`, `acme`, or `{ cert: /path, key: /path }`",
                );
                Tls::Own
            }
        },
    }
}

fn component(
    check: &mut Check<'_>,
    name: &'static str,
    usual: u16,
    at: &str,
    raw: ComponentFile,
) -> Component {
    if let Some(version) = &raw.version {
        let allowed = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        let starts = version.starts_with(|c: char| c.is_ascii_alphanumeric());
        if !starts || !version.chars().all(allowed) {
            check.fail(&format!("{at}.version"), "is not a version such as 0.6.0");
        }
    }
    if raw.port == Some(0) {
        check.fail(&format!("{at}.port"), "must be from 1 to 65535");
    }
    if raw
        .env_file
        .as_ref()
        .is_some_and(|path| !path.is_absolute())
    {
        check.fail(&format!("{at}.env_file"), "must be a whole path");
    }
    if raw.manage_port.is_some() && name != "gatehouse" {
        let problem = "only gatehouse has a second port";
        check.fail(&format!("{at}.manage_port"), problem);
    }
    if raw.manage_port == Some(0) {
        check.fail(&format!("{at}.manage_port"), "must be from 1 to 65535");
    }
    let manage_port = (name == "gatehouse").then(|| raw.manage_port.unwrap_or(MANAGE_PORT));
    let memory = raw
        .memory
        .map(|memory| check.value(&format!("{at}.memory"), Some(memory), 0, size));
    let config = match raw.config {
        None => Map::new(),
        Some(Value::Object(config)) => config,
        Some(_) => {
            check.fail(&format!("{at}.config"), "must have settings by name");
            Map::new()
        }
    };
    decided_here(check, at, &config);
    if SENDS_LINES.contains(&name) && config.contains_key("logbook") {
        let problem = "trainset decides this, as it connects the components";
        check.fail(&format!("{at}.config.logbook"), problem);
    }
    let is_connected = FROM_SIGNALBOX.iter().any(|one| one.component == name);
    if is_connected && config.contains_key("signalbox") {
        let problem = "trainset decides this, as it connects the components";
        check.fail(&format!("{at}.config.signalbox"), problem);
    }
    if name == "roundhouse" && config.contains_key(TURNTABLE) {
        let problem = "trainset decides this; set `components.turntable.enabled` instead";
        check.fail(&format!("{at}.config.{TURNTABLE}"), problem);
    }
    let fixed: &[(&str, &str)] = match name {
        "gatehouse" => &[
            ("server", "manage"),
            ("roundhouse", "url"),
            ("pointsman", "url"),
        ],
        _ => &[],
    };
    for (section, key) in fixed {
        if config
            .get(*section)
            .is_some_and(|set| set.get(key).is_some())
        {
            let field = format!("{at}.config.{section}.{key}");
            check.fail(
                &field,
                "trainset decides this, as it connects the components",
            );
        }
    }
    Component {
        manage_port,
        name,
        version: raw.version,
        port: raw.port.unwrap_or(usual),
        memory,
        env_file: raw.env_file,
        config,
    }
}

/// Refuses what would cut a component off from the others, or its data from the disk.
fn decided_here(check: &mut Check<'_>, at: &str, config: &Map<String, Value>) {
    for (section, key, instead) in [
        ("server", "listen", "set `port` of the component instead"),
        ("storage", "path", "set `folder` instead"),
    ] {
        let field = format!("{at}.config.{section}");
        match config.get(section) {
            None => {}
            Some(Value::Object(settings)) if settings.contains_key(key) => {
                let problem = format!("trainset decides this; {instead}");
                check.fail(&format!("{field}.{key}"), &problem);
            }
            Some(Value::Object(_)) => {}
            // It would replace the section, and `key` with it.
            Some(_) => check.fail(&field, "must have settings by name"),
        }
    }
    let field = format!("{at}.config.stationmaster");
    match config.get("stationmaster") {
        None => {}
        Some(Value::Object(settings)) => {
            for key in settings.keys().filter(|key| *key != "max_age") {
                let problem = "trainset decides this, as it connects the components";
                check.fail(&format!("{field}.{key}"), problem);
            }
        }
        Some(_) => check.fail(&field, "must have settings by name"),
    }
}
