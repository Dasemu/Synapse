//! Undo and redo of this device's own edits.
//!
//! The op log stores post-images and is never rewritten: undoing a step *appends* new ops that
//! restore the previous state, so an undo syncs like any other edit. Each recorded step (one
//! user action: everything written by one outermost transaction) keeps the pre-image of every
//! entity it touched plus the version (HLC) it left behind. A step is applied only while every
//! entity still has that version; if anything else wrote to one of them (sync, an importer,
//! another process) the step is dropped and reported as [`UndoOutcome::Conflict`].
//!
//! Recording is off until [`Graph::enable_undo`] and lives in memory: the history belongs to
//! one open graph handle and does not survive closing it. Writers that are not user edits run
//! inside [`Graph::without_undo`] ([`Graph::apply_remote`] already does). Assets and module
//! data are never recorded, and neither is the creation of a journal page (automatic).

use crate::error::{Error, Result};
use crate::model::*;
use crate::store::{Graph, parse_id};
use rusqlite::{OptionalExtension, params};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};

/// Writes to one block closer than this (ms) join the same typing step.
pub const TYPING_GAP_MS: i64 = 2_000;
/// Most entity changes kept over all steps; the oldest steps go first.
const MAX_CHANGES: usize = 50_000;

/// Result of [`Graph::undo`] and [`Graph::redo`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoOutcome {
    /// The history is empty.
    Nothing,
    /// Something in the step was changed by someone else since; nothing was written and the
    /// step was dropped (the next call tries the one before).
    Conflict,
    Done(UndoStep),
}

/// What an applied step touched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoStep {
    /// Page to show: the first affected one that exists now.
    pub page: Option<PageId>,
    /// Restored or changed block on [`Self::page`].
    pub block: Option<BlockId>,
    /// Pages the step deleted (e.g. undoing a creation).
    pub deleted: Vec<PageId>,
    /// Only outlines changed: no title, tag, hub, alias or type did.
    pub blocks_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Page(PageId),
    Block(BlockId),
    /// By alias key.
    Alias(String),
    /// By type key.
    TypeDef(String),
}

#[derive(Debug, Clone)]
enum State {
    Page(Box<Page>),
    Block(Box<Block>),
    Alias { alias: String, page: PageId },
    TypeDef(TypeDef),
}

/// Device-local rows a page deletion discards.
#[derive(Debug, Clone, Default)]
struct Residue {
    activity: Vec<(String, i64)>,
    synapses: Vec<(String, String, f64, i64)>,
}

#[derive(Debug, Clone)]
pub(crate) struct Change {
    key: Key,
    /// State to go back to; `None`: the entity did not exist.
    pre: Option<State>,
    pre_version: Option<String>,
    /// Version the step left behind.
    version: Option<String>,
    /// A side effect (page created by typing a link): left alone on conflict.
    soft: bool,
    residue: Option<Residue>,
}

type Remap = (Key, Option<String>, Option<String>);

#[derive(Debug, Clone)]
struct Step {
    seq: u64,
    /// Block being typed in, when the step is a plain text edit.
    typing: Option<BlockId>,
    at: i64,
    changes: Vec<Change>,
}

#[derive(Debug, Default)]
struct Log {
    /// Changes of the open transaction, in write order (may repeat keys).
    pending: Vec<Change>,
    typing: Option<BlockId>,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    next_seq: u64,
    /// First sequence number of the open group.
    group: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    Edit,
    Undo,
    Redo,
}

#[derive(Debug, Default)]
pub(crate) struct UndoState {
    /// Steps kept; 0 while recording is off.
    max_steps: Cell<usize>,
    /// Depth of [`Graph::without_undo`].
    paused: Cell<u32>,
    soft: Cell<bool>,
    mode: Cell<Mode>,
    log: RefCell<Log>,
}

/// Restores a cell on drop, so an early return or panic cannot leave it changed.
struct Restore<'a, T: Copy>(&'a Cell<T>, T);

