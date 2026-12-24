//! Replication with a self-hosted server: a [`SyncService`] runs a `synapse-sync` client over
//! the shared graph on its own tokio runtime (see `docs/sync.md`).
//!
//! Graphs can be end-to-end encrypted. The passphrase and the key only pass through here: the
//! app keeps the key in the OS keystore.
//!
//! The graph lock is only taken by the client for short database steps. The token is kept in
//! memory only: never logged, never written to the graph.

use super::graph::SynapseGraph;
use anyhow::{Context, Result, anyhow, bail};
use flutter_rust_bridge::frb;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use synapse_core::Graph;
use synapse_sync::protocol::UpdateState;
use synapse_sync::{
    AdminReply, GraphKey, Remote, RemoteConfig, ServerAdmin, SyncClient, SyncConfig, SyncHandle,
    SyncStatus,
};
use tokio::runtime::{Builder, Runtime};

/// What the client is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncPhase {
    /// Not connected.
    Off,
    Idle,
    Syncing,
    /// Server unreachable; local edits are kept and pushed once it is back.
    Offline,
    /// The server answered but something failed. See [`SyncSnapshot::message`].
    Error,
}

/// What the UI shows about sync.
#[derive(Debug, Clone)]
pub struct SyncSnapshot {
    pub phase: SyncPhase,
    /// The error or, after a successful cycle, why some files were refused.
    pub message: Option<String>,
    /// Local ops not yet pushed.
    pub pending_ops: u32,
    /// Wall-clock millis of the last fully successful cycle.
    pub last_sync_ms: Option<i64>,
    /// Ops refused by the server or that can never apply (this connection).
    pub quarantined_ops: u32,
    /// Local assets whose file is missing, so they were not uploaded.
    pub skipped_assets: u32,
    /// Files that could not be downloaded in the last cycle.
    pub failed_blobs: u32,
    /// Files the server does not accept (size limit, quota); offered again from time to time.
    pub refused_assets: u32,
    /// The token may only read: local edits stay pending.
    pub read_only: bool,
    /// Grows whenever remote ops or files arrived: the UI must reload.
    pub remote_changes: u32,
}

/// Result of [`SyncService::test`].
#[derive(Debug, Clone, Copy)]
pub struct SyncProbe {
    /// The graph is already on the server (otherwise the first sync creates it).
    pub graph_exists: bool,
    pub read_only: bool,
    /// The graph is end-to-end encrypted: it can only be joined with its passphrase.
    pub encrypted: bool,
}

/// How the server's self-update goes, or why it cannot be asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerUpdatePhase {
    /// Nothing has run since the server started.
    Idle,
    Running,
    UpToDate,
    /// Installed: the server is about to restart.
    Succeeded,
    Failed,
    /// The server has no update token configured.
    Disabled,
    /// Wrong update token.
    Unauthorized,
    RateLimited,
    /// No answer: normal while the server restarts.
    Unreachable,
}

/// Answer of [`SyncService::start_update`] and [`SyncService::update_status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerUpdate {
    pub phase: ServerUpdatePhase,
    /// End of the output of the update script.
    pub log_tail: String,
}

/// One connection. Field order matters: the loop stops before the runtime, and dropping the
/// runtime waits for the database step in progress, so a later connection never races it.
struct Connection {
    handle: SyncHandle,
    runtime: Runtime,
}

/// Sync of one open graph. Opaque to Dart.
pub struct SyncService {
    graph: Arc<Mutex<Graph>>,
    connection: Mutex<Option<Connection>>,
}

impl SyncService {
    #[frb(sync)]
    pub fn open(graph: &SynapseGraph) -> SyncService {
        SyncService {
            graph: graph.shared(),
            connection: Mutex::new(None),
        }
    }

