//! Completing one occurrence of a recurring VTODO.

use crate::calendar::{DtValue, Todo, TodoStatus, add, rrule_text};
use crate::ical::{Component, Prop};
use crate::{Error, Result};
use chrono::{NaiveDateTime, NaiveTime};

/// What completing the current occurrence does to a recurring task.
#[derive(Debug, Clone, PartialEq)]
pub enum Completion {
    /// It was the last one (COUNT/UNTIL reached): complete the task itself.
    Last,
    /// Advance DTSTART/DUE; `rrule` is the rule to store (COUNT shrinks).
    Next { todo: Box<Todo>, rrule: String },
}

fn wall(v: &DtValue) -> NaiveDateTime {
    match v {
        DtValue::Date(d) => d.and_time(NaiveTime::MIN),
        DtValue::Floating(n) | DtValue::Zoned(_, n) => *n,
        DtValue::Utc(u) => u.naive_utc(),
    }
}

/// `master` is the server's VTODO (its DTSTART, else DUE, anchors the rule) and `done` the
/// task as the user left it, marked completed.
pub fn complete_occurrence(master: &Component, done: &Todo) -> Result<Completion> {
    let rule = master
        .prop("RRULE")
        .ok_or_else(|| Error::Ical("not a recurring task".into()))?
        .value
        .clone();
    let anchor = master
        .prop("DTSTART")
        .or_else(|| master.prop("DUE"))
        .and_then(DtValue::parse)
        .ok_or_else(|| Error::Ical("recurring task without DTSTART or DUE".into()))?;

    // COUNT includes excluded instances, so walk the rule without EXDATE.
    let mut bare = master.clone();
    bare.remove("EXDATE");
    let set = rrule_text(&bare, &anchor)
        .and_then(|t| t.parse::<rrule::RRuleSet>().ok())
        .ok_or_else(|| Error::Ical(format!("unsupported recurrence rule: {rule}")))?;
    let excluded: Vec<NaiveDateTime> = master
        .props_named("EXDATE")
        .flat_map(|p| {
            p.value.split(',').filter_map(|v| {
                DtValue::parse(&Prop {
                    value: v.to_string(),
                    ..p.clone()
                })
            })
        })
        .map(|v| match (&anchor, v) {
            (DtValue::Zoned(tz, _), DtValue::Utc(u)) => u.with_timezone(tz).naive_local(),
            (_, v) => wall(&v),
        })
        .collect();

    let current = wall(&anchor);
    let next = set
        .all(2000)
        .dates
        .into_iter()
        .map(|d| match &anchor {
            DtValue::Zoned(tz, _) => d.with_timezone(tz).naive_local(),
            _ => d.naive_utc(),
        })
        .enumerate()
        .find(|(_, at)| *at > current && !excluded.contains(at));
    let Some((index, at)) = next else {
        return Ok(Completion::Last);
    };

    let delta = at - current;
    let mut todo = done.clone();
    todo.status = TodoStatus::NeedsAction;
    todo.completed = None;
    todo.percent = None;
    todo.start = done.start.as_ref().map(|v| add(v, delta));
    todo.due = done.due.as_ref().map(|v| add(v, delta));
    let rrule = rule
        .split(';')
        .map(|kv| {
            match kv
                .strip_prefix("COUNT=")
                .and_then(|n| n.parse::<usize>().ok())
            {
                Some(n) => format!("COUNT={}", n.saturating_sub(index).max(1)),
                None => kv.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(";");
    Ok(Completion::Next {
        todo: Box::new(todo),
        rrule,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::{master_todo, parse_calendar};

    fn advance(props: &str) -> Completion {
        let cal = parse_calendar(&format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\n{props}END:VTODO\r\nEND:VCALENDAR\r\n"
        ))
        .unwrap();
        let master = master_todo(&cal).unwrap();
        let mut done = Todo::from_component(master).unwrap();
        done.status = TodoStatus::Completed;
        complete_occurrence(master, &done).unwrap()
    }

    fn next(c: Completion) -> (Todo, String) {
        match c {
            Completion::Next { todo, rrule } => (*todo, rrule),
            Completion::Last => panic!("expected another occurrence"),
        }
    }

    fn prop(v: &Option<DtValue>) -> String {
        v.as_ref().unwrap().to_prop("X").value
    }

    #[test]
    fn advances_start_and_due_together() {
        let (t, rule) = next(advance(
            "DTSTART;VALUE=DATE:20261020\r\nDUE;VALUE=DATE:20261022\r\nRRULE:FREQ=WEEKLY\r\n",
        ));
        assert_eq!(t.status, TodoStatus::NeedsAction);
        assert!(t.completed.is_none());
        assert_eq!(
            (prop(&t.start), prop(&t.due)),
            ("20261027".into(), "20261029".into())
        );
        assert_eq!(rule, "FREQ=WEEKLY");
    }

    #[test]
    fn count_exdate_until_and_dst() {
        // COUNT shrinks by the instances consumed, excluded ones included.
        let (t, rule) = next(advance(
            "DUE;VALUE=DATE:20261001\r\nRRULE:FREQ=DAILY;COUNT=4\r\nEXDATE;VALUE=DATE:20261002\r\n",
        ));
        assert_eq!(prop(&t.due), "20261003");
        assert_eq!(rule, "FREQ=DAILY;COUNT=2");
        assert_eq!(
            advance("DUE;VALUE=DATE:20261004\r\nRRULE:FREQ=DAILY;COUNT=1\r\n"),
            Completion::Last
        );
        assert_eq!(
            advance("DUE;VALUE=DATE:20261004\r\nRRULE:FREQ=DAILY;UNTIL=20261004\r\n"),
            Completion::Last
        );
        // The wall-clock time survives the DST change of 25 October 2026.
        let (t, _) = next(advance(
            "DTSTART;TZID=Europe/Madrid:20261024T090000\r\nRRULE:FREQ=DAILY\r\n",
        ));
        assert_eq!(prop(&t.start), "20261025T090000");
        assert!(t.due.is_none());
    }
}
