# App (Flutter) and FFI

## Layout
- `crates/synapse-ffi`: the only API the app sees. `src/api/` is scanned by
  `flutter_rust_bridge` (v2.13): `graph.rs` (opaque `SynapseGraph` handle, reads), `outline.rs`
  (block editing), `search.rs` (title/block scans), `search_service.rs` (the `synapse-search`
  index), `dto.rs`.
  Extension points for search/AI/history/CalDAV/sync are documented in `src/api/mod.rs`.
- `app/`: Flutter client. `lib/src/rust/` is generated; `rust_builder/` is the cargokit glue
  that builds `synapse-ffi` as part of `flutter build`/`run` (paths point at
  `../crates/synapse-ffi`).
- `app/lib/src/`: `backend/` (`GraphBackend` interface + FFI implementation), `state/`
  (app state, write queue, outline controller and algorithms), `editor/` (block row, editor,
  Markdown renderer, autocomplete), `views/` (journals, page, timeline, all pages, quick
  switcher, shell), `theme/`.

## Toolchain
- Flutter stable (3.47+) on `PATH`, Rust stable via rustup, `cargo install
  flutter_rust_bridge_codegen --version 2.13.0 --locked`.
- rustup's `~/.cargo/bin` must come **before** `/usr/bin` in `PATH`. Fedora's packaged `cargo`
  (rust 1.99) cannot reuse artifacts built by rustup's toolchain (1.97) and cargokit picks up
  whichever `cargo` is first: `export PATH="$HOME/.cargo/bin:$PATH"` (check with
  `cargo --version`), or remove the distro `cargo`/`rust` packages.
- Linux desktop: `clang cmake ninja-build gtk3-devel libsecret-devel` (Fedora) / `clang cmake
  ninja-build libgtk-3-dev libsecret-1-dev` (Debian/Ubuntu).
- Android: Android SDK + NDK (cargokit installs the Rust targets with rustup).
- Windows: Visual Studio 2022 with "Desktop development with C++", Rust MSVC toolchain.

## Build and run
```bash
cd app
flutter run -d linux            # debug, builds the Rust crate via cargokit
flutter build linux --release   # build/linux/x64/release/bundle/
flutter run -d <android-device> # or: flutter build apk --release
flutter build windows --release # on Windows
```
The graph lives in the platform app-support dir (`~/.local/share/dev.dasemu.synapse/graph`
on Linux). Override it with `SYNAPSE_GRAPH=/path/to/graph`.

## Icons
The logo is `logo.png` (repo root). App icons are cut from its emblem: Android
`android/app/src/main/res/mipmap-*/ic_launcher.png`, Windows `windows/runner/resources/app_icon.ico`,
Linux `linux/runner/resources/app_icon.png` (installed to the bundle's `data/` and set as the
window icon in `my_application.cc`).

## After changing the FFI API
```bash
cd app && flutter_rust_bridge_codegen generate
```
Commit the regenerated `crates/synapse-ffi/src/frb_generated.rs` and `app/lib/src/rust/`.
`frb_generated.rs` is excluded from rustfmt.

## Checks
- `cargo test -p synapse-ffi` (outline semantics against the real core).
- `cd app && dart analyze && flutter test` (editor key handling runs against an in-memory
  backend that reuses the Dart outline algorithms).
- `flutter analyze` crashes when the project path contains non-ASCII characters (its LSP
  channel miscounts bytes); `dart analyze` runs the same analysis.

## Editor
- Blocks render Markdown when idle and become raw-Markdown text fields when focused.
- Keys: Enter split (at start: new block above), Shift+Enter newline, Tab/Shift+Tab
  indent/outdent (direct outdenting), Backspace at start merges into the previous
  block, Delete at end pulls the next one in, ↑/↓/←/→ cross block edges, Alt+Shift+↑/↓ move
  among siblings, Ctrl+↑/↓ collapse/expand, Ctrl+Enter cycles TODO/DONE, Esc leaves editing.
- Block selection: Shift+↑/↓ on the first or last line of a block selects it, and again reaches
  further (a block always takes its subtree). ↑/↓ select the neighbour, Tab/Shift+Tab indent and
  outdent, Alt+Shift+↑/↓ move, Ctrl+C / Ctrl+X copy and cut as a Markdown list, Ctrl+V pastes
  after the selection, Delete/Backspace delete, Enter edits, Esc clears.
- Pasting keeps the formatting: the clipboard's HTML becomes Markdown (`editor/html_markdown.dart`,
  read through the runners' `synapse/clipboard` channel), and list items and paragraphs become
  blocks (`editor/paste.dart`). Ctrl+Shift+V pastes the plain text as it is. Inside a code fence
  the paste is inserted as text.
