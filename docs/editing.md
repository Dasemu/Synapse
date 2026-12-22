# Undo, templates and image annotations

## Undo and redo
Ctrl+Z undoes, Ctrl+Shift+Z or Ctrl+Y redoes. On phones: the "Undo" / "Redo" buttons at the
bottom of the sidebar, or the page's `⋯` menu.

- Undoing **appends new ops** that restore the previous state; the log is never rewritten, so an
  undo syncs like any other edit (`synapse-core/src/undo.rs`).
- One user action is one step, however many blocks or pages it touches: an indent, a merge, a
  split, a template, deleting several pages. Typing in one block joins into one step until
  there is a pause of 2 seconds. Folding a block is not a step.
- Only edits made in this app since it opened the graph can be undone: the last 200 steps, in
  memory. **It does not survive a restart**: older steps would mostly clash with what other
  devices did meanwhile, and the history snapshots cover that case (`history.md`).
- Never undone: ops from other devices, imports, history restores, what a CalDAV sync or
  the event editor writes, journal creation, module data (flashcard answers and dismissed
  suggestions included) and attachments. Accepted AI proposals are ordinary steps. If something in the step was changed elsewhere since, nothing is
  written, the step is dropped and the app says so.
- Inside a block, Ctrl+Z is the app's undo (unsaved text is saved first). Other text fields
  (titles, filters, dialogs) keep their own undo.

For developers:
- `Graph::enable_undo(max)` turns recording on (only `SynapseGraph::open` does). The outermost
  transaction is one step.
- **Bulk or background writers that share the app's `Graph` must run inside
  `graph.without_undo(|g| ...)`**; otherwise Ctrl+Z would revert their work. `apply_remote`
  and the CalDAV client's `GraphAccess` already do. A separate `Graph` handle (server, MCP over stdio) records nothing.
- In the app, every `WriteQueue` task is one step (`undo_group_begin` / `undo_group_end` around
  it): put several backend calls in one task to undo them together.

## Templates
- **A page**: `⋯` ▸ "Use as template" (page property `template`).
- **A block**: write `template:: Name` in it. The blocks under it are the template, plus the
  block itself if it holds other text.
- **A hub's template** (see `app.md`) can be inserted too.

`/template` in a block opens the picker and inserts a copy with new ids, in place of the block
when it is empty and after it otherwise. Variables, replaced on insertion: `{{date}}`
(`YYYY-MM-DD`), `{{time}}` (24-hour), `{{title}}` (the page's), `{{yesterday}}`, `{{tomorrow}}`.
`[[{{date}}]]` links to the day's journal.

**Journal template** (Settings ▸ Templates): today's journal starts from it when this device
opens it and it is empty. Past and future days are never filled, and neither is a journal that
was filled before and then emptied. Two devices that open the same day offline produce the
same block ids with the same old timestamp, so after syncing there is one copy, not two, and
any edit or deletion made on either wins over the template's text. If the template itself
differed between the two devices, the blocks of both versions are kept.

## Image annotations
Tap an image to open it, then the rectangle button, drag over a region and write a note. Tap a
region to read, edit or delete its note; tap the note in the outline to open the image on its
region. The pencil edits the block with the image.

An annotation is an ordinary block, child of the block that shows the image. Its text is the
note, and two properties hold the rest:
- `annotation`: `x y width height`, fractions of the image size from the top left.
- `annotation-image`: the image's address as written in the parent block.

So it syncs, is searched and is undone like any block. If the block is changed to
show another image, its notes keep pointing at the old one. If the image is not on this device, the note is edited as text.
PDF annotation is not implemented: it needs a PDF renderer.
