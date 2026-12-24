use crate::encryption::{GraphKey, encrypted_size};
use crate::error::{Error, Result};
use crate::protocol::{PushResponse, Rejection, SealedOp, SyncEvent, WireOp, hlc_actor, is_poison};
use crate::remote::{Remote, RemoteConfig, blocking};
use crate::state::{self, Anchor, Cursors, SyncState, SyncStatus};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::StreamExt;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use synapse_core::{Graph, Op};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlobPolicy {
    /// Download blobs of synced assets right after pulling their ops.
    Eager,
    /// Only download when asked via [`SyncClient::ensure_blob`] (e.g. metered connections).
    OnDemand,
}

#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub remote: RemoteConfig,
    /// Key of the graph if it is end-to-end encrypted. With a key the client never sends or
    /// accepts anything unencrypted, whatever the server says about the graph.
    pub encryption: Option<GraphKey>,
    /// Ops per push/pull request.
    pub batch_size: u32,
    pub blob_policy: BlobPolicy,
    /// Background loop: how often to check for unpushed local ops.
    pub poll_interval: Duration,
    /// Background loop: full sync at least this often even without notifications.
    pub full_sync_interval: Duration,
    pub max_backoff: Duration,
}

impl SyncConfig {
    pub fn new(remote: RemoteConfig) -> Self {
        Self {
            remote,
            encryption: None,
            batch_size: 500,
            blob_policy: BlobPolicy::Eager,
            poll_interval: Duration::from_secs(5),
            full_sync_interval: Duration::from_secs(120),
            max_backoff: Duration::from_secs(300),
        }
    }
}

struct Inner {
    graph: Arc<Mutex<Graph>>,
    cfg: SyncConfig,
    remote: Remote,
    state: watch::Sender<SyncState>,
    /// Serialises sync cycles (manual `sync_once` vs the background loop).
    cycle: tokio::sync::Mutex<()>,
    /// Remote changed (SSE) or caller asked for a sync.
    dirty: AtomicBool,
    wake: Notify,
    /// Some synced assets may lack their blob locally.
    blobs_dirty: AtomicBool,
    quarantined: AtomicU64,
    /// When to offer refused assets to the server again (`None`: in the next cycle).
    refused_retry_at: Mutex<Option<Instant>>,
}

/// Refused assets are not offered again in every cycle: most would be refused again.
const REFUSED_RETRY: Duration = Duration::from_secs(15 * 60);

enum Upload {
    Done,
    /// The blob is not stored locally.
    Missing,
    /// The server does not accept it (size limit, quota, disk full).
    Refused(String),
}

/// Most encrypted data (base64) in one push; the server takes bodies of up to 64 MiB.
const MAX_SEALED_PUSH: usize = 16 << 20;

/// An op as it came from the server.
struct Incoming {
    seq: i64,
    hlc: String,
    /// `Err` holds the data of an encrypted op that no device with the key made for this
    /// place: damaged, or tampered with.
    op: std::result::Result<Op, String>,
}

struct Pulled {
    server_id: String,
    ops: Vec<Incoming>,
    next_cursor: i64,
    has_more: bool,
    since_chain: Option<String>,
    chain: Option<String>,
}

const HLC: &str = "hlc:";

fn hlc_anchor(seq: i64, hlc: &str) -> Anchor {
    Anchor {
        seq,
        digest: format!("{HLC}{hlc}"),
    }
}

/// Whether the log is the one of `known`, given its chain there. True if that cannot be told
/// (servers up to v1.1 send no chain).
fn same_log(known: &Anchor, chain: Option<&str>) -> bool {
    known.seq == 0
        || known.digest.starts_with(HLC)
        || chain.is_none_or(|chain| chain == known.digest)
}

/// An op of the server's log.
struct Found {
    hlc: String,
    chain: Option<String>,
}

impl Found {
    fn is(&self, known: &Anchor) -> bool {
        match known.digest.strip_prefix(HLC) {
            Some(hlc) => hlc == self.hlc,
            // Without a chain (the server went back to v1.1) nothing says that it is the same.
            None => self.chain.as_ref() == Some(&known.digest),
        }
    }
}

/// Per-cycle counters.
#[derive(Debug, Default)]
struct Cycle {
    /// Encrypted ops that failed authentication.
    forged: u64,
    pushed: u64,
    pulled: u64,
    skipped_assets: u64,
    failed_blobs: u64,
    refused_assets: u64,
    refused_reason: Option<String>,
}

/// Replicates a local [`Graph`] with a Synapse server. Cheap to clone.
///
/// The graph is shared as `Arc<Mutex<Graph>>` (the core `Graph` is not `Sync`); the client only
/// holds the lock for short database steps, never across network calls.
#[derive(Clone)]
pub struct SyncClient {
    inner: Arc<Inner>,
}

