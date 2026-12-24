# Sync protocol (v2)

Replication of a graph between devices through a self-hosted server. The unit of sync is the
**op log** of `synapse-core` (`Graph::ops_since` / `Graph::apply_remote`): each op carries a
hybrid logical clock (HLC) `{millis}-{counter}-{actor}`; replicas merge with last-writer-wins
per entity plus tombstones, so pushes and pulls are idempotent and order-insensitive.

Crates: `synapse-sync` (wire types in `protocol`, HTTP transport `Remote`, replicating
`SyncClient`) and `synapse-server` (axum). Clients send `X-Synapse-Protocol: 2`; `PUT
/v1/graphs/{id}` returns the server's `protocol` and the client refuses a mismatch.

## Auth
Every `/v1` request needs `Authorization: Bearer <token>`. A token may be limited to some graphs
and to reading (`docs/server.md`): `403` when it lacks the right, `401` when unknown. `/healthz` is public. TLS is
terminated by a reverse proxy (see `docs/server.md`); the client uses rustls (no OpenSSL).

## Endpoints (`/v1/graphs/{id}`)
`{id}` is `[A-Za-z0-9_-]{1,64}` (a directory name on the server).

| Method | Path | Purpose |
|---|---|---|
| PUT | `/` | Create the graph if missing (idempotent). Returns `Info {protocol, server_id, last_seq, read_only}`. A read-only token gets an existing graph but never creates one |
| GET | `/` | Same, 404 if the graph does not exist |
| POST | `/ops` | Push `{ops:[{hlc, op}]}` (≤ 5000). Returns `{applied, last_seq, rejected, chain}` |
| GET | `/ops?since=&limit=&exclude_actor=` | Pull ops with `seq > since` (limit ≤ 2000). Returns `{server_id, ops:[{seq,hlc,op}], next_cursor, last_seq, has_more, since_chain, chain}` ("Restored backups") |
| GET | `/events` | Server-Sent Events: `event: seq`, `data: {"last_seq":N}` on connect and after every change |
| HEAD | `/blobs/{hash}` | 200 if stored. Else 404 with `Upload-Offset` = bytes of a partial upload. With `Upload-Length` it also checks the storage limits (`413`, `507`). Restarts the age of the blob for the garbage collector |
| GET | `/blobs/{hash}` | Streams the blob; supports `Range: bytes=N-[M]` (206) |
| PUT | `/blobs/{hash}` | Streamed upload, see below |

`{hash}` is the blake3 hex digest (64 lowercase hex chars) of the content.

### Read API (thin / online-mode clients, no replica needed)
`GET /pages?journals=&limit=&offset=`, `/pages/by-title?title=` (title or alias,
case-insensitive), `/pages/{uuid}` (page + aliases + block tree), `/pages/{uuid}/backlinks`,
`/journals/{YYYY-MM-DD}` (404 if the day has no journal; reads never create pages),
`/journals?from=&to=`. In Rust: `synapse_sync::Remote`.

## Push / pull and cursors
The client persists, in table `sync_state` of the local graph database: `pushed_seq` (highest
local seq already handled), `pull_cursor` (highest server seq already pulled), plus
`remote_key` (`url|graph_id`) and `server_id`. If either differs from the current remote, or
the server went back to a backup ("Restored backups"), the client starts from zero.

A cycle (`SyncClient::sync_once`): 1) `PUT` graph; 2) push batches of local ops after
`pushed_seq`, uploading the blobs of `PutAsset` ops *first*; 3) pull batches after
`pull_cursor` and `apply_remote` each; 4) download blobs of assets that lack one (policy
`Eager`, or `OnDemand` via `ensure_blob`). Cursors are saved after each batch; a crash re-does
at most one batch.

### Avoiding echo
`apply_remote` re-logs applied ops locally (so they propagate to further replicas), which would
make them look like local edits. They are told apart by the HLC **actor**: local ops carry the
graph's own actor, applied ops keep the originating actor. The client pushes only ops whose
actor is its own (and, after starting from zero, those logged before: `seed_until`), and the pull sends `exclude_actor=<own actor>` (and the client also skips them
when applying). The server's op log contains every actor's ops, so any other device receives
them through its pull.

