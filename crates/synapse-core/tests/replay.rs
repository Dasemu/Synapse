//! Applying ops again must change nothing: a device that starts syncing from zero gets the whole
//! log of the server, which its own state already accounts for.

use synapse_core::{BlockId, Graph, NewPage, Op, PageId, Placement};

struct Replica {
    g: Graph,
    pushed: i64,
    pulled: i64,
    _dir: tempfile::TempDir,
}

impl Replica {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            g: Graph::open(dir.path()).unwrap(),
            pushed: 0,
            pulled: 0,
            _dir: dir,
        }
    }

    /// As the sync client does: own ops up, the ops of the others down.
    fn sync(&mut self, server: &Graph) {
        for r in log(&self.g, self.pushed) {
            if r.1.ends_with(self.g.actor()) {
                server.apply_remote(&r.1, &r.2).unwrap();
            }
        }
        // Not later: pulling may make ops of its own (a title that is taken).
        self.pushed = self.g.last_seq().unwrap();
        for r in log(server, self.pulled) {
            if !r.1.ends_with(self.g.actor()) {
                self.g.apply_remote(&r.1, &r.2).unwrap();
            }
        }
        self.pulled = server.last_seq().unwrap();
    }

    fn page(&self, title: &str) -> PageId {
        self.g.create_page(NewPage::titled(title)).unwrap().id
    }

    fn block(&self, page: PageId, text: &str) -> BlockId {
        let at = Placement::LastChildOf(None);
        self.g.insert_block(page, at, text).unwrap().id
    }
}

fn log(g: &Graph, after: i64) -> Vec<(i64, String, Op)> {
    let recs = g.ops_since(after, 1_000_000).unwrap();
    recs.into_iter().map(|r| (r.seq, r.hlc, r.op)).collect()
}

/// Every row of every table with content.
fn state(g: &Graph) -> Vec<String> {
    let mut all = Vec::new();
    for table in [
        "pages",
        "blocks",
        "aliases",
        "refs",
        "block_refs",
        "page_tags",
        "page_hubs",
        "assets",
        "type_defs",
        "module_data",
    ] {
        let mut st = g.conn().prepare(&format!("SELECT * FROM {table}")).unwrap();
        let n = st.column_count();
        let mut rows = st.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let row: Vec<_> = (0..n)
                .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                .collect();
            all.push(format!("{table}: {}", row.join(", ")));
        }
    }
    all.sort();
    all
}

/// The state before and after `g` gets the log of `from` again.
fn replay(g: &Graph, from: &Graph) {
    let before = state(g);
    for (_, hlc, op) in log(from, 0) {
        let applied = g.apply_remote(&hlc, &op).unwrap();
        // One that lost to an edit may be noted now that the block is gone anyway.
        let deletion = matches!(op, Op::DeleteBlock { .. });
        assert!(!applied || deletion, "applied again: {op:?}");
    }
    assert_eq!(state(g), before);
}

#[test]
fn aliases_of_a_deleted_page_stay_deleted() {
    let (server, mut a, mut b) = (Replica::new().g, Replica::new(), Replica::new());
    let page = a.page("Recipes");
    a.g.set_alias("cooking", Some(page)).unwrap();
    a.sync(&server);
    b.sync(&server);
    b.g.delete_page(page).unwrap();
    b.sync(&server);
    a.sync(&server);
    for g in [&a.g, &b.g, &server] {
        assert!(g.page_by_title("cooking").unwrap().is_none());
        replay(g, &server);
        replay(g, &a.g);
    }
}

#[test]
fn an_alias_that_lost_to_a_title_stays_away() {
    let (server, mut a, mut b) = (Replica::new().g, Replica::new(), Replica::new());
    let page = a.page("Recipes");
    a.g.set_alias("Cooking", Some(page)).unwrap();
    a.sync(&server);
    b.page("Cooking");
    b.sync(&server);
    a.sync(&server);
    for g in [&a.g, &server] {
        assert!(g.aliases_of(page).unwrap().is_empty());
        replay(g, &server);
        replay(g, &a.g);
    }
}

#[test]
fn blocks_edited_after_their_page_was_deleted_elsewhere_stay_deleted() {
    let (server, mut a, mut b) = (Replica::new().g, Replica::new(), Replica::new());
    let page = a.page("Recipes");
    let block = a.block(page, "soup");
    a.sync(&server);
    b.sync(&server);
    b.g.delete_page(page).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(3));
    a.g.update_block(block, "tomato soup").unwrap();
    a.sync(&server);
    b.sync(&server);
    a.sync(&server);
    assert!(a.g.get_block(block).unwrap().is_none());
    for g in [&a.g, &b.g, &server] {
        replay(g, &server);
        replay(g, &a.g);
    }
}

