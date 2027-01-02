//! trainset: marshalyard on one Linux machine, with one command.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use tokio::runtime::{Builder, Runtime};

use trainset::config::{self, Settings};
use trainset::platform::{token, Me};
use trainset::{backup, docker, files, generate, install, manage, proxy, up, update};

const USAGE: &str = "usage:
  trainset up       make the platform as the file says; also changes and repairs it
  trainset plan     show what `up` would change, and change nothing
  trainset status   show how each component is
  trainset update   get the newest trainset, back up, and then `up`
  trainset token --for <component>
                    a token of the owner, for signing in at goodshed or for one request
  trainset backup   stop everything for a moment, and copy it into one file
  trainset restore <file>
                    bring a backup back, where there is no data yet
  trainset down     stop everything until the next `up`
  trainset remove [--data]
                    remove everything but the data, or that too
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
        ["status"] => match run_status() {
            Ok(true) => Ok(()),
            // It has said what is wrong.
            Ok(false) => return ExitCode::FAILURE,
            Err(problem) => Err(problem),
        },
        ["update"] => run_update(),
        ["token", "--for", component] => {
            let token = Me::find(&env).and_then(|me| token(&me, component));
            token.map(|token| println!("{token}"))
        }
        ["backup"] => run_backup(),
        ["restore", file] => Me::find(&env)
            .and_then(|me| backup::restore(Path::new(file), &path(), &me))
            .and_then(|()| run_up()),
        ["down"] => load(&path()).and_then(|settings| manage::down(&settings)),
        ["remove"] => run_remove(false),
        ["remove", "--data"] => run_remove(true),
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
    let settings = load(&path())?;
    let (plan, warnings) = up::plan(&settings, &Me::find(&env)?)?;
    if settings.wants_gvisor() && docker::gvisor() == docker::Found::Missing {
        eprintln!("warning: gVisor is missing; `up` shows how to install it, and asks first");
    }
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

fn run_status() -> Result<bool, String> {
    let (settings, me) = (load(&path())?, Me::find(&env)?);
    runtime()?.block_on(manage::status(&settings, &me))
}

fn run_backup() -> Result<(), String> {
    let (path, patience) = (path(), patience()?);
    let settings = load(&path)?;
    let done = runtime()?.block_on(backup::backup(&settings, &path, patience))?;
    println!("\n{}", done.display());
    println!("It holds private keys and is not encrypted. It is on the same disk, so copy it somewhere else, too.");
    for secrets in settings
        .components
        .iter()
        .filter_map(|c| c.env_file.as_ref())
    {
        println!("{} is not in it.", secrets.display());
    }
    Ok(())
}

fn run_update() -> Result<(), String> {
    let (path, me) = (path(), Me::find(&env)?);
    let settings = load(&path)?;
    if !settings.folder.join("data").exists() {
        return Err("nothing is installed here yet; `trainset up` installs it".into());
    }
    let own = env!("CARGO_PKG_VERSION");
    let from = env("TRAINSET_DOWNLOAD").unwrap_or_else(|| update::LATEST.into());
    let program = std::env::current_exe().map_err(|problem| problem.to_string())?;
    let stage = settings.folder.join("updating");
    if let Some(new) = update::program(&stage, &from, &program, own)? {
        println!("trainset {own} -> {new}\n");
        // The new one knows its set, so it does the rest.
        let problem = Command::new(&program).arg("update").exec();
        return Err(files::at(&program, &problem));
    }
    let (plan, _) = up::plan(&settings, &me)?;
    if plan.is_empty() {
        gvisor(&settings, &me)?;
        println!("Everything is up to date: trainset {own}.");
        return Ok(());
    }
    println!("{plan}");
    let (kept, _) = backup::copy(&settings, &path)?;
    let kept = kept.display();
    println!("The data from before is in {kept}\n");
    run_up().map_err(|problem| {
        format!(
            "{problem}\n\nThe data from before the update is in {kept}. Read `Updating` in trainset's README before \
             you restore it."
        )
    })
}

fn run_remove(with_data: bool) -> Result<(), String> {
    let path = path();
    manage::remove(&load(&path)?, &path, with_data, &mut install::ask)
}

fn runtime() -> Result<Runtime, String> {
    let mut builder = Builder::new_current_thread();
    let runtime = builder.enable_all().build();
    runtime.map_err(|problem| problem.to_string())
}

/// Before anything is changed, as functions would otherwise have one wall less than the file says.
fn gvisor(settings: &Settings, me: &Me) -> Result<(), String> {
    if !settings.wants_gvisor() {
        return Ok(());
    }
    let (found, tested) = (docker::gvisor(), generate::gvisor()?);
    let about = files::read(Path::new("/etc/os-release"))?.unwrap_or_default();
    let warning = install::gvisor(
        &found,
        &tested,
        (&about, std::env::consts::ARCH),
        me.is_root(),
        &mut install::ask,
        &mut install::run,
    )?;
    if let Some(warning) = warning {
        eprintln!("warning: {warning}");
    }
    Ok(())
}

fn run_up() -> Result<(), String> {
    let (path, me, patience) = (path(), Me::find(&env)?, patience()?);
    let settings = load(&path)?;
    if !docker::is_there() {
        let about = files::read(Path::new("/etc/os-release"))?.unwrap_or_default();
        install::docker(&about, me.is_root(), &mut install::ask, &mut install::run)?;
    }
    gvisor(&settings, &me)?;
    // First, as it says how to go on if something is refused. All of it is a comment.
    if files::read(&path)?.is_none() {
        if let Some(folder) = path.parent() {
            files::folder(folder, 0o755, None)?;
        }
        files::write(&path, config::TEMPLATE, 0o644, None)?;
    }
    runtime()?.block_on(up::up(&settings, &me, patience))?;
    println!();
    match &settings.open {
        Some(open) => println!("{}", proxy::how_to_reach(open, &settings.folder)),
        None => println!("Only this machine can reach it."),
    }
    println!("Your key: {}", me.operator_key().display());
    println!("Settings: {}", path.display());
    Ok(())
}