## Blobs
Never fully in memory on either side. Upload is resumable:
1. `HEAD /blobs/{hash}` → 200 (done) or 404 + `Upload-Offset: N`.
2. `PUT` with `Upload-Length: <total>` (required) and `Upload-Offset: N` (omit/0 to start).
   The body (rest of the file) is appended to `<graph>/uploads/<hash>.part`.
   - offset ≠ stored length → `409` + the real `Upload-Offset`;
   - body ended before `Upload-Length` → `202` + `Upload-Offset` (partial kept, resume later);
   - complete → the content is hashed; match → moved into the blob store (`201`), mismatch →
     `422` and the partial file is dropped;
   - larger than the server accepts → `413`; over the graph's quota, or disk full → `507`.
Download resumes from a partial `blobs/tmp/sync-<hash>.part` with `Range`, verifies the hash
and renames atomically. A `PutAsset` op is only pushed after its blob is on the server.

## Realtime
After each change the server publishes the new `last_seq`; connected clients (SSE) trigger a
pull immediately. The stream is only a hint: the client also polls local pending ops
(`poll_interval`, default 5 s) and does a full cycle every `full_sync_interval` (default 120 s).

## Client state and the background loop
`SyncClient::state()` / `subscribe()` give `SyncState {status: idle|syncing|offline|error,
message, pending_ops, last_sync_ms, last_pushed, last_pulled}`. `start()` spawns the loop:
sync on SSE hint, when ops are pending or when due; on failure exponential backoff (1 s → 5 min,
with jitter); "offline" (connect/timeout errors) never loses edits, they stay pending. Call
`trigger()` after local edits to sync without waiting for the poll.

### Graph handle (FFI integration)
`SyncClient::new(graph: Arc<Mutex<Graph>>, cfg)` — the expected handle type is
`Arc<Mutex<synapse_core::Graph>>` (std `Mutex`). `synapse-ffi` holds its graph as that same
`Arc` (`SynapseGraph::shared()` returns it) so UI edits and sync share one HLC clock and one
connection. The client locks it only for short database
steps (never across network calls) and runs them on `spawn_blocking`; it needs a tokio
runtime (`start()` spawns onto the current one). After local edits call `trigger()`.

### Robustness
- **Invalid ops**: the server validates every pushed op (`protocol::validate_op`: well-formed
  HLC, `PutAsset.hash` = 64 lowercase hex) and rejects ops whose HLC is more than
  `SYNAPSE_MAX_CLOCK_SKEW_MINUTES` (default 10) ahead of the server clock. Rejected ops are
  not stored; they are listed in `PushResponse.rejected` (`{index, reason}`) and the rest of the
  batch is still applied. Ops that fail to apply with a non-transient error (`Invalid`, `Json`,
  `Conflict`, `NotFound`) are rejected the same way; storage errors fail the request (retry).
- **Quarantine (client)**: a pulled op that can never apply is logged, stored in table
  `sync_quarantine` (`server_seq, hlc, payload, reason`) and skipped, so the cursor advances.
  `SyncState.quarantined_ops` counts these plus ops the server rejected (per session).
- **Missing local blob**: the asset's `PutAsset` op is not pushed (warning,
  `SyncState.skipped_assets`) and later ops still flow.
- **Refused blob** (`413`, `507`): its `PutAsset` op is set aside in table
  `sync_refused_assets`, later ops still flow, and both are offered again every 15 minutes and
  after a restart. `SyncState.refused_assets` counts them and `message` says why.
- **Read-only token** (`Info.read_only`): the client only pulls. Local ops stay pending and are
  pushed if the token is later allowed to write. `SyncState.read_only` tells the UI.
- **Failed blob downloads** (e.g. 404): logged, counted in `SyncState.failed_blobs`, retried
  next cycle; other blobs and the op sync are unaffected. Connectivity/auth errors still abort
  the cycle.
- **Uploads** only complete when the server reports the blob stored (`HEAD` 200); `202`/`409`
  responses make the client resume until done.

## Restored backups
A server that goes back to a backup lost ops that the devices believe it has, and other devices may
fill the same seqs with different ones. The clients notice, in plaintext and in encrypted graphs:
- Each answer of `/ops` has a **chain** value: a hash over all the ops of the log up to a seq
  (`protocol::chain`, from the HLCs and, if encrypted, the digests of the data). Two logs with the
  same value at a seq are equal up to there.
- The client keeps the value at its pull cursor and after its last push (`pull_mark` and
  `push_mark` in `sync_state`) and compares them in every cycle, and in every page it pulls.
