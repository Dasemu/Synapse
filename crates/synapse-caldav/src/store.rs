//! `caldav_*` tables living in the graph database (sync tokens, etags, uid <-> block ids).
//! Calendars and objects are keyed by account and href: two servers may use the same paths.

use crate::Result;
use rusqlite::{Connection, OptionalExtension, params};

/// Account id of rows written before there were several accounts.
pub const DEFAULT_ACCOUNT: &str = "default";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS caldav_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS caldav_calendar (
    account TEXT NOT NULL,
    href TEXT NOT NULL,
    name TEXT NOT NULL,
    events INTEGER NOT NULL,
    tasks INTEGER NOT NULL,
    ctag TEXT,
    sync_token TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (account, href)
);
-- One row per remote calendar object. `ics` is the last server version (needed to edit a task
-- without losing unknown properties and to answer events_for_day offline).
CREATE TABLE IF NOT EXISTS caldav_object (
    account TEXT NOT NULL,
    href TEXT NOT NULL,
    calendar TEXT NOT NULL,
    uid TEXT NOT NULL,
    kind TEXT NOT NULL,
    etag TEXT NOT NULL,
    ics TEXT NOT NULL,
    block_id TEXT,
    synced_content TEXT,
    PRIMARY KEY (account, href)
);
CREATE INDEX IF NOT EXISTS caldav_object_cal ON caldav_object(calendar, kind);
CREATE INDEX IF NOT EXISTS caldav_object_uid ON caldav_object(uid);
CREATE INDEX IF NOT EXISTS caldav_object_block ON caldav_object(block_id);
-- Event occurrences materialised as journal blocks.
CREATE TABLE IF NOT EXISTS caldav_event_block (
    uid TEXT NOT NULL,
    day TEXT NOT NULL,
    block_id TEXT NOT NULL,
    content TEXT NOT NULL,
    PRIMARY KEY (uid, day, block_id)
);
"#;

/// Moves the single-account tables (keyed by href alone) to [`DEFAULT_ACCOUNT`].
const FROM_SINGLE_ACCOUNT: &str = r#"
ALTER TABLE caldav_calendar RENAME TO caldav_calendar_v1;
ALTER TABLE caldav_object RENAME TO caldav_object_v1;
DROP INDEX IF EXISTS caldav_object_cal;
DROP INDEX IF EXISTS caldav_object_uid;
DROP INDEX IF EXISTS caldav_object_block;
"#;

const COPY_SINGLE_ACCOUNT: &str = r#"
INSERT INTO caldav_calendar(account, href, name, events, tasks, ctag, sync_token)
    SELECT 'default', href, name, events, tasks, ctag, sync_token FROM caldav_calendar_v1;
INSERT INTO caldav_object(account, href, calendar, uid, kind, etag, ics, block_id, synced_content)
    SELECT 'default', href, calendar, uid, kind, etag, ics, block_id, synced_content FROM caldav_object_v1;
UPDATE caldav_meta SET key = key || ':default' WHERE key IN ('home', 'enabled_at');
DROP TABLE caldav_calendar_v1;
DROP TABLE caldav_object_v1;
"#;

