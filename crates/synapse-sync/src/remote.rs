//! HTTP transport to a Synapse server. Usable on its own as a thin client (read API, no local
//! replica) and as the transport of [`crate::SyncClient`].

use crate::encryption::Keyset;
use crate::error::{Error, Result};
use crate::protocol::*;
use futures_util::StreamExt;
use reqwest::{Method, RequestBuilder, Response, StatusCode, header};
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::Duration;
use synapse_core::{Backlink, Page};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

#[derive(Debug, Clone)]
pub struct RemoteConfig {
    /// Base URL, e.g. `https://notes.example.com` (no trailing path).
    pub server_url: String,
    pub graph_id: String,
    pub token: String,
    pub connect_timeout: Duration,
    /// Timeout for JSON requests; blob transfers only use an idle (read) timeout.
    pub request_timeout: Duration,
}

impl RemoteConfig {
    pub fn new(
        server_url: impl Into<String>,
        graph_id: impl Into<String>,
        token: impl Into<String>,
    ) -> Self {
        Self {
            server_url: server_url.into(),
            graph_id: graph_id.into(),
            token: token.into(),
            connect_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Remote {
    http: reqwest::Client,
    cfg: RemoteConfig,
}

impl Remote {
    pub fn new(cfg: RemoteConfig) -> Result<Self> {
        if !is_valid_graph_id(&cfg.graph_id) {
            return Err(Error::Protocol(format!(
                "invalid graph id {:?}",
                cfg.graph_id
            )));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(cfg.connect_timeout)
            .read_timeout(Duration::from_secs(60))
            .user_agent(concat!("synapse-sync/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { http, cfg })
    }

    pub fn config(&self) -> &RemoteConfig {
        &self.cfg
    }

    /// Identifies this remote graph; sync cursors are only valid for the same key.
    pub fn key(&self) -> String {
        format!(
            "{}|{}",
            self.cfg.server_url.trim_end_matches('/'),
            self.cfg.graph_id
        )
    }

    fn url(&self, path: &str) -> String {
        format!(
            "{}/v1/graphs/{}{}",
            self.cfg.server_url.trim_end_matches('/'),
            self.cfg.graph_id,
            path
        )
    }

    fn req(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, self.url(path))
            .bearer_auth(&self.cfg.token)
            .header(HEADER_PROTOCOL, PROTOCOL_VERSION)
    }

    fn json_req(&self, method: Method, path: &str) -> RequestBuilder {
        self.req(method, path).timeout(self.cfg.request_timeout)
    }

    async fn check(resp: Response) -> Result<Response> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(Error::Unauthorized);
        }
        let message = match resp.json::<ErrorBody>().await {
            Ok(b) => b.error,
            // `HEAD` responses have no body.
            Err(_) => match status {
                StatusCode::PAYLOAD_TOO_LARGE => "the file is larger than the server accepts",
                StatusCode::INSUFFICIENT_STORAGE => "the server has no space left for this graph",
                _ => status.canonical_reason().unwrap_or("error"),
            }
            .to_string(),
        };
        if status == StatusCode::FORBIDDEN {
            return Err(Error::Forbidden(message));
        }
        Err(Error::Status {
            status: status.as_u16(),
            message,
        })
    }

    async fn json<T: DeserializeOwned>(rb: RequestBuilder) -> Result<T> {
        Ok(Self::check(rb.send().await?).await?.json().await?)
    }

    // ------------------------------------------------------------------ sync

    /// Creates the graph on the server if needed (idempotent) and returns its identity.
    pub async fn ensure_graph(&self) -> Result<Info> {
        let info: Info = Self::json(self.json_req(Method::PUT, "")).await?;
        if info.protocol != PROTOCOL_VERSION {
            return Err(Error::Protocol(format!(
                "server speaks protocol {}, client {}",
                info.protocol, PROTOCOL_VERSION
            )));
        }
        Ok(info)
    }

    /// The graph on the server, without creating it; `None` if it does not exist yet.
    pub async fn info(&self) -> Result<Option<Info>> {
        match Self::json::<Info>(self.json_req(Method::GET, "")).await {
            Ok(i) if i.protocol == PROTOCOL_VERSION => Ok(Some(i)),
            Ok(i) => Err(Error::Protocol(format!(
                "server speaks protocol {}, client {}",
                i.protocol, PROTOCOL_VERSION
            ))),
            // Any other 404 means the URL does not point at a Synapse server.
            Err(Error::Status {
                status: 404,
                message,
            }) if message == "graph not found" => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub async fn push(&self, ops: Vec<WireOp>) -> Result<PushResponse> {
        Self::json(
            self.json_req(Method::POST, "/ops")
                .json(&PushRequest { ops }),
        )
        .await
    }

    pub async fn pull(
        &self,
        since: i64,
        limit: u32,
        exclude_actor: Option<&str>,
    ) -> Result<PullResponse> {
        let mut rb = self
            .json_req(Method::GET, "/ops")
            .query(&[("since", since.to_string()), ("limit", limit.to_string())]);
        if let Some(a) = exclude_actor {
            rb = rb.query(&[("exclude_actor", a)]);
        }
        Self::json(rb).await
    }

    /// Opens the realtime stream (Server-Sent Events). Each `data:` line is a [`SyncEvent`].
    pub async fn open_events(&self) -> Result<Response> {
        let rb = self
            .req(Method::GET, "/events")
            .header(header::ACCEPT, "text/event-stream");
        Self::check(rb.send().await?).await
    }

    // -------------------------------------------------------- encrypted graphs

    /// The encrypted graph on the server; `None` if there is no graph with this id. An error
    /// if it is there unencrypted, or the server is too old.
    pub async fn encrypted_info(&self) -> Result<Option<EncryptedInfo>> {
        match Self::json(self.json_req(Method::GET, "/encrypted")).await {
            Ok(info) => Ok(Some(info)),
            Err(Error::Status {
                status: 404,
                message,
            }) => {
                if message == "graph not found" {
                    Ok(None)
                } else {
                    Err(Error::Encryption(
                        "this server does not support encrypted graphs: update it".into(),
                    ))
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Creates the encrypted graph unless it exists; returns what the server has.
    pub async fn create_encrypted(&self, keyset: Keyset) -> Result<EncryptedInfo> {
        let rb = self.json_req(Method::PUT, "/encrypted");
        Self::json(rb.json(&CreateEncrypted { keyset })).await
    }

    pub async fn replace_keyset(&self, revision: i64, keyset: Keyset) -> Result<EncryptedInfo> {
        let rb = self.json_req(Method::PUT, "/encrypted/keyset");
        Self::json(rb.json(&ReplaceKeyset { revision, keyset })).await
    }

    pub async fn push_sealed(&self, ops: Vec<SealedOp>) -> Result<PushResponse> {
        let rb = self.json_req(Method::POST, "/encrypted/ops");
        Self::json(rb.json(&PushSealed { ops })).await
    }

    pub async fn pull_sealed(
        &self,
        since: i64,
        limit: u32,
        exclude_actor: Option<&str>,
    ) -> Result<PullSealed> {
        let mut rb = self
            .json_req(Method::GET, "/encrypted/ops")
            .query(&[("since", since.to_string()), ("limit", limit.to_string())]);
        if let Some(a) = exclude_actor {
            rb = rb.query(&[("exclude_actor", a)]);
        }
        Self::json(rb).await
    }

    // ----------------------------------------------------------------- blobs

    /// `Ok(None)` if the server has the blob; otherwise how many bytes of a partial upload it
    /// already holds (0 if none).
    pub async fn blob_upload_offset(&self, hash: &str) -> Result<Option<u64>> {
        self.upload_offset(hash, None).await
    }

    /// With `size` (of the blob about to be uploaded) the server also checks its limits.
    async fn upload_offset(&self, hash: &str, size: Option<u64>) -> Result<Option<u64>> {
        let mut rb = self.json_req(Method::HEAD, &format!("/blobs/{hash}"));
        if let Some(size) = size {
            rb = rb.header(HEADER_UPLOAD_LENGTH, size);
        }
        let resp = rb.send().await?;
        match resp.status() {
            s if s.is_success() => Ok(None),
            StatusCode::NOT_FOUND => Ok(Some(
                resp.headers()
                    .get(HEADER_UPLOAD_OFFSET)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
            )),
            _ => Err(Self::check(resp).await.unwrap_err()),
        }
    }

    /// Uploads the file at `path` (whose blake3 is `hash`), skipping it if the server already
    /// has it and resuming a partial upload. See [`Error::blob_refused`]. The file is streamed, never loaded in memory.
    pub async fn upload_blob(&self, hash: &str, path: &Path) -> Result<()> {
        self.upload_file(hash, path, None).await
    }

    /// Like [`Remote::upload_blob`], for the encrypted file of blob `id`, whose blake3 is
    /// `digest`.
    pub(crate) async fn upload_encrypted_blob(
        &self,
        id: &str,
        path: &Path,
        digest: &str,
    ) -> Result<()> {
        self.upload_file(id, path, Some(digest)).await
    }

    async fn upload_file(&self, hash: &str, path: &Path, digest: Option<&str>) -> Result<()> {
        let size = tokio::fs::metadata(path).await?.len();
        // Each round resumes from what the server holds; a 202 (body ended short) or a 409
        // (stale offset) just means "ask again". Success is only a HEAD that finds the blob.
        let mut stalled = 0;
        let mut last_offset = None;
        loop {
            let Some(offset) = self.upload_offset(hash, Some(size)).await? else {
                return Ok(());
            };
            if last_offset.is_some_and(|l| offset <= l) {
                stalled += 1;
                if stalled >= 3 {
                    return Err(Error::Protocol(format!(
                        "blob {hash}: upload makes no progress at offset {offset}"
                    )));
                }
            }
            last_offset = Some(offset);
            let offset = if offset > size { 0 } else { offset };
            let mut file = tokio::fs::File::open(path).await?;
            file.seek(std::io::SeekFrom::Start(offset)).await?;
            let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::with_capacity(
                file,
                256 * 1024,
            ));
            let mut rb = self.req(Method::PUT, &format!("/blobs/{hash}"));
            if let Some(digest) = digest {
                rb = rb.header(HEADER_UPLOAD_DIGEST, digest);
            }
            let resp = rb
                .header(HEADER_UPLOAD_OFFSET, offset)
                .header(HEADER_UPLOAD_LENGTH, size)
                .header(header::CONTENT_LENGTH, size - offset)
                .body(body)
                .send()
                .await?;
            match resp.status() {
                StatusCode::CONFLICT | StatusCode::ACCEPTED => continue,
                _ => {
                    Self::check(resp).await?;
                }
            }
        }
    }

    /// Downloads blob `hash` into `dest`, streaming through `part` (resumed if it exists), and
    /// verifies the hash. `part` and `dest` must be on the same filesystem.
    pub async fn download_blob(&self, hash: &str, part: &Path, dest: &Path) -> Result<()> {
        self.download(hash, None, part, dest).await
    }

    /// Like [`Remote::download_blob`]; stops if there are more than `size` bytes.
    pub(crate) async fn download(
        &self,
        hash: &str,
        size: Option<u64>,
        part: &Path,
        dest: &Path,
    ) -> Result<()> {
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        self.fetch_blob(hash, part, size).await?;
        let part_owned = part.to_path_buf();
        let actual = blocking(move || hash_file(&part_owned)).await?;
        if actual != hash {
            let _ = tokio::fs::remove_file(part).await;
            return Err(Error::Protocol(format!(
                "blob {hash}: downloaded content hashes to {actual}"
            )));
        }
        tokio::fs::rename(part, dest).await?;
        Ok(())
    }

    /// Downloads what the server stores as blob `hash` into `part` (resumed if it exists),
    /// without checking it, except that it has at most `max` bytes.
    pub(crate) async fn fetch_blob(&self, hash: &str, part: &Path, max: Option<u64>) -> Result<()> {
        if let Some(dir) = part.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        let have = match tokio::fs::metadata(part).await {
            Ok(m) => m.len(),
            Err(_) => 0,
        };
        let mut rb = self.req(Method::GET, &format!("/blobs/{hash}"));
        if have > 0 {
            rb = rb.header(header::RANGE, format!("bytes={have}-"));
        }
        let resp = rb.send().await?;
        let mut written = 0;
        let mut out = match resp.status() {
            StatusCode::PARTIAL_CONTENT => {
                written = have;
                tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(part)
                    .await?
            }
            StatusCode::RANGE_NOT_SATISFIABLE => {
                // Stale partial file: drop it; the next attempt starts from scratch.
                let _ = tokio::fs::remove_file(part).await;
                return Err(Error::Protocol(format!("blob {hash}: stale partial file")));
            }
            _ => tokio::fs::File::create(part).await?,
        };
        let resp = Self::check(resp).await?;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            written += chunk.len() as u64;
            if max.is_some_and(|max| written > max) {
                drop(out);
                let _ = tokio::fs::remove_file(part).await;
                return Err(Error::Protocol(format!(
                    "blob {hash}: larger than the file it should be"
                )));
            }
            out.write_all(&chunk).await?;
        }
        out.flush().await?;
        Ok(())
    }

    // -------------------------------------------------------------- read API

    pub async fn list_pages(
        &self,
        include_journals: bool,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<Page>> {
        Self::json(self.json_req(Method::GET, "/pages").query(&[
            ("journals", include_journals.to_string()),
            ("limit", limit.to_string()),
            ("offset", offset.to_string()),
        ]))
        .await
    }

    /// Page (with aliases and block tree) by title or alias; `None` if it does not exist.
    pub async fn page_by_title(&self, title: &str) -> Result<Option<PageView>> {
        self.optional(
            self.json_req(Method::GET, "/pages/by-title")
                .query(&[("title", title)]),
        )
        .await
    }

    pub async fn page(&self, id: synapse_core::PageId) -> Result<Option<PageView>> {
        self.optional(self.json_req(Method::GET, &format!("/pages/{id}")))
            .await
    }

    pub async fn backlinks(&self, id: synapse_core::PageId) -> Result<Vec<Backlink>> {
        let v: BacklinksView =
            Self::json(self.json_req(Method::GET, &format!("/pages/{id}/backlinks"))).await?;
        Ok(v.backlinks)
    }

    /// The journal of `date` (`None` if that day has no journal; reads never create it).
    pub async fn journal(&self, date: chrono::NaiveDate) -> Result<Option<PageView>> {
        self.optional(self.json_req(Method::GET, &format!("/journals/{date}")))
            .await
    }

    pub async fn journals_between(
        &self,
        from: chrono::NaiveDate,
        to: chrono::NaiveDate,
    ) -> Result<Vec<Page>> {
        Self::json(
            self.json_req(Method::GET, "/journals")
                .query(&[("from", from.to_string()), ("to", to.to_string())]),
        )
        .await
    }

    async fn optional<T: DeserializeOwned>(&self, rb: RequestBuilder) -> Result<Option<T>> {
        let resp = rb.send().await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(Self::check(resp).await?.json().await?))
    }
}

/// Runs slow or disk-bound work off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::Task(e.to_string()))?
}

pub(crate) fn hash_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = blake3::Hasher::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(h.finalize().to_hex().to_string())
}
