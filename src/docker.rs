//! The command `docker`, which does all the work with containers.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::generate::{FOLDER, HASH, VERSION};

/// What turntable puts on all that it makes, with the name that it was given.
const FUNCTIONS: &str = "marshalyard.turntable";

/// A container as Docker shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub is_running: bool,
    pub hash: String,
    pub version: String,
    pub folder: String,
}

pub struct Docker {
    project: String,
}

/// Runs `docker` and gives what it writes, or what it says is wrong.
fn docker(args: &[&str]) -> Result<String, String> {
    let output = Command::new("docker")
        .args(args)
        .stdin(Stdio::null())
        .output();
    let output = output.map_err(|problem| match problem.kind() {
        ErrorKind::NotFound => {
            "Docker is missing; install it, and start it with the machine".into()
        }
        _ => format!("docker: {problem}"),
    })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    // A component that refuses its file says why there, too.
    let said = String::from_utf8_lossy(&output.stderr);
    Err(said.trim().to_string())
}

impl Docker {
    /// Makes sure that it is there and answers.
    pub fn new(project: String) -> Result<Self, String> {
        docker(&["info", "--format", "{{.ServerVersion}}"]).map_err(|problem| {
            if problem.starts_with("Docker is missing") {
                return problem;
            }
            format!(
                "Docker does not answer; is it running, and may you use it? It says:\n{problem}"
            )
        })?;
        docker(&["compose", "version"]).map_err(|_| {
            "Docker Compose is missing; its package is often called docker-compose".to_string()
        })?;
        Ok(Self { project })
    }

    /// The containers of this installation, by component.
    pub fn containers(&self) -> Result<BTreeMap<String, Container>, String> {
        let project = format!("label=com.docker.compose.project={}", self.project);
        let label = |name: &str| format!("{{{{.Label \"{name}\"}}}}");
        let format = [
            label("com.docker.compose.service"),
            "{{.State}}".into(),
            label(HASH),
            label(VERSION),
            label(FOLDER),
        ];
        let listed = docker(&[
            "ps",
            "--all",
            "--filter",
            &project,
            // Not those of single commands.
            "--filter",
            "label=com.docker.compose.oneoff=False",
            "--format",
            &format.join("\t"),
        ])?;
        let container = |line: &str| {
            let mut fields = line.split('\t').map(str::to_string);
            let mut next = || fields.next().unwrap_or_default();
            let name = next();
            let container = Container {
                is_running: next() == "running",
                hash: next(),
                version: next(),
                folder: next(),
            };
            (name, container)
        };
        Ok(listed.lines().map(container).collect())
    }

    /// Gets an image, unless it is there.
    pub fn fetch(&self, image: &str) -> Result<(), String> {
        if docker(&["image", "inspect", "--format", "{{.Id}}", image]).is_ok() {
            return Ok(());
        }
        println!("  fetching {image}");
        docker(&["pull", "--quiet", image])
            .map(drop)
            .map_err(|problem| format!("cannot fetch {image}: {problem}"))
    }

    fn compose(&self, file: &Path, args: &[&str]) -> Result<String, String> {
        let file = file.display().to_string();
        docker(&[&["compose", "--file", &file], args].concat())
    }

    /// Runs one command of a component, in a container of its own.
    pub fn once(&self, file: &Path, component: &str, args: &[&str]) -> Result<String, String> {
        let run = ["run", "--rm", "--no-deps", "--no-TTY", component];
        self.compose(file, &[&run, args].concat())
    }

    /// Starts a component with what the file says now, whatever ran before.
    pub fn start(&self, file: &Path, component: &str) -> Result<(), String> {
        let up = ["up", "--detach", "--no-deps", "--force-recreate", component];
        self.compose(file, &up).map(drop)
    }

    /// Gives a component the time that its compose file says.
    pub fn stop(&self, component: &str) -> Result<(), String> {
        for id in self.ids(component)?.lines() {
            docker(&["stop", id])?;
        }
        Ok(())
    }

    /// Makes a component read its files again.
    pub fn hang_up(&self, component: &str) -> Result<(), String> {
        for id in self.ids(component)?.lines() {
            docker(&["kill", "--signal", "HUP", id])?;
        }
        Ok(())
    }

