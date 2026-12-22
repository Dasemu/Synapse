//! Two graphs driven through the FFI sync service against the real server router.

use std::time::{Duration, Instant};
use synapse_ffi::api::dto::{Place, PlaceKind};
use synapse_ffi::api::graph::SynapseGraph;
use synapse_ffi::api::sync::{SyncPhase, SyncService};
use synapse_server::{Config, RunningServer};

const TOKEN: &str = "test-token-0123456789abcdef";

struct Device {
    graph: SynapseGraph,
    sync: SyncService,
    _dir: tempfile::TempDir,
}

fn device() -> Device {
    let dir = tempfile::tempdir().unwrap();
    let graph = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
    let sync = SyncService::open(&graph);
    Device {
        graph,
        sync,
        _dir: dir,
    }
}

impl Device {
    fn texts(&self, title: &str) -> Vec<String> {
        match self.graph.page_by_title(title.into()).unwrap() {
            Some(p) => p.blocks.into_iter().map(|b| b.content).collect(),
            None => Vec::new(),
        }
    }

    fn block(&self, page: &str, text: &str) -> String {
        let id = self.graph.open_page(page.into()).unwrap().page.id;
        let end = Place {
            kind: PlaceKind::LastChildOf,
            anchor: None,
        };
        self.graph.insert_block(id, end, text.into()).unwrap().id
    }
}

fn server() -> (tokio::runtime::Runtime, RunningServer, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let cfg = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: dir.path().join("data"),
        auth_tokens: vec![TOKEN.into()],
        update_token: None,
        update_script: "/nonexistent".into(),
        max_clock_skew: Duration::from_secs(600),
        mcp: None,
    };
    let server = rt.block_on(synapse_server::start(&cfg)).unwrap();
    (rt, server, dir)
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(30), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn edits_and_blobs_cross_both_ways() {
    let (_rt, server, _data) = server();
    let url = format!("http://{}", server.addr);
    let (a, b) = (device(), device());

    assert!(
        a.sync
            .test(url.clone(), "main".into(), "wrong".into())
            .is_err()
    );
    // Testing does not create the graph.
    for _ in 0..2 {
        assert!(
            !a.sync
                .test(url.clone(), "main".into(), TOKEN.into())
                .unwrap()
        );
    }

    a.block("From A", "written on A");
    let first = a.graph.put_asset_bytes(vec![1; 100_000], None, None).unwrap();
    for d in [&a, &b] {
        d.sync
            .connect(url.clone(), "main".into(), TOKEN.into())
            .unwrap();
    }
    a.sync.sync_now().unwrap();
    b.sync.sync_now().unwrap();
    assert_eq!(b.texts("From A"), ["written on A"]);
    assert!(b.graph.asset_path(first.hash).is_some());
    assert!(b.sync.status().remote_changes > 0);
    assert!(a.sync.test(url.clone(), "main".into(), TOKEN.into()).unwrap());

    // The other way round, through the background loop alone (trigger + server events).
    let before = a.sync.status().remote_changes;
    let second = b.graph.put_asset_bytes(vec![2; 100_000], None, None).unwrap();
    b.block("From B", "written on B");
    b.sync.trigger();
    wait_for("A to receive B's edit and blob", || {
        a.texts("From B") == ["written on B"]
            && a.graph.asset_path(second.hash.clone()).is_some()
            && a.sync.status().remote_changes > before
    });
    wait_for("B to settle", || {
        let s = b.sync.status();
        s.phase == SyncPhase::Idle && s.pending_ops == 0
    });

    // Reconnecting keeps the cursors and picks up what was written while disconnected.
    a.sync.disconnect();
    assert_eq!(a.sync.status().phase, SyncPhase::Off);
    b.block("Later", "while A was away");
    b.sync.sync_now().unwrap();
    a.sync.connect(url, "main".into(), TOKEN.into()).unwrap();
    a.sync.sync_now().unwrap();
    assert_eq!(a.texts("Later"), ["while A was away"]);
    server.shutdown();
}
