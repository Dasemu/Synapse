//! Pushing event edits: create, change and delete VEVENTs, whole or one occurrence of a series.
//!
//! Edits are expressed in the viewer's zone as an [`EventDraft`]. They are applied to the last
//! server copy, so unknown properties survive, and written with `If-Match`.

use crate::calendar::{DtValue, Event, expand_starts, parse_calendar};
use crate::dav::DavClient;
use crate::ical::{self, Component, Prop, escape};
use crate::store::{self, ObjectRow};
use crate::sync::{Config, GraphAccess, now_utc};
use crate::{Error, Result};
use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use synapse_core::{Graph, Placement};
use uuid::Uuid;

/// The editable fields of an event, in viewer-zone wall-clock time.
#[derive(Debug, Clone, PartialEq)]
pub struct EventDraft {
    pub summary: String,
    pub start: NaiveDateTime,
    /// Exclusive; for all-day events the midnight after the last day.
    pub end: NaiveDateTime,
    pub all_day: bool,
    /// Empty means none.
    pub location: String,
    /// Empty means none.
    pub description: String,
}

impl EventDraft {
    fn check(&self) -> Result<()> {
        if self.end < self.start || (self.all_day && self.end == self.start) {
            return Err(Error::Other("the event ends before it starts".into()));
        }
        Ok(())
    }
}

/// An event (or one occurrence of it) in the local cache.
#[derive(Debug, Clone, PartialEq)]
pub struct EventRef {
    pub calendar: String,
    pub href: String,
    pub uid: String,
    /// [`crate::calendar::Occurrence::instance`] of a recurring event.
    pub instance: Option<NaiveDateTime>,
}

/// What an edit of a recurring event applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventScope {
    Series,
    Occurrence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventOutcome {
    Done,
    /// Saved, but the server had changed the same fields: its version was noted in the journal.
    Conflict,
    /// Not deleted: the server copy changed meanwhile, and the edit wins.
    Kept,
}

// ------------------------------------------------------------------------ component editing

fn utc_of(local: NaiveDateTime, view: Tz) -> DateTime<Utc> {
    view.from_local_datetime(&local)
        .earliest()
        // A time skipped by a DST change.
        .or_else(|| {
            view.from_local_datetime(&(local + Duration::hours(1)))
                .earliest()
        })
        .map_or_else(|| Utc.from_utc_datetime(&local), |t| t.with_timezone(&Utc))
}

/// `local` (viewer zone) written the way `like` is: same value type and zone.
fn value(local: NaiveDateTime, all_day: bool, like: Option<&DtValue>, view: Tz) -> DtValue {
    if all_day {
        return DtValue::Date(local.date());
    }
    match like {
        Some(DtValue::Floating(_)) => DtValue::Floating(local),
        Some(DtValue::Zoned(tz, _)) => {
            DtValue::Zoned(*tz, utc_of(local, view).with_timezone(tz).naive_local())
        }
        // New timed events are written in UTC, which needs no VTIMEZONE.
        _ => DtValue::Utc(utc_of(local, view)),
    }
}

fn is_event_of(c: &Component, uid: &str) -> bool {
    c.name == "VEVENT" && c.text("UID").as_deref() == Some(uid)
}

fn master_index(cal: &Component, uid: &str) -> Option<usize> {
    cal.children
        .iter()
        .position(|c| is_event_of(c, uid) && c.prop("RECURRENCE-ID").is_none())
}

fn override_index(cal: &Component, uid: &str, instance: NaiveDateTime, view: Tz) -> Option<usize> {
    cal.children.iter().position(|c| {
        is_event_of(c, uid)
            && c.prop("RECURRENCE-ID")
                .and_then(DtValue::parse)
                .is_some_and(|r| r.local(view) == instance)
    })
}

fn fields(c: &Component, view: Tz) -> Option<EventDraft> {
    let e = Event::from_component(c)?;
    let start = e.start.local(view);
    Some(EventDraft {
        summary: e.summary.clone(),
        start,
        end: start + e.duration(view),
        all_day: e.start.is_date(),
        location: e.location.clone().unwrap_or_default(),
        description: e.description.clone().unwrap_or_default(),
    })
}

