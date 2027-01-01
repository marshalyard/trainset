//! The documents of gatehouse's APIs. `spec` in its settings names a file of this machine, of which
//! its container gets a copy.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde_json::{Map, Value};

use crate::files;

/// The largest document that gatehouse takes.
const LARGEST: u64 = 512 << 10;

/// The copies to be written, by name, with `config` pointing at where they are in the container.
pub fn take(config: &mut Map<String, Value>) -> Result<Vec<(String, String)>, Vec<String>> {
    let (mut copies, mut problems) = (Vec::new(), Vec::new());
    let tenants = config.get_mut("tenants").and_then(Value::as_object_mut);
    for (tenant, settings) in tenants.into_iter().flatten() {
        let apis = settings.get_mut("apis").and_then(Value::as_object_mut);
        for (api, settings) in apis.into_iter().flatten() {
            // What is not a text, gatehouse refuses itself.
            let Some(Value::String(spec)) = settings.get_mut("spec") else {
                continue;
            };
            let field = format!("components.gatehouse.config.tenants.{tenant}.apis.{api}");
            match copy(tenant, api, spec) {
                Ok((name, document)) => {
                    *spec = format!("/etc/gatehouse/{name}");
                    copies.push((name, document));
                }
                Err(problem) => problems.push(format!("{field}: {problem}")),
            }
        }
    }
    match problems.is_empty() {
        true => Ok(copies),
        false => Err(problems),
    }
}

fn copy(tenant: &str, api: &str, spec: &str) -> Result<(String, String), String> {
    // They become part of a file name.
    for name in [tenant, api] {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_".contains(&b);
        if name.is_empty() || !name.bytes().all(plain) {
            return Err(format!(
                "`{name}` is not a name, of letters, digits, `-` and `_`"
            ));
        }
    }
    let path = Path::new(spec);
    if !path.is_absolute() {
        return Err("spec: must be a whole path".into());
    }
    let failed = |problem: std::io::Error| format!("spec: {}", files::at(path, &problem));
    // A file only: reading a pipe or a device could take for ever.
    if !std::fs::metadata(path).map_err(failed)?.is_file() {
        return Err(format!("spec: {spec} is not a file"));
    }
    let mut document = String::new();
    let file = File::open(path).map_err(failed)?;
    file.take(LARGEST + 1)
        .read_to_string(&mut document)
        .map_err(failed)?;
    if document.len() as u64 > LARGEST {
        return Err(format!("spec: {spec} is larger than 512 KiB"));
    }
    Ok((format!("api-{tenant}.{api}.yaml"), document))
}
