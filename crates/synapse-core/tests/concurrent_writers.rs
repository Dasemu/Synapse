//! Two connections to one graph directory (the app and the stdio MCP server share the actor
//! id): whatever this replica ends up with, a replica fed from its op log must agree.

use std::collections::HashSet;
use std::sync::Barrier;
use synapse_core::hlc::encode;
use synapse_core::{BlockId, Graph, NewPage, Op, Placement};

const NOW: i64 = 1_700_000_000_000;

fn open(dir: &std::path::Path) -> Graph {
    let g = Graph::open(dir).unwrap();
    g.set_now(Some(NOW));
    g
}

fn block(g: &Graph) -> BlockId {
    let p = g.create_page(NewPage::titled("Shared")).unwrap();
    g.insert_block(p.id, Placement::LastChildOf(None), "v0")
        .unwrap()
        .id
}

/// Replays the op log into a fresh replica and compares `id`; also checks HLCs are unique and
/// increase along the log.
fn assert_replica_agrees(g: &Graph, id: BlockId) {
    let dir = tempfile::tempdir().unwrap();
    let replica = Graph::open(dir.path()).unwrap();
    let ops = g.ops_since(0, u32::MAX).unwrap();
    for r in &ops {
        replica.apply_remote(&r.hlc, &r.op).unwrap();
    }
    assert_eq!(
        replica.get_block(id).unwrap().map(|b| b.content),
        g.get_block(id).unwrap().map(|b| b.content),
        "replica diverged"
    );
    let own: Vec<_> = ops
        .iter()
        .map(|r| &r.hlc)
        .filter(|h| h.ends_with(g.actor()))
        .collect();
    assert_eq!(own.iter().collect::<HashSet<_>>().len(), own.len());
    assert!(own.is_sorted(), "local HLCs go backwards");
}

#[test]
fn a_second_connection_never_reuses_or_undercuts_a_clock_value() {
    let dir = tempfile::tempdir().unwrap();
    let app = open(dir.path());
    let id = block(&app);
    let mcp = open(dir.path());
    for i in 0..5 {
        mcp.update_block(id, &format!("mcp {i}")).unwrap();
    }
    // The app's clock never saw those writes.
    app.update_block(id, "app").unwrap();
    assert_replica_agrees(&app, id);
    mcp.update_block(id, "mcp again").unwrap();
    assert_replica_agrees(&app, id);
}

#[test]
fn reopening_resumes_from_the_highest_clock_not_the_last_logged() {
    let dir = tempfile::tempdir().unwrap();
    let app = open(dir.path());
    let id = block(&app);
    let mut b = app.get_block(id).unwrap().unwrap();
    b.content = "from a fast clock".into();
    app.apply_remote(
        &encode(NOW + 60_000, 0, "fast"),
        &Op::UpsertBlock { block: b },
    )
    .unwrap();
    // A late op with an older clock is the last row of the log.
    app.apply_remote(
        &encode(NOW - 60_000, 0, "slow"),
        &Op::DeleteBlock {
            id: synapse_core::new_id(),
        },
    )
    .unwrap();
    drop(app);
    let app = open(dir.path());
    app.update_block(id, "after restart").unwrap();
    assert_replica_agrees(&app, id);
}

#[test]
fn parallel_writers_converge() {
    let dir = tempfile::tempdir().unwrap();
    let app = open(dir.path());
    let id = block(&app);
    let ready = Barrier::new(2);
    std::thread::scope(|s| {
        for who in ["app", "mcp"] {
            let (dir, ready) = (dir.path(), &ready);
            s.spawn(move || {
                let g = open(dir);
                ready.wait();
                for i in 0..100 {
                    g.update_block(id, &format!("{who} {i}")).unwrap();
                }
            });
        }
    });
    assert_replica_agrees(&app, id);
}
