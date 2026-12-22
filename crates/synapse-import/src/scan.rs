//! Finding the files of a Logseq graph, and the read-only preview built from them.

use crate::config::Config;
use crate::names;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use synapse_core::{Result, title_key};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BoardKind {
    Whiteboard,
    Excalidraw,
}

pub(crate) struct FileEntry {
    pub path: PathBuf,
    pub rel: String,
    pub stem: String,
    pub org: bool,
    pub journal: bool,
    pub board: Option<BoardKind>,
}

/// What an import of a folder would read. Nothing is written to any graph.
#[derive(Debug, Clone, Default)]
pub struct Preview {
    /// Files under `pages/`.
    pub pages: usize,
    /// Files under `journals/`.
    pub journals: usize,
    pub whiteboards: usize,
    /// Excalidraw drawings.
    pub drawings: usize,
    pub assets: usize,
    /// Total size of the files under `assets/`.
    pub asset_bytes: u64,
    pub markdown_files: usize,
    pub org_files: usize,
    pub warnings: Vec<String>,
}

pub(crate) fn check_graph(src: &Path) -> Result<()> {
    if ["pages", "journals", "whiteboards"]
        .iter()
        .any(|d| src.join(d).is_dir())
    {
        return Ok(());
    }
    Err(synapse_core::Error::Invalid(format!(
        "{} is not a Logseq graph (no pages/ or journals/)",
        src.display()
    )))
}

/// Scans `src` without reading file contents (beyond Logseq's `config.edn`).
pub fn preview(src: &Path) -> Result<Preview> {
    check_graph(src)?;
    let cfg = Config::load(src);
    let mut p = Preview::default();
    let mut titles: HashSet<String> = HashSet::new();
    for f in scan(src, &mut p.warnings) {
        match f.board {
            Some(BoardKind::Whiteboard) => p.whiteboards += 1,
            Some(BoardKind::Excalidraw) => p.drawings += 1,
            None => {
                if f.org {
                    p.org_files += 1;
                } else {
                    p.markdown_files += 1;
                }
                if f.journal {
                    p.journals += 1;
                    if names::journal_date(&f.stem, &cfg).is_none() {
                        p.warnings.push(format!(
                            "{}: not a journal file name, will be imported as a page",
                            f.rel
                        ));
                    }
                } else {
                    p.pages += 1;
                    let title = names::title_from_stem(&f.stem, &cfg);
                    if !titles.insert(title_key(&title)) {
                        p.warnings.push(format!(
                            "{}: another file has the same page name, only one is imported",
                            f.rel
                        ));
                    }
                }
            }
        }
    }
    for (_, path) in scan_assets(&src.join("assets")) {
        p.assets += 1;
        p.asset_bytes += fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    }
    Ok(p)
}

pub(crate) fn scan(src: &Path, warnings: &mut Vec<String>) -> Vec<FileEntry> {
    let mut out = Vec::new();
    for dir in ["pages", "journals", "whiteboards", "draws"] {
        let Ok(rd) = fs::read_dir(src.join(dir)) else {
            continue;
        };
        for e in rd.flatten() {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !path.is_file() {
                continue;
            }
            let Some((stem, ext)) = name.rsplit_once('.') else {
                continue;
            };
            let ext = ext.to_ascii_lowercase();
            let (org, board) = match (dir, ext.as_str()) {
                ("pages" | "journals", "md" | "markdown") => (false, None),
                ("pages" | "journals", "org") => (true, None),
                ("whiteboards", "edn") => (false, Some(BoardKind::Whiteboard)),
                ("draws", "excalidraw") => (false, Some(BoardKind::Excalidraw)),
                _ => {
                    warnings.push(format!("{dir}/{name}: unsupported file type, skipped"));
                    continue;
                }
            };
            out.push(FileEntry {
                path,
                rel: format!("{dir}/{name}"),
                stem: stem.to_string(),
                org,
                journal: dir == "journals",
                board,
            });
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

/// All files under `assets/` as `(path relative to assets with '/', absolute path)`.
pub(crate) fn scan_assets(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file()
                && let Ok(rel) = p.strip_prefix(root)
            {
                let rel = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((rel, p));
            }
        }
    }
    out.sort();
    out
}
