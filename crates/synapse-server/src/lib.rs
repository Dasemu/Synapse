//! Synapse sync server. See `docs/sync.md` (protocol) and `docs/server.md` (deployment).

mod admin;
mod api;
mod auth;
mod blobs;
pub mod config;
mod error;
mod gc;
mod graphs;
mod mcp;
mod sealed;
pub mod tokens;

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, head, post, put};
use axum::{Json, Router, middleware};
use std::net::SocketAddr;
use std::sync::Arc;
use synapse_sync::protocol::Health;
use tokio::net::TcpListener;
use tokio::sync::{Notify, watch};
use tower_http::trace::TraceLayer;

pub use config::Config;
pub use gc::Collected;

#[derive(Clone)]
pub struct AppState {
    pub(crate) graphs: Arc<graphs::Graphs>,
    pub(crate) auth: Arc<auth::Authenticator>,
    pub(crate) update_token: Option<blake3::Hash>,
    pub(crate) update_script: Arc<std::path::PathBuf>,
    pub(crate) data_dir: Arc<std::path::PathBuf>,
    pub(crate) updater: Arc<admin::Updater>,
    pub(crate) shutdown: Arc<Notify>,
    /// Becomes true when the server is shutting down: ends the open event streams.
    pub(crate) closing: Arc<watch::Sender<bool>>,
    pub(crate) max_clock_skew: std::time::Duration,
    pub(crate) limits: blobs::Limits,
    /// MCP endpoint state; `None` when `SYNAPSE_MCP_TOKEN` is unset.
    pub(crate) mcp: Option<Arc<mcp::McpState>>,
    pub(crate) mcp_config: Option<config::McpConfig>,
}

impl AppState {
    pub fn new(cfg: &Config) -> std::io::Result<Self> {
        std::fs::create_dir_all(&cfg.data_dir)?;
        Ok(Self {
            graphs: Arc::new(graphs::Graphs::new(cfg.data_dir.clone())),
            auth: Arc::new(auth::Authenticator::new(
                &cfg.auth_tokens,
                &cfg.tokens,
                tokens::Service::Sync,
            )),
            update_token: cfg
                .update_token
                .as_ref()
                .map(|t| blake3::hash(t.as_bytes())),
            update_script: Arc::new(cfg.update_script.clone()),
            data_dir: Arc::new(cfg.data_dir.clone()),
            updater: Arc::new(admin::Updater::default()),
            shutdown: Arc::new(Notify::new()),
            closing: Arc::new(watch::channel(false).0),
            max_clock_skew: cfg.max_clock_skew,
            limits: blobs::Limits {
                max_blob: cfg.max_blob_bytes,
                quota: cfg.blob_quota_bytes,
            },
            mcp: cfg
                .mcp
                .as_ref()
                .map(|m| Arc::new(mcp::McpState::new(m, &cfg.tokens))),
            mcp_config: cfg.mcp.clone(),
        })
    }
}

async fn healthz() -> Json<Health> {
    Json(Health {
        status: "ok".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: synapse_sync::protocol::PROTOCOL_VERSION,
    })
}

pub fn router(state: AppState) -> Router {
    let graph_routes = Router::new()
        .route("/graphs/{id}", get(api::get_graph).put(api::put_graph))
        .route("/graphs/{id}/ops", get(api::pull_ops).post(api::push_ops))
        .route("/graphs/{id}/events", get(api::events))
        .route("/graphs/{id}/encrypted", get(sealed::get).put(sealed::put))
        .route("/graphs/{id}/encrypted/keyset", put(sealed::put_keyset))
        .route(
            "/graphs/{id}/encrypted/ops",
            get(sealed::pull).post(sealed::push),
        )
        .route(
            "/graphs/{id}/blobs/{hash}",
            head(blobs::head_blob)
                .get(blobs::get_blob)
                .put(blobs::put_blob)
                // Blobs can be multi-GB: no body limit, they are streamed to disk.
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/graphs/{id}/pages", get(api::list_pages))
        .route("/graphs/{id}/pages/by-title", get(api::page_by_title))
        .route("/graphs/{id}/pages/{page}", get(api::page_by_id))
        .route("/graphs/{id}/pages/{page}/backlinks", get(api::backlinks))
        .route("/graphs/{id}/journals", get(api::journals))
        .route("/graphs/{id}/journals/{date}", get(api::journal))
        // JSON bodies (op batches) are capped; see MAX_PUSH_OPS.
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_auth,
        ));

    let admin_routes = Router::new()
        .route("/update", post(admin::trigger).get(admin::status))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            admin::admin_guard,
        ));

    let mut app = Router::new()
        .route("/healthz", get(healthz))
        .nest("/v1", graph_routes);
    if let Some(cfg) = &state.mcp_config {
        app = app.merge(mcp::routes(state.clone(), cfg));
    }
    app.nest("/admin", admin_routes)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

pub struct RunningServer {
    pub addr: SocketAddr,
    pub task: tokio::task::JoinHandle<std::io::Result<()>>,
    shutdown: Arc<Notify>,
    graphs: Arc<graphs::Graphs>,
}

/// How long open requests (e.g. a large download) may hold back a shutdown.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

impl RunningServer {
    /// Deletes the unreferenced blobs and abandoned uploads older than `grace` now (the server
    /// also does it periodically, see `Config::blob_gc_grace`).
    pub async fn collect_garbage(&self, grace: std::time::Duration) -> gc::Collected {
        gc::collect(&self.graphs, grace).await
    }

    pub fn shutdown(&self) {
        self.shutdown.notify_one();
    }
}

/// Binds and serves in the background (used by tests and `serve`).
pub async fn start(cfg: &Config) -> std::io::Result<RunningServer> {
    let state = AppState::new(cfg)?;
    let shutdown = state.shutdown.clone();
    let listener = TcpListener::bind(cfg.bind).await?;
    let addr = listener.local_addr()?;
    let sd = shutdown.clone();
    let graphs = state.graphs.clone();
    let closing = state.closing.clone();
    let mut closed = closing.subscribe();
    let gc_task = cfg
        .blob_gc_grace
        .map(|grace| tokio::spawn(gc::run_periodically(graphs.clone(), grace)));
    let app = router(state);
    let task = tokio::spawn(async move {
        let serve = axum::serve(listener, app).with_graceful_shutdown(async move {
            sd.notified().await;
            closing.send_replace(true);
        });
        let timeout = async {
            let _ = closed.wait_for(|c| *c).await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        };
        let result = tokio::select! {
            r = serve => r,
            _ = timeout => {
                tracing::warn!("shutting down with requests still open");
                Ok(())
            }
        };
        if let Some(t) = gc_task {
            t.abort();
        }
        result
    });
    Ok(RunningServer {
        addr,
        task,
        shutdown,
        graphs,
    })
}

/// Serves until SIGINT/SIGTERM or a successful self-update.
pub async fn serve(cfg: Config) -> std::io::Result<()> {
    let server = start(&cfg).await?;
    tracing::info!(addr = %server.addr, data_dir = %cfg.data_dir.display(), "synapse-server listening");
    let sd = server.shutdown.clone();
    tokio::spawn(async move {
        wait_for_signal().await;
        sd.notify_one();
    });
    server.task.await.map_err(std::io::Error::other)?
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
