//! End-to-end encrypted graphs: an op log and a wrapped key the server cannot read
//! (`docs/sync.md`, "Encrypted graphs"). Stored in `<graph>/encrypted.db`, never next to a
//! `synapse.db`: whether a graph is encrypted is decided when it is created, for good.

use crate::AppState;
use crate::api::{Access, MAX_PUSH_OPS, PullQuery, graph_for};
use crate::auth::Principal;
use crate::error::{ApiError, ApiResult};
use crate::graphs::GraphHandle;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path as FsPath;
use std::sync::Arc;
use synapse_sync::Keyset;
use synapse_sync::protocol::*;

pub const FILE: &str = "encrypted.db";

/// The op log of an encrypted graph.
pub struct SealedLog {
    conn: Connection,
}

impl SealedLog {
    /// Opens the log in `dir`, creating it with `keyset` if there is none. `None` if there is
    /// none and no keyset was given.
    pub fn open(dir: &FsPath, keyset: Option<&Keyset>) -> synapse_core::Result<Option<Self>> {
        let path = dir.join(FILE);
        if keyset.is_none() && !path.is_file() {
            return Ok(None);
        }
        std::fs::create_dir_all(dir)?;
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS graph (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 server_id TEXT NOT NULL,
                 keyset TEXT NOT NULL,
                 keyset_revision INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS ops (
                 seq INTEGER PRIMARY KEY AUTOINCREMENT,
                 hlc TEXT NOT NULL,
                 digest BLOB NOT NULL,
                 data BLOB NOT NULL,
                 chain BLOB NOT NULL,
                 UNIQUE (hlc, digest)
             );",
        )?;
        let exists = tx
            .query_row("SELECT 1 FROM graph", [], |_| Ok(()))
            .optional()?
            .is_some();
        if !exists {
            // Without a keyset: a creation that was interrupted. As if there were no graph.
            let Some(keyset) = keyset else {
                return Ok(None);
            };
            tx.execute(
                "INSERT INTO graph(id, server_id, keyset, keyset_revision) VALUES (1, ?1, ?2, 1)",
                params![
                    synapse_core::new_id().simple().to_string(),
                    serde_json::to_string(keyset)?
                ],
            )?;
        }
        tx.commit()?;
        Ok(Some(Self { conn }))
    }

    pub fn server_id(&self) -> synapse_core::Result<String> {
        Ok(self
            .conn
            .query_row("SELECT server_id FROM graph", [], |r| r.get(0))?)
    }

