//! Making the platform as the file says, and saying what that would change.

use std::collections::BTreeMap;
use std::fmt::{self, Display};
use std::fs;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::config::{Settings, GATE, PROXY, TURNTABLE};
use crate::docker::{starts_with_machine, Container, Docker};
use crate::files::{self, folder};
use crate::generate::{differences, generate, own_folder, project, Generated, Part};
use crate::manage::delete;
use crate::platform::{owner, Me, Place};
use crate::proxy;
use crate::station::Station;

/// Of the disk, which images and events need.
pub const LEAST_FREE: u64 = 2 << 30;
const COMPOSE: &str = "compose.yaml";

/// Why a component has to be started, or stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Install,
    /// It is as it should be, but does not run.
    Start,
    Version(String),
    /// The settings that differ. None are named if it is something outside of its own file.
    Settings(Vec<String>),
    /// Only what it can read again while it runs, by name. None are named if it was cut off.
    Again(Vec<String>),
    /// Someone changed a generated file.
    Edited,
    /// Nobody wants it any more.
    Remove,
}

/// What has to be done, by component, in the order in which it is done.
#[derive(Debug, PartialEq)]
pub struct Plan(Vec<(String, String, Change)>);

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn of(&self, name: &str) -> Option<&Change> {
        let found = self.0.iter().find(|(component, _, _)| component == name);
        found.map(|(_, _, change)| change)
    }
}

impl Display for Plan {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, version, change) in &self.0 {
            write!(to, "  {name:<14} ")?;
            match change {
                Change::Install => writeln!(to, "install {version}")?,
                Change::Start => writeln!(to, "start; it does not run")?,
                Change::Version(old) => writeln!(to, "restart with {version} instead of {old}")?,
                Change::Settings(all) if all.is_empty() => {
                    writeln!(to, "restart with other settings of its container")?;
                }
                Change::Settings(all) => {
                    writeln!(to, "restart with a change of {}", all.join(", "))?;
                }
                Change::Again(all) if all.is_empty() => {
                    writeln!(to, "read its settings again")?;
                }
                Change::Again(all) => {
                    let all = all.join(", ");
                    writeln!(to, "read its settings again, with a change of {all}")?;
                }
                Change::Edited => writeln!(to, "restart, as a generated file was changed by hand")?,
                Change::Remove => writeln!(to, "stop and remove; its data stays")?,
            }
        }
        Ok(())
    }
}

/// Compares what should be with what is.
fn compare(
    generated: &Generated,
    containers: &BTreeMap<String, Container>,
    place: &Place,
) -> Result<Plan, String> {
    let mut plan = Vec::new();
    for part in &generated.parts {
        let live = place.generated();
        let file = files::read(&live.join(part.file()))?;
        let mut others_differ = false;
        for (name, content) in part.files().into_iter().skip(1) {
            let there = files::read(&live.join(name))?;
            others_differ |= there.as_ref() != Some(content);
        }
        let taken = files::read(&live.join(taken(part.name)))?;
        // If an `up` was cut off, the files may be new and what runs not.
        let was_told = part.again.is_none() || taken == part.again;
        let settings = |file: Option<String>| {
            let mut all = differences(&file.unwrap_or_default(), &part.config);
            if all.is_empty() && others_differ && part.name == "gatehouse" {
                all.push("API documents".into());
            }
            all
        };
        let change = match containers.get(part.name) {
            None => Change::Install,
            Some(there) if there.version != part.version => Change::Version(there.version.clone()),
            Some(there) if there.hash != part.hash => {
                match part.name {
                    // Its file is not one of settings by name.
                    PROXY if file.as_ref() != Some(&part.config) => {
                        Change::Settings(vec!["what is open".into()])
                    }
                    _ => Change::Settings(settings(file)),
                }
            }
            Some(there) if !was_told && there.is_running => Change::Again(settings(file)),
            Some(_) if !was_told => Change::Settings(settings(file)),
            _ if file.as_ref() != Some(&part.config) || others_differ => Change::Edited,
            Some(there) if !there.is_running => Change::Start,
            Some(_) => continue,
        };
        plan.push((part.name.into(), part.version.clone(), change));
    }
    for (name, there) in containers {
        if !generated.parts.iter().any(|part| part.name == name) {
            plan.push((name.clone(), there.version.clone(), Change::Remove));
        }
    }
    Ok(Plan(plan))
}

