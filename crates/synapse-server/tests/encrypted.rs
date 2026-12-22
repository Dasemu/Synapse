//! End-to-end encrypted graphs through the real server: convergence, what reaches the disk,
//! hostile servers, downgrades and set-up from several devices.

use reqwest::StatusCode;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};
use synapse_core::{Graph, NewPage, Placement};
use synapse_server::config::McpConfig;
use synapse_server::{Collected, Config, RunningServer};
use synapse_sync::{
    Error, GraphKey, Remote, RemoteConfig, SyncClient, SyncConfig, SyncStatus,
    create_encrypted_graph, protocol, set_passphrase, unlock_graph,
};

const TOKEN: &str = "test-token-0123456789abcdef";
const READER: &str = "read-token-0123456789abcdef";
const MCP: &str = "mcp-token-0123456789abcdef";
const PASSPHRASE: &str = "correct horse battery staple";

struct Server {
    srv: RunningServer,
    dir: tempfile::TempDir,
}

fn config(dir: &Path) -> Config {
    Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: dir.join("data"),
        auth_tokens: vec![TOKEN.into()],
        tokens: synapse_server::tokens::parse_env(&format!("r:ro:main:{READER}")).unwrap(),
        mcp: Some(McpConfig {
            tokens: vec![MCP.into()],
            allow_write: true,
            allowed_hosts: Vec::new(),
        }),
        ..Config::default()
    }
}

impl Server {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let srv = synapse_server::start(&config(dir.path())).await.unwrap();
        Self { srv, dir }
    }
    fn cfg(&self, graph: &str) -> RemoteConfig {
        RemoteConfig::new(format!("http://{}", self.srv.addr), graph, TOKEN)
    }
    fn remote(&self, graph: &str) -> Remote {
        Remote::new(self.cfg(graph)).unwrap()
    }
    fn graph_dir(&self, graph: &str) -> PathBuf {
        self.dir.path().join("data").join(graph)
    }
    /// The database of an encrypted graph, to do what a hostile server could.
    fn db(&self, graph: &str) -> rusqlite::Connection {
        rusqlite::Connection::open(self.graph_dir(graph).join("encrypted.db")).unwrap()
    }
    async fn create(&self, graph: &str) -> GraphKey {
        let made = create_encrypted_graph(&self.remote(graph), PASSPHRASE)
            .await
            .unwrap();
        assert!(made.created);
        made.key
    }
}

