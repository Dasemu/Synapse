# Logseq import

Crate `synapse-import`: `preview(src) -> Preview` (reads file names and sizes, writes nothing)
and `import_logseq(src, &graph, &ImportOptions, progress) -> Report`.

In the app: **Settings → Import → Import from Logseq**. Choose the folder, check the counts and
warnings, pick the options, import, read the report. A dialog blocks the app while the import
runs (it is one transaction), and *Cancel import* rolls all of it back. Not available on
Android, which does not give apps a folder they can read by path.

CLI: `cargo run --release -p synapse-import --example import -- <logseq_dir> <graph_dir> [--skip-existing] [--keep-legacy]`.

## Pipeline
1. **Scan** `pages/`, `journals/` (`.md`, `.org`), `whiteboards/` (`.edn`), `draws/`
   (`.excalidraw`) and `assets/` (recursive). Settings are read from
   `logseq/config.edn`: `:journal/file-name-format`, `:journal/page-title-format`,
   `:file/name-format` (`:triple-lowbar` → `___` is the namespace separator, otherwise `.`).
2. **Assets**: every file in `assets/` is streamed into the blob store (`put_asset_file`, constant
   memory) keeping its original file name. So is each whiteboard and drawing file, plus the
   images embedded in drawings.
3. **Parse** (rayon): outline → block tree. Fractional positions via `position::between`.
4. **Pages**, then **aliases**, then **blocks**, written on one thread.

## Mapping
- File name → title: `a___b.md` → `a/b`, `%2F`/url-encoding decoded. A `title::` page property
  overrides it. Journals `2024_03_15.md` → journal page `2024-03-15`.
- `[[Mar 15th, 2024]]` (configured title format) is rewritten to `[[2024-03-15]]`.
- Page properties = lines before the first bullet, YAML front matter, or a first block that holds
  only properties. `alias::` also registers aliases. Block `key:: value` lines go to block
  properties (not the content); `id::` becomes the block id (so `((uuid))` refs keep working);
  `collapsed:: true` sets the flag.
- Assets: `../assets/x%20y.png` → `asset://<blake3>` in place (`![alt](asset://…)`; `?`/`#`
  suffixes kept). Missing files are left as is and reported.
- Logseq's organisational files `contents`, `card`, `favorites` and `hls__*` (PDF highlights)
  are skipped (`ImportOptions::skip_legacy_pages`, default on; `--keep-legacy` in the CLI); other
  built-in names (`TODO`, `NOW`, ...) import normally. Skipped paths go to
  `Report::skipped_legacy`, and empty stubs with those titles that refs created *in this import*
  are removed (pages that existed before are never touched). Purging other legacy pages is a
  manual action in the app (`legacy_candidates` / `purge_pages`).
- Hubs (Synapse-only pages without blocks, see `architecture.md`) are never written by a
  re-import: the file is skipped with a warning.
- `.org` files are parsed (see below) and listed in `Report::org_files`.
- Timestamps: page `created_at` = file birth time (≤ mtime), `updated_at` = mtime; blocks inherit
  them. `origin_journal` = earliest journal referencing the page (aliases resolved), else the
  file's creation day. Journal pages keep core's midnight timestamps.

## Org files
- Headlines → nested blocks. TODO keywords, `[#A]` priorities and `SCHEDULED:` / `DEADLINE:`
  lines stay as text, as in Markdown graphs. Headline tags `:a:b:` become `#a #b`.
- `:PROPERTIES:` drawers → block or page properties (`:id:` is the block id, `:collapsed:` the
  flag). `#+title:`, `#+alias:`, `#+tags:` / `#+filetags:` and other `#+key:` lines before the
  first headline → page properties.
- `[[url][x]]` → `[x](url)`, `[[file:../assets/…]]` → image or link to the asset, `[[Page]]`
  stays, `[[Page][x]]` → `x ([[Page]])`, `[[id:…]]` and `file:*.org` → block / page references.
- `*bold*`, `/italic/`, `+strike+`, `=code=`, `~code~` → Markdown; `src` / `example` blocks →
  code fences, `quote` → `>`, table rules `+` → `|`. Lists are already Markdown.
- Anything else (other `#+BEGIN_` blocks, drawers, `_underline_`, internal links, footnotes) is
  kept verbatim.
- Graphs imported by an older version hold one raw block per top-level heading: a re-import
  replaces the ones left untouched and keeps the edited ones (next to the parsed blocks).

## Whiteboards and drawings
One page per file: whiteboards take their Logseq name (with ` (whiteboard)` added if a page
already has it), drawings are titled `draws/<file>.excalidraw`, which is how Logseq links them.
The first block is the original file as an attachment; then one block per text, page or block
reference and image, ordered top to bottom. **The canvas layout, shapes without text and
arrows are not reproduced.**

## Queries
Simple queries (`{{query (and [[Page]] (task TODO) …)}}`) are Synapse's query syntax and are
kept; journal dates in them are written as ISO dates. Filters Synapse does not have (anything
but `and`, `or`, `not`, `task`, `priority`, `between`, `property`, `type`, `sort-by` and `limit`)
add a warning. Advanced queries (Datalog, `#+BEGIN_QUERY`)
become `clojure` code blocks and are listed in `Report::unconverted_queries`.

## Re-import and native content
The importer records what it wrote in two local tables (`import_pages`: source file → page id,
`import_blocks`: block id → state hash). Re-imports use them so Synapse content is never lost:
- Pages are found by source file first, so a page renamed in Synapse is updated, not duplicated.
- Block ids: Logseq `id::` when present, otherwise UUIDv5 of (source file, parent id, content,
  duplicate index). Inserting or moving a block elsewhere in a file does not change other ids.
- Only blocks the importer wrote are ever overwritten or deleted, and only while unedited in
  Synapse. Edited blocks keep the Synapse version (warning if the file changed too); a removed
  block that was edited or has native children is kept (warning). Native blocks are never touched.
- First import into an existing page (e.g. today's journal) appends the imported blocks after the
  native ones; page properties are merged without overriding existing keys.
- A block deleted in Synapse stays deleted unless the file changed it.
- Each document is written in its own savepoint; a failure rolls the document back and becomes a
  warning. The whole write phase is one transaction.
- `ExistingPages::Skip` leaves any page that already has blocks alone.
- Setting `ImportOptions::cancel` abandons the import: it fails with `CANCELLED` and the
  transaction, assets included, is rolled back (files already copied to `blobs/` remain).

## Report / progress
`Progress { phase, done, total }` (phases: Scanning, Assets, Parsing, Pages, Blocks) and
`Report { pages, journals, blocks, assets, bytes, updated, unchanged, org_files, boards,
unconverted_queries, skipped_legacy, warnings }`.

The app takes a history snapshot right before importing (`docs/history.md`).

## Known limits
- Not imported: namespace parent stubs, advanced queries (kept as code), canvas layouts.
- Speed is bound by core's per-block savepoint inside the import transaction: 208k blocks
  (10k pages) ≈ 60 s; re-importing an unchanged graph ≈ 1.3 s.
