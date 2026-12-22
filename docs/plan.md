# Synapse plan

## Goals
An outliner for linked notes and journals that fixes what Logseq/Obsidian lack: native performance on Android,
Linux and Windows, a real database instead of re-parsing Markdown on every start, heavy assets
handled properly, built-in sync (self-hosted) and backup, semantic search and AI, and a
"brain-like" model where connections have strength, memory is episodic (journals) and
knowledge resurfaces on its own.

## Gaps we fix (vs Logseq / Obsidian / Notion)
| Pain | Synapse answer |
|---|---|
| Electron apps: slow start, RAM hungry, poor mobile | Rust core + Flutter AOT native UI |
| Logseq re-indexes huge graphs, chokes on big assets | SQLite store + content-addressed blob store, incremental index |
| Sync is paid or fragile (iCloud/Syncthing conflicts) | Own op-log sync with HLC clocks, self-hosted server |
| Only keyword search | Full-text (tantivy) + vector search, hybrid ranking |
| Links are manual | Auto-link suggestions (title/alias matching + embeddings) |
| Journals are isolated files | Journals chained in time; pages anchored to their journals |
| No history beyond file history | Automatic git-like snapshots, restore any version |
| Calendar/tasks live elsewhere | CalDAV events + VTODO tasks inside journals |

## Brain-like model
- **Episodic memory**: every journal links to the previous and next journal that exists.
- **Origin**: a page created inside a journal block remembers that journal (`origin_journal`).
- **Activity trail**: each edit of a page records the day; the page links to those journals.
- **Synapses**: every link is an edge with a *weight*. Co-visiting or co-editing two notes
  strengthens their edge (Hebbian); weights decay over time unless reinforced.
- **Spreading activation**: "related" panel = activate the current note, propagate through
  weighted edges with decay, rank by activation (plus vector similarity).
- **Resurfacing**: spaced-repetition-style review of notes/blocks flagged as cards, and
  "on this day" + "forgotten but strongly connected" suggestions in the daily journal.
- **Consolidation** (AI): nightly/weekly summaries of journals into evergreen notes, proposed
  links and tags; the user accepts or rejects.

## Features (scope)
1. Logseq importer: pages, journals, properties, block refs, embeds, tags, aliases, assets
   (large files streamed into the blob store), `logseq/config.edn` basics.
2. Efficient storage: SQLite (WAL) + blob store, op log for sync and undo.
3. Native GUI with rich text (block outliner, inline formatting, images, code, tables).
4. Auto-link suggestions.
5. Vector search (embeddings via AI provider or local model), hybrid with full-text.
6. Standalone (local graph) and client-server (online graph) modes, same API.
7. Semi-integrated AI: Anthropic, OpenAI, Gemini, Ollama/OpenAI-compatible; user API keys
   stored in the OS keystore. Ask-your-graph (RAG), summarize, rewrite, extract tasks.
8. Modules: WASM plugins (sandboxed, capability-based API) for commands, block renderers,
   importers.
9. Performance: lazy loading, virtualized lists, incremental indexing, background workers.
10. Temporal journals and page anchoring (see brain-like model).
11. Automatic backup: periodic git snapshots of a Markdown export of the graph.
12. Rich text.
13. CalDAV calendars and task lists (VTODO), shown in journals, two-way sync.
14. Graph views: force graph, **timeline** (journals on a line, pages hanging from their
    journals), local neighborhood, heat map of activity.
15. Extras: queries (Datalog-lite filters), templates, flashcards (SRS), quick capture
    (Android share target, global hotkey on desktop), web clipper via share, encryption at
    rest for the server (done as optional end-to-end encrypted graphs, `docs/sync.md`),
    PDF/image annotation as blocks (later).

## Status
The foundation, one crate per piece and their integration into the app are done, and so are the
modules and extras except for what is listed as pending.

| Feature | State | Docs |
|---|---|---|
| Outliner, journals, hubs, types, tags, tabs, themes | done | [app.md](app.md) |
| Logseq import (CLI and in-app wizard, `.org`, whiteboards, queries) | done; no wizard on Android | [import.md](import.md) |
| Full-text and vector search, link suggestions | done | [search.md](search.md) |
| AI: ask your graph, summaries, tasks, rewrite, links and tags, weekly consolidation | done | [ai.md](ai.md) |
| Snapshots, page history, restore, push to a Git remote | done | [history.md](history.md) |
| CalDAV: several accounts, own certificates, tasks and events both ways | done | [caldav.md](caldav.md) |
| Sync client and server, end-to-end encrypted graphs, named tokens, quotas, blob garbage collection | done | [sync.md](sync.md), [server.md](server.md) |
| Graph views: network, synapses, clusters, tree, timeline, local graph | done | [app.md](app.md) |
| WASM modules (views, macros, commands) | done | [modules.md](modules.md) |
| `{{query}}` blocks | done | [queries.md](queries.md) |
| Flashcards, "on this day", forgotten notes | done | [review.md](review.md) |
| Undo, templates, notes on image regions | done | [editing.md](editing.md) |
| Quick capture: Android share target, desktop hotkey | done; Android and Windows not tried on a device | [capture.md](capture.md) |
| MCP server | done | [mcp.md](mcp.md) |
| Release packages: Linux, Windows, Android, server, MCP | done; the APK needs the signing secrets | [release.md](release.md) |

### Pending
- **PDF annotation**: needs a PDF renderer, a dependency still to be agreed.
- **Encryption at rest for plaintext server graphs**: not built in; use an end-to-end encrypted
  graph ([sync.md](sync.md)) or a LUKS volume ([server.md](server.md)).
- Rejected suggestions do not lower the edge weight yet.
- Activity heat map; importers as modules.
- Op-log compaction ([sync.md](sync.md)). Each feature's doc lists its other known limits.

## Dependencies (core)
- `rusqlite` (bundled SQLite: portable to Android/Windows, no system lib).
- `uuid` v7 (time-ordered ids, good index locality), `chrono` (dates/journals).
- `serde`/`serde_json` (properties, op payloads), `thiserror` (errors),
  `blake3` (fast content hashing for the blob store).
