//! Installing Docker and gVisor, if whoever runs trainset agrees.

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::process::Command;

use crate::docker::Found;
use crate::generate::Gvisor;

/// Asks something of a person. Nothing if there is nobody to ask.
pub type Ask<'a> = &'a mut dyn FnMut(&str) -> Option<String>;

const DEB: &str = "\
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install --yes ca-certificates curl
install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://download.docker.com/linux/SYSTEM/gpg -o /etc/apt/keyrings/docker.asc
chmod a+r /etc/apt/keyrings/docker.asc
echo \"deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/docker.asc] \\
  https://download.docker.com/linux/SYSTEM RELEASE stable\" >/etc/apt/sources.list.d/docker.list
apt-get update
apt-get install --yes --no-remove docker-ce docker-ce-cli containerd.io docker-compose-plugin
";
const FEDORA: &str = "\
curl -fsSL https://download.docker.com/linux/fedora/docker-ce.repo -o /etc/yum.repos.d/docker-ce.repo
dnf install --assumeyes docker-ce docker-ce-cli containerd.io docker-compose-plugin
";
const ARCH: &str = "pacman -S --needed --noconfirm docker docker-compose\n";
/// Not its socket, which starts it only once someone uses it: after a restart, nothing would run until then.
const START: &str = "systemctl enable --now docker.service\n";

/// It is checked before anything is unpacked. Docker only reads its file again, and no container notices.
const GVISOR: &str = "\
folder=$(mktemp -d)
curl -fsSL https://storage.googleapis.com/gvisor/releases/release/VERSION/PROCESSOR/gvisor.tar.zstd -o \"$folder/gvisor.tar.zstd\"
echo \"SUM  $folder/gvisor.tar.zstd\" | sha512sum -c
tar --zstd -xf \"$folder/gvisor.tar.zstd\" -C /usr/local/bin
rm -r \"$folder\"
/usr/local/bin/runsc install
systemctl reload docker.service
";

/// What `/etc/os-release` says by this name.
fn field<'a>(about: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = about.lines().filter_map(|line| line.split_once('='));
    let found = lines.find(|(key, _)| *key == name);
    found.map(|(_, value)| value.trim_matches(['"', '\'']))
}

fn is_like(about: &str, name: &str) -> bool {
    let like = field(about, "ID_LIKE").unwrap_or_default();
    field(about, "ID") == Some(name) || like.split(' ').any(|other| other == name)
}

/// The commands that install Docker, as its own documentation has them, or those of Arch.
/// `about` is what `/etc/os-release` holds.
pub fn commands(about: &str) -> Option<String> {
    let field = |name| field(about, name);
    let is_like = |name| is_like(about, name);
    let deb = |system: &str, release: &str| {
        // It becomes part of a command.
        let is_name = !release.is_empty() && release.chars().all(|c| c.is_ascii_alphanumeric());
        is_name.then(|| DEB.replace("SYSTEM", system).replace("RELEASE", release))
    };
    let install = if is_like("arch") {
        ARCH.into()
    } else if is_like("ubuntu") {
        // Those made from Ubuntu have names of their own for their releases.
        deb(
            "ubuntu",
            field("UBUNTU_CODENAME").or(field("VERSION_CODENAME"))?,
        )?
    } else if field("ID") == Some("debian") {
        deb("debian", field("VERSION_CODENAME")?)?
    } else if field("ID") == Some("fedora") {
        FEDORA.into()
    } else {
        return None;
    };
    Some(install + START)
}

/// Installs Docker after asking. `run` runs a script as root.
pub fn docker(
    about: &str,
    is_root: bool,
    ask: Ask<'_>,
    run: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let Some(commands) = commands(about) else {
        return Err(
            "Docker is missing, and trainset does not know how to install it here; \
                    see https://docs.docker.com/engine/install/"
                .into(),
        );
    };
    let shown = shown(&commands);
    let by_hand = format!("Docker is missing. As root, these commands install it:\n\n{shown}");
    if !is_root {
        return Err(by_hand);
    }
    let question = format!(
        "Docker is missing. These commands install it and start it with the machine:\n\n{shown}\nRun them? [y/N] "
    );
    match ask(&question) {
        None => Err(by_hand),
        Some(answer) if is_yes(&answer) => run(&commands),
        Some(_) => Err("Docker was not installed, and nothing was changed.".into()),
    }
}

fn shown(commands: &str) -> String {
    commands.lines().map(|line| format!("  {line}\n")).collect()
}

fn is_yes(answer: &str) -> bool {
    ["y", "yes"].contains(&answer.to_lowercase().as_str())
}

/// The commands that install gVisor, or bring it to this version. None if there is none for this processor.
pub fn gvisor_commands(about: &str, arch: &str, tested: &Gvisor) -> Option<String> {
    let unpacker = if is_like(about, "arch") {
        "command -v zstd || pacman -S --needed --noconfirm zstd\n"
    } else if is_like(about, "debian") || is_like(about, "ubuntu") {
        "command -v zstd || { apt-get update && apt-get install --yes zstd; }\n"
    } else if is_like(about, "fedora") {
        "command -v zstd || dnf install --assumeyes zstd\n"
    } else {
        ""
    };
    let install = GVISOR
        .replace("VERSION", &tested.version)
        .replace("PROCESSOR", arch)
        .replace("SUM", tested.sha512.get(arch)?);
    Some(unpacker.to_string() + &install)
}

/// Sees to gVisor if functions are to run behind it. `machine` is what `/etc/os-release` holds, and the processor.
/// Without one it is an error, and with an older one a warning.
pub fn gvisor(
    found: &Found,
    tested: &Gvisor,
    machine: (&str, &str),
    is_root: bool,
    ask: Ask<'_>,
    run: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let wanted = &tested.version;
    let why = match found {
        // Versions are dates.
        Found::Ours(version) if version < wanted => {
            format!(
                "gVisor {version} is installed, and {wanted} is the one tested with this trainset"
            )
        }
        Found::Missing => "gVisor is missing, and turntable's `engine.runtime` is `runsc`".into(),
        _ => return Ok(None),
    };
    let (about, arch) = machine;
    let commands = gvisor_commands(about, arch, tested)
        .ok_or_else(|| format!("{why}. There is none for this processor, {arch}."))?;
    let shown = shown(&commands);
    let by_hand = format!("{why}. As root, these commands install it:\n\n{shown}");
    let question = format!("{why}. These commands install it:\n\n{shown}\nRun them? [y/N] ");
    let answer = is_root.then(|| ask(&question)).flatten();
    match (answer, found) {
        (Some(answer), _) if is_yes(&answer) => run(&commands).map(|()| None),
        (Some(_), Found::Missing) => {
            Err("gVisor was not installed, and nothing was changed.".into())
        }
        (None, Found::Missing) => Err(by_hand),
        (Some(_), _) => Ok(Some(why)),
        (None, _) => Ok(Some(by_hand)),
    }
}

/// Runs a script, and stops at the first command that fails.
pub fn run(script: &str) -> Result<(), String> {
    let status = Command::new("sh").args(["-exc", script]).status();
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err("it could not be installed; the reason is above".into()),
        Err(problem) => Err(format!("sh: {problem}")),
    }
}

/// Asks at the terminal, also if the input is something else, as in `curl | sh`.
pub fn ask(question: &str) -> Option<String> {
    let mut terminal = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()?;
    terminal.write_all(question.as_bytes()).ok()?;
    let mut answer = String::new();
    BufReader::new(terminal).read_line(&mut answer).ok()?;
    Some(answer.trim().into())
}
