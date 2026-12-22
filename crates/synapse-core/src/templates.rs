//! Templates: outlines copied into other pages.
//!
//! Three things are templates: a page marked with the page property `template`, a block whose
//! text (or properties) has `template:: Name` (as in Logseq) and the outline of every hub (see
//! `structure`). Inserting one copies its blocks with fresh ids and replaces the variables
//! `{{date}}`, `{{time}}`, `{{title}}`, `{{yesterday}}` and `{{tomorrow}}`.
//!
//! One template page can also be the start of every new journal (property `journal-template`,
//! synced with the page). Two devices may open the same day before syncing, so those copies
//! are built to merge instead of duplicating, see [`Graph::open_journal`].

use crate::error::{Error, Result};
use crate::hlc;
use crate::model::*;
use crate::parse::property_split;
use crate::store::{Graph, day_of, journal_id, parse_id};
use chrono::{Days, Local, NaiveDate, TimeZone};
use rusqlite::params;
use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

/// Property marking a page or block as a template (its value names a block template).
pub const TEMPLATE_PROP: &str = "template";
/// Property of the template page that new journals start from.
pub const JOURNAL_TEMPLATE_PROP: &str = "journal-template";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateKind {
    Page,
    Block,
    Hub,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateInfo {
    /// The page, or the block for [`TemplateKind::Block`].
    pub id: Uuid,
    pub name: String,
    pub kind: TemplateKind,
    /// Page holding the outline.
    pub page: PageId,
    pub page_title: String,
    /// New journals start from it.
    pub journal: bool,
}

/// Values of the template variables.
struct Vars {
    date: NaiveDate,
    time: String,
    title: String,
}

impl Vars {
    fn expand(&self, text: &str) -> String {
        if !text.contains("{{") {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find("{{") {
            out.push_str(&rest[..i]);
            let tail = &rest[i..];
            match tail
                .find("}}")
                .and_then(|e| Some((e, self.value(&tail[2..e])?)))
            {
                Some((e, v)) => {
                    out.push_str(&v);
                    rest = &tail[e + 2..];
                }
                None => {
                    out.push_str("{{");
                    rest = &tail[2..];
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn value(&self, name: &str) -> Option<String> {
        Some(match name.trim().to_lowercase().as_str() {
            "date" => journal_title(self.date),
            "yesterday" => journal_title(self.date.checked_sub_days(Days::new(1))?),
            "tomorrow" => journal_title(self.date.checked_add_days(Days::new(1))?),
            "time" => self.time.clone(),
            "title" => self.title.clone(),
            _ => return None,
        })
    }

    fn expand_value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.expand(s)),
            Value::Array(a) => Value::Array(a.iter().map(|v| self.expand_value(v)).collect()),
            other => other.clone(),
        }
    }

    fn apply(&self, b: &Block) -> (String, Properties) {
        (
            self.expand(&b.content),
            b.properties
                .iter()
                .map(|(k, v)| (k.clone(), self.expand_value(v)))
                .collect(),
        )
    }
}

/// Name in the `template:: Name` line of a block (outside code fences) or in its properties.
fn block_template_name(b: &Block) -> Option<String> {
    let mut fenced = false;
    for line in b.content.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced
            && let Some((k, v)) = property_split(line)
            && k.eq_ignore_ascii_case(TEMPLATE_PROP)
            && !v.is_empty()
        {
            return Some(v.to_string());
        }
    }
    b.properties
        .get(TEMPLATE_PROP)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// A template block without the marks that make it one.
fn unmark(mut b: Block) -> Block {
    b.content = b
        .content
        .lines()
        .filter(|l| property_split(l).is_none_or(|(k, _)| !k.eq_ignore_ascii_case(TEMPLATE_PROP)))
        .collect::<Vec<_>>()
        .join("\n");
    b.properties.remove(TEMPLATE_PROP);
    b
}

fn is_on(p: &Page, prop: &str) -> bool {
    p.properties
        .get(prop)
        .is_some_and(|v| !matches!(v, Value::Bool(false) | Value::Null) && v != "false")
}

/// Whether `page` is marked as a template.
pub fn is_template_page(page: &Page) -> bool {
    page.is_template() || is_on(page, TEMPLATE_PROP)
}

impl Graph {
    fn template_vars(&self, title: &str) -> Vars {
        let now = self.now_ms();
        Vars {
            date: day_of(now),
            time: Local
                .timestamp_millis_opt(now)
                .single()
                .map(|d| d.format("%H:%M").to_string())
                .unwrap_or_default(),
            title: title.to_string(),
        }
    }

    /// Every template: marked pages, then marked blocks, then hub templates, each by name.
    pub fn templates(&self) -> Result<Vec<TemplateInfo>> {
        let mut out = Vec::new();
        for p in self.pages_with_property(TEMPLATE_PROP)? {
            if is_on(&p, TEMPLATE_PROP) && p.kind == PageKind::Note {
                out.push(TemplateInfo {
                    id: p.id,
                    name: p.title.clone(),
                    kind: TemplateKind::Page,
                    page: p.id,
                    journal: is_on(&p, JOURNAL_TEMPLATE_PROP),
                    page_title: p.title,
                });
            }
        }
        // Only the oldest journal template counts (two replicas may have chosen one each).
        let chosen = self.journal_template()?;
        for t in &mut out {
            t.journal = Some(t.id) == chosen;
        }
        let ids: Vec<Uuid> = {
            let mut st = self.conn().prepare_cached(
                r#"SELECT id FROM blocks WHERE content LIKE '%template::%'
                     OR properties LIKE '%"template"%'"#,
            )?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.map(|r| parse_id(&r?)).collect::<Result<_>>()?
        };
        for id in ids {
            let Some(b) = self.get_block(id)? else {
                continue;
            };
            if let (Some(name), Some(page)) = (block_template_name(&b), self.get_page(b.page_id)?) {
                out.push(TemplateInfo {
                    id,
                    name,
                    kind: TemplateKind::Block,
                    page: page.id,
                    page_title: page.title,
                    journal: false,
                });
            }
        }
        let hubs: Vec<Uuid> = {
            // Empty hub templates have nothing to insert.
            let mut st = self.conn().prepare_cached(
                "SELECT h.id FROM pages h WHERE h.kind='hub' AND EXISTS (
                   SELECT 1 FROM page_hubs ph JOIN pages t ON t.id=ph.page_id AND t.kind='template'
                   JOIN blocks b ON b.page_id=t.id WHERE ph.hub_id=h.id)",
            )?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.map(|r| parse_id(&r?)).collect::<Result<_>>()?
        };
        for hub in hubs {
            if let (Some(&t), Some(h)) = (self.hub_template_ids(hub)?.first(), self.get_page(hub)?)
            {
                out.push(TemplateInfo {
                    id: t,
                    name: h.title.clone(),
                    kind: TemplateKind::Hub,
                    page: t,
                    page_title: h.title,
                    journal: false,
                });
            }
        }
        out.sort_by_cached_key(|t| (t.kind as u8, title_key(&t.name)));
        Ok(out)
    }

    fn pages_with_property(&self, prop: &str) -> Result<Vec<Page>> {
        let ids: Vec<String> = {
            let mut st = self
                .conn()
                .prepare_cached("SELECT id FROM pages WHERE instr(properties, ?1) > 0")?;
            st.query_map([format!("\"{prop}\"")], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?
        };
        let mut out = Vec::new();
        for id in ids {
            if let Some(p) = self.get_page(parse_id(&id)?)?
                && p.properties.contains_key(prop)
            {
                out.push(p);
            }
        }
        Ok(out)
    }

    /// Marks a note as a template, or unmarks it (it then stops being the journal template).
    pub fn set_page_template(&self, page: PageId, on: bool) -> Result<Page> {
        let p = self
            .get_page(page)?
            .ok_or_else(|| Error::NotFound(page.to_string()))?;
        if p.kind != PageKind::Note || p.is_journal() {
            return Err(Error::Invalid("only notes can be templates".into()));
        }
        if is_on(&p, TEMPLATE_PROP) == on {
            return Ok(p);
        }
        let mut props = p.properties;
        if on {
            props.insert(TEMPLATE_PROP.into(), Value::Bool(true));
        } else {
            props.remove(TEMPLATE_PROP);
            props.remove(JOURNAL_TEMPLATE_PROP);
        }
        self.set_page_properties(page, props)
    }

    /// The page new journals start from, if one is chosen.
    pub fn journal_template(&self) -> Result<Option<PageId>> {
        Ok(self
            .pages_with_property(JOURNAL_TEMPLATE_PROP)?
            .into_iter()
            .filter(|p| {
                is_on(p, JOURNAL_TEMPLATE_PROP)
                    && is_on(p, TEMPLATE_PROP)
                    && p.kind == PageKind::Note
            })
            .min_by_key(|p| (p.created_at, p.id))
            .map(|p| p.id))
    }

    /// Chooses the page new journals start from (marking it as a template), or none.
    pub fn set_journal_template(&self, page: Option<PageId>) -> Result<()> {
        self.transaction(|g| {
            for p in g.pages_with_property(JOURNAL_TEMPLATE_PROP)? {
                if Some(p.id) != page {
                    let mut props = p.properties;
                    props.remove(JOURNAL_TEMPLATE_PROP);
                    g.set_page_properties(p.id, props)?;
                }
            }
            if let Some(id) = page {
                let p = g.set_page_template(id, true)?;
                if !is_on(&p, JOURNAL_TEMPLATE_PROP) {
                    let mut props = p.properties;
                    props.insert(JOURNAL_TEMPLATE_PROP.into(), Value::Bool(true));
                    g.set_page_properties(id, props)?;
                }
            }
            Ok(())
        })
    }

    /// Blocks a template inserts, in outline order (roots have a parent outside the list).
    fn template_blocks(&self, template: Uuid) -> Result<Vec<Block>> {
        if self.get_page(template)?.is_some() {
            return Ok(self
                .page_tree(template)?
                .into_iter()
                .map(|(_, b)| b)
                .collect());
        }
        let root = self
            .get_block(template)?
            .ok_or_else(|| Error::NotFound(template.to_string()))?;
        let mut out: Vec<Block> = self
            .page_tree(root.page_id)?
            .into_iter()
            .skip_while(|(_, b)| b.id != template)
            .scan(None, |depth, (d, b)| {
                let first = depth.is_none();
                let top = *depth.get_or_insert(d);
                (first || d > top).then_some(b)
            })
            .collect();
        if !out.is_empty() {
            let root = unmark(out.remove(0));
            // A block that only says `template:: Name` is a label for its children.
            if !root.content.trim().is_empty() {
                out.insert(0, root);
            }
        }
        Ok(out)
    }

    /// Copies a template (a page or a block) into `page` at `at`. Returns the ids of the new
    /// top-level blocks. One undo step.
    pub fn insert_template(
        &self,
        template: Uuid,
        page: PageId,
        at: Placement,
    ) -> Result<Vec<BlockId>> {
        self.transaction(|g| {
            let target = g
                .get_page(page)?
                .ok_or_else(|| Error::NotFound(page.to_string()))?;
            let vars = g.template_vars(&target.title);
            let mut copies: HashMap<BlockId, BlockId> = HashMap::new();
            let mut roots: Vec<BlockId> = Vec::new();
            for b in g.template_blocks(template)? {
                let parent = b.parent_id.and_then(|p| copies.get(&p).copied());
                let place = match (parent, roots.last()) {
                    (Some(p), _) => Placement::LastChildOf(Some(p)),
                    (None, Some(&last)) => Placement::After(last),
                    (None, None) => at,
                };
                let (content, properties) = vars.apply(&b);
                let copy = g.insert_block(page, place, &content)?;
                if !properties.is_empty() {
                    g.set_block_properties(copy.id, properties)?;
                }
                if b.collapsed {
                    g.set_collapsed(copy.id, true)?;
                }
                if parent.is_none() {
                    roots.push(copy.id);
                }
                copies.insert(b.id, copy.id);
            }
            Ok(roots)
        })
    }

    /// The journal of `date` as opened by the user: created if missing and, when it is today's
    /// and still empty, filled from the journal template.
    ///
    /// Two devices can do this for the same day before they sync, so the copies are made to
    /// converge: block ids derive from the day and the template block, which makes both
    /// devices write the *same* blocks, and their ops carry a timestamp older than the day
    /// itself, so an untouched copy never overwrites what the other device already edited or
    /// deleted. A block that ever existed is not written again.
    pub fn open_journal(&self, date: NaiveDate) -> Result<Page> {
        let page = self.journal(date)?;
        if date == self.today()
            && let Some(template) = self.journal_template()?
        {
            self.without_undo(|g| g.fill_journal(&page, date, template))?;
        }
        Ok(page)
    }

    fn fill_journal(&self, page: &Page, date: NaiveDate, template: PageId) -> Result<()> {
        let empty: bool = self.row(
            "SELECT NOT EXISTS (SELECT 1 FROM blocks WHERE page_id=?1)",
            [page.id.to_string()],
            |r| r.get(0),
        )?;
        if !empty {
            return Ok(());
        }
        self.transaction(|g| {
            let blocks = g.template_blocks(template)?;
            let id_of = |b: BlockId| Uuid::new_v5(&journal_id(date), b.as_bytes());
            for b in &blocks {
                let used: bool = g.row(
                    "SELECT EXISTS (SELECT 1 FROM blocks WHERE id=?1
                       UNION ALL SELECT 1 FROM tombstones WHERE id=?1)",
                    params![id_of(b.id).to_string()],
                    |r| r.get(0),
                )?;
                if used {
                    return Ok(()); // emptied on purpose
                }
            }
            // The day starts first at UTC+14.
            let start = date
                .and_time(Default::default())
                .and_utc()
                .timestamp_millis()
                - 14 * 3_600_000;
            let vars = g.template_vars(&page.title);
            let now = g.now_ms();
            for (i, b) in blocks.iter().enumerate() {
                let (content, properties) = vars.apply(b);
                let copy = Block {
                    id: id_of(b.id),
                    page_id: page.id,
                    parent_id: b.parent_id.map(id_of),
                    position: b.position.clone(),
                    content,
                    properties,
                    collapsed: b.collapsed,
                    created_at: now,
                    updated_at: now,
                };
                let stamp = hlc::encode(start, (i as u32).min(hlc::MAX_COUNTER), g.actor());
                g.write_block(&copy, &stamp)?;
                g.ensure_ref_pages(&copy)?;
            }
            // Reopening the graph resumes its clock from the last op: leave a current one there.
            if !blocks.is_empty() {
                g.write_page(page, &g.tick())?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_expand_and_other_macros_stay() {
        let v = Vars {
            date: NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
            time: "09:05".into(),
            title: "Plan".into(),
        };
        assert_eq!(
            v.expand("[[{{yesterday}}]] {{ Date }} {{tomorrow}} {{time}} {{title}}"),
            "[[2026-02-28]] 2026-03-01 2026-03-02 09:05 Plan"
        );
        for t in ["{{embed ((x))}} {{date", "a {{secret 1}} é", "{{{{"] {
            assert_eq!(v.expand(t), t);
        }
        assert_eq!(v.expand("{{x {{date}}"), "{{x 2026-03-01");
    }
}
