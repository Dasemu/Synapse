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
//! - `undo`: undo and redo of this device's edits.
//! - `templates`: page, block and journal templates.
//! - `update`: new releases of the app (synapse-update).
//! - `annotations`: notes on regions of an image (child blocks of the image's block).
//! - `modules`: installed WebAssembly modules (synapse-modules) and requests to them.
//! - `layout`: Barnes-Hut force-directed layout, stepped from Dart off the UI thread.
//!
//! Optional features are their own opaque handles over the shared graph, one module each:
//! `ai`, `calendar`, `history`, `importer`, `review` and `sync`. To add one, add
//! `pub mod <name>;` here, implement it, and regenerate the bindings.

pub mod ai;
pub mod annotations;
pub mod calendar;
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
pub mod templates;
pub mod undo;
pub mod update;
