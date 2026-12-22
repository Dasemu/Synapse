use chrono::{Days, Local, NaiveDate, TimeZone};
use synapse_core::review::{Grade, REVIEW_MODULE, sm2};
use synapse_core::{Graph, NewPage, PageId, Placement};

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

#[test]
fn sm2_grows_intervals_and_resets_on_failure() {
    let today = day("2026-03-10");
    let first = sm2(None, Grade::Good, today);
    assert_eq!((first.interval_days, first.reps), (1, 1));
    let second = sm2(Some(&first), Grade::Good, today);
    assert_eq!(second.interval_days, 6);
    let third = sm2(Some(&second), Grade::Good, today);
    assert_eq!(third.interval_days, 15);
    assert_eq!(third.due, today.checked_add_days(Days::new(15)).unwrap());
    let hard = sm2(Some(&second), Grade::Hard, today);
    let easy = sm2(Some(&second), Grade::Easy, today);
    assert!(hard.interval_days < third.interval_days);
    assert!(easy.interval_days > third.interval_days);
    let failed = sm2(Some(&third), Grade::Again, today);
    assert_eq!((failed.reps, failed.lapses, failed.due), (0, 1, today));
    let mut s = failed;
    for _ in 0..20 {
        s = sm2(Some(&s), Grade::Again, today);
    }
    assert!(s.ease >= 1.3);
}

#[test]
fn finds_tagged_and_cloze_cards_and_schedules_without_touching_notes() {
    let (_d, g) = graph();
    let p = page(&g, "Deck");
    let q = g
        .insert_block(p, Placement::LastChildOf(None), "Capital of France? #card")
        .unwrap();
    g.insert_block(p, Placement::LastChildOf(Some(q.id)), "Paris")
        .unwrap();
    let cloze = g
        .insert_block(
            p,
            Placement::LastChildOf(None),
            "Water boils at {{cloze 100 °C}}, `{{cloze code}}`",
        )
        .unwrap();
    g.insert_block(p, Placement::LastChildOf(None), "no answer yet #card")
        .unwrap();
    g.insert_block(p, Placement::LastChildOf(None), "#cardio")
        .unwrap();

    let due = g.due_cards().unwrap();
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].front, "Capital of France?");
    assert_eq!(due[0].back, [(0, "Paris".to_string())]);
    assert_eq!(due[1].front, "Water boils at [...], `{{cloze code}}`");
    assert_eq!(
        due[1].revealed.as_deref(),
        Some("Water boils at 100 °C, `{{cloze code}}`")
    );

    let before = (
        g.get_block(cloze.id).unwrap().unwrap(),
        g.get_page(p).unwrap().unwrap(),
        g.edit_days(p).unwrap(),
    );
    let seq = g.last_seq().unwrap();
    at(&g, "2026-03-12");
    g.review_card(cloze.id, Grade::Good).unwrap();
    assert_eq!(g.due_cards().unwrap().len(), 1);
    assert_eq!(
        before,
        (
            g.get_block(cloze.id).unwrap().unwrap(),
            g.get_page(p).unwrap().unwrap(),
            g.edit_days(p).unwrap(),
        )
    );
    let ops = g.ops_since(seq, 10).unwrap();
    assert_eq!(ops.len(), 1);

    // The schedule reaches another replica through that op.
    let (_d2, other) = graph();
    assert!(other.apply_remote(&ops[0].hlc, &ops[0].op).unwrap());
    assert_eq!(
        other.card_schedule(cloze.id).unwrap(),
        g.card_schedule(cloze.id).unwrap()
    );
    assert!(
        !g.module_data_list(REVIEW_MODULE, "card/")
            .unwrap()
            .is_empty()
    );

    at(&g, "2026-03-13");
    assert_eq!(g.due_cards().unwrap().len(), 2);
}

#[test]
fn on_this_day_lists_written_journals_and_dismisses_for_a_day() {
    let (_d, g) = graph();
    for d in ["2025-03-10", "2026-02-10", "2026-02-11", "2026-01-10"] {
        let j = g.journal(day(d)).unwrap().id;
        if d != "2026-01-10" {
            g.insert_block(j, Placement::LastChildOf(None), d).unwrap();
        }
    }
    let found = g.on_this_day(10).unwrap();
    let got: Vec<_> = found
        .iter()
        .map(|d| (d.snippet.as_str(), d.months_ago))
        .collect();
    assert_eq!(got, [("2025-03-10", 12), ("2026-02-10", 1)]);
    g.dismiss_suggestion(found[0].page).unwrap();
    assert_eq!(g.on_this_day(10).unwrap().len(), 1);
    at(&g, "2027-03-10");
    assert_eq!(g.on_this_day(10).unwrap().len(), 2);
}

#[test]
fn forgotten_pages_are_connected_and_untouched() {
    let (_d, g) = graph();
    at(&g, "2026-01-01");
    let hub = page(&g, "Old idea");
    let lonely = page(&g, "Lonely");
    for name in ["A", "B", "C"] {
        g.insert_block(
            page(&g, name),
            Placement::LastChildOf(None),
            "see [[Old idea]]",
        )
        .unwrap();
    }
    g.insert_block(lonely, Placement::LastChildOf(None), "nothing")
        .unwrap();
    at(&g, "2026-01-05");
    assert!(g.forgotten_pages(5).unwrap().is_empty());
    at(&g, "2026-03-10");
    let found = g.forgotten_pages(5).unwrap();
    assert_eq!(found[0].page.id, hub);
    assert_eq!((found[0].links, found[0].days), (3, 68));
    assert!(found.iter().all(|f| f.page.id != lonely));
    g.dismiss_suggestion(hub).unwrap();
    assert!(
        g.forgotten_pages(5)
            .unwrap()
            .iter()
            .all(|f| f.page.id != hub)
    );
    at(&g, "2026-07-01");
    assert!(
        g.forgotten_pages(5)
            .unwrap()
            .iter()
            .any(|f| f.page.id == hub)
    );
}
