//! What Docker and the components are given.

use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use telegraph::config::parse;

use crate::apis;
use crate::config::{
    Component, Open, Settings, Tls, COMPONENTS, GATE, MANAGE_PORT, PROXY, TURNTABLE,
};
use crate::files::{self, sha256, Owner};
use crate::proxy;

const SET: &str = include_str!("../set.yaml");

/// A version that was tested together with the others.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tested {
    pub version: String,
    pub digest: String,
}

/// The gVisor that was tested, with the sum of its archive for each processor.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gvisor {
    pub version: String,
    pub sha512: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Set {
    gvisor: Gvisor,
    #[serde(flatten)]
    images: BTreeMap<String, Tested>,
}

fn read_set() -> Result<Set, String> {
    parse(SET).map_err(|problem| format!("set.yaml: {problem}"))
}

pub fn set() -> Result<BTreeMap<String, Tested>, String> {
    Ok(read_set()?.images)
}

pub fn gvisor() -> Result<Gvisor, String> {
    Ok(read_set()?.gvisor)
}

/// Everything about one component that decides whether it has to be started again.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub name: &'static str,
    pub version: String,
    pub image: String,
    /// 0 for turntable and its gate, which have files in its place.
    pub port: u16,
    /// gatehouse's port for its clients, while `port` is the one that trainset asks.
    pub also: Option<u16>,
    /// Its own config file. JSON is YAML too; the proxy has a Caddyfile.
    pub config: String,
    /// Other files that it reads, by name. They are written next to the config file.
    pub extra: Vec<(String, String)>,
    /// Its section of the compose file.
    service: Value,
    /// Of all of the above, and of what its `env_file` holds. Without what it can read again.
    pub hash: String,
    /// Of its files, if it can read them again while it runs.
    pub again: Option<String>,
}

/// What gatehouse takes from its config without a restart. All of it is the tenants', who are not to
/// notice each other's changes.
const READ_AGAIN: [&str; 4] = ["defaults", "domain", "hosts", "tenants"];

#[derive(Debug)]
pub struct Generated {
    pub parts: Vec<Part>,
    pub compose: String,
    /// For checking settings, in containers of their own: one with a fixed address could not start
    /// while the running one holds it.
    pub to_check: String,
    pub warnings: Vec<String>,
}

/// Labels of a container, which say what it was made from.
pub const HASH: &str = "marshalyard.hash";
pub const VERSION: &str = "marshalyard.version";
pub const FOLDER: &str = "marshalyard.folder";

/// The network between the proxy and gatehouse. Docker does not change one that is there, so its range
/// is in the name.
fn front(open: &Open) -> String {
    format!("front-{}", open.subnet.to_string().replace(['.', '/'], "-"))
}

/// The network over which the gate calls others for functions. Nothing else is on it.
const WAY_OUT: &str = "way-out";

/// Docker's own socket file.
const DOCKER: &str = "/var/run/docker.sock";

/// The name that Docker knows the installation by.
pub fn project(name: &str) -> String {
    format!("marshalyard-{name}")
}

/// The public keys that components are told, to know that something is from there.
#[derive(Debug, Clone, Default)]
pub struct Keys {
    pub stationmaster: String,
    pub signalbox: String,
}

/// What a component takes from signalbox, unless trainset.yaml says it.
pub struct FromSignalbox {
    pub component: &'static str,
    /// The sections of its config that say the same.
    sections: &'static [&'static str],
    /// What to say when they stay in use.
    kept: &'static str,
}

pub const FROM_SIGNALBOX: [FromSignalbox; 3] = [
    FromSignalbox {
        component: "roundhouse",
        sections: &["functions", "tenants"],
        kept: "roundhouse takes its functions from trainset.yaml, so those that are declared with yard \
               do not run",
    },
    FromSignalbox {
        component: "pointsman",
        sections: &["destinations", "routes", "tenants"],
        kept: "pointsman takes its destinations from trainset.yaml, so subscriptions that are declared \
               with yard do not deliver",
    },
    FromSignalbox {
        component: "gatehouse",
        sections: &["hosts", "tenants"],
        kept: "gatehouse takes its routes from trainset.yaml, so hosts, routes and APIs that are declared \
               with yard are not served",
    },
];