    fn connection(&self) -> MutexGuard<'_, Option<Connection>> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts syncing in the background, replacing any previous connection. Does not wait for
    /// the server: watch [`SyncService::status`]. Unencrypted: refused if the graph only syncs
    /// encrypted ([`SyncService::encrypted_graph`]), unless `allow_unencrypted` says that the
    /// user decided to go back, and always refused for a graph id that was encrypted.
    pub fn connect(
        &self,
        url: String,
        graph_id: String,
        token: String,
        allow_unencrypted: bool,
    ) -> Result<()> {
        let cfg = SyncConfig::new(remote_config(&url, &graph_id, token)?);
        // Checks the rest of the settings before any change.
        Remote::new(cfg.remote.clone())?;
        if allow_unencrypted {
            synapse_sync::check_never_encrypted(&self.graph(), &cfg.remote.graph_id)?;
            self.disconnect();
            synapse_sync::allow_unencrypted(&self.graph())?;
        } else {
            synapse_sync::check_unencrypted(&self.graph(), &cfg.remote.graph_id)?;
        }
        self.start(cfg)
    }

    /// The id of the encrypted graph this one syncs with, if it must not be synced
    /// unencrypted. Kept in the graph itself, so it does not depend on the app's settings.
    #[frb(sync)]
    pub fn encrypted_graph(&self) -> Result<Option<String>> {
        Ok(synapse_sync::encrypted_only(&self.graph())?)
    }

    fn graph(&self) -> MutexGuard<'_, Graph> {
        self.graph.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Like [`SyncService::connect`], for an encrypted graph. Never sends or accepts anything
    /// unencrypted, and from now on the graph cannot be synced unencrypted by mistake, whatever
    /// happens next. `key` comes from [`SyncService::create_encrypted`] or
    /// [`SyncService::unlock`]. `setup` says that the user has just done one of these: only then
    /// can a graph that syncs with another encrypted one, or with another key, move to this one.
    /// Without it, the settings are taken to be out of date, and refused.
    pub fn connect_encrypted(
        &self,
        url: String,
        graph_id: String,
        token: String,
        key: String,
        setup: bool,
    ) -> Result<()> {
        let mut cfg = SyncConfig::new(remote_config(&url, &graph_id, token)?);
        let key = parse_key(&cfg.remote.graph_id, &key)?;
        if setup {
            // Checks the rest of the settings before any change.
            Remote::new(cfg.remote.clone())?;
            self.disconnect();
            synapse_sync::bind_encrypted(&self.graph(), &key)?;
        }
        cfg.encryption = Some(key);
        self.start(cfg)
    }

    fn start(&self, cfg: SyncConfig) -> Result<()> {
        self.disconnect();
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("synapse-sync")
            .enable_all()
            .build()
            .context("starting the sync runtime")?;
        let client = SyncClient::new(self.graph.clone(), cfg)?;
        let handle = {
            let _guard = runtime.enter();
            client.start()
        };
        *self.connection() = Some(Connection { handle, runtime });
        Ok(())
    }

    /// Stops syncing. Local edits stay pending and are pushed on the next connection.
    pub fn disconnect(&self) {
        let old = self.connection().take();
        // Dropped outside the lock: shutting the runtime down may take a moment.
        drop(old);
    }

    /// Checks the server and the token without creating or changing anything.
    pub fn test(&self, url: String, graph_id: String, token: String) -> Result<SyncProbe> {
        let remote = Remote::new(remote_config(&url, &graph_id, token)?)?;
        run(async {
            let info = match remote.info().await {
                // The answer for an encrypted graph.
                Err(synapse_sync::Error::Status { status: 409, .. }) => {
                    let info = remote.encrypted_info().await?;
                    return Ok(SyncProbe {
                        graph_exists: info.is_some(),
                        read_only: info.is_some_and(|i| i.read_only),
                        encrypted: true,
                    });
                }
                other => other?,
            };
            Ok(SyncProbe {
                graph_exists: info.is_some(),
                read_only: info.is_some_and(|i| i.read_only),
                encrypted: false,
            })
        })
    }

    /// The version the server runs.
    pub fn server_version(&self, url: String) -> Result<String> {
        let admin = server_admin(&url)?;
        run(admin.version())
    }

    /// Asks the server to update itself (`docs/server.md`, "Authenticated update endpoint").
    /// `token` is the server's update token, not a sync token.
    pub fn start_update(&self, url: String, token: String) -> Result<ServerUpdate> {
        let admin = server_admin(&url)?;
        Ok(server_update(run(admin.start(&token))?))
    }