/// The fields `instance` has now, or `None` if the event (or that occurrence) is gone.
pub fn current_draft(
    cal: &Component,
    uid: &str,
    instance: Option<NaiveDateTime>,
    view: Tz,
) -> Option<EventDraft> {
    if let Some(at) = instance
        && let Some(i) = override_index(cal, uid, at, view)
    {
        return fields(&cal.children[i], view);
    }
    let master = &cal.children[master_index(cal, uid)?];
    let mut draft = fields(master, view)?;
    if let Some(at) = instance {
        let start = DtValue::parse(master.prop("DTSTART")?)?;
        let next = at + Duration::seconds(1);
        if !expand_starts(master, &start, view, at, next)
            .iter()
            .any(|s| s.local(view) == at)
        {
            return None;
        }
        draft.end = at + (draft.end - draft.start);
        draft.start = at;
    }
    Some(draft)
}

fn stamp(c: &mut Component, now: DateTime<Utc>, rescheduled: bool) {
    if rescheduled {
        let seq: u32 = c
            .text("SEQUENCE")
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        c.set(Prop::new("SEQUENCE", (seq + 1).to_string()));
    }
    let now = DtValue::Utc(now);
    c.set(now.to_prop("DTSTAMP"));
    c.set(now.to_prop("LAST-MODIFIED"));
}

fn set_text(c: &mut Component, name: &str, text: &str) {
    if text.is_empty() {
        c.remove(name);
    } else {
        c.set(Prop::new(name, escape(text)));
    }
}

fn set_times(c: &mut Component, d: &EventDraft, view: Tz) {
    let like = c.prop("DTSTART").and_then(DtValue::parse);
    let start = value(d.start, d.all_day, like.as_ref(), view);
    let end = value(d.end, d.all_day, Some(&start), view);
    c.set(start.to_prop("DTSTART"));
    c.remove("DURATION");
    c.set(end.to_prop("DTEND"));
}

/// Writes onto `c` the fields that differ between `old` and `new`.
fn write_fields(
    c: &mut Component,
    old: &EventDraft,
    new: &EventDraft,
    view: Tz,
    now: DateTime<Utc>,
) {
    if old.summary != new.summary {
        set_text(c, "SUMMARY", &new.summary);
    }
    if old.location != new.location {
        set_text(c, "LOCATION", &new.location);
    }
    if old.description != new.description {
        set_text(c, "DESCRIPTION", &new.description);
    }
    let rescheduled = (old.start, old.end, old.all_day) != (new.start, new.end, new.all_day);
    if rescheduled {
        set_times(c, new, view);
    }
    stamp(c, now, rescheduled);
}

/// Removes the EXDATE value that excludes `instance`, if any.
fn unexclude(c: &mut Component, instance: NaiveDateTime, view: Tz) {
    for p in c.props.iter_mut().filter(|p| p.name == "EXDATE") {
        let keep: Vec<String> = p
            .value
            .split(',')
            .filter(|v| {
                let one = Prop {
                    value: v.to_string(),
                    ..p.clone()
                };
                DtValue::parse(&one).is_none_or(|d| d.local(view) != instance)
            })
            .map(str::to_string)
            .collect();
        p.value = keep.join(",");
    }
    c.props
        .retain(|p| p.name != "EXDATE" || !p.value.is_empty());
}

fn shift(p: &Prop, delta: Duration, view: Tz) -> Prop {
    let moved: Vec<String> = p
        .value
        .split(',')
        .map(|v| {
            let one = Prop {
                value: v.to_string(),
                ..p.clone()
            };
            match DtValue::parse(&one) {
                Some(d) => {
                    value(d.local(view) + delta, d.is_date(), Some(&d), view)
                        .to_prop(&p.name)
                        .value
                }
                None => v.to_string(),
            }
        })
        .collect();
    Prop {
        value: moved.join(","),
        ..p.clone()
    }
}

fn edit_occurrence(
    cal: &mut Component,
    uid: &str,
    at: NaiveDateTime,
    current: &EventDraft,
    new: &EventDraft,
    view: Tz,
    now: DateTime<Utc>,
) -> Result<()> {
    let gone = || Error::Other("the event is no longer on the server".into());
    let master = master_index(cal, uid);
    if let Some(m) = master {
        unexclude(&mut cal.children[m], at, view);
    }
    let i = match override_index(cal, uid, at, view) {
        Some(i) => i,
        None => {
            let mut one = cal.children[master.ok_or_else(gone)?].clone();
            let like = one.prop("DTSTART").and_then(DtValue::parse);
            let all_day = like.as_ref().is_some_and(DtValue::is_date);
            for name in ["RRULE", "RDATE", "EXDATE"] {
                one.remove(name);
            }
            one.set(value(at, all_day, like.as_ref(), view).to_prop("RECURRENCE-ID"));
            set_times(&mut one, current, view);
            cal.children.push(one);
            cal.children.len() - 1
        }
    };
    write_fields(&mut cal.children[i], current, new, view, now);
    Ok(())
}

