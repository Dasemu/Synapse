//! Event pushes, several accounts, recurring tasks and locking.

mod mock;

use chrono::{NaiveDate, NaiveDateTime};
use chrono_tz::Europe::Madrid;
use mock::{Mock, PERSONAL, TASKS};
use std::sync::{Arc, Mutex};
use synapse_caldav::calendar::Occurrence;
use synapse_caldav::events::{self, EventRef, EventScope};
use synapse_caldav::{
    Config, Credentials, DavClient, EventDraft, EventOutcome, events_between, events_for_day,
    store, sync,
};
use synapse_core::Graph;

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn at(m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
    day(m, d).and_hms_opt(h, min, 0).unwrap()
}

fn client(m: &Mock) -> DavClient {
    DavClient::new(
        &m.base,
        Credentials {
            username: "u".into(),
            password: "app-pw".into(),
        },
    )
    .unwrap()
}

fn graph() -> (tempfile::TempDir, Graph) {
    let dir = tempfile::tempdir().unwrap();
    let g = Graph::open(dir.path()).unwrap();
    g.set_now(Some(at(10, 21, 9, 0).and_utc().timestamp_millis()));
    (dir, g)
}

fn ics(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{body}END:VCALENDAR\r\n")
}

const SINGLE: &str = "BEGIN:VEVENT\r\nUID:d\r\nSUMMARY:Dentist\r\nDTSTART;TZID=Europe/Madrid:20261021T170000\r\nDURATION:PT45M\r\nX-KEEP:me\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\n";
const WEEKLY: &str = "BEGIN:VEVENT\r\nUID:s\r\nSUMMARY:Standup\r\nDTSTART;TZID=Europe/Madrid:20261007T100000\r\nDTEND;TZID=Europe/Madrid:20261007T103000\r\nRRULE:FREQ=WEEKLY;BYDAY=WE;UNTIL=20261125T090000Z\r\nEXDATE;TZID=Europe/Madrid:20261111T100000\r\nEND:VEVENT\r\n";

fn draft_of(o: &Occurrence) -> EventDraft {
    EventDraft {
        summary: o.summary.clone(),
        start: o.start,
        end: o.end,
        all_day: o.all_day,
        location: o.location.clone().unwrap_or_default(),
        description: o.description.clone().unwrap_or_default(),
    }
}

fn target(o: &Occurrence) -> (EventRef, EventDraft) {
    let r = EventRef {
        calendar: PERSONAL.into(),
        href: o.href.clone(),
        uid: o.uid.clone(),
        instance: o.instance,
    };
    (r, draft_of(o))
}

fn one(g: &Graph, d: NaiveDate) -> Occurrence {
    let mut evs = events_for_day(g, d, Madrid).unwrap();
    assert_eq!(evs.len(), 1, "{evs:?}");
    evs.remove(0)
}

fn count(g: &Graph, d: NaiveDate) -> usize {
    events_for_day(g, d, Madrid).unwrap().len()
}

async fn setup(body: &str) -> (Mock, tempfile::TempDir, Graph, Config, String) {
    let m = Mock::start().await;
    let path = format!("{PERSONAL}e.ics");
    m.set(&path, &ics(body));
    let (d, g) = graph();
    let cfg = Config::new(Madrid);
    sync(&g, &client(&m), &cfg).await.unwrap();
    (m, d, g, cfg, path)
}

