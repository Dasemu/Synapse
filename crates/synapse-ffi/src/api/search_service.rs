//! The `synapse-search` index behind one lock, shared by the search and AI features.
//!
//! The index is built in small steps ([`SearchService::sync_step`]) so that neither lock is
//! held for long, even on the first build of a large graph. A damaged index is deleted and
//! rebuilt instead of surfacing an error.

use super::dto::TitleHit;
use super::graph::{SynapseGraph, parse_date, parse_id};
use anyhow::{Result, anyhow};
use flutter_rust_bridge::frb;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use synapse_core::{Graph, Page, PageId, title_key};
use synapse_search::{
    Config, Filter, HitKind, JournalFilter, LinkMatcher, Reason, Scope, Search, Stemming,
    Suggestion, apply_suggestion,
};

/// Ops indexed per step, i.e. per time the graph stays locked.
const BATCH: u32 = 500;
/// Characters of a block shown before the first match, and in total.
const LEAD: usize = 40;
const SNIPPET: usize = 200;

type Shared = Arc<Mutex<Option<Search>>>;
type Registry = Vec<(Weak<Mutex<Graph>>, Weak<Mutex<Option<Search>>>)>;

/// The open indexes, so that every service of a graph shares one tantivy writer.
static OPEN: Mutex<Registry> = Mutex::new(Vec::new());

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The search index of a graph. One per graph: tantivy allows a single writer.
#[frb(opaque)]
pub struct SearchService {
    graph: Arc<Mutex<Graph>>,
    search: Shared,
}

