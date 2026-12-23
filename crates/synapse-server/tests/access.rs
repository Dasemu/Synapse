//! Named tokens (graph allow-lists, read-only), storage limits, blob garbage collection and
//! shutdown, over HTTP.

use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use synapse_core::{Graph, NewPage, Placement};
use synapse_server::config::McpConfig;
use synapse_server::tokens::parse_env;
use synapse_server::{Collected, Config, RunningServer};
use synapse_sync::{Error, GraphKey, Remote, RemoteConfig, SyncClient, SyncConfig, SyncStatus};

const OWNER: &str = "owner-token-0123456789abcdef";
const WORK_RW: &str = "work-rw-token-0123456789abcdef";
const WORK_RO: &str = "work-ro-token-0123456789abcdef";
const MCP_RW: &str = "mcp-rw-token-0123456789abcdef";
const MCP_RO: &str = "mcp-ro-token-0123456789abcdef";

fn config(dir: &Path) -> Config {
    Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: dir.join("data"),
        auth_tokens: vec![OWNER.into()],
        tokens: parse_env(&format!(
            "a:rw:work:{WORK_RW},b:ro:work:{WORK_RO},c:mcp-rw:work:{MCP_RW},d:mcp-ro:work:{MCP_RO}"
        ))
        .unwrap(),
        mcp: Some(McpConfig {
            tokens: Vec::new(),
            allow_write: true,
            allowed_hosts: Vec::new(),
        }),
        ..Config::default()
    }
}

async fn start(cfg: &Config) -> RunningServer {
    cfg.validate().unwrap();
    synapse_server::start(cfg).await.unwrap()
}

fn remote(srv: &RunningServer, graph: &str, token: &str) -> RemoteConfig {
    RemoteConfig::new(format!("http://{}", srv.addr), graph, token)
}

struct Device {
    graph: Arc<Mutex<Graph>>,
    client: SyncClient,
    dir: tempfile::TempDir,
}

