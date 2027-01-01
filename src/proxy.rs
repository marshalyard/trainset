//! The proxy that opens the platform to other machines: Caddy, which adds TLS.

use std::fmt::Write;
use std::path::Path;

use crate::config::{Open, Tls, COMPONENTS, PROXY};
use crate::files;

/// Where the proxy finds its files.
pub const INSIDE: &str = "/etc/caddy";
pub const CADDYFILE: &str = "Caddyfile";

/// All that a component lets others reach. The rest, such as `/metrics`, stays on this machine.
fn paths(component: &str) -> &'static str {
    match component {
        "stationmaster" => "/v1/*",
        "goodshed" => "/v2/*",
        "pointsman" => "/events /tenants/*/events",
        _ => "",
    }
}

pub fn caddyfile(open: &Open) -> String {
    let mut file = String::from(
        "{\n\
         \tadmin off\n\
         \t# Other machines have to trust the certificate, not this one.\n\
         \tskip_install_trust\n\
         \t# Tokens must not be sent without TLS, so there is nothing to redirect.\n\
         \tauto_https disable_redirects\n\
         \tservers {\n\
         \t\t# HTTP/3 goes over UDP, on which nothing is published.\n\
         \t\tprotocols h1 h2\n\
         \t\ttimeouts {\n\
         \t\t\tread_header 10s\n\
         \t\t\tidle 2m\n\
         \t\t}\n\
         \t}\n\
         }\n",
    );
    // Only this machine can reach it: it says that the proxy has read this file and serves.
    let status = open.status_port;
    let _ = write!(
        file,
        "\nhttp://:{status} {{\n\trespond /readyz 200\n\trespond 404\n}}\n"
    );
    let tls = match &open.tls {
        Tls::Own => "\ttls internal\n".to_string(),
        Tls::Acme => {
            "\ttls {\n\t\tissuer acme {\n\t\t\tdisable_http_challenge\n\t\t}\n\t}\n".into()
        }
        Tls::Files { .. } => format!("\ttls {INSIDE}/cert.pem {INSIDE}/key.pem\n"),
    };
    for opened in &open.components {
        let (name, outside) = (opened.name, opened.port);
        let found = COMPONENTS.into_iter().find(|(known, _)| *known == name);
        let inside = found.map_or(0, |(_, port)| port);
        let address = &open.address;
        let paths = paths(name);
        let _ = write!(
            file,
            "\n{address}:{outside} {{\n{tls}\
             \t@others path {paths}\n\
             \thandle @others {{\n\
             \t\treverse_proxy {name}:{inside} {{\n\
             \t\t\ttransport http {{\n\
             \t\t\t\t# The components close a connection that was idle for 10 seconds.\n\
             \t\t\t\tkeepalive 5s\n\
             \t\t\t}}\n\
             \t\t}}\n\
             \t}}\n\
             \thandle {{\n\
             \t\trespond 404\n\
             \t}}\n\
             }}\n"
        );
    }
    file
}

/// Where the certificate that others have to trust is put for them to fetch.
pub const ROOT: &str = "ca.crt";

/// Copies the certificate that the proxy made itself to where anyone may read it, or removes the copy
/// if there is no such certificate any more. It is not a secret.
pub fn publish_root(open: Option<&Open>, folder: &Path) -> Result<(), String> {
    let to = folder.join(ROOT);
    if !open.is_some_and(|open| open.tls == Tls::Own) {
        return match std::fs::remove_file(&to) {
            Err(problem) if problem.kind() != std::io::ErrorKind::NotFound => {
                Err(files::at(&to, &problem))
            }
            _ => Ok(()),
        };
    }
    let from = folder
        .join("data")
        .join(PROXY)
        .join("data/caddy/pki/authorities/local/root.crt");
    let root = files::read(&from)?;
    let root =
        root.ok_or_else(|| format!("the proxy made no certificate at {}", from.display()))?;
    // The proxy can write there, and could link to any file: only a certificate is handed out.
    if !is_certificate(&root) {
        return Err(format!("{} is not a certificate", from.display()));
    }
    files::write(&to, &root, 0o644, None)
}

/// What someone on another machine has to know.
pub fn how_to_reach(open: &Open, folder: &Path) -> String {
    let address = &open.address;
    let mut said = String::from("Other machines can reach:\n");
    for one in &open.components {
        let _ = writeln!(said, "  {:<14} https://{address}:{}", one.name, one.port);
    }
    said += "stationmaster decides what they may do there. Docker's ports pass by some firewalls, such as ufw.\n";
    if open.tls != Tls::Own {
        return said;
    }
    let root = folder.join(ROOT);
    let _ = write!(
        said,
        "\nEach of them has to trust this installation's certificate once:\n  \
         scp {address}:{} marshalyard-ca.crt\n",
        root.display()
    );
    let registry = open.components.iter().find(|one| one.name == "goodshed");
    if let Some(goodshed) = registry {
        // Docker leaves the usual port out of the name.
        let at = match goodshed.port {
            443 => address.clone(),
            port => format!("{address}:{port}"),
        };
        let _ = writeln!(
            said,
            "  sudo install -D -m 644 marshalyard-ca.crt /etc/docker/certs.d/{at}/ca.crt   # for Docker"
        );
    }
    said += "  curl --cacert marshalyard-ca.crt ...                                   # for curl\n";
    said
}

/// One certificate in the form of PEM, and nothing before or after it.
fn is_certificate(text: &str) -> bool {
    let body = text
        .trim_end()
        .strip_prefix("-----BEGIN CERTIFICATE-----\n");
    let body = body.and_then(|rest| rest.strip_suffix("\n-----END CERTIFICATE-----"));
    body.is_some_and(|body| !body.contains('-'))
}
