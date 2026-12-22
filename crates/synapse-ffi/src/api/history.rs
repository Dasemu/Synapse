//! Automatic snapshots, page versions, restore and push (`synapse-history`).
//!
//! Snapshots read the graph through their own SQLite connection, inside one read
//! transaction: the graph mutex is never held while exporting, so typing is not blocked.
//! Only restores take it, to write. Queries and pushes open the repository themselves and do
//! not wait for a running snapshot.

use super::graph::SynapseGraph;
use anyhow::{Result, anyhow, bail};
use flutter_rust_bridge::frb;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use synapse_core::Graph;
use synapse_history::{History, HistoryOptions, PushAuth, SnapshotInfo, SnapshotPolicy};

/// One snapshot of the whole graph.
pub struct HistorySnapshot {
    pub id: String,
    /// Seconds since the epoch.
    pub time: i64,
    /// What changed, e.g. `2 pages edited: A, B`.
    pub summary: String,
}

impl From<SnapshotInfo> for HistorySnapshot {
    fn from(s: SnapshotInfo) -> Self {
        Self {
            id: s.id,
            time: s.time,
            summary: s.summary,
        }
    }
}

/// A snapshot that changed a page.
pub struct HistoryPageVersion {
    pub snapshot: HistorySnapshot,
    /// False when the snapshot records the page's removal.
    pub exists: bool,
}

pub struct HistoryRestore {
    pub restored: u32,
    pub removed: u32,
}

pub struct HistoryPush {
    pub objects: u32,
    /// False when the remote already had the newest snapshot.
    pub updated: bool,
}

/// What snapshots and restores share; holding it serialises them.
struct Writer {
    /// The connection snapshots export from.
    reader: Graph,
    /// See [`History::observed`]. The `History` itself is not `Send`, so each call opens one.
    observed: Option<(i64, i64)>,
}

/// The history of one graph (`<graph>/history/`).
#[frb(opaque)]
pub struct HistoryService {
    graph: Arc<Mutex<Graph>>,
    dir: PathBuf,
    writer: Mutex<Writer>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Runs `f` over one consistent view of the graph: writes committed meanwhile by other
/// connections are not seen (and not blocked).
fn consistent<T>(reader: &Graph, f: impl FnOnce() -> synapse_history::Result<T>) -> Result<T> {
    let mut out = None;
    reader.transaction(|_| {
        out = Some(f());
        Ok(())
    })?;
    Ok(out.ok_or_else(|| anyhow!("snapshot did not run"))??)
}

impl HistoryService {
    pub fn open(graph: &SynapseGraph) -> Result<HistoryService> {
        let graph = graph.shared();
        let dir = graph
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .dir()
            .to_path_buf();
        // Creates the repository, so a broken one is reported right away.
        History::open(&dir, HistoryOptions::default())?;
        let writer = Writer {
            reader: Graph::open(&dir)?,
            observed: None,
        };
        Ok(HistoryService {
            graph,
            dir,
            writer: Mutex::new(writer),
        })
    }

    fn writer(&self) -> MutexGuard<'_, Writer> {
        self.writer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn history(&self) -> Result<History> {
        Ok(History::open(&self.dir, HistoryOptions::default())?)
    }

    /// Takes a snapshot now; `None` when nothing changed.
    pub fn snapshot(&self) -> Result<Option<HistorySnapshot>> {
        let w = self.writer();
        let mut history = self.history()?;
        let done = consistent(&w.reader, || history.snapshot(&w.reader, now_ms()))?;
        Ok(done.map(Into::into))
    }