impl Device {
    fn new(remote: RemoteConfig) -> Self {
        Self::reopen(remote, tempfile::tempdir().unwrap())
    }
    /// A restart of the app on the same graph.
    fn reopen(remote: RemoteConfig, dir: tempfile::TempDir) -> Self {
        let graph = Arc::new(Mutex::new(Graph::open(dir.path()).unwrap()));
        let client = SyncClient::new(graph.clone(), SyncConfig::new(remote)).unwrap();
        Self { graph, client, dir }
    }
    fn note(&self, title: &str) {
        let g = self.graph.lock().unwrap();
        let p = g.create_page(NewPage::titled(title)).unwrap();
        g.insert_block(p.id, Placement::LastChildOf(None), "text")
            .unwrap();
    }
    fn has(&self, title: &str) -> bool {
        let g = self.graph.lock().unwrap();
        g.page_by_title(title).unwrap().is_some()
    }
    fn asset(&self, seed: u8, len: usize) -> String {
        let g = self.graph.lock().unwrap();
        g.put_asset_reader(&vec![seed; len][..], None, None)
            .unwrap()
            .hash
    }
    fn has_asset(&self, hash: &str) -> bool {
        self.graph.lock().unwrap().blobs().contains(hash)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_route_enforces_graph_and_access() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&config(dir.path())).await;
    for graph in ["work", "private"] {
        let r = Remote::new(remote(&srv, graph, OWNER)).unwrap();
        r.ensure_graph().await.unwrap();
    }
    let hash = "a".repeat(64);
    let page = synapse_core::new_id();
    // (method, path, whether it writes)
    let routes = [
        (Method::PUT, String::new(), false),
        (Method::GET, String::new(), false),
        (Method::GET, "/ops".into(), false),
        (Method::POST, "/ops".into(), true),
        (Method::GET, "/events".into(), false),
        (Method::HEAD, format!("/blobs/{hash}"), false),
        (Method::GET, format!("/blobs/{hash}"), false),
        (Method::PUT, format!("/blobs/{hash}"), true),
        (Method::GET, "/pages".into(), false),
        (Method::GET, "/pages/by-title?title=x".into(), false),
        (Method::GET, format!("/pages/{page}"), false),
        (Method::GET, format!("/pages/{page}/backlinks"), false),
        (
            Method::GET,
            "/journals?from=2026-01-01&to=2026-01-02".into(),
            false,
        ),
        (Method::GET, "/journals/2026-01-01".into(), false),
        (Method::GET, "/encrypted".into(), false),
        (Method::PUT, "/encrypted".into(), false),
        (Method::PUT, "/encrypted/keyset".into(), true),
        (Method::GET, "/encrypted/ops".into(), false),
        (Method::POST, "/encrypted/ops".into(), true),
    ];
    let key = GraphKey::generate("work").unwrap();
    let keyset = key.wrap("a passphrase for tests").unwrap();
    let http = reqwest::Client::new();
    let send = |method: &Method, graph: &str, path: &str, token: &str| {
        let mut rb = http
            .request(
                method.clone(),
                format!("http://{}/v1/graphs/{graph}{path}", srv.addr),
            )
            .bearer_auth(token);
        if *method == Method::POST {
            rb = rb.json(&json!({"ops": []}));
        }
        if path.starts_with("/encrypted") && *method == Method::PUT {
            rb = rb.json(&json!({"keyset": keyset, "revision": 1}));
        }
        async { rb.send().await.unwrap().status() }
    };
    for (method, path, writes) in &routes {
        let what = format!("{method} {path}");
        for token in [WORK_RW, WORK_RO] {
            let st = send(method, "private", path, token).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{what} on another graph");
        }
        for token in [MCP_RW, MCP_RO, "unknown-token-0123456789"] {
            let st = send(method, "work", path, token).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "{what} with a foreign token");
        }
        let st = send(method, "work", path, WORK_RO).await;
        assert_eq!(
            st == StatusCode::FORBIDDEN,
            *writes,
            "{what} read-only: {st}"
        );
        let st = send(method, "work", path, WORK_RW).await;
        assert!(
            st != StatusCode::FORBIDDEN && st != StatusCode::UNAUTHORIZED,
            "{what} read-write: {st}"
        );
    }
    // Neither a restricted nor a read-only token creates graphs it should not.
    let st = send(&Method::PUT, "new", "", WORK_RW).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert!(!dir.path().join("data/new").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_token_does_not_create_its_graph() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&config(dir.path())).await;
    let err = Remote::new(remote(&srv, "work", WORK_RO))
        .unwrap()
        .ensure_graph()
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Status { status: 404, .. }), "{err:?}");
    assert!(!dir.path().join("data/work").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_device_pulls_and_keeps_its_edits_pending() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&config(dir.path())).await;
    let writer = Device::new(remote(&srv, "work", WORK_RW));
    writer.note("Shared");
    writer.client.sync_once().await.unwrap();
    let reader = Device::new(remote(&srv, "work", WORK_RO));
    reader.note("Mine");
    reader.client.sync_once().await.unwrap();
    assert!(reader.has("Shared"));
    let st = reader.client.state();
    assert!(st.read_only && st.pending_ops > 0, "{st:?}");
    assert_eq!(st.status, SyncStatus::Idle);
    writer.client.sync_once().await.unwrap();
    assert!(!writer.has("Mine"));
    // A wrong graph is told apart from a wrong token.
    let other = Device::new(remote(&srv, "private", WORK_RO));
    let err = other.client.sync_once().await.unwrap_err();
    assert!(matches!(err, Error::Forbidden(_)), "{err:?}");
}

