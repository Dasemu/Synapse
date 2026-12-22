//! Everything under `api` is scanned by `flutter_rust_bridge_codegen` and exposed to Dart.
//!
//! - `ai`: the AI service (providers, asking the notes, suggestions) on `synapse-ai`.
//! - `graph`: the opaque [`graph::SynapseGraph`] handle and read-side queries.
//! - `outline`: block editing (insert, update, move, indent/outdent, merge, delete).
//! - `search`: title/block lookup for the switcher and autocompletes.
//! - `search_service`: the `synapse-search` index, shared by the search and AI features.
//! - `graph_view`: the whole page-level graph for the graph views (cached by op seq).
//! - `structure`: hubs (folder-like pages), namespaces and the legacy page purge.
//! - `tags`: free-form tags on pages (names, not pages) and their vocabulary.
//! - `undo`: undo and redo of this device's edits.
//! - `templates`: page, block and journal templates.
//! - `annotations`: notes on regions of an image (child blocks of the image's block).
//! - `modules`: installed WebAssembly modules (synapse-modules) and requests to them.
//! - `layout`: Barnes-Hut force-directed layout, stepped from Dart off the UI thread.
//!
//! Extension points for Phase 2 (one module each, methods on `SynapseGraph` or their own
//! opaque handles): `ai` (synapse-ai), `history` (synapse-history), `caldav`
//! (synapse-caldav) and `sync` (synapse-sync client). Add `pub mod <name>;` here, implement it
//! on top of the locked `Graph`, and regenerate the bindings.

pub mod ai;
pub mod annotations;
pub mod dto;
pub mod graph;
pub mod graph_view;
pub mod layout;
pub mod modules;
pub mod outline;
pub mod review;
pub mod search;
pub mod search_service;
pub mod structure;
pub mod tags;
pub mod templates;
pub mod undo;