/// Adds an op to the log as a hostile server could: nothing about the log itself gives it away.
fn inject(db: &rusqlite::Connection, hlc: &str, data: &[u8]) {
    let prev: protocol::Chain = db
        .query_row("SELECT chain FROM ops ORDER BY seq DESC LIMIT 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    let digest = blake3::hash(data);
    let chain = protocol::chain(&prev, hlc, digest.as_bytes());
    db.execute(
        "INSERT INTO ops(hlc, digest, data, chain) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![hlc, digest.as_bytes(), data, chain],
    )
    .unwrap();
}

struct Device {
    graph: Arc<Mutex<Graph>>,
    client: SyncClient,
    dir: Arc<tempfile::TempDir>,
}

impl Device {
    fn new(remote: RemoteConfig, key: Option<&GraphKey>) -> Self {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        let graph = Arc::new(Mutex::new(Graph::open(dir.path()).unwrap()));
        Self::on(graph, dir, remote, key)
    }
    fn on(
        graph: Arc<Mutex<Graph>>,
        dir: Arc<tempfile::TempDir>,
        remote: RemoteConfig,
        key: Option<&GraphKey>,
    ) -> Self {
        let mut cfg = SyncConfig::new(remote);
        cfg.encryption = key.cloned();
        if let Some(key) = key {
            synapse_sync::bind_encrypted(&graph.lock().unwrap(), key).unwrap();
        }
        let client = SyncClient::new(graph.clone(), cfg).unwrap();
        Self { graph, client, dir }
    }
    /// The same device with other sync settings.
    fn with(&self, remote: RemoteConfig, key: Option<&GraphKey>) -> Self {
        Self::on(self.graph.clone(), self.dir.clone(), remote, key)
    }
    fn g(&self) -> MutexGuard<'_, Graph> {
        self.graph.lock().unwrap()
    }
    fn note(&self, title: &str, text: &str) -> synapse_core::BlockId {
        let g = self.g();
        let p = g.create_page(NewPage::titled(title)).unwrap();
        g.insert_block(p.id, Placement::LastChildOf(None), text)
            .unwrap()
            .id
    }
    fn texts(&self, title: &str) -> Option<Vec<String>> {
        let g = self.g();
        let page = g.page_by_title(title).unwrap()?;
        let tree = g.page_tree(page.id).unwrap();
        Some(tree.into_iter().map(|(_, b)| b.content).collect())
    }
    fn page(&self, title: &str) -> synapse_core::PageId {
        self.g().page_by_title(title).unwrap().unwrap().id
    }
    async fn sync(&self) {
        self.client.sync_once().await.unwrap();
        assert_eq!(self.client.state().status, SyncStatus::Idle);
    }
    async fn refused(&self) -> String {
        let err = self.client.sync_once().await.unwrap_err();
        assert_eq!(self.client.state().status, SyncStatus::Error);
        err.to_string()
    }
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// Which of `needles` appear in a file (content or name) below `dir`.
fn found<'a>(dir: &Path, needles: &[&'a str]) -> Vec<&'a str> {
    let mut haystacks = Vec::new();
    for f in files(dir) {
        haystacks.push(std::fs::read(&f).unwrap());
        // Blob paths split the hash: `ab/cdef...`.
        haystacks.push(f.to_string_lossy().replace('/', "").into_bytes());
        haystacks.push(f.to_string_lossy().into_owned().into_bytes());
    }
    assert!(!haystacks.is_empty());
    let has = |n: &str| {
        haystacks
            .iter()
            .any(|h| h.windows(n.len()).any(|w| w == n.as_bytes()))
    };
    needles.iter().copied().filter(|n| has(n)).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_converge_and_the_server_disk_has_no_plaintext() {
    let content = "BLOBMARKER account 1234 ".repeat(20_000);
    let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
    let needles = [
        "Zanzibar",
        "hunter2-swordfish",
        "edited-on-b",
        "zz-alias",
        "tax-return.pdf",
        "BLOBMARKER",
        "secretmodule",
        "modulevalue",
        "upsert_block",
        "put_asset",
        hash.as_str(),
        PASSPHRASE,
        TOKEN,
    ];
    let fill = |d: &Device| {
        let block = d.note("Zanzibar plans", "hunter2-swordfish");
        let g = d.g();
        let page = g.page_by_title("Zanzibar plans").unwrap().unwrap();
        g.set_alias("zz-alias", Some(page.id)).unwrap();
        g.set_page_type(page.id, Some("Zanzibartype")).unwrap();
        g.set_module_data("secretmodule", "k", Some("modulevalue"))
            .unwrap();
        g.put_asset_reader(content.as_bytes(), Some("tax-return.pdf"), None)
            .unwrap();
        block
    };

    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    let block = fill(&a);
    a.sync().await;
    assert_eq!(a.client.state().pending_ops, 0);

    // The second device only knows the passphrase.
    let joined = unlock_graph(&srv.remote("main"), PASSPHRASE).await.unwrap();
    let b = Device::new(srv.cfg("main"), Some(&joined));
    b.sync().await;
    assert_eq!(
        b.texts("Zanzibar plans"),
        Some(vec!["hunter2-swordfish".into()])
    );
    {
        let g = b.g();
        assert!(g.page_by_title("zz-alias").unwrap().is_some());
        let asset = g.asset(&hash).unwrap().unwrap();
        assert_eq!(asset.original_name.as_deref(), Some("tax-return.pdf"));
        let stored = std::fs::read(g.blobs().path_of(&hash)).unwrap();
        assert_eq!(stored, content.as_bytes());
    }

    // Edits and deletions both ways.
    b.g().update_block(block, "edited-on-b").unwrap();
    let gone = a.note("Short-lived", "x");
    b.sync().await;
    a.sync().await;
    assert_eq!(a.texts("Zanzibar plans"), Some(vec!["edited-on-b".into()]));
    a.g().delete_block(gone).unwrap();
    a.sync().await;
    b.sync().await;
    assert_eq!(b.texts("Short-lived"), Some(vec![]));

    // Nothing echoes.
    let last = |r: Remote| async move { r.encrypted_info().await.unwrap().unwrap().last_seq };
    let before = last(srv.remote("main")).await;
    for d in [&a, &b, &a] {
        d.sync().await;
        assert_eq!(d.client.state().last_pushed, 0);
    }
    assert_eq!(last(srv.remote("main")).await, before);

    let data = srv.dir.path().join("data");
    assert_eq!(found(&data, &needles), Vec::<&str>::new());
    let recovery = key.to_recovery_key();
    let plain_key = recovery.replace('-', "");
    assert_eq!(
        found(&data, &[&recovery[..17], &plain_key[..32]]),
        Vec::<&str>::new()
    );
    // The check itself works: an unencrypted graph is full of them.
    let p = Device::new(srv.cfg("plain"), None);
    fill(&p);
    p.sync().await;
    let plain = found(&srv.graph_dir("plain"), &needles);
    for n in [
        "Zanzibar",
        "hunter2-swordfish",
        "tax-return.pdf",
        "BLOBMARKER",
        &hash,
    ] {
        assert!(plain.contains(&n), "{n}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn realtime_events_reach_encrypted_graphs() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let quiet = |d: &Device| {
        let mut cfg = SyncConfig::new(srv.cfg("main"));
        cfg.encryption = Some(key.clone());
        cfg.poll_interval = Duration::from_secs(3600);
        cfg.full_sync_interval = Duration::from_secs(3600);
        SyncClient::new(d.graph.clone(), cfg).unwrap()
    };
    let a = Device::new(srv.cfg("main"), Some(&key));
    let b = Device::new(srv.cfg("main"), Some(&key));
    let _loop = quiet(&b).start();
    tokio::time::sleep(Duration::from_millis(800)).await;
    a.note("Live", "hello");
    a.sync().await;
    let start = std::time::Instant::now();
    while b.texts("Live").is_none_or(|t| t.is_empty()) {
        assert!(start.elapsed().as_secs() < 10, "no realtime update");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_refuses_to_read_an_encrypted_graph() {
    let srv = Server::start().await;
    srv.create("main").await;
    let http = reqwest::Client::new();
    let url = |path: &str| format!("http://{}/v1/graphs/main{path}", srv.srv.addr);
    let id = synapse_core::new_id();
    for path in [
        "".to_string(),
        "/ops".into(),
        "/pages".into(),
        "/pages/by-title?title=x".into(),
        format!("/pages/{id}"),
        format!("/pages/{id}/backlinks"),
        "/journals/2026-01-01".into(),
        "/journals?from=2026-01-01&to=2026-01-02".into(),
    ] {
        let r = http
            .get(url(&path))
            .bearer_auth(TOKEN)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CONFLICT, "GET {path}");
        let body: Value = r.json().await.unwrap();
        let error = body["error"].as_str().unwrap();
        assert!(error.contains("end-to-end encrypted"), "{path}: {error}");
    }
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    let r = http
        .post(url("/mcp"))
        .bearer_auth(MCP)
        .header("accept", "application/json, text/event-stream")
        .json(&rpc)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(r.text().await.unwrap().contains("end-to-end encrypted"));

    // A client without the key (or an older one) stops before sending any note.
    let d = Device::new(srv.cfg("main"), None);
    d.note("Plain", "text");
    assert!(d.refused().await.contains("end-to-end encrypted"));
    // Even one that would try: plaintext ops and files are not taken.
    let op = json!({"ops": [{"hlc": "0000000001000-00000-x",
        "op": {"type": "set_alias", "alias": "a", "page": null}}]});
    let r = http.post(url("/ops")).bearer_auth(TOKEN).json(&op).send();
    assert_eq!(r.await.unwrap().status(), StatusCode::CONFLICT);
    let hash = blake3::hash(b"abc").to_hex().to_string();
    let r = http
        .put(url(&format!("/blobs/{hash}")))
        .bearer_auth(TOKEN)
        .header("upload-length", 3)
        .body("abc")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::CONFLICT);
    assert!(!srv.graph_dir("main").join("synapse.db").exists());

    // And an encrypted client does not get along with a plaintext graph.
    srv.remote("open").ensure_graph().await.unwrap();
    let err = srv.remote("open").encrypted_info().await.unwrap_err();
    assert!(err.to_string().contains("not encrypted"), "{err}");
    assert!(
        create_encrypted_graph(&srv.remote("open"), PASSPHRASE)
            .await
            .is_err()
    );
}

/// Every way a server may claim that the graph is not the encrypted one it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_configured_client_never_goes_back_to_plaintext() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    a.note("Zanzibar", "hunter2-swordfish");
    a.sync().await;

    // The same graph id as plaintext, on this device, is refused before any request...
    let plain = a.with(srv.cfg("main"), None);
    assert!(plain.refused().await.contains("not syncing it unencrypted"));

    for case in ["missing", "plaintext", "other key"] {
        let evil = Server::start().await;
        match case {
            "plaintext" => {
                let bait = Device::new(evil.cfg("main"), None);
                bait.note("Injected", "by the server");
                bait.sync().await;
            }
            "other key" => {
                evil.create("main").await;
            }
            _ => {}
        }
        let d = a.with(evil.cfg("main"), Some(&key));
        d.refused().await;
        assert!(d.client.state().pending_ops == 0 || !evil.graph_dir("main").exists());
        // ... and also on another server that would take it.
        let plain = a.with(evil.cfg("main"), None);
        plain.refused().await;
        if case != "missing" {
            let dir = evil.graph_dir("main");
            let leaked = found(&dir, &["Zanzibar", "hunter2-swordfish"]);
            assert_eq!(leaked, Vec::<&str>::new(), "{case}");
        } else {
            assert!(!evil.graph_dir("main").exists());
        }
        assert!(a.texts("Injected").is_none(), "{case}");
    }
    // The right server still works.
    a.sync().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tampered_swapped_and_relabelled_data_is_not_applied() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    let one = {
        let g = a.g();
        let asset = |text: &str| {
            g.put_asset_reader(text.as_bytes(), None, None)
                .unwrap()
                .hash
        };
        (asset("file one"), asset("file two"))
    };
    let block = a.note("Page", "first");
    a.sync().await;
    a.g().update_block(block, "second").unwrap();
    a.note("Untouched", "fine");
    a.sync().await;

    let db = srv.db("main");
    let count: i64 = db
        .query_row("SELECT count(*) FROM ops", [], |r| r.get(0))
        .unwrap();
    // Replay an old op as if it were the newest; put one's content under another's HLC; flip a
    // bit; add plaintext.
    let ms = chrono::Utc::now().timestamp_millis();
    let old: Vec<u8> = db
        .query_row("SELECT data FROM ops WHERE seq = 4", [], |r| r.get(0))
        .unwrap();
    inject(&db, &format!("{ms:013}-00000-evil"), &old);
    let plain = json!({"type": "set_alias", "alias": "evil", "page": null}).to_string();
    inject(&db, &format!("{ms:013}-00001-evil"), plain.as_bytes());
    // Swap the two files.
    let path = |h: &str| {
        let id = key.blob_id(h);
        srv.graph_dir("main")
            .join("blobs")
            .join(&id[..2])
            .join(&id[2..])
    };
    let (p1, p2, tmp) = (path(&one.0), path(&one.1), srv.dir.path().join("tmp"));
    std::fs::rename(&p1, &tmp).unwrap();
    std::fs::rename(&p2, &p1).unwrap();
    std::fs::rename(&tmp, &p2).unwrap();

    let b = Device::new(srv.cfg("main"), Some(&key));
    b.sync().await;
    let st = b.client.state();
    assert_eq!(st.quarantined_ops, 2, "{st:?}");
    assert!(st.message.unwrap().contains("tampered"));
    assert_eq!(st.failed_blobs, 2);
    assert!(!b.g().blobs().contains(&one.0) && !b.g().blobs().contains(&one.1));
    assert_eq!(b.texts("Page"), Some(vec!["second".into()]));
    assert_eq!(b.texts("Untouched"), Some(vec!["fine".into()]));
    assert!(b.g().last_seq().unwrap() <= count);
    // An encrypted op copied to another graph with the same key fails too (see the unit tests).

    // With the files back in place the next cycle gets them.
    std::fs::rename(&p1, &tmp).unwrap();
    std::fs::rename(&p2, &p1).unwrap();
    std::fs::rename(&tmp, &p2).unwrap();
    b.sync().await;
    assert_eq!(b.client.state().failed_blobs, 0);
    assert!(b.g().blobs().contains(&one.0) && b.g().blobs().contains(&one.1));
}