- `[[`, `((` auto-pair (skipped when typing outruns the app); typing `]]` or `))` goes over the
  closing brackets it added. `[[`, `#` and `((` open autocomplete (↑/↓, Enter/Tab, Esc).
- Fast typing: the platform inserts a key only after the app has declined it, and a new block gets
  the text input a frame after Enter. Keys that edit or move (Enter, Tab, Backspace, arrows,
  shortcuts) therefore wait until the text typed before them has arrived, and whatever follows is
  held in `OutlineController.heldKeys` and replayed in the block that ends up focused.
- `/` at the start of a word opens the command menu: `/link` (page link, then the page picker),
  `/ref`, `/url`, `/image`, `/bold`, `/italic`, `/strike`, `/highlight`, `/code`, `/codeblock`,
  `/h1`–`/h3`, `/todo`, `/quote`, `/query`, `/card`, `/cloze`, `/divider`, `/today`, `/tag`,
  `/template` (`SlashCommand` in `editor/completion.dart`).
- `{{query …}}` renders live results ([queries.md](queries.md)); `#card` and `{{cloze …}}`
  make flashcards ([review.md](review.md)).
- Rich text is Markdown: `**bold**`, `*italic*`, `~~strike~~`, `==highlight==`, `` `code` ``,
  `[label](url)`, `![img](url)`. A backslash escapes punctuation (`\*` shows a literal `*`,
  `\[[` is not a link); the backslash is hidden when the block is not being edited.
- Ctrl+B / I / E / L and Ctrl+Shift+S / H wrap the selection (or the caret) in bold, italic,
  code, page link, strike and highlight; pressing again unwraps.
- Drag a bullet onto a row: upper half = before, lower half = after, lower half to the right
  = first child.
- Edits apply locally at once and go to the core through one serial write queue (text saves
  are debounced 350 ms); after structural edits the outline is re-read and the core's
  structure wins if they ever disagree.
- App shortcuts (defaults, all rebindable in Settings): Ctrl+K quick switcher, Ctrl+Shift+F
  search, Ctrl+Shift+J journals, Ctrl+Shift+G graph, Ctrl+Shift+T timeline, Ctrl+\ sidebar,
  Ctrl+Shift+\ graph sidebar, Ctrl+, settings, Alt+←/→ back/forward, Ctrl+T new tab, Ctrl+W close tab,
  Ctrl+Tab / Ctrl+Shift+Tab next/previous tab, Ctrl+Shift+N [quick capture](capture.md),
  Ctrl+Z / Ctrl+Shift+Z undo/redo (Ctrl+Y too).
- Undo, templates and notes on image regions: [editing.md](editing.md).
- Quick switcher (Ctrl+K): page titles and aliases first, then "In notes": pages whose blocks
  contain the text (from two characters; one row per page with the first matching block as
  a highlighted snippet), then "Create page". The last row, "Search all for …", opens the search
  view. Results come from the full-text index; while it is unavailable or still being built,
  titles and blocks are scanned instead (`search_titles` / `search_blocks`). The `[[` and `((` autocompletes always
  scan. See [search.md](search.md).

## Tabs
- `AppState` holds a list of `AppTab`s; each has its own route and back/forward history, and
  `go`/`back`/`forward`/`canGoBack` act on the active one. The strip (`views/tab_strip.dart`)
  sits under the top bar: × on hover or on the active tab, middle-click closes, drag reorders,
  "+" opens a Journals tab; closing the last tab leaves one Journals tab. Below 760 px the strip
  is replaced by a tab-count button in the top bar that opens a bottom sheet.
- Ctrl/Cmd+click (or middle-click) on a page link or block ref in the editor, on sidebar
  entries, All pages rows and quick switcher results opens in a new tab
  (`AppState.navigate` / `openInNewTab`).
- Open tabs (route type and page id/title, graph mode) and the active index are saved under
  `tabs` in the settings JSON and restored on start; history is not persisted. Deleting a page
  (`AppState.pagesDeleted`) sends tabs showing it back (or to Journals) and drops it from recents.
- Deleting a page turns its links and tags elsewhere (also by alias) into plain text, so that
  editing those blocks does not create it again (`Graph::delete_page`). Code and `#card` are
  left alone. Undo restores both.

## Settings, themes and key bindings
- Top-bar gear icon, next to the theme toggle (Ctrl+,): theme cards and the shortcut list. Click a shortcut, press the new
  combination (Esc cancels); a combo already in use is refused and names its owner; each row
  and "Reset all" restore defaults.