impl SyncClient {
    /// With a key it also binds the graph to the encrypted one, before anything is sent, so that
    /// no client syncs it unencrypted (see [`crate::allow_unencrypted`]). Fails if it is already
    /// bound to another one: moving it takes [`crate::bind_encrypted`].
    pub fn new(graph: Arc<Mutex<Graph>>, cfg: SyncConfig) -> Result<Self> {
        let remote = Remote::new(cfg.remote.clone())?;
        if let Some(key) = &cfg.encryption {
            if key.graph_id() != cfg.remote.graph_id {
                return Err(Error::Encryption("the key belongs to another graph".into()));
            }
            let g = graph.lock().unwrap_or_else(PoisonError::into_inner);
            state::bind_if_free(&g, key)?;
        }
        let (state, _) = watch::channel(SyncState::default());
        let inner = Arc::new(Inner {
            graph,
            cfg,
            remote,
            state,
            cycle: tokio::sync::Mutex::new(()),
            dirty: AtomicBool::new(true),
            wake: Notify::new(),
            blobs_dirty: AtomicBool::new(true),
            quarantined: AtomicU64::new(0),
            refused_retry_at: Mutex::new(None),
        });
        Ok(Self { inner })
    }

    pub fn remote(&self) -> &Remote {
        &self.inner.remote
    }

    /// Current state for the UI.
    pub fn state(&self) -> SyncState {
        self.inner.state.borrow().clone()
    }

    /// Receiver that fires on every state change.
    pub fn subscribe(&self) -> watch::Receiver<SyncState> {
        self.inner.state.subscribe()
    }

    /// Recomputes the pending-ops count (call after local edits to update the UI badge).
    pub async fn refresh_pending(&self) -> Result<u64> {
        let read_only = self.inner.state.borrow().read_only;
        let n = self
            .with_graph(move |g| Ok(state::pending_now(g, read_only)?))
            .await?;
        self.inner.state.send_modify(|s| s.pending_ops = n);
        Ok(n)
    }

    /// Asks the background loop to sync soon (call after local edits).
    pub fn trigger(&self) {
        self.inner.dirty.store(true, Ordering::SeqCst);
        self.inner.wake.notify_one();
    }