fn edit_series(
    cal: &mut Component,
    uid: &str,
    at: NaiveDateTime,
    current: &EventDraft,
    new: &EventDraft,
    view: Tz,
    now: DateTime<Utc>,
) -> Result<()> {
    let m = master_index(cal, uid)
        .ok_or_else(|| Error::Other("the series is no longer on the server".into()))?;
    let master = fields(&cal.children[m], view)
        .ok_or_else(|| Error::Ical("event without DTSTART".into()))?;
    let delta = new.start - current.start;
    let rescheduled =
        (current.start, current.end, current.all_day) != (new.start, new.end, new.all_day);
    let pick = |new: &String, old: &String, base: &String| {
        if new != old {
            new.clone()
        } else {
            base.clone()
        }
    };
    let mut series = EventDraft {
        summary: pick(&new.summary, &current.summary, &master.summary),
        location: pick(&new.location, &current.location, &master.location),
        description: pick(&new.description, &current.description, &master.description),
        ..master.clone()
    };
    if rescheduled {
        if new.all_day != current.all_day {
            return Err(Error::Other(
                "a whole series cannot be switched to or from all-day".into(),
            ));
        }
        series.start = master.start + delta;
        series.end = series.start + (new.end - new.start);
        let rule = cal.children[m].text("RRULE").unwrap_or_default();
        if series.start.date() != master.start.date()
            && ["BYDAY", "BYMONTH", "BYYEARDAY", "BYWEEKNO", "BYSETPOS"]
                .iter()
                .any(|by| rule.contains(by))
        {
            return Err(Error::Other(
                "this series repeats on fixed days: change only its time, or move one occurrence"
                    .into(),
            ));
        }
    }

    // Exceptions identify instances by their start: move them with the series.
    if !delta.is_zero() {
        for (i, c) in cal.children.iter_mut().enumerate() {
            if !is_event_of(c, uid) {
                continue;
            }
            let untouched = i != m
                && c.prop("RECURRENCE-ID")
                    .and_then(DtValue::parse)
                    .map(|r| r.local(view))
                    == fields(c, view).map(|f| f.start);
            for p in &mut c.props {
                if p.name == "EXDATE" || p.name == "RECURRENCE-ID" {
                    *p = shift(p, delta, view);
                } else if p.name == "RRULE" {
                    p.value = p
                        .value
                        .split(';')
                        .map(|kv| match kv.strip_prefix("UNTIL=") {
                            Some(u) => {
                                let until = shift(&Prop::new("UNTIL", u), delta, view);
                                format!("UNTIL={}", until.value)
                            }
                            None => kv.to_string(),
                        })
                        .collect::<Vec<_>>()
                        .join(";");
                }
            }
            if untouched && let Some(f) = fields(c, view) {
                let moved = EventDraft {
                    start: f.start + delta,
                    end: f.end + delta,
                    ..f
                };
                set_times(c, &moved, view);
            }
        }
    }
    // Overrides that did not differ in a text field follow the series.
    for (i, c) in cal.children.iter_mut().enumerate() {
        if i == m || !is_event_of(c, uid) {
            continue;
        }
        let Some(f) = fields(c, view) else { continue };
        if f.summary == master.summary && f.summary != series.summary {
            set_text(c, "SUMMARY", &series.summary);
        }
        if f.location == master.location && f.location != series.location {
            set_text(c, "LOCATION", &series.location);
        }
        if f.description == master.description && f.description != series.description {
            set_text(c, "DESCRIPTION", &series.description);
        }
    }
    write_fields(&mut cal.children[m], &master, &series, view, now);
    // The occurrence being edited may have its own override.
    if let Some(i) = override_index(cal, uid, at + delta, view) {
        write_fields(&mut cal.children[i], current, new, view, now);
    }
    Ok(())
}

