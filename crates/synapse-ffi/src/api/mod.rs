//! Everything under `api` is scanned by `flutter_rust_bridge_codegen` and exposed to Dart.
//!
//! - `ai`: the AI service (providers, asking the notes, suggestions) on `synapse-ai`.
//! - `graph`: the opaque [`graph::SynapseGraph`] handle and read-side queries.
//! - `outline`: block editing (insert, update, move, indent/outdent, merge, delete).
//! - `search`: title/block lookup for the switcher and autocompletes.
//! - `search_service`: the `synapse-search` index, shared by the search and AI features.
//! - `graph_view`: the whole page-level graph for the graph views (cached by op seq).
//! - `structure`: hubs (folder-like pages), namespaces and the legacy page purge.
//! - `sync`: replication with a self-hosted server (`synapse-sync` client).
//! - `tags`: free-form tags on pages (names, not pages) and their vocabulary.
//! - `modules`: installed WebAssembly modules (synapse-modules) and requests to them.
//! - `layout`: Barnes-Hut force-directed layout, stepped from Dart off the UI thread.
//!
//! Extension points for Phase 2 (one module each, methods on `SynapseGraph` or their own
//! opaque handles): `ai` (synapse-ai), `history` (synapse-history) and `caldav`
//! (synapse-caldav). Add `pub mod <name>;` here, implement it
//! on top of the locked `Graph`, and regenerate the bindings.

pub mod ai;
pub mod dto;
pub mod graph;
pub mod graph_view;
pub mod history;
pub mod importer;
pub mod layout;
pub mod modules;
pub mod outline;
pub mod review;
pub mod search;
pub mod search_service;
pub mod structure;
pub mod sync;
pub mod tags;