    /// Snapshots if the policy says so. To be called periodically; `idle_secs` of 0 disables
    /// the snapshot-when-quiet rule.
    pub fn maybe_snapshot(
        &self,
        min_secs: u32,
        max_secs: u32,
        idle_secs: u32,
    ) -> Result<Option<HistorySnapshot>> {
        let secs = |s: u32| Duration::from_secs(u64::from(s));
        let policy = SnapshotPolicy {
            min_interval: secs(min_secs),
            max_interval: secs(max_secs),
            on_idle: (idle_secs > 0).then(|| secs(idle_secs)),
        };
        let w = &mut *self.writer();
        let mut history = History::open(
            &self.dir,
            HistoryOptions {
                policy,
                ..Default::default()
            },
        )?;
        history.set_observed(w.observed);
        let done = consistent(&w.reader, || history.maybe_snapshot(&w.reader, now_ms()));
        w.observed = history.observed();
        Ok(done?.map(Into::into))
    }

    /// Snapshots, newest first.
    pub fn snapshots(&self, limit: u32) -> Result<Vec<HistorySnapshot>> {
        let list = self.history()?.snapshots(limit as usize)?;
        Ok(list.into_iter().map(Into::into).collect())
    }

    /// Snapshots that changed a page (journals are titled `YYYY-MM-DD`), newest first.
    pub fn page_history(&self, title: String) -> Result<Vec<HistoryPageVersion>> {
        let list = self.history()?.page_history(&title)?;
        Ok(list
            .into_iter()
            .map(|v| HistoryPageVersion {
                snapshot: v.snapshot.into(),
                exists: v.exists,
            })
            .collect())
    }

    /// The page's Markdown at a snapshot, `None` if it did not exist then.
    pub fn page_at(&self, rev: String, title: String) -> Result<Option<String>> {
        Ok(self.history()?.page_at(&rev, &title)?)
    }

    /// Unified diff of what a snapshot changed in a page.
    pub fn diff_page(&self, title: String, rev: String) -> Result<String> {
        Ok(self.history()?.diff_version(&title, &rev)?)
    }

    /// Puts one page back as it was at `rev`. The current state is snapshotted first.
    pub fn restore_page(&self, title: String, rev: String) -> Result<HistoryRestore> {
        self.restore(|history, graph| history.restore_page(graph, &title, &rev, now_ms()))
    }

    /// Puts every page back as it was at `rev`. The current state is snapshotted first.
    pub fn restore_graph(&self, rev: String) -> Result<HistoryRestore> {
        self.restore(|history, graph| history.restore_graph(graph, &rev, now_ms()))
    }

    fn restore(
        &self,
        f: impl FnOnce(&mut History, &Graph) -> synapse_history::Result<synapse_history::RestoreReport>,
    ) -> Result<HistoryRestore> {
        let w = self.writer();
        let mut history = self.history()?;
        // Export without the graph lock; the safety snapshot taken by the restore itself then
        // only has to pick up what was written since.
        consistent(&w.reader, || history.snapshot(&w.reader, now_ms()))?;
        let graph = self.graph.lock().unwrap_or_else(|e| e.into_inner());
        // Reverted by restoring the safety snapshot, not with Ctrl+Z.
        let report = graph.without_undo(|g| f(&mut history, g))?;
        Ok(HistoryRestore {
            restored: report.restored as u32,
            removed: report.removed as u32,
        })
    }

    /// Pushes the snapshots to an `http(s)` Git remote. The token is used for this request
    /// only. Fails if the remote has commits this history does not.
    pub fn push(
        &self,
        url: String,
        branch: String,
        username: String,
        token: Option<String>,
    ) -> Result<HistoryPush> {
        let url = url.trim();
        let authority = url.split("://").nth(1).and_then(|r| r.split('/').next());
        if authority.is_some_and(|a| a.contains('@')) {
            bail!("put the user and token in their own fields, not in the URL");
        }
        let branch = branch.trim();
        if branch.is_empty() || branch.chars().any(|c| c.is_whitespace() || c.is_control()) {
            bail!("invalid branch name");
        }
        let user = username.trim();
        let auth = token.filter(|t| !t.is_empty()).map(|secret| PushAuth {
            username: if user.is_empty() { "git" } else { user }.to_string(),
            secret,
        });
        let report = self.history()?.push(url, branch, auth.as_ref(), false)?;
        Ok(HistoryPush {
            objects: report.objects as u32,
            updated: report.updated,
        })
    }
}