/// An op that lost when it came is not in the log, but does not win later either.
#[test]
fn an_op_that_lost_does_not_apply_once_the_winner_is_deleted() {
    let (server, mut a, mut b) = (Replica::new().g, Replica::new(), Replica::new());
    let page = a.page("Recipes");
    let block = a.block(page, "soup");
    a.sync(&server);
    b.sync(&server);
    let wait = || std::thread::sleep(std::time::Duration::from_millis(3));
    let c = {
        let mut c = Replica::new();
        c.sync(&server);
        c.g.delete_page(page).unwrap();
        c
    };
    wait();
    b.g.update_block(block, "loses").unwrap();
    b.g.set_alias("cooking", Some(page)).unwrap();
    wait();
    a.g.update_block(block, "wins").unwrap();
    a.g.set_alias("cooking", Some(page)).unwrap();
    let lost = log(&b.g, b.pushed);
    for (_, hlc, op) in &lost {
        assert!(!a.g.apply_remote(hlc, op).unwrap() || matches!(op, Op::UpsertPage { .. }));
    }
    for (_, hlc, op) in log(&c.g, c.pushed) {
        // The page was touched later, so this alone would not delete it.
        a.g.apply_remote(&hlc, &op).unwrap();
    }
    a.g.delete_page(page).unwrap();
    let before = state(&a.g);
    for (_, hlc, op) in &lost {
        a.g.apply_remote(hlc, op).unwrap();
    }
    assert_eq!(state(&a.g), before);
}

/// Three devices that change the same few things and sync now and then.
#[test]
fn replaying_everything_changes_nothing() {
    for seed in 1..=40u64 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut rnd = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as usize % n
        };
        let server = Replica::new().g;
        let mut devices = [Replica::new(), Replica::new(), Replica::new()];
        for step in 0..80 {
            let d = &mut devices[rnd(3)];
            let pages = d.g.list_pages(false, 100, 0).unwrap();
            let page = (!pages.is_empty()).then(|| pages[rnd(pages.len().max(1))].id);
            let blocks: Vec<BlockId> = page.map_or(Vec::new(), |p| {
                let tree = d.g.page_tree(p).unwrap();
                tree.into_iter().map(|(_, b)| b.id).collect()
            });
            let name = format!("name {}", rnd(6));
            // Some are refused, for example a title that is taken: nothing to do then.
            match (rnd(10), page) {
                (0 | 1, _) | (_, None) => drop(d.g.create_page(NewPage::titled(&name))),
                (2, Some(p)) => drop(d.g.rename_page(p, &name)),
                (3, Some(p)) => drop(d.g.set_alias(&name, Some(p))),
                (4, _) => drop(d.g.set_alias(&name, None)),
                (5, Some(p)) => d.g.delete_page(p).unwrap(),
                (6, Some(p)) => drop(d.block(p, &format!("[[{name}]] {step}"))),
                (7, _) if !blocks.is_empty() => {
                    let b = blocks[rnd(blocks.len())];
                    d.g.update_block(b, &format!("edited {step}")).unwrap();
                }
                (8, _) if !blocks.is_empty() => {
                    d.g.delete_block(blocks[rnd(blocks.len())]).unwrap();
                }
                _ => d.sync(&server),
            }
        }
        // Resolving title conflicts makes more ops: until there are none.
        for round in 0.. {
            assert!(round < 20, "seed {seed} does not settle");
            let last = server.last_seq().unwrap();
            devices.iter_mut().for_each(|d| d.sync(&server));
            if server.last_seq().unwrap() == last && round > 1 {
                break;
            }
        }
        eprintln!("seed {seed}");
        for d in &devices {
            replay(&d.g, &server);
            replay(&server, &d.g);
        }
    }
}

/// Two devices write at the same place while apart: the blocks get the same position.
#[test]
fn blocks_written_at_the_same_place_have_one_order() {
    let (server, mut a, mut b) = (Replica::new().g, Replica::new(), Replica::new());
    let page = a.page("Recipes");
    a.block(page, "soup");
    a.sync(&server);
    b.sync(&server);
    a.block(page, "from A");
    b.block(page, "from B");
    for d in [&mut a, &mut b] {
        d.sync(&server);
    }
    a.sync(&server);
    let texts = |g: &Graph| -> Vec<String> {
        let tree = g.page_tree(page).unwrap();
        tree.into_iter().map(|(_, b)| b.content).collect()
    };
    assert_eq!(texts(&a.g), texts(&b.g));
    assert_eq!(texts(&a.g), texts(&server));
}