- If one is different, it **starts from zero**: it pulls everything and uploads its whole log, with
  the ops of other devices it knows and the files the server lacks. The server ignores what it
  already has and both sides merge with last-writer-wins, so nothing is duplicated, no old version
  wins and deletions stay (`apply_remote` ignores what its log already has or has superseded). An
  edit is only lost if no device that has it syncs again.
- In encrypted graphs the client also works out the chain from the ops it gets, and stops if it does
  not match: the data on the server is damaged. This is not a proof against a server that lies.

Compatibility: the fields are additions to protocol v2, and the database of plaintext graphs does not
change (the server keeps the chain in memory).
- **Clients up to v1.1** ignore them and still do not notice a restored backup.
- **Servers up to v1.1** do not send them. The client then compares only the HLC of the op at each
  mark. That misses one case: after the restore, that same op was sent again and got the same seq as
  before, but behind different ops. Updating the server closes it for later restores.
  They can also bring back an alias or a block of a deleted page when a device sends its whole log.
  Devices that knew of the deletion ignore it; new ones see it. Update the server before the devices.
- **Cursors from v1.1** may hide a hole from an earlier restore. The first sync after updating a
  device starts from zero, once: with a big graph it takes longer.

## Encrypted graphs
Opt-in, chosen when the graph is created on the server and fixed for good: an encrypted graph
is another kind of graph, with its own endpoints. The client encrypts everything before sending
it; the server stores bytes it cannot read. Code: `synapse-sync/src/encryption.rs` (format),
`setup.rs` (create, join, change passphrase), `synapse-server/src/sealed.rs`.

### Keys
- A random 256-bit **data key** per graph. Subkeys for ops, op nonces, blobs and blob ids come
  from it with `blake3::derive_key`.
- The server stores a **keyset**: the data key wrapped (XChaCha20-Poly1305) with a key derived
  from the passphrase (Argon2id, 64 MiB, 3 iterations, random salt), plus the data key's
  fingerprint (`key_id`). Clients refuse parameters outside 19-128 MiB, 2-10 iterations and 1-4
  lanes, so a server cannot make them exhaust memory.
- The passphrase has at least 12 characters; spaces around it are ignored, and it is
  normalised to Unicode NFC (an "ñ" may be typed as one character or two). Whoever has the
  server's data can try to guess it offline, at the cost of one Argon2id per attempt: several
  random words are a good choice.
- The **recovery key** is the data key itself with a checksum (9 groups of 8 hex digits). It
  works wherever the passphrase does and cannot be cancelled.
- Devices keep the data key in the OS keystore, never the passphrase. Neither ever goes to the
  server, the logs or the preferences.
- Changing the passphrase wraps the same data key again: nothing is uploaded and unlocked
  devices go on. It does **not** lock out someone who had the old passphrase and a copy of the
  old keyset, nor a lost device: for that, move to a new encrypted graph (new graph ID).

### What is encrypted
- **Ops**: the whole op, its kind included, as JSON padded to a multiple of 256 bytes. The
  associated data is (format version, "op", graph ID, HLC): an op moved to another graph or HLC
  does not open. The nonce is a keyed hash of the associated data and the content, so the same
  op always gives the same bytes and the server drops repeated pushes (`UNIQUE(hlc, digest)`).
- **Blobs**: a header with the length, the content and padding (Padmé: up to 12 % more, at least
  1 KiB), in chunks of 64 KiB, each sealed with its number and a last-chunk flag, with a key per
  content. The name on the server is a keyed hash of the blake3, never the blake3. Encrypting is
  repeatable, so uploads resume; `Upload-Digest` carries the blake3 of the *encrypted* file for
  the server to check. After decrypting, the client checks the real blake3.
- The graph ID is part of the encryption: a graph directory cannot be renamed on the server.

### What the server still sees
- The graph ID (do not put anything private in it), IP addresses, tokens and connection times.
- For each op: its HLC, that is, the device id and the **exact time of the edit** (to the
  millisecond, also for offline edits), its order, and its size in steps of 256 bytes. So: how
  many devices there are, when each one is used, how much is written.
- The number of attachments, their approximate size, when they are uploaded and downloaded, and
  whether the same file is uploaded again to the same graph.
- When the passphrase changes, and the Argon2id parameters.