- Themes (`appThemes` in `theme/theme.dart`): System (Paper light/dark by OS), Paper, Paper dark,
  Sweet (KDE-style indigo and magenta), Sweet light, Nord. A theme is a `SynapseColors` palette.
- Preferences live in `app-settings.json` inside the graph directory (`FileSettings`);
  `Keymap` (`state/keymap.dart`) stores only the overrides, encoded as `ctrl+shift+<keyId>`.

### Custom themes
Settings > Theme > "New theme" duplicates the selected theme (System uses Paper light or dark)
as a custom theme and opens the editor; the pencil and bin icons on a custom card edit or
delete it. Custom themes are stored in the settings JSON under `customThemes`
(`{id: custom-<millis>, label, brightness, colors: {token: '#rrggbbaa'}}`); missing tokens
fall back to Paper light/dark and corrupt entries are skipped. Deleting the selected theme
selects System. Edits apply live; Cancel restores the previous values (or discards a new theme).

The editor has a "Colors" tab (a swatch per token opening a built-in picker: hue, saturation,
lightness, alpha for `accent-soft` and `highlight`, hex field, presets) and a "CSS" tab to paste
or copy a theme (Apply parses it and lists bad lines):

```css
/* Synapse theme: My theme */
:root {
  color-scheme: dark;            /* optional: light | dark */
  --paper: #16181b;
  --accent: #63c2b8;
  --accent-soft: #63c2b822;      /* #rrggbbaa only when translucent */
}
```
Tokens: `paper surface ink muted faint line accent accent-soft ref done code-bg highlight`
(camelCase such as `--accentSoft` also works). Colours may be `#rgb`, `#rgba`, `#rrggbb`,
`#rrggbbaa`, `rgb()/rgba()` or `hsl()/hsla()`. Tokens not listed keep their current value;
comments, selectors and unknown properties are ignored (unknown `--vars` are reported).

## Modules
Settings > Modules lists installed modules (enable switch, Remove with an option to delete
their synced data), modules bundled in `assets/modules/` (Install) and "Install from file…"
(`file_selector`). Every install shows the module's permissions for consent. Enabled modules
add their views to the sidebar under Tags & types (`ModuleRoute`, saved with the tabs) and
render their `{{name args}}` macros inside blocks (`ModuleMacro` chips through
`RenderContext.macro`; unclaimed macros stay text). `ModulesController` (in `AppState`) sends
`tick` requests, `suspend` when a phone app is paused, and applies effects (clipboard with
delayed clearing, snack bars, opening a view). Format and API: `docs/modules.md`.

## Types and tags
Both are plain names with no page, shown as one row of pills under the title.
- **Type** (what a note is): at most one per page (persona, lugar, empresa, software, sueño,
  concepto, idea, ...). The filled pill (or the ghost "Add type") opens a single-select picker
  with the types in use (with count), seeded suggestions, a new name, or "Remove type". Stored
  in `Page.types`; a type also counts as a tag of the same name.
- **Tags** (topics): many per page, always sorted alphabetically. "+ tag" opens a picker where
  several can be added in a row; hovering a chip shows its ×. A chip opens the tag view: pages
  with that tag or type, "Rename" (also renames types, merging duplicates) and "Remove from all
  pages". An inline `#tema` in the text still links to a page of that name.
- **Hub as tag**: a note's direct hub also counts as a tag of the same name (not shown as a
  chip, not stored in the tags). It lists in that tag's view and graph node and merges with a
  same-name type or tag; "Rename" there never renames the hub itself.
- **Type emoji**: each type can have an emoji, stored in the graph (synced, in history). It is
  shown before the names of pages of that type: page title, All pages, quick switcher,
  recents, tabs, hub members, tag view (also its title when the tag is a type), linked
  references, related pages, the type pill and picker, and the tree view labels. Never in the
  network graph. `AppState.typeIcons` caches type → emoji (`loadTypeIcons`: at start, after
  edits and on every view reload, so synced or restored changes show; `iconsVersion` makes
  the tree view redraw its labels without a new layout); list DTOs carry `pageType` and
  `TypeIcon` (`widgets/type_icon.dart`) looks it up.
- **Tags & types view** (sidebar, under All pages; also a tab route): "Types" lists every type
  with its emoji, page count and seeded suggestions; the emoji button opens a picker (curated
  grid by category, a field to paste any single emoji, "Remove emoji"); "New type" creates a
  type with no pages; the `⋯` menu renames (keeps the emoji) or deletes (confirms how many
  pages lose it). "Tags" lists tags with their page count;
  only tags listed on some page appear (the ones a type or a hub implies are redundant here),
  and can be renamed or deleted. Tapping a name opens its tag view.
