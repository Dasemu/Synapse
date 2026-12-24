//! MCP over Streamable HTTP at `/v1/graphs/{id}/mcp` (`docs/mcp.md`).
//!
//! Its own bearer tokens (`SYNAPSE_MCP_TOKEN` and named tokens for the MCP service), checked
//! here; the graph must already exist (MCP never creates one). Tools run on the server's shared
//! graph handle, so writes are normal ops: they are logged, pushed to SSE subscribers and
//! pulled by every client.

use crate::AppState;
use crate::auth::{Authenticator, Principal, bearer};
use crate::config::McpConfig;
use crate::error::ApiError;
use crate::graphs::{ENCRYPTED, GraphHandle};
use crate::tokens::{NamedToken, Service};
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::any;
use axum::{Extension, Router};
use std::sync::Arc;
use synapse_mcp::rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use synapse_mcp::rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService,
};
use synapse_mcp::tools::ToolError;
use synapse_mcp::{GraphHost, HostFuture, HostRef, Job, SynapseMcp};

pub struct McpState {
    auth: Authenticator,
}

impl McpState {
    pub fn new(cfg: &McpConfig, named: &[NamedToken]) -> Self {
        Self {
            auth: Authenticator::new(&cfg.tokens, named, Service::Mcp),
        }
    }
}

/// Runs tool jobs on a server graph and wakes SSE subscribers after writes.
struct ServerHost(Arc<GraphHandle>);

impl GraphHost for ServerHost {
    fn run(&self, job: Job) -> HostFuture {
        let h = self.0.clone();
        Box::pin(async move {
            let (out, seq) = h
                .run(move |g| Ok((job(g), g.last_seq())))
                .await
                .map_err(|e| ToolError::new(e.message))?;
            if let Ok(seq) = seq {
                h.publish_seq(seq);
            }
            out
        })
    }
}

/// Authenticates, resolves the graph and hands it to the MCP service via an extension.
async fn guard(
    State(s): State<AppState>,
    Path(id): Path<String>,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let mcp = s
        .mcp
        .as_ref()
        .ok_or_else(|| ApiError::not_found("not found"))?;
    let who = bearer(&req)
        .and_then(|t| mcp.auth.authenticate(t))
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "missing or invalid token"))?;
    if !who.can_access(&id) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "no access to this graph",
        ));
    }
    let handle = s
        .graphs
        .get(&id)
        .await?
        .ok_or_else(|| ApiError::not_found("graph not found"))?;
    // A clear answer for the whole endpoint, not one error per tool.
    if handle.is_encrypted() {
        return Err(ApiError::new(StatusCode::CONFLICT, ENCRYPTED));
    }
    req.extensions_mut()
        .insert(HostRef(Arc::new(ServerHost(handle))));
    req.extensions_mut().insert(who);
    Ok(next.run(req).await)
}

pub fn routes(state: AppState, cfg: &McpConfig) -> Router<AppState> {
    let mut http = StreamableHttpServerConfig::default()
        // Stateless request/response: no sessions to keep, JSON replies.
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None);
    http = if cfg.allowed_hosts.is_empty() {
        http.disable_allowed_hosts()
    } else {
        http.with_allowed_hosts(cfg.allowed_hosts.clone())
    };
    let service = |allow_write: bool| {
        let proto = SynapseMcp::new(None, allow_write);
        StreamableHttpService::new(
            move || Ok(proto.clone()),
            Arc::new(NeverSessionManager::default()),
            http.clone(),
        )
    };
    // Read-only tokens never see the write tools.
    let (read_only, full) = (service(false), service(cfg.allow_write));
    let handler = move |Extension(who): Extension<Principal>, req: Request| async move {
        let service = if who.write { full } else { read_only };
        service.handle(req).await.map(Body::new)
    };
    Router::new()
        .route("/v1/graphs/{id}/mcp", any(handler))
        .route_layer(middleware::from_fn_with_state(state, guard))
}
