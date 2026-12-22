//! Server-side graphs: one `synapse_core::Graph` per `SYNAPSE_DATA_DIR/<graph_id>/`.

use crate::blobs::Uploads;
use crate::error::{ApiError, ApiResult};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use synapse_core::Graph;
use synapse_core::blob::BlobStore;
use synapse_sync::protocol::is_valid_graph_id;
use tokio::sync::{Mutex as AsyncMutex, watch};

pub struct GraphHandle {
    pub dir: PathBuf,
    pub server_id: String,
    pub blobs: BlobStore,
    graph: Mutex<Graph>,
    /// Latest op seq; subscribers (SSE) are woken when it changes.
    pub seq: watch::Sender<i64>,
    /// Uploads in flight and disk usage. Held while a blob or partial upload is created,
    /// renewed or deleted, so the garbage collector cannot race with a client.
    pub uploads: Mutex<Uploads>,
}

impl GraphHandle {
    /// Runs `f` on the blocking pool with the graph locked (the core `Graph` is `!Sync` and
    /// SQLite is synchronous).
    pub async fn run<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Graph) -> synapse_core::Result<T> + Send + 'static,
    ) -> ApiResult<T> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || f(&me.lock()))
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::from)
    }

    /// The graph, locked. Only from blocking code (see [`GraphHandle::run`]).
    pub fn lock(&self) -> MutexGuard<'_, Graph> {
        self.graph.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn publish_seq(&self, seq: i64) {
        self.seq.send_if_modified(|cur| {
            if seq > *cur {
                *cur = seq;
                true
            } else {
                false
            }
        });
    }
}

pub struct Graphs {
    root: PathBuf,
    map: AsyncMutex<HashMap<String, Arc<GraphHandle>>>,
}

impl Graphs {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            map: AsyncMutex::new(HashMap::new()),
        }
    }

    /// Returns an existing graph (`None` if it was never created).
    pub async fn get(&self, id: &str) -> ApiResult<Option<Arc<GraphHandle>>> {
        self.open(id, false).await
    }

    /// Creates the graph unless it exists.
    pub async fn create(&self, id: &str) -> ApiResult<()> {
        self.open(id, true).await.map(|_| ())
    }

    /// Ids of every graph on disk.
    pub fn ids(&self) -> std::io::Result<Vec<String>> {
        let mut ids = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            if let Ok(id) = entry.file_name().into_string()
                && is_valid_graph_id(&id)
                && entry.path().join("synapse.db").is_file()
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    async fn open(&self, id: &str, create: bool) -> ApiResult<Option<Arc<GraphHandle>>> {
        if !is_valid_graph_id(id) {
            return Err(ApiError::bad_request("invalid graph id"));
        }
        let mut map = self.map.lock().await;
        if let Some(h) = map.get(id) {
            return Ok(Some(h.clone()));
        }
        let dir = self.root.join(id);
        if !create && !dir.join("synapse.db").exists() {
            return Ok(None);
        }
        let handle = tokio::task::spawn_blocking(move || -> synapse_core::Result<GraphHandle> {
            let graph = Graph::open(&dir)?;
            let seq = graph.last_seq()?;
            Ok(GraphHandle {
                server_id: graph.actor().to_string(),
                blobs: graph.blobs().clone(),
                dir,
                graph: Mutex::new(graph),
                seq: watch::channel(seq).0,
                uploads: Mutex::new(Uploads::default()),
            })
        })
        .await
        .map_err(ApiError::internal)??;
        let handle = Arc::new(handle);
        map.insert(id.to_string(), handle.clone());
        Ok(Some(handle))
    }
}
