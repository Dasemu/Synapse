//! Wire types shared by `synapse-sync` (client) and `synapse-server`. See `docs/sync.md`.

use crate::encryption::Keyset;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use synapse_core::{Backlink, Block, Op, OpRecord, Page};

/// Bumped on incompatible changes. Sent as `X-Synapse-Protocol` by clients.
pub const PROTOCOL_VERSION: u32 = 2;
pub const HEADER_PROTOCOL: &str = "x-synapse-protocol";
/// Bytes already stored of a partially uploaded blob (response header).
pub const HEADER_UPLOAD_OFFSET: &str = "upload-offset";
/// Total size of the blob being uploaded (request header).
pub const HEADER_UPLOAD_LENGTH: &str = "upload-length";

/// blake3 of the encrypted file being uploaded to an encrypted graph (request header): blobs
/// are named by a keyed id there, which the server cannot check.
pub const HEADER_UPLOAD_DIGEST: &str = "upload-digest";

/// `GET/PUT /v1/graphs/{id}`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Info {
    pub protocol: u32,
    /// Stable identity of the server-side graph (its actor id). A change means the graph was
    /// recreated and clients must restart their cursors.
    pub server_id: String,
    pub last_seq: i64,
    /// The token may not push: the client only pulls.
    #[serde(default)]
    pub read_only: bool,
}

/// An op to push: the local HLC plus the payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WireOp {
    pub hlc: String,
    pub op: Op,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushRequest {
    pub ops: Vec<WireOp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PushResponse {
    /// Ops that changed server state (the rest lost LWW or were already known).
    pub applied: u32,
    pub last_seq: i64,
    /// Ops refused (invalid, or failing to apply). They are skipped, never stored; the rest of
    /// the batch is processed normally so one bad op cannot wedge a device.
    #[serde(default)]
    pub rejected: Vec<Rejection>,
    /// [`Chain`] at `last_seq`, in hex. Servers up to v1.1 do not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rejection {
    /// Index of the op in the pushed batch.
    pub index: u32,
    pub reason: String,
}

/// `GET /v1/graphs/{id}/ops?since=&limit=&exclude_actor=`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullResponse {
    pub server_id: String,
    /// Ops after `since`, minus those from `exclude_actor`.
    pub ops: Vec<OpRecord>,
    /// Cursor to use for the next pull: the seq of the last op *scanned* (even if filtered).
    pub next_cursor: i64,
    pub last_seq: i64,
    pub has_more: bool,
    /// [`Chain`] at `since` and at `next_cursor`, in hex. Servers up to v1.1 do not send them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_chain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain: Option<String>,
}

/// Stands for an op and all those before it in a server's log: two logs with the same value at a
/// seq are the same up to there. A client keeps the one at its cursor to notice that the server
/// went back to an older state (a restored backup).
pub type Chain = [u8; 32];

/// The value before the first op.
pub const CHAIN_START: Chain = [0; 32];

/// The value at the op that follows `prev`. `digest` is the blake3 of the data of an encrypted
/// op; empty in plaintext graphs, where the HLC alone tells ops apart.
pub fn chain(prev: &Chain, hlc: &str, digest: &[u8]) -> Chain {
    let mut h = blake3::Hasher::new();
    h.update(prev);
    h.update(&(hlc.len() as u64).to_be_bytes());
    h.update(hlc.as_bytes());
    h.update(digest);
    h.finalize().into()
}

pub fn chain_hex(chain: &Chain) -> String {
    blake3::Hash::from(*chain).to_hex().to_string()
}

/// Payload of each `data:` line of the SSE stream `GET /v1/graphs/{id}/events`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncEvent {
    pub last_seq: i64,
}

// ---- encrypted graphs (`/v1/graphs/{id}/encrypted`) ----
//
// Separate routes and types, so neither side can take encrypted data for plaintext or the
// other way round, and older servers and clients refuse instead of misunderstanding.

/// `GET/PUT /v1/graphs/{id}/encrypted`
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EncryptedInfo {
    /// Changes when the graph is recreated (see [`Info::server_id`]).
    pub server_id: String,
    pub last_seq: i64,
    #[serde(default)]
    pub read_only: bool,
    pub keyset: Keyset,
    /// Goes up when the passphrase changes.
    pub keyset_revision: i64,
}

/// Body of `PUT /v1/graphs/{id}/encrypted`: creates the graph if there is none.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateEncrypted {
    pub keyset: Keyset,
}

/// Body of `PUT /v1/graphs/{id}/encrypted/keyset`: replaces the wrapped key (a new
/// passphrase for the same data key) if it is still at `revision`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceKeyset {
    pub revision: i64,
    pub keyset: Keyset,
}

/// An op the server cannot read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedOp {
    pub hlc: String,
    /// Base64 of `GraphKey::seal_op`.
    pub data: String,
}

/// `POST /v1/graphs/{id}/encrypted/ops`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushSealed {
    pub ops: Vec<SealedOp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedRecord {
    pub seq: i64,
    #[serde(flatten)]
    pub op: SealedOp,
}

