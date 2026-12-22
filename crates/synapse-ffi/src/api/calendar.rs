//! CalDAV accounts, events and tasks (`synapse-caldav`).
//!
//! The graph is shared with the editor and locked only for the short steps between network
//! calls (`synapse_caldav::GraphAccess`), so typing is never blocked by a slow server. A
//! second `Graph` on the same directory would not be safe: both would issue hybrid-clock
//! timestamps with the same actor. Network operations run one at a time.
//!
//! Times cross the boundary as `YYYY-MM-DDTHH:MM` in the device's time zone; `end` is
//! exclusive (for all-day events, midnight after the last day).

use super::graph::SynapseGraph;
use anyhow::{Context, Result, anyhow};
use chrono::{NaiveDate, NaiveDateTime};
use chrono_tz::Tz;
use flutter_rust_bridge::frb;
use std::sync::{Arc, Mutex, MutexGuard};
use synapse_caldav::events::{self, EventRef, EventScope};
use synapse_caldav::{
    Config, Credentials, DavClient, EventDraft, EventOutcome, GraphAccess, events_between, store,
    sync,
};
use synapse_core::Graph;

/// How to reach one account. The password is only held for the duration of a call.
pub struct CalendarAccountData {
    pub id: String,
    pub url: String,
    pub username: String,
    pub password: String,
    /// Extra trusted CA certificates (PEM), for servers with a private CA.
    pub ca_pem: Option<String>,
}

/// A calendar or task list of an account.
pub struct CalendarSourceData {
    pub account: String,
    pub href: String,
    pub name: String,
    pub events: bool,
    pub tasks: bool,
    pub enabled: bool,
}

pub struct CalendarSyncOutcome {
    pub calendars: u32,
    /// Blocks in the graph may have changed.
    pub changed: bool,
    pub conflicts: u32,
    pub warnings: Vec<String>,
}

#[derive(Clone)]
pub struct CalendarEventFields {
    pub summary: String,
    pub start: String,
    pub end: String,
    pub all_day: bool,
    pub location: String,
    pub description: String,
}

/// One occurrence of an event.
#[derive(Clone)]
pub struct CalendarEventData {
    pub account: String,
    /// Href of its calendar.
    pub calendar: String,
    pub calendar_name: String,
    pub href: String,
    pub uid: String,
    /// Set for recurring events: identifies the occurrence within the series.
    pub instance: Option<String>,
    pub fields: CalendarEventFields,
}

pub enum CalendarSaveResult {
    Saved,
    /// Saved over a change made elsewhere, which was noted in the day's journal.
    Conflict,
    /// Not deleted: the event changed on the server.
    Kept,
}

const STAMP: &str = "%Y-%m-%dT%H:%M";

fn stamp(t: NaiveDateTime) -> String {
    t.format(STAMP).to_string()
}

fn parse_stamp(s: &str) -> Result<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s, STAMP).with_context(|| format!("bad date and time: {s}"))
}

fn parse_day(s: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").with_context(|| format!("bad date: {s}"))
}

fn device_zone() -> Result<Tz> {
    let name = iana_time_zone::get_timezone().context("cannot read the device time zone")?;
    name.parse()
        .map_err(|_| anyhow!("unknown device time zone: {name}"))
}

fn draft(f: &CalendarEventFields) -> Result<EventDraft> {
    Ok(EventDraft {
        summary: f.summary.trim().to_string(),
        start: parse_stamp(&f.start)?,
        end: parse_stamp(&f.end)?,
        all_day: f.all_day,
        location: f.location.trim().to_string(),
        description: f.description.trim().to_string(),
    })
}

/// What the user was shown: compared with the server copy, so left exactly as received.
fn base(f: &CalendarEventFields) -> Result<EventDraft> {
    Ok(EventDraft {
        summary: f.summary.clone(),
        location: f.location.clone(),
        description: f.description.clone(),
        ..draft(f)?
    })
}