    /// Starts a component that was stopped, as it was.
    pub fn go_on(&self, component: &str) -> Result<(), String> {
        for id in self.ids(component)?.lines() {
            docker(&["start", id])?;
        }
        Ok(())
    }

    fn ids(&self, component: &str) -> Result<String, String> {
        // By project, as the file may not have it any more.
        let service = format!("label=com.docker.compose.service={component}");
        let project = format!("label=com.docker.compose.project={}", self.project);
        docker(&[
            "ps", "--all", "--quiet", "--filter", &project, "--filter", &service,
        ])
    }

    /// Stops a component and removes its container. Its data is not in there.
    pub fn remove(&self, component: &str) -> Result<(), String> {
        self.stop(component)?;
        for id in self.ids(component)?.lines() {
            docker(&["rm", id])?;
        }
        Ok(())
    }

    /// Ends the containers of functions. Without turntable and roundhouse, nobody else would.
    pub fn end_functions(&self) -> Result<(), String> {
        let ours = format!("label={FUNCTIONS}={}", self.project);
        for id in docker(&["ps", "--all", "--quiet", "--filter", &ours])?.lines() {
            docker(&["rm", "--force", id])?;
        }
        Ok(())
    }

    /// Removes all that turntable made but images. Its gate must be gone, as it is on functions' networks.
    pub fn remove_functions(&self) -> Result<(), String> {
        self.end_functions()?;
        let ours = format!("label={FUNCTIONS}={}", self.project);
        for id in docker(&["network", "ls", "--quiet", "--filter", &ours])?.lines() {
            docker(&["network", "rm", id])?;
        }
        Ok(())
    }

    /// Removes what Compose made besides the components: the network, and a single command that was cut off.
    pub fn remove_rest(&self) -> Result<(), String> {
        let project = format!("label=com.docker.compose.project={}", self.project);
        for id in docker(&["ps", "--all", "--quiet", "--filter", &project])?.lines() {
            docker(&["rm", "--force", id])?;
        }
        for id in docker(&["network", "ls", "--quiet", "--filter", &project])?.lines() {
            docker(&["network", "rm", id])?;
        }
        Ok(())
    }

    /// The last lines that a component wrote.
    pub fn log(&self, component: &str) -> String {
        let ids = self.ids(component).unwrap_or_default();
        let Some(id) = ids.lines().next() else {
            return String::new();
        };
        let output = Command::new("docker")
            .args(["logs", "--tail", "20", id])
            .output();
        let output = output.map(|output| [output.stdout, output.stderr].concat());
        String::from_utf8_lossy(&output.unwrap_or_default()).into_owned()
    }
}

/// Whether the command is there at all.
pub fn is_there() -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|folder| folder.join("docker").is_file())
}

/// Whether Docker starts with the machine. Some systems start it only when someone uses it, and until
/// then nothing would run after a restart. Nothing is said where there is no systemd.
pub fn starts_with_machine() -> bool {
    let enabled = Command::new("systemctl")
        .args(["is-enabled", "docker.service"])
        .output();
    enabled.map_or(true, |output| output.status.success())
}

/// Where `up` puts gVisor.
const RUNSC: &str = "/usr/local/bin/runsc";

/// What Docker has of gVisor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Missing,
    /// This version, where `up` puts it.
    Ours(String),
    /// Someone else looks after it, such as a package.
    Another,
}

pub fn gvisor() -> Found {
    // If Docker does not answer, that is said later, with what to do.
    let Ok(runtimes) = docker(&["info", "--format", "{{json .Runtimes}}"]) else {
        return Found::Another;
    };
    let runtimes: Value = serde_json::from_str(&runtimes).unwrap_or_default();
    let Some(runsc) = runtimes.get("runsc") else {
        return Found::Missing;
    };
    if runsc["path"] != RUNSC {
        return Found::Another;
    }
    let output = Command::new(RUNSC).arg("--version").output();
    let said = output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
    let said = said.unwrap_or_default();
    let version = said
        .split_whitespace()
        .find_map(|word| word.strip_prefix("release-"));
    // Docker knows it, but it does not run.
    version.map_or(Found::Missing, |version| Found::Ours(version.into()))
}
