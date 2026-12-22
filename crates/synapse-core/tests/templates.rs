use chrono::{Local, NaiveDate, TimeZone};
use synapse_core::{
    BlockId, Graph, NewPage, PageId, Placement, TemplateKind, UndoOutcome, journal_title,
};

fn ms(d: u32, h: u32, m: u32) -> i64 {
    Local
        .with_ymd_and_hms(2026, 12, d, h, m, 0)
        .unwrap()
        .timestamp_millis()
}

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn graph(now: i64) -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    g.set_now(Some(now));
    (dir, g)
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

fn sync(from: &Graph, to: &Graph) {
    for r in from.ops_since(0, 100_000).unwrap() {
        to.apply_remote(&r.hlc, &r.op).unwrap();
    }
}

#[test]
fn page_and_block_templates_insert_with_variables() {
    let (_d, g) = graph(ms(22, 9, 5));
    g.enable_undo(10);
    let t = g.create_page(NewPage::titled("Meeting")).unwrap().id;
    let root = add(&g, t, None, "{{title}} on [[{{date}}]]");
    add(&g, t, Some(root), "at {{time}}");
    add(&g, t, None, "after [[{{yesterday}}]]");
    assert!(g.page_by_title("{{date}}").unwrap().is_none());
    g.set_page_template(t, true).unwrap();
    let host = g.create_page(NewPage::titled("Host")).unwrap().id;
    let label = add(&g, host, None, "template:: Steps");
    add(&g, host, Some(label), "one");
    let own = add(&g, host, None, "Header\ntemplate:: With text");
    add(&g, host, Some(own), "two");

    let list = g.templates().unwrap();
    let names: Vec<_> = list.iter().map(|t| (t.name.as_str(), t.kind)).collect();
    assert_eq!(
        names,
        [
            ("Meeting", TemplateKind::Page),
            ("Steps", TemplateKind::Block),
            ("With text", TemplateKind::Block),
        ]
    );

    let p = g.create_page(NewPage::titled("Target")).unwrap().id;
    let first = add(&g, p, None, "first");
    add(&g, p, None, "last");
    let roots = g.insert_template(t, p, Placement::After(first)).unwrap();
    assert_eq!(roots.len(), 2);
    assert_eq!(
        shape(&g, p),
        [
            (0, "first"),
            (0, "Target on [[2026-12-22]]"),
            (1, "at 09:05"),
            (0, "after [[2026-12-21]]"),
            (0, "last"),
        ]
        .map(|(d, s)| (d, s.to_string()))
    );
    assert!(matches!(g.undo().unwrap(), UndoOutcome::Done(_)));
    assert_eq!(shape(&g, p).len(), 2, "one undo step");
    g.insert_template(label, p, Placement::LastChildOf(Some(first)))
        .unwrap();
    g.insert_template(own, p, Placement::LastChildOf(Some(first)))
        .unwrap();
    assert_eq!(
        shape(&g, p)[1..4],
        [(1, "one"), (1, "Header"), (2, "two")].map(|(d, s)| (d, s.to_string()))
    );
    assert_eq!(shape(&g, t)[0].1, "{{title}} on [[{{date}}]]");
}

#[test]
fn hub_templates_are_offered_and_expand_variables() {
    let (_d, g) = graph(ms(22, 9, 5));
    let hub = g.create_hub("Books", "").unwrap().id;
    assert!(g.templates().unwrap().is_empty(), "empty template");
    add(&g, g.hub_template(hub).unwrap(), None, "# {{title}}");
    let list = g.templates().unwrap();
    assert_eq!(
        (list[0].name.as_str(), list[0].kind),
        ("Books", TemplateKind::Hub)
    );
    let p = g.create_page_from_template(hub, "Dune").unwrap();
    assert_eq!(shape(&g, p.id), [(0, "# Dune".to_string())]);
}

fn with_journal_template(g: &Graph) -> PageId {
    let t = g.create_page(NewPage::titled("Daily")).unwrap().id;
    let plan = add(g, t, None, "Plan for {{date}}");
    add(g, t, Some(plan), "TODO ");
    add(g, t, None, "Notes");
    g.set_journal_template(Some(t)).unwrap();
    t
}

#[test]
fn only_todays_empty_journal_starts_from_the_template() {
    let (_d, g) = graph(ms(21, 9, 0));
    g.enable_undo(10);
    let t = with_journal_template(&g);
    assert_eq!(g.journal_template().unwrap(), Some(t));
    assert!(shape(&g, g.open_journal(day(1)).unwrap().id).is_empty());

    g.set_now(Some(ms(22, 9, 0)));
    g.enable_undo(0);
    g.enable_undo(10);
    let j = g.today_journal().unwrap();
    assert_eq!(j.title, journal_title(day(22)));
    assert_eq!(shape(&g, j.id).len(), 3);
    assert_eq!(shape(&g, j.id)[0].1, "Plan for 2026-12-22");
    assert!(!g.can_undo(), "automatic, not an edit");
    g.today_journal().unwrap();
    assert_eq!(shape(&g, j.id).len(), 3);

    // Emptied on purpose: it stays empty.
    for (d, b) in g.page_tree(j.id).unwrap() {
        if d == 0 {
            g.delete_block(b.id).unwrap();
        }
    }
    assert!(shape(&g, g.today_journal().unwrap().id).is_empty());

    // Already written in: left alone.
    g.set_now(Some(ms(23, 9, 0)));
    let j = g.journal(day(23)).unwrap();
    add(&g, j.id, None, "mine");
    assert_eq!(shape(&g, g.today_journal().unwrap().id).len(), 1);

    g.set_page_template(t, false).unwrap();
    g.set_now(Some(ms(24, 9, 0)));
    assert!(shape(&g, g.today_journal().unwrap().id).is_empty());
}

#[test]
fn two_devices_starting_the_same_day_do_not_duplicate_or_overwrite() {
    let (_a, a) = graph(ms(21, 9, 0));
    let (_b, b) = graph(ms(21, 9, 0));
    with_journal_template(&a);
    sync(&a, &b);

    a.set_now(Some(ms(22, 0, 10)));
    let j = a.today_journal().unwrap().id;
    let blocks = a.page_tree(j).unwrap();
    a.update_block(blocks[0].1.id, "Edited on A").unwrap();
    a.delete_block(blocks[2].1.id).unwrap();
    // B is offline and opens the day much later.
    b.set_now(Some(ms(22, 20, 0)));
    b.today_journal().unwrap();
    assert_eq!(shape(&b, j).len(), 3);
    sync(&b, &a);
    sync(&a, &b);
    let want = [(0, "Edited on A"), (1, "TODO ")].map(|(d, s)| (d, s.to_string()));
    assert_eq!(shape(&a, j), want);
    assert_eq!(shape(&b, j), want);
}

#[test]
fn the_clock_survives_reopening_after_a_template() {
    let (dir, a) = graph(ms(21, 9, 0));
    with_journal_template(&a);
    a.set_now(Some(ms(22, 9, 0)));
    a.today_journal().unwrap();
    let last = a.ops_since(0, 1000).unwrap().pop().unwrap();
    drop(a);
    let g = Graph::open(dir.path()).unwrap();
    g.set_now(Some(0));
    g.create_page(NewPage::titled("Later")).unwrap();
    assert!(g.ops_since(0, 1000).unwrap().pop().unwrap().hlc > last.hlc);
}
