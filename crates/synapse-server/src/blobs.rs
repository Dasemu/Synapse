//! Blob endpoints: HEAD (existence / partial-upload offset), GET (Range, streamed) and PUT
//! (streamed to `<graph>/uploads/<hash>.part`, resumable, verified with blake3).

use crate::AppState;
use crate::api::{Access, graph_for};
use crate::auth::Principal;
use crate::error::{ApiError, ApiResult};
use crate::graphs::GraphHandle;
use axum::Extension;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::SystemTime;
use synapse_sync::protocol::{
    HEADER_UPLOAD_DIGEST, HEADER_UPLOAD_LENGTH, HEADER_UPLOAD_OFFSET, is_valid_hash,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

fn check_hash(h: &str) -> ApiResult<()> {
    if is_valid_hash(h) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "blob hash must be 64 lowercase hex chars",
        ))
    }
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

/// Configured limits (`None` = unlimited), in bytes.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_blob: Option<u64>,
    /// Per graph.
    pub quota: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Uploads {
    /// Declared total size of each upload in flight, by hash.
    pub in_flight: HashMap<String, u64>,
    /// Bytes in the blob store; `None` until needed (or when it has to be counted again).
    pub stored: Option<u64>,
}

/// A stored blob or partial upload.
pub struct StoredFile {
    pub hash: String,
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
}

fn stored_file(entry: &std::fs::DirEntry, hash: String) -> std::io::Result<Option<StoredFile>> {
    if !is_valid_hash(&hash) {
        return Ok(None);
    }
    let meta = match entry.metadata() {
        Ok(m) => m,
        // Finished or deleted since the directory was listed.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok(meta.is_file().then_some(StoredFile {
        hash,
        path: entry.path(),
        size: meta.len(),
        modified: meta.modified()?,
    }))
}

impl GraphHandle {
    pub fn lock_uploads(&self) -> MutexGuard<'_, Uploads> {
        self.uploads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every blob of the store (`blobs/<2 hex>/<62 hex>`).
    pub fn stored_blobs(&self) -> std::io::Result<Vec<StoredFile>> {
        let mut out = Vec::new();
        for shard in std::fs::read_dir(self.dir.join("blobs"))? {
            let shard = shard?;
            let prefix = shard.file_name().to_string_lossy().into_owned();
            if prefix.len() != 2 {
                continue;
            }
            for entry in std::fs::read_dir(shard.path())? {
                let entry = entry?;
                let hash = format!("{prefix}{}", entry.file_name().to_string_lossy());
                out.extend(stored_file(&entry, hash)?);
            }
        }
        Ok(out)
    }

    pub fn partial_uploads(&self) -> std::io::Result<Vec<StoredFile>> {
        let dir = match std::fs::read_dir(self.dir.join("uploads")) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        for entry in dir {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(hash) = name.strip_suffix(".part") {
                out.extend(stored_file(&entry, hash.to_string())?);
            }
        }
        Ok(out)
    }

