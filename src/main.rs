//! trainset: marshalyard on one Linux machine, with one command.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use trainset::config::{self, Settings};
use trainset::files;
use trainset::platform::Me;
use trainset::up;

const USAGE: &str = "usage:
  trainset up       make the platform as the file says; also changes and repairs it
  trainset plan     show what `up` would change, and change nothing
  trainset --version | --help

The file is /etc/marshalyard/trainset.yaml, or what TRAINSET_CONFIG names.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["--version" | "-V"] => {
            println!("trainset {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["up"] => run_up(),
        ["plan"] => run_plan(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn path() -> PathBuf {
    let named = env("TRAINSET_CONFIG");
    named.map_or("/etc/marshalyard/trainset.yaml".into(), PathBuf::from)
}

/// Without a file, the defaults are used.
fn load(path: &Path) -> Result<Settings, String> {
    let text = files::read(path)?.unwrap_or_default();
    config::load(&text).map_err(|problems| format!("{}:\n{problems}", path.display()))
}

fn run_plan() -> Result<(), String> {
    let (plan, warnings) = up::plan(&load(&path())?, &Me::find(&env)?)?;
    for warning in warnings {
        eprintln!("warning: {warning}");
    }
    match plan.is_empty() {
        true => println!("Everything is as the file says."),
        false => print!("{plan}"),
    }
    Ok(())
}

/// How long a component may take to be ready.
fn patience() -> Result<Duration, String> {
    let Some(text) = env("TRAINSET_PATIENCE") else {
        return Ok(Duration::from_secs(60));
    };
    telegraph::config::duration(&text).map_err(|problem| format!("TRAINSET_PATIENCE {problem}"))
}

fn run_up() -> Result<(), String> {
    let (path, me, patience) = (path(), Me::find(&env)?, patience()?);
    let settings = load(&path)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|problem| problem.to_string())?;
    // First, as it says how to go on if something is refused. All of it is a comment.
    if files::read(&path)?.is_none() {
        if let Some(folder) = path.parent() {
            files::folder(folder, 0o755, None)?;
        }
        files::write(&path, config::TEMPLATE, 0o644, None)?;
    }
    runtime.block_on(up::up(&settings, &me, patience))?;
    println!();
    println!(
        "Only this machine can reach it. Your key: {}",
        me.operator_key().display()
    );
    println!("Settings: {}", path.display());
    Ok(())
}