#[tokio::test(flavor = "multi_thread")]
async fn passphrases_change_and_get_lost() {
    let srv = Server::start().await;
    let remote = srv.remote("main");
    // Nothing to join yet, and a short passphrase does not even reach the server.
    assert!(unlock_graph(&remote, PASSPHRASE).await.is_err());
    assert!(create_encrypted_graph(&remote, "short").await.is_err());
    assert!(!srv.graph_dir("main").exists());

    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    a.note("Note", "text");
    a.sync().await;
    let err = unlock_graph(&remote, "not the passphrase")
        .await
        .unwrap_err();
    assert!(matches!(err, Error::WrongPassphrase), "{err}");

    let old = remote.encrypted_info().await.unwrap().unwrap();
    set_passphrase(&remote, &key, "a new long passphrase")
        .await
        .unwrap();
    assert!(unlock_graph(&remote, PASSPHRASE).await.is_err());
    let again = unlock_graph(&remote, "a new long passphrase")
        .await
        .unwrap();
    assert_eq!(again.key_id(), key.key_id());
    // Nothing was encrypted again, and unlocked devices go on.
    let info = remote.encrypted_info().await.unwrap().unwrap();
    assert_eq!((info.last_seq, info.keyset_revision), (old.last_seq, 2));
    a.sync().await;

    // A change based on an old revision, or for another key, is refused.
    let late = key.wrap("too late passphrase").unwrap();
    let err = remote.replace_keyset(1, late).await.unwrap_err();
    assert!(matches!(err, Error::Status { status: 409, .. }), "{err}");
    let other = GraphKey::generate("main").unwrap();
    let foreign = other.wrap(PASSPHRASE).unwrap();
    assert!(remote.replace_keyset(2, foreign).await.is_err());
    assert!(set_passphrase(&remote, &other, PASSPHRASE).await.is_err());

    // Lost passphrase: the recovery key opens it, and so does any unlocked device.
    let recovered = unlock_graph(&remote, &key.to_recovery_key()).await.unwrap();
    set_passphrase(&remote, &recovered, "the third passphrase")
        .await
        .unwrap();
    assert!(unlock_graph(&remote, "the third passphrase").await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_setting_up_at_once_share_one_key() {
    let srv = Server::start().await;
    let (r1, r2) = (srv.remote("main"), srv.remote("main"));
    let (a, b) = tokio::join!(
        create_encrypted_graph(&r1, PASSPHRASE),
        create_encrypted_graph(&r2, PASSPHRASE)
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.key.key_id(), b.key.key_id());
    assert!(a.created != b.created);
    let err = create_encrypted_graph(&r1, "a different passphrase")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already encrypted"), "{err}");
    let (da, db) = (
        Device::new(srv.cfg("main"), Some(&a.key)),
        Device::new(srv.cfg("main"), Some(&b.key)),
    );
    da.note("From A", "a");
    db.note("From B", "b");
    da.sync().await;
    db.sync().await;
    da.sync().await;
    assert!(da.texts("From B").is_some() && db.texts("From A").is_some());
}

/// Moving a graph that already synced in plaintext: everything known to one device goes up,
/// also what a device that never comes back wrote.
#[tokio::test(flavor = "multi_thread")]
async fn moving_from_a_plaintext_graph_keeps_every_note() {
    let srv = Server::start().await;
    let a = Device::new(srv.cfg("old"), None);
    let lost = Device::new(srv.cfg("old"), None);
    lost.note("From the lost phone", "still here");
    lost.sync().await;
    a.note("From A", "a");
    a.sync().await;
    let b = Device::new(srv.cfg("old"), None);
    b.sync().await;
    drop(lost);

    let key = srv.create("new").await;
    let a2 = a.with(srv.cfg("new"), Some(&key));
    a2.sync().await;
    let st = a2.client.state();
    assert_eq!(st.pending_ops, 0);
    let size = srv
        .remote("new")
        .encrypted_info()
        .await
        .unwrap()
        .unwrap()
        .last_seq;
    // B has the same ops, which are not stored twice, and one more: its version of today's
    // journal page, which A dropped because its own was newer.
    let b2 = b.with(srv.cfg("new"), Some(&key));
    b2.sync().await;
    let info = srv.remote("new").encrypted_info().await.unwrap().unwrap();
    assert_eq!(info.last_seq, size + 1);

    let fresh = Device::new(srv.cfg("new"), Some(&key));
    fresh.sync().await;
    for title in ["From A", "From the lost phone"] {
        assert_eq!(fresh.texts(title), a.texts(title), "{title}");
    }
    let needles = ["From the lost phone", "still here"];
    assert!(found(&srv.graph_dir("new"), &needles).is_empty());
    // The old graph is still there, in the clear: it has to be deleted by hand.
    assert_eq!(found(&srv.graph_dir("old"), &needles).len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_or_restored_server_graph_is_filled_again() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    a.note("Before", "1");
    a.sync().await;
    // The server goes back to an old backup.
    let db = srv.db("main");
    a.note("After", "2");
    a.sync().await;
    db.execute("DELETE FROM ops WHERE seq > 1", []).unwrap();
    db.execute("UPDATE sqlite_sequence SET seq = 1", [])
        .unwrap();
    a.sync().await;
    let b = Device::new(srv.cfg("main"), Some(&key));
    b.sync().await;
    assert!(b.texts("Before").is_some() && b.texts("After").is_some());

    // The graph is gone altogether: the client stops until the user sets the passphrase.
    let empty = Server::start().await;
    let moved = a.with(empty.cfg("main"), Some(&key));
    assert!(moved.refused().await.contains("no longer on the server"));
    set_passphrase(&empty.remote("main"), &key, PASSPHRASE)
        .await
        .unwrap();
    moved.sync().await;
    let joined = unlock_graph(&empty.remote("main"), PASSPHRASE)
        .await
        .unwrap();
    let c = Device::new(empty.cfg("main"), Some(&joined));
    c.sync().await;
    assert_eq!(c.texts("After"), Some(vec!["2".into()]));
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_devices_quotas_and_resumed_uploads_work() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path());
    cfg.blob_quota_bytes = Some(400_000);
    let srv = Server {
        srv: synapse_server::start(&cfg).await.unwrap(),
        dir,
    };
    // A read-only token cannot create or change the graph.
    let reader = Remote::new(RemoteConfig::new(
        srv.cfg("main").server_url,
        "main",
        READER,
    ))
    .unwrap();
    assert!(create_encrypted_graph(&reader, PASSPHRASE).await.is_err());
    assert!(!srv.graph_dir("main").exists());
    let key = srv.create("main").await;
    let err = set_passphrase(&reader, &key, "another passphrase")
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Forbidden(_)), "{err}");

    let a = Device::new(srv.cfg("main"), Some(&key));
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let (fits, too_big) = {
        let g = a.g();
        let put = |d: &[u8]| g.put_asset_reader(d, None, None).unwrap().hash;
        (put(&data), put(&vec![1u8; 300_000]))
    };
    // An earlier upload was cut after 100 000 bytes.
    let id = key.blob_id(&fits);
    let (src, enc) = (a.g().blobs().path_of(&fits), a.dir.path().join("enc"));
    let digest = key.encrypt_blob(&fits, &src, &enc).unwrap().unwrap();
    let sealed = std::fs::read(&enc).unwrap();
    let url = format!("http://{}/v1/graphs/main/blobs/{id}", srv.srv.addr);
    let upload = |body: Vec<u8>, digest: String| {
        reqwest::Client::new()
            .put(&url)
            .bearer_auth(TOKEN)
            .header("upload-length", sealed.len())
            .header("upload-digest", digest)
            .body(body)
            .send()
    };
    let r = upload(sealed[..100_000].to_vec(), digest.clone())
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    a.note("Note", "text");
    a.sync().await;
    let st = a.client.state();
    assert_eq!((st.refused_assets, st.pending_ops), (1, 0), "{st:?}");
    assert!(st.message.unwrap().contains("no space left"));

    let mut cfg = SyncConfig::new(reader.config().clone());
    cfg.encryption = Some(key.clone());
    let b = Device::new(srv.cfg("main"), Some(&key));
    let client = SyncClient::new(b.graph.clone(), cfg).unwrap();
    b.note("Mine", "stays here");
    client.sync_once().await.unwrap();
    assert!(client.state().read_only && client.state().pending_ops > 0);
    assert!(b.texts("Note").is_some());
    let got = std::fs::read(b.g().blobs().path_of(&fits)).unwrap();
    assert_eq!(got, data);
    assert!(!b.g().blobs().contains(&too_big));

    // A damaged upload is caught by the server.
    let r = reqwest::Client::new()
        .put(format!(
            "http://{}/v1/graphs/main/blobs/{}",
            srv.srv.addr,
            "b".repeat(64)
        ))
        .bearer_auth(TOKEN)
        .header("upload-length", 3)
        .header("upload-digest", "0".repeat(64))
        .body("abc")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn garbage_collection_never_deletes_an_encrypted_blob() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    a.g().put_asset_reader(&b"in use"[..], None, None).unwrap();
    a.sync().await;
    let uploads = srv.graph_dir("main").join("uploads");
    let part = uploads.join(format!("{}.part", "a".repeat(64)));
    std::fs::write(&part, "abc").unwrap();
    for f in files(&srv.graph_dir("main")) {
        let old = SystemTime::now() - Duration::from_secs(1000);
        let f = std::fs::File::options().write(true).open(f).unwrap();
        f.set_modified(old).unwrap();
    }
    let done = srv.srv.collect_garbage(Duration::from_secs(500)).await;
    let expected = Collected {
        blobs: 0,
        partial_uploads: 1,
        bytes: 3,
    };
    assert_eq!(done, expected);
    let b = Device::new(srv.cfg("main"), Some(&key));
    b.sync().await;
    assert_eq!(b.client.state().failed_blobs, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_ops_and_keysets_are_rejected_and_a_restart_keeps_the_graph() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let http = reqwest::Client::new();
    let url = format!("http://{}/v1/graphs/main/encrypted/ops", srv.srv.addr);
    let now = chrono::Utc::now().timestamp_millis();
    let good = "A".repeat(80);
    let r = http
        .post(url)
        .bearer_auth(TOKEN)
        .json(&json!({"ops": [
            {"hlc": format!("{now:013}-00000-peer"), "data": good},
            {"hlc": format!("{now:013}-00000-peer"), "data": good},
            {"hlc": "garbage", "data": good},
            {"hlc": format!("{:013}-00000-peer", now + 3_600_000), "data": good},
            {"hlc": format!("{now:013}-00001-peer"), "data": "not base64!"},
            {"hlc": format!("{now:013}-00001-peer"), "data": "QQ=="},
        ]}))
        .send()
        .await
        .unwrap();
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["applied"], 1, "{body}");
    let rejected: Vec<_> = body["rejected"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["index"].as_u64().unwrap())
        .collect();
    assert_eq!(rejected, [2, 3, 4, 5]);

    let mut weak = key.wrap(PASSPHRASE).unwrap();
    weak.kdf.iterations = 0;
    assert!(srv.remote("weak").create_encrypted(weak).await.is_err());
    assert!(!srv.graph_dir("weak").exists());

    let before = srv.remote("main").encrypted_info().await.unwrap();
    let Server { srv: old, dir } = srv;
    old.shutdown();
    old.task.await.unwrap().unwrap();
    let srv = Server {
        srv: synapse_server::start(&config(dir.path())).await.unwrap(),
        dir,
    };
    assert_eq!(srv.remote("main").encrypted_info().await.unwrap(), before);
    assert!(srv.remote("main").ensure_graph().await.is_err());
}

