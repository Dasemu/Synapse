//! Persistent sync cursors (table `sync_state`) and the UI-facing state.

use crate::encryption::GraphKey;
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
    /// Local ops up to this seq are pushed whoever made them, see [`restart`].
    pub seed_until: i64,
    /// The server's log at `pull_cursor`.
    pub pulled: Anchor,
    /// The server's log after the last push, if that is further than `pull_cursor`.
    pub pushed: Option<Anchor>,
    /// Whose cursors these are, see [`save_pushed`].
    remote_key: String,
}

impl Cursors {
    pub(crate) fn remote_key(&self) -> &str {
        &self.remote_key
    }
}

/// Identifies the server's log up to `seq`. If the server says something else later, it went back
/// to an older state, even if its log has grown since.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Anchor {
    pub seq: i64,
    /// The [`chain`](crate::protocol::chain) at `seq`, in hex. With a server that does not send
    /// it (up to v1.1), `hlc:` and the HLC of the op at `seq`. Empty at seq 0.
    pub digest: String,
}

impl Anchor {
    fn parse(value: &str) -> Option<Self> {
        let (seq, digest) = value.split_once(' ')?;
        Some(Self {
            seq: seq.parse().ok()?,
            digest: digest.to_string(),
        })
    }

    fn save(&self, c: &Connection, key: &str) -> rusqlite::Result<()> {
        set(c, key, &format!("{} {}", self.seq, self.digest))
    }
}

/// [`Cursors::pulled`] and [`Cursors::pushed`] in `sync_state`.
const PULLED: &str = "pull_mark";
const PUSHED: &str = "push_mark";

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

/// Loads the cursors for `(remote_key, server_id)`, or starts from zero:
/// - if the graph is now synced with another server/graph, or the server graph was recreated;
/// - if the cursors are from v1.1, which did not notice when a server went back to a backup:
///   there may be a hole behind them.
///
/// The caller checks that the server still has what the cursors stand for, and calls [`restart`]
/// if not.
pub(crate) fn load(g: &Graph, remote_key: &str, server_id: &str) -> synapse_core::Result<Cursors> {
    let c = g.conn();
    init(c)?;
    if get(c, "remote_key")?.as_deref() == Some(remote_key)
        && get(c, "server_id")?.as_deref() == Some(server_id)
        && let Some(cur) = read_cursors(c)?
    {
        return Ok(cur);
    }
    restart(g, remote_key, server_id)
}

