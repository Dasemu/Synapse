# Synapse

<p align="center"><img src="logo.png" alt="Synapse" width="640"></p>

A native, brain-like second brain: an outliner with linked pages, temporally chained journals,
semantic search, AI assistance and a self-hostable sync server. Runs natively on Android,
Linux and Windows (Rust core + Flutter UI, no webviews).

## Features

- Outliner with rich text, `[[links]]`, block references, tags, types, hubs and templates; undo.
- Journals chained in time, graph views and a timeline.
- Full-text and semantic search, `{{query}}` blocks and link suggestions.
- Automatic snapshots with page history and restore.
- Sync through your own server, attachments included; everything also works offline. The
  server can be updated from the app.
- CalDAV calendars and tasks in the journals, synced both ways.
- AI with your own keys (Anthropic, OpenAI, Gemini, Ollama): ask your notes, summarize, extract
  tasks. Notes are sent only when you use them or turn on automatic indexing.
- Flashcards and forgotten notes worth another look; quick capture.
- The apps tell you about new releases and can update themselves.
- Logseq importer, sandboxed WebAssembly modules and an MCP server for AI assistants.

## Quick start

```bash
cargo test --workspace
cd app && flutter run -d linux
```

See [docs/](docs/README.md) for each feature, the plan and the architecture, and [docs/mcp.md](docs/mcp.md) to
connect AI assistants (MCP).