/// After the move nothing goes out in the clear, whatever the settings say: neither to the old
/// graph nor to any other, not even from a second instance of the app on the same graph.
#[tokio::test(flavor = "multi_thread")]
async fn a_moved_graph_does_not_go_back_to_its_old_plaintext_one() {
    let srv = Server::start().await;
    let a = Device::new(srv.cfg("old"), None);
    a.note("Shopping", "bread");
    a.sync().await;
    // Another process with the same graph and the settings it read before the move.
    let graph = Arc::new(Mutex::new(Graph::open(a.dir.path()).unwrap()));
    let second = Device::on(graph, a.dir.clone(), srv.cfg("old"), None);
    second.sync().await;

    let key = srv.create("new").await;
    let moved = a.with(srv.cfg("new"), Some(&key));
    moved.note("Zanzibar", "hunter2-swordfish");
    let needles = ["Zanzibar", "hunter2-swordfish"];
    let other = Server::start().await;
    let elsewhere = a.with(other.cfg("fresh"), None);
    for d in [&second, &a, &elsewhere] {
        assert!(d.refused().await.contains("end-to-end encrypted"));
    }
    assert!(found(&srv.graph_dir("old"), &needles).is_empty());
    assert!(!other.graph_dir("fresh").exists());

    // The refused attempts did not disturb the encrypted sync.
    moved.sync().await;
    second.refused().await;
    moved.sync().await;
    let fresh = Device::new(srv.cfg("new"), Some(&key));
    fresh.sync().await;
    assert_eq!(
        fresh.texts("Zanzibar"),
        Some(vec!["hunter2-swordfish".into()])
    );

    // Only an explicit decision lifts it, and never for the id of the encrypted graph.
    synapse_sync::allow_unencrypted(&a.g()).unwrap();
    a.sync().await;
    assert_eq!(found(&srv.graph_dir("old"), &needles).len(), 2);
    assert!(
        a.with(srv.cfg("new"), None)
            .client
            .sync_once()
            .await
            .is_err()
    );
}