#[tokio::test]
async fn create_edit_delete_keeping_unknown_data() {
    let (m, _d, g, cfg, path) = setup(SINGLE).await;
    let c = client(&m);

    let new = EventDraft {
        summary: "Lunch, maybe".into(),
        start: at(10, 22, 14, 0),
        end: at(10, 22, 15, 0),
        all_day: false,
        location: "Bar".into(),
        description: String::new(),
    };
    let href = events::create_event(&g, &c, &cfg, PERSONAL, &new)
        .await
        .unwrap();
    let body = m.body(&href).unwrap();
    // 14:00 in Madrid (CEST) is 12:00Z.
    assert!(body.contains("DTSTART:20261022T120000Z"), "{body}");
    assert!(body.contains("SUMMARY:Lunch\\, maybe") && body.contains("LOCATION:Bar"));
    assert!(m.state.lock().unwrap().puts[0].1.is_none(), "create only");
    assert_eq!(draft_of(&one(&g, day(10, 22))), new);

    let (r, base) = target(&one(&g, day(10, 21)));
    let changed = EventDraft {
        start: at(10, 21, 18, 0),
        end: at(10, 21, 19, 0),
        location: "Clinic".into(),
        ..base.clone()
    };
    let out = events::update_event(&g, &c, &cfg, &r, EventScope::Series, &base, &changed)
        .await
        .unwrap();
    assert_eq!(out, EventOutcome::Done);
    let body = m.body(&path).unwrap();
    for kept in [
        "X-KEEP:me",
        "BEGIN:VALARM",
        "TRIGGER:-PT15M",
        "SUMMARY:Dentist",
    ] {
        assert!(body.contains(kept), "{kept}: {body}");
    }
    assert!(
        body.contains("DTSTART;TZID=Europe/Madrid:20261021T180000"),
        "{body}"
    );
    assert!(
        body.contains("DTEND;TZID=Europe/Madrid:20261021T190000"),
        "{body}"
    );
    assert!(
        !body.contains("DURATION") && body.contains("SEQUENCE:1"),
        "{body}"
    );
    assert!(m.state.lock().unwrap().puts[1].1.is_some(), "If-Match");

    // To all-day.
    let (r, base) = target(&one(&g, day(10, 21)));
    let all_day = EventDraft {
        start: at(10, 21, 0, 0),
        end: at(10, 23, 0, 0),
        all_day: true,
        ..base.clone()
    };
    events::update_event(&g, &c, &cfg, &r, EventScope::Series, &base, &all_day)
        .await
        .unwrap();
    let body = m.body(&path).unwrap();
    assert!(body.contains("DTSTART;VALUE=DATE:20261021"), "{body}");
    assert!(body.contains("DTEND;VALUE=DATE:20261023"), "{body}");

    let (r, base) = target(&events_for_day(&g, day(10, 21), Madrid).unwrap()[0]);
    let out = events::delete_event(&g, &c, &cfg, &r, EventScope::Series, &base)
        .await
        .unwrap();
    assert_eq!(out, EventOutcome::Done);
    assert!(m.body(&path).is_none());
    assert_eq!(count(&g, day(10, 21)), 0);
}

#[tokio::test]
async fn one_occurrence_is_overridden_or_excluded() {
    let (m, _d, g, cfg, path) = setup(WEEKLY).await;
    let c = client(&m);
    let (r, base) = target(&one(&g, day(10, 21)));
    let moved = EventDraft {
        summary: "Standup (late)".into(),
        start: at(10, 22, 12, 0),
        end: at(10, 22, 12, 30),
        ..base.clone()
    };
    events::update_event(&g, &c, &cfg, &r, EventScope::Occurrence, &base, &moved)
        .await
        .unwrap();
    let body = m.body(&path).unwrap();
    assert!(
        body.contains("RECURRENCE-ID;TZID=Europe/Madrid:20261021T100000"),
        "{body}"
    );
    assert_eq!(count(&g, day(10, 21)), 0);
    let o = one(&g, day(10, 22));
    assert_eq!(
        (o.summary.as_str(), o.instance),
        ("Standup (late)", Some(at(10, 21, 10, 0)))
    );
    assert_eq!(one(&g, day(10, 28)).summary, "Standup");

    // Editing the override again changes it in place.
    let (r, base) = target(&o);
    let again = EventDraft {
        location: "Room 2".into(),
        ..base.clone()
    };
    events::update_event(&g, &c, &cfg, &r, EventScope::Occurrence, &base, &again)
        .await
        .unwrap();
    assert_eq!(m.body(&path).unwrap().matches("BEGIN:VEVENT").count(), 2);

    let (r, base) = target(&one(&g, day(10, 28)));
    events::delete_event(&g, &c, &cfg, &r, EventScope::Occurrence, &base)
        .await
        .unwrap();
    assert!(
        m.body(&path)
            .unwrap()
            .contains("EXDATE;TZID=Europe/Madrid:20261028T100000")
    );
    assert_eq!(count(&g, day(10, 28)), 0);
    assert_eq!(count(&g, day(11, 4)), 1);
}

