//! A machine with the tests' own Docker. The real one is used by `tests/end-to-end.sh`.
#![allow(dead_code)]

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;
use tempfile::TempDir;

pub const ALL: [&str; 7] = [
    "stationmaster",
    "goodshed",
    "logbook",
    "signalbox",
    "roundhouse",
    "pointsman",
    "gatehouse",
];

pub struct Machine {
    dir: TempDir,
    ports: Vec<u16>,
    /// For whatever else a test opens.
    more: [u16; 4],
    /// gatehouse's second port.
    manage_port: u16,
}

impl Drop for Machine {
    fn drop(&mut self) {
        for (_, container) in self.containers() {
            let id = container["pid"].to_string();
            let _ = Command::new("kill").args(["-9", &id]).output();
        }
    }
}

/// What it printed, and whether it did what it was asked.
pub struct Said {
    pub ok: bool,
    pub text: String,
}

impl From<Output> for Said {
    fn from(output: Output) -> Self {
        let all = [output.stdout, output.stderr].concat();
        Self {
            ok: output.status.success(),
            text: String::from_utf8_lossy(&all).into_owned(),
        }
    }
}

/// Whether the components are the real programs.
pub fn is_real(component: &str) -> bool {
    std::env::var_os(format!("TRAINSET_TEST_{}", component.to_uppercase())).is_some()
}

/// A port that no other machine of these tests gets. The system would hand out the same one again before a component
/// has it, and then the component of another machine answers there.
fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let next = std::process::id().wrapping_mul(1000) + NEXT.fetch_add(1, Ordering::Relaxed);
        // Below those that systems hand out themselves.
        let port = 10_000 + (next % 20_000) as u16;
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

impl Machine {
    pub fn new() -> Self {
        let machine = Self {
            dir: TempDir::new().unwrap(),
            ports: ALL.map(|_| free_port()).into(),
            more: [free_port(), free_port(), free_port(), free_port()],
            manage_port: free_port(),
        };
        for folder in ["docker", "home"] {
            fs::create_dir(machine.path(folder)).unwrap();
        }
        machine.set(&[]);
        machine
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn port(&self, component: &str) -> u16 {
        let at = ALL.iter().position(|name| *name == component);
        self.ports[at.unwrap()]
    }

    pub fn free(&self, which: usize) -> u16 {
        self.more[which]
    }

    /// Writes `trainset.yaml`, with more settings of some components.
    pub fn set(&self, more: &[(&str, &str)]) {
        self.write(
            &format!("folder: '{}'\n", self.path("yard").display()),
            more,
        );
    }

    pub fn write(&self, start: &str, more: &[(&str, &str)]) {
        let mut yaml = format!("{start}components:\n");
        for name in ALL {
            yaml += &format!("  {name}:\n    port: {}\n", self.port(name));
            // Whatever the set says of them, so that the tests do not change with it.
            yaml += "    version: 0.0.1\n";
            if name == "gatehouse" {
                yaml += &format!("    manage_port: {}\n", self.manage_port);
            }
            for (_, settings) in more.iter().filter(|(component, _)| *component == name) {
                yaml += &format!("    {settings}\n");
            }
        }
        // Only there if asked for.
        for (_, settings) in more.iter().filter(|(name, _)| *name == "turntable") {
            yaml += &format!("  turntable:\n    version: 0.0.1\n    {settings}\n");
        }
        fs::write(self.path("trainset.yaml"), yaml).unwrap();
    }

    pub fn command(&self, verb: &str) -> Command {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake");
        let path = std::env::var("PATH").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_trainset"));
        command
            .arg(verb)
            .env("PATH", format!("{}:{path}", fake.display()))
            .env("HOME", self.path("home"))
            .env("FAKE_DOCKER", self.path("docker"))
            .env("TRAINSET_CONFIG", self.path("trainset.yaml"));
        command
    }

    pub fn run(&self, verb: &str) -> Said {
        self.command(verb).output().unwrap().into()
    }

    /// Runs it at a terminal of its own, where someone answers a question that ends like this.
    pub fn typing(&self, verbs: &[&str], question: &str, answer: &str) -> Said {
        let typing = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/type.py");
        self.through(&[typing, question, answer], verbs)
    }

    /// Runs it where nobody can be asked.
    pub fn alone(&self, verbs: &[&str]) -> Said {
        let alone = "import os, sys; os.setsid(); os.execv(sys.argv[1], sys.argv[1:])";
        self.through(&["-c", alone], verbs)
    }

    fn through(&self, python: &[&str], verbs: &[&str]) -> Said {
        let mut command = Command::new("python3");
        command.args(python);
        command.arg(env!("CARGO_BIN_EXE_trainset")).args(verbs);
        for (name, value) in self.command("").get_envs() {
            command.env(name, value.unwrap());
        }
        command.output().unwrap().into()
    }

    #[track_caller]
    pub fn up(&self) -> String {
        let said = self.run("up");
        assert!(said.ok, "{}", said.text);
        said.text
    }

    #[track_caller]
    pub fn refuses(&self, reason: &str) -> String {
        let said = self.run("up");
        assert!(!said.ok, "it did it: {}", said.text);
        assert!(said.text.contains(reason), "{}", said.text);
        said.text
    }

    pub fn containers(&self) -> Vec<(String, Value)> {
        let text = fs::read_to_string(self.path("docker/containers.json"));
        let all: Value = text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap());
        let all = all.as_object().cloned().unwrap_or_default();
        all.into_iter().collect()
    }

    /// The process of each component, which changes when it is started again.
    pub fn processes(&self) -> Vec<(String, u64)> {
        let running = self.containers().into_iter();
        let running = running.filter(|(_, container)| container["state"] == "running");
        let named = running.map(|(name, container)| {
            let name = name.rsplit('-').next().unwrap().to_string();
            (name, container["pid"].as_u64().unwrap())
        });
        named.collect()
    }

    /// Which components run as another process than before.
    #[track_caller]
    pub fn restarted(&self, act: impl FnOnce()) -> Vec<String> {
        let before = self.processes();
        act();
        let after = self.processes().into_iter();
        let new = after.filter(|one| !before.contains(one));
        new.map(|(name, _)| name).collect()
    }

    /// The calls of `docker` since the last time.
    pub fn calls(&self) -> Vec<String> {
        let path = self.path("docker/calls");
        let calls = fs::read_to_string(&path).unwrap_or_default();
        let _ = fs::remove_file(path);
        calls.lines().map(str::to_string).collect()
    }

    pub fn is(&self, state: &str, on: bool) {
        let path = self.path("docker").join(state);
        match on {
            true => fs::write(path, "").unwrap(),
            false => fs::remove_file(path).unwrap(),
        }
    }

    pub fn generated(&self, file: &str) -> Value {
        let path = self.path("yard/generated").join(file);
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    pub fn mode(&self, path: &str) -> u32 {
        let about = fs::metadata(self.path(path)).unwrap();
        about.permissions().mode() & 0o777
    }

    pub fn kill(&self, component: &str) {
        let (_, id) = self
            .processes()
            .into_iter()
            .find(|(name, _)| name == component)
            .unwrap();
        let id = id.to_string();
        assert!(Command::new("kill").arg(&id).status().unwrap().success());
        while Command::new("kill")
            .args(["-0", &id])
            .output()
            .unwrap()
            .status
            .success()
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