    pub fn last_seq(&self) -> synapse_core::Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT coalesce(max(seq), 0) FROM ops", [], |r| r.get(0))?)
    }

    fn keyset(&self) -> synapse_core::Result<(Keyset, i64)> {
        let (keyset, revision): (String, i64) =
            self.conn
                .query_row("SELECT keyset, keyset_revision FROM graph", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        Ok((serde_json::from_str(&keyset)?, revision))
    }

    /// `false` if the keyset is no longer at `revision`.
    fn replace_keyset(&self, revision: i64, keyset: &Keyset) -> synapse_core::Result<bool> {
        let n = self.conn.execute(
            "UPDATE graph SET keyset = ?1, keyset_revision = keyset_revision + 1
             WHERE keyset_revision = ?2",
            params![serde_json::to_string(keyset)?, revision],
        )?;
        Ok(n == 1)
    }

    /// Appends the ops it does not have yet. Clients encrypt the same op to the same bytes,
    /// so a repeated push changes nothing.
    fn push(
        &mut self,
        ops: &[SealedOp],
        now_ms: i64,
        max_future_ms: i64,
    ) -> synapse_core::Result<PushResponse> {
        let (mut applied, mut rejected) = (0, Vec::new());
        let mut prev = self.chain_at(i64::MAX)?;
        let tx = self.conn.transaction()?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO ops(hlc, digest, data, chain) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(hlc, digest) DO NOTHING",
            )?;
            for (index, op) in ops.iter().enumerate() {
                let checked = validate_hlc(&op.hlc, now_ms, max_future_ms).and_then(|()| {
                    if op.hlc.len() > 128 {
                        return Err("hlc too long".into());
                    }
                    let data = BASE64.decode(&op.data).map_err(|_| "malformed data")?;
                    // Nonce and tag, plus something.
                    if data.len() <= 40 {
                        return Err("not an encrypted op".into());
                    }
                    Ok(data)
                });
                match checked {
                    Ok(data) => {
                        let digest = blake3::hash(&data);
                        let link = chain(&prev, &op.hlc, digest.as_bytes());
                        if insert.execute(params![op.hlc, digest.as_bytes(), data, link])? > 0 {
                            applied += 1;
                            prev = link;
                        }
                    }
                    Err(reason) => rejected.push(Rejection {
                        index: index as u32,
                        reason,
                    }),
                }
            }
        }
        tx.commit()?;
        Ok(PushResponse {
            applied,
            last_seq: self.last_seq()?,
            rejected,
            chain: Some(chain_hex(&prev)),
        })
    }

    /// The chain at the last op up to `seq`.
    fn chain_at(&self, seq: i64) -> synapse_core::Result<Chain> {
        let mut st = self
            .conn
            .prepare_cached("SELECT chain FROM ops WHERE seq <= ?1 ORDER BY seq DESC LIMIT 1")?;
        let found = st.query_row([seq], |r| r.get(0)).optional()?;
        Ok(found.unwrap_or(CHAIN_START))
    }

    fn since(&self, after: i64, limit: u32) -> synapse_core::Result<Vec<SealedRecord>> {
        let mut st = self.conn.prepare_cached(
            "SELECT seq, hlc, data FROM ops WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?;
        let rows = st.query_map(params![after, limit], |r| {
            Ok(SealedRecord {
                seq: r.get(0)?,
                op: SealedOp {
                    hlc: r.get(1)?,
                    data: BASE64.encode(r.get_ref(2)?.as_blob()?),
                },
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What a client needs of the ops it did not ask for.
    fn skipped(&self, ops: Vec<SealedRecord>) -> synapse_core::Result<Vec<SkippedOp>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT digest FROM ops WHERE seq = ?1")?;
        ops.into_iter()
            .map(|r| {
                let digest: Chain = st.query_row([r.seq], |row| row.get(0))?;
                Ok(SkippedOp {
                    seq: r.seq,
                    hlc: r.op.hlc,
                    digest: chain_hex(&digest),
                })
            })
            .collect()
    }
}

async fn info(h: &Arc<GraphHandle>, who: &Principal) -> ApiResult<Json<EncryptedInfo>> {
    let ((keyset, keyset_revision), last_seq) = h
        .run_sealed(|log| Ok((log.keyset()?, log.last_seq()?)))
        .await?;
    Ok(Json(EncryptedInfo {
        server_id: h.server_id.clone(),
        last_seq,
        read_only: !who.write,
        keyset,
        keyset_revision,
    }))
}

fn check_keyset(keyset: &Keyset) -> ApiResult<()> {
    keyset.validate().map_err(ApiError::bad_request)
}

/// `PUT /graphs/{id}/encrypted`: create if missing. If it exists, by this or another device,
/// the answer is the stored keyset and nothing changes.
pub async fn put(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
    Json(req): Json<CreateEncrypted>,
) -> ApiResult<Json<EncryptedInfo>> {
    check_keyset(&req.keyset)?;
    if who.write && who.can_access(&id) {
        s.graphs.create_encrypted(&id, req.keyset).await?;
    }
    info(&graph_for(&s, &who, &id, Access::Read).await?, &who).await
}

pub async fn get(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
) -> ApiResult<Json<EncryptedInfo>> {
    info(&graph_for(&s, &who, &id, Access::Read).await?, &who).await
}

/// `PUT /graphs/{id}/encrypted/keyset`: a new passphrase for the same data key.
pub async fn put_keyset(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
    Json(req): Json<ReplaceKeyset>,
) -> ApiResult<Json<EncryptedInfo>> {
    let h = graph_for(&s, &who, &id, Access::Write).await?;
    check_keyset(&req.keyset)?;
    let replaced = h
        .run_sealed(move |log| {
            if log.keyset()?.0.key_id != req.keyset.key_id {
                return Err(synapse_core::Error::Invalid(
                    "the keyset is for another data key".into(),
                ));
            }
            log.replace_keyset(req.revision, &req.keyset)
        })
        .await?;
    if !replaced {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "the passphrase was changed meanwhile",
        ));
    }
    tracing::info!(graph = %id, principal = %who.name, "passphrase changed");
    info(&h, &who).await
}

pub async fn push(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
    Json(req): Json<PushSealed>,
) -> ApiResult<Json<PushResponse>> {
    if req.ops.len() > MAX_PUSH_OPS {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("at most {MAX_PUSH_OPS} ops per push"),
        ));
    }
    let h = graph_for(&s, &who, &id, Access::Write).await?;
    let max_future_ms = s.max_clock_skew.as_millis() as i64;
    let resp = h
        .run_sealed(move |log| {
            let now = chrono::Utc::now().timestamp_millis();
            log.push(&req.ops, now, max_future_ms)
        })
        .await?;
    if resp.applied > 0 {
        h.publish_seq(resp.last_seq);
    }
    if let Some(first) = resp.rejected.first() {
        tracing::warn!(graph = %id, principal = %who.name, rejected = resp.rejected.len(), first = %first.reason, "push: ops rejected");
    }
    tracing::info!(graph = %id, principal = %who.name, applied = resp.applied, "push");
    Ok(Json(resp))
}

pub async fn pull(
    State(s): State<AppState>,
    Extension(who): Extension<Principal>,
    Path(id): Path<String>,
    Query(q): Query<PullQuery>,
) -> ApiResult<Json<PullSealed>> {
    let h = graph_for(&s, &who, &id, Access::Read).await?;
    let limit = q.limit();
    let server_id = h.server_id.clone();
    let resp = h
        .run_sealed(move |log| {
            let ops = log.since(q.since, limit)?;
            let scanned = ops.len() as u32;
            let next_cursor = ops.last().map_or(q.since, |r| r.seq);
            let (ops, skipped) = ops.into_iter().partition(|r| q.wants(&r.op.hlc));
            let last_seq = log.last_seq()?;
            Ok(PullSealed {
                server_id,
                ops,
                skipped: log.skipped(skipped)?,
                since_chain: chain_hex(&log.chain_at(q.since)?),
                chain: chain_hex(&log.chain_at(next_cursor)?),
                next_cursor,
                last_seq,
                has_more: scanned == limit && next_cursor < last_seq,
            })
        })
        .await?;
    Ok(Json(resp))
}