fn event_ref(e: &CalendarEventData) -> Result<EventRef> {
    Ok(EventRef {
        calendar: e.calendar.clone(),
        href: e.href.clone(),
        uid: e.uid.clone(),
        instance: e.instance.as_deref().map(parse_stamp).transpose()?,
    })
}

fn scope(series: bool) -> EventScope {
    if series {
        EventScope::Series
    } else {
        EventScope::Occurrence
    }
}

fn saved(o: EventOutcome) -> CalendarSaveResult {
    match o {
        EventOutcome::Done => CalendarSaveResult::Saved,
        EventOutcome::Conflict => CalendarSaveResult::Conflict,
        EventOutcome::Kept => CalendarSaveResult::Kept,
    }
}

/// The error and its causes on one line (HTTP errors hide the reason in the cause).
fn explain(e: synapse_caldav::Error) -> anyhow::Error {
    let mut text = e.to_string();
    let mut cause = std::error::Error::source(&e);
    while let Some(c) = cause {
        let c_text = c.to_string();
        if !text.contains(&c_text) {
            text = format!("{text}: {c_text}");
        }
        cause = c.source();
    }
    anyhow!(text)
}

fn client(a: &CalendarAccountData) -> Result<DavClient> {
    DavClient::with_ca(
        a.url.trim(),
        Credentials {
            username: a.username.clone(),
            password: a.password.clone(),
        },
        a.ca_pem.as_deref().map(str::as_bytes),
    )
    .map_err(explain)
}

fn block_on<T>(f: impl std::future::Future<Output = synapse_caldav::Result<T>>) -> Result<T> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(f)
        .map_err(explain)
}

/// CalDAV on top of the open graph.
#[frb(opaque)]
pub struct CalendarService {
    graph: Arc<Mutex<Graph>>,
    /// Held during syncs and event edits.
    busy: Mutex<()>,
}

impl CalendarService {
    #[frb(sync)]
    pub fn open(graph: &SynapseGraph) -> CalendarService {
        CalendarService {
            graph: graph.shared(),
            busy: Mutex::new(()),
        }
    }

    fn busy(&self) -> MutexGuard<'_, ()> {
        self.busy.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn with<T>(&self, f: impl FnOnce(&Graph) -> synapse_caldav::Result<T>) -> Result<T> {
        self.graph
            .with(|g| {
                store::ensure_schema(g.conn())?;
                f(g)
            })
            .map_err(explain)
    }

    fn config(&self, account: &str) -> Result<Config> {
        let mut cfg = Config::new(device_zone()?);
        cfg.account = account.to_string();
        Ok(cfg)
    }

    /// Signs in and lists the account's calendars, without storing anything.
    pub fn test(&self, account: CalendarAccountData) -> Result<Vec<CalendarSourceData>> {
        let client = client(&account)?;
        let found = block_on(async {
            let home = client.discover().await?;
            client.list_calendars(&home).await
        })?;
        Ok(found
            .into_iter()
            .filter(|c| c.supports_events || c.supports_tasks)
            .map(|c| CalendarSourceData {
                account: account.id.clone(),
                href: c.href,
                name: c.name,
                events: c.supports_events,
                tasks: c.supports_tasks,
                enabled: true,
            })
            .collect())
    }

    /// Calendars seen by past syncs, for every account.
    pub fn sources(&self) -> Result<Vec<CalendarSourceData>> {
        let rows = self.with(|g| store::calendars(g.conn(), None))?;
        Ok(rows
            .into_iter()
            .map(|c| CalendarSourceData {
                account: c.account,
                href: c.href,
                name: c.name,
                events: c.events,
                tasks: c.tasks,
                enabled: c.enabled,
            })
            .collect())
    }

    pub fn set_source_enabled(&self, account: String, href: String, enabled: bool) -> Result<()> {
        let _busy = self.busy();
        self.with(|g| store::set_calendar_enabled(g.conn(), &account, &href, enabled))
    }

