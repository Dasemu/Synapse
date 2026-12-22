//! Spaced repetition of cards and resurfacing of old notes (`docs/review.md`).
//!
//! Review state lives in the module data store under the reserved id [`REVIEW_MODULE`]: it
//! syncs through the op log (last writer wins per card) without touching note text, the
//! activity trail or `updated_at`.

use crate::error::{Error, Result};
use crate::model::{Block, BlockId, Page, PageId};
use crate::store::{BLOCK_COLS, Graph, block_row, parse_day, parse_id};
use chrono::{Datelike, Days, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Module data namespace of the review state; no installable module may use this id.
pub const REVIEW_MODULE: &str = "synapse.review";

const DAY_MS: i64 = 86_400_000;
/// A note is "forgotten" after this many days without a visit or an edit.
const FORGOTTEN_DAYS: i64 = 30;
/// Lowest connection strength (linking pages plus synapse weights) worth resurfacing.
const FORGOTTEN_STRENGTH: f64 = 2.0;
const DISMISS_DAYS: u64 = 90;
const MAX_INTERVAL_DAYS: u32 = 36_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grade {
    Again,
    Hard,
    Good,
    Easy,
}

/// SM-2 state of one card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    /// Successful reviews in a row.
    pub reps: u32,
    pub interval_days: u32,
    pub ease: f64,
    pub due: NaiveDate,
    #[serde(default)]
    pub lapses: u32,
}