/// A backup is restored and another device writes before this one comes back: the last seq says
/// nothing, only the op at the cursor does.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_backup_is_noticed_even_if_other_devices_wrote_since() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    let b = Device::new(srv.cfg("main"), Some(&key));
    a.note("Before", "1");
    a.sync().await;
    b.sync().await;
    let backup = srv.remote("main").encrypted_info().await.unwrap().unwrap();
    a.note("After", "2");
    a.sync().await;
    let end = srv.remote("main").encrypted_info().await.unwrap().unwrap();

    let db = srv.db("main");
    db.execute("DELETE FROM ops WHERE seq > ?1", [backup.last_seq])
        .unwrap();
    db.execute("UPDATE sqlite_sequence SET seq = ?1", [backup.last_seq])
        .unwrap();
    for i in 0..5 {
        b.note(&format!("From B {i}"), "3");
    }
    b.sync().await;
    let now = srv.remote("main").encrypted_info().await.unwrap().unwrap();
    assert!(now.last_seq > end.last_seq);

    a.sync().await;
    b.sync().await;
    let fresh = Device::new(srv.cfg("main"), Some(&key));
    fresh.sync().await;
    for d in [&a, &b, &fresh] {
        assert_eq!(d.texts("Before"), Some(vec!["1".into()]));
        assert_eq!(d.texts("After"), Some(vec!["2".into()]));
        for i in 0..5 {
            assert_eq!(d.texts(&format!("From B {i}")), Some(vec!["3".into()]));
        }
        assert_eq!(d.client.state().pending_ops, 0);
    }
    // It settles: no op is stored twice, and nobody starts again and again.
    let last = srv.remote("main").encrypted_info().await.unwrap().unwrap();
    for d in [&a, &b, &fresh, &a] {
        d.sync().await;
        assert_eq!(d.client.state().last_pushed, 0);
    }
    assert_eq!(
        srv.remote("main").encrypted_info().await.unwrap().unwrap(),
        last
    );
    let (ops, distinct): (i64, i64) = db
        .query_row("SELECT count(*), count(DISTINCT hlc) FROM ops", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert_eq!(ops, distinct);
}