#[tokio::test]
async fn whole_series_moves_with_its_exceptions() {
    let (m, _d, g, cfg, path) = setup(WEEKLY).await;
    let c = client(&m);
    let (r, base) = target(&one(&g, day(10, 21)));
    // Another day of the week cannot be expressed by changing BYDAY rules blindly.
    let other_day = EventDraft {
        start: at(10, 22, 10, 0),
        end: at(10, 22, 10, 30),
        ..base.clone()
    };
    let err = events::update_event(&g, &c, &cfg, &r, EventScope::Series, &base, &other_day).await;
    assert!(err.unwrap_err().to_string().contains("fixed days"));

    let later = EventDraft {
        summary: "Daily".into(),
        start: at(10, 21, 11, 0),
        end: at(10, 21, 12, 0),
        ..base.clone()
    };
    events::update_event(&g, &c, &cfg, &r, EventScope::Series, &base, &later)
        .await
        .unwrap();
    for d in [day(10, 7), day(10, 28), day(11, 25)] {
        let o = one(&g, d);
        assert_eq!(o.summary, "Daily", "{d}");
        assert_eq!(o.start.format("%H:%M").to_string(), "11:00", "{d}");
        assert_eq!((o.end - o.start).num_minutes(), 60);
    }
    assert_eq!(count(&g, day(11, 11)), 0, "{}", m.body(&path).unwrap());

    let (r, base) = target(&one(&g, day(10, 28)));
    events::delete_event(&g, &c, &cfg, &r, EventScope::Series, &base)
        .await
        .unwrap();
    assert!(m.body(&path).is_none());
}

#[tokio::test]
async fn stale_edit_merges_and_notes_the_remote_version() {
    let (m, _d, g, cfg, path) = setup(SINGLE).await;
    let c = client(&m);
    let (r, base) = target(&one(&g, day(10, 21)));
    // Someone else renames it and adds a description; our cache does not know yet.
    m.set(
        &path,
        &ics(&SINGLE.replace(
            "SUMMARY:Dentist",
            "SUMMARY:Dentist (Dr. No)\r\nDESCRIPTION:bring x-ray",
        )),
    );
    let mine = EventDraft {
        summary: "Dentist!".into(),
        ..base.clone()
    };
    let out = events::update_event(&g, &c, &cfg, &r, EventScope::Series, &base, &mine)
        .await
        .unwrap();
    assert_eq!(out, EventOutcome::Conflict);
    let body = m.body(&path).unwrap();
    assert!(
        body.contains("SUMMARY:Dentist!") && body.contains("bring x-ray"),
        "{body}"
    );
    let j = g.journal(day(10, 21)).unwrap();
    let tree = g.page_tree(j.id).unwrap();
    assert!(tree[0].1.content.contains("CalDAV conflict"));
    assert!(tree[0].1.content.contains("Dr. No"));

    // Delete against a changed event: the edit wins.
    let (r, base) = target(&one(&g, day(10, 21)));
    m.set(&path, &body.replace("SUMMARY:Dentist!", "SUMMARY:Surgeon"));
    let out = events::delete_event(&g, &c, &cfg, &r, EventScope::Series, &base)
        .await
        .unwrap();
    assert_eq!(out, EventOutcome::Kept);
    assert_eq!(one(&g, day(10, 21)).summary, "Surgeon");
    assert!(m.body(&path).is_some());

    // Edit against a deleted event: it is created again.
    let (r, base) = target(&one(&g, day(10, 21)));
    m.remove(&path);
    let mine = EventDraft {
        summary: "Still on".into(),
        ..base.clone()
    };
    events::update_event(&g, &c, &cfg, &r, EventScope::Series, &base, &mine)
        .await
        .unwrap();
    assert_eq!(m.paths(PERSONAL).len(), 1);
    assert_eq!(one(&g, day(10, 21)).summary, "Still on");
}