/// Applies the user's change (`base` → `draft`) on top of the server copy `cal`. Fields the
/// user did not touch keep the server value. Returns the server's version of the event when
/// both changed the same field differently (the user's edit, being newer, wins).
pub fn apply_edit(
    cal: &mut Component,
    target: &EventRef,
    scope: EventScope,
    base: &EventDraft,
    draft: &EventDraft,
    view: Tz,
    now: DateTime<Utc>,
) -> Result<Option<EventDraft>> {
    let gone = || Error::Other("the event is no longer on the server".into());
    let current = current_draft(cal, &target.uid, target.instance, view)
        // An occurrence excluded elsewhere: the edit wins and brings it back.
        .or_else(|| {
            (scope == EventScope::Occurrence && master_index(cal, &target.uid).is_some())
                .then(|| base.clone())
        })
        .ok_or_else(gone)?;
    let mut new = current.clone();
    let mut conflict = false;
    macro_rules! merge {
        ($($f:ident),+) => {
            if ($(&draft.$f),+) != ($(&base.$f),+) {
                conflict |= ($(&current.$f),+) != ($(&base.$f),+)
                    && ($(&current.$f),+) != ($(&draft.$f),+);
                $(new.$f = draft.$f.clone();)+
            }
        };
    }
    merge!(summary);
    merge!(start, end, all_day);
    merge!(location);
    merge!(description);
    new.check()?;
    match target.instance {
        Some(at) if scope == EventScope::Occurrence => {
            edit_occurrence(cal, &target.uid, at, &current, &new, view, now)?
        }
        Some(at) => edit_series(cal, &target.uid, at, &current, &new, view, now)?,
        None => {
            let m = master_index(cal, &target.uid).ok_or_else(gone)?;
            write_fields(&mut cal.children[m], &current, &new, view, now);
        }
    }
    Ok(conflict.then_some(current))
}

/// Removes an event or one occurrence. Returns false if no VEVENT is left in the object.
pub fn apply_delete(
    cal: &mut Component,
    target: &EventRef,
    scope: EventScope,
    view: Tz,
    now: DateTime<Utc>,
) -> Result<bool> {
    match target.instance {
        Some(at) if scope == EventScope::Occurrence => {
            if let Some(i) = override_index(cal, &target.uid, at, view) {
                cal.children.remove(i);
            }
            if let Some(m) = master_index(cal, &target.uid) {
                let c = &mut cal.children[m];
                let like = c.prop("DTSTART").and_then(DtValue::parse);
                let all_day = like.as_ref().is_some_and(DtValue::is_date);
                c.props
                    .push(value(at, all_day, like.as_ref(), view).to_prop("EXDATE"));
                stamp(c, now, true);
            }
        }
        _ => cal.children.retain(|c| !is_event_of(c, &target.uid)),
    }
    Ok(cal.children.iter().any(|c| c.name == "VEVENT"))
}

fn new_calendar(uid: &str, d: &EventDraft, view: Tz, now: DateTime<Utc>) -> Component {
    let mut cal = Component::new("VCALENDAR");
    cal.props.push(Prop::new("VERSION", "2.0"));
    cal.props
        .push(Prop::new("PRODID", "-//Synapse//CalDAV//EN"));
    let mut e = Component::new("VEVENT");
    e.set(Prop::new("UID", uid));
    set_text(&mut e, "SUMMARY", &d.summary);
    set_text(&mut e, "LOCATION", &d.location);
    set_text(&mut e, "DESCRIPTION", &d.description);
    set_times(&mut e, d, view);
    stamp(&mut e, now, false);
    cal.children.push(e);
    cal
}

// ---------------------------------------------------------------------------------- network

fn row(
    cfg: &Config,
    calendar: &str,
    href: &str,
    uid: &str,
    etag: String,
    ics: String,
) -> ObjectRow {
    ObjectRow {
        account: cfg.account.clone(),
        href: href.to_string(),
        calendar: calendar.to_string(),
        uid: uid.to_string(),
        kind: "VEVENT".into(),
        etag,
        ics,
        block_id: None,
        synced_content: None,
    }
}

/// Creates a single (non-recurring) event in `calendar` and returns its href.
pub async fn create_event<A: GraphAccess + ?Sized>(
    access: &A,
    client: &DavClient,
    cfg: &Config,
    calendar: &str,
    draft: &EventDraft,
) -> Result<String> {
    draft.check()?;
    let now = access.with(now_utc);
    let uid = Uuid::now_v7().to_string();
    let ics = ical::serialize(&new_calendar(&uid, draft, cfg.tz, now));
    let href = format!("{}/{}.ics", calendar.trim_end_matches('/'), uid);
    let etag = client.put(&href, &ics, None).await?;
    access.with(|g| {
        store::ensure_schema(g.conn())?;
        store::put_object(g.conn(), &row(cfg, calendar, &href, &uid, etag, ics))
    })?;
    Ok(href)
}

fn cached<A: GraphAccess + ?Sized>(
    access: &A,
    cfg: &Config,
    href: &str,
) -> Result<Option<ObjectRow>> {
    access.with(|g| {
        store::ensure_schema(g.conn())?;
        store::object(g.conn(), &cfg.account, href)
    })
}