    /// Whether the blob is stored. If so its age restarts: the client is about to push the op
    /// that references it, and the garbage collector must not delete it in between.
    fn renew_blob(&self, hash: &str) -> std::io::Result<Option<u64>> {
        let _lock = self.lock_uploads();
        let path = self.blobs.path_of(hash);
        match std::fs::File::options().write(true).open(path) {
            Ok(f) => {
                f.set_modified(SystemTime::now())?;
                Ok(Some(f.metadata()?.len()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Checks that a blob of `size` bytes may be stored.
    fn check_limits(
        &self,
        uploads: &mut Uploads,
        limits: Limits,
        hash: &str,
        size: u64,
    ) -> ApiResult<()> {
        let mib = |n: u64| n.div_ceil(1 << 20);
        if let Some(max) = limits.max_blob
            && size > max
        {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!(
                    "the file has {} MiB; this server accepts at most {} MiB per file",
                    mib(size),
                    mib(max)
                ),
            ));
        }
        let Some(quota) = limits.quota else {
            return Ok(());
        };
        let stored = match uploads.stored {
            Some(n) => n,
            None => self.stored_blobs()?.iter().map(|b| b.size).sum(),
        };
        uploads.stored = Some(stored);
        // Uploads in flight count with their full size, so parallel ones cannot overshoot.
        let others: u64 = uploads
            .in_flight
            .iter()
            .filter(|(h, _)| *h != hash)
            .map(|(_, n)| n)
            .sum();
        let partial: u64 = self
            .partial_uploads()?
            .iter()
            .filter(|p| p.hash != hash && !uploads.in_flight.contains_key(&p.hash))
            .map(|p| p.size)
            .sum();
        let used = stored.saturating_add(others).saturating_add(partial);
        if used.saturating_add(size) > quota {
            return Err(ApiError::new(
                StatusCode::INSUFFICIENT_STORAGE,
                format!(
                    "the storage quota of this graph is full ({} of {} MiB used, the file needs {} MiB)",
                    mib(used),
                    mib(quota),
                    mib(size)
                ),
            ));
        }
        Ok(())
    }
}

/// Runs a short filesystem step on the blocking pool.
async fn blocking<T: Send + 'static>(
    h: &Arc<GraphHandle>,
    f: impl FnOnce(&GraphHandle) -> ApiResult<T> + Send + 'static,
) -> ApiResult<T> {
    let h = h.clone();
    tokio::task::spawn_blocking(move || f(&h))
        .await
        .map_err(ApiError::internal)?
}

fn part_path(h: &GraphHandle, hash: &str) -> PathBuf {
    h.dir.join("uploads").join(format!("{hash}.part"))
}

pub async fn head_blob(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path((id, hash)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_hash(&hash)?;
    let h = graph_for(&s, &who, &id, Access::Read).await?;
    let hash2 = hash.clone();
    if let Some(len) = blocking(&h, move |h| Ok(h.renew_blob(&hash2)?)).await? {
        return Ok((StatusCode::OK, [(header::CONTENT_LENGTH, len.to_string())]).into_response());
    }
    // A client that announces the size learns about the limits before sending any data.
    if let Some(size) = header_u64(&headers, HEADER_UPLOAD_LENGTH) {
        let (hash, limits) = (hash.clone(), s.limits);
        blocking(&h, move |h| {
            h.check_limits(&mut h.lock_uploads(), limits, &hash, size)
        })
        .await?;
    }
    let offset = tokio::fs::metadata(part_path(&h, &hash))
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    Ok((
        StatusCode::NOT_FOUND,
        [(HEADER_UPLOAD_OFFSET, offset.to_string())],
    )
        .into_response())
}

/// Parses `bytes=START-[END]`.
fn parse_range(v: &str, size: u64) -> Option<(u64, u64)> {
    let spec = v.strip_prefix("bytes=")?;
    let (a, b) = spec.split_once('-')?;
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() {
        size.checked_sub(1)?
    } else {
        b.parse::<u64>().ok()?.min(size.checked_sub(1)?)
    };
    (start <= end).then_some((start, end))
}

pub async fn get_blob(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path((id, hash)): Path<(String, String)>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    check_hash(&hash)?;
    let h = graph_for(&s, &who, &id, Access::Read).await?;
    let mut file = tokio::fs::File::open(h.blobs.path_of(&hash))
        .await
        .map_err(|_| ApiError::not_found("blob not found"))?;
    let size = file.metadata().await?.len();
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|v| parse_range(v, size));
    let (status, start, len) = match range {
        None => (StatusCode::OK, 0, size),
        Some(Some((a, b))) => (StatusCode::PARTIAL_CONTENT, a, b - a + 1),
        Some(None) => {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}"))],
            )
                .into_response());
        }
    };
    file.seek(std::io::SeekFrom::Start(start)).await?;
    let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(
        file.take(len),
        256 * 1024,
    ));
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    let hd = resp.headers_mut();
    hd.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    hd.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    hd.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if status == StatusCode::PARTIAL_CONTENT {
        hd.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{}/{size}", start + len - 1)).unwrap(),
        );
    }
    Ok(resp)
}

/// Removes the in-flight marker when the request ends (or is cancelled).
struct UploadGuard {
    graph: Arc<GraphHandle>,
    hash: String,
}

impl Drop for UploadGuard {
    fn drop(&mut self) {
        self.graph.lock_uploads().in_flight.remove(&self.hash);
    }
}

