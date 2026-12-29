//! Putting the newest trainset in place of this one. It brings the newest set of components, which `up` then installs.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use crate::files::{self, folder, sha256};
use crate::manage::delete;

/// Where the newest release is, as in `install.sh`.
pub const LATEST: &str = "https://github.com/marshalyard/trainset/releases/latest/download";
const SUMS: &str = "SHA256SUMS";

/// Replaces `program` if the release at `from` is newer than `own`, and gives its version. The download is kept in
/// `stage` meanwhile, which only its owner may see.
pub fn program(
    stage: &Path,
    from: &str,
    program: &Path,
    own: &str,
) -> Result<Option<String>, String> {
    delete(stage)?;
    folder(stage, 0o700, None)?;
    let done = replace(stage, from, program, own);
    delete(stage)?;
    done
}

fn replace(stage: &Path, from: &str, program: &Path, own: &str) -> Result<Option<String>, String> {
    let sums = get(stage, from, SUMS)?;
    let sums = fs::read_to_string(&sums).map_err(|problem| files::at(&sums, &problem))?;
    let arch = std::env::consts::ARCH;
    let end = format!("-{arch}-linux.tar.gz");
    let found = sums.lines().find_map(|line| {
        let (sum, file) = line.split_once("  ")?;
        let version = file.strip_prefix("trainset-")?.strip_suffix(&end)?;
        // Nothing but a version, so that the name cannot lead elsewhere.
        let is_version = version
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.');
        is_version.then_some((sum, file, version))
    });
    let (sum, file, version) = found.ok_or_else(|| format!("{from} has no trainset for {arch}"))?;
    if number(version) <= number(own) {
        return Ok(None);
    }

    let archive = get(stage, from, file)?;
    let bytes = fs::read(&archive).map_err(|problem| files::at(&archive, &problem))?;
    if sha256(bytes) != sum {
        return Err(format!(
            "the checksum of {file} is wrong, so nothing was changed"
        ));
    }
    let inside = format!("{}/trainset", file.trim_end_matches(".tar.gz"));
    let mut tar = Command::new("tar");
    tar.arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(stage)
        .arg(&inside);
    run(tar, "the download cannot be unpacked")?;

    // Beside its place, so that it takes it at once.
    let mut new = program.as_os_str().to_owned();
    new.push(".new");
    let new = Path::new(&new);
    let wrong = |problem| files::at(new, &problem);
    delete(new)?;
    fs::copy(stage.join(inside), new).map_err(wrong)?;
    fs::set_permissions(new, fs::Permissions::from_mode(0o755)).map_err(wrong)?;
    let mut check = Command::new(new);
    check.arg("--version");
    let said = run(check, "the new program does not run");
    if said.as_deref().map(str::trim) != Ok(format!("trainset {version}").as_str()) {
        delete(new)?;
        said?;
        return Err(format!(
            "{file} is not trainset {version}, so nothing was changed"
        ));
    }
    fs::rename(new, program).map_err(|problem| files::at(program, &problem))?;
    Ok(Some(version.into()))
}

/// A version as numbers, to compare. One that is not made of numbers is the oldest.
pub fn number(version: &str) -> Vec<u64> {
    let parts = version.split('.').map(str::parse);
    parts.collect::<Result<_, _>>().unwrap_or_default()
}

/// Fetches one file of a release with `curl`, as `install.sh` does.
fn get(stage: &Path, from: &str, file: &str) -> Result<std::path::PathBuf, String> {
    let to = stage.join(file);
    let url = format!("{from}/{file}");
    let mut curl = Command::new("curl");
    curl.arg("-fsSL");
    // Not to be led elsewhere, either.
    if from.starts_with("https://") {
        curl.args(["--proto", "=https"]);
    }
    curl.arg(&url).arg("-o").arg(&to);
    run(
        curl,
        &format!("{url} cannot be downloaded, so nothing was changed"),
    )?;
    Ok(to)
}

fn run(mut command: Command, failed: &str) -> Result<String, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .map_err(|problem| format!("{failed}: {program}: {problem}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!("{failed}: {}", said.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