/// A server cannot fill the disk of the devices.
#[tokio::test(flavor = "multi_thread")]
async fn junk_from_the_server_takes_no_space() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    let hash = a
        .g()
        .put_asset_reader(&b"small"[..], None, None)
        .unwrap()
        .hash;
    a.sync().await;

    let db = srv.db("main");
    let ms = chrono::Utc::now().timestamp_millis();
    for i in 0..300 {
        let hlc = format!("{ms:013}-{i:05}-evil{}", "x".repeat(5_000));
        inject(&db, &hlc, &vec![0; 20_000]);
    }
    let id = key.blob_id(&hash);
    let stored = srv
        .graph_dir("main")
        .join("blobs")
        .join(&id[..2])
        .join(&id[2..]);
    let file = std::fs::File::options().append(true).open(stored).unwrap();
    file.set_len(50_000_000).unwrap();

    let b = Device::new(srv.cfg("main"), Some(&key));
    b.sync().await;
    assert_eq!(b.client.state().quarantined_ops, 300);
    let (rows, bytes): (i64, i64) = b
        .g()
        .conn()
        .query_row(
            "SELECT count(*), sum(length(hlc) + length(payload)) FROM sync_quarantine",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(rows <= 200 && bytes < 100_000, "{rows} rows, {bytes} bytes");
    assert_eq!(b.client.state().failed_blobs, 1);
    let err = b.client.ensure_blob(&hash).await.unwrap_err();
    assert!(err.to_string().contains("larger than"), "{err}");
}