/// The file that says which files a component has taken, as it runs on when they change.
fn taken(name: &str) -> String {
    format!("{name}.taken")
}

/// Refuses what would leave the installation that is there behind, with its data.
pub fn is_the_same(
    settings: &Settings,
    containers: &BTreeMap<String, Container>,
    place: &Place,
) -> Result<(), String> {
    let folder = settings.folder.display().to_string();
    if let Some(there) = containers.values().find(|there| there.folder != folder) {
        return Err(format!(
            "folder: the components that run have their data in {}; stop them and move it yourself",
            there.folder
        ));
    }
    let old = files::read(&place.generated().join(COMPOSE))?;
    let old = old.and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
    let old = old.and_then(|compose| Some(compose["name"].as_str()?.to_string()));
    match old {
        Some(old) if old != project(&settings.name) => Err(format!(
            "name: this folder belongs to the installation {}",
            old.trim_start_matches("marshalyard-")
        )),
        _ => Ok(()),
    }
}

/// What `up` would do, and what one should know about it. Nothing is changed.
pub fn plan(settings: &Settings, me: &Me) -> Result<(Plan, Vec<String>), String> {
    let docker = Docker::new(project(&settings.name))?;
    let place = Place::new(settings);
    let containers = docker.containers()?;
    is_the_same(settings, &containers, &place)?;
    // Without a key, there is nothing yet that could differ.
    let generated = generate(settings, &place.told_keys()?, me.containers)?;
    let plan = compare(&generated, &containers, &place)?;
    Ok((plan, generated.warnings))
}

pub async fn up(settings: &Settings, me: &Me, patience: Duration) -> Result<(), String> {
    let docker = Docker::new(project(&settings.name))?;
    let place = Place::new(settings);
    let free = place.free()?;
    if free < LEAST_FREE {
        let (free, least) = (free >> 20, LEAST_FREE >> 20);
        return Err(format!(
            "only {free} MiB of the disk are free, and {least} are needed"
        ));
    }
    let _lock = place.lock()?;
    let containers = docker.containers()?;
    is_the_same(settings, &containers, &place)?;
    place.make_keys(me)?;
    if settings.open.is_some() {
        place.make_proxy_folders(me)?;
    }
    if settings.turntable.is_some() {
        place.make_sockets_folder(settings, me)?;
    }
    let owner = owner(me)?;
    let generated = generate(settings, &place.told_keys()?, me.containers)?;
    for warning in &generated.warnings {
        eprintln!("warning: {warning}");
    }
    let plan = compare(&generated, &containers, &place)?;
    ports(settings, &generated, &containers)?;
    // All of them before anything stops.
    for part in changed(&generated, &plan) {
        docker.fetch(&part.image)?;
    }

    let up = Up {
        docker,
        place,
        me,
        station: Station::new(owner, port_of(&generated, "stationmaster"), settings)?,
        patience,
    };
    let is_running = |name: &str| containers.get(name).is_some_and(|there| there.is_running);
    // roundhouse checks its functions by fetching them. By then goodshed must run, and know roundhouse, and
    // turntable too, which fetches those in containers.
    let can_fetch = is_running("goodshed")
        && is_running("roundhouse")
        && (settings.turntable.is_none() || is_running(TURNTABLE) && is_running(GATE));
    let later = |part: &Part| part.name == "roundhouse" && !can_fetch;
    let next = up.place.next();
    up.write_all(&next, &generated)?;
    let checked = changed(&generated, &plan)
        // The gate's file is a part of turntable's, and only that one has the Docker to check it with.
        .filter(|part| !later(part) && part.name != GATE)
        .try_for_each(|part| up.check(&next, part));
    // Whatever came of it. What is used is written again.
    let _ = fs::remove_dir_all(&next);
    checked?;

    let live = up.place.generated();
    for (name, _, change) in &plan.0 {
        if *change == Change::Remove {
            if name == TURNTABLE {
                // Until this is done it stays, so that an `up` that is cut off is finished by the next.
                up.docker.stop(TURNTABLE)?;
                up.docker.remove(GATE)?;
                up.docker.remove_functions()?;
            }
            up.docker.remove(name)?;
            if name == PROXY {
                // Its certificates stay with its data.
                for file in [proxy::CADDYFILE, "cert.pem", "key.pem"] {
                    delete(&live.join(file))?;
                }
            }
            println!("  {name:<14} removed; its data stays");
        }
    }
    folder(&live, 0o755, None)?;
    up.place
        .write_config(&live.join(COMPOSE), &generated.compose, me)?;
    for part in &generated.parts {
        let change = plan.of(part.name);
        if change.is_some() {
            up.write(&live, part)?;
            if later(part) {
                up.check(&live, part)?;
            }
            match change {
                Some(Change::Again(_)) => up.tell(&live, part).await?,
                _ => up.start(&live, part)?,
            }
        }
        up.ready(part).await?;
        if let Some(hash) = part.again.as_ref().filter(|_| change.is_some()) {
            tidy(&live, part)?;
            files::write(&live.join(taken(part.name)), hash, 0o600, None)?;
        }
        if part.name == "stationmaster" {
            up.introduce(&live, part, &generated).await?;
        }
        let state = match change {
            Some(Change::Again(_)) => "ready, without a restart",
            Some(_) => "ready",
            None => "ready, no change",
        };
        println!("  {:<14} {:<8} {state}", part.name, part.version);
    }
    proxy::publish_root(settings.open.as_ref(), &settings.folder)?;
    if !starts_with_machine() {
        eprintln!(
            "warning: Docker does not start with this machine, so nothing would run after a restart; \
             `systemctl enable docker.service` changes that"
        );
    }
    Ok(())
}