fn vtodo(body: &str) -> String {
    ics(&format!("BEGIN:VTODO\r\nUID:r\r\n{body}END:VTODO\r\n"))
}

#[tokio::test]
async fn completing_a_recurring_task_advances_it() {
    let m = Mock::start().await;
    let path = format!("{TASKS}r.ics");
    m.set(
        &path,
        &vtodo("SUMMARY:Water plants\r\nDUE;VALUE=DATE:20261021\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\nX-KEEP:1\r\n"),
    );
    let (_d, g) = graph();
    let cfg = Config::new(Madrid);
    let c = client(&m);
    sync(&g, &c, &cfg).await.unwrap();
    let page = g.page_by_title("Tasks").unwrap().unwrap();
    let id = g.page_tree(page.id).unwrap()[0].1.id;

    g.update_block(
        id,
        "DONE Water plants\nDEADLINE: <2026-10-21 Wed>\nthe big one",
    )
    .unwrap();
    let rep = sync(&g, &c, &cfg).await.unwrap();
    assert_eq!(rep.tasks_updated_remote, 1);
    let content = g.get_block(id).unwrap().unwrap().content;
    assert_eq!(
        content,
        "TODO Water plants\nDEADLINE: <2026-10-28 Wed>\nthe big one"
    );
    let body = m.body(&path).unwrap();
    assert!(body.contains("DUE;VALUE=DATE:20261028") && body.contains("STATUS:NEEDS-ACTION"));
    assert!(
        body.contains("RRULE:FREQ=WEEKLY;COUNT=1") && body.contains("X-KEEP:1"),
        "{body}"
    );
    let rep = sync(&g, &c, &cfg).await.unwrap();
    assert_eq!((rep.tasks_updated_remote, rep.conflicts), (0, 0));

    // The last occurrence completes the task.
    g.update_block(
        id,
        "DONE Water plants\nDEADLINE: <2026-10-28 Wed>\nthe big one",
    )
    .unwrap();
    sync(&g, &c, &cfg).await.unwrap();
    assert!(
        g.get_block(id)
            .unwrap()
            .unwrap()
            .content
            .starts_with("DONE")
    );
    assert!(m.body(&path).unwrap().contains("STATUS:COMPLETED"));
}

#[tokio::test]
async fn accounts_are_kept_apart_and_reconnect_to_their_blocks() {
    let (a, b) = (Mock::start().await, Mock::start().await);
    // Both servers use the same paths.
    a.set(
        &format!("{TASKS}t.ics"),
        &ics("BEGIN:VTODO\r\nUID:a\r\nSUMMARY:From A\r\nEND:VTODO\r\n"),
    );
    b.set(
        &format!("{TASKS}t.ics"),
        &ics("BEGIN:VTODO\r\nUID:b\r\nSUMMARY:From B\r\nEND:VTODO\r\n"),
    );
    b.set(&format!("{PERSONAL}e.ics"), &ics(SINGLE));
    let (_d, g) = graph();
    let mut cfg_a = Config::new(Madrid);
    cfg_a.account = "a".into();
    let mut cfg_b = Config::new(Madrid);
    cfg_b.account = "b".into();
    cfg_b.create_tasks = false;
    for _ in 0..2 {
        sync(&g, &client(&a), &cfg_a).await.unwrap();
        sync(&g, &client(&b), &cfg_b).await.unwrap();
    }
    let blocks = |g: &Graph| {
        let page = g.page_by_title("Tasks").unwrap().unwrap();
        g.page_tree(page.id).unwrap().len()
    };
    assert_eq!(blocks(&g), 2);
    let evs = events_between(&g, day(10, 1), day(11, 1), Madrid).unwrap();
    assert_eq!((evs.len(), evs[0].account.as_str()), (1, "b"));

    // A new journal task goes to one account only.
    let j = g.today_journal().unwrap();
    g.insert_block(
        j.id,
        synapse_core::Placement::LastChildOf(None),
        "TODO once",
    )
    .unwrap();
    sync(&g, &client(&b), &cfg_b).await.unwrap();
    sync(&g, &client(&a), &cfg_a).await.unwrap();
    // "Personal" is the first of A's task lists by name.
    assert_eq!((a.paths(PERSONAL).len(), a.paths(TASKS).len()), (1, 1));
    assert_eq!((b.paths(PERSONAL).len(), b.paths(TASKS).len()), (1, 1));

    // Removing forgets the cache; adding again links the same blocks.
    store::delete_account(g.conn(), "b").unwrap();
    assert!(events_for_day(&g, day(10, 21), Madrid).unwrap().is_empty());
    sync(&g, &client(&b), &cfg_b).await.unwrap();
    assert_eq!(blocks(&g), 2);

    // Disabling a calendar drops its events; enabling brings them back.
    store::set_calendar_enabled(g.conn(), "b", PERSONAL, false).unwrap();
    sync(&g, &client(&b), &cfg_b).await.unwrap();
    assert_eq!(count(&g, day(10, 21)), 0);
    store::set_calendar_enabled(g.conn(), "b", PERSONAL, true).unwrap();
    sync(&g, &client(&b), &cfg_b).await.unwrap();
    assert_eq!(count(&g, day(10, 21)), 1);
}