    pub fn update_status(&self, url: String, token: String) -> Result<ServerUpdate> {
        let admin = server_admin(&url)?;
        Ok(server_update(run(admin.status(&token))?))
    }

    /// Creates an end-to-end encrypted graph on the server and returns its key, which must be
    /// stored before connecting. If the graph exists and `passphrase` opens it, returns its key.
    pub fn create_encrypted(
        &self,
        url: String,
        graph_id: String,
        token: String,
        passphrase: String,
    ) -> Result<String> {
        let remote = Remote::new(remote_config(&url, &graph_id, token)?)?;
        let made = run(synapse_sync::create_encrypted_graph(&remote, &passphrase))?;
        Ok(made.key.to_recovery_key().to_string())
    }

    /// The key of an existing encrypted graph, opened with its passphrase or recovery key.
    pub fn unlock(
        &self,
        url: String,
        graph_id: String,
        token: String,
        passphrase: String,
    ) -> Result<String> {
        let remote = Remote::new(remote_config(&url, &graph_id, token)?)?;
        let key = run(synapse_sync::unlock_graph(&remote, &passphrase))?;
        Ok(key.to_recovery_key().to_string())
    }

    /// Changes the passphrase of an encrypted graph. The key stays the same, so nothing is
    /// uploaded again and the other devices go on. Also creates the graph again if the server
    /// lost it.
    pub fn set_passphrase(
        &self,
        url: String,
        graph_id: String,
        token: String,
        key: String,
        passphrase: String,
    ) -> Result<()> {
        let remote = Remote::new(remote_config(&url, &graph_id, token)?)?;
        let key = parse_key(&remote.config().graph_id, &key)?;
        run(synapse_sync::set_passphrase(&remote, &key, &passphrase))
    }

    /// Asks for a sync soon (call after local edits). Ignored while backing off from a failure.
    #[frb(sync)]
    pub fn trigger(&self) {
        if let Some(c) = self.connection().as_ref() {
            c.handle.trigger();
        }
    }

    /// Runs a full cycle right away and waits for it, also while backing off from a failure.
    pub fn sync_now(&self) -> Result<()> {
        let (done, result) = mpsc::channel();
        match self.connection().as_ref() {
            Some(c) => {
                let client = c.handle.client().clone();
                c.runtime.spawn(async move {
                    let _ = done.send(client.sync_once().await);
                });
            }
            None => bail!("sync is not connected"),
        }
        // The sender is dropped without a value if the connection is closed meanwhile.
        result
            .recv()
            .map_err(|_| anyhow!("sync was stopped"))?
            .map_err(Into::into)
    }

    #[frb(sync)]
    pub fn status(&self) -> SyncSnapshot {
        let state = self
            .connection()
            .as_ref()
            .map(|c| c.handle.client().state());
        let count = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
        match state {
            None => SyncSnapshot {
                phase: SyncPhase::Off,
                message: None,
                pending_ops: 0,
                last_sync_ms: None,
                quarantined_ops: 0,
                skipped_assets: 0,
                failed_blobs: 0,
                refused_assets: 0,
                read_only: false,
                remote_changes: 0,
            },
            Some(s) => SyncSnapshot {
                phase: match s.status {
                    SyncStatus::Idle => SyncPhase::Idle,
                    SyncStatus::Syncing => SyncPhase::Syncing,
                    SyncStatus::Offline => SyncPhase::Offline,
                    SyncStatus::Error => SyncPhase::Error,
                },
                message: s.message,
                pending_ops: count(s.pending_ops),
                last_sync_ms: s.last_sync_ms,
                quarantined_ops: count(s.quarantined_ops),
                skipped_assets: count(s.skipped_assets),
                failed_blobs: count(s.failed_blobs),
                refused_assets: count(s.refused_assets),
                read_only: s.read_only,
                remote_changes: count(s.remote_changes),
            },
        }
    }
}

/// Runs a short exchange with the server and waits for it.
fn run<T>(work: impl Future<Output = synapse_sync::Result<T>>) -> Result<T> {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .context("starting the sync runtime")?;
    Ok(runtime.block_on(work)?)
}

fn parse_key(graph_id: &str, key: &str) -> Result<GraphKey> {
    GraphKey::from_recovery_key(graph_id, key).ok_or_else(|| {
        anyhow!("the encryption key saved on this device is damaged: join the graph again")
    })
}

