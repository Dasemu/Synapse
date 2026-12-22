use chrono::{Local, NaiveDate, TimeZone};
use synapse_core::query::{DEFAULT_LIMIT, Expr, SortKey, parse_query};
use synapse_core::{Block, Graph, NewPage, PageId, Placement};

fn day(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

fn at(g: &Graph, date: &str) {
    let dt = day(date).and_hms_opt(12, 0, 0).unwrap();
    g.set_now(Some(
        Local.from_local_datetime(&dt).unwrap().timestamp_millis(),
    ));
}

fn graph() -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    at(&g, "2026-03-10");
    (dir, g)
}

fn page(g: &Graph, title: &str) -> PageId {
    g.create_page(NewPage::titled(title)).unwrap().id
}

fn add(g: &Graph, page: PageId, content: &str) -> Block {
    g.insert_block(page, Placement::LastChildOf(None), content)
        .unwrap()
}

fn run(g: &Graph, q: &str) -> Vec<String> {
    let mut out: Vec<String> = g
        .run_query(q, None)
        .unwrap()
        .hits
        .into_iter()
        .map(|h| h.block.content)
        .collect();
    out.sort();
    out
}

#[test]
fn parses_operators_dates_and_options() {
    let today = day("2026-03-10");
    let q = parse_query("(and [[A b]] #x (not (task todo))) (limit 5)", today).unwrap();
    assert_eq!(
        q.expr,
        Expr::And(vec![
            Expr::Page("A b".into()),
            Expr::Tag("x".into()),
            Expr::Not(Box::new(Expr::Or(vec![Expr::Task(vec!["TODO".into()])]))),
        ])
    );
    assert_eq!((q.limit, q.sort, q.descending), (5, SortKey::Updated, true));
    let q = parse_query("(and \"hi\" (sort-by title))", today).unwrap();
    assert_eq!(
        (q.limit, q.sort, q.descending),
        (DEFAULT_LIMIT, SortKey::Title, false)
    );
    let q = parse_query("(between today -7d)", today).unwrap();
    assert_eq!(q.expr, Expr::Between(day("2026-03-03"), today));
    let q = parse_query("(between -1m +1y)", today).unwrap();
    assert_eq!(q.expr, Expr::Between(day("2026-02-10"), day("2027-03-10")));
}

#[test]
fn reports_clear_errors() {
    let today = day("2026-03-10");
    for (query, message) in [
        ("", "empty query"),
        ("(and [[x]]", "missing )"),
        ("hello", "quote it"),
        ("(maybe [[x]])", "unknown operator"),
        ("(task SOON)", "unknown task state"),
        ("(between today soon)", "invalid date"),
        ("(between today)", "two dates"),
        ("(or (limit 3) #x)", "top level"),
        ("(limit 0) #x", "positive number"),
        ("\"open", "closing quote"),
    ] {
        let err = parse_query(query, today).unwrap_err().to_string();
        assert!(err.contains(message), "{query}: {err}");
    }
}

#[test]
fn evaluates_every_filter() {
    let (_d, g) = graph();
    let work = page(&g, "Work");
    g.set_alias("Job", Some(work)).unwrap();
    let notes = page(&g, "Notes");
    add(&g, notes, "TODO [#A] call [[Work]] Árbol");
    add(&g, notes, "DOING write about [[Job]]");
    add(&g, notes, "DONE #urgent thing");
    add(&g, notes, "status:: open\nsomething");
    let stored = add(&g, notes, "with stored property");
    let mut props = serde_json::Map::new();
    props.insert("Status".into(), "[[Open]]".into());
    g.set_block_properties(stored.id, props).unwrap();

    assert_eq!(run(&g, "[[work]]").len(), 2);
    assert_eq!(run(&g, "#urgent"), ["DONE #urgent thing"]);
    assert_eq!(run(&g, "(task TODO DOING)").len(), 2);
    assert_eq!(run(&g, "(priority a)"), ["TODO [#A] call [[Work]] Árbol"]);
    assert_eq!(run(&g, "\"árbol\""), ["TODO [#A] call [[Work]] Árbol"]);
    assert_eq!(run(&g, "(property status open)").len(), 2);
    assert_eq!(run(&g, "(property status)").len(), 2);
    assert_eq!(run(&g, "(property status closed)").len(), 0);
    assert_eq!(
        run(&g, "(and [[Work]] (not (task DOING)))"),
        ["TODO [#A] call [[Work]] Árbol"]
    );
    assert_eq!(run(&g, "(or (priority A) #urgent)").len(), 2);
}

#[test]
fn tags_and_types_of_pages() {
    let (_d, g) = graph();
    let ana = page(&g, "Ana");
    g.set_page_type(ana, Some("Persona")).unwrap();
    g.add_page_tag(ana, "amigos").unwrap();
    add(&g, ana, "likes tea");
    add(&g, page(&g, "Other"), "likes coffee");
    assert_eq!(run(&g, "(type persona)"), ["likes tea"]);
    assert_eq!(run(&g, "#amigos"), ["likes tea"]);
    assert_eq!(
        run(&g, "(and (not (type persona)) \"likes\")"),
        ["likes coffee"]
    );
}

#[test]
fn between_uses_the_journal_day_or_creation_day() {
    let (_d, g) = graph();
    let old = g.journal(day("2026-01-05")).unwrap().id;
    add(&g, old, "in january journal");
    add(&g, page(&g, "P"), "created today");
    assert_eq!(
        run(&g, "(between 2026-01-01 2026-01-31)"),
        ["in january journal"]
    );
    assert_eq!(run(&g, "(between today today)"), ["created today"]);
}

#[test]
fn excludes_itself_sorts_and_limits() {
    let (_d, g) = graph();
    let p = page(&g, "P");
    let host = add(&g, p, "{{query \"apple\"}}");
    add(&g, p, "{{query \"apple\"}} another query");
    add(&g, p, "apple one");
    at(&g, "2026-03-11");
    add(&g, p, "apple two");
    let res = g
        .run_query("\"apple\" (sort-by created asc)", Some(host.id))
        .unwrap();
    let text: Vec<_> = res.hits.iter().map(|h| h.block.content.as_str()).collect();
    assert_eq!(text, ["apple one", "apple two"]);
    assert!(!res.truncated);
    let res = g.run_query("\"apple\" (limit 1)", None).unwrap();
    assert_eq!(res.hits[0].block.content, "apple two");
    assert_eq!(res.hits[0].page_title, "P");
    assert!(res.truncated);
}
