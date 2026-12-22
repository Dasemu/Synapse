//! Undo and redo of this device's edits (`synapse_core::undo`).

use super::graph::SynapseGraph;
use anyhow::Result;
use synapse_core::{Graph, UndoOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoStatus {
    /// Nothing left to undo or redo.
    Nothing,
    /// The step was dropped: something in it was changed elsewhere since.
    Conflict,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UndoAvailable {
    pub undo: bool,
    pub redo: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UndoReport {
    pub status: UndoStatus,
    /// Page to show, and the block on it that changed.
    pub page_id: Option<String>,
    pub block_id: Option<String>,
    /// Pages that no longer exist.
    pub deleted: Vec<String>,
    /// Only outlines changed (no title, tags, hubs, aliases or types).
    pub blocks_only: bool,
    pub available: UndoAvailable,
}

impl SynapseGraph {
    pub fn undo(&self) -> Result<UndoReport> {
        let g = self.lock();
        let out = g.undo()?;
        Ok(report(&g, out))
    }

    pub fn redo(&self) -> Result<UndoReport> {
        let g = self.lock();
        let out = g.redo()?;
        Ok(report(&g, out))
    }

    /// Everything written until [`Self::undo_group_end`] is one undo step.
    pub fn undo_group_begin(&self) -> Result<()> {
        Ok(self.lock().undo_group_begin()?)
    }

    pub fn undo_group_end(&self) -> Result<UndoAvailable> {
        let g = self.lock();
        g.undo_group_end()?;
        Ok(available(&g))
    }
}

fn available(g: &Graph) -> UndoAvailable {
    UndoAvailable {
        undo: g.can_undo(),
        redo: g.can_redo(),
    }
}

fn report(g: &Graph, out: UndoOutcome) -> UndoReport {
    let (status, step) = match out {
        UndoOutcome::Nothing => (UndoStatus::Nothing, Default::default()),
        UndoOutcome::Conflict => (UndoStatus::Conflict, Default::default()),
        UndoOutcome::Done(step) => (UndoStatus::Done, step),
    };
    UndoReport {
        status,
        page_id: step.page.map(|p| p.to_string()),
        block_id: step.block.map(|b| b.to_string()),
        deleted: step.deleted.iter().map(|p| p.to_string()).collect(),
        blocks_only: step.blocks_only,
        available: available(g),
    }
}