- In the graph every tag is a virtual node drawn as a hollow accent ring and linked to its
  pages with a separate edge kind (TAGGED); tapping one opens its tag view.
  A hub's implicit tag (or a tag named like a hub) has no ring of its own: the hub node
  stands for it. Likewise a type that is the default of exactly one hub is that hub's node.
- The mouse's back/forward side buttons move through the tab's history, like the arrows.

## Hubs, namespaces and cleanup
- **Hub** (folder icon): a page kind, not a note: no outline, a title, a short description
  and members (notes and sub-hubs). Membership is stored on the member (its parent hubs), so
  a page belongs to at most one hub (adding it to another hub moves it); cycles are rejected. **Namespace** (tree icon): `A/B/C`
  titles; `A/B` is the parent of `A/B/C` even when it does not exist yet.
- Hubs never appear in the sidebar's "RECENT" list (they are folders, not pages).
- Sidebar "HUBS" (always shown, "+" creates a hub): tree of root hubs, collapsed by default;
  unfolding a hub lists its sub-hubs, or, when it has none, its first five pages and an "N more…"
  row (the rest live on the hub screen), above "RECENT"; reloads after edits settle.
- Hub screen ends with the local graph panel (same as the page sidebar on notes).
- Every hub has a template (a special page, possibly empty): "Template" on the hub screen opens
  it for editing, and pages created from "Add" start as a copy of it. Templates are reached only
  from their hub: they are not in recents, All pages, search, `[[` completion or linked
  references, and have no type, tags or hub actions (their hub is fixed).
- Hub screen: editable title and description (saved on blur), members listed sub-hubs first
  then by title, "Add" (new page, new sub-hub or an existing page), × on hover or long-press
  to remove, `⋯` ▸ "Convert to note" (description and members become blocks and links).
- Hubs have no type or tags. They can have a **default type**: setting it gives that type to all
  the hub's notes (replacing theirs), and every note later put in the hub takes it. Sub-hubs have
  their own setting; clearing it leaves the notes as they are.
- Notes: namespace breadcrumb, "In: ..." chips with a × to leave a hub, and a `⋯` menu
  with "Convert to hub…" (dialog: shortened title, description, member checklist, optional
  note that keeps the original outline; title clashes are shown inline) and "Add to hub…".
- Every page's `⋯` menu (notes and hubs) ends with "Delete page…": the same confirmation as
  All pages; tabs showing it step back (or fall back to Journals) and recents drop it.
- All pages ▸ "Clean up": dialog listing empty pages (no text in any block, not a hub, no
  type, tags or description; journals too, except today's; all preselected) and legacy Logseq pages (`contents`,
  `hls__...`, pages with `type:: system`, ...) with checkboxes and "Select all/none";
  "Delete (n)" removes only the checked ones and their blocks.

## Page sidebar and All pages
- The sidebar icon next to a note's `⋯` menu toggles a right sidebar (collapsed by default,
  state in `AppState.pageSidebar`) with the local graph (neighbourhood at depth 1–3) and the
  related pages; on narrow windows they appear below the content.
- All pages lists notes only (hubs are folders, not pages) and can be sorted by edited,
  created or title, ascending or descending.
- "New page" asks for a title (empty or duplicate titles are refused inline, with "Open it"
  for an existing page). Each row has a `⋯` menu (also on right-click or long-press) with
  "Open in new tab" and "Delete…"; "Select" switches to checkboxes with a bulk "Delete (N)".
  Deletion always asks for confirmation and runs `deletePage` per page.

