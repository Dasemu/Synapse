//! Client of the server's self-update endpoint (`/admin/update`, `docs/server.md`) and of its
//! public health check. Needs no graph: it is about the server.

use crate::error::{Error, Result};
use crate::protocol::{Health, UpdateStatus};
use reqwest::{Method, Response, StatusCode};
use std::time::Duration;

/// What the server answered to an update request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminReply {
    Status(UpdateStatus),
    /// The server has no update token configured.
    Disabled,
    /// Wrong update token.
    Unauthorized,
    RateLimited,
    /// No answer, or a proxy saying that the server is not there: normal while it restarts.
    Unreachable,
}

#[derive(Debug, Clone)]
pub struct ServerAdmin {
    http: reqwest::Client,
    base: String,
}

impl ServerAdmin {
    pub fn new(server_url: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("synapse-sync/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            http,
            base: server_url.trim().trim_end_matches('/').to_string(),
        })
    }

    /// The version the server runs.
    pub async fn version(&self) -> Result<String> {
        let resp = self
            .http
            .get(format!("{}/healthz", self.base))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Error::Status {
                status: resp.status().as_u16(),
                message: "not a Synapse server, or it is not running".into(),
            });
        }
        Ok(resp.json::<Health>().await?.version)
    }

    pub async fn status(&self, token: &str) -> Result<AdminReply> {
        self.update(Method::GET, token).await
    }

    /// Starts an update. If one is already running, returns its status.
    pub async fn start(&self, token: &str) -> Result<AdminReply> {
        self.update(Method::POST, token).await
    }

    async fn update(&self, method: Method, token: &str) -> Result<AdminReply> {
        let url = format!("{}/admin/update", self.base);
        let sent = self
            .http
            .request(method, &url)
            .bearer_auth(token)
            .send()
            .await;
        let resp = match sent {
            Ok(r) if r.status() == StatusCode::CONFLICT => {
                match self.http.get(&url).bearer_auth(token).send().await {
                    Ok(r) => r,
                    Err(_) => return Ok(AdminReply::Unreachable),
                }
            }
            Ok(r) => r,
            // A builder error is a bad URL or token, not a server that is away.
            Err(e) if e.is_builder() => return Err(e.into()),
            Err(_) => return Ok(AdminReply::Unreachable),
        };
        Self::reply(resp).await
    }

    async fn reply(resp: Response) -> Result<AdminReply> {
        Ok(match resp.status() {
            s if s.is_success() => AdminReply::Status(resp.json().await?),
            StatusCode::NOT_FOUND => AdminReply::Disabled,
            StatusCode::UNAUTHORIZED => AdminReply::Unauthorized,
            StatusCode::TOO_MANY_REQUESTS => AdminReply::RateLimited,
            StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT => AdminReply::Unreachable,
            s => {
                return Err(Error::Status {
                    status: s.as_u16(),
                    message: s.canonical_reason().unwrap_or("error").to_string(),
                });
            }
        })
    }
}