/// Removes the files that a component with a folder of its own had and has no more.
fn tidy(live: &Path, part: &Part) -> Result<(), String> {
    let Some(own) = own_folder(part.name) else {
        return Ok(());
    };
    let names = |at: &Path| -> Result<Vec<String>, String> {
        let failed = |problem: std::io::Error| files::at(at, &problem);
        let all = fs::read_dir(at).map_err(failed)?;
        let name = |file: fs::DirEntry| file.file_name().to_string_lossy().into_owned();
        all.map(|file| file.map(name).map_err(failed)).collect()
    };
    // Until 0.17.0 they were next to the compose file.
    delete(&live.join(format!("{}.yaml", part.name)))?;
    for name in names(live)?.iter().filter(|name| name.starts_with("api-")) {
        delete(&live.join(name))?;
    }
    let wanted = part.files();
    for name in names(&live.join(own))? {
        let name = format!("{own}/{name}");
        if !wanted.iter().any(|(one, _)| *one == name) {
            delete(&live.join(name))?;
        }
    }
    Ok(())
}

fn changed<'a>(generated: &'a Generated, plan: &'a Plan) -> impl Iterator<Item = &'a Part> {
    let parts = generated.parts.iter();
    parts.filter(|part| plan.of(part.name).is_some())
}

fn port_of(generated: &Generated, name: &str) -> u16 {
    let found = generated.parts.iter().find(|part| part.name == name);
    found.map_or(0, |part| part.port)
}

/// Finds out now if another program has a port, and not when half of it runs.
fn ports(
    settings: &Settings,
    generated: &Generated,
    containers: &BTreeMap<String, Container>,
) -> Result<(), String> {
    for part in &generated.parts {
        let has_it = containers
            .get(part.name)
            .is_some_and(|there| there.is_running);
        if has_it {
            continue;
        }
        let (name, port) = (part.name, part.port);
        let field = match name {
            PROXY => "open.status_port".into(),
            name => format!("components.{name}.port"),
        };
        let field = match part.also {
            Some(_) => format!("components.{name}.manage_port"),
            None => field,
        };
        free(Ipv4Addr::LOCALHOST, port, &field)?;
        if let Some(also) = part.also {
            let field = format!("components.{name}.port");
            free(Ipv4Addr::LOCALHOST, also, &field)?;
        }
        if let Some(open) = settings.open.as_ref().filter(|_| name == PROXY) {
            for one in &open.components {
                let field = format!("open.ports.{}", one.name);
                free(Ipv4Addr::UNSPECIFIED, one.port, &field)?;
            }
        }
    }
    Ok(())
}

