use synapse_core::{
    BlockId, Graph, HubConversion, NewPage, Op, PageId, Placement, UndoOutcome, UndoStep,
};

const T0: i64 = 1_790_000_000_000;

struct Env {
    _dir: tempfile::TempDir,
    g: Graph,
    now: std::cell::Cell<i64>,
}

impl std::ops::Deref for Env {
    type Target = Graph;
    fn deref(&self) -> &Graph {
        &self.g
    }
}

impl Env {
    /// Lets enough time pass for typing not to join.
    fn pause(&self) {
        self.wait(10_000);
    }
    fn wait(&self, ms: i64) {
        self.now.set(self.now.get() + ms);
        self.g.set_now(Some(self.now.get()));
    }
}

fn graph() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    g.set_now(Some(T0));
    g.enable_undo(100);
    Env {
        _dir: dir,
        g,
        now: std::cell::Cell::new(T0),
    }
}

fn add(g: &Graph, page: PageId, parent: Option<BlockId>, text: &str) -> BlockId {
    g.insert_block(page, Placement::LastChildOf(parent), text)
        .unwrap()
        .id
}

fn shape(g: &Graph, page: PageId) -> Vec<(usize, String)> {
    g.page_tree(page)
        .unwrap()
        .into_iter()
        .map(|(d, b)| (d, b.content))
        .collect()
}

fn done(r: synapse_core::Result<UndoOutcome>) -> UndoStep {
    match r.unwrap() {
        UndoOutcome::Done(s) => s,
        o => panic!("expected a step, got {o:?}"),
    }
}

fn replay(from: &Graph, after: i64, to: &Graph) {
    for r in from.ops_since(after, 100_000).unwrap() {
        to.apply_remote(&r.hlc, &r.op).unwrap();
    }
}

/// Everything that syncs, without the fields undo does not restore.
fn content(g: &Graph) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in g.list_pages(true, 1000, 0).unwrap() {
        out.push(format!(
            "{} {:?} {} {:?} {:?} {:?} {:?} {:?}",
            p.title,
            p.kind,
            p.description,
            p.hubs,
            p.tags,
            p.types,
            p.properties,
            g.aliases_of(p.id).unwrap()
        ));
        for (d, b) in g.page_tree(p.id).unwrap() {
            out.push(format!("{} {d} {} {:?}", p.title, b.content, b.properties));
        }
    }
    out.sort();
    out
}

#[test]
fn off_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    g.create_page(NewPage::titled("P")).unwrap();
    assert!(!g.can_undo());
    assert_eq!(g.undo().unwrap(), UndoOutcome::Nothing);
}

#[test]
fn every_kind_of_edit_goes_back_and_forth_and_syncs() {
    let g = graph();
    let replica = graph();
    let mut states = vec![];
    let mut snap = |g: &Graph| {
        states.push(content(g));
        g.set_now(Some(g.now_ms() + 10_000));
    };
    g.today_journal().unwrap();
    snap(&g);
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    snap(&g);
    let a = add(&g, p, None, "a");
    snap(&g);
    let b = add(&g, p, Some(a), "b [[Linked]]");
    snap(&g);
    let c = add(&g, p, Some(b), "c");
    snap(&g);
    g.update_block(c, "c edited").unwrap();
    snap(&g);
    g.move_block(c, p, Placement::Before(a)).unwrap();
    snap(&g);
    let hub = g.create_hub("Hub", "desc").unwrap().id;
    snap(&g);
    g.add_to_hub(p, hub).unwrap();
    snap(&g);
    g.set_page_tags(p, vec!["x".into(), "y".into()]).unwrap();
    snap(&g);
    g.set_page_type(p, Some("persona")).unwrap();
    snap(&g);
    g.rename_tag("x", "z").unwrap();
    snap(&g);
    g.set_alias("Alias", Some(p)).unwrap();
    snap(&g);
    let linked = g.page_by_title("Linked").unwrap().unwrap().id;
    g.rename_page(linked, "Renamed").unwrap();
    snap(&g);
    let q = g.create_page(NewPage::titled("Q")).unwrap().id;
    snap(&g);
    g.move_block(a, q, Placement::LastChildOf(None)).unwrap();
    snap(&g);
    g.delete_block(b).unwrap();
    snap(&g);
    g.delete_page(p).unwrap();
    snap(&g);
    g.convert_to_hub(
        q,
        &HubConversion {
            title: "Q hub".into(),
            description: "d".into(),
            members: vec![linked],
            keep_outline_as: Some("Q notes".into()),
        },
    )
    .unwrap();
    snap(&g);
    g.delete_page(hub).unwrap();
    snap(&g);
    g.convert_to_note(q).unwrap();
    snap(&g);

    replay(&g, 0, &replica);
    assert_eq!(content(&replica), *states.last().unwrap());
    for round in 0..2 {
        for (i, want) in states.iter().enumerate().rev().skip(1) {
            let seq = g.last_seq().unwrap();
            done(g.undo());
            assert_eq!(content(&g), *want, "round {round}: undo to {i}");
            replay(&g, seq, &replica);
            assert_eq!(
                content(&replica),
                *want,
                "round {round}: synced undo to {i}"
            );
        }
        assert_eq!(g.undo().unwrap(), UndoOutcome::Nothing);
        for (i, want) in states.iter().enumerate().skip(1) {
            let seq = g.last_seq().unwrap();
            done(g.redo());
            assert_eq!(content(&g), *want, "round {round}: redo to {i}");
            replay(&g, seq, &replica);
            assert_eq!(
                content(&replica),
                *want,
                "round {round}: synced redo to {i}"
            );
        }
        assert_eq!(g.redo().unwrap(), UndoOutcome::Nothing);
    }
}

