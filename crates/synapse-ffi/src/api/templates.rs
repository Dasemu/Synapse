//! Page, block and journal templates (`synapse_core::templates`).

use super::graph::{SynapseGraph, parse_id};
use anyhow::{Result, anyhow};
use synapse_core::{Placement, TemplateKind, is_template_page};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateSource {
    Page,
    Block,
    Hub,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateDto {
    /// What to pass to `insert_template` (a page or a block).
    pub id: String,
    pub name: String,
    pub source: TemplateSource,
    pub page_id: String,
    pub page_title: String,
    /// New journals start from it.
    pub journal: bool,
}

impl SynapseGraph {
    /// Every template: pages, then blocks, then hubs, each by name.
    pub fn templates(&self) -> Result<Vec<TemplateDto>> {
        Ok(self
            .lock()
            .templates()?
            .into_iter()
            .map(|t| TemplateDto {
                id: t.id.to_string(),
                name: t.name,
                source: match t.kind {
                    TemplateKind::Page => TemplateSource::Page,
                    TemplateKind::Block => TemplateSource::Block,
                    TemplateKind::Hub => TemplateSource::Hub,
                },
                page_id: t.page.to_string(),
                page_title: t.page_title,
                journal: t.journal,
            })
            .collect())
    }

    /// Copies a template after `block_id`, or in its place when that block is empty. Returns
    /// the first new block (`None` for an empty template, which changes nothing).
    pub fn insert_template(&self, template_id: String, block_id: String) -> Result<Option<String>> {
        let (template, block) = (parse_id(&template_id)?, parse_id(&block_id)?);
        let g = self.lock();
        let first = g.transaction(|g| {
            let b = g
                .get_block(block)?
                .ok_or_else(|| synapse_core::Error::NotFound(block_id.clone()))?;
            let roots = g.insert_template(template, b.page_id, Placement::After(block))?;
            let has_children = g
                .page_tree(b.page_id)?
                .iter()
                .any(|(_, c)| c.parent_id == Some(block));
            if !roots.is_empty() && b.content.trim().is_empty() && !has_children {
                g.delete_block(block)?;
            }
            Ok(roots.first().copied())
        })?;
        Ok(first.map(|b| b.to_string()))
    }

    pub fn is_template(&self, page_id: String) -> Result<bool> {
        let p = self
            .lock()
            .get_page(parse_id(&page_id)?)?
            .ok_or_else(|| anyhow!("page {page_id} not found"))?;
        Ok(is_template_page(&p))
    }

    pub fn set_page_template(&self, page_id: String, on: bool) -> Result<()> {
        self.lock().set_page_template(parse_id(&page_id)?, on)?;
        Ok(())
    }

    /// Chooses the page every new journal starts from (`None`: journals start empty).
    pub fn set_journal_template(&self, page_id: Option<String>) -> Result<()> {
        let id = page_id.as_deref().map(parse_id).transpose()?;
        Ok(self.lock().set_journal_template(id)?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::dto::{Place, PlaceKind};
    use super::super::undo::UndoStatus;
    use super::*;

    #[test]
    fn inserting_replaces_an_empty_block_in_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let g = SynapseGraph::open(dir.path().to_string_lossy().into_owned()).unwrap();
        let add = |page: &str, text: &str| {
            let place = Place {
                kind: PlaceKind::LastChildOf,
                anchor: None,
            };
            g.insert_block(page.into(), place, text.into()).unwrap().id
        };
        let shape = |page: &str| -> Vec<String> {
            let rows = g.outline(page.into()).unwrap();
            rows.into_iter().map(|b| b.content).collect()
        };
        let t = g.open_page("T".into()).unwrap().page.id;
        add(&t, "{{title}}");
        add(&t, "two");
        g.set_page_template(t.clone(), true).unwrap();
        assert!(g.is_template(t.clone()).unwrap());

        let p = g.open_page("P".into()).unwrap().page.id;
        let text = add(&p, "text");
        let empty = add(&p, "");
        let first = g.insert_template(t.clone(), empty.clone()).unwrap();
        assert_eq!(shape(&p), ["text", "P", "two"]);
        assert_eq!(first, Some(g.outline(p.clone()).unwrap()[1].id.clone()));
        // The app opens a group around every task, undo and redo included.
        let grouped = |undo: bool| {
            g.undo_group_begin().unwrap();
            let r = if undo { g.undo() } else { g.redo() }.unwrap();
            g.undo_group_end().unwrap();
            r
        };
        grouped(true);
        assert_eq!(shape(&p), ["text", ""]);
        assert_eq!(grouped(false).status, UndoStatus::Done);
        assert_eq!(shape(&p), ["text", "P", "two"]);
        let r = grouped(true);
        assert_eq!((r.status, r.page_id), (UndoStatus::Done, Some(p.clone())));
        assert!(r.blocks_only && r.available.redo);
        assert_eq!(shape(&p), ["text", ""]);
        g.insert_template(t, text).unwrap();
        assert_eq!(shape(&p), ["text", "P", "two", ""]);
    }
}