// ---------------------------------------------------------------- DTOs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchStemming {
    None,
    English,
    Spanish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchScope {
    All,
    Pages,
    Blocks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchJournals {
    Any,
    Only,
    Exclude,
}

#[derive(Debug, Clone)]
pub struct NoteSearchOptions {
    pub scope: SearchScope,
    pub journals: SearchJournals,
    /// `YYYY-MM-DD`, inclusive: journal date, or last edit day of other content.
    pub from: Option<String>,
    pub to: Option<String>,
}

/// A run of text, highlighted when it matches the query.
#[derive(Debug, Clone, PartialEq)]
pub struct SnippetPart {
    pub text: String,
    pub hit: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteHit {
    /// A page hit (its snippet is the title) rather than a block hit.
    pub is_page: bool,
    /// Block id for blocks, page id for pages.
    pub id: String,
    pub page_id: String,
    pub page_title: String,
    pub page_type: Option<String>,
    pub is_journal: bool,
    pub snippet: Vec<SnippetPart>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteSearchResults {
    pub hits: Vec<NoteHit>,
    /// The index is still catching up, so the results may be incomplete.
    pub indexing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuickResults {
    pub titles: Vec<TitleHit>,
    pub blocks: Vec<NoteHit>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexStatus {
    pub indexed_ops: i64,
    pub total_ops: i64,
    /// Pages and blocks in the index.
    pub documents: u64,
    pub stemming: SearchStemming,
    /// The index has caught up with the graph.
    pub ready: bool,
}

/// A mention of a page that could become a `[[link]]`. Pass it back to
/// [`SearchService::apply_link`].
#[derive(Debug, Clone, PartialEq)]
pub struct LinkHint {
    pub block_id: String,
    /// Page of the block.
    pub page_id: String,
    pub page_title: String,
    pub is_journal: bool,
    /// Page the text would link to.
    pub target_id: String,
    pub target_title: String,
    pub matched: String,
    /// Byte range of `matched` in the block.
    pub start: u32,
    pub end: u32,
    /// The block around the mention, the mention highlighted.
    pub snippet: Vec<SnippetPart>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LinkHints {
    pub hints: Vec<LinkHint>,
    pub indexing: bool,
}

// ---------------------------------------------------------------- service

impl SearchService {
    /// Opens the index stored next to the graph (created, or rebuilt if missing or damaged).
    /// Nothing is indexed yet: call [`SearchService::sync_step`] until it is ready.
    pub fn open(graph: &SynapseGraph) -> Result<SearchService> {
        let graph = graph.shared();
        let search = {
            let mut open = guard(&OPEN);
            open.retain(|(g, s)| g.strong_count() > 0 && s.strong_count() > 0);
            let found = open
                .iter()
                .find(|(g, _)| std::ptr::eq(g.as_ptr(), Arc::as_ptr(&graph)))
                .and_then(|(_, s)| s.upgrade());
            match found {
                Some(s) => s,
                None => {
                    let s: Shared = Arc::default();
                    open.push((Arc::downgrade(&graph), Arc::downgrade(&s)));
                    s
                }
            }
        };
        let service = SearchService { graph, search };
        service.with(|_, _| Ok(()))?;
        Ok(service)
    }

    /// Runs `f` with the index and the graph locked, always in that order. Keep it short: no
    /// network calls inside.
    #[frb(ignore)]
    pub fn with<R>(&self, f: impl FnOnce(&mut Search, &Graph) -> Result<R>) -> Result<R> {
        let mut slot = guard(&self.search);
        let graph = guard(&self.graph);
        let search = match &mut *slot {
            Some(s) => s,
            None => {
                let stemming = Search::recorded_stemming(&graph)?;
                slot.insert(open_index(&graph, stemming)?)
            }
        };
        f(search, &graph)
    }

    /// Like [`SearchService::with`], but a damaged index is thrown away and `f` retried on the
    /// empty one.
    fn recovering<R>(&self, f: impl Fn(&mut Search, &Graph) -> Result<R>) -> Result<R> {
        match catch_unwind(AssertUnwindSafe(|| self.with(&f))) {
            Ok(Ok(v)) => return Ok(v),
            Ok(Err(e)) => {
                let damaged = e
                    .downcast_ref::<synapse_search::Error>()
                    .is_some_and(|e| e.is_index_damage());
                if !damaged {
                    return Err(e);
                }
            }
            Err(_) => {}
        }
        {
            let mut slot = guard(&self.search);
            *slot = None;
            Search::discard(&guard(&self.graph))?;
        }
        self.with(&f)
    }

    /// Indexes the next batch of pending changes.
    pub fn sync_step(&self) -> Result<IndexStatus> {
        self.recovering(|s, g| {
            s.sync_batch(g, BATCH)?;
            status(s, g)
        })
    }

    pub fn status(&self) -> Result<IndexStatus> {
        self.recovering(status)
    }

    /// Empties the index; the following [`SearchService::sync_step`] calls fill it again.
    pub fn rebuild(&self) -> Result<()> {
        self.recovering(|s, g| Ok(s.clear(g)?))
    }

    /// Changes the stemming language, which empties the index.
    pub fn set_stemming(&self, stemming: SearchStemming) -> Result<()> {
        let stemming = match stemming {
            SearchStemming::None => Stemming::None,
            SearchStemming::English => Stemming::English,
            SearchStemming::Spanish => Stemming::Spanish,
        };
        let mut slot = guard(&self.search);
        let graph = guard(&self.graph);
        // The old writer must be gone before the new one takes the lock.
        *slot = None;
        *slot = Some(open_index(&graph, stemming)?);
        Ok(())
    }

    /// Full-text search over page titles and blocks.
    pub fn search(
        &self,
        query: String,
        options: NoteSearchOptions,
        limit: u32,
    ) -> Result<NoteSearchResults> {
        self.search_with_vector(&query, options, limit, None)
    }

    /// [`SearchService::search`], fused with a vector ranking when `vector` (model id and
    /// query embedding) is given.
    #[frb(ignore)]
    pub(crate) fn search_with_vector(
        &self,
        query: &str,
        options: NoteSearchOptions,
        limit: u32,
        vector: Option<(&str, &[f32])>,
    ) -> Result<NoteSearchResults> {
        let filter = Filter {
            scope: match options.scope {
                SearchScope::All => Scope::All,
                SearchScope::Pages => Scope::Pages,
                SearchScope::Blocks => Scope::Blocks,
            },
            journals: match options.journals {
                SearchJournals::Any => JournalFilter::Any,
                SearchJournals::Only => JournalFilter::Only,
                SearchJournals::Exclude => JournalFilter::Exclude,
            },
            from: options.from.as_deref().map(parse_date).transpose()?,
            to: options.to.as_deref().map(parse_date).transpose()?,
            page: None,
        };
        self.recovering(|s, g| {
            let ready = catch_up(s, g)?;
            Ok(NoteSearchResults {
                hits: note_hits(s, g, query, &filter, vector, limit as usize)?,
                indexing: !ready,
            })
        })
    }

    /// Quick switcher results from the index. `None` while the index is far behind the
    /// graph: the caller then scans the graph instead.
    pub fn quick_search(
        &self,
        query: String,
        titles: u32,
        blocks: u32,
    ) -> Result<Option<QuickResults>> {
        self.recovering(|s, g| {
            if !catch_up(s, g)? {
                return Ok(None);
            }
            let filter = Filter {
                scope: Scope::Blocks,
                ..Default::default()
            };
            Ok(Some(QuickResults {
                titles: title_hits(s, g, &query, titles as usize)?,
                blocks: note_hits(s, g, &query, &filter, None, blocks as usize)?,
            }))
        })
    }

    /// Blocks of other pages that mention `page_id` by title or alias without linking it.
    pub fn unlinked_references(&self, page_id: String, limit: u32) -> Result<LinkHints> {
        let page = parse_id(&page_id)?;
        self.recovering(|s, g| {
            let ready = catch_up(s, g)?;
            let found = s.unlinked_references(g, page, limit as usize)?;
            Ok(LinkHints {
                hints: hints(g, found)?,
                indexing: !ready,
            })
        })
    }

    /// Page names found in the text of one block that are not linked yet.
    pub fn link_suggestions(&self, block_id: String) -> Result<Vec<LinkHint>> {
        let block = parse_id(&block_id)?;
        self.with(|_, g| {
            let Some(b) = g.get_block(block)? else {
                return Ok(Vec::new());
            };
            hints(g, LinkMatcher::new(g)?.suggest_block(&b, true))
        })
    }

    /// Turns a mention into a `[[link]]`. `false` if the block or page changed meanwhile, in
    /// which case nothing is written.
    pub fn apply_link(&self, hint: LinkHint) -> Result<bool> {
        let suggestion = Suggestion {
            block: parse_id(&hint.block_id)?,
            span: Some(hint.start as usize..hint.end as usize),
            matched: hint.matched,
            target_page: parse_id(&hint.target_id)?,
            score: 0.0,
            reason: Reason::ExactTitle,
        };
        self.with(|_, g| match apply_suggestion(g, &suggestion) {
            Ok(_) => Ok(true),
            Err(synapse_search::Error::Stale(_)) => Ok(false),
            Err(e) => Err(anyhow!(e)),
        })
    }
}

fn open_index(graph: &Graph, stemming: Stemming) -> Result<Search> {
    let config = Config {
        stemming,
        ..Default::default()
    };
    Ok(Search::open_or_rebuild(graph, config)?)
}

/// Brings a nearly current index up to date before a query. A large backlog (first build,
/// import) is left to [`SearchService::sync_step`]; returns whether the index is current.
fn catch_up(search: &mut Search, graph: &Graph) -> Result<bool> {
    if graph.last_seq()? - search.indexed_seq(graph)? > i64::from(BATCH) {
        return Ok(false);
    }
    Ok(!search.sync_batch(graph, BATCH)?.more)
}

fn status(search: &mut Search, graph: &Graph) -> Result<IndexStatus> {
    let indexed_ops = search.indexed_seq(graph)?;
    let total_ops = graph.last_seq()?;
    Ok(IndexStatus {
        indexed_ops,
        total_ops,
        documents: search.doc_count(),
        stemming: match Search::recorded_stemming(graph)? {
            Stemming::None => SearchStemming::None,
            Stemming::English => SearchStemming::English,
            Stemming::Spanish => SearchStemming::Spanish,
        },
        ready: indexed_ops >= total_ops,
    })
}

/// Pages by id, read once per query.
#[derive(Default)]
#[frb(ignore)]
struct Pages(HashMap<PageId, Option<Page>>);

impl Pages {
    fn get(&mut self, graph: &Graph, id: PageId) -> Result<Option<&Page>> {
        if let std::collections::hash_map::Entry::Vacant(e) = self.0.entry(id) {
            e.insert(graph.get_page(id)?);
        }
        Ok(self.0[&id].as_ref())
    }
}

fn note_hits(
    search: &Search,
    graph: &Graph,
    query: &str,
    filter: &Filter,
    vector: Option<(&str, &[f32])>,
    limit: usize,
) -> Result<Vec<NoteHit>> {
    let mut pages = Pages::default();
    let mut out = Vec::new();
    for h in search.hybrid_with_vector(graph, query, vector, filter, limit)? {
        let Some(p) = pages.get(graph, h.page_id)? else {
            continue;
        };
        if p.is_template() {
            continue;
        }
        let (page_type, is_journal) = (p.page_type().map(String::from), p.is_journal());
        let is_page = h.kind == HitKind::Page;
        let text = if is_page {
            h.page_title.clone()
        } else {
            match graph.get_block(h.id)? {
                Some(b) => b.content,
                None => continue,
            }
        };
        out.push(NoteHit {
            is_page,
            id: h.id.to_string(),
            page_id: h.page_id.to_string(),
            page_title: h.page_title,
            page_type,
            is_journal,
            snippet: snippet(&text, |t| search.highlights(query, t)),
        });
    }
    Ok(out)
}

/// Titles and aliases from the index: exact matches, then prefixes, then by relevance.
fn title_hits(search: &Search, graph: &Graph, query: &str, limit: usize) -> Result<Vec<TitleHit>> {
    let key = title_key(query);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // More than asked, so that an exact title ranked low by relevance is still found.
    for h in search.quick_switch(graph, query, limit * 4)? {
        let Some(page) = graph.get_page(h.page_id)? else {
            continue;
        };
        // Journals are reached by date, as in the title scan.
        if page.is_template() || page.is_journal() || !seen.insert(page.id) {
            continue;
        }
        let (title, is_alias) = if !search.highlights(query, &page.title).is_empty() {
            (page.title.clone(), false)
        } else {
            let alias = graph
                .aliases_of(page.id)?
                .into_iter()
                .find(|a| !search.highlights(query, a).is_empty());
            match alias {
                Some(a) => (a, true),
                None => (page.title.clone(), false),
            }
        };
        out.push(TitleHit {
            page_id: page.id.to_string(),
            title,
            is_alias,
            page_type: page.page_type().map(String::from),
        });
    }
    out.sort_by_key(|h| {
        let k = title_key(&h.title);
        if k == key {
            0
        } else if k.starts_with(&key) {
            1
        } else {
            2
        }
    });
    out.truncate(limit);
    Ok(out)
}

fn hints(graph: &Graph, found: Vec<Suggestion>) -> Result<Vec<LinkHint>> {
    let mut pages = Pages::default();
    let mut out = Vec::new();
    for s in found {
        let Some(span) = s.span else { continue };
        let Some(block) = graph.get_block(s.block)? else {
            continue;
        };
        let Some(target) = pages.get(graph, s.target_page)? else {
            continue;
        };
        let target_title = target.title.clone();
        let Some(page) = pages.get(graph, block.page_id)? else {
            continue;
        };
        if page.is_template() {
            continue;
        }
        // Mark the mention with a character that cannot be typed, so that it can still be
        // found after the whitespace is collapsed.
        let marked = format!(
            "{}\u{1}{}",
            &block.content[..span.start],
            &block.content[span.start..]
        );
        let len = s.matched.len();
        out.push(LinkHint {
            block_id: block.id.to_string(),
            page_id: block.page_id.to_string(),
            page_title: page.title.clone(),
            is_journal: page.is_journal(),
            target_id: s.target_page.to_string(),
            target_title,
            start: span.start as u32,
            end: span.end as u32,
            snippet: snippet(&marked, |t| {
                t.find('\u{1}')
                    .map(|i| {
                        let mut end = (i + 1 + len).min(t.len());
                        while !t.is_char_boundary(end) {
                            end -= 1;
                        }
                        std::iter::once(i..end).collect()
                    })
                    .unwrap_or_default()
            }),
            matched: s.matched,
        });
    }
    Ok(out)
}

/// One line of `text` around the first range that `find` returns, split into plain and
/// highlighted parts. The marker U+0001 is dropped.
fn snippet(text: &str, find: impl Fn(&str) -> Vec<Range<usize>>) -> Vec<SnippetPart> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let ranges = find(&line);
    let first = ranges.first().map_or(0, |r| r.start);
    let lead = line[..first].chars().count();
    let start = if lead > LEAD {
        line[..first]
            .char_indices()
            .nth_back(LEAD - 1)
            .map_or(0, |(i, _)| i)
    } else {
        0
    };
    let end = line[start..]
        .char_indices()
        .nth(SNIPPET)
        .map_or(line.len(), |(i, _)| start + i);
    let mut out: Vec<SnippetPart> = Vec::new();
    let mut push = |text: &str, hit: bool| {
        let text = text.replace('\u{1}', "");
        if !text.is_empty() {
            out.push(SnippetPart { text, hit });
        }
    };
    if start > 0 {
        push("…", false);
    }
    let mut at = start;
    for r in ranges {
        let (from, to) = (r.start.max(at), r.end.min(end));
        if from >= to {
            continue;
        }
        push(&line[at..from], false);
        push(&line[from..to], true);
        at = to;
    }
    push(&line[at..end], false);
    if end < line.len() {
        push("…", false);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use synapse_core::{NewPage, Placement};

    fn open() -> (tempfile::TempDir, SynapseGraph, SearchService) {
        let dir = tempfile::tempdir().unwrap();
        let g = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
        let s = SearchService::open(&g).unwrap();
        (dir, g, s)
    }

    fn add(g: &SynapseGraph, page: &str, text: &str) -> (String, String) {
        let g = g.lock();
        let p = g.ensure_page(page, None).unwrap();
        let b = g
            .insert_block(p.id, Placement::LastChildOf(None), text)
            .unwrap();
        (p.id.to_string(), b.id.to_string())
    }

    fn all() -> NoteSearchOptions {
        NoteSearchOptions {
            scope: SearchScope::All,
            journals: SearchJournals::Any,
            from: None,
            to: None,
        }
    }

    fn marked(parts: &[SnippetPart]) -> Vec<&str> {
        parts
            .iter()
            .filter(|p| p.hit)
            .map(|p| p.text.as_str())
            .collect()
    }

    #[test]
    fn search_highlights_and_follows_writes() {
        let (_d, g, s) = open();
        let (_, block) = add(&g, "Music", "Una\ncanción bonita");
        let r = s.search("cancion".into(), all(), 10).unwrap();
        assert!(!r.indexing);
        assert_eq!(r.hits[0].id, block);
        assert_eq!(marked(&r.hits[0].snippet), ["canción"]);
        g.lock()
            .update_block(parse_id(&block).unwrap(), "guitarras")
            .unwrap();
        let r = s.search("cancion".into(), all(), 10).unwrap();
        assert!(r.hits.is_empty());
    }

    #[test]
    fn a_second_service_shares_the_index() {
        let (_d, g, s) = open();
        let other = SearchService::open(&g).unwrap();
        assert!(Arc::ptr_eq(&s.search, &other.search));
    }

    #[test]
    fn a_large_backlog_is_indexed_in_steps() {
        let (_d, g, s) = open();
        {
            let g = g.lock();
            let p = g.create_page(NewPage::titled("Big")).unwrap();
            for i in 0..1200 {
                g.insert_block(p.id, Placement::LastChildOf(None), &format!("ferret {i}"))
                    .unwrap();
            }
        }
        assert!(s.quick_search("ferret".into(), 5, 5).unwrap().is_none());
        assert!(s.search("ferret".into(), all(), 5).unwrap().indexing);
        let mut steps = 1;
        while !s.sync_step().unwrap().ready {
            steps += 1;
        }
        assert!(steps >= 3);
        let quick = s.quick_search("ferret".into(), 5, 5).unwrap().unwrap();
        assert_eq!(quick.blocks.len(), 5);
    }

    #[test]
    fn titles_prefer_the_exact_match_and_name_the_alias() {
        let (_d, g, s) = open();
        add(&g, "Rust async runtimes and more Rust", "x");
        let (rust, _) = add(&g, "Rust", "y");
        let (py, _) = add(&g, "Python", "z");
        g.add_alias(py, "Snake".into()).unwrap();
        let q = s.quick_search("rust".into(), 5, 0).unwrap().unwrap();
        assert_eq!(q.titles[0].page_id, rust);
        let q = s.quick_search("snak".into(), 5, 0).unwrap().unwrap();
        assert_eq!(q.titles[0].title, "Snake");
        assert!(q.titles[0].is_alias);
    }

    #[test]
    fn unlinked_references_link_once_and_report_stale_ones() {
        let (_d, g, s) = open();
        let (rust, _) = add(&g, "Rust", "about");
        let (_, block) = add(&g, "Notes", "learning rust today");
        let found = s.unlinked_references(rust, 10).unwrap();
        let hint = found.hints[0].clone();
        assert_eq!(hint.block_id, block);
        assert_eq!(marked(&hint.snippet), ["rust"]);
        assert_eq!(s.link_suggestions(block.clone()).unwrap().len(), 1);
        assert!(s.apply_link(hint.clone()).unwrap());
        let id = parse_id(&block).unwrap();
        let content = g.lock().get_block(id).unwrap().unwrap().content;
        assert_eq!(content, "learning [[Rust]] today");
        assert!(!s.apply_link(hint).unwrap(), "stale");
    }

    #[test]
    fn a_damaged_index_and_a_new_stemming_are_rebuilt() {
        let (d, g, s) = open();
        add(&g, "Run", "running shoes");
        s.sync_step().unwrap();
        s.set_stemming(SearchStemming::English).unwrap();
        assert!(!s.status().unwrap().ready);
        assert!(s.sync_step().unwrap().ready);
        assert_eq!(s.status().unwrap().stemming, SearchStemming::English);
        assert!(!s.search("run".into(), all(), 5).unwrap().hits.is_empty());
        drop(s);
        for f in std::fs::read_dir(d.path().join("index")).unwrap() {
            std::fs::write(f.unwrap().path(), b"garbage").unwrap();
        }
        let s = SearchService::open(&g).unwrap();
        assert!(!s.search("shoes".into(), all(), 5).unwrap().hits.is_empty());
    }

    #[test]
    fn long_snippets_are_cut_around_the_match() {
        let text = format!("{} needle {}", "é ".repeat(100), "z ".repeat(200));
        let parts = snippet(&text, |t| {
            let i = t.find("needle").unwrap();
            std::iter::once(i..i + 6).collect()
        });
        assert_eq!(parts[0].text, "…");
        assert_eq!(marked(&parts), ["needle"]);
        assert!(parts.iter().map(|p| p.text.chars().count()).sum::<usize>() <= SNIPPET + 2);
    }
}