/// A backup is restored and an op that is sent again gets its old place in the log, behind a
/// different one: the op at the cursor is the same, what comes before it is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_restored_log_that_looks_the_same_at_the_cursor_is_noticed() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let device = || Device::new(srv.cfg("main"), Some(&key));
    let (gone, b, c, d) = (device(), device(), device(), device());
    let page = |d: &Device, title: &str| {
        d.g().create_page(NewPage::titled(title)).unwrap();
    };
    page(&b, "Before"); // two ops
    for d in [&b, &c, &gone] {
        d.sync().await;
    }
    let db = srv.db("main");
    let last = || -> (i64, String) {
        db.query_row(
            "SELECT seq, hlc FROM ops ORDER BY seq DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    let backup = last().0;
    page(&b, "From B"); // before B knows of the next one
    for title in ["Lost", "Lost too", "Lost as well"] {
        page(&gone, title);
    }
    gone.sync().await;
    b.sync().await;
    d.sync().await;
    let at_cursor = last();
    assert_eq!(at_cursor.0, backup + 4);

    db.execute("DELETE FROM ops WHERE seq > ?1", [backup])
        .unwrap();
    db.execute("UPDATE sqlite_sequence SET seq = ?1", [backup])
        .unwrap();
    page(&c, "From C");
    c.sync().await;
    // It sends its first ops again: the server ignores them, but uses up their seqs.
    b.sync().await;
    let hlc: String = db
        .query_row("SELECT hlc FROM ops WHERE seq = ?1", [at_cursor.0], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(hlc, at_cursor.1, "the coincidence this test is about");

    d.sync().await;
    c.sync().await;
    for (name, d) in [("b", &b), ("c", &c), ("d", &d)] {
        for title in [
            "Before",
            "Lost",
            "Lost too",
            "Lost as well",
            "From B",
            "From C",
        ] {
            assert!(d.texts(title).is_some(), "{name} lacks {title}");
        }
    }
}

/// The graph moves to a new key while another instance of the app still has the old one.
#[tokio::test(flavor = "multi_thread")]
async fn an_instance_with_the_old_key_does_not_undo_a_move_to_a_new_one() {
    let srv = Server::start().await;
    let old_key = srv.create("n1").await;
    let a = Device::new(srv.cfg("n1"), Some(&old_key));
    a.note("Before", "1");
    a.sync().await;
    let open = || Arc::new(Mutex::new(Graph::open(a.dir.path()).unwrap()));
    let second = Device::on(open(), a.dir.clone(), srv.cfg("n1"), Some(&old_key));
    second.sync().await;

    let new_key = srv.create("n2").await;
    let moved = a.with(srv.cfg("n2"), Some(&new_key));
    let sent = srv.remote("n1").encrypted_info().await.unwrap().unwrap();
    let mark = || synapse_sync::encrypted_only(&a.g()).unwrap();
    for _ in 0..2 {
        second.note("Written after the move", "hunter2");
        let hash = {
            let g = second.g();
            g.put_asset_reader(&b"file"[..], None, None).unwrap().hash
        };
        let err = second.refused().await;
        assert!(err.contains("n2"), "{err}");
        assert_eq!(mark().as_deref(), Some("n2"));
        assert_eq!(
            srv.remote("n1").encrypted_info().await.unwrap().unwrap(),
            sent
        );
        let id = old_key.blob_id(&hash);
        assert!(!srv.graph_dir("n1").join("blobs").join(&id[..2]).exists());
        moved.sync().await;
        let page = second.page("Written after the move");
        second.g().delete_page(page).unwrap();
    }
    // Started again with settings from before the move.
    let mut cfg = SyncConfig::new(srv.cfg("n1"));
    cfg.encryption = Some(old_key.clone());
    let err = SyncClient::new(open(), cfg).err().expect("refused");
    assert!(err.to_string().contains("n2"), "{err}");
    assert_eq!(mark().as_deref(), Some("n2"));
    moved.sync().await;
}

/// A log that lost an op without being cut short, or with one replaced: the devices stop instead
/// of going on with a hole.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_log_is_not_taken_for_a_good_one() {
    let srv = Server::start().await;
    let key = srv.create("main").await;
    let a = Device::new(srv.cfg("main"), Some(&key));
    a.note("One", "1");
    a.note("Two", "2");
    a.sync().await;
    let db = srv.db("main");
    db.execute("UPDATE ops SET data = zeroblob(100) WHERE seq = 2", [])
        .unwrap();
    let b = Device::new(srv.cfg("main"), Some(&key));
    assert!(b.refused().await.contains("damaged"));
    db.execute("DELETE FROM ops WHERE seq = 2", []).unwrap();
    assert!(b.refused().await.contains("damaged"));
    assert!(b.g().list_pages(true, 100, 0).unwrap().is_empty());
}