impl<T: Copy> Drop for Restore<'_, T> {
    fn drop(&mut self) {
        self.0.set(self.1);
    }
}

fn set<T: Copy>(cell: &Cell<T>, value: T) -> Restore<'_, T> {
    Restore(cell, cell.replace(value))
}

/// What a finished transaction recorded, pushed once its commit succeeded.
pub(crate) struct Collected {
    changes: Vec<Change>,
    remaps: Vec<Remap>,
    typing: Option<BlockId>,
}

/// Same content for the user: folding and timestamps are not edits.
fn same_state(a: &Option<State>, b: &Option<State>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(State::Page(a)), Some(State::Page(b))) => {
            Page {
                updated_at: b.updated_at,
                ..(**a).clone()
            } == **b
        }
        (Some(State::Block(a)), Some(State::Block(b))) => {
            a.page_id == b.page_id
                && a.parent_id == b.parent_id
                && a.position == b.position
                && a.content == b.content
                && a.properties == b.properties
        }
        (Some(State::Alias { alias: a, page: p }), Some(State::Alias { alias: b, page: q })) => {
            a == b && p == q
        }
        (Some(State::TypeDef(a)), Some(State::TypeDef(b))) => a == b,
        _ => false,
    }
}

impl Log {
    /// `key` went from one version to another without a user-visible change: steps expecting
    /// the old version now expect the new one.
    fn remap(&mut self, remaps: &[Remap]) {
        if remaps.is_empty() {
            return;
        }
        let by_key: HashMap<&Key, (&Option<String>, &Option<String>)> =
            remaps.iter().map(|(k, a, b)| (k, (a, b))).collect();
        for c in self
            .undo
            .iter_mut()
            .chain(self.redo.iter_mut())
            .flat_map(|s| s.changes.iter_mut())
        {
            if let Some((from, to)) = by_key.get(&c.key) {
                if c.version == **from {
                    c.version = (*to).clone();
                }
                if c.pre_version == **from {
                    c.pre_version = (*to).clone();
                }
            }
        }
    }

    fn trim(&mut self, max_steps: usize) {
        let mut total: usize = self.undo.iter().map(|s| s.changes.len()).sum();
        while self.undo.len() > max_steps || (total > MAX_CHANGES && !self.undo.is_empty()) {
            total -= self.undo.pop_front().map_or(0, |s| s.changes.len());
        }
    }
}

/// Adds `next` (which happened after) to `into`, keeping the oldest pre-images.
fn absorb(into: &mut Vec<Change>, next: Vec<Change>) {
    let mut index: HashMap<Key, usize> = into
        .iter()
        .enumerate()
        .map(|(i, c)| (c.key.clone(), i))
        .collect();
    for c in next {
        match index.get(&c.key) {
            Some(&i) => {
                let old = &mut into[i];
                old.version = c.version;
                old.soft &= c.soft;
                old.residue = old.residue.take().or(c.residue);
            }
            None => {
                index.insert(c.key.clone(), into.len());
                into.push(c);
            }
        }
    }
}

impl Graph {
    /// Starts recording this handle's edits, keeping at most `max_steps` of them (0 stops
    /// recording and forgets the history).
    pub fn enable_undo(&self, max_steps: usize) {
        self.undo.max_steps.set(max_steps);
        let mut log = self.undo.log.borrow_mut();
        if max_steps == 0 {
            *log = Log::default();
        } else {
            log.trim(max_steps);
        }
    }

    /// Runs `f` without recording its writes: importers, restores and anything else that is
    /// not an edit the user could expect Ctrl+Z to revert. Steps recorded before stay, and are
    /// refused as conflicts if `f` changed what they touch. Calls nest.
    pub fn without_undo<T>(&self, f: impl FnOnce(&Graph) -> T) -> T {
        let _paused = set(&self.undo.paused, self.undo.paused.get() + 1);
        f(self)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.log.borrow().undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undo.log.borrow().redo.is_empty()
    }

