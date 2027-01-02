//! Where everything is on this machine, and whose it is.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use telegraph::identity::{Identity, Key, SHORT, SIGN_IN};

use crate::config::{Settings, COMPONENTS, PROXY};
use crate::files::{self, folder, Owner};
use crate::generate::Keys;

/// The images' own user.
const CONTAINERS: Owner = Owner(65532, 65532);

/// Who runs trainset.
#[derive(Debug, Clone)]
pub struct Me {
    /// Who the containers run as.
    pub containers: Owner,
    /// The person, also behind `sudo`. None if files belong to them anyway.
    person: Option<Owner>,
    home: PathBuf,
    is_root: bool,
}

impl Me {
    /// As root, the containers get a user of their own. Anyone else can give files to nobody, so theirs
    /// run as they do.
    pub fn find(env: &dyn Fn(&str) -> Option<String>) -> Result<Self, String> {
        let user = rustix::process::geteuid().as_raw();
        let group = rustix::process::getegid().as_raw();
        let home = env("HOME").map(PathBuf::from);
        if user != 0 {
            return Ok(Self {
                containers: Owner(user, group),
                person: None,
                home: home.ok_or("HOME is not set")?,
                is_root: false,
            });
        }
        let number = |name: &str| env(name).and_then(|id| id.parse().ok());
        let (person, home) = match (number("SUDO_UID"), number("SUDO_GID")) {
            (Some(user), Some(group)) => {
                let accounts = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
                let home = home_of(&accounts, user);
                (
                    Owner(user, group),
                    Some(home.ok_or("your home folder is not known")?),
                )
            }
            _ => (Owner(0, 0), home),
        };
        Ok(Self {
            containers: CONTAINERS,
            person: Some(person),
            home: home.ok_or("HOME is not set")?,
            is_root: true,
        })
    }

    pub fn is_root(&self) -> bool {
        self.is_root
    }

    pub fn operator_key(&self) -> PathBuf {
        self.home.join(".config/marshalyard/operator.key")
    }

    /// The owner of what a component stores.
    pub fn component(&self) -> Option<Owner> {
        self.is_root.then_some(self.containers)
    }
}

/// `sudo` can leave HOME as it was or set it to root's, so it is looked up.
pub fn home_of(accounts: &str, user: u32) -> Option<PathBuf> {
    accounts.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        let is_theirs = fields.get(2)?.parse() == Ok(user);
        is_theirs
            .then(|| fields.get(5).map(PathBuf::from))
            .flatten()
    })
}

/// The owner, as it is known here. No key is made.
fn known_owner(me: &Me) -> Result<Identity, String> {
    let path = me.operator_key();
    if !path.exists() {
        let path = path.display();
        return Err(format!("there is no key at {path}; `trainset up` makes it"));
    }
    owner(me)
}

/// The folder of an installation.
pub struct Place {
    folder: PathBuf,
}

impl Place {
    pub fn new(settings: &Settings) -> Self {
        Self {
            folder: settings.folder.clone(),
        }
    }

    pub fn generated(&self) -> PathBuf {
        self.folder.join("generated")
    }

    /// What is being checked, before anything uses it.
    pub fn next(&self) -> PathBuf {
        self.folder.join("next")
    }

    pub fn backups(&self) -> PathBuf {
        self.folder.join("backups")
    }

    pub fn data(&self, component: &str) -> PathBuf {
        self.folder.join("data").join(component)
    }

    pub fn has_rules(&self) -> bool {
        self.data("stationmaster").join("stationmaster.db").exists()
    }

    /// Where a component looks for its own key.
    fn key(&self, component: &str) -> PathBuf {
        let file = match component {
            "stationmaster" => "stationmaster.key",
            _ => "identity.key",
        };
        self.data(component).join(file)
    }

