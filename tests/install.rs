//! Which commands install Docker and gVisor, and that they run only if someone agrees.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use trainset::docker::Found;
use trainset::generate::Gvisor;
use trainset::install::{commands, docker, gvisor, gvisor_commands};

const ARCH: &str = "NAME=\"Arch Linux\"\nID=arch\n";

#[test]
fn each_system_has_its_commands() {
    for (about, wanted) in [
        (ARCH, "pacman -S"),
        ("ID=cachyos\nID_LIKE=arch\n", "pacman -S"),
        (
            "ID=debian\nVERSION_CODENAME=trixie\n",
            "linux/debian trixie stable",
        ),
        (
            "ID=ubuntu\nID_LIKE=debian\nVERSION_CODENAME=noble\nUBUNTU_CODENAME=noble\n",
            "linux/ubuntu noble stable",
        ),
        (
            "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\nVERSION_CODENAME=wilma\nUBUNTU_CODENAME=noble\n",
            "linux/ubuntu noble stable",
        ),
        ("ID=fedora\nVERSION_ID=44\n", "dnf install"),
    ] {
        let script = commands(about).expect(about);
        assert!(script.contains(wanted), "{script}");
        // The socket alone would leave everything stopped after a restart.
        assert!(script.ends_with("systemctl enable --now docker.service\n"));
        // Whoever is in the group is root without being asked.
        assert!(!script.contains("usermod") && !script.contains("groupadd"));
        let read = Command::new("sh").args(["-nc", &script]).status().unwrap();
        assert!(read.success(), "{script}");
    }
}

#[test]
fn others_are_told_to_do_it_themselves() {
    for about in [
        "",
        "ID=alpine\n",
        "ID=debian\n",
        // It would be part of a command.
        "ID=debian\nVERSION_CODENAME=\"a; reboot\"\n",
    ] {
        assert_eq!(commands(about), None, "{about}");
        let result = docker(about, true, &mut |_| panic!(), &mut |_| panic!());
        assert!(result
            .unwrap_err()
            .contains("https://docs.docker.com/engine/install/"));
    }
}

#[test]
fn nothing_is_installed_without_a_yes() {
    let mut never = |_: &str| panic!("it was installed");
    for answer in ["", "n", "yess", "no y"] {
        let result = docker(ARCH, true, &mut |_| Some(answer.into()), &mut never);
        assert!(result.unwrap_err().contains("was not installed"));
    }
    // Nobody to ask, or nobody who may: they see the commands.
    let alone = docker(ARCH, true, &mut |_| None, &mut never);
    assert!(alone.unwrap_err().contains("  pacman -S"));
    let anyone = docker(ARCH, false, &mut |_| panic!("asked"), &mut never);
    assert!(anyone.unwrap_err().contains("  pacman -S"));
}

#[test]
fn what_was_shown_is_what_runs() {
    for answer in ["y", "Y", "yes"] {
        let (mut shown, mut ran) = (String::new(), String::new());
        let mut ask = |question: &str| {
            shown = question.into();
            Some(answer.into())
        };
        let mut run = |script: &str| {
            ran = script.into();
            Ok(())
        };
        docker(ARCH, true, &mut ask, &mut run).unwrap();
        assert_eq!(Some(&ran), commands(ARCH).as_ref());
        assert!(ran.lines().all(|line| shown.contains(line)));
    }
}

fn tested() -> Gvisor {
    Gvisor {
        version: "20261228.0".into(),
        sha512: [("x86_64", "ab12"), ("aarch64", "cd34")]
            .map(|(arch, sum)| (arch.into(), sum.into()))
            .into(),
    }
}

fn gvisor_on(
    found: Found,
    is_root: bool,
    answer: Option<&str>,
) -> (Result<Option<String>, String>, Option<String>) {
    let mut ran = None;
    let mut run = |script: &str| {
        ran = Some(script.to_string());
        Ok(())
    };
    let mut ask = |question: &str| {
        assert!(question.contains("sha512sum -c"), "{question}");
        answer.map(Into::into)
    };
    let machine = (ARCH, "x86_64");
    let said = gvisor(&found, &tested(), machine, is_root, &mut ask, &mut run);
    (said, ran)
}

