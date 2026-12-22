//! The `synapse-search` index behind one lock, shared by the search and AI features.

use super::graph::SynapseGraph;
use anyhow::Result;
use flutter_rust_bridge::frb;
use std::sync::{Arc, Mutex};
use synapse_core::Graph;
use synapse_search::Search;

/// The search index of a graph. One per graph: tantivy allows a single writer.
#[frb(opaque)]
pub struct SearchService {
    graph: Arc<Mutex<Graph>>,
    search: Arc<Mutex<Search>>,
}

impl SearchService {
    /// Opens the index stored next to the graph (created or rebuilt if missing).
    pub fn open(graph: &SynapseGraph) -> Result<SearchService> {
        let graph = graph.shared();
        let search = Search::open(&graph.lock().unwrap_or_else(|e| e.into_inner()))?;
        Ok(SearchService {
            graph,
            search: Arc::new(Mutex::new(search)),
        })
    }

    /// Runs `f` with the index and the graph locked, always in that order. Keep it short: no
    /// network calls inside.
    #[frb(ignore)]
    pub fn with<R>(&self, f: impl FnOnce(&mut Search, &Graph) -> Result<R>) -> Result<R> {
        let mut search = self.search.lock().unwrap_or_else(|e| e.into_inner());
        let graph = self.graph.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut search, &graph)
    }
}