    /// Opens a group: everything recorded until [`Graph::undo_group_end`] is one step. For user
    /// actions made of several graph operations that cannot share a transaction. Groups do not
    /// nest (opening one closes the one before).
    pub fn undo_group_begin(&self) -> Result<()> {
        self.undo_group_end()?;
        let mut log = self.undo.log.borrow_mut();
        log.group = Some(log.next_seq);
        Ok(())
    }

    /// Closes the open group, if any.
    pub fn undo_group_end(&self) -> Result<()> {
        let joined = {
            let mut log = self.undo.log.borrow_mut();
            let Some(start) = log.group.take() else {
                return Ok(());
            };
            let at = log.undo.partition_point(|s| s.seq < start);
            let mut steps = log.undo.split_off(at).into_iter();
            let Some(mut first) = steps.next() else {
                return Ok(());
            };
            for s in steps {
                absorb(&mut first.changes, s.changes);
                first.at = s.at;
                if first.typing != s.typing {
                    first.typing = None;
                }
            }
            first
        };
        self.push_pruned(joined)?;
        self.join_typing()
    }

    /// Reverts the last recorded step by writing new ops.
    pub fn undo(&self) -> Result<UndoOutcome> {
        self.replay(Mode::Undo)
    }

    /// Re-applies the last undone step (any new edit clears what could be redone).
    pub fn redo(&self) -> Result<UndoOutcome> {
        self.replay(Mode::Redo)
    }

    // ------------------------------------------------------------- recording

    fn undo_recording(&self) -> bool {
        self.undo.max_steps.get() > 0 && self.undo.paused.get() == 0
    }

    /// Records the state of `key` before a local write to it.
    pub(crate) fn undo_capture(&self, key: Key) -> Result<()> {
        if !self.undo_recording() {
            return Ok(());
        }
        let change = Change {
            pre: self.undo_state(&key)?,
            pre_version: self.undo_version(&key)?,
            version: None,
            soft: self.undo.soft.get(),
            residue: None,
            key,
        };
        self.undo.log.borrow_mut().pending.push(change);
        Ok(())
    }