/// The components that are told to send their own lines to logbook, and roundhouse those of
/// functions too.
pub const SENDS_LINES: [&str; 5] = [
    "stationmaster",
    "goodshed",
    "roundhouse",
    "pointsman",
    "gatehouse",
];

/// `user` is who the containers run as.
pub fn generate(settings: &Settings, keys: &Keys, user: Owner) -> Result<Generated, String> {
    let mut set = set()?;
    let has = |name: &str| settings.components.iter().any(|c| c.name == name);
    let has_goodshed = has("goodshed");
    let has_logbook = has("logbook");
    let has_signalbox = has("signalbox");
    let has_gatehouse = has("gatehouse");
    let open = settings.open.as_ref();
    let behind = open.filter(|open| open.has("gatehouse"));
    let (mut parts, mut warnings, mut problems) = (Vec::new(), Vec::new(), Vec::new());
    for component in &settings.components {
        let name = component.name;
        let turntable = settings.turntable.as_ref();
        let turntable = turntable.filter(|_| name == "roundhouse");
        // Before roundhouse, which is not ready without it.
        if let Some(turntable) = turntable {
            let (image, version) = image_of(turntable, &mut set, &mut warnings)?;
            parts.extend(turntable_parts(
                turntable,
                &image,
                &version,
                has_goodshed.then(|| port_of(settings, "goodshed")),
                settings,
                user,
            ));
            // gVisor is a second wall in front of the kernel.
            if !settings.wants_gvisor() {
                warnings.push(
                    "functions can run in containers, and a mistake in the kernel is enough to get out of one: \
                     let only those declare functions whose code you trust"
                        .into(),
                );
            }
        }
        let (image, version) = image_of(component, &mut set, &mut warnings)?;
        // Where signalbox can say it, the component is told to ask, unless someone wrote it here.
        let from_signalbox = FROM_SIGNALBOX.iter().find(|one| one.component == name);
        let from_signalbox = from_signalbox.filter(|_| has_signalbox);
        let is_written = from_signalbox.is_some_and(|one| {
            let mut sections = one.sections.iter();
            sections.any(|section| component.config.contains_key(*section))
        });
        let is_told = from_signalbox.is_some() && !is_written;
        if let Some(one) = from_signalbox.filter(|_| is_written) {
            warnings.push(one.kept.into());
        }
        let mut config = defaults(name, keys, has_goodshed, is_told);
        // What gatehouse passes to a function and back has to fit there.
        if name == "roundhouse" && has_gatehouse {
            let sizes = json!({ "max_request_size": "1MiB", "max_response_size": "10MiB" });
            let server = config.get_mut("server").and_then(Value::as_object_mut);
            if let (Some(server), Value::Object(sizes)) = (server, sizes) {
                server.extend(sizes);
            }
        }
        // And what it hands over to pointsman, such as a webhook.
        if name == "pointsman" && has_gatehouse {
            if let Some(server) = config.get_mut("server").and_then(Value::as_object_mut) {
                server.insert("max_event_size".into(), json!("1MiB"));
            }
        }
        if name == "gatehouse" && has("pointsman") {
            config.insert(
                "pointsman".into(),
                json!({ "url": "http://pointsman:8080" }),
            );
        }
        if let Some(open) = behind.filter(|_| name == "gatehouse") {
            // The proxy says who called, and nothing else is believed about that.
            let server = config.get_mut("server").and_then(Value::as_object_mut);
            if let Some(server) = server {
                let proxy = format!("{}/32", open.subnet.proxy());
                server.insert("behind".into(), json!([proxy]));
            }
        }
        if name == "signalbox" && has_logbook {
            config.insert("logbook".into(), json!("http://logbook:8030"));
        }
        if SENDS_LINES.contains(&name) && has_logbook {
            config.insert("logbook".into(), json!({ "url": "http://logbook:8030" }));
        }
        if turntable.is_some() {
            config.insert(TURNTABLE.into(), json!({}));
        }
        merge(&mut config, &component.config);
        let mut extra = Vec::new();
        if name == "gatehouse" {
            match apis::take(&mut config) {
                Ok(copies) => extra = copies,
                Err(wrong) => problems.extend(wrong),
            }
        }
        let mut fixed = config.clone();
        if name == "gatehouse" {
            fixed.retain(|key, _| !READ_AGAIN.contains(&key.as_str()));
        }
        let config = pretty(&Value::Object(config));
        let mut service = service(component, &image, settings, user);
        if let Some(volumes) = service["volumes"].as_array_mut() {
            volumes.extend(turntable.map(|_| sockets(settings)));
        }
        if let Some(open) = behind.filter(|_| name == "gatehouse") {
            service["networks"] = json!({
                "default": {},
                front(open): { "ipv4_address": open.subnet.gatehouse(), "aliases": [proxy::GATEHOUSE] },
            });
        }
        let mut rest = pretty(&Value::Object(fixed));
        let again = (name == "gatehouse").then(|| {
            let files = extra.iter().flat_map(|(name, content)| [name, content]);
            let files: Vec<&String> = files.chain([&config]).collect();
            sha256(json!(files).to_string())
        });
        if let Some(path) = &component.env_file {
            match secrets(path) {
                Ok(secrets) => rest += &secrets,
                Err(problem) => problems.push(format!("components.{name}.env_file: {problem}")),
            }
        }
        parts.push(Part {
            name,
            hash: fingerprint(&version, &service, &rest),
            version,
            image,
            port: component.manage_port.unwrap_or(component.port),
            also: component.manage_port.map(|_| component.port),
            config,
            extra,
            service,
            again,
        });
    }
    // Last, so that what it passes requests to runs when it starts.
    if let Some(open) = &settings.open {
        match opening(open, &mut set, settings, user) {
            Ok(part) => parts.push(part),
            Err(problem) => problems.push(problem),
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    let services: Map<String, Value> = parts.iter().map(|part| part.labelled(settings)).collect();
    let mut compose = json!({ "name": project(&settings.name), "services": services });
    let mut networks = Map::new();
    if let Some(open) = behind {
        let subnet = open.subnet.to_string();
        let front_network = json!({ "ipam": { "config": [{ "subnet": subnet }] } });
        networks.insert(front(open), front_network);
    }
    if settings.turntable.is_some() {
        networks.insert(WAY_OUT.into(), json!({}));
    }
    if !networks.is_empty() {
        networks.insert("default".into(), json!({}));
        compose["networks"] = Value::Object(networks);
    }
    let mut to_check = compose.clone();
    if let Some(all) = to_check.as_object_mut() {
        all.remove("networks");
    }
    let services = to_check["services"].as_object_mut().into_iter().flatten();
    for (_, service) in services {
        if let Some(service) = service.as_object_mut() {
            service.remove("networks");
        }
    }
    Ok(Generated {
        parts,
        to_check: pretty(&to_check),
        compose: pretty(&compose),
        warnings,
    })
}

/// What it runs, and the version of that.
fn image_of(
    component: &Component,
    set: &mut BTreeMap<String, Tested>,
    warnings: &mut Vec<String>,
) -> Result<(String, String), String> {
    let name = component.name;
    let tested = set.remove(name);
    let Tested { version, digest } = tested.ok_or_else(|| format!("set.yaml has no {name}"))?;
    Ok(match &component.version {
        Some(other) if *other != version => {
            warnings.push(format!("{name} {other} was not tested with the others"));
            let image = format!("ghcr.io/marshalyard/{name}:{other}");
            (image, other.clone())
        }
        _ => {
            let image = format!("ghcr.io/marshalyard/{name}:{version}@{digest}");
            (image, version)
        }
    })
}

fn port_of(settings: &Settings, name: &str) -> u16 {
    let found = settings.components.iter().find(|one| one.name == name);
    found.map_or(0, |one| one.port)
}

/// turntable and its gate. Only the first gets Docker, and only the second a network.
fn turntable_parts(
    component: &Component,
    image: &str,
    version: &str,
    goodshed: Option<u16>,
    settings: &Settings,
    user: Owner,
) -> [Part; 2] {
    let project = project(&settings.name);
    let gate = format!("{project}-{GATE}");
    let mut config = Map::new();
    config.insert("name".into(), json!(project));
    config.insert("gate".into(), json!({ "container": gate }));
    let mut registries = Map::new();
    if let Some(port) = goodshed {
        // Docker itself fetches images, and it is not on the platform's network.
        registries.insert("goodshed:8070".into(), json!(format!("127.0.0.1:{port}")));
    }
    config.insert("registries".into(), Value::Object(registries));
    merge(&mut config, &component.config);
    // What the gate has no use for must not restart it.
    let mut of_gate = config.clone();
    of_gate.retain(|key, _| ["name", "gate", "networks"].contains(&key.as_str()));
    of_gate.insert("registries".into(), json!({}));

    let common = |file: String| {
        let mut service = shut_in(image, user);
        let config = json!({
            "type": "bind",
            "source": format!("./{file}"),
            "target": inside(TURNTABLE),
            "read_only": true,
            "bind": { "create_host_path": false },
        });
        service["volumes"] = json!([config, sockets(settings)]);
        if let Some(memory) = component.memory {
            service["mem_limit"] = json!(memory.to_string());
        }
        service
    };
    let mut with_docker = common(file(TURNTABLE));
    with_docker["network_mode"] = json!("none");
    if let Some(volumes) = with_docker["volumes"].as_array_mut() {
        volumes.push(json!({
            "type": "bind",
            "source": DOCKER,
            "target": DOCKER,
            "bind": { "create_host_path": false },
        }));
    }
    // Without Docker there is none, and then `turntable check` says so.
    if let Ok(socket) = std::fs::metadata(DOCKER) {
        with_docker["group_add"] = json!([socket.gid().to_string()]);
    }
    let mut on_networks = common(file(GATE));
    on_networks["command"] = json!(["gate", inside(TURNTABLE)]);
    // turntable puts it on functions' networks by this name.
    on_networks["container_name"] = json!(gate);
    on_networks["networks"] = json!({ WAY_OUT: {} });
    // Or the kernel would pass packets from one function to another.
    on_networks["sysctls"] = json!({ "net.ipv4.ip_forward": "0" });
    [
        (TURNTABLE, config, with_docker),
        (GATE, of_gate, on_networks),
    ]
    .map(|(name, config, service)| {
        let config = pretty(&Value::Object(config));
        Part {
            name,
            version: version.into(),
            image: image.into(),
            port: 0,
            also: None,
            extra: Vec::new(),
            hash: fingerprint(version, &service, &config),
            config,
            service,
            again: None,
        }
    })
}

/// The folder with the files behind which turntable and its gate listen. Nobody else can open it.
fn sockets(settings: &Settings) -> Value {
    json!({
        "type": "bind",
        "source": escaped(&settings.sockets()),
        "target": "/run/turntable",
        "bind": { "create_host_path": false },
    })
}

impl Part {
    fn labelled(&self, settings: &Settings) -> (String, Value) {
        let mut service = self.service.clone();
        service["labels"] = json!({
            HASH: self.hash,
            VERSION: self.version,
            FOLDER: escaped(&settings.folder),
        });
        (self.name.into(), service)
    }

    /// The name of its config file, next to the compose file.
    pub fn file(&self) -> String {
        match self.name {
            PROXY => proxy::CADDYFILE.into(),
            name => file(name),
        }
    }

    /// Its files, by name from where the compose file is.
    pub fn files(&self) -> Vec<(String, &String)> {
        let folder = own_folder(self.name);
        let folder = folder.map_or(String::new(), |folder| format!("{folder}/"));
        let extra = self.extra.iter();
        let extra = extra.map(|(name, content)| (format!("{folder}{name}"), content));
        [(self.file(), &self.config)]
            .into_iter()
            .chain(extra)
            .collect()
    }

    /// Makes it say whether it accepts its file, which `at` names in its container.
    pub fn checks(&self) -> Vec<String> {
        let inside = self.inside();
        let args: &[&str] = match self.name {
            PROXY => &[
                "caddy",
                "validate",
                "--adapter",
                "caddyfile",
                "--config",
                &inside,
            ],
            _ => &["check", &inside],
        };
        args.iter().map(|arg| arg.to_string()).collect()
    }

    /// The same file in its container.
    pub fn inside(&self) -> String {
        match self.name {
            PROXY => format!("{}/{}", proxy::INSIDE, proxy::CADDYFILE),
            name => inside(name),
        }
    }
}

/// The proxy, as `open` asks for it.
fn opening(
    open: &Open,
    set: &mut BTreeMap<String, Tested>,
    settings: &Settings,
    user: Owner,
) -> Result<Part, String> {
    let Tested { version, digest } = set.remove(PROXY).ok_or("set.yaml has no proxy")?;
    let image = format!("docker.io/library/caddy:{version}@{digest}");
    let mut extra = Vec::new();
    if let Tls::Files { cert, key } = &open.tls {
        let read = |path: &Path| {
            std::fs::read_to_string(path).map_err(|problem| files::at(path, &problem))
        };
        let cert = read(cert).map_err(|problem| format!("open.tls.cert: {problem}"))?;
        let key = secrets(key).map_err(|problem| format!("open.tls.key: {problem}"))?;
        extra = vec![("cert.pem".into(), cert), ("key.pem".into(), key)];
    }
    let config = proxy::caddyfile(open);
    let service = proxy_service(open, &image, &extra, settings, user);
    let mut rest = config.clone();
    for (_, content) in &extra {
        rest += content;
    }
    let status = open.status_port;
    Ok(Part {
        name: PROXY,
        hash: fingerprint(&version, &service, &rest),
        version,
        image,
        port: status,
        also: None,
        config,
        extra,
        service,
        again: None,
    })
}

fn proxy_service(
    open: &Open,
    image: &str,
    extra: &[(String, String)],
    settings: &Settings,
    user: Owner,
) -> Value {
    let status = open.status_port;
    let mut ports = vec![format!("127.0.0.1:{status}:{status}")];
    // These are for everyone, which is what `open` asks for.
    for one in &open.components {
        let port = format!("{0}:{0}", one.port);
        // pointsman and gatehouse can share one.
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    let data = settings.folder.join("data").join(PROXY);
    let file = |name: &str| {
        json!({
            "type": "bind",
            "source": format!("./{name}"),
            "target": format!("{}/{name}", proxy::INSIDE),
            "read_only": true,
            "bind": { "create_host_path": false },
        })
    };
    let folder = |name: &str| {
        json!({
            "type": "bind",
            "source": escaped(&data.join(name)),
            // The image declares these, and Docker would else make volumes for them.
            "target": format!("/{name}"),
            "bind": { "create_host_path": false },
        })
    };
    let mut volumes = vec![file(proxy::CADDYFILE), folder("data"), folder("config")];
    volumes.extend(extra.iter().map(|(name, _)| file(name)));
    let mut service = shut_in(image, user);
    // The program in the image asks for it, and does not start without.
    service["cap_add"] = json!(["NET_BIND_SERVICE"]);
    service["ports"] = json!(ports);
    service["volumes"] = json!(volumes);
    if open.has("gatehouse") {
        service["networks"] = json!({
            "default": {},
            front(open): { "ipv4_address": open.subnet.proxy() },
        });
    }
    service
}

/// A container keeps seeing the old file where a single one is mounted and then replaced. So what is
/// read again while it runs is in a folder.
pub fn own_folder(name: &str) -> Option<&str> {
    (name == "gatehouse").then_some(name)
}

fn file(name: &str) -> String {
    match own_folder(name) {
        Some(folder) => format!("{folder}/config.yaml"),
        None => format!("{name}.yaml"),
    }
}

fn inside(name: &str) -> String {
    format!("/etc/{name}/config.yaml")
}

fn usual_port(name: &str) -> u16 {
    let found = COMPONENTS.into_iter().find(|(known, _)| *known == name);
    found.map_or(0, |(_, port)| port)
}

/// What connects a component to the others.
fn defaults(name: &str, keys: &Keys, has_goodshed: bool, is_told: bool) -> Map<String, Value> {
    let mut config = Map::new();
    let listen = format!("0.0.0.0:{}", usual_port(name));
    config.insert("server".into(), json!({ "listen": listen }));
    let path = format!("/var/lib/{name}");
    config.insert("storage".into(), json!({ "path": path }));
    if name != "stationmaster" {
        let key = &keys.stationmaster;
        let stationmaster = json!({ "url": "http://stationmaster:8060", "public_key": key });
        config.insert("stationmaster".into(), stationmaster);
    }
    if is_told {
        let key = &keys.signalbox;
        let signalbox = json!({ "url": "http://signalbox:8050", "public_key": key });
        config.insert("signalbox".into(), signalbox);
    }
    match name {
        "gatehouse" => {
            let manage = format!("0.0.0.0:{MANAGE_PORT}");
            config.insert(
                "server".into(),
                json!({ "listen": listen, "manage": manage }),
            );
            config.insert(
                "roundhouse".into(),
                json!({ "url": "http://roundhouse:8090" }),
            );
        }
        // What is not told is written out, as they refuse a file that only forgot it.
        "roundhouse" => {
            if !is_told {
                config.insert("functions".into(), json!({}));
            }
            if has_goodshed {
                let goodshed = json!({ "plain_http": true, "sign_for": "goodshed" });
                let registries = json!({ "goodshed:8070": goodshed });
                config.insert("registries".into(), registries);
            }
        }
        "pointsman" if !is_told => {
            config.insert("destinations".into(), json!({}));
            config.insert("routes".into(), json!([]));
        }
        _ => {}
    }
    config
}

/// Sections are merged. Anything else replaces what was there.
fn merge(into: &mut Map<String, Value>, from: &Map<String, Value>) {
    for (key, value) in from {
        match (into.get_mut(key), value) {
            (Some(Value::Object(old)), Value::Object(new)) => merge(old, new),
            _ => {
                into.insert(key.clone(), value.clone());
            }
        }
    }
}

/// What holds for every container.
fn shut_in(image: &str, user: Owner) -> Value {
    json!({
        "image": image,
        "user": format!("{}:{}", user.0, user.1),
        "restart": "unless-stopped",
        "stop_grace_period": "30s",
        // Each connection is an open file, and Docker's usual 1024 is soon reached.
        "ulimits": { "nofile": 65536 },
        "read_only": true,
        "cap_drop": ["ALL"],
        "security_opt": ["no-new-privileges:true"],
        // The usual one never deletes anything.
        "logging": { "driver": "local" },
    })
}

fn service(component: &Component, image: &str, settings: &Settings, user: Owner) -> Value {
    let name = component.name;
    let data = settings.folder.join("data").join(name);
    let usual = usual_port(name);
    let mut published = vec![format!("127.0.0.1:{}:{usual}", component.port)];
    if let Some(port) = component.manage_port {
        published.push(format!("127.0.0.1:{port}:{MANAGE_PORT}"));
    }
    // Next to the compose file.
    let (source, target) = match own_folder(name) {
        Some(folder) => (format!("./{folder}"), format!("/etc/{name}")),
        None => (format!("./{}", file(name)), inside(name)),
    };
    let mut service = shut_in(image, user);
    // Nobody but this machine. Docker's ports pass by some firewalls, so this must not be left out.
    service["ports"] = json!(published);
    service["volumes"] = json!([
        {
            "type": "bind",
            "source": source,
            "target": target,
            "read_only": true,
            "bind": { "create_host_path": false },
        },
        {
            "type": "bind",
            "source": escaped(&data),
            "target": format!("/var/lib/{name}"),
            "bind": { "create_host_path": false },
        },
    ]);
    if let Some(memory) = component.memory {
        service["mem_limit"] = json!(memory.to_string());
    }
    if let Some(path) = &component.env_file {
        service["env_file"] = json!([escaped(path)]);
    }
    service
}

/// Compose replaces variables in what it reads, and these are not any.
fn escaped(path: &Path) -> String {
    path.display().to_string().replace('$', "$$")
}

/// What the file holds, if nobody else can read it.
fn secrets(path: &Path) -> Result<String, String> {
    let about = std::fs::metadata(path).map_err(|problem| files::at(path, &problem))?;
    if about.permissions().mode() & 0o077 != 0 {
        let path = path.display();
        return Err(format!("others can read {path}; `chmod 600` it"));
    }
    std::fs::read_to_string(path).map_err(|problem| files::at(path, &problem))
}

fn pretty(value: &Value) -> String {
    format!("{:#}\n", sorted(value))
}

/// Who writes the same settings in another order means the same.
fn sorted(value: &Value) -> Value {
    let mut value = value.clone();
    value.sort_all_objects();
    value
}

/// What decides whether a container is started anew.
fn fingerprint(version: &str, service: &Value, rest: &str) -> String {
    sha256(format!("{version}\n{}\n{rest}", sorted(service)))
}

/// The settings that differ, by name. Their values may be secrets.
pub fn differences(old: &str, new: &str) -> Vec<String> {
    let read = |text: &str| serde_json::from_str::<Value>(text).unwrap_or_default();
    let mut all = Vec::new();
    compare("", &read(old), &read(new), &mut all);
    all
}

fn compare(at: &str, old: &Value, new: &Value, into: &mut Vec<String>) {
    let (Value::Object(before), Value::Object(after)) = (old, new) else {
        if old != new {
            into.push(at.trim_start_matches('.').into());
        }
        return;
    };
    let keys = before
        .keys()
        .chain(after.keys().filter(|key| !before.contains_key(*key)));
    for key in keys {
        let of = |map: &Map<String, Value>| map.get(key).cloned().unwrap_or_default();
        compare(&format!("{at}.{key}"), &of(before), &of(after), into);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A newer trainset may put the same things together in another order.
    #[test]
    fn the_same_service_has_the_same_fingerprint() {
        let one = json!({ "image": "a", "networks": { "x": {}, "y": { "b": 1, "a": [2, 1] } } });
        let same = json!({ "networks": { "y": { "a": [2, 1], "b": 1 }, "x": {} }, "image": "a" });
        let other = json!({ "image": "a", "networks": { "x": {}, "y": { "b": 1, "a": [1, 2] } } });
        assert_eq!(fingerprint("1", &one, ""), fingerprint("1", &same, ""));
        assert_ne!(fingerprint("1", &one, ""), fingerprint("1", &other, ""));
        assert_ne!(fingerprint("1", &one, ""), fingerprint("2", &one, ""));
        assert_ne!(fingerprint("1", &one, ""), fingerprint("1", &one, "more"));
    }
}
