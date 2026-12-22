//! Persistent sync cursors (table `sync_state`) and the UI-facing state.

use crate::error::{Error, Result};
use crate::protocol::WireOp;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use synapse_core::Graph;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Idle,
    Syncing,
    /// Server unreachable; local edits are kept and pushed once it is back.
    Offline,
    /// The server answered but something failed (auth, protocol, disk...). See `message`.
    Error,
}

/// What the UI shows about sync.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SyncState {
    pub status: SyncStatus,
    /// The error or, after a successful cycle, why some assets were refused.
    pub message: Option<String>,
    /// Local ops not yet pushed to the server.
    pub pending_ops: u64,
    /// Wall-clock millis of the last fully successful cycle.
    pub last_sync_ms: Option<i64>,
    /// Ops pushed / pulled(applied) in the last successful cycle.
    pub last_pushed: u64,
    pub last_pulled: u64,
    /// Ops refused by the server or skipped locally because they can never apply (this
    /// session). Details are in the log and, for pulled ops, in table `sync_quarantine`.
    pub quarantined_ops: u64,
    /// Local assets whose blob is missing: their `PutAsset` op was not pushed.
    pub skipped_assets: u64,
    /// Blobs that could not be downloaded in the last cycle (retried next cycle).
    pub failed_blobs: u64,
    /// Local assets the server refused (too large, or its quota is full). They are kept and
    /// offered again from time to time; everything else syncs.
    pub refused_assets: u64,
    /// The token may only read: remote changes arrive, local ones stay pending.
    pub read_only: bool,
    /// Remote ops applied plus blobs downloaded since the client was created. Only grows:
    /// when it changes, the local graph changed under the UI.
    pub remote_changes: u64,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            status: SyncStatus::Idle,
            message: None,
            pending_ops: 0,
            last_sync_ms: None,
            last_pushed: 0,
            last_pulled: 0,
            quarantined_ops: 0,
            skipped_assets: 0,
            failed_blobs: 0,
            refused_assets: 0,
            read_only: false,
            remote_changes: 0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cursors {
    /// Highest local op seq already pushed (or skipped because it came from the server).
    pub pushed_seq: i64,
    /// Highest server op seq already pulled.
    pub pull_cursor: i64,
    /// Local ops up to this seq are pushed whoever made them (encrypted graphs only, see
    /// [`load_encrypted`]).
    pub seed_until: i64,
    /// The latest op known to be on the server (encrypted graphs only).
    pub anchor: Option<Anchor>,
    /// Whose cursors these are, see [`save_pushed`].
    remote_key: String,
}

/// Identifies an op of the server's log by its place and content. If it is no longer there, the
/// server went back to an older state, even if its log has grown since.
#[derive(Debug, Clone, PartialEq)]
pub struct Anchor {
    pub seq: i64,
    pub digest: String,
}

/// Data that no device with the key made: kept as a digest, and only the latest rows, or a
/// server could fill the disk.
const NOT_AUTHENTIC: &str = "not authentic";
const MAX_NOT_AUTHENTIC: u32 = 200;

pub(crate) fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS sync_quarantine (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             server_seq INTEGER NOT NULL,
             hlc TEXT NOT NULL,
             payload TEXT NOT NULL,
             reason TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS sync_refused_assets (
             hash TEXT PRIMARY KEY,
             op TEXT NOT NULL,
             reason TEXT NOT NULL
         );",
    )
}

/// Records a pulled op that can never be applied, so it is skipped instead of blocking sync.
pub(crate) fn quarantine(
    g: &Graph,
    server_seq: i64,
    hlc: &str,
    payload: &str,
    reason: &str,
) -> rusqlite::Result<()> {
    g.conn().execute(
        "INSERT INTO sync_quarantine(server_seq, hlc, payload, reason) VALUES (?1, ?2, ?3, ?4)",
        params![server_seq, hlc, payload, reason],
    )?;
    Ok(())
}

/// Records a pulled op that failed authentication.
pub(crate) fn quarantine_junk(
    g: &Graph,
    server_seq: i64,
    hlc: &str,
    data: &str,
) -> rusqlite::Result<()> {
    let hlc: String = hlc.chars().take(128).collect();
    let digest = format!("blake3:{}", blake3::hash(data.as_bytes()).to_hex());
    quarantine(g, server_seq, &hlc, &digest, NOT_AUTHENTIC)?;
    g.conn().execute(
        "DELETE FROM sync_quarantine WHERE reason = ?1 AND id NOT IN (
             SELECT id FROM sync_quarantine WHERE reason = ?1 ORDER BY id DESC LIMIT ?2)",
        params![NOT_AUTHENTIC, MAX_NOT_AUTHENTIC],
    )?;
    Ok(())
}

