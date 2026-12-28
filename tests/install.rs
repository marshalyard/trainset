//! Which commands install Docker, and that they run only if someone agrees.

use std::process::Command;

use trainset::install::{commands, docker};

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