    /// Held for as long as something is changed. It ends with the process, however that ends.
    pub fn lock(&self) -> Result<File, String> {
        folder(&self.folder, 0o755, None)?;
        let path = self.folder.join("lock");
        let file = File::create(&path).map_err(|problem| files::at(&path, &problem))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err("another trainset is changing this".into()),
            Err(TryLockError::Error(problem)) => Err(files::at(&path, &problem)),
        }
    }

    /// The public key of a component, if it has one. Nothing is made.
    pub fn public_key(&self, component: &str) -> Result<Option<String>, String> {
        let path = self.key(component);
        match std::fs::exists(&path) {
            Ok(false) => Ok(None),
            Ok(true) => open(&path).map(|key| Some(key.public().to_string())),
            Err(problem) => Err(files::at(&path, &problem)),
        }
    }

    /// The keys that components are told, as far as they are there.
    pub fn told_keys(&self) -> Result<Keys, String> {
        Ok(Keys {
            stationmaster: self.public_key("stationmaster")?.unwrap_or_default(),
            signalbox: self.public_key("signalbox")?.unwrap_or_default(),
        })
    }

    /// Makes the key of every component, and the folder that it is in, unless they are there.
    pub fn make_keys(&self, me: &Me) -> Result<(), String> {
        for (component, _) in COMPONENTS {
            folder(&self.data(component), 0o700, me.component())?;
            make(&self.key(component), me.component())?;
        }
        Ok(())
    }

    /// Where the proxy keeps its certificates and what Caddy remembers.
    pub fn make_proxy_folders(&self, me: &Me) -> Result<(), String> {
        let proxy = self.data(PROXY);
        for path in [proxy.clone(), proxy.join("data"), proxy.join("config")] {
            folder(&path, 0o700, me.component())?;
        }
        Ok(())
    }

    /// Where turntable and its gate make the files behind which they listen. Whoever can open those can
    /// start containers, so it is for the components alone.
    pub fn make_sockets_folder(&self, settings: &Settings, me: &Me) -> Result<(), String> {
        folder(&settings.sockets(), 0o700, me.component())
    }

    /// How many bytes of the disk are free.
    pub fn free(&self) -> Result<u64, String> {
        let mut at: &Path = &self.folder;
        while !at.exists() {
            at = at.parent().unwrap_or(Path::new("/"));
        }
        let about = rustix::fs::statvfs(at).map_err(|problem| files::at(at, &problem.into()))?;
        Ok(about.f_bavail.saturating_mul(about.f_frsize))
    }

    /// Writes a file that a container reads, and that others on this machine do not.
    pub fn write_config(&self, path: &Path, text: &str, me: &Me) -> Result<(), String> {
        match me.is_root {
            true => files::write(path, text, 0o640, Some(Owner(0, me.containers.1))),
            false => files::write(path, text, 0o600, None),
        }
    }
}

/// The key of whoever owns the installation, which is made if there is none.
pub fn owner(me: &Me) -> Result<Identity, String> {
    let path = me.operator_key();
    // Each one that is made belongs to the person, also under `sudo`.
    let made = path.parent().and_then(Path::parent);
    folder(made.unwrap_or(&me.home), 0o700, me.person)?;
    folder(path.parent().unwrap_or(&me.home), 0o700, me.person)?;
    Ok(Identity {
        name: OWNER.parse()?,
        key: Arc::new(make(&path, me.person)?),
    })
}

/// A token of the owner for one component: an hour for goodshed, where one signs in, and else for one request.
pub fn token(me: &Me, component: &str) -> Result<String, String> {
    if !COMPONENTS.iter().any(|(name, _)| *name == component) {
        return Err(format!("there is no component {component}"));
    }
    let owner = known_owner(me)?;
    let valid = match component {
        "goodshed" => SIGN_IN,
        _ => SHORT,
    };
    let audience = telegraph::guard::component(component)?;
    Ok(owner.token(&owner.name, &[&audience], valid))
}

pub const OWNER: &str = "stationmaster::account/owner";

fn open(path: &Path) -> Result<Key, String> {
    Key::open(path).map_err(|problem| {
        let said = files::at(path, &problem);
        // Some say where it is themselves.
        let twice = format!("{0}: {0}", path.display());
        said.replacen(&twice, &path.display().to_string(), 1)
    })
}

fn make(path: &Path, owner: Option<Owner>) -> Result<Key, String> {
    let is_new = !path.exists();
    let key = open(path)?;
    if is_new {
        files::give(path, owner).map_err(|problem| files::at(path, &problem))?;
    }
    Ok(key)
}