/// Remembers the `PutAsset` op of a blob the server refused, to push both later.
pub(crate) fn refuse(g: &Graph, hash: &str, op: &WireOp, reason: &str) -> synapse_core::Result<()> {
    g.conn().execute(
        "INSERT OR REPLACE INTO sync_refused_assets(hash, op, reason) VALUES (?1, ?2, ?3)",
        params![hash, serde_json::to_string(op)?, reason],
    )?;
    Ok(())
}

pub(crate) fn refused(g: &Graph) -> synapse_core::Result<Vec<(String, WireOp)>> {
    let mut st = g
        .conn()
        .prepare("SELECT hash, op FROM sync_refused_assets ORDER BY rowid")?;
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.map(|r| {
        let (hash, op) = r?;
        Ok((hash, serde_json::from_str(&op)?))
    })
    .collect()
}

pub(crate) fn unrefuse(g: &Graph, hash: &str) -> rusqlite::Result<()> {
    g.conn()
        .execute("DELETE FROM sync_refused_assets WHERE hash=?1", [hash])?;
    Ok(())
}

/// How many assets are refused, and the latest reason.
pub(crate) fn refused_summary(g: &Graph) -> rusqlite::Result<(u64, Option<String>)> {
    let n: i64 = g
        .conn()
        .query_row("SELECT count(*) FROM sync_refused_assets", [], |r| r.get(0))?;
    let reason = g
        .conn()
        .query_row(
            "SELECT reason FROM sync_refused_assets ORDER BY rowid DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok((n as u64, reason))
}

fn get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM sync_state WHERE key=?1", [key], |r| {
        r.get(0)
    })
    .optional()
}

fn set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO sync_state(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value=?2",
        params![key, value],
    )?;
    Ok(())
}

/// Loads the cursors for `(remote_key, server_id)`. If the graph is now synced with another
/// server/graph, or the server graph was recreated, cursors restart from zero (re-pushing is
/// safe: the server merges with last-writer-wins and ignores what it already has).
pub(crate) fn load(g: &Graph, remote_key: &str, server_id: &str) -> rusqlite::Result<Cursors> {
    let c = g.conn();
    init(c)?;
    let same = get(c, "remote_key")?.as_deref() == Some(remote_key)
        && get(c, "server_id")?.as_deref() == Some(server_id);
    if !same {
        return restart(g, remote_key, server_id, 0);
    }
    read_cursors(c)
}

/// Like [`load`], for an encrypted graph. Differences:
/// - a restart also pushes the ops of other devices known here: the graph may be replacing an
///   unencrypted one whose other writers never come back, and the server cannot fill the gaps.
///   It drops the ops it already has;
/// - it also restarts when the server lost ops that were already pulled (a restored backup).
///   The caller checks [`Cursors::anchor`] too, and calls [`restart_encrypted`] if it is gone.
pub(crate) fn load_encrypted(
    g: &Graph,
    remote_key: &str,
    server_id: &str,
    last_seq: i64,
) -> synapse_core::Result<Cursors> {
    let c = g.conn();
    init(c)?;
    if get(c, "remote_key")?.as_deref() == Some(remote_key)
        && get(c, "server_id")?.as_deref() == Some(server_id)
    {
        let cur = read_cursors(c)?;
        if cur.pull_cursor <= last_seq {
            return Ok(cur);
        }
        tracing::warn!(
            last_seq,
            seen = cur.pull_cursor,
            "the server went back in time: syncing the encrypted graph from the start"
        );
    }
    restart_encrypted(g, remote_key, server_id)
}

pub(crate) fn restart_encrypted(
    g: &Graph,
    remote_key: &str,
    server_id: &str,
) -> synapse_core::Result<Cursors> {
    Ok(restart(g, remote_key, server_id, g.last_seq()?)?)
}

fn restart(
    g: &Graph,
    remote_key: &str,
    server_id: &str,
    seed_until: i64,
) -> rusqlite::Result<Cursors> {
    let tx = g.conn().unchecked_transaction()?;
    let c: &Connection = &tx;
    set(c, "pushed_seq", "0")?;
    set(c, "pull_cursor", "0")?;
    set(c, "seed_until", &seed_until.to_string())?;
    c.execute("DELETE FROM sync_state WHERE key='anchor'", [])?;
    // The whole log is pushed again, refused assets included.
    c.execute("DELETE FROM sync_refused_assets", [])?;
    set(c, "remote_key", remote_key)?;
    set(c, "server_id", server_id)?;
    tx.commit()?;
    Ok(Cursors {
        seed_until,
        remote_key: remote_key.to_string(),
        ..Cursors::default()
    })
}

fn read_cursors(c: &Connection) -> rusqlite::Result<Cursors> {
    let num =
        |k| -> rusqlite::Result<i64> { Ok(get(c, k)?.and_then(|v| v.parse().ok()).unwrap_or(0)) };
    Ok(Cursors {
        pushed_seq: num("pushed_seq")?,
        pull_cursor: num("pull_cursor")?,
        seed_until: num("seed_until")?,
        anchor: get(c, "anchor")?.and_then(|v| {
            let (seq, digest) = v.split_once(' ')?;
            Some(Anchor {
                seq: seq.parse().ok()?,
                digest: digest.to_string(),
            })
        }),
        remote_key: get(c, "remote_key")?.unwrap_or_default(),
    })
}

