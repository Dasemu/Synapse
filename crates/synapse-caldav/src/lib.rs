//! CalDAV events and VTODO tasks, two-way with Synapse. See `docs/caldav.md`.

pub mod calendar;
pub mod dav;
mod error;
pub mod events;
pub mod ical;
pub mod mapping;
pub mod recur;
pub mod store;
pub mod sync;
pub mod xml;

pub use dav::{CalendarInfo, Credentials, DavClient};
pub use error::{Error, Result};
pub use events::{EventDraft, EventOutcome};
pub use store::DEFAULT_ACCOUNT;
pub use sync::{
    Config, GraphAccess, SyncReport, events_between, events_for_day, materialize_day,
    refresh_calendars, sync,
};