async fn mcp(srv: &RunningServer, graph: &str, token: &str, body: Value) -> (StatusCode, Value) {
    let r = reqwest::Client::new()
        .post(format!("http://{}/v1/graphs/{graph}/mcp", srv.addr))
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2025-06-18")
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = r.status();
    (status, r.json().await.unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_tokens_are_scoped_too() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&config(dir.path())).await;
    for graph in ["work", "private"] {
        let r = Remote::new(remote(&srv, graph, OWNER)).unwrap();
        r.ensure_graph().await.unwrap();
    }
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    let create = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "create_page", "arguments": {"title": "Made by MCP"}}});
    for token in [MCP_RW, MCP_RO] {
        let (st, _) = mcp(&srv, "private", token, list.clone()).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    for token in [OWNER, WORK_RW] {
        let (st, _) = mcp(&srv, "work", token, list.clone()).await;
        assert_eq!(
            st,
            StatusCode::UNAUTHORIZED,
            "sync tokens are not MCP tokens"
        );
    }
    let (_, tools) = mcp(&srv, "work", MCP_RO, list.clone()).await;
    let tools = tools.to_string();
    assert!(
        tools.contains("\"search\"") && !tools.contains("create_page"),
        "{tools}"
    );
    let (_, tools) = mcp(&srv, "work", MCP_RW, list).await;
    assert!(tools.to_string().contains("create_page"));

    let thin = Remote::new(remote(&srv, "work", WORK_RO)).unwrap();
    mcp(&srv, "work", MCP_RO, create.clone()).await;
    assert!(thin.page_by_title("Made by MCP").await.unwrap().is_none());
    mcp(&srv, "work", MCP_RW, create).await;
    assert!(thin.page_by_title("Made by MCP").await.unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_assets_do_not_block_sync_and_go_up_once_there_is_room() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.max_blob_bytes = Some(3000);
    cfg.blob_quota_bytes = Some(5000);
    let srv = start(&cfg).await;
    let a = Device::new(remote(&srv, "work", WORK_RW));
    let fits = a.asset(1, 2500);
    let too_big = a.asset(2, 3001);
    let over_quota = a.asset(3, 2600);
    a.note("After the assets");
    a.client.sync_once().await.unwrap();
    let st = a.client.state();
    assert_eq!(
        (st.status, st.refused_assets),
        (SyncStatus::Idle, 2),
        "{st:?}"
    );
    assert_eq!((st.pending_ops, st.skipped_assets), (0, 0));
    assert!(st.message.unwrap().contains("2 attachment(s)"));

    let b = Device::new(remote(&srv, "work", WORK_RW));
    b.client.sync_once().await.unwrap();
    assert!(b.has("After the assets") && b.has_asset(&fits));
    assert_eq!(
        b.client.state().failed_blobs,
        0,
        "B never hears of the others"
    );

    // Direct uploads get the reason.
    let put = |hash: String, len: usize| {
        reqwest::Client::new()
            .put(format!("http://{}/v1/graphs/work/blobs/{hash}", srv.addr))
            .bearer_auth(WORK_RW)
            .header("upload-length", len)
            .body(vec![0u8; len])
            .send()
    };
    let r = put(too_big.clone(), 3001).await.unwrap();
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let r = put(over_quota.clone(), 2600).await.unwrap();
    assert_eq!(r.status(), StatusCode::INSUFFICIENT_STORAGE);
    assert!(r.text().await.unwrap().contains("quota"));

    // The admin lifts the limits; the app restarts.
    srv.shutdown();
    cfg.max_blob_bytes = None;
    cfg.blob_quota_bytes = None;
    let srv = start(&cfg).await;
    let Device { dir: local, .. } = a;
    let a = Device::reopen(remote(&srv, "work", WORK_RW), local);
    // Same server graph under another URL: point the stored key to it, as a restart would.
    {
        let g = a.graph.lock().unwrap();
        let key = a.client.remote().key();
        g.conn()
            .execute(
                "UPDATE sync_state SET value=?1 WHERE key='remote_key'",
                [key],
            )
            .unwrap();
    }
    a.client.sync_once().await.unwrap();
    let st = a.client.state();
    assert_eq!((st.refused_assets, st.message), (0, None));
    let b = Device::reopen(remote(&srv, "work", WORK_RW), b.dir);
    b.client.sync_once().await.unwrap();
    assert!(b.has_asset(&too_big) && b.has_asset(&over_quota));
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_for_a_blob_protects_it_until_its_op_arrives() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&config(dir.path())).await;
    let r = Remote::new(remote(&srv, "work", WORK_RW)).unwrap();
    r.ensure_graph().await.unwrap();
    let file = dir.path().join("file");
    let mut stored = Vec::new();
    for text in ["wanted", "abandoned"] {
        std::fs::write(&file, text).unwrap();
        let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        r.upload_blob(&hash, &file).await.unwrap();
        let path = dir
            .path()
            .join("data/work/blobs")
            .join(&hash[..2])
            .join(&hash[2..]);
        let f = std::fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(1000))
            .unwrap();
        stored.push((hash, path));
    }
    // A client that uploaded it long ago comes back, and is about to push the op.
    assert_eq!(r.blob_upload_offset(&stored[0].0).await.unwrap(), None);
    let done = srv.collect_garbage(Duration::from_secs(500)).await;
    let expected = Collected {
        blobs: 1,
        partial_uploads: 0,
        bytes: 9,
    };
    assert_eq!(done, expected);
    assert!(stored[0].1.exists() && !stored[1].1.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn open_event_streams_do_not_hold_back_a_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let srv = start(&config(dir.path())).await;
    let r = Remote::new(remote(&srv, "work", WORK_RO)).unwrap();
    Remote::new(remote(&srv, "work", OWNER))
        .unwrap()
        .ensure_graph()
        .await
        .unwrap();
    let _events = r.open_events().await.unwrap();
    srv.shutdown();
    tokio::time::timeout(Duration::from_secs(10), srv.task)
        .await
        .expect("the server stops")
        .unwrap()
        .unwrap();
}
