# History (`synapse-history`)

Automatic git-like backup of a graph. A bare git repository at `<graph>/history/` holds a
deterministic Markdown export; every snapshot is a commit. Plain `git`
works on it (`git --git-dir=<graph>/history log`, `clone`, ...).

## Export format
- `pages/<title>.md`: title encoded (`/` → `___`, `% < > : " \ | ? *` and control
  chars percent-encoded). `journals/YYYY_MM_DD.md` for journals.
- File = page properties (`key:: value`, aliases as `alias:: a, b`), then one `- ` bullet per
  block, nested with tabs; extra content lines and block properties are indented under the
  bullet. Blocks targeted by `((uuid))` get an `id::` property. `collapsed:: true` is kept.
- Property values: raw text, or JSON when the value is not a plain string (so numbers/bools
  survive a restore). Keys are sorted, so output is byte-stable.
- Hubs: `synapse-kind:: hub` and `synapse-description::` page properties (hubs have no
  bullets). A page's tags (names, no pages) are listed in `synapse-tags:: ["a","b"]` and its single type in `synapse-type:: persona` (both restored with the page; the old list form `synapse-types::` is still read, first entry wins). Exports of older versions may carry `synapse-kind:: tag` on a former tag page; it is ignored and the page restores as a note. A page in hubs lists their titles in `synapse-hubs:: ["A","B"]`, so renaming a hub
  re-exports its members. Restore sets kinds first, then memberships (missing hubs or
  memberships that would now form a cycle are skipped).
- `types.json`: live type definitions (`[{name, icon}]`, sorted by name key; left out when
  there are none). `restore_graph` defines each listed type with its icon; types defined
  since keep existing but lose their icon (a tombstone would also hide a seeded suggestion).
  A change alone commits as "types updated".
- `assets.json`: manifest `hash → name/size/mime`, sorted. Asset bytes are **not** committed
  (the blob store is already content-addressed) unless `HistoryOptions::include_blobs`, which
  adds `blobs/<hash>`.

## Snapshots
`History::snapshot(&graph, now_ms)` is incremental: it reads `ops_since(last_seq)` plus a scan
of pages whose `updated_at` moved (block deletes/moves do not log their page), rewrites only
those files and removes files of deleted/renamed pages. State (`last_seq`, referenced block
ids) lives in `history/synapse-history.json`; if it is missing or ahead of the graph a full
export is done (unchanged files still hash to the same blobs, so the commit stays small).
Commit messages look like `3 pages edited, 1 created: A, B, C` and end with `Synapse-Seq: n`.

`maybe_snapshot(&graph, now_ms)` is for the app's periodic timer, driven by `SnapshotPolicy`:
`min_interval` (floor between snapshots), `max_interval` (ceiling when changes are pending),
`on_idle` (snapshot after the graph has been quiet that long).

## Queries and restore
`snapshots(limit)`, `page_history(title)` (snapshots that changed the page), `page_at`, `file`,
`diff_page(title, from, to)` (unified diff). Revisions are commit ids, abbreviations or `HEAD`.

`restore_page` / `restore_graph` re-import the Markdown through the `Graph` API and so append
new ops; git history is never rewritten. They take a safety snapshot first. Blocks keep their
ids (`id::`, or matched by identical content) so references survive; pages absent from the
snapshot are deleted (journals are emptied).

## Push
`History::push(url, branch, Some(&PushAuth{..}), force)` pushes to any `http(s)` Git remote
with a pure-Rust smart-HTTP implementation (gix cannot push yet). Credentials are used for the
request only and never stored. SSH remotes are not supported.

## In the app
Snapshots are on by default. `HistoryController` (`app/lib/src/state/history_controller.dart`)
calls `maybe_snapshot` every 30 s, takes a snapshot when the app is hidden, and announces the
first failure (the last error stays visible in settings until a snapshot works).

- Settings, History: on/off, intervals, last snapshot, "Snapshot now", the list of snapshots,
  restoring the whole graph, and an optional push ("Push now") to an `http(s)` remote. Attached
  files are not part of snapshots, so they are not pushed either.
- Page menu, Page history: the snapshots that changed the page, what each changed (unified
  diff) and restoring the page to it.
- Preferences: `history.enabled`, `history.minMinutes` (5), `history.maxMinutes` (60),
  `history.idleMinutes` (2), `history.remoteUrl`, `history.remoteBranch` (`main`),
  `history.remoteUser`. The push token is in the OS keystore (`history.pushToken`); a URL with
  credentials in it is refused.

### Locking
`HistoryService` (`synapse-ffi`) exports through its own SQLite connection in one read
transaction, so a snapshot never holds the graph lock. Restores write and do hold it. On a
generated graph of 5,000 pages and 100,000 blocks (dev profile, shared 4-core machine):

| Operation | Duration | Slowest concurrent edit |
|---|---|---|
| First snapshot | 4-8 s | 7 ms |
| Incremental snapshot (one edit) | 0.1 s | < 1 ms |
| Page history (3 snapshots) | 4 ms | < 1 ms |
| Restore one page | 0.2 s | 0.1 s |
| Restore the graph | 16-24 s | the whole restore (the app blocks input) |

`cargo test --workspace --test history -- --ignored --nocapture` reproduces it.

## Why gix
gix is pure Rust: no C toolchain or OpenSSL/libssh needed for Android and Windows builds.
Fallback if gix ever blocks us: libgit2 via `git2` with vendored libgit2.

## Known limits
- Restoring the whole graph holds the graph lock until it finishes (see "Locking").
- Page history follows the title: a renamed page starts a new history (older versions are
  still in the graph snapshots).
- Push is manual and fast-forward only: a remote with other commits (a second device, or a
  recreated history) is refused. Use one repository or branch per device.
- Block content lines that look like `key:: value` at the end of a block read back as block
  properties on restore.
- Alias changes trigger a full re-export (the previous owner of an alias is not logged).
