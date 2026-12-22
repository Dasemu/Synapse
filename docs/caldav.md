# CalDAV (`synapse-caldav`)

Two-way sync of CalDAV calendars (VEVENT) and task lists (VTODO) with a Synapse graph.

## In the app
Settings → Calendars: add one or more accounts (server address, user, app password; on
Nextcloud create one under Security). *Test* signs in and lists the calendars without saving.
Each calendar or task list can be switched off; new journal tasks go to the chosen list, else
to the first task list of the first account that has one. Sync runs at start, every 5–60
minutes (default 15, or only by hand) and with *Sync now*; the last error is shown there.

Each journal day lists its events (from the local cache, so also offline). Tap one to edit or
delete it, or use *Add event*. For recurring events choose *This event* or *All events*.
Open pages re-read their blocks after a sync; text being typed is kept.

Account settings (and CA certificates) live in `app-settings.json`; passwords only in the OS
keystore. The `caldav_*` cache is per device. A task block that arrived through notes sync is
linked to its remote task instead of being duplicated.

Times use the device's IANA time zone, read in Rust (`iana-time-zone`).

### Private certificate authorities
*Choose CA certificate* adds a PEM file to the bundled roots for that account. Certificates
are always verified. The server certificate must be issued by that CA and name the host; a
single self-signed certificate marked `CA:TRUE` (the `openssl req -x509` default) is rejected,
so create a small CA and sign the server certificate with it.

## Library usage
```rust
let client = DavClient::with_ca("https://cloud.example.com", Credentials { username, password }, ca_pem)?;
let mut cfg = Config::new(chrono_tz::Europe::Madrid);   // viewer zone
cfg.account = "home".into();                            // caches are kept per account
let report = synapse_caldav::sync(&shared, &client, &cfg).await?;   // pull, then push
let events = events_for_day(&graph, date, cfg.tz)?;                // from the local cache
materialize_day(&graph, date, cfg.tz)?;                            // optional: events as blocks
```
Credentials are passed by the caller and never stored.

### Locking
`sync` and the event functions take a `GraphAccess`: a `Graph` or a `Mutex<Graph>`. The graph is
only reached in short steps between requests, never across one, so the app's editor shares the
same `Arc<Mutex<Graph>>` and stays responsive (`CalendarService` in `synapse-ffi`). A second
`Graph` on the same directory was avoided: one connection and one clock is simpler to reason
about. Syncs and event edits run one at a time. A block edited while its upload is in flight
is detected on the next sync.

## Protocol
Discovery: `/.well-known/caldav` → `current-user-principal` → `calendar-home-set`. Changes come
from `sync-collection` (RFC 6578); servers without it (or rejecting the token) fall back to
ctag + etag listing. Changed objects are fetched with `calendar-multiget`; writes are `PUT`
with `If-Match` (or `If-None-Match: *` for creation) and `DELETE` with `If-Match`. TLS is
rustls with the bundled webpki roots plus the account's CA certificate. Requests time out
after 60 s.

## Mapping
| Synapse block | VTODO |
|---|---|
| `TODO`/`LATER` | `STATUS:NEEDS-ACTION` |
| `DOING`/`NOW` | `IN-PROCESS` |
| `DONE` | `COMPLETED` + `PERCENT-COMPLETE:100` + `COMPLETED` |
| `CANCELED` | `CANCELLED` |
| `[#A]`/`[#B]`/`[#C]` | `PRIORITY` 1/5/9 (read back: 1–4 A, 5 B, 6–9 C) |
| `SCHEDULED: <2026-10-21 Wed [14:00]>` | `DTSTART` (date, or zoned time in `Config::tz`) |
| `DEADLINE: <…>` | `DUE` |
| other lines | `DESCRIPTION` |

Block properties: `caldav-uid::`, `caldav-calendar::` (list href). Unknown VTODO properties are
preserved on write-back (the last server copy is cached and edited in place). Remote tasks with
no block yet are created on a page named after the task list.

New tasks: a block in a **journal** that starts with a marker (not `DONE`/`CANCELED`), has no
`caldav-uid`, and was edited after the account's first sync is created in the default task list
(`Config::default_task_calendar`, else the first list supporting VTODO, by name) of the one
account with `Config::create_tasks`. Older journals are never scanned, so imported history is
not uploaded.

Recurring tasks: marking the block `DONE` completes only the current occurrence. `DTSTART`/`DUE`
advance to the next one per `RRULE` (skipping `EXDATE`; `COUNT` shrinks, `UNTIL` is honoured),
the block goes back to `TODO` with the new dates, and the last occurrence completes the task.
A rule that cannot be expanded is reported and the server is left alone.

## Events
Events live only in the cache (`caldav_object.ics`). `events_for_day` / `events_between` expand
`RRULE`/`EXDATE`/`RECURRENCE-ID` overrides, convert zones (`TZID`, UTC, floating, all-day) to the
viewer zone and skip `CANCELLED`. `materialize_day` writes `10:00-10:30 [[Standup]]` blocks in
that day's journal (property `caldav-event`); recurring meetings link to a page named after
the summary. It is idempotent, refreshes unedited blocks and removes blocks of vanished events.
Event blocks are not pushed back; the app does not materialise them.

### Editing events
`events::{create_event, update_event, delete_event}` write immediately (they need the server).
Edits change the last server copy, so alarms, attendees and unknown properties survive. New
events are written in UTC; edited ones keep their zone. *This event* adds or changes a
`RECURRENCE-ID` override, deleting it adds an `EXDATE`. *All events* changes the master and
moves `EXDATE`, overrides and `UNTIL` with it.

## Conflicts
If a task changed on both sides since the last sync, the newer one wins (remote
`LAST-MODIFIED`/`DTSTAMP` vs block `updated_at`); the loser is kept as a child block
(`CalDAV conflict: … version (older, kept as note)`). A 412 on push triggers a re-fetch, the same
resolution and one retry. Delete vs edit: the edit wins (the block is detached and re-pushed).

Events: only the fields the user changed are applied to the server copy. If the server had
changed one of them differently, the user's (newer) edit wins and the server version is noted
in that day's journal. A delete of an event that changed is not performed; an edit of an event
that was deleted creates it again (as a single event).

## Tables (graph DB)
`caldav_meta`, `caldav_calendar` (ctag, sync token, enabled), `caldav_object` (href, uid, etag,
last server ICS, block id, last synced content), `caldav_event_block`. Calendars and objects
are keyed by account and href; tables from before accounts move to the account `default`.

## Known limits
- Alarms and attendees are preserved but not shown, edited or notified.
- New events cannot be made recurring, and the repeat rule of a series cannot be changed.
- A series with fixed days (`BYDAY`...) cannot move to another day as a whole, nor switch
  between timed and all-day. Single occurrences can.
- No "this and following events".
- Events cannot move between calendars.
- Editing events needs a connection; there is no offline queue.
- No background sync while the app is closed (Android included).
- Accounts are set up per device.