    /// Records a page about to be deleted: its row, aliases and local statistics.
    pub(crate) fn undo_capture_page_removal(&self, id: PageId) -> Result<()> {
        if !self.undo_recording() {
            return Ok(());
        }
        for a in self.aliases_of(id)? {
            self.undo_capture(Key::Alias(title_key(&a)))?;
        }
        self.undo_capture(Key::Page(id))?;
        let s = id.to_string();
        let mut st = self
            .conn()
            .prepare_cached("SELECT day, edits FROM page_activity WHERE page_id=?1")?;
        let activity = st
            .query_map([&s], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut st = self
            .conn()
            .prepare_cached("SELECT a, b, weight, last_fired FROM synapses WHERE a=?1 OR b=?1")?;
        let synapses = st
            .query_map([&s], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        if let Some(c) = self.undo.log.borrow_mut().pending.last_mut() {
            c.residue = Some(Residue { activity, synapses });
        }
        Ok(())
    }

    /// Marks what `f` writes as a side effect of the edit around it.
    pub(crate) fn undo_side_effect<T>(&self, f: impl FnOnce() -> T) -> T {
        let _soft = set(&self.undo.soft, true);
        f()
    }

    /// The running operation is a plain text edit of `block`.
    pub(crate) fn undo_typing(&self, block: BlockId) {
        if self.undo_recording() {
            self.undo.log.borrow_mut().typing = Some(block);
        }
    }

    /// Number of changes recorded so far; `outer` starts a new transaction.
    pub(crate) fn undo_begin(&self, outer: bool) -> usize {
        let mut log = self.undo.log.borrow_mut();
        if outer {
            log.pending.clear();
            log.typing = None;
        }
        log.pending.len()
    }

    /// A savepoint was rolled back: forgets what was recorded since `mark`.
    pub(crate) fn undo_rollback(&self, mark: usize) {
        self.undo.log.borrow_mut().pending.truncate(mark);
    }

    /// Finishes the recording of an outermost transaction, before it commits.
    pub(crate) fn undo_collect(&self) -> Result<Option<Collected>> {
        let (pending, typing) = {
            let mut log = self.undo.log.borrow_mut();
            (std::mem::take(&mut log.pending), log.typing.take())
        };
        if pending.is_empty() {
            return Ok(None);
        }
        let mut changes = Vec::new();
        absorb(&mut changes, pending);
        let mut out = Collected {
            changes: Vec::with_capacity(changes.len()),
            remaps: Vec::new(),
            typing,
        };
        for mut c in changes {
            c.version = self.undo_version(&c.key)?;
            let now = self.undo_state(&c.key)?;
            if same_state(&c.pre, &now) {
                out.remaps.push((c.key, c.pre_version, c.version));
            } else if !(c.pre.is_none() && matches!(&now, Some(State::Page(p)) if p.is_journal())) {
                out.changes.push(c);
            }
        }
        Ok(Some(out))
    }

    /// Adds a committed transaction to the history.
    pub(crate) fn undo_commit(&self, done: Collected) -> Result<()> {
        {
            let mut log = self.undo.log.borrow_mut();
            log.remap(&done.remaps);
            if done.changes.is_empty() {
                return Ok(());
            }
            let seq = log.next_seq;
            log.next_seq += 1;
            let step = Step {
                seq,
                typing: done.typing,
                at: self.now_ms(),
                changes: done.changes,
            };
            match self.undo.mode.get() {
                Mode::Undo => log.redo.push(step),
                Mode::Redo => log.undo.push_back(step),
                Mode::Edit => {
                    log.redo.clear();
                    log.undo.push_back(step);
                    log.trim(self.undo.max_steps.get());
                }
            }
            if log.group.is_some() {
                return Ok(());
            }
        }
        self.join_typing()
    }

    /// Joins the last step to the one before when both are the same stretch of typing.
    fn join_typing(&self) -> Result<()> {
        let joined = {
            let mut log = self.undo.log.borrow_mut();
            let n = log.undo.len();
            if n < 2 {
                return Ok(());
            }
            let (prev, last) = (&log.undo[n - 2], &log.undo[n - 1]);
            if last.typing.is_none()
                || last.typing != prev.typing
                || !(0..=TYPING_GAP_MS).contains(&(last.at - prev.at))
            {
                return Ok(());
            }
            let (Some(last), Some(mut prev)) = (log.undo.pop_back(), log.undo.pop_back()) else {
                return Ok(());
            };
            absorb(&mut prev.changes, last.changes);
            prev.at = last.at;
            prev
        };
        self.push_pruned(joined)
    }

    /// Pushes a step merged from several, without the changes that cancelled out.
    fn push_pruned(&self, step: Step) -> Result<()> {
        let mut remaps = Vec::new();
        let mut changes = Vec::with_capacity(step.changes.len());
        for c in step.changes {
            if same_state(&c.pre, &self.undo_state(&c.key)?) {
                remaps.push((c.key, c.pre_version, c.version));
            } else {
                changes.push(c);
            }
        }
        let mut log = self.undo.log.borrow_mut();
        log.remap(&remaps);
        if !changes.is_empty() {
            log.undo.push_back(Step { changes, ..step });
            log.trim(self.undo.max_steps.get());
        }
        Ok(())
    }

    // ---------------------------------------------------------------- replay

    fn replay(&self, mode: Mode) -> Result<UndoOutcome> {
        if !self.conn().is_autocommit() {
            return Err(Error::Invalid("undo inside a transaction".into()));
        }
        let step = {
            let mut log = self.undo.log.borrow_mut();
            match mode {
                Mode::Redo => log.redo.pop(),
                _ => log.undo.pop_back(),
            }
        };
        let Some(step) = step else {
            return Ok(UndoOutcome::Nothing);
        };
        let applied = {
            let _mode = set(&self.undo.mode, mode);
            self.transaction(|g| g.apply_step(&step))
        };
        let mut log = self.undo.log.borrow_mut();
        match applied {
            Ok(Some((out, remaps))) => {
                log.remap(&remaps);
                // Typing after an undo starts a new step.
                if let Some(last) = log.undo.back_mut() {
                    last.typing = None;
                }
                Ok(UndoOutcome::Done(out))
            }
            Ok(None) => Ok(UndoOutcome::Conflict),
            Err(e) => {
                match mode {
                    Mode::Redo => log.redo.push(step),
                    _ => log.undo.push_back(step),
                }
                Err(e)
            }
        }
    }

    /// Restores the pre-images of `step`; `None` when it conflicts with later changes.
    fn apply_step(&self, step: &Step) -> Result<Option<(UndoStep, Vec<Remap>)>> {
        let Some(skip) = self.undo_check(step)? else {
            return Ok(None);
        };
        let changes: Vec<&Change> = step
            .changes
            .iter()
            .filter(|c| !skip.contains(&c.key))
            .collect();
        // Page of each block that goes away, to know where to look afterwards.
        let mut touched: Vec<(PageId, Option<BlockId>)> = Vec::new();
        for c in &changes {
            match (&c.key, &c.pre) {
                (Key::Block(id), Some(State::Block(b))) => touched.push((b.page_id, Some(*id))),
                (Key::Block(id), _) => {
                    if let Some(b) = self.get_block(*id)? {
                        touched.push((b.page_id, None));
                    }
                }
                (Key::Page(id), _) if !c.soft => touched.push((*id, None)),
                (Key::Alias(_), Some(State::Alias { page, .. })) => touched.push((*page, None)),
                (Key::Alias(key), None) => {
                    if let Some(p) = self.page_by_title(key)? {
                        touched.push((p.id, None));
                    }
                }
                _ => {}
            }
        }

        let mut out = UndoStep {
            blocks_only: changes
                .iter()
                .all(|c| c.soft || matches!(c.key, Key::Block(_))),
            ..Default::default()
        };
        // Blocks leave a page before it is deleted (deleting a page drops the blocks on it).
        for c in &changes {
            let _soft = set(&self.undo.soft, c.soft);
            if let (Key::Block(id), None) = (&c.key, &c.pre) {
                self.remove_block_row(*id, &self.tick())?;
            }
        }
        for c in &changes {
            let _soft = set(&self.undo.soft, c.soft);
            if let (Key::Block(id), Some(State::Block(b))) = (&c.key, &c.pre) {
                let mut b = (**b).clone();
                if let Some(cur) = self.get_block(*id)? {
                    b.collapsed = cur.collapsed;
                }
                self.write_block(&b, &self.tick())?;
            }
        }
        for c in &changes {
            let _soft = set(&self.undo.soft, c.soft);
            if let (Key::Page(id), None) = (&c.key, &c.pre) {
                self.remove_page_row(*id, &self.tick())?;
                out.deleted.push(*id);
            }
        }
        for c in &changes {
            let _soft = set(&self.undo.soft, c.soft);
            if let (Key::Page(id), Some(State::Page(p))) = (&c.key, &c.pre) {
                let mut p = (**p).clone();
                if let Some(cur) = self.get_page(*id)? {
                    p.updated_at = p.updated_at.max(cur.updated_at);
                }
                self.write_page(&p, &self.tick())?;
                if let Some(r) = &c.residue {
                    self.restore_residue(*id, r)?;
                }
            }
        }
        for c in &changes {
            let _soft = set(&self.undo.soft, c.soft);
            match (&c.key, &c.pre) {
                (Key::Alias(_), Some(State::Alias { alias, page })) => {
                    self.put_alias(alias, Some(*page))?;
                }
                (Key::Alias(key), _) => self.put_alias(key, None)?,
                (Key::TypeDef(_), Some(State::TypeDef(d))) => self.put_type_def(d.clone())?,
                (Key::TypeDef(key), _) => self.forget_type_def(key)?,
                _ => {}
            }
        }

        let mut remaps = Vec::with_capacity(changes.len());
        for c in &changes {
            remaps.push((
                c.key.clone(),
                c.pre_version.clone(),
                self.undo_version(&c.key)?,
            ));
        }
        let mut template = None;
        for (page, block) in touched {
            if let Some(p) = self.get_page(page)? {
                if !p.is_template() {
                    (out.page, out.block) = (Some(page), block);
                    break;
                }
                template = template.or(Some((page, block)));
            }
        }
        if let (None, Some((page, block))) = (out.page, template) {
            (out.page, out.block) = (Some(page), block);
        }
        Ok(Some((out, remaps)))
    }

    /// Whether `step` can be applied without overwriting or orphaning anything written since:
    /// the side effects to leave alone, or `None` on conflict.
    fn undo_check(&self, step: &Step) -> Result<Option<HashSet<Key>>> {
        let mut skip = HashSet::new();
        for c in &step.changes {
            if self.undo_version(&c.key)? != c.version {
                if !c.soft {
                    return Ok(None);
                }
                skip.insert(c.key.clone());
            }
        }
        let pre: HashMap<&Key, &Option<State>> = step
            .changes
            .iter()
            .filter(|c| !skip.contains(&c.key))
            .map(|c| (&c.key, &c.pre))
            .collect();
        // Rows matching `sql` that the step does not touch itself.
        let foreign = |sql: &str, id: &PageId, key: fn(uuid::Uuid) -> Key| -> Result<bool> {
            let mut st = self.conn().prepare_cached(sql)?;
            let rows = st.query_map([id.to_string()], |r| r.get::<_, String>(0))?;
            for r in rows {
                if !pre.contains_key(&key(parse_id(&r?)?)) {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        const CHILDREN: &str = "SELECT id FROM blocks WHERE parent_id=?1";
        const BLOCKS: &str = "SELECT id FROM blocks WHERE page_id=?1";
        const MEMBERS: &str = "SELECT ph.page_id FROM page_hubs ph JOIN pages p ON p.id=ph.page_id
             WHERE ph.hub_id=?1";
        let mut kept = HashSet::new();
        for c in &step.changes {
            if skip.contains(&c.key) {
                continue;
            }
            let fits = match (&c.key, &c.pre) {
                (Key::Block(id), None) => !foreign(CHILDREN, id, Key::Block)?,
                (Key::Block(id), Some(State::Block(b))) => {
                    let stays = self
                        .get_block(*id)?
                        .is_some_and(|c| c.page_id == b.page_id && c.parent_id == b.parent_id);
                    (stays && !pre.contains_key(&Key::Page(b.page_id)))
                        || self.block_fits(b, &pre, &c.version)?
                }
                (Key::Page(id), None) => {
                    !foreign(BLOCKS, id, Key::Block)? && !foreign(MEMBERS, id, Key::Page)?
                }
                (Key::Page(id), Some(State::Page(p))) => {
                    let taken = self
                        .page_by_exact_title(&p.title)?
                        .is_some_and(|o| o.id != *id && !pre.contains_key(&Key::Page(o.id)));
                    let was_hub = self.get_page(*id)?.is_some_and(|p| p.is_hub());
                    !taken
                        && !(p.is_hub() && foreign(BLOCKS, id, Key::Block)?)
                        && !(was_hub && !p.is_hub() && foreign(MEMBERS, id, Key::Page)?)
                }
                _ => true,
            };
            if !fits {
                if !c.soft {
                    return Ok(None);
                }
                kept.insert(c.key.clone());
            }
        }
        skip.extend(kept);
        Ok(Some(skip))
    }

    /// Whether `b` can go back to its page and parent.
    fn block_fits(
        &self,
        b: &Block,
        pre: &HashMap<&Key, &Option<State>>,
        version: &Option<String>,
    ) -> Result<bool> {
        let page_ok = match pre.get(&Key::Page(b.page_id)) {
            Some(Some(State::Page(p))) => !p.is_hub(),
            Some(_) => false,
            None => self.get_page(b.page_id)?.is_some_and(|p| !p.is_hub()),
        };
        if !page_ok {
            return Ok(false);
        }
        let mut seen = HashSet::from([b.id]);
        let mut parent = b.parent_id;
        while let Some(id) = parent {
            if !seen.insert(id) {
                return Ok(id != b.id);
            }
            let block = match pre.get(&Key::Block(id)) {
                Some(Some(State::Block(p))) => Some((**p).clone()),
                Some(_) => return Ok(false),
                None => self.get_block(id)?,
            };
            match block {
                Some(p) if p.page_id != b.page_id => return Ok(false),
                Some(p) => parent = p.parent_id,
                // Missing: fine only if it already was when the step was recorded (an orphan).
                None => return Ok(self.undo_version(&Key::Block(id))? <= *version),
            }
        }
        Ok(true)
    }

    fn restore_residue(&self, page: PageId, r: &Residue) -> Result<()> {
        for (day, edits) in &r.activity {
            self.exec(
                "INSERT OR IGNORE INTO page_activity(page_id, day, edits) VALUES (?1, ?2, ?3)",
                params![page.to_string(), day, edits],
            )?;
        }
        for (a, b, weight, last_fired) in &r.synapses {
            self.exec(
                "INSERT OR IGNORE INTO synapses(a, b, weight, last_fired) VALUES (?1, ?2, ?3, ?4)",
                params![a, b, weight, last_fired],
            )?;
        }
        Ok(())
    }

    // ----------------------------------------------------------- entity reads

    fn undo_state(&self, key: &Key) -> Result<Option<State>> {
        Ok(match key {
            Key::Page(id) => self.get_page(*id)?.map(|p| State::Page(Box::new(p))),
            Key::Block(id) => self.get_block(*id)?.map(|b| State::Block(Box::new(b))),
            Key::Alias(key) => {
                let row: Option<(String, String)> = self
                    .row(
                        "SELECT alias, page_id FROM aliases WHERE alias_key=?1",
                        [key],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match row {
                    Some((alias, page)) => Some(State::Alias {
                        alias,
                        page: parse_id(&page)?,
                    }),
                    None => None,
                }
            }
            Key::TypeDef(key) => self.type_def(key)?.map(State::TypeDef),
        })
    }

    /// HLC of the last write to `key`, deletions included.
    fn undo_version(&self, key: &Key) -> Result<Option<String>> {
        let get = |sql: &str, id: &str| self.row(sql, [id], |r| r.get(0)).optional();
        let tombstone = |id: &str| get("SELECT hlc FROM tombstones WHERE id=?1", id);
        Ok(match key {
            Key::Page(id) => {
                let id = id.to_string();
                match get("SELECT hlc FROM pages WHERE id=?1", &id)? {
                    Some(v) => Some(v),
                    None => tombstone(&id)?,
                }
            }
            Key::Block(id) => {
                let id = id.to_string();
                match get("SELECT hlc FROM blocks WHERE id=?1", &id)? {
                    Some(v) => Some(v),
                    None => tombstone(&id)?,
                }
            }
            Key::Alias(key) => match get("SELECT hlc FROM aliases WHERE alias_key=?1", key)? {
                Some(v) => Some(v),
                None => tombstone(&format!("alias:{key}"))?,
            },
            Key::TypeDef(key) => get("SELECT hlc FROM type_defs WHERE type_key=?1", key)?,
        })
    }
}