#[test]
fn single_account_tables_are_migrated() {
    let (_d, g) = graph();
    g.conn()
        .execute_batch(
            "CREATE TABLE caldav_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE caldav_calendar (href TEXT PRIMARY KEY, name TEXT NOT NULL,
                events INTEGER NOT NULL, tasks INTEGER NOT NULL, ctag TEXT, sync_token TEXT);
             CREATE TABLE caldav_object (href TEXT PRIMARY KEY, calendar TEXT NOT NULL,
                uid TEXT NOT NULL, kind TEXT NOT NULL, etag TEXT NOT NULL, ics TEXT NOT NULL,
                block_id TEXT, synced_content TEXT);
             CREATE INDEX caldav_object_cal ON caldav_object(calendar, kind);
             INSERT INTO caldav_meta VALUES ('home', '/h/'), ('enabled_at', '5');
             INSERT INTO caldav_calendar VALUES ('/h/c/', 'C', 1, 1, 'ct', 'tok');
             INSERT INTO caldav_object VALUES ('/h/c/1.ics', '/h/c/', 'u', 'VTODO', 'e', 'x', 'b', 's');",
        )
        .unwrap();
    store::ensure_schema(g.conn()).unwrap();
    store::ensure_schema(g.conn()).unwrap();
    let cals = store::calendars(g.conn(), Some("default")).unwrap();
    assert_eq!(cals[0].sync_token.as_deref(), Some("tok"));
    assert!(cals[0].enabled);
    let row = store::object(g.conn(), "default", "/h/c/1.ics")
        .unwrap()
        .unwrap();
    assert_eq!(row.block_id.as_deref(), Some("b"));
    assert_eq!(
        store::meta_get(g.conn(), "enabled_at:default")
            .unwrap()
            .unwrap(),
        "5"
    );
}

fn assert_send<T: Send>(t: T) -> T {
    t
}

#[tokio::test]
async fn a_shared_graph_is_not_locked_during_requests() {
    let m = Mock::start().await;
    m.set(
        &format!("{TASKS}t.ics"),
        &ics("BEGIN:VTODO\r\nUID:a\r\nSUMMARY:A\r\nEND:VTODO\r\n"),
    );
    let (_d, g) = graph();
    let shared = Arc::new(Mutex::new(g));
    let probe = shared.clone();
    m.state.lock().unwrap().probe = Some(Box::new(move || probe.try_lock().is_ok()));
    let c = client(&m);
    let cfg = Config::new(Madrid);
    assert_send(sync(&*shared, &c, &cfg)).await.unwrap();
    let d = EventDraft {
        summary: "x".into(),
        start: at(10, 21, 10, 0),
        end: at(10, 21, 11, 0),
        all_day: false,
        location: String::new(),
        description: String::new(),
    };
    assert_send(events::create_event(&*shared, &c, &cfg, PERSONAL, &d))
        .await
        .unwrap();
    let s = m.state.lock().unwrap();
    assert!(s.requests.len() > 4);
    assert_eq!(s.blocked, 0);
}