/// Starts from zero. Also pushes the ops of other devices known here: the server may lack them
/// (it went back to a backup, or the graph replaces another one) and their authors may never come
/// back. Safe to repeat: the server ignores what it has, and both sides merge with
/// last-writer-wins.
pub(crate) fn restart(
    g: &Graph,
    remote_key: &str,
    server_id: &str,
) -> synapse_core::Result<Cursors> {
    let seed_until = g.last_seq()?;
    let tx = g.conn().unchecked_transaction()?;
    let c: &Connection = &tx;
    set(c, "pushed_seq", "0")?;
    set(c, "pull_cursor", "0")?;
    set(c, "seed_until", &seed_until.to_string())?;
    Anchor::default().save(c, PULLED)?;
    c.execute("DELETE FROM sync_state WHERE key=?1", [PUSHED])?;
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

fn number(c: &Connection, key: &str) -> rusqlite::Result<i64> {
    Ok(get(c, key)?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// `None` if v1.1 was the last to move them.
fn read_cursors(c: &Connection) -> rusqlite::Result<Option<Cursors>> {
    let pull_cursor = number(c, "pull_cursor")?;
    let pulled = get(c, PULLED)?.and_then(|v| Anchor::parse(&v));
    let Some(pulled) = pulled.filter(|a| a.seq == pull_cursor) else {
        return Ok(None);
    };
    Ok(Some(Cursors {
        pushed_seq: number(c, "pushed_seq")?,
        pull_cursor,
        seed_until: number(c, "seed_until")?,
        pulled,
        pushed: get(c, PUSHED)?.and_then(|v| Anchor::parse(&v)),
        remote_key: get(c, "remote_key")?.unwrap_or_default(),
    }))
}

fn encrypted_marker(graph_id: &str) -> String {
    format!("encrypted:{graph_id}")
}

/// Set while the local graph only syncs encrypted; holds the id of its encrypted graph.
const ENCRYPTED_ONLY: &str = "encrypted_only";

/// Binds the local graph to an encrypted one: from now on it only syncs encrypted, and only
/// with that graph and key (until [`allow_unencrypted`] or another call). Also remembers for
/// good that this graph id is encrypted, whatever a server or the app's settings say later.
///
/// Only when the user sets up encryption: any other instance of the app that still has the
/// settings from before must stop, not take the graph back.
pub fn bind_encrypted(g: &Graph, key: &GraphKey) -> Result<()> {
    bind(g, key, true)
}

/// Like [`bind_encrypted`] if the graph is not bound to any encrypted one; otherwise
/// [`check_bound`].
pub(crate) fn bind_if_free(g: &Graph, key: &GraphKey) -> Result<()> {
    bind(g, key, false)?;
    check_bound(g, key)
}

fn bind(g: &Graph, key: &GraphKey, replace: bool) -> Result<()> {
    init(g.conn())?;
    let tx = immediate(g)?;
    if replace || get(&tx, ENCRYPTED_ONLY)?.is_none() {
        set(&tx, ENCRYPTED_ONLY, key.graph_id())?;
        set(&tx, &encrypted_marker(key.graph_id()), key.key_id())?;
    }
    tx.commit()?;
    Ok(())
}

/// A transaction that reads what it is about to change: no other process may write meanwhile.
fn immediate(g: &Graph) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(g.conn(), rusqlite::TransactionBehavior::Immediate)
}

/// Fails unless `g` is bound to this encrypted graph and key.
pub(crate) fn check_bound(g: &Graph, key: &GraphKey) -> Result<()> {
    let id = key.graph_id();
    let problem = match encrypted_only(g)? {
        None => "encryption was turned off for this graph".to_string(),
        Some(other) if other != id => {
            format!("this graph was moved to the encrypted graph \"{other}\"")
        }
        Some(_) if get(g.conn(), &encrypted_marker(id))?.as_deref() != Some(key.key_id()) => {
            format!("the encrypted graph \"{id}\" has a new key")
        }
        Some(_) => return Ok(()),
    };
    Err(Error::Encryption(format!(
        "{problem}, and this is still using the old settings: nothing was sent. Close Synapse \
         and open it again"
    )))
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
fn save(
    g: &Graph,
    cur: &Cursors,
    write: impl FnOnce(&Connection) -> rusqlite::Result<()>,
) -> Result<()> {
    let tx = immediate(g)?;
    if get(&tx, "remote_key")?.as_ref() != Some(&cur.remote_key) {
        return Err(Error::Protocol(
            "the sync settings of this graph were changed meanwhile".into(),
        ));
    }
    write(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Saves `pushed_seq` and `pushed`, together: a push that is not known to be in the log is done
/// again.
pub(crate) fn save_pushed(g: &Graph, cur: &Cursors) -> Result<()> {
    save(g, cur, |c| {
        if let Some(a) = &cur.pushed {
            a.save(c, PUSHED)?;
        }
        set(c, "pushed_seq", &cur.pushed_seq.to_string())
    })
}

/// Saves `pull_cursor`, `pulled` and `pushed`.
pub(crate) fn save_pulled(g: &Graph, cur: &Cursors) -> Result<()> {
    save(g, cur, |c| {
        cur.pulled.save(c, PULLED)?;
        if cur.pushed.is_none() {
            c.execute("DELETE FROM sync_state WHERE key=?1", [PUSHED])?;
        }
        set(c, "pull_cursor", &cur.pull_cursor.to_string())
    })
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
pub(crate) fn pending_now(g: &Graph, read_only: bool) -> rusqlite::Result<u64> {
    let c = g.conn();
    init(c)?;
    // What others made is not waiting for this device if it may not send anything.
    let seed_until = if read_only {
        0
    } else {
        number(c, "seed_until")?
    };
    pending(g, number(c, "pushed_seq")?, seed_until)
}