It does not see titles, text, aliases, types, module data, file names, hashes of files, page or
block ids, nor which kind of change an op is (though the op sent right after an upload is likely
the one that registers the file).

### What a hostile server can and cannot do
It **cannot** read or alter content, make up ops, move them between graphs or HLCs, or swap
files: such data fails to open, is not applied, and the app shows it. Only a digest of the latest 200
is kept (`sync_quarantine`, reason `not authentic`), and a download stops when it is larger than
the file should be, so junk does not fill the disk of the devices. It cannot turn encryption off (next section).

It **can**:
- withhold ops or files, from everybody or from some devices, or say it stored what it did not;
- go back to an older state and show it to a new device, which cannot notice. Devices that already
  synced notice an honest server that went back (see "Restored backups"), not one that lies about
  its log;
- repeat or reorder ops, which changes nothing (last writer wins by the HLC, which is
  authenticated);
- offer an old keyset, so that an old passphrase works again for whoever knows it;
- delete everything, and keep every version of every note ever pushed: deleting a note does not
  remove its earlier encrypted versions;
- serve a fake plaintext graph to a **new** device whose user forgets to turn encryption on.

Anyone with a read-write token but without the key can add junk (ignored) or replace the
keyset, which stops new devices from joining until an unlocked device sets the passphrase
again. Every device with the key is trusted: there are no per-author signatures.

### No way back to plaintext
A client with a key uses the encrypted endpoints only. If the server says that the graph is
plaintext, missing or has another key, it stops with an error and neither sends nor accepts
anything; it never creates the graph by itself. Without the key in the keystore the app does not
connect at all.

The local graph itself remembers that it only syncs encrypted (`encrypted_only` in `sync_state`,
with the ID of the encrypted graph; `encrypted:<graph ID>` has the ID of its key). It is written once
the key is safe in the keystore and before anything is sent to the new graph. From then on every unencrypted sync is refused, with any graph
ID and any server, so that new notes do not end up in the old graph because of preferences that
were lost or overwritten. A second instance of the app may be syncing the old graph in the
meantime: the client checks the mark in every cycle and before each upload, after reading what it
is about to send, so nothing written after the move goes out unencrypted. The app also uses the
mark to repair its preferences when it starts.

The mark only moves to another encrypted graph or key when the user creates or joins it
(`connect_encrypted` with `setup`), never by syncing. After such a move, for example because the old
key leaked, an instance that still has the old key stops in the same way, before sending anything,
and says so; one that starts with old settings is refused.

The keystore also remembers the encrypted graph (`sync.encrypted`), because a copy of the notes from
before the move has no mark: with that entry the app does not sync unencrypted until the user
confirms it. This does not help if the keystore is lost too, or on another computer: there, a copy
from before the move with its old settings and token syncs unencrypted, as it did then.

Only turning encryption off in the settings and confirming it (`connect` with
`allow_unencrypted`) lifts the mark and removes the keystore entry. The ID of the encrypted graph can never be synced
unencrypted from that device (`encrypted:<graph ID>`).

In the other direction, the plain endpoints of an encrypted graph answer `409` (older clients
stop there, before sending any note), and so do the read API and MCP.

### Situations
| Situation | What happens |
|---|---|
| Wrong passphrase | "wrong passphrase"; nothing changes |
| Second device | Joins with the graph ID and the passphrase, or the recovery key |
| Two devices create the same graph at once | The first one wins. With the same passphrase the other joins it; with a different one it is told that the graph is already encrypted |
| Lost passphrase, some device still syncs | Set a new one there (Change passphrase does not ask for the old one) |
| Lost passphrase, no device left | Only the recovery key opens the data. Without it, it is lost |
| The server lost the graph | The client stops. "Change passphrase" creates it again with the same key and everything known to that device is uploaded |
| The keystore was reset | Join again with the passphrase |
| Two passphrase changes at once | The second is refused and can try again |

### Moving a synced plaintext graph
The server never converts a graph. The app proposes a new graph ID, creates it encrypted and
uploads the full op log of the device, with the ops of other devices it knows (also when a
restart from zero is needed later); the server drops the ones it already has. Then:
1. let the first device finish, having synced the old graph just before;
2. join the encrypted graph from every other device. Until then they keep writing to the old
   one; what they had not sent goes up to the new one when they join;
3. delete the old graph **and its backups** on the server: `docs/server.md`, "Deleting a graph".
   What was stored in plaintext was readable until then: change any secret that matters.