fn server_admin(url: &str) -> Result<ServerAdmin> {
    Ok(ServerAdmin::new(checked_url(url)?)?)
}

fn server_update(reply: AdminReply) -> ServerUpdate {
    let phase = match &reply {
        AdminReply::Status(s) => match s.state {
            UpdateState::Idle => ServerUpdatePhase::Idle,
            UpdateState::Running => ServerUpdatePhase::Running,
            UpdateState::UpToDate => ServerUpdatePhase::UpToDate,
            UpdateState::Succeeded => ServerUpdatePhase::Succeeded,
            UpdateState::Failed => ServerUpdatePhase::Failed,
        },
        AdminReply::Disabled => ServerUpdatePhase::Disabled,
        AdminReply::Unauthorized => ServerUpdatePhase::Unauthorized,
        AdminReply::RateLimited => ServerUpdatePhase::RateLimited,
        AdminReply::Unreachable => ServerUpdatePhase::Unreachable,
    };
    ServerUpdate {
        phase,
        log_tail: match reply {
            AdminReply::Status(s) => s.log_tail,
            _ => String::new(),
        },
    }
}

fn checked_url(url: &str) -> Result<&str> {
    let url = url.trim();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!("the server URL must start with https:// or http://");
    }
    Ok(url)
}

fn remote_config(url: &str, graph_id: &str, token: String) -> Result<RemoteConfig> {
    let url = checked_url(url)?;
    if token.is_empty() {
        bail!("the token is empty");
    }
    Ok(RemoteConfig::new(url, graph_id.trim(), token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_settings_and_reports_off() {
        let dir = tempfile::tempdir().unwrap();
        let graph = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
        let sync = SyncService::open(&graph);
        assert_eq!(sync.status().phase, SyncPhase::Off);
        assert!(sync.sync_now().is_err());
        for (url, id, token) in [
            ("notes.example.com", "g", "t"),
            ("https://notes.example.com", "no spaces", "t"),
            ("https://notes.example.com", "g", ""),
        ] {
            assert!(
                sync.connect(url.into(), id.into(), token.into(), false)
                    .is_err(),
                "{url} {id}"
            );
        }
        assert_eq!(sync.status().phase, SyncPhase::Off);
    }

    #[test]
    fn only_a_setup_moves_an_encrypted_graph() {
        let dir = tempfile::tempdir().unwrap();
        let graph = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
        let sync = SyncService::open(&graph);
        let key = |id: &str| {
            GraphKey::generate(id)
                .unwrap()
                .to_recovery_key()
                .to_string()
        };
        let (n1, n2) = (key("n1"), key("n2"));
        let connect = |id: &str, key: &str, setup| {
            let url = "http://127.0.0.1:1".to_string();
            sync.connect_encrypted(url, id.into(), "t".into(), key.into(), setup)
        };
        connect("n1", &n1, true).unwrap();
        connect("n2", &n2, true).unwrap();
        for (id, key) in [("n1", &n1), ("n2", &key("n2"))] {
            assert!(connect(id, key, false).is_err());
            assert_eq!(sync.encrypted_graph().unwrap().as_deref(), Some("n2"));
        }
        connect("n2", &n2, false).unwrap();
    }

    #[test]
    fn unreachable_server_keeps_edits_pending() {
        let dir = tempfile::tempdir().unwrap();
        let graph = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
        graph.open_page("Offline".into()).unwrap();
        let sync = SyncService::open(&graph);
        // Port 1 has no listener.
        let url = "http://127.0.0.1:1".to_string();
        assert!(sync.test(url.clone(), "g".into(), "t".into()).is_err());
        sync.connect(url, "g".into(), "t".into(), false).unwrap();
        assert!(sync.sync_now().is_err());
        // The background loop may be running its own attempt.
        let start = std::time::Instant::now();
        while sync.status().phase != SyncPhase::Offline {
            assert!(start.elapsed().as_secs() < 10, "{:?}", sync.status());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(sync.status().pending_ops > 0);
        sync.disconnect();
        assert_eq!(sync.status().phase, SyncPhase::Off);
    }
}