fn free(at: Ipv4Addr, port: u16, field: &str) -> Result<(), String> {
    match TcpListener::bind((at, port)) {
        // Only root may try the low ones, which says nothing about who has them.
        Err(problem) if problem.kind() != ErrorKind::PermissionDenied => Err(format!(
            "port {port} is taken by another program; choose one with {field}"
        )),
        _ => Ok(()),
    }
}

struct Up<'a> {
    docker: Docker,
    place: Place,
    me: &'a Me,
    station: Station,
    patience: Duration,
}

impl Up<'_> {
    fn write_all(&self, to: &Path, generated: &Generated) -> Result<(), String> {
        folder(to, 0o755, None)?;
        for part in &generated.parts {
            self.write(to, part)?;
        }
        self.place
            .write_config(&to.join(COMPOSE), &generated.to_check, self.me)
    }

    fn write(&self, to: &Path, part: &Part) -> Result<(), String> {
        if let Some(own) = own_folder(part.name) {
            folder(&to.join(own), 0o755, None)?;
        }
        for (name, content) in part.files() {
            self.place.write_config(&to.join(name), content, self.me)?;
        }
        Ok(())
    }

    /// Lets a component read its new file.
    fn check(&self, from: &Path, part: &Part) -> Result<(), String> {
        let args = part.checks();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let checked = self.docker.once(&from.join(COMPOSE), part.name, &args);
        checked.map(drop).map_err(|problem| {
            format!(
                "{} refuses its settings, so it was not changed:\n{problem}",
                part.name
            )
        })
    }

    fn start(&self, live: &Path, part: &Part) -> Result<(), String> {
        if part.name == "stationmaster" && !self.place.has_rules() {
            self.add_owner(live, part)?;
        }
        self.docker.start(&live.join(COMPOSE), part.name)
    }

    /// Makes a component read its files again, and waits until it did.
    async fn tell(&self, live: &Path, part: &Part) -> Result<(), String> {
        let web = &self.station.web;
        let Some((before, whole)) = web.reloads(part.name, part.port).await? else {
            return self.start(live, part);
        };
        self.docker.hang_up(part.name)?;
        let start = Instant::now();
        loop {
            // It counts from zero if it was started again meanwhile, and then it has read them too.
            let now = web.reloads(part.name, part.port).await.ok().flatten();
            match now {
                Some((all, now)) if all < before || now > whole => return Ok(()),
                Some((all, _)) if all > before => {
                    let log = self.docker.log(part.name);
                    let name = part.name;
                    return Err(format!(
                        "{name} did not take all of its new settings. It wrote:\n{log}"
                    ));
                }
                _ if start.elapsed() > self.patience => {
                    let (name, seconds) = (part.name, self.patience.as_secs());
                    return Err(format!(
                        "{name} did not read its settings again within {seconds} s"
                    ));
                }
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }

    /// stationmaster must not run meanwhile.
    fn add_owner(&self, live: &Path, part: &Part) -> Result<(), String> {
        let key = self.station.owner_key();
        let args = ["operator", "add", &part.inside(), "owner", &key];
        self.docker
            .once(&live.join(COMPOSE), part.name, &args)
            .map(drop)
    }

    async fn ready(&self, part: &Part) -> Result<(), String> {
        let ready = self
            .station
            .web
            .ready(part.name, part.port, self.patience)
            .await;
        ready.map_err(|problem| {
            let log = self.docker.log(part.name);
            format!("{problem}\nThose after it were not changed. It wrote:\n{log}")
        })
    }

    /// Tells stationmaster about the owner and the components, as far as it does not know them.
    async fn introduce(
        &self,
        live: &Path,
        part: &Part,
        generated: &Generated,
    ) -> Result<(), String> {
        if !self.station.knows_owner().await? {
            // The database or the key was lost. An operator can only be added from outside.
            self.docker.stop(part.name)?;
            self.add_owner(live, part)?;
            self.docker.start(&live.join(COMPOSE), part.name)?;
            self.ready(part).await?;
        }
        self.station.make_default_tenant().await?;
        for part in &generated.parts {
            // These say nothing to stationmaster, and nothing asks them who they are.
            if ["stationmaster", TURNTABLE, GATE, PROXY].contains(&part.name) {
                continue;
            }
            let key = self.place.public_key(part.name)?;
            let key = key.ok_or_else(|| format!("{} has no key", part.name))?;
            self.station.register(part.name, &key).await?;
        }
        Ok(())
    }
}
