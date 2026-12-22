//! Server-side graphs: one `synapse_core::Graph`, or one encrypted log, per
//! `SYNAPSE_DATA_DIR/<graph_id>/`.

use crate::blobs::Uploads;
use crate::error::{ApiError, ApiResult};
use crate::sealed::{self, SealedLog};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use synapse_core::Graph;
use synapse_core::blob::BlobStore;
use synapse_sync::Keyset;
use synapse_sync::protocol::{CHAIN_START, Chain, chain, chain_hex, is_valid_graph_id};
use tokio::sync::{Mutex as AsyncMutex, watch};

const PLAIN_FILE: &str = "synapse.db";

pub struct GraphHandle {
    pub dir: PathBuf,
    pub server_id: String,
    pub blobs: BlobStore,
    store: Store,
    /// Latest op seq; subscribers (SSE) are woken when it changes.
    pub seq: watch::Sender<i64>,
    /// Uploads in flight and disk usage. Held while a blob or partial upload is created,
    /// renewed or deleted, so the garbage collector cannot race with a client.
    pub uploads: Mutex<Uploads>,
}

enum Store {
    Plain(Box<Mutex<Graph>>, Mutex<ChainIndex>),
    /// End-to-end encrypted: only the endpoints of [`crate::sealed`] and the blobs work.
    Sealed(Mutex<SealedLog>),
}

/// Answer (`409`) of everything that needs to read the notes.
pub const ENCRYPTED: &str = "this graph is end-to-end encrypted: the server cannot read it. Join it \
                         with its passphrase from an up-to-date app";
const NOT_ENCRYPTED: &str = "the graph on the server is not encrypted";

impl GraphHandle {
    pub fn is_encrypted(&self) -> bool {
        matches!(self.store, Store::Sealed(_))
    }

    /// Runs `f` on the blocking pool with the graph locked (the core `Graph` is `!Sync` and
    /// SQLite is synchronous).
    pub async fn run<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Graph) -> synapse_core::Result<T> + Send + 'static,
    ) -> ApiResult<T> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || f(&*me.lock()?))
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::from)
    }

    /// Like [`GraphHandle::run`], for an encrypted graph.
    pub async fn run_sealed<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&mut SealedLog) -> synapse_core::Result<T> + Send + 'static,
    ) -> ApiResult<T> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || match &me.store {
            Store::Sealed(log) => f(&mut log.lock().unwrap_or_else(PoisonError::into_inner)),
            Store::Plain(..) => Err(synapse_core::Error::Conflict(NOT_ENCRYPTED.into())),
        })
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::from)
    }

    /// The graph, locked; an error if it is encrypted. Only from blocking code (see
    /// [`GraphHandle::run`]).
    pub fn lock(&self) -> synapse_core::Result<MutexGuard<'_, Graph>> {
        match &self.store {
            Store::Plain(g, _) => Ok(g.lock().unwrap_or_else(PoisonError::into_inner)),
            Store::Sealed(_) => Err(synapse_core::Error::Conflict(ENCRYPTED.into())),
        }
    }

    /// The chain at the last op of `g`, the graph of this handle, up to `seq`, in hex.
    pub fn chain_at(&self, g: &Graph, seq: i64) -> synapse_core::Result<Option<String>> {
        match &self.store {
            Store::Plain(_, index) => {
                let mut index = index.lock().unwrap_or_else(PoisonError::into_inner);
                Ok(Some(chain_hex(&index.at(g, seq)?)))
            }
            Store::Sealed(_) => Ok(None),
        }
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

/// The [`Chain`] of a plaintext graph. Not in its database, which is that of any other graph:
/// it is worked out from the log, which only grows, keeping some values in memory.
#[derive(Default)]
struct ChainIndex {
    /// Seq and value of every [`CHAIN_STEP`]th op so far.
    known: Vec<(i64, Chain)>,
}

const CHAIN_STEP: usize = 1000;

impl ChainIndex {
    fn at(&mut self, g: &Graph, seq: i64) -> synapse_core::Result<Chain> {
        let n = self.known.partition_point(|(s, _)| *s <= seq);
        let (start, mut link) = match n.checked_sub(1) {
            Some(i) => self.known[i],
            None => (0, CHAIN_START),
        };
        let mut st = g
            .conn()
            .prepare_cached("SELECT seq, hlc FROM ops WHERE seq > ?1 AND seq <= ?2 ORDER BY seq")?;
        let mut rows = st.query([start, seq])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            link = chain(&link, &row.get::<_, String>(1)?, &[]);
            count += 1;
            // Only past the last one: what follows an earlier one is less than a step away.
            if count % CHAIN_STEP == 0 {
                self.known.push((row.get(0)?, link));
            }
        }
        Ok(link)
    }
}

/// What to do if the graph does not exist.
enum Missing {
    Leave,
    Create,
    CreateEncrypted(Keyset),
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
        self.open(id, Missing::Leave).await
    }

    /// Creates the graph unless it exists (encrypted or not).
    pub async fn create(&self, id: &str) -> ApiResult<()> {
        self.open(id, Missing::Create).await.map(|_| ())
    }

    /// Creates an encrypted graph unless the id is taken (encrypted or not).
    pub async fn create_encrypted(&self, id: &str, keyset: Keyset) -> ApiResult<()> {
        self.open(id, Missing::CreateEncrypted(keyset))
            .await
            .map(|_| ())
    }

    /// Ids of every graph on disk.
    pub fn ids(&self) -> std::io::Result<Vec<String>> {
        let mut ids = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let entry = entry?;
            if let Ok(id) = entry.file_name().into_string()
                && is_valid_graph_id(&id)
                && [PLAIN_FILE, sealed::FILE]
                    .iter()
                    .any(|f| entry.path().join(f).is_file())
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    async fn open(&self, id: &str, missing: Missing) -> ApiResult<Option<Arc<GraphHandle>>> {
        if !is_valid_graph_id(id) {
            return Err(ApiError::bad_request("invalid graph id"));
        }
        let mut map = self.map.lock().await;
        if let Some(h) = map.get(id) {
            return Ok(Some(h.clone()));
        }
        let dir = self.root.join(id);
        // An encrypted graph is never opened, let alone created, as a plaintext one.
        let sealed = {
            let dir = dir.clone();
            let plain = dir.join(PLAIN_FILE).exists();
            let keyset = match &missing {
                Missing::CreateEncrypted(keyset) if !plain => Some(keyset.clone()),
                _ => None,
            };
            tokio::task::spawn_blocking(move || {
                let log = SealedLog::open(&dir, keyset.as_ref())?;
                if plain && log.is_some() {
                    return Err(synapse_core::Error::Conflict(
                        "the graph directory has both encrypted and unencrypted data".into(),
                    ));
                }
                Ok(log)
            })
            .await
            .map_err(ApiError::internal)??
        };
        if sealed.is_none() && !dir.join(PLAIN_FILE).exists() && !matches!(missing, Missing::Create)
        {
            return Ok(None);
        }
        let handle = tokio::task::spawn_blocking(move || -> synapse_core::Result<GraphHandle> {
            let (server_id, seq, store) = match sealed {
                Some(log) => (
                    log.server_id()?,
                    log.last_seq()?,
                    Store::Sealed(Mutex::new(log)),
                ),
                None => {
                    let graph = Graph::open(&dir)?;
                    (
                        graph.actor().to_string(),
                        graph.last_seq()?,
                        Store::Plain(Box::new(Mutex::new(graph)), Mutex::default()),
                    )
                }
            };
            Ok(GraphHandle {
                server_id,
                blobs: BlobStore::open(dir.join("blobs"))?,
                dir,
                store,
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
