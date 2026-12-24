use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use synapse_core::Placement;
use synapse_ffi::api::graph::SynapseGraph;
use synapse_ffi::api::history::HistoryService;
use synapse_ffi::api::undo::UndoStatus;

fn setup() -> (tempfile::TempDir, SynapseGraph, HistoryService) {
    let dir = tempfile::tempdir().unwrap();
    let g = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
    let h = HistoryService::open(&g).unwrap();
    (dir, g, h)
}

fn add(g: &SynapseGraph, title: &str, block: &str) {
    let shared = g.shared();
    let graph = shared.lock().unwrap();
    let p = graph.ensure_page(title, None).unwrap();
    graph
        .insert_block(p.id, Placement::LastChildOf(None), block)
        .unwrap();
}

#[test]
fn snapshot_history_and_restore() {
    let (_d, g, h) = setup();
    add(&g, "Notes", "first");
    let s1 = h.snapshot().unwrap().unwrap();
    assert!(h.snapshot().unwrap().is_none());
    add(&g, "Notes", "second");
    add(&g, "Other", "o");
    let s2 = h.snapshot().unwrap().unwrap();
    assert_eq!(h.snapshots(10).unwrap().len(), 2);

    let versions = h.page_history("Notes".into()).unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].snapshot.id, s2.id);
    let diff = h.diff_page("Notes".into(), s2.id.clone()).unwrap();
    assert!(diff.contains("+- second"), "{diff}");
    let first = h.diff_page("Notes".into(), s1.id.clone()).unwrap();
    assert!(first.contains("+- first"), "{first}");

    add(&g, "Notes", "third");
    h.restore_page("Notes".into(), s1.id.clone()).unwrap();
    assert_eq!(
        h.page_at("HEAD".into(), "Notes".into()).unwrap().unwrap(),
        "- first\n- second\n- third\n",
        "the state before the restore is kept"
    );
    let text = || {
        let p = g.page_by_title("Notes".into()).unwrap().unwrap();
        p.blocks
            .iter()
            .map(|b| b.content.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(text(), ["first"]);

    h.restore_graph(s2.id).unwrap();
    assert_eq!(text(), ["first", "second"]);
}

#[test]
fn maybe_snapshot_follows_the_policy() {
    let (_d, g, h) = setup();
    add(&g, "A", "a");
    assert!(h.maybe_snapshot(300, 3600, 0).unwrap().is_some());
    add(&g, "A", "b");
    assert!(h.maybe_snapshot(300, 3600, 0).unwrap().is_none());
    assert!(h.maybe_snapshot(0, 0, 0).unwrap().is_some());
}

#[test]
fn a_snapshot_does_not_wait_for_the_graph_lock() {
    let (_d, g, h) = setup();
    add(&g, "A", "a");
    let shared = g.shared();
    let held = shared.lock().unwrap();
    assert!(h.snapshot().unwrap().is_some());
    drop(held);
}

#[test]
fn push_rejects_credentials_in_the_url_and_bad_branches() {
    let (_d, g, h) = setup();
    add(&g, "A", "a");
    h.snapshot().unwrap();
    let push = |url: &str, branch: &str| {
        h.push(url.into(), branch.into(), String::new(), None)
            .err()
            .unwrap()
            .to_string()
    };
    assert!(push("https://me:secret@example.com/r.git", "main").contains("fields"));
    assert!(push("https://example.com/r.git", "a b").contains("branch"));
    assert!(push("git@example.com:r.git", "main").contains("http"));
}

/// Timings on a generated graph:
/// `cargo test --release --workspace --test history -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark"]
fn bench_large_graph() {
    let (_d, g, h) = setup();
    let (pages, blocks) = (5_000, 20);
    {
        let shared = g.shared();
        let graph = shared.lock().unwrap();
        graph
            .transaction(|graph| {
                for i in 0..pages {
                    let p = graph.ensure_page(&format!("Page {i}"), None)?;
                    for j in 0..blocks {
                        graph.insert_block(
                            p.id,
                            Placement::LastChildOf(None),
                            &format!("block {j} of page {i} [[Page {}]]", (i + j) % pages),
                        )?;
                    }
                }
                Ok(())
            })
            .unwrap();
    }
    // Types into one page while `f` runs; returns its duration and the slowest write.
    let typing = |name: &str, f: &dyn Fn()| {
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            let writer = s.spawn(|| {
                let mut worst = Duration::ZERO;
                while !stop.load(Ordering::Relaxed) {
                    let start = Instant::now();
                    add(&g, "Typing", "x");
                    worst = worst.max(start.elapsed());
                    std::thread::sleep(Duration::from_millis(5));
                }
                worst
            });
            let start = Instant::now();
            f();
            let took = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            let worst = writer.join().unwrap();
            println!("{name}: {took:?}, slowest write meanwhile {worst:?}");
        });
    };
    println!("{pages} pages, {} blocks", pages * blocks);
    typing("idle (baseline, 1 s)", &|| {
        std::thread::sleep(Duration::from_secs(1))
    });
    typing("first snapshot", &|| {
        h.snapshot().unwrap().unwrap();
    });
    // Pages touched just before a snapshot are checked again by the next one; let that pass.
    std::thread::sleep(Duration::from_secs(12));
    h.snapshot().unwrap();
    std::thread::sleep(Duration::from_secs(12));
    add(&g, "Page 3", "edit");
    typing("incremental snapshot", &|| {
        h.snapshot().unwrap();
    });
    typing("page history", &|| {
        h.page_history("Page 7".into()).unwrap();
    });
    let first = h.snapshots(100).unwrap().pop().unwrap();
    typing("restore one page", &|| {
        h.restore_page("Page 7".into(), first.id.clone()).unwrap();
    });
    typing("restore graph", &|| {
        h.restore_graph(first.id.clone()).unwrap();
    });
}

#[test]
fn undo_skips_a_restore() {
    let (_d, g, h) = setup();
    add(&g, "Notes", "first");
    let s1 = h.snapshot().unwrap().unwrap();
    add(&g, "Notes", "second");
    add(&g, "Other", "typed later");
    h.restore_page("Notes".into(), s1.id).unwrap();

    // Undoes the last edit, not the restore.
    assert!(matches!(g.undo().unwrap().status, UndoStatus::Done));
    let blocks = |title: &str| {
        let p = g.page_by_title(title.into()).unwrap().unwrap();
        p.blocks.into_iter().map(|b| b.content).collect::<Vec<_>>()
    };
    assert!(blocks("Other").is_empty());
    assert_eq!(blocks("Notes"), ["first"]);
}