/// The blake3 the content of an upload must have. In an encrypted graph the blob name is a
/// keyed id, so the client sends the hash of the encrypted file.
fn expected_digest(h: &GraphHandle, hash: &str, headers: &HeaderMap) -> ApiResult<String> {
    let digest = headers
        .get(HEADER_UPLOAD_DIGEST)
        .and_then(|v| v.to_str().ok());
    match (h.is_encrypted(), digest) {
        (false, None) => Ok(hash.to_string()),
        (true, Some(d)) if is_valid_hash(d) => Ok(d.to_string()),
        (true, _) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "this graph only takes encrypted files (Upload-Digest header)",
        )),
        (false, Some(_)) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "the graph on the server is not encrypted",
        )),
    }
}

/// Moves a complete upload into the blob store. `false` (and the upload is dropped) if the
/// blake3 of its content is not `digest`.
fn publish(h: &GraphHandle, part: &FsPath, hash: &str, digest: &str) -> std::io::Result<bool> {
    let mut f = std::fs::File::options().read(true).write(true).open(part)?;
    let mut hasher = blake3::Hasher::new();
    let size = std::io::copy(&mut f, &mut hasher)?;
    if hasher.finalize().to_hex().as_str() != digest {
        std::fs::remove_file(part)?;
        return Ok(false);
    }
    // The grace period of the garbage collector starts now, not with the last byte received.
    f.set_modified(SystemTime::now())?;
    drop(f);
    let dest = h.blobs.path_of(hash);
    std::fs::create_dir_all(dest.parent().unwrap())?;
    let mut uploads = h.lock_uploads();
    std::fs::rename(part, dest)?;
    if let Some(n) = &mut uploads.stored {
        *n += size;
    }
    // From here on it counts as stored, not as an upload in flight.
    uploads.in_flight.insert(hash.to_string(), 0);
    Ok(true)
}

pub async fn put_blob(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path((id, hash)): Path<(String, String)>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Response> {
    check_hash(&hash)?;
    let h = graph_for(&s, &who, &id, Access::Write).await?;
    let digest = expected_digest(&h, &hash, &headers)?;
    let hash2 = hash.clone();
    if blocking(&h, move |h| Ok(h.renew_blob(&hash2)?))
        .await?
        .is_some()
    {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let offset = header_u64(&headers, HEADER_UPLOAD_OFFSET).unwrap_or(0);
    let total = header_u64(&headers, HEADER_UPLOAD_LENGTH)
        .ok_or_else(|| ApiError::bad_request("Upload-Length header is required"))?;

    let (hash2, limits) = (hash.clone(), s.limits);
    blocking(&h, move |h| {
        let mut uploads = h.lock_uploads();
        if uploads.in_flight.contains_key(&hash2) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "upload already in progress",
            ));
        }
        h.check_limits(&mut uploads, limits, &hash2, total)?;
        uploads.in_flight.insert(hash2, total);
        Ok(())
    })
    .await?;
    let _guard = UploadGuard {
        graph: h.clone(),
        hash: hash.clone(),
    };

    let part = part_path(&h, &hash);
    tokio::fs::create_dir_all(part.parent().unwrap()).await?;
    let have = tokio::fs::metadata(&part)
        .await
        .map(|m| m.len())
        .unwrap_or(0);
    if offset > 0 && offset != have {
        return Ok((
            StatusCode::CONFLICT,
            [(HEADER_UPLOAD_OFFSET, have.to_string())],
        )
            .into_response());
    }
    let mut out = if offset == 0 {
        tokio::fs::File::create(&part).await?
    } else {
        tokio::fs::OpenOptions::new()
            .append(true)
            .open(&part)
            .await?
    };
    let mut written = offset;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ApiError::bad_request(format!("upload interrupted: {e}")))?;
        written += chunk.len() as u64;
        if written > total {
            drop(out);
            let _ = tokio::fs::remove_file(&part).await;
            return Err(ApiError::bad_request("body exceeds Upload-Length"));
        }
        out.write_all(&chunk).await?;
    }
    out.flush().await?;
    drop(out);

    if written < total {
        // Partial upload stored; the client resumes from `Upload-Offset`.
        return Ok((
            StatusCode::ACCEPTED,
            [(HEADER_UPLOAD_OFFSET, written.to_string())],
        )
            .into_response());
    }

    // Complete: verify the content hash before publishing it into the blob store.
    let hash2 = hash.clone();
    let ok = blocking(&h, move |h| Ok(publish(h, &part, &hash2, &digest)?)).await?;
    if !ok {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "content does not match the blob hash",
        ));
    }
    tracing::info!(graph = %id, %hash, size = total, "blob stored");
    Ok(StatusCode::CREATED.into_response())
}