#[test]
fn undo_appends_ops_and_reports_where() {
    let g = graph();
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let b = add(&g, p, None, "old");
    g.pause();
    g.update_block(b, "new").unwrap();
    let before = g.ops_since(0, 1000).unwrap();
    let step = done(g.undo());
    assert_eq!((step.page, step.block), (Some(p), Some(b)));
    let after = g.ops_since(0, 1000).unwrap();
    assert_eq!(after[..before.len()], before[..], "log never rewritten");
    assert_eq!(after.len(), before.len() + 1);
    assert!(
        matches!(&after.last().unwrap().op, Op::UpsertBlock { block } if block.content == "old")
    );
    done(g.undo());
    assert_eq!(done(g.undo()).deleted, vec![p]);
}

#[test]
fn typing_coalesces_until_a_pause() {
    let g = graph();
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let b = add(&g, p, None, "");
    g.pause();
    for t in ["h", "he", "hello"] {
        g.update_block(b, t).unwrap();
        g.wait(500);
    }
    g.pause();
    g.update_block(b, "hello world").unwrap();
    let text = || g.get_block(b).unwrap().unwrap().content;
    done(g.undo());
    assert_eq!(text(), "hello");
    // Typing right after an undo is a new step, and drops the redo.
    g.update_block(b, "hello!").unwrap();
    assert!(!g.can_redo());
    done(g.undo());
    assert_eq!(text(), "hello");
    done(g.undo());
    assert_eq!(text(), "");
    // Typing that ends where it began leaves no step behind.
    g.pause();
    g.update_block(b, "/x").unwrap();
    g.update_block(b, "").unwrap();
    done(g.undo());
    assert!(g.get_block(b).unwrap().is_none(), "undid the insertion");
}

#[test]
fn folding_is_not_a_step_and_does_not_get_in_the_way() {
    let g = graph();
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let a = add(&g, p, None, "a");
    let b = add(&g, p, Some(a), "b");
    g.pause();
    g.update_block(a, "a2").unwrap();
    g.set_collapsed(a, true).unwrap();
    done(g.undo());
    let block = g.get_block(a).unwrap().unwrap();
    assert_eq!((block.content.as_str(), block.collapsed), ("a", true));
    g.set_collapsed(a, false).unwrap();
    assert!(g.can_redo(), "folding keeps the redo");
    done(g.redo());
    assert_eq!(g.get_block(a).unwrap().unwrap().content, "a2");
    done(g.undo());
    done(g.undo());
    assert!(g.get_block(b).unwrap().is_none());
}

#[test]
fn someone_elses_change_wins() {
    let (g, other) = (graph(), graph());
    other.wait(60_000);
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let a = add(&g, p, None, "a");
    let b = add(&g, p, None, "b");
    g.pause();
    g.update_block(a, "a2").unwrap();
    g.update_block(b, "b2").unwrap();
    replay(&g, 0, &other);
    let seq = other.last_seq().unwrap();
    other.update_block(b, "theirs").unwrap();
    replay(&other, seq, &g);

    let ops = g.last_seq().unwrap();
    assert_eq!(g.undo().unwrap(), UndoOutcome::Conflict);
    assert_eq!(g.last_seq().unwrap(), ops, "nothing written");
    assert_eq!(g.get_block(b).unwrap().unwrap().content, "theirs");
    done(g.undo());
    assert_eq!(g.get_block(a).unwrap().unwrap().content, "a");
}

#[test]
fn undoing_a_creation_never_drops_foreign_content() {
    let (g, other) = (graph(), graph());
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let a = add(&g, p, None, "a");
    replay(&g, 0, &other);
    let seq = other.last_seq().unwrap();
    add(&other, p, Some(a), "their child");
    replay(&other, seq, &g);
    assert_eq!(g.undo().unwrap(), UndoOutcome::Conflict);
    assert_eq!(g.undo().unwrap(), UndoOutcome::Conflict);
    assert_eq!(shape(&g, p).len(), 2);
}