/// `GET /v1/graphs/{id}/encrypted/ops`, like [`PullResponse`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullSealed {
    pub server_id: String,
    pub ops: Vec<SealedRecord>,
    /// The ops left out because of `exclude_actor`, so that the client can check the chain.
    pub skipped: Vec<SkippedOp>,
    pub next_cursor: i64,
    pub last_seq: i64,
    pub has_more: bool,
    /// As in [`PullResponse`].
    pub since_chain: String,
    pub chain: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedOp {
    pub seq: i64,
    pub hlc: String,
    /// blake3 of its data, in hex.
    pub digest: String,
}

impl PullSealed {
    /// Whether the chain follows from the ops of this answer.
    pub fn is_consistent(&self) -> bool {
        let mut links = BTreeMap::new();
        for r in &self.ops {
            let Ok(data) = BASE64.decode(&r.op.data) else {
                return false;
            };
            links.insert(r.seq, (&r.op.hlc, blake3::hash(&data)));
        }
        for r in &self.skipped {
            let Ok(digest) = blake3::Hash::from_hex(&r.digest) else {
                return false;
            };
            links.insert(r.seq, (&r.hlc, digest));
        }
        let Ok(start) = blake3::Hash::from_hex(&self.since_chain) else {
            return false;
        };
        let end = links.values().fold(start.into(), |prev, (hlc, digest)| {
            chain(&prev, hlc, digest.as_bytes())
        });
        chain_hex(&end) == self.chain
    }
}

// ---- read API (thin clients) ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TreeEntry {
    pub depth: usize,
    pub block: Block,
}

/// A page with its aliases and block tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageView {
    pub page: Page,
    pub aliases: Vec<String>,
    pub tree: Vec<TreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BacklinksView {
    pub backlinks: Vec<Backlink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

/// Actor part of an HLC (`{millis:013}-{counter:05}-{actor}`).
pub fn hlc_actor(hlc: &str) -> Option<&str> {
    hlc.splitn(3, '-').nth(2).filter(|a| !a.is_empty())
}

/// Graph ids are directory names on the server: restrict them to a safe alphabet.
pub fn is_valid_graph_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// blake3 hex digest (64 lowercase hex chars).
pub fn is_valid_hash(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `max_future_ms` bounds how far ahead of `now_ms` an HLC may be (clock-skew guard).
pub fn validate_hlc(hlc: &str, now_ms: i64, max_future_ms: i64) -> Result<(), String> {
    let (ms, _) = synapse_core::hlc::decode(hlc).ok_or("malformed hlc")?;
    if hlc_actor(hlc).is_none() {
        return Err("hlc has no actor".into());
    }
    if ms > now_ms.saturating_add(max_future_ms) {
        return Err(format!(
            "hlc is {} s in the future (limit {} s)",
            (ms - now_ms) / 1000,
            max_future_ms / 1000
        ));
    }
    Ok(())
}

/// Structural checks for an op received from a peer, before it touches the graph.
pub fn validate_op(hlc: &str, op: &Op, now_ms: i64, max_future_ms: i64) -> Result<(), String> {
    validate_hlc(hlc, now_ms, max_future_ms)?;
    if let Op::PutAsset { asset } = op
        && !is_valid_hash(&asset.hash)
    {
        return Err("asset hash must be 64 lowercase hex chars".into());
    }
    Ok(())
}

/// Errors that make one op permanently unappliable (as opposed to transient storage errors).
pub fn is_poison(e: &synapse_core::Error) -> bool {
    use synapse_core::Error as E;
    matches!(
        e,
        E::Invalid(_) | E::Json(_) | E::Conflict(_) | E::NotFound(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actor_and_validation() {
        assert_eq!(hlc_actor("0000000000001-00000-abc123"), Some("abc123"));
        assert_eq!(hlc_actor("garbage"), None);
        assert!(is_valid_graph_id("my-graph_1"));
        assert!(!is_valid_graph_id("../x"));
        assert!(!is_valid_graph_id(""));
        assert!(is_valid_hash(&"a".repeat(64)));
        assert!(!is_valid_hash("ab/../"));
        let op = Op::DeleteBlock {
            id: synapse_core::new_id(),
        };
        assert!(validate_op("0000000001000-00000-a", &op, 1000, 0).is_ok());
        assert!(validate_op("0000000999000-00000-a", &op, 1000, 60_000).is_err());
        assert!(validate_op("junk", &op, 1000, 0).is_err());
        let bad = Op::PutAsset {
            asset: synapse_core::Asset {
                hash: "../x".into(),
                size: 1,
                mime: None,
                original_name: None,
                created_at: 0,
            },
        };
        assert!(validate_op("0000000001000-00000-a", &bad, 1000, 0).is_err());
    }
}

// ---------------------------------------------------------------------- admin

/// State of the server's self-update (`/admin/update`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateState {
    /// Nothing has run since the server started.
    Idle,
    Running,
    UpToDate,
    /// Installed: the server is about to restart into the new version.
    Succeeded,
    Failed,
}

/// `GET/POST /admin/update`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub state: UpdateState,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub exit_code: Option<i32>,
    /// Last bytes of the script output, also while it is running.
    pub log_tail: String,
}

/// `GET /healthz` (public).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub status: String,
    pub version: String,
    pub protocol: u32,
}
