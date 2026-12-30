# Synapse

## Overview
Native "second brain" notes app (outliner with linked pages and journals, in the vein of Logseq) for
Android, Linux and Windows. Rust core shared by a Flutter client (via flutter_rust_bridge)
and an optional self-hosted sync server. Local-only (standalone graph) or client-server
(online graph). No webviews.

## Commands
- Format: `cargo fmt --all` (Rust), `dart format app/` (Flutter)
- Lint: `cargo clippy --workspace --all-targets -- -D warnings`, `cd app && dart analyze`
  (`flutter analyze` crashes on non-ASCII paths like `Darío/`)
- Test: `cargo test --workspace`, `cd app && flutter test`
- Run server: `SYNAPSE_DATA_DIR=/tmp/syn SYNAPSE_AUTH_TOKEN=<16+ chars> cargo run -p synapse-server`
  (add `SYNAPSE_MCP_TOKEN=<16+ chars>` for MCP at `/v1/graphs/{id}/mcp`)
- Run MCP (stdio): `cargo run -p synapse-mcp -- --graph <copy of a graph> [--allow-write]`
- Run app: `cd app && flutter run -d linux` (or `-d windows`, an Android device); Flutter SDK
  in `~/development/flutter/bin`. Graph dir override: `SYNAPSE_GRAPH=/path`. See `docs/app.md`.
- Build bundled modules (WASM, needs `rustup target add wasm32-unknown-unknown`):
  `scripts/build-modules.sh` (commit the `.wasm` it writes to `app/assets/modules/`)
- Regenerate FFI bindings: `cd app && flutter_rust_bridge_codegen generate` (frb 2.13.0; commit
  the generated Rust and Dart files)

## Architecture
Cargo workspace under `crates/`, Flutter app under `app/`. Details in `docs/architecture.md`,
roadmap in `docs/plan.md`.
- `synapse-core`: domain model (blocks, pages, journals, typed links), SQLite store, blob store.
- `synapse-search`: full-text (tantivy) + vector index; auto-link suggestions.
- `synapse-import`: Logseq graph importer (Markdown and org, journals, assets, whiteboards).
- `synapse-ai`: provider-agnostic LLM/embeddings clients (user-supplied API keys).
- `synapse-history`: automatic git-like snapshots of the graph.
- `synapse-caldav`: CalDAV calendar + VTODO tasks.
- `synapse-sync` / `synapse-server`: client-server protocol and axum server (`docs/sync.md`).
- `synapse-crypto`: Argon2id and XChaCha20-Poly1305 primitives shared by modules and sync.
- `synapse-modules`: sandboxed WebAssembly modules (wasmi), permissions, host crypto
  (`docs/modules.md`); module sources and SDK in `modules/` (own workspace, wasm32 only).
- `synapse-mcp`: MCP tools for AI assistants; stdio binary + HTTP service (`docs/mcp.md`).
- `synapse-update`: new releases of the app: check, download, install (`docs/updates.md`).
- `synapse-ffi`: the only API surface exposed to Flutter.

## Conventions
- The Flutter app never touches storage directly; everything goes through `synapse-ffi`.
  UI code depends on the `GraphBackend` interface, not the generated FFI class (tests use an
  in-memory backend).
- Core crates are sync-free of UI concerns and must compile for Android (no desktop-only deps
  in `synapse-core`).
- Encrypted sync: ops leave and enter `SyncClient` only through `push_ops` / `pull_ops`. A change
  to what is encrypted or how (`synapse-sync/src/encryption.rs`) bumps `ENCRYPTION_VERSION`.
- IDs are UUIDv7 (time-ordered). Journals are keyed by local date `YYYY-MM-DD`.
- Several processes write the same graph with one actor id (app, stdio MCP). Write through `Graph`
  methods or `Graph::transaction`; code that opens its own `BEGIN IMMEDIATE` must call
  `Graph::refresh_clock` right after.
- Heavy files go to the content-addressed blob store, never into SQLite rows.
- Version lives in the root `VERSION` file (bumped by CI only, see Git workflow).

## Workflow quirks
- Hooks: `.claude/hooks/format.sh` formats after edits; `.claude/hooks/stop-check.sh` runs
  clippy + tests before a turn ends.

## Git workflow

```
feat/* ─┐
fix/*  ─┴─► development ──(release PR)──► main
                            hotfix/* ───► main
```

- `main` holds released code; `development` is the integration branch and the default branch.
  Both are protected: no deletion, no force push, no direct commits. Changes land only through
  PRs with green CI.
- New work: branch from `development` as `feat/<topic>` or `fix/<topic>` and open the PR against
  `development`. This also applies to Claude Code worktrees and cloud sessions: never use
  `claude/*` or other prefixes, and never target `main` from a feature branch.
- Urgent production fix: branch from `main` as `hotfix/<topic>` and open the PR against `main`.
  CI merges `main` back into `development` afterwards.
- Release: PR from `development` to `main`, merged with a merge commit (no squash or rebase).
- Head branches are deleted automatically after the merge.
- CI (`.github/workflows/ci.yml`, job `ci`) runs lint, tests and build on every push to every
  branch and on every PR. It must pass before merging. Jobs `build-android` (arm64 APK) and
  `build-windows` (GitHub only, unless the repo variable `WINDOWS_RUNNER` is `true`) compile
  the platforms that cannot be built locally.
- Versioning is automatic (`.github/workflows/version.yml`), `X.Y.Z` starting at `1.0.0`:
  a merge into `development` bumps Z; `development` → `main` bumps Y and resets Z; `hotfix/*` →
  `main` bumps Z. Every bump on `main` is tagged `vX.Y.Z`. X is only bumped by hand, in a PR that
  edits the files listed in `.github/version-files`. Never change the version otherwise, and leave
  `version-bot` commits alone.
- Packages: `.github/workflows/release.yml` builds the Linux app, server and MCP binaries, Android APK and Windows zip on every `vX.Y.Z` tag (every merge into `main`); see `docs/release.md`.

## Deployment
- Server: see `docs/server.md` (LXC/VPS + systemd, per the `web-deploy` skill).

## Gotchas
- Logseq graphs mix `.md` and `.org`; the importer parses both and keeps what it does not
  understand verbatim (`docs/import.md`).
- `synapse_history::History` is not `Send` (gix without `parallel`): the FFI opens one per call
  instead of keeping it in an opaque service.