fn encrypted_marker(graph_id: &str) -> String {
    format!("encrypted:{graph_id}")
}

/// Set while the local graph only syncs encrypted; holds the id of its encrypted graph.
const ENCRYPTED_ONLY: &str = "encrypted_only";

/// Remembers that the local graph only syncs encrypted from now on (until
/// [`allow_unencrypted`]), and for good that this graph id is encrypted, whatever a server or
/// the app's settings say later.
pub(crate) fn mark_encrypted(g: &Graph, graph_id: &str, key_id: &str) -> rusqlite::Result<()> {
    init(g.conn())?;
    for (key, value) in [
        (ENCRYPTED_ONLY, graph_id),
        (&encrypted_marker(graph_id), key_id),
    ] {
        // Called in every cycle: no write if nothing changes.
        if get(g.conn(), key)?.as_deref() != Some(value) {
            set(g.conn(), key, value)?;
        }
    }
    Ok(())
}

/// The id of the encrypted graph that `g` syncs with, if it must not be synced unencrypted.
pub fn encrypted_only(g: &Graph) -> Result<Option<String>> {
    init(g.conn())?;
    Ok(get(g.conn(), ENCRYPTED_ONLY)?)
}

/// Lets `g` be synced unencrypted again, with a graph id that was never encrypted. Only for an
/// explicit decision of the user.
pub fn allow_unencrypted(g: &Graph) -> Result<()> {
    init(g.conn())?;
    g.conn()
        .execute("DELETE FROM sync_state WHERE key=?1", [ENCRYPTED_ONLY])?;
    Ok(())
}

/// Fails if this graph id was ever encrypted on this device.
pub fn check_never_encrypted(g: &Graph, graph_id: &str) -> Result<()> {
    init(g.conn())?;
    if get(g.conn(), &encrypted_marker(graph_id))?.is_some() {
        return Err(Error::Encryption(
            "this graph ID was used for an encrypted graph on this device: not syncing it \
             unencrypted. Use another graph ID"
                .into(),
        ));
    }
    Ok(())
}

/// Fails unless `g` may be synced unencrypted with `graph_id`.
pub fn check_unencrypted(g: &Graph, graph_id: &str) -> Result<()> {
    if encrypted_only(g)?.is_some() {
        return Err(Error::Encryption(
            "this graph is end-to-end encrypted: not syncing it unencrypted".into(),
        ));
    }
    check_never_encrypted(g, graph_id)
}

/// Several processes may sync one graph (two instances of the app). If another one switched it
/// to another remote, `cur` says nothing about the new one and must not be saved.
fn save(g: &Graph, cur: &Cursors, key: &str, seq: i64, anchor: Option<&Anchor>) -> Result<()> {
    let tx = g.conn().unchecked_transaction()?;
    let saved = tx.execute(
        "UPDATE sync_state SET value=?1 WHERE key=?2 AND EXISTS
             (SELECT 1 FROM sync_state WHERE key='remote_key' AND value=?3)",
        params![seq.to_string(), key, cur.remote_key],
    )?;
    if saved == 0 {
        return Err(Error::Protocol(
            "the sync settings of this graph were changed meanwhile".into(),
        ));
    }
    if let Some(a) = anchor {
        set(&tx, "anchor", &format!("{} {}", a.seq, a.digest))?;
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn save_pushed(
    g: &Graph,
    cur: &Cursors,
    seq: i64,
    anchor: Option<&Anchor>,
) -> Result<()> {
    save(g, cur, "pushed_seq", seq, anchor)
}

pub(crate) fn save_pulled(
    g: &Graph,
    cur: &Cursors,
    cursor: i64,
    anchor: Option<&Anchor>,
) -> Result<()> {
    save(g, cur, "pull_cursor", cursor, anchor)
}

/// Number of ops to push after `pushed_seq`: those made here and those up to `seed_until`.
pub(crate) fn pending(g: &Graph, pushed_seq: i64, seed_until: i64) -> rusqlite::Result<u64> {
    let pattern = format!("%-{}", g.actor());
    g.conn()
        .query_row(
            "SELECT count(*) FROM ops WHERE seq > ?1 AND (hlc LIKE ?2 OR seq <= ?3)",
            params![pushed_seq, pattern, seed_until],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n as u64)
}

/// Pending count using the persisted cursor (works before the first successful sync too).
pub(crate) fn pending_now(g: &Graph) -> rusqlite::Result<u64> {
    init(g.conn())?;
    let cur = read_cursors(g.conn())?;
    pending(g, cur.pushed_seq, cur.seed_until)
}