/// After a 412: caches the server copy, or forgets the object if it is gone.
async fn refetch<A: GraphAccess + ?Sized>(
    access: &A,
    client: &DavClient,
    old: ObjectRow,
) -> Result<Option<ObjectRow>> {
    match client.get(&old.href).await {
        Ok(obj) => {
            let fresh = ObjectRow {
                etag: obj.etag,
                ics: obj.ics,
                ..old
            };
            access.with(|g| store::put_object(g.conn(), &fresh))?;
            Ok(Some(fresh))
        }
        Err(Error::Status { status: 404, .. }) => {
            access.with(|g| store::delete_object(g.conn(), &old.account, &old.href))?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn conflict_note(graph: &Graph, server: &EventDraft) -> Result<()> {
    let when = if server.all_day {
        "all day".to_string()
    } else {
        format!(
            "{}-{}",
            server.start.format("%H:%M"),
            server.end.format("%H:%M")
        )
    };
    let mut note = format!(
        "CalDAV conflict: remote version of an event (older, kept as note)\n{when} {}",
        server.summary
    );
    for extra in [&server.location, &server.description] {
        if !extra.is_empty() {
            note.push('\n');
            note.push_str(extra);
        }
    }
    let journal = graph.journal(server.start.date())?;
    graph.insert_block(journal.id, Placement::LastChildOf(None), &note)?;
    Ok(())
}

/// Pushes the change `base` → `draft` of an event.
pub async fn update_event<A: GraphAccess + ?Sized>(
    access: &A,
    client: &DavClient,
    cfg: &Config,
    target: &EventRef,
    scope: EventScope,
    base: &EventDraft,
    draft: &EventDraft,
) -> Result<EventOutcome> {
    draft.check()?;
    let mut current = cached(access, cfg, &target.href)?;
    for attempt in 0..2 {
        let Some(mut obj) = current.take() else { break };
        let now = access.with(now_utc);
        let mut cal = parse_calendar(&obj.ics)?;
        if master_index(&cal, &target.uid).is_none() && target.instance.is_none() {
            break;
        }
        let server = apply_edit(&mut cal, target, scope, base, draft, cfg.tz, now)?;
        let ics = ical::serialize(&cal);
        match client.put(&obj.href, &ics, Some(&obj.etag)).await {
            Ok(etag) => {
                obj.etag = etag;
                obj.ics = ics;
                access.with(|g| {
                    store::put_object(g.conn(), &obj)?;
                    server.as_ref().map_or(Ok(()), |s| conflict_note(g, s))
                })?;
                return Ok(match server {
                    Some(_) => EventOutcome::Conflict,
                    None => EventOutcome::Done,
                });
            }
            Err(Error::PreconditionFailed(_)) if attempt == 0 => {
                current = refetch(access, client, obj).await?;
            }
            Err(e) => return Err(e),
        }
    }
    // Deleted on the server while being edited: the edit wins.
    create_event(access, client, cfg, &target.calendar, draft).await?;
    Ok(EventOutcome::Done)
}

/// Deletes an event, or one occurrence of a series. `base` is the event as the user saw it.
pub async fn delete_event<A: GraphAccess + ?Sized>(
    access: &A,
    client: &DavClient,
    cfg: &Config,
    target: &EventRef,
    scope: EventScope,
    base: &EventDraft,
) -> Result<EventOutcome> {
    let mut current = cached(access, cfg, &target.href)?;
    for attempt in 0..2 {
        let Some(mut obj) = current.take() else { break };
        let now = access.with(now_utc);
        let mut cal = parse_calendar(&obj.ics)?;
        let Some(seen) = current_draft(&cal, &target.uid, target.instance, cfg.tz) else {
            break;
        };
        // A series is compared occurrence by occurrence: only the one shown is known.
        if seen != *base {
            return Ok(EventOutcome::Kept);
        }
        let left = apply_delete(&mut cal, target, scope, cfg.tz, now)?;
        let sent = if left {
            let ics = ical::serialize(&cal);
            client
                .put(&obj.href, &ics, Some(&obj.etag))
                .await
                .map(|etag| Some((etag, ics)))
        } else {
            client
                .delete(&obj.href, Some(&obj.etag))
                .await
                .map(|()| None)
        };
        match sent {
            Ok(Some((etag, ics))) => {
                obj.etag = etag;
                obj.ics = ics;
                access.with(|g| store::put_object(g.conn(), &obj))?;
                return Ok(EventOutcome::Done);
            }
            Ok(None) => {
                access.with(|g| store::delete_object(g.conn(), &obj.account, &obj.href))?;
                return Ok(EventOutcome::Done);
            }
            Err(Error::PreconditionFailed(_)) if attempt == 0 => {
                current = refetch(access, client, obj).await?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(EventOutcome::Done)
}
