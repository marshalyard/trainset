//! What is asked of the components once they run.

use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{HeaderMap, Method, Request, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use serde_json::{json, Value};
use telegraph::client::{describe, http, Http};
use telegraph::guard::component;
use telegraph::identity::{Identity, Name};

use crate::config::PROXY;

/// For one request, to this machine.
const TIMEOUT: Duration = Duration::from_secs(10);
const MOST: usize = 4 << 20;
const BETWEEN: Duration = Duration::from_millis(100);

/// Asks a component what everyone may know.
pub struct Web {
    http: Http,
}

pub struct Station {
    pub web: Web,
    owner: Identity,
    audience: Name,
    /// Of stationmaster.
    port: u16,
}

impl Web {
    pub fn new() -> Result<Self, String> {
        let (http, _) = http(false).map_err(|problem| problem.to_string())?;
        Ok(Self { http })
    }

    async fn send(
        &self,
        method: Method,
        port: u16,
        path: &str,
        body: Option<&Value>,
        headers: HeaderMap,
    ) -> Result<(StatusCode, String), String> {
        let body = body.map(Value::to_string).unwrap_or_default();
        let mut request = Request::new(Full::new(Bytes::from(body)));
        *request.method_mut() = method;
        let address = format!("http://127.0.0.1:{port}{path}").parse();
        *request.uri_mut() = address.map_err(|_| "not an address")?;
        *request.headers_mut() = headers;
        let answer = async {
            let answer = self.http.request(request).await.map_err(|p| describe(&p))?;
            let status = answer.status();
            let body = Limited::new(answer.into_body(), MOST).collect().await;
            let body = body.map_err(|problem| problem.to_string())?.to_bytes();
            Ok((status, String::from_utf8_lossy(&body).into_owned()))
        };
        let answer = tokio::time::timeout(TIMEOUT, answer).await;
        answer.unwrap_or_else(|_| Err("no answer in time".into()))
    }

    async fn get(&self, port: u16, path: &str) -> Result<(StatusCode, String), String> {
        self.send(Method::GET, port, path, None, HeaderMap::new())
            .await
    }

    /// Waits until a component serves, and is connected to stationmaster if it should be.
    pub async fn ready(
        &self,
        component: &str,
        port: u16,
        patience: Duration,
    ) -> Result<(), String> {
        let start = Instant::now();
        loop {
            let problem = match self.is_ready(component, port).await {
                Ok(()) => return Ok(()),
                Err(problem) => problem,
            };
            if start.elapsed() > patience {
                let seconds = patience.as_secs();
                return Err(format!(
                    "{component} is not ready after {seconds} s: {problem}"
                ));
            }
            tokio::time::sleep(BETWEEN).await;
        }
    }

    /// How often a component read its files again, and how often it took all of them. `None` if it does
    /// not say, as old versions.
    pub async fn reloads(&self, component: &str, port: u16) -> Result<Option<(u64, u64)>, String> {
        let (_, metrics) = self.get(port, "/metrics").await?;
        let metric = format!("{component}_reloads_total{{result=\"");
        let results = metrics.lines().filter_map(|line| {
            let (result, count) = line.strip_prefix(&metric)?.split_once("\"} ")?;
            Some((result == "whole", count.parse::<u64>().ok()?))
        });
        let sum = |(all, whole), (is_whole, count)| {
            let more = if is_whole { count } else { 0 };
            (all + count, whole + more)
        };
        Ok(results.fold(None, |sums, one| Some(sum(sums.unwrap_or((0, 0)), one))))
    }

    pub async fn is_ready(&self, component: &str, port: u16) -> Result<(), String> {
        let (status, _) = self.get(port, "/readyz").await?;
        if status != StatusCode::OK {
            return Err(format!("it answers {}", status.as_u16()));
        }
        // The proxy says nothing to stationmaster.
        if component == "stationmaster" || component == PROXY {
            return Ok(());
        }
        let (_, metrics) = self.get(port, "/metrics").await?;
        let connected = format!("{component}_stationmaster_connected 1");
        match metrics.lines().any(|line| line == connected) {
            true => Ok(()),
            false => Err("it is not connected to stationmaster".into()),
        }
    }
}

impl Station {
    pub fn new(owner: Identity, port: u16) -> Result<Self, String> {
        Ok(Self {
            web: Web::new()?,
            owner,
            audience: component("stationmaster")?,
            port,
        })
    }

    pub fn owner_key(&self) -> String {
        self.owner.key.public().to_string()
    }

    /// Asks stationmaster as the owner.
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(StatusCode, String), String> {
        let headers = self.owner.headers(&self.audience);
        self.web.send(method, self.port, path, body, headers).await
    }

    /// Whether stationmaster knows the owner by this key.
    pub async fn knows_owner(&self) -> Result<bool, String> {
        let path = "/v1/account/owner";
        let (status, said) = self.send(Method::GET, path, None).await?;
        match status {
            StatusCode::OK => Ok(true),
            StatusCode::UNAUTHORIZED => Ok(false),
            _ => Err(format!("stationmaster answers {}: {said}", status.as_u16())),
        }
    }

    /// Makes something, or changes it if its `fields` are others. Says whether it did.
    async fn set(&self, path: &str, fields: Value) -> Result<bool, String> {
        let (status, said) = self.send(Method::GET, path, None).await?;
        if status == StatusCode::OK {
            let there: Value = serde_json::from_str(&said).unwrap_or_default();
            let wanted = fields.as_object().into_iter().flatten();
            if wanted
                .into_iter()
                .all(|(field, value)| there["spec"][field] == *value)
            {
                return Ok(false);
            }
        }
        let put = self.send(Method::PUT, path, Some(&fields));
        let (status, said) = put.await?;
        match status.is_success() {
            true => Ok(true),
            false => Err(format!("stationmaster refused {path}: {said}")),
        }
    }

    /// Makes the tenant that everything belongs to that names none. Its first admin is the owner.
    pub async fn make_default_tenant(&self) -> Result<bool, String> {
        self.set("/v1/tenant/default", json!({})).await
    }

    pub async fn register(&self, component: &str, public_key: &str) -> Result<bool, String> {
        let fields = json!({ "component": component, "key": public_key });
        self.set(&format!("/v1/component/{component}"), fields)
            .await
    }
}