#[test]
fn restoring_under_a_deleted_parent_or_a_taken_title_is_a_conflict() {
    let (g, other) = (graph(), graph());
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let a = add(&g, p, None, "a");
    let b = add(&g, p, Some(a), "b");
    g.delete_block(b).unwrap();
    replay(&g, 0, &other);
    let seq = other.last_seq().unwrap();
    other.delete_block(a).unwrap();
    replay(&other, seq, &g);
    assert_eq!(g.undo().unwrap(), UndoOutcome::Conflict);

    let q = g.create_page(NewPage::titled("Q")).unwrap().id;
    g.delete_page(q).unwrap();
    other.create_page(NewPage::titled("q")).unwrap();
    replay(&other, seq, &g);
    assert_eq!(g.undo().unwrap(), UndoOutcome::Conflict);
    assert_eq!(g.page_by_title("Q").unwrap().unwrap().title, "q");
}

#[test]
fn pages_created_by_a_link_go_only_while_untouched() {
    let g = graph();
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let b = add(&g, p, None, "");
    g.pause();
    g.update_block(b, "[[One]]").unwrap();
    let step = done(g.undo());
    assert!(g.page_by_title("One").unwrap().is_none());
    assert_eq!((step.page, step.deleted.len()), (Some(p), 1));
    done(g.redo());
    let one = g.page_by_title("One").unwrap().unwrap().id;
    g.without_undo(|g| add(g, one, None, "content"));
    done(g.undo());
    assert_eq!(g.get_block(b).unwrap().unwrap().content, "");
    assert_eq!(shape(&g, one).len(), 1, "the page stays with its content");
}

#[test]
fn paused_writes_and_failed_transactions_are_not_recorded() {
    let g = graph();
    let p = g.without_undo(|g| {
        let p = g.create_page(NewPage::titled("Imported")).unwrap().id;
        add(g, p, None, "x");
        p
    });
    assert!(!g.can_undo());
    let r: synapse_core::Result<()> = g.transaction(|g| {
        add(g, p, None, "gone");
        Err(synapse_core::Error::Invalid("no".into()))
    });
    assert!(r.is_err() && !g.can_undo());
    // An inner rollback only forgets its own part.
    g.transaction(|g| {
        add(g, p, None, "kept");
        let _ = g.transaction(|g| -> synapse_core::Result<()> {
            add(g, p, None, "gone");
            Err(synapse_core::Error::Invalid("no".into()))
        });
        Ok(())
    })
    .unwrap();
    assert_eq!(shape(&g, p).len(), 2);
    done(g.undo());
    assert_eq!(shape(&g, p).len(), 1);
    assert!(!g.can_undo());
}

#[test]
fn joined_operations_are_one_step() {
    let g = graph();
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    let a = add(&g, p, None, "ab");
    g.pause();
    // Even right after typing in the same block.
    g.update_block(a, "abc").unwrap();
    g.undo_group_begin().unwrap();
    g.update_block(a, "a").unwrap();
    g.insert_block(p, Placement::After(a), "bc").unwrap();
    g.undo_group_end().unwrap();
    done(g.undo());
    assert_eq!(shape(&g, p), vec![(0, "abc".into())]);
    done(g.redo());
    assert_eq!(shape(&g, p), vec![(0, "a".into()), (0, "bc".into())]);
    for want in ["abc", "ab"] {
        done(g.undo());
        assert_eq!(shape(&g, p), vec![(0, want.into())]);
    }
    // A group around each save still lets typing coalesce.
    g.pause();
    for t in ["x", "xy"] {
        g.undo_group_begin().unwrap();
        g.update_block(a, t).unwrap();
        g.undo_group_end().unwrap();
    }
    done(g.undo());
    assert_eq!(shape(&g, p), vec![(0, "ab".into())]);
}

#[test]
fn the_history_is_bounded() {
    let g = graph();
    g.enable_undo(3);
    let p = g.create_page(NewPage::titled("P")).unwrap().id;
    for i in 0..5 {
        add(&g, p, None, &i.to_string());
    }
    for _ in 0..3 {
        done(g.undo());
    }
    assert_eq!(g.undo().unwrap(), UndoOutcome::Nothing);
    assert_eq!(shape(&g, p).len(), 2);
}

#[test]
fn undoing_the_icon_of_a_suggested_type_keeps_the_suggestion() {
    let g = graph();
    g.set_type_icon("persona", Some("👤")).unwrap();
    g.create_type("mine").unwrap();
    done(g.undo());
    done(g.undo());
    let names: Vec<(String, Option<String>)> = g
        .type_catalog()
        .unwrap()
        .into_iter()
        .map(|t| (t.name, t.icon))
        .collect();
    assert!(names.contains(&("persona".into(), None)));
    assert!(names.iter().all(|(n, _)| n != "mine"));
}