pub fn ensure_schema(conn: &Connection) -> Result<()> {
    let single_account: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='caldav_object')
            AND NOT EXISTS(SELECT 1 FROM pragma_table_info('caldav_object') WHERE name='account')",
        [],
        |r| r.get(0),
    )?;
    if !single_account {
        conn.execute_batch(SCHEMA)?;
        return Ok(());
    }
    conn.execute_batch("SAVEPOINT caldav_migrate")?;
    let done = conn
        .execute_batch(FROM_SINGLE_ACCOUNT)
        .and_then(|()| conn.execute_batch(SCHEMA))
        .and_then(|()| conn.execute_batch(COPY_SINGLE_ACCOUNT));
    match done {
        Ok(()) => conn.execute_batch("RELEASE caldav_migrate")?,
        Err(e) => {
            conn.execute_batch("ROLLBACK TO caldav_migrate; RELEASE caldav_migrate")?;
            return Err(e.into());
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct CalendarRow {
    pub account: String,
    pub href: String,
    pub name: String,
    pub events: bool,
    pub tasks: bool,
    pub ctag: Option<String>,
    pub sync_token: Option<String>,
    /// Whether the user wants this calendar synced.
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct ObjectRow {
    pub account: String,
    pub href: String,
    pub calendar: String,
    pub uid: String,
    pub kind: String,
    pub etag: String,
    pub ics: String,
    pub block_id: Option<String>,
    pub synced_content: Option<String>,
}

const OBJ_COLS: &str = "href, calendar, uid, kind, etag, ics, block_id, synced_content, account";

fn obj_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ObjectRow> {
    Ok(ObjectRow {
        href: r.get(0)?,
        calendar: r.get(1)?,
        uid: r.get(2)?,
        kind: r.get(3)?,
        etag: r.get(4)?,
        ics: r.get(5)?,
        block_id: r.get(6)?,
        synced_content: r.get(7)?,
        account: r.get(8)?,
    })
}

pub fn meta_get(c: &Connection, key: &str) -> Result<Option<String>> {
    Ok(
        c.query_row("SELECT value FROM caldav_meta WHERE key=?1", [key], |r| {
            r.get(0)
        })
        .optional()?,
    )
}

pub fn meta_set(c: &Connection, key: &str, value: &str) -> Result<()> {
    c.execute(
        "INSERT INTO caldav_meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value=?2",
        [key, value],
    )?;
    Ok(())
}

/// Calendars of one account, or of all of them.
pub fn calendars(c: &Connection, account: Option<&str>) -> Result<Vec<CalendarRow>> {
    let mut st = c.prepare(
        "SELECT href, name, events, tasks, ctag, sync_token, account, enabled FROM caldav_calendar
         WHERE (?1 IS NULL OR account=?1) ORDER BY account, name, href",
    )?;
    let rows = st
        .query_map([account], |r| {
            Ok(CalendarRow {
                href: r.get(0)?,
                name: r.get(1)?,
                events: r.get::<_, i64>(2)? != 0,
                tasks: r.get::<_, i64>(3)? != 0,
                ctag: r.get(4)?,
                sync_token: r.get(5)?,
                account: r.get(6)?,
                enabled: r.get::<_, i64>(7)? != 0,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows)
}

pub fn calendar(c: &Connection, account: &str, href: &str) -> Result<Option<CalendarRow>> {
    Ok(calendars(c, Some(account))?
        .into_iter()
        .find(|r| r.href == href))
}

/// Inserts or updates a calendar's descriptive fields, keeping its sync state.
pub fn upsert_calendar(
    c: &Connection,
    account: &str,
    name: &str,
    href: &str,
    events: bool,
    tasks: bool,
) -> Result<()> {
    c.execute(
        "INSERT INTO caldav_calendar(account, href, name, events, tasks) VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(account, href) DO UPDATE SET name=?3, events=?4, tasks=?5",
        params![account, href, name, events, tasks],
    )?;
    Ok(())
}

pub fn set_calendar_state(
    c: &Connection,
    account: &str,
    href: &str,
    ctag: Option<&str>,
    token: Option<&str>,
) -> Result<()> {
    c.execute(
        "UPDATE caldav_calendar SET ctag=COALESCE(?3, ctag), sync_token=COALESCE(?4, sync_token)
         WHERE account=?1 AND href=?2",
        params![account, href, ctag, token],
    )?;
    Ok(())
}

pub fn clear_calendar_token(c: &Connection, account: &str, href: &str) -> Result<()> {
    c.execute(
        "UPDATE caldav_calendar SET sync_token=NULL, ctag=NULL WHERE account=?1 AND href=?2",
        [account, href],
    )?;
    Ok(())
}

/// Drops the cached objects of a calendar. Task blocks stay in the graph.
fn forget_objects(c: &Connection, account: &str, href: &str) -> Result<()> {
    c.execute(
        "DELETE FROM caldav_object WHERE account=?1 AND calendar=?2",
        [account, href],
    )?;
    clear_calendar_token(c, account, href)
}

pub fn set_calendar_enabled(
    c: &Connection,
    account: &str,
    href: &str,
    enabled: bool,
) -> Result<()> {
    c.execute(
        "UPDATE caldav_calendar SET enabled=?3 WHERE account=?1 AND href=?2",
        params![account, href, enabled],
    )?;
    if !enabled {
        forget_objects(c, account, href)?;
    }
    Ok(())
}

/// A calendar that no longer exists on the server.
pub fn delete_calendar(c: &Connection, account: &str, href: &str) -> Result<()> {
    forget_objects(c, account, href)?;
    c.execute(
        "DELETE FROM caldav_calendar WHERE account=?1 AND href=?2",
        [account, href],
    )?;
    Ok(())
}

/// Forgets everything cached about an account. Blocks stay, with their `caldav-*` properties,
/// so that adding the account again links them instead of duplicating them.
pub fn delete_account(c: &Connection, account: &str) -> Result<()> {
    c.execute("DELETE FROM caldav_object WHERE account=?1", [account])?;
    c.execute("DELETE FROM caldav_calendar WHERE account=?1", [account])?;
    c.execute(
        "DELETE FROM caldav_meta WHERE key IN ('home:' || ?1, 'enabled_at:' || ?1)",
        [account],
    )?;
    Ok(())
}

pub fn object(c: &Connection, account: &str, href: &str) -> Result<Option<ObjectRow>> {
    Ok(c.query_row(
        &format!("SELECT {OBJ_COLS} FROM caldav_object WHERE account=?1 AND href=?2"),
        [account, href],
        obj_row,
    )
    .optional()?)
}

pub fn object_by_block(c: &Connection, block: &str) -> Result<Option<ObjectRow>> {
    Ok(c.query_row(
        &format!("SELECT {OBJ_COLS} FROM caldav_object WHERE block_id=?1"),
        [block],
        obj_row,
    )
    .optional()?)
}

pub fn objects(
    c: &Connection,
    account: Option<&str>,
    calendar: Option<&str>,
    kind: Option<&str>,
) -> Result<Vec<ObjectRow>> {
    let mut st = c.prepare(&format!(
        "SELECT {OBJ_COLS} FROM caldav_object WHERE (?1 IS NULL OR account=?1)
         AND (?2 IS NULL OR calendar=?2) AND (?3 IS NULL OR kind=?3) ORDER BY account, href"
    ))?;
    let rows = st
        .query_map(params![account, calendar, kind], obj_row)?
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows)
}

pub fn put_object(c: &Connection, o: &ObjectRow) -> Result<()> {
    c.execute(
        &format!(
            "INSERT INTO caldav_object({OBJ_COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(account, href) DO UPDATE SET calendar=?2, uid=?3, kind=?4, etag=?5, ics=?6, block_id=?7, synced_content=?8"
        ),
        params![o.href, o.calendar, o.uid, o.kind, o.etag, o.ics, o.block_id, o.synced_content, o.account],
    )?;
    Ok(())
}

pub fn delete_object(c: &Connection, account: &str, href: &str) -> Result<()> {
    c.execute(
        "DELETE FROM caldav_object WHERE account=?1 AND href=?2",
        [account, href],
    )?;
    Ok(())
}
