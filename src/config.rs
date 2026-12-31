//! `trainset.yaml`: what this installation is like.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::{Map, Value};
use telegraph::config::{parse, size, Check, Errors};

use crate::generate::{FROM_SIGNALBOX, SENDS_LINES};

/// Each component with its port, in the order in which they start.
pub const COMPONENTS: [(&str, u16); 6] = [
    ("stationmaster", 8060),
    ("goodshed", 8070),
    ("logbook", 8030),
    ("signalbox", 8050),
    ("roundhouse", 8090),
    ("pointsman", 8080),
];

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
    /// Those that are wanted, in the order of [`COMPONENTS`].
    pub components: Vec<Component>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub name: &'static str,
    /// Another than the tested one.
    pub version: Option<String>,
    /// On this machine. In its container it is always the usual one.
    pub port: u16,
    /// The most bytes that its container may use.
    pub memory: Option<u64>,
    pub env_file: Option<PathBuf>,
    /// What goes over the defaults of its own file.
    pub config: Map<String, Value>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: Option<String>,
    folder: Option<PathBuf>,
    open: Option<Value>,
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
    // Not silently ignored: someone could rely on them.
    if file.open.is_some() {
        check.fail("open", "this version of trainset cannot do that yet");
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
    for name in given.keys() {
        check.fail(&format!("components.{name}"), "there is no such component");
    }
    let mut ports = BTreeMap::new();
    for component in &components {
        if let Some(other) = ports.insert(component.port, component.name) {
            let field = format!("components.{}.port", component.name);
            check.fail(&field, &format!("{other} has {} already", component.port));
        }
    }
    check.finish(Settings {
        name,
        folder,
        keep,
        backs_up_logs,
        components,
    })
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
    Component {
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