/// The next state after grading a card on `today` (`prev` is `None` for a new card).
///
/// SM-2 with its ease formula (again, hard, good, easy are qualities 1, 3, 4, 5). Unlike
/// plain SM-2, the grade also changes the interval, so the four answers differ.
pub fn sm2(prev: Option<&Schedule>, grade: Grade, today: NaiveDate) -> Schedule {
    let (reps, interval, ease, lapses) = match prev {
        Some(s) => (s.reps, s.interval_days, s.ease, s.lapses),
        None => (0, 0, 2.5, 0),
    };
    let q = match grade {
        Grade::Again => 1.0,
        Grade::Hard => 3.0,
        Grade::Good => 4.0,
        Grade::Easy => 5.0,
    };
    let next_ease = (ease + 0.1 - (5.0 - q) * (0.08 + (5.0 - q) * 0.02)).max(1.3);
    let grown = |factor: f64| {
        ((f64::from(interval) * factor).round() as u32).max(interval.saturating_add(1))
    };
    let days = match (grade, reps) {
        (Grade::Again, _) => 0,
        (Grade::Hard | Grade::Good, 0) => 1,
        (Grade::Easy, 0) => 4,
        (Grade::Hard, 1) => 3,
        (Grade::Good, 1) => 6,
        (Grade::Easy, 1) => 8,
        (Grade::Hard, _) => grown(1.2),
        (Grade::Good, _) => grown(ease),
        (Grade::Easy, _) => grown(ease * 1.3),
    }
    .min(MAX_INTERVAL_DAYS);
    let failed = grade == Grade::Again;
    Schedule {
        reps: if failed { 0 } else { reps.saturating_add(1) },
        interval_days: days,
        ease: next_ease,
        due: today
            .checked_add_days(Days::new(u64::from(days)))
            .unwrap_or(today),
        lapses: lapses.saturating_add(u32::from(failed && reps > 0)),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub block: Block,
    pub page_title: String,
    pub journal_date: Option<NaiveDate>,
    /// Question side (Markdown): the block without `#card`, clozes hidden.
    pub front: String,
    /// The block with its clozes revealed; `None` for a card without clozes.
    pub revealed: Option<String>,
    /// The block's subtree as (depth from 0, Markdown).
    pub back: Vec<(u32, String)>,
    pub schedule: Option<Schedule>,
}

impl Card {
    pub fn is_due(&self, today: NaiveDate) -> bool {
        self.schedule.as_ref().is_none_or(|s| s.due <= today)
    }
}

/// Replaces every `{{cloze text}}` outside code with `hidden` or with its text. Returns the
/// new content and whether there was a cloze.
fn clozes(content: &str, hide: bool) -> (String, bool) {
    const OPEN: &str = "{{cloze ";
    let mut out = String::new();
    let mut found = false;
    let mut in_code = false;
    let mut rest = content;
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            in_code = !in_code;
        }
        if !in_code
            && let Some(body) = rest.strip_prefix(OPEN)
            && let Some(end) = body.find("}}")
        {
            found = true;
            out.push_str(if hide { "[...]" } else { body[..end].trim() });
            rest = &body[end + 2..];
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    (out, found)
}

/// Drops the `#card` marker, keeping other tags such as `#cardio`.
fn strip_card_tag(content: &str) -> String {
    content
        .split('\n')
        .map(|line| {
            line.split(' ')
                .filter(|w| {
                    !w.eq_ignore_ascii_case("#card") && !w.eq_ignore_ascii_case("#[[card]]")
                })
                .collect::<Vec<_>>()
                .join(" ")
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct OnThisDay {
    pub page: PageId,
    pub date: NaiveDate,
    /// Whole months between that journal and today.
    pub months_ago: u32,
    /// First non-empty block.
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Forgotten {
    pub page: Page,
    /// Days since the last visit or edit.
    pub days: u32,
    /// Pages linking to it.
    pub links: u32,
}

impl Graph {
    fn review_state<T: serde::de::DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        Ok(self
            .module_data(REVIEW_MODULE, key)?
            .and_then(|v| serde_json::from_str(&v).ok()))
    }

    /// Every card: blocks tagged `#card` that have children (the answer) and blocks with a
    /// `{{cloze ...}}`. Templates are skipped. Ordered by creation.
    pub fn cards(&self) -> Result<Vec<Card>> {
        let columns = BLOCK_COLS
            .split(", ")
            .map(|c| format!("b.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let mut st = self.conn().prepare_cached(&format!(
            "SELECT {columns}, p.title, p.journal_date,
               EXISTS (SELECT 1 FROM refs r WHERE r.block_id=b.id AND r.target_key='card'
                       AND r.kind='tag')
             FROM blocks b JOIN pages p ON p.id = b.page_id
             WHERE p.kind != 'template'
               AND (b.id IN (SELECT block_id FROM refs WHERE target_key='card' AND kind='tag')
                    OR instr(b.content, '{{{{cloze ') > 0)
             ORDER BY b.created_at, b.id"
        ))?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    block_row(r)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, bool>(11)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut trees: HashMap<PageId, Vec<(usize, Block)>> = HashMap::new();
        let mut out = Vec::new();
        for (block, page_title, journal, tagged) in rows {
            if let std::collections::hash_map::Entry::Vacant(e) = trees.entry(block.page_id) {
                e.insert(self.page_tree(block.page_id)?);
            }
            let tree = &trees[&block.page_id];
            let Some(at) = tree.iter().position(|(_, b)| b.id == block.id) else {
                continue;
            };
            let depth = tree[at].0;
            let back: Vec<(u32, String)> = tree[at + 1..]
                .iter()
                .take_while(|(d, _)| *d > depth)
                .filter(|(_, b)| !b.content.trim().is_empty())
                .map(|(d, b)| ((d - depth - 1) as u32, clozes(&b.content, false).0))
                .collect();
            let text = strip_card_tag(&block.content);
            let (front, has_cloze) = clozes(&text, true);
            if !has_cloze && (!tagged || back.is_empty()) {
                continue;
            }
            let schedule = self.review_state(&format!("card/{}", block.id))?;
            out.push(Card {
                revealed: has_cloze.then(|| clozes(&text, false).0),
                journal_date: journal.and_then(|s| parse_day(&s)),
                block,
                page_title,
                front,
                back,
                schedule,
            });
        }
        Ok(out)
    }

    /// Cards to review today: the most overdue first, new cards last.
    pub fn due_cards(&self) -> Result<Vec<Card>> {
        let today = self.today();
        let mut due: Vec<Card> = self
            .cards()?
            .into_iter()
            .filter(|c| c.is_due(today))
            .collect();
        due.sort_by_key(|c| c.schedule.as_ref().map_or(NaiveDate::MAX, |s| s.due));
        Ok(due)
    }

    /// Records an answer and returns the card's new schedule.
    pub fn review_card(&self, block: BlockId, grade: Grade) -> Result<Schedule> {
        if self.get_block(block)?.is_none() {
            return Err(Error::NotFound(block.to_string()));
        }
        let key = format!("card/{block}");
        let next = sm2(self.review_state(&key)?.as_ref(), grade, self.today());
        self.set_module_data(REVIEW_MODULE, &key, Some(&serde_json::to_string(&next)?))?;
        Ok(next)
    }

    fn dismissed(&self, page: PageId) -> Result<bool> {
        let until = self.module_data(REVIEW_MODULE, &format!("dismiss/{page}"))?;
        Ok(until
            .and_then(|s| parse_day(&s))
            .is_some_and(|d| d > self.today()))
    }

    /// Hides a suggestion: a journal for the rest of the day, a note for
    /// [`DISMISS_DAYS`] days.
    pub fn dismiss_suggestion(&self, page: PageId) -> Result<()> {
        let p = self
            .get_page(page)?
            .ok_or_else(|| Error::NotFound(page.to_string()))?;
        let days = if p.is_journal() { 1 } else { DISMISS_DAYS };
        let until = self
            .today()
            .checked_add_days(Days::new(days))
            .ok_or_else(|| Error::Invalid("date out of range".into()))?;
        self.set_module_data(
            REVIEW_MODULE,
            &format!("dismiss/{page}"),
            Some(&until.to_string()),
        )
    }

    /// Written journals of this day of the month in earlier months and years: anniversaries
    /// first, then the most recent.
    pub fn on_this_day(&self, limit: usize) -> Result<Vec<OnThisDay>> {
        let today = self.today();
        let mut st = self.conn().prepare_cached(
            "SELECT id, journal_date FROM pages
             WHERE journal_date < ?1 AND substr(journal_date, 9, 2) = ?2
             ORDER BY journal_date DESC",
        )?;
        let rows = st
            .query_map(
                rusqlite::params![today.to_string(), format!("{:02}", today.day())],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::new();
        for (id, day) in rows {
            let (page, Some(date)) = (parse_id(&id)?, parse_day(&day)) else {
                continue;
            };
            let snippet = self
                .page_tree(page)?
                .into_iter()
                .map(|(_, b)| b.content.trim().to_string())
                .find(|c| !c.is_empty());
            let Some(snippet) = snippet else { continue };
            if self.dismissed(page)? {
                continue;
            }
            let months =
                (today.year() - date.year()) * 12 + today.month() as i32 - date.month() as i32;
            out.push(OnThisDay {
                page,
                date,
                months_ago: months.max(0) as u32,
                snippet,
            });
        }
        out.sort_by_key(|d| d.months_ago % 12 != 0);
        out.truncate(limit);
        Ok(out)
    }

    /// Well connected notes nobody has visited or edited for a while, best first.
    ///
    /// Strength is the number of pages linking to the note plus its stored synapse weights
    /// (not decayed: what matters here is how much it used to matter). A "visit" is the last
    /// time one of its synapses fired.
    pub fn forgotten_pages(&self, limit: usize) -> Result<Vec<Forgotten>> {
        let now = self.now_ms();
        let mut st = self.conn().prepare_cached(
            "WITH edge(id, weight, fired) AS (
               SELECT a, weight, last_fired FROM synapses
               UNION ALL SELECT b, weight, last_fired FROM synapses),
             syn AS (SELECT id, sum(weight) w, max(fired) fired FROM edge GROUP BY id),
             name(id, key) AS (
               SELECT id, title_key FROM pages
               UNION ALL SELECT page_id, alias_key FROM aliases),
             link AS (SELECT n.id, count(DISTINCT b.page_id) links
               FROM refs r JOIN blocks b ON b.id = r.block_id JOIN name n ON n.key = r.target_key
               WHERE b.page_id != n.id GROUP BY n.id),
             edit AS (SELECT page_id id, max(updated_at) at FROM blocks GROUP BY page_id)
             SELECT p.id, max(p.updated_at, coalesce(edit.at, 0), coalesce(syn.fired, 0)),
                    coalesce(link.links, 0), coalesce(syn.w, 0.0)
             FROM pages p
             LEFT JOIN syn ON syn.id = p.id
             LEFT JOIN link ON link.id = p.id
             LEFT JOIN edit ON edit.id = p.id
             WHERE p.kind = 'note' AND p.journal_date IS NULL",
        )?;
        let mut found: Vec<(f64, String, i64, u32)> = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, f64>(3)?,
                ))
            })?
            .filter_map(|row| match row {
                Ok((id, touched, links, weight)) => {
                    let days = (now - touched) / DAY_MS;
                    let strength = f64::from(links) + weight;
                    (days >= FORGOTTEN_DAYS && strength >= FORGOTTEN_STRENGTH).then(|| {
                        let score = strength * (days as f64 / FORGOTTEN_DAYS as f64).ln_1p();
                        Ok((score, id, days, links))
                    })
                }
                Err(e) => Some(Err(e)),
            })
            .collect::<rusqlite::Result<_>>()?;
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut out = Vec::new();
        for (_, id, days, links) in found {
            if out.len() == limit {
                break;
            }
            let id = parse_id(&id)?;
            if self.dismissed(id)? {
                continue;
            }
            if let Some(page) = self.get_page(id)? {
                out.push(Forgotten {
                    page,
                    days: u32::try_from(days).unwrap_or(u32::MAX),
                    links,
                });
            }
        }
        Ok(out)
    }

    /// The review state of a card, `None` until it is first answered.
    pub fn card_schedule(&self, block: BlockId) -> Result<Option<Schedule>> {
        self.review_state(&format!("card/{block}"))
    }
}