A token limited to some graphs needs the new ID added.

### Endpoints (`/v1/graphs/{id}`)
| Method | Path | Purpose |
|---|---|---|
| PUT | `/encrypted` | `{keyset}`: create if missing. Returns `{server_id, last_seq, read_only, keyset, keyset_revision}`, with the stored keyset if it existed |
| GET | `/encrypted` | Same, `404` if missing, `409` if the graph is plaintext |
| PUT | `/encrypted/keyset` | `{revision, keyset}`: new passphrase. `409` if the revision is not the current one, `400` for another data key |
| POST | `/encrypted/ops` | `{ops:[{hlc, data}]}`, `data` in base64. Same limits and answer as `/ops` |
| GET | `/encrypted/ops` | Like `/ops`, with `{seq, hlc, data}`, and `skipped:[{seq, hlc, digest}]` for the excluded ones |

`/events` and `/blobs/{id}` are shared; a `PUT` of a blob needs `Upload-Digest`. The protocol
version is still 2: servers without these endpoints answer `404` and the client says so. An op
kind the client does not know stops the pull with "update this one" instead of being skipped.

### Not covered
- **The device**: the local database, files, history and search index are not encrypted by this.
- **What leaves the device by other ways**: history snapshots pushed to a Git remote
  (`docs/history.md`) are plain Markdown, tasks and events go to the CalDAV server as they are, and
  AI providers get the text sent to them.
- The server cannot compact the log or tell which blobs are in use, so it never deletes a blob
  of an encrypted graph (only abandoned partial uploads), and the log only grows, as in
  plaintext graphs: under 1 KB per edit of a short block. To start small again there is no shortcut yet:
  a new graph receives the full log.

## In the app
Settings → Sync: server URL, graph ID (generate one on the first device, type the same on the
others), token, "Test connection" (changes nothing on the server), "Enable sync", "Sync now"
and the client's state. It is off by default. While enabled, a top-bar icon shows the state.
`http://` addresses outside this machine, a private network or a VPN range are flagged as
unencrypted.

- **End-to-end encryption** (switch): "New graph" asks for a passphrase twice; "Already
  encrypted" joins with the passphrase or the recovery key. Once set up it offers "Change
  passphrase" and "Recovery key". After moving from a plaintext graph it reminds the user that
  the old one is still on the server.
- The key of an encrypted graph is in the keystore too, as `sync.key.<graph ID>`, and the ID of the
  graph in use as `sync.encrypted`.
- While encryption is switched on in the form but the running connection is still unencrypted
  (for example, because the passphrase was refused), the status says "NOT encrypted".
- Settings that cannot be written to disk are reported as an error.
- URL, graph ID and the on/off switch are preferences (`sync.*`); the token is only kept in the
  OS keystore: Android Keystore (AES-GCM, ciphertext in preferences excluded from backup),
  libsecret on Linux (needs a running secret service such as GNOME Keyring or KWallet) and the
  Credential Manager on Windows.
- `SyncService` (`synapse-ffi/src/api/sync.rs`) runs one client on its own tokio runtime. The
  app triggers it after local writes and on resume, and polls its state while visible.
- When remote changes arrive the open view is refreshed from the graph, but not while a text
  field has focus, a write is queued or the settings are open: it waits. While a sync is still
  downloading, it refreshes at most every 10 seconds, and once more at the end. The journals and
  pages (hubs included) update in place; the other views are rebuilt and return to the top.

## Op kinds
`upsert_page`, `delete_page`, `upsert_block`, `delete_block`, `put_asset`, `set_alias` and
`put_type_def` (type metadata: name, emoji, tombstone; LWW per type name key, schema v8) and
`put_module_data` (a module's key-value entry, `value: null` deletes it; LWW per (module, key),
schema v9; see `modules.md`). A client too old to know an op kind cannot parse a pull batch
containing it, so new op kinds bump the protocol: v2 added `put_type_def` and
`put_module_data`, and v1 clients get a clear version error instead of a stalled sync.

## Limits / not in v1
- No op-log compaction. Blobs that were registered once are kept even if no note uses them.
- Quotas cover blobs, not the op log.
- With a server up to v1.1, clients may not notice a restored backup in rare cases ("Restored
  backups").
- A client with a wrong clock can win LWW; HLCs are not validated against the server time.
