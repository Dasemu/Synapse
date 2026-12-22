//! Logseq import (`synapse-import`): a read-only preview, and the import itself, which streams
//! its progress and can be cancelled.
//!
//! An import is one transaction and holds the graph lock until it ends, so the app blocks
//! editing meanwhile.

use super::graph::SynapseGraph;
use crate::frb_generated::StreamSink;
use anyhow::{Result, bail};
use flutter_rust_bridge::frb;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use synapse_core::Graph;
use synapse_import::{CANCELLED, ExistingPages, ImportOptions, Phase, Report, import_logseq};

/// What importing a folder would read.
pub struct ImportPreviewData {
    pub pages: u32,
    pub journals: u32,
    pub whiteboards: u32,
    pub drawings: u32,
    pub assets: u32,
    pub asset_bytes: i64,
    pub markdown_files: u32,
    pub org_files: u32,
    pub warnings: Vec<String>,
}

pub struct ImportReportData {
    pub pages: u32,
    pub journals: u32,
    pub blocks: u32,
    pub boards: u32,
    pub assets: u32,
    pub asset_bytes: i64,
    pub updated: u32,
    pub unchanged: u32,
    pub org_files: u32,
    pub skipped_legacy: Vec<String>,
    pub unconverted_queries: Vec<String>,
    pub warnings: Vec<String>,
}

/// One step of a running import. The last event has `report`, `error` or `cancelled` set.
pub struct ImportEvent {
    /// `scanning`, `assets`, `parsing`, `pages` or `blocks`; empty in the last event.
    pub phase: String,
    pub done: u32,
    pub total: u32,
    pub report: Option<ImportReportData>,
    pub error: Option<String>,
    /// The import was cancelled and nothing was changed.
    pub cancelled: bool,
}

pub struct ImportService {
    graph: Arc<Mutex<Graph>>,
    cancel: Arc<AtomicBool>,
    running: AtomicBool,
}

impl ImportService {
    #[frb(sync)]
    pub fn open(graph: &SynapseGraph) -> ImportService {
        ImportService {
            graph: graph.shared(),
            cancel: Arc::default(),
            running: AtomicBool::new(false),
        }
    }

    /// Counts what is in the Logseq graph at `dir`. Writes nothing.
    pub fn preview(&self, dir: String) -> Result<ImportPreviewData> {
        preview_dir(Path::new(&dir))
    }

    /// Imports the Logseq graph at `dir`, reporting into `events`.
    pub fn run(
        &self,
        dir: String,
        skip_existing: bool,
        keep_legacy: bool,
        events: StreamSink<ImportEvent>,
    ) -> Result<()> {
        if self.running.swap(true, Ordering::SeqCst) {
            bail!("an import is already running");
        }
        self.cancel.store(false, Ordering::SeqCst);
        let opts = ImportOptions {
            existing: if skip_existing {
                ExistingPages::Skip
            } else {
                ExistingPages::Update
            },
            skip_legacy_pages: !keep_legacy,
            cancel: Some(self.cancel.clone()),
        };
        // A closed stream (the app went away) is not a reason to abort.
        run_import(&self.graph, Path::new(&dir), &opts, |e| {
            let _ = events.add(e);
        });
        self.running.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// Stops the running import; everything it wrote is rolled back.
    #[frb(sync)]
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn preview_dir(dir: &Path) -> Result<ImportPreviewData> {
    let p = synapse_import::preview(dir)?;
    Ok(ImportPreviewData {
        pages: count(p.pages),
        journals: count(p.journals),
        whiteboards: count(p.whiteboards),
        drawings: count(p.drawings),
        assets: count(p.assets),
        asset_bytes: p.asset_bytes as i64,
        markdown_files: count(p.markdown_files),
        org_files: count(p.org_files),
        warnings: p.warnings,
    })
}

fn report_data(r: Report) -> ImportReportData {
    ImportReportData {
        pages: count(r.pages),
        journals: count(r.journals),
        blocks: count(r.blocks),
        boards: count(r.boards),
        assets: count(r.assets),
        asset_bytes: r.bytes as i64,
        updated: count(r.updated),
        unchanged: count(r.unchanged),
        org_files: count(r.org_files.len()),
        skipped_legacy: r.skipped_legacy,
        unconverted_queries: r.unconverted_queries,
        warnings: r.warnings,
    }
}

fn event(phase: &str, done: usize, total: usize) -> ImportEvent {
    ImportEvent {
        phase: phase.into(),
        done: count(done),
        total: count(total),
        report: None,
        error: None,
        cancelled: false,
    }
}

fn run_import(
    graph: &Mutex<Graph>,
    dir: &Path,
    opts: &ImportOptions,
    mut emit: impl FnMut(ImportEvent),
) {
    let mut last = (Phase::Scanning, usize::MAX);
    let result = {
        let g = graph.lock().unwrap_or_else(|e| e.into_inner());
        let progress = |p: synapse_import::Progress| {
            // At most one event per percent of each phase.
            let step = (p.done * 100).checked_div(p.total).unwrap_or(0);
            if last == (p.phase, step) {
                return;
            }
            last = (p.phase, step);
            let phase = match p.phase {
                Phase::Scanning => "scanning",
                Phase::Assets => "assets",
                Phase::Parsing => "parsing",
                Phase::Pages => "pages",
                Phase::Blocks => "blocks",
            };
            emit(event(phase, p.done, p.total));
        };
        // Not an edit Ctrl+Z should revert.
        g.without_undo(|g| import_logseq(dir, g, opts, progress))
    };
    let mut done = event("", 0, 0);
    match result {
        Ok(r) => done.report = Some(report_data(r)),
        Err(e) if e.to_string().contains(CANCELLED) => done.cancelled = true,
        Err(e) => done.error = Some(e.to_string()),
    }
    emit(done);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_runs_and_cancels() {
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir(src.path().join("pages")).unwrap();
        std::fs::write(src.path().join("pages/A.md"), "- hello\n").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let graph = Mutex::new(Graph::open(dir.path()).unwrap());
        graph.lock().unwrap().enable_undo(10);
        assert_eq!(preview_dir(src.path()).unwrap().pages, 1);
        assert!(preview_dir(dir.path()).is_err());

        let mut opts = ImportOptions {
            cancel: Some(Arc::new(AtomicBool::new(true))),
            ..ImportOptions::default()
        };
        let mut events = Vec::new();
        run_import(&graph, src.path(), &opts, |e| events.push(e));
        assert!(events.last().unwrap().cancelled);
        assert!(graph.lock().unwrap().page_by_title("A").unwrap().is_none());

        opts.cancel = None;
        events.clear();
        run_import(&graph, src.path(), &opts, |e| events.push(e));
        assert_eq!(events.last().unwrap().report.as_ref().unwrap().pages, 1);
        assert!(events.iter().any(|e| e.phase == "blocks"));
        assert!(!graph.lock().unwrap().can_undo());

        events.clear();
        run_import(&graph, dir.path(), &opts, |e| events.push(e));
        assert!(events.last().unwrap().error.is_some());
    }
}