## Graph view
One view (sidebar "Graph", Ctrl+Shift+G) with a mode selector:
- **Network**: force-directed graph of pages (journals shown by default). Edges: links, tags,
  property refs, block refs/embeds (aggregated per page) and dashed mentions (unlinked
  references: a page title appearing as whole words in another page's text). Node size by
  degree + backlinks, colour by hub (default when the graph has hubs), cluster (default
  otherwise) or primary tag. By hub, a root hub and everything under it share a colour and each
  sub-hub takes a slight shade of it; the local graph panels colour the same way. Hubs (a page kind: folders of
  notes) are drawn larger with a ring in every mode including Synapses (one batched draw per
  size), connected to their members by thin solid "contains" edges (CONTAINS, structural, on by
  default), both marked in the legend. Filters: title, tag, created date
  range, min links, orphans, journals, mentions. Drag nodes, hover highlights neighbours,
  wheel/pinch zoom, tap opens the page. The filters (all but the search box), the colouring and
  the cluster grouping are saved (`graph.view` preference) until changed back.
- **Synapses**: `related()` spreading activation from a focus page; brightness/size =
  activation, edge thickness = Hebbian synapse weight, a pulse travels outward by hops.
- **Clusters**: soft hulls grouped by "Hubs" (home hub, default when the graph has hubs; hull
  labelled with the hub title once it is wide enough on screen; layout-only springs pull
  members to their hub), by "Tags" (each page goes to its most widely used tag, ties
  alphabetical; hull labelled with the tag name; springs pull pages to the best connected page
  of the tag; journals and untagged pages stay out) or by "Communities" (Louvain: groups found
  automatically from link density, no names). Colours follow group size; by hubs they follow
  the hub families, as in the network.
- **Tree**: every page appears exactly once. Hubs first (root hubs, then members
  recursively, cycle-safe, folder glyph; membership = CONTAINS edges; a page is in one hub),
  then namespaces (`a/b/c` titles, straight off the centre) for pages in no hub, then the
  remaining notes (orphans included) off the centre. Journals and tags are not in the tree.
  Nothing is capped. Laid out by the same `ForceLayout` as the network (stiff parent/child
  edges, seeded from a radial layout whose rings widen with the nodes on them, no reheat).
  The centre carries the store name; every arm and sub-branch has its own colour (arms
  evenly spread over the hue circle, children split their parent's sector). Trees of up to
  1,500 items open whole; larger ones open breadth-first up to ~400 (small branches always
  open) and the rest start collapsed (ring + `+N` badge). Click a branch to expand/collapse
  it, a page (or any name) to open it; hover highlights the path to the centre; drag nodes,
  wheel/pinch to zoom. Bottom bar: shown/total count, expand all, collapse all, fit.
- **Timeline**: the journal timeline.

Data and layout live in Rust: `SynapseGraph::graph_data()` returns the whole page-level
graph as parallel arrays (cached until the op seq or the synapse table changes);
`ForceLayout` (Barnes-Hut, O(n log n)) is stepped from Dart in small batches on a Rust
worker thread. The painter batches draws (one call per edge kind and node colour/size),
culls to the viewport and limits labels with an occupancy grid.

```bash
# Stats and timings for a graph (release build)
cargo run --release -p synapse-ffi --example graph_stats -- /path/to/graph
# Real-app smoke test of every graph mode with frame timings (opens a window; use a copy
# of the graph, opening it may write today's journal). Profile mode for real numbers:
cd app && flutter drive --profile -d linux --driver=test_driver/integration_test.dart \
  --target=integration_test/graph_smoke_test.dart \
  --dart-define=GRAPH=/path/to/copy [--dart-define=SHOTS=/dir/for/pngs]
# Frame timings and RSS of common interactions (journals, pages, typing, tabs, Ctrl+K,
# tree, network); results land in build/integration_response_data.json:
cd app && flutter drive --profile -d linux --driver=test_driver/integration_test.dart \
  --target=integration_test/perf_test.dart --dart-define=GRAPH=/path/to/copy
```
Debug builds compile the Rust core optimised (`[profile.dev]` in the root `Cargo.toml`):
unoptimised, the graph build took ~400 ms instead of ~50 ms, which made `flutter run` feel
slow. Judge UI speed in profile mode; debug Dart is several times slower by design. On a
240-page graph (profile), every interaction stays under 16 ms per frame except the first
hub opened (~75 ms, once), with RSS steady around 230–260 MB.
Measured (profile, Linux, Impeller GL): 5 000 pages / 19 000 links settle in ~7 s and pan at
build p50 6 ms / raster p50 4 ms per frame; a 360-page graph settles in ~1 s at ~2 ms/frame.
Edges are drawn as one triangle mesh (`drawVertices`): stroking 10k+ lines made Impeller
tessellate every frame (raster ~40 ms).

## Optional features
History, sync, search, AI, calendars, import and review each have the same four pieces, so
they can be built and tested apart from the rest:
- `backend/<feature>_backend.dart`: interface plus FFI implementation, exposed through
  `GraphServices` (null hides the UI). The Rust side is an opaque handle in
  `synapse-ffi/src/api/<feature>.rs` built from `SynapseGraph::shared()`.
- `state/<feature>_controller.dart`: an `AppService` with `start` / `onHide` / `onResume`.
- `views/<feature>_settings.dart`: its section of the settings view.
- `test/support/<feature>_fake.dart`: the fake used by widget tests.

Preferences go through `AppState.pref` / `setPref` (`<feature>.<name>` keys, plain JSON in
`app-settings.json`). Tokens, passwords and keys go through `AppState.secrets` only.
