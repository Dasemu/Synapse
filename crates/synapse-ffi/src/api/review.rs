//! Queries, flashcards and resurfacing (`synapse-core::{query, review}`).

use super::graph::SynapseGraph;
use anyhow::Result;
use flutter_rust_bridge::frb;
use std::sync::{Arc, Mutex, MutexGuard};
use synapse_core::review::Grade;
use synapse_core::{Error, Graph};

/// Suggestions shown per list.
const SUGGESTIONS: usize = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct QueryHitDto {
    pub block_id: String,
    pub page_id: String,
    pub page_title: String,
    pub journal_date: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueryResultDto {
    pub hits: Vec<QueryHitDto>,
    /// More blocks matched than the query's limit.
    pub truncated: bool,
    /// Why the expression could not be run (to be shown in the block).
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardGrade {
    Again,
    Hard,
    Good,
    Easy,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardLineDto {
    pub depth: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewCardDto {
    pub block_id: String,
    pub page_id: String,
    pub page_title: String,
    pub front: String,
    /// The block with its clozes revealed (cloze cards only).
    pub revealed: Option<String>,
    /// The block's children: the rest of the answer.
    pub back: Vec<CardLineDto>,
    /// Never reviewed.
    pub is_new: bool,
}

/// A journal of this day in an earlier month or year.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryDto {
    pub page_id: String,
    pub date: String,
    pub months_ago: u32,
    pub snippet: String,
}

/// A connected note not visited for a while.
#[derive(Debug, Clone, PartialEq)]
pub struct ForgottenDto {
    pub page_id: String,
    pub title: String,
    pub days: u32,
    pub links: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionsDto {
    pub on_this_day: Vec<MemoryDto>,
    pub forgotten: Vec<ForgottenDto>,
}

#[frb(opaque)]
pub struct ReviewService {
    graph: Arc<Mutex<Graph>>,
}

impl ReviewService {
    pub fn open(graph: &SynapseGraph) -> ReviewService {
        ReviewService {
            graph: graph.shared(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Graph> {
        self.graph.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn run_query(&self, source: String) -> Result<QueryResultDto> {
        match self.lock().run_query(&source) {
            Ok(r) => Ok(QueryResultDto {
                hits: r
                    .hits
                    .into_iter()
                    .map(|h| QueryHitDto {
                        block_id: h.block.id.to_string(),
                        page_id: h.block.page_id.to_string(),
                        page_title: h.page_title,
                        journal_date: h.journal_date.map(|d| d.to_string()),
                        content: h.block.content,
                    })
                    .collect(),
                truncated: r.truncated,
                error: None,
            }),
            Err(Error::Invalid(message)) => Ok(QueryResultDto {
                hits: Vec::new(),
                truncated: false,
                error: Some(message),
            }),
            Err(e) => Err(e.into()),
        }
    }

    /// Cards to review today, the most overdue first and new ones last.
    pub fn due_cards(&self) -> Result<Vec<ReviewCardDto>> {
        Ok(self
            .lock()
            .due_cards()?
            .into_iter()
            .map(|c| ReviewCardDto {
                block_id: c.block.id.to_string(),
                page_id: c.block.page_id.to_string(),
                page_title: c.page_title,
                front: c.front,
                revealed: c.revealed,
                back: c
                    .back
                    .into_iter()
                    .map(|(depth, text)| CardLineDto { depth, text })
                    .collect(),
                is_new: c.schedule.is_none(),
            })
            .collect())
    }

    pub fn answer_card(&self, block_id: String, grade: CardGrade) -> Result<()> {
        let grade = match grade {
            CardGrade::Again => Grade::Again,
            CardGrade::Hard => Grade::Hard,
            CardGrade::Good => Grade::Good,
            CardGrade::Easy => Grade::Easy,
        };
        self.lock()
            .review_card(super::graph::parse_id(&block_id)?, grade)?;
        Ok(())
    }

    pub fn suggestions(&self) -> Result<SuggestionsDto> {
        let g = self.lock();
        Ok(SuggestionsDto {
            on_this_day: g
                .on_this_day(SUGGESTIONS)?
                .into_iter()
                .map(|d| MemoryDto {
                    page_id: d.page.to_string(),
                    date: d.date.to_string(),
                    months_ago: d.months_ago,
                    snippet: d.snippet,
                })
                .collect(),
            forgotten: g
                .forgotten_pages(SUGGESTIONS)?
                .into_iter()
                .map(|f| ForgottenDto {
                    page_id: f.page.id.to_string(),
                    title: f.page.title,
                    days: f.days,
                    links: f.links,
                })
                .collect(),
        })
    }

    /// Hides a suggestion for a while.
    pub fn dismiss(&self, page_id: String) -> Result<()> {
        self.lock()
            .dismiss_suggestion(super::graph::parse_id(&page_id)?)?;
        Ok(())
    }
}