    /// Forgets the account's cached calendars and events. Task blocks stay.
    pub fn remove_account(&self, account: String) -> Result<()> {
        let _busy = self.busy();
        self.with(|g| store::delete_account(g.conn(), &account))
    }

    /// Two-way sync of one account. `create_tasks` uploads new journal tasks to it (to
    /// `task_list`, else its first task list).
    pub fn sync_account(
        &self,
        account: CalendarAccountData,
        create_tasks: bool,
        task_list: Option<String>,
    ) -> Result<CalendarSyncOutcome> {
        let _busy = self.busy();
        let client = client(&account)?;
        let mut cfg = self.config(&account.id)?;
        cfg.create_tasks = create_tasks;
        cfg.default_task_calendar = task_list;
        let rep = block_on(sync(&*self.graph, &client, &cfg))?;
        let changed = rep.tasks_pulled
            + rep.removed_remote
            + rep.tasks_created_remote
            + rep.tasks_updated_remote
            + rep.conflicts
            > 0;
        Ok(CalendarSyncOutcome {
            calendars: rep.calendars as u32,
            changed,
            conflicts: rep.conflicts as u32,
            warnings: rep.warnings,
        })
    }

    /// Events of a day (`YYYY-MM-DD`) from the local cache: works offline.
    pub fn events(&self, day: String) -> Result<Vec<CalendarEventData>> {
        let day = parse_day(&day)?;
        let tz = device_zone()?;
        let (occurrences, rows) = self.with(|g| {
            let next = day + chrono::Duration::days(1);
            let occurrences = events_between(g, day, next, tz)?;
            let mut rows = Vec::new();
            for o in &occurrences {
                rows.push(store::object(g.conn(), &o.account, &o.href)?);
            }
            Ok((occurrences, rows))
        })?;
        Ok(occurrences
            .into_iter()
            .zip(rows)
            .filter_map(|(o, row)| {
                Some(CalendarEventData {
                    account: o.account,
                    calendar: row?.calendar,
                    calendar_name: o.calendar,
                    href: o.href,
                    uid: o.uid,
                    instance: o.instance.map(stamp),
                    fields: CalendarEventFields {
                        summary: o.summary,
                        start: stamp(o.start),
                        end: stamp(o.end),
                        all_day: o.all_day,
                        location: o.location.unwrap_or_default(),
                        description: o.description.unwrap_or_default(),
                    },
                })
            })
            .collect())
    }

    pub fn create_event(
        &self,
        account: CalendarAccountData,
        calendar: String,
        fields: CalendarEventFields,
    ) -> Result<()> {
        let _busy = self.busy();
        let client = client(&account)?;
        let cfg = self.config(&account.id)?;
        let draft = draft(&fields)?;
        block_on(events::create_event(
            &*self.graph,
            &client,
            &cfg,
            &calendar,
            &draft,
        ))?;
        Ok(())
    }

    /// Saves `fields` over `event` (as last shown). `series` edits every occurrence.
    pub fn update_event(
        &self,
        account: CalendarAccountData,
        event: CalendarEventData,
        fields: CalendarEventFields,
        series: bool,
    ) -> Result<CalendarSaveResult> {
        let _busy = self.busy();
        let client = client(&account)?;
        let cfg = self.config(&account.id)?;
        let outcome = block_on(events::update_event(
            &*self.graph,
            &client,
            &cfg,
            &event_ref(&event)?,
            scope(series),
            &base(&event.fields)?,
            &draft(&fields)?,
        ))?;
        Ok(saved(outcome))
    }

    pub fn delete_event(
        &self,
        account: CalendarAccountData,
        event: CalendarEventData,
        series: bool,
    ) -> Result<CalendarSaveResult> {
        let _busy = self.busy();
        let client = client(&account)?;
        let cfg = self.config(&account.id)?;
        let outcome = block_on(events::delete_event(
            &*self.graph,
            &client,
            &cfg,
            &event_ref(&event)?,
            scope(series),
            &base(&event.fields)?,
        ))?;
        Ok(saved(outcome))
    }
}