    async fn with_graph<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Graph) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let graph = self.inner.graph.clone();
        tokio::task::spawn_blocking(move || {
            let g = graph.lock().unwrap_or_else(PoisonError::into_inner);
            f(&g)
        })
        .await
        .map_err(|e| Error::Task(e.to_string()))?
    }

    /// One full cycle: push local ops (+ their blobs), pull remote ops, fetch blobs.
    pub async fn sync_once(&self) -> Result<()> {
        let _cycle = self.inner.cycle.lock().await;
        self.inner.dirty.store(false, Ordering::SeqCst);
        self.inner.state.send_modify(|s| {
            s.status = SyncStatus::Syncing;
            s.message = None;
        });
        let res = self.run_cycle().await;
        let read_only = self.inner.state.borrow().read_only;
        let pending = self
            .with_graph(move |g| Ok(state::pending_now(g, read_only)?))
            .await
            .unwrap_or(0);
        match &res {
            Ok(c) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                self.inner.state.send_modify(|s| {
                    s.status = SyncStatus::Idle;
                    s.message = if c.forged > 0 {
                        Some(format!(
                            "{} change(s) from the server were damaged or tampered with, and \
                             ignored",
                            c.forged
                        ))
                    } else {
                        c.refused_reason.as_ref().map(|reason| {
                            format!("{} attachment(s) not uploaded: {reason}", c.refused_assets)
                        })
                    };
                    s.refused_assets = c.refused_assets;
                    s.pending_ops = pending;
                    s.last_sync_ms = Some(now);
                    s.last_pushed = c.pushed;
                    s.last_pulled = c.pulled;
                    s.skipped_assets = c.skipped_assets;
                    s.failed_blobs = c.failed_blobs;
                    s.quarantined_ops = self.inner.quarantined.load(Ordering::SeqCst);
                });
            }
            Err(e) => {
                let status = if e.is_offline() {
                    SyncStatus::Offline
                } else {
                    SyncStatus::Error
                };
                warn!(error = %e, ?status, "sync cycle failed");
                self.inner.state.send_modify(|s| {
                    s.status = status;
                    s.message = Some(e.to_string());
                    s.pending_ops = pending;
                    s.quarantined_ops = self.inner.quarantined.load(Ordering::SeqCst);
                });
            }
        }
        res.map(|_| ())
    }

    async fn run_cycle(&self) -> Result<Cycle> {
        let (server_id, read_only, mut cur) = match &self.inner.cfg.encryption {
            Some(key) => self.begin_encrypted(key).await?,
            None => self.begin().await?,
        };
        let mut stats = Cycle::default();
        if !read_only {
            self.retry_refused(&mut cur, &mut stats).await?;
            self.push_all(&mut cur, &mut stats).await?;
        }
        (stats.refused_assets, stats.refused_reason) =
            self.with_graph(|g| Ok(state::refused_summary(g)?)).await?;
        let (pulled, got_assets) = self.pull_all(&mut cur, &server_id, &mut stats).await?;
        stats.pulled = pulled;
        if got_assets {
            self.inner.blobs_dirty.store(true, Ordering::SeqCst);
        }
        if self.inner.cfg.blob_policy == BlobPolicy::Eager
            && self.inner.blobs_dirty.load(Ordering::SeqCst)
        {
            stats.failed_blobs = self.fetch_missing_blobs().await?;
            // Failed blobs are retried on the next cycle.
            self.inner
                .blobs_dirty
                .store(stats.failed_blobs > 0, Ordering::SeqCst);
        }
        Ok(stats)
    }

    /// Opens the graph on the server, creating it if needed.
    async fn begin(&self) -> Result<(String, bool, Cursors)> {
        let remote = &self.inner.remote;
        let graph_id = remote.config().graph_id.clone();
        // Before any request: not even the server saying otherwise makes it plaintext again.
        self.check_binding().await?;
        let info = remote.ensure_graph().await?;
        self.inner
            .state
            .send_modify(|s| s.read_only = info.read_only);
        let (key, server_id) = (remote.key(), info.server_id.clone());
        let cur = self
            .with_graph(move |g| {
                // Again: another process may have moved the graph while the server answered.
                state::check_unencrypted(g, &graph_id)?;
                Ok(state::load(g, &key, &server_id)?)
            })
            .await?;
        let cur = self.verify(cur, &info.server_id).await?;
        Ok((info.server_id, info.read_only, cur))
    }

    /// Fails if the graph was moved: this client has no key but the graph only syncs encrypted,
    /// or it is bound to another encrypted graph. Another process may do that at any time, so
    /// this runs before every upload, *after* reading what goes up: whatever is sent was written
    /// before the move.
    async fn check_binding(&self) -> Result<()> {
        let key = self.inner.cfg.encryption.clone();
        let graph_id = self.inner.cfg.remote.graph_id.clone();
        self.with_graph(move |g| match key {
            Some(key) => state::check_bound(g, &key),
            None => state::check_unencrypted(g, &graph_id),
        })
        .await
    }

    /// The op at `seq` of the server's log.
    async fn op_at(&self, seq: i64) -> Result<Option<Found>> {
        let remote = &self.inner.remote;
        let (found, chain) = if self.inner.cfg.encryption.is_some() {
            let resp = remote.pull_sealed(seq - 1, 1, None).await?;
            let found = resp.ops.into_iter().next().map(|r| (r.seq, r.op.hlc));
            (found, Some(resp.chain))
        } else {
            let resp = remote.pull(seq - 1, 1, None).await?;
            let found = resp.ops.into_iter().next().map(|r| (r.seq, r.hlc));
            (found, resp.chain)
        };
        Ok(found
            .filter(|(s, _)| *s == seq)
            .map(|(_, hlc)| Found { hlc, chain }))
    }

    /// Checks that the server still has the log the cursors stand for. If it went back to an
    /// older state (a restored backup) everything starts from zero, also when other devices have
    /// written since and the log is as long as before.
    async fn verify(&self, cur: Cursors, server_id: &str) -> Result<Cursors> {
        for known in [Some(&cur.pulled), cur.pushed.as_ref()] {
            let Some(known) = known.filter(|a| a.seq > 0) else {
                continue;
            };
            if !self.op_at(known.seq).await?.is_some_and(|f| f.is(known)) {
                warn!(
                    seq = known.seq,
                    "the server went back to an older state: syncing from the start"
                );
                let (key, server_id) = (cur.remote_key().to_string(), server_id.to_string());
                return self
                    .with_graph(move |g| Ok(state::restart(g, &key, &server_id)?))
                    .await;
            }
        }
        Ok(cur)
    }

    /// Notes in `cur` the server's log as it is after a push.
    async fn note_push(&self, cur: &mut Cursors, resp: &PushResponse) -> Result<()> {
        let seq = resp.last_seq;
        if seq <= cur.pull_cursor {
            return Ok(());
        }
        cur.pushed = Some(match &resp.chain {
            Some(chain) => Anchor {
                seq,
                digest: chain.clone(),
            },
            None => match self.op_at(seq).await? {
                Some(found) => hlc_anchor(seq, &found.hlc),
                // Gone already: the next cycle finds out what happened.
                None => return Err(Error::Protocol("server graph changed mid-sync".into())),
            },
        });
        Ok(())
    }

    /// Opens the encrypted graph on the server. Never creates it: a graph that vanished or
    /// changed its key is for the user to look at.
    async fn begin_encrypted(&self, key: &GraphKey) -> Result<(String, bool, Cursors)> {
        let remote = &self.inner.remote;
        let remote_key = format!("{}|{}", remote.key(), key.key_id());
        self.check_binding().await?;
        let info = remote.encrypted_info().await?.ok_or_else(|| {
            Error::Encryption(
                "the encrypted graph is no longer on the server. \"Change passphrase\" creates \
                 it again from this device"
                    .into(),
            )
        })?;
        if info.keyset.key_id != key.key_id() {
            return Err(Error::Encryption(
                "the graph on the server is encrypted with another key. Join it again with its \
                 passphrase"
                    .into(),
            ));
        }
        self.inner
            .state
            .send_modify(|s| s.read_only = info.read_only);
        let (key, server_id) = (key.clone(), info.server_id.clone());
        let cur = self
            .with_graph(move |g| {
                // Again: another process may have moved the graph while the server answered.
                state::check_bound(g, &key)?;
                Ok(state::load(g, &remote_key, &server_id)?)
            })
            .await?;
        let cur = self.verify(cur, &info.server_id).await?;
        Ok((info.server_id, info.read_only, cur))
    }

    /// Sends ops, encrypted if the graph is. The only way ops leave this client.
    async fn push_ops(&self, ops: Vec<WireOp>) -> Result<PushResponse> {
        let Some(key) = self.inner.cfg.encryption.clone() else {
            self.check_binding().await?;
            return self.inner.remote.push(ops).await;
        };
        let sealed = blocking(move || {
            ops.iter()
                .map(|w| {
                    Ok(SealedOp {
                        data: BASE64.encode(key.seal_op(&w.hlc, &w.op)?),
                        hlc: w.hlc.clone(),
                    })
                })
                .collect::<Result<Vec<_>>>()
        })
        .await?;
        let mut total = PushResponse {
            applied: 0,
            last_seq: 0,
            rejected: Vec::new(),
            chain: None,
        };
        let mut sealed = sealed.into_iter().peekable();
        let mut sent = 0;
        while sealed.peek().is_some() {
            let (mut part, mut size) = (Vec::new(), 0);
            while let Some(op) =
                sealed.next_if(|op| size == 0 || size + op.data.len() <= MAX_SEALED_PUSH)
            {
                size += op.data.len();
                part.push(op);
            }
            let n = part.len() as u32;
            self.check_binding().await?;
            let resp = self.inner.remote.push_sealed(part).await?;
            total.applied += resp.applied;
            total.last_seq = resp.last_seq;
            total.chain = resp.chain;
            total
                .rejected
                .extend(resp.rejected.into_iter().map(|r| Rejection {
                    index: sent + r.index,
                    reason: r.reason,
                }));
            sent += n;
        }
        Ok(total)
    }

    /// Fetches ops, decrypted if the graph is encrypted. The only way ops get in.
    async fn pull_ops(&self, since: i64, limit: u32, me: &str) -> Result<Pulled> {
        let remote = &self.inner.remote;
        let Some(key) = self.inner.cfg.encryption.clone() else {
            let resp = remote.pull(since, limit, Some(me)).await?;
            return Ok(Pulled {
                server_id: resp.server_id,
                ops: resp
                    .ops
                    .into_iter()
                    .map(|r| Incoming {
                        seq: r.seq,
                        hlc: r.hlc,
                        op: Ok(r.op),
                    })
                    .collect(),
                next_cursor: resp.next_cursor,
                has_more: resp.has_more,
                since_chain: resp.since_chain,
                chain: resp.chain,
            });
        };
        let resp = remote.pull_sealed(since, limit, Some(me)).await?;
        blocking(move || {
            if !resp.is_consistent() {
                return Err(Error::Protocol(
                    "the data of the encrypted graph on the server is damaged".into(),
                ));
            }
            let mut ops = Vec::with_capacity(resp.ops.len());
            for r in resp.ops {
                let SealedOp { hlc, data } = r.op;
                let opened = match BASE64.decode(&data) {
                    Ok(bytes) => key.open_op(&hlc, &bytes),
                    Err(_) => Err(synapse_crypto::Error::Decrypt.into()),
                };
                let op = match opened {
                    Ok(op) => Ok(op),
                    Err(Error::Crypto(_)) => Err(data),
                    // Authentic, but unknown here. Skipping it would lose it for good.
                    Err(_) => {
                        return Err(Error::Encryption(
                            "another device uses a newer version of Synapse: update this one"
                                .into(),
                        ));
                    }
                };
                ops.push(Incoming {
                    seq: r.seq,
                    hlc,
                    op,
                });
            }
            Ok(Pulled {
                server_id: resp.server_id,
                ops,
                next_cursor: resp.next_cursor,
                has_more: resp.has_more,
                since_chain: Some(resp.since_chain),
                chain: Some(resp.chain),
            })
        })
        .await
    }

    /// Pushes ops originated by this replica. Ops that were *applied from the server* are
    /// re-logged locally by the core, but carry another actor in their HLC, so they are skipped
    /// here: that is what prevents echoing them back.
    async fn push_all(&self, cur: &mut Cursors, stats: &mut Cycle) -> Result<()> {
        let limit = self.inner.cfg.batch_size;
        let seed_until = cur.seed_until;
        loop {
            let after = cur.pushed_seq;
            let (batch, scanned_to, scanned) = self
                .with_graph(move |g| {
                    let recs = g.ops_since(after, limit)?;
                    let n = recs.len();
                    let last = recs.last().map_or(after, |r| r.seq);
                    let me = g.actor().to_string();
                    let ops: Vec<WireOp> = recs
                        .into_iter()
                        .filter(|r| r.seq <= seed_until || hlc_actor(&r.hlc) == Some(me.as_str()))
                        .map(|r| WireOp {
                            hlc: r.hlc,
                            op: r.op,
                        })
                        .collect();
                    Ok((ops, last, n))
                })
                .await?;
            if scanned == 0 {
                return Ok(());
            }
            let mut batch = batch;
            if !batch.is_empty() {
                // Blobs first, so the server never knows an asset it cannot serve. An asset
                // whose blob is missing locally can never be uploaded: skip its op (and warn)
                // instead of blocking every later op of this device.
                let hashes: BTreeSet<String> = batch
                    .iter()
                    .filter_map(|w| match &w.op {
                        Op::PutAsset { asset } => Some(asset.hash.clone()),
                        _ => None,
                    })
                    .collect();
                for h in hashes {
                    let is_op =
                        |w: &WireOp| matches!(&w.op, Op::PutAsset { asset } if asset.hash == h);
                    match self.upload_blob(&h).await? {
                        Upload::Done => {}
                        Upload::Missing => {
                            let before = batch.len();
                            batch.retain(|w| !is_op(w));
                            stats.skipped_assets += (before - batch.len()) as u64;
                        }
                        // Same for a blob the server does not take, but it may take it later
                        // (space freed, limits raised): keep the op aside.
                        Upload::Refused(reason) => {
                            if let Some(i) = batch.iter().position(is_op) {
                                let op = batch.remove(i);
                                self.with_graph(move |g| Ok(state::refuse(g, &h, &op, &reason)?))
                                    .await?;
                            }
                        }
                    }
                }
                if !batch.is_empty() {
                    stats.pushed += batch.len() as u64;
                    let resp = self.push_ops(batch).await?;
                    self.note_push(cur, &resp).await?;
                    if !resp.rejected.is_empty() {
                        self.inner
                            .quarantined
                            .fetch_add(resp.rejected.len() as u64, Ordering::SeqCst);
                        for r in &resp.rejected {
                            warn!(index = r.index, reason = %r.reason, "server rejected a local op");
                        }
                    }
                }
            }
            cur.pushed_seq = scanned_to;
            let saved = cur.clone();
            self.with_graph(move |g| state::save_pushed(g, &saved))
                .await?;
            if (scanned as u32) < limit {
                return Ok(());
            }
        }
    }

    /// Offers the refused assets to the server again, at most every [`REFUSED_RETRY`].
    async fn retry_refused(&self, cur: &mut Cursors, stats: &mut Cycle) -> Result<()> {
        let retry_at = || {
            let at = self.inner.refused_retry_at.lock();
            at.unwrap_or_else(PoisonError::into_inner)
        };
        if retry_at().is_some_and(|t| Instant::now() < t) {
            return Ok(());
        }
        for (hash, op) in self.with_graph(|g| Ok(state::refused(g)?)).await? {
            match self.upload_blob(&hash).await? {
                // Still refused; a smaller one may fit.
                Upload::Refused(_) => continue,
                Upload::Missing => stats.skipped_assets += 1,
                Upload::Done => {
                    let resp = self.push_ops(vec![op]).await?;
                    self.note_push(cur, &resp).await?;
                    let saved = cur.clone();
                    self.with_graph(move |g| state::save_pushed(g, &saved))
                        .await?;
                    stats.pushed += 1;
                }
            }
            self.with_graph(move |g| Ok(state::unrefuse(g, &hash)?))
                .await?;
        }
        *retry_at() = Some(Instant::now() + REFUSED_RETRY);
        Ok(())
    }

    async fn pull_all(
        &self,
        cur: &mut Cursors,
        server_id: &str,
        stats: &mut Cycle,
    ) -> Result<(u64, bool)> {
        let limit = self.inner.cfg.batch_size;
        let me = self.with_graph(|g| Ok(g.actor().to_string())).await?;
        let mut applied_total = 0;
        let mut got_assets = false;
        loop {
            // Up to the last push first, to check that the log is still the one it went to.
            let limit = match &cur.pushed {
                Some(a) => i64::from(limit).min(a.seq - cur.pull_cursor).max(1) as u32,
                None => limit,
            };
            let resp = self.pull_ops(cur.pull_cursor, limit, &me).await?;
            if resp.server_id != server_id {
                return Err(Error::Protocol("server graph changed mid-sync".into()));
            }
            // If the server went back to a backup in the middle of this cycle, the next one
            // finds out and starts again.
            let moved = || Error::Protocol("server graph changed mid-sync".into());
            if !same_log(&cur.pulled, resp.since_chain.as_deref()) {
                return Err(moved());
            }
            let next = resp.next_cursor.max(cur.pull_cursor);
            let last = resp.ops.last().map(|r| (r.seq, r.hlc.as_str()));
            let pulled = if let Some(chain) = resp.chain.filter(|_| next > 0) {
                Anchor {
                    seq: next,
                    digest: chain,
                }
            } else if next == cur.pull_cursor {
                cur.pulled.clone()
            } else {
                match last.filter(|(seq, _)| *seq == next) {
                    Some((_, hlc)) => hlc_anchor(next, hlc),
                    None => {
                        let found = self.op_at(next).await?.ok_or_else(moved)?;
                        hlc_anchor(next, &found.hlc)
                    }
                }
            };
            if let Some(a) = cur.pushed.take_if(|a| a.seq <= next)
                && a.seq == next
                && a.digest.starts_with(HLC) == pulled.digest.starts_with(HLC)
                && a != pulled
            {
                return Err(moved());
            }
            cur.pull_cursor = next;
            cur.pulled = pulled;
            let saved = cur.clone();
            let me2 = me.clone();
            let (applied, assets, quarantined, forged) = self
                .with_graph(move |g| {
                    let (mut applied, mut assets) = (0u64, false);
                    let (mut quarantined, mut forged) = (0u64, 0u64);
                    for rec in resp.ops {
                        // Defence in depth: never re-apply our own ops.
                        if hlc_actor(&rec.hlc) == Some(me2.as_str()) {
                            continue;
                        }
                        let op = match rec.op {
                            Ok(op) => op,
                            Err(data) => {
                                warn!(seq = rec.seq, "quarantined an op that is not authentic");
                                state::quarantine_junk(g, rec.seq, &rec.hlc, &data)?;
                                quarantined += 1;
                                forged += 1;
                                continue;
                            }
                        };
                        match g.apply_remote(&rec.hlc, &op) {
                            Ok(true) => {
                                applied += 1;
                                assets |= matches!(op, Op::PutAsset { .. });
                            }
                            Ok(false) => {}
                            // An op that can never apply must not wedge the pull forever:
                            // park it and move on. Storage errors stay fatal (retried).
                            Err(e) if is_poison(&e) => {
                                warn!(seq = rec.seq, hlc = %rec.hlc, error = %e, "quarantined remote op");
                                let payload = serde_json::to_string(&op)
                                    .map_err(synapse_core::Error::from)?;
                                state::quarantine(g, rec.seq, &rec.hlc, &payload, &e.to_string())?;
                                quarantined += 1;
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                    state::save_pulled(g, &saved)?;
                    Ok((applied, assets, quarantined, forged))
                })
                .await?;
            self.inner
                .quarantined
                .fetch_add(quarantined, Ordering::SeqCst);
            stats.forged += forged;
            // Published per batch, so the UI hears of it even if the cycle fails later.
            if applied > 0 {
                self.inner
                    .state
                    .send_modify(|s| s.remote_changes += applied);
            }
            applied_total += applied;
            got_assets |= assets;
            if !resp.has_more {
                return Ok((applied_total, got_assets));
            }
        }
    }

    // ----------------------------------------------------------------- blobs

    /// Uploads the blob of a local asset.
    async fn upload_blob(&self, hash: &str) -> Result<Upload> {
        self.check_binding().await?;
        let h = hash.to_string();
        let path = self.with_graph(move |g| Ok(g.blobs().path_of(&h))).await?;
        if !path.exists() {
            warn!(%hash, "asset registered but its blob is missing locally; not pushing it");
            return Ok(Upload::Missing);
        }
        let uploaded = match &self.inner.cfg.encryption {
            None => self
                .inner
                .remote
                .upload_blob(hash, &path)
                .await
                .map(|()| true),
            Some(key) => self.upload_encrypted(key, hash, path).await,
        };
        match uploaded {
            Ok(true) => Ok(Upload::Done),
            Ok(false) => {
                warn!(%hash, "the stored file does not match its hash; not pushing it");
                Ok(Upload::Missing)
            }
            Err(e) => match e.blob_refused() {
                Some(reason) => {
                    warn!(%hash, %reason, "the server refused a blob");
                    Ok(Upload::Refused(reason.to_string()))
                }
                None => Err(e),
            },
        }
    }

    /// Uploads the blob encrypted. `false` if the local file is damaged.
    async fn upload_encrypted(&self, key: &GraphKey, hash: &str, path: PathBuf) -> Result<bool> {
        let remote = &self.inner.remote;
        let id = key.blob_id(hash);
        if remote.blob_upload_offset(&id).await?.is_none() {
            return Ok(true);
        }
        // Through a temporary file: the server checks the hash of what it receives, and an
        // interrupted upload resumes at any byte. Encrypting again gives the same file.
        let enc = self.temp_blob(format!("sync-{id}.enc")).await?;
        let (key, hash, dest) = (key.clone(), hash.to_string(), enc.clone());
        let digest = blocking(move || key.encrypt_blob(&hash, &path, &dest)).await?;
        let Some(digest) = digest else {
            return Ok(false);
        };
        let sent = remote.upload_encrypted_blob(&id, &enc, &digest).await;
        let _ = tokio::fs::remove_file(&enc).await;
        sent.map(|()| true)
    }

    /// A path for temporary files, on the same filesystem as the blobs.
    async fn temp_blob(&self, name: String) -> Result<PathBuf> {
        self.with_graph(move |g| Ok(g.dir().join("blobs").join("tmp").join(name)))
            .await
    }

    /// Downloads and decrypts a blob. A damaged one is dropped, to start again.
    async fn download_encrypted(
        &self,
        key: &GraphKey,
        hash: &str,
        size: Option<u64>,
        dest: &Path,
    ) -> Result<()> {
        let id = key.blob_id(hash);
        let part = self.temp_blob(format!("sync-{id}.part")).await?;
        let plain = self.temp_blob(format!("sync-{id}.dec")).await?;
        self.inner
            .remote
            .fetch_blob(&id, &part, size.map(encrypted_size))
            .await?;
        let (key, hash, src, out) = (key.clone(), hash.to_string(), part.clone(), plain.clone());
        let opened = blocking(move || key.decrypt_blob(&hash, &src, &out)).await;
        let _ = tokio::fs::remove_file(&part).await;
        opened?;
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::rename(&plain, dest).await?;
        Ok(())
    }

    /// Downloads blob `hash` if it is not stored locally yet (resumes partial downloads).
    pub async fn ensure_blob(&self, hash: &str) -> Result<()> {
        if !synapse_core_hash_ok(hash) {
            return Err(Error::Protocol(format!("invalid blob hash {hash:?}")));
        }
        let h = hash.to_string();
        let (dest, part, size, have) = self
            .with_graph(move |g| {
                let dest = g.blobs().path_of(&h);
                let part = g
                    .dir()
                    .join("blobs")
                    .join("tmp")
                    .join(format!("sync-{h}.part"));
                let size = g.asset(&h)?.map(|a| a.size);
                Ok((dest.clone(), part, size, dest.exists()))
            })
            .await?;
        if have {
            return Ok(());
        }
        let mut last = None;
        for _ in 0..2 {
            let done = match &self.inner.cfg.encryption {
                None => self.inner.remote.download(hash, size, &part, &dest).await,
                Some(key) => self.download_encrypted(key, hash, size, &dest).await,
            };
            match done {
                Ok(()) => return Ok(()),
                Err(e @ Error::Protocol(_)) => last = Some(e), // retry from scratch
                Err(e) => return Err(e),
            }
        }
        Err(last.unwrap())
    }

    /// Downloads every asset blob we lack. A blob that fails (e.g. 404) is logged and left
    /// for the next cycle; the others still download. Returns how many failed. Connectivity
    /// errors abort the cycle since every other blob would fail too.
    async fn fetch_missing_blobs(&self) -> Result<u64> {
        let missing = self
            .with_graph(|g| {
                let mut st = g.conn().prepare("SELECT hash FROM assets")?;
                let hashes = st
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(hashes
                    .into_iter()
                    .filter(|h| {
                        let valid = crate::protocol::is_valid_hash(h);
                        if !valid {
                            warn!(hash = %h, "ignoring asset with an invalid blob hash");
                        }
                        valid && !g.blobs().contains(h)
                    })
                    .collect::<Vec<_>>())
            })
            .await?;
        let mut failed = 0;
        for h in missing {
            debug!(hash = %h, "downloading blob");
            match self.ensure_blob(&h).await {
                Ok(()) => self.inner.state.send_modify(|s| s.remote_changes += 1),
                Err(e)
                    if e.is_offline() || matches!(e, Error::Unauthorized | Error::Forbidden(_)) =>
                {
                    return Err(e);
                }
                Err(e) => {
                    warn!(hash = %h, error = %e, "blob download failed; will retry next cycle");
                    failed += 1;
                }
            }
        }
        Ok(failed)
    }

    // ------------------------------------------------------------ background

    /// Starts the background loop on the current tokio runtime: syncs on server notifications
    /// (SSE), when local ops are pending, and periodically; backs off exponentially on errors
    /// and keeps working offline. Stop it with [`SyncHandle::stop`] or by dropping the handle.
    pub fn start(&self) -> SyncHandle {
        let me = self.clone();
        let loop_task = tokio::spawn(async move { me.run_loop().await });
        let me = self.clone();
        let events_task = tokio::spawn(async move { me.run_events().await });
        SyncHandle {
            client: self.clone(),
            tasks: vec![loop_task, events_task],
        }
    }

    async fn run_loop(self) {
        let cfg = &self.inner.cfg;
        let mut backoff = Duration::from_secs(1);
        let mut last_full: Option<tokio::time::Instant> = None;
        loop {
            let pending = self.refresh_pending().await.unwrap_or(0);
            // A read-only token cannot push them: do not poll for it.
            let pushable = pending > 0 && !self.inner.state.borrow().read_only;
            let due = last_full.is_none_or(|t| t.elapsed() >= cfg.full_sync_interval);
            if self.inner.dirty.load(Ordering::SeqCst) || pushable || due {
                match self.sync_once().await {
                    Ok(()) => {
                        backoff = Duration::from_secs(1);
                        last_full = Some(tokio::time::Instant::now());
                    }
                    Err(e) => {
                        let wait = jitter(backoff);
                        debug!(error = %e, ?wait, "sync failed; backing off");
                        // Keep `dirty` so we retry as soon as the backoff elapses.
                        self.inner.dirty.store(true, Ordering::SeqCst);
                        backoff = (backoff * 2).min(cfg.max_backoff);
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                }
            }
            tokio::select! {
                _ = self.inner.wake.notified() => {}
                _ = tokio::time::sleep(cfg.poll_interval) => {}
            }
        }
    }

    async fn run_events(self) {
        let mut backoff = Duration::from_secs(1);
        loop {
            match self.inner.remote.open_events().await {
                Ok(resp) => {
                    backoff = Duration::from_secs(1);
                    info!("realtime stream connected");
                    // We may have missed events while disconnected.
                    self.trigger();
                    let mut buf = String::new();
                    let mut stream = resp.bytes_stream();
                    while let Some(chunk) = stream.next().await {
                        let Ok(chunk) = chunk else { break };
                        buf.push_str(&String::from_utf8_lossy(&chunk));
                        while let Some(i) = buf.find("\n\n") {
                            let event: String = buf.drain(..i + 2).collect();
                            let notified = event
                                .lines()
                                .filter_map(|l| l.strip_prefix("data:"))
                                .any(|d| serde_json::from_str::<SyncEvent>(d.trim()).is_ok());
                            if notified {
                                self.trigger();
                            }
                        }
                    }
                }
                Err(e) => debug!(error = %e, "realtime stream unavailable"),
            }
            tokio::time::sleep(jitter(backoff)).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }
}

/// Handle of the background sync loop. Dropping it stops the loop.
pub struct SyncHandle {
    client: SyncClient,
    tasks: Vec<JoinHandle<()>>,
}

impl SyncHandle {
    pub fn client(&self) -> &SyncClient {
        &self.client
    }

    pub fn trigger(&self) {
        self.client.trigger();
    }

    pub fn stop(self) {}
}

impl Drop for SyncHandle {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

fn jitter(d: Duration) -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    d + d.mul_f64((nanos % 1000) as f64 / 4000.0)
}

fn synapse_core_hash_ok(h: &str) -> bool {
    crate::protocol::is_valid_hash(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use synapse_core::NewPage;

    /// Another process moves the graph while an unencrypted cycle is half way.
    #[tokio::test]
    async fn an_unencrypted_cycle_stops_when_the_graph_is_moved() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Arc::new(Mutex::new(Graph::open(dir.path()).unwrap()));
        let graph = open();
        // No server is needed: nothing may reach the network.
        let remote = |id: &str| RemoteConfig::new("http://127.0.0.1:1", id, "token");
        let client = SyncClient::new(graph.clone(), SyncConfig::new(remote("old"))).unwrap();
        let key = client.remote().key();
        let mut cur = state::load(&graph.lock().unwrap(), &key, "server").unwrap();
        {
            let g = graph.lock().unwrap();
            g.create_page(NewPage::titled("Secret")).unwrap();
            g.put_asset_reader(&b"secret"[..], None, None).unwrap();
        }
        let push = |cur: Cursors| {
            let client = client.clone();
            async move {
                let mut cur = cur;
                client.push_all(&mut cur, &mut Cycle::default()).await
            }
        };
        // It would have tried to send them.
        assert!(push(cur.clone()).await.unwrap_err().is_offline());

        let mut cfg = SyncConfig::new(remote("new"));
        cfg.encryption = Some(GraphKey::generate("new").unwrap());
        let moved = SyncClient::new(open(), cfg).unwrap();
        for err in [
            push(cur.clone()).await.unwrap_err(),
            client.push_ops(Vec::new()).await.unwrap_err(),
            client
                .upload_blob(&"a".repeat(64))
                .await
                .err()
                .unwrap_or(Error::Unauthorized),
        ] {
            assert!(matches!(err, Error::Encryption(_)), "{err}");
        }

        // Nor does it touch the cursors of the encrypted sync.
        moved
            .with_graph(|g| Ok(state::load(g, "new|key", "server")?))
            .await
            .unwrap();
        let g = graph.lock().unwrap();
        cur.pushed_seq = 99;
        assert!(state::save_pushed(&g, &cur).is_err());
        cur = state::load(&g, "new|key", "server").unwrap();
        assert_eq!(cur.pushed_seq, 0);
    }
}