#[test]
fn gvisor_is_checked_before_it_is_unpacked() {
    for (about, arch, wanted) in [
        (ARCH, "x86_64", ["pacman -S", "/20261228.0/x86_64/", "ab12"]),
        (
            "ID=debian\n",
            "aarch64",
            ["apt-get", "/20261228.0/aarch64/", "cd34"],
        ),
        ("ID=fedora\n", "x86_64", ["dnf", "/x86_64/", "ab12"]),
        ("ID=other\n", "x86_64", ["https://", "/x86_64/", "ab12"]),
    ] {
        let script = gvisor_commands(about, arch, &tested()).unwrap();
        for part in wanted {
            assert!(script.contains(part), "{script}");
        }
        let at = |part: &str| script.find(part).unwrap();
        assert!(at("sha512sum -c") < at("tar --zstd"), "{script}");
        assert!(at("tar --zstd") < at("runsc install"), "{script}");
        // A restart would end all containers, and a reload is enough.
        assert!(script.ends_with("systemctl reload docker.service\n"));
        let read = Command::new("sh").args(["-nc", &script]).status().unwrap();
        assert!(read.success(), "{script}");
    }
    assert!(gvisor_commands(ARCH, "riscv64", &tested()).is_none());
}

#[test]
fn a_wrong_download_of_gvisor_is_not_unpacked() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bin");
    std::fs::create_dir(&path).unwrap();
    // What it calls writes down that it was called. Only the sum is really checked.
    for name in ["curl", "tar", "zstd", "systemctl"] {
        let script = match name {
            "curl" => "#!/bin/sh\nfor to; do :; done\necho wrong >\"$to\"\n".into(),
            name => format!(
                "#!/bin/sh\necho {name} >>'{}/called'\n",
                folder.path().display()
            ),
        };
        let file = path.join(name);
        std::fs::write(&file, script).unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).unwrap();
    }
    if !Path::new("/usr/bin/sha512sum").exists() {
        let file = path.join("sha512sum");
        std::fs::write(&file, "#!/bin/sh\nexec shasum -a 512 \"$@\"\n").unwrap();
        std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).unwrap();
    }
    let script = gvisor_commands(ARCH, "x86_64", &tested()).unwrap();
    let all = format!("{}:/usr/bin:/bin", path.display());
    let output = Command::new("sh")
        .args(["-ec", &script])
        .env("PATH", all)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!folder.path().join("called").exists(), "{output:?}");
}

#[test]
fn a_missing_gvisor_is_installed_after_a_yes() {
    let (said, ran) = gvisor_on(Found::Missing, true, Some("y"));
    assert_eq!(said, Ok(None));
    assert_eq!(ran, gvisor_commands(ARCH, "x86_64", &tested()));
    // Without it, functions would have one wall less than the file says. So nothing goes on.
    for (is_root, answer, problem) in [
        (true, Some("n"), "gVisor was not installed"),
        (true, None, "  tar --zstd"),
        (false, Some("y"), "  tar --zstd"),
    ] {
        let (said, ran) = gvisor_on(Found::Missing, is_root, answer);
        assert!(said.unwrap_err().contains(problem));
        assert_eq!(ran, None);
    }
}

#[test]
fn an_older_gvisor_is_replaced_after_a_yes() {
    let older = || Found::Ours("20261130.0".into());
    let (said, ran) = gvisor_on(older(), true, Some("y"));
    assert_eq!(said, Ok(None));
    assert!(ran.is_some());
    // It still is a wall, so the rest goes on.
    for (is_root, answer) in [(true, Some("n")), (true, None), (false, None)] {
        let (said, ran) = gvisor_on(older(), is_root, answer);
        let warning = said.unwrap().expect("a warning");
        assert!(warning.contains("20261130.0") && warning.contains("20261228.0"));
        assert_eq!(ran, None);
    }
}

#[test]
fn a_gvisor_that_is_right_or_not_ours_is_left_alone() {
    for found in [
        Found::Ours("20261228.0".into()),
        Found::Ours("20270104.0".into()),
        Found::Another,
    ] {
        assert_eq!(gvisor_on(found, true, Some("y")), (Ok(None), None));
    }
}
