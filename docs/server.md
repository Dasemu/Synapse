# Synapse server

Self-hosted sync server (`synapse-server`, axum). Protocol: `docs/sync.md`. Target: an LXC
container or VPS running Debian/Ubuntu (one of the last 3 releases), managed by systemd. No
Docker for deployment.

## Configuration (environment)
See `.env.example`.

| Variable | Required | Meaning |
|---|---|---|
| `SYNAPSE_DATA_DIR` | yes | Server graphs live in `<dir>/<graph_id>/` (`synapse.db`, or `encrypted.db` if end-to-end encrypted, + `blobs/`) |
| `SYNAPSE_AUTH_TOKEN` | one of the three | Bearer token(s) with full access, comma separated, ≥ 16 chars. Compared in constant time |
| `SYNAPSE_TOKENS` | one of the three | Named tokens limited to some graphs or to reading, see [Access tokens](#access-tokens) |
| `SYNAPSE_TOKENS_FILE` | one of the three | Path of a JSON file with named tokens, stored hashed |
| `SYNAPSE_BIND` | no | Listen address, default `127.0.0.1:7878` |
| `SYNAPSE_MAX_CLOCK_SKEW_MINUTES` | no | Reject pushed ops whose HLC is further ahead of the server clock (default 10) |
| `SYNAPSE_MAX_BLOB_MB` | no | Largest attachment accepted, in MiB. Default unlimited |
| `SYNAPSE_BLOB_QUOTA_MB` | no | Disk space for the attachments of each graph, in MiB. Default unlimited |
| `SYNAPSE_BLOB_GC_GRACE_HOURS` | no | Age at which unreferenced attachments and abandoned uploads are deleted (default 168, `0` = never) |
| `SYNAPSE_UPDATE_TOKEN` | no | Enables `/admin/update`; separate from the sync tokens |
| `SYNAPSE_UPDATE_SCRIPT` | no | Default `/opt/synapse/scripts/update.sh` |
| `SYNAPSE_MCP_TOKEN` | no | Enables MCP at `/v1/graphs/{id}/mcp` (`docs/mcp.md`). Own token(s), comma separated, ≥ 16 chars |
| `SYNAPSE_MCP_ALLOW_WRITE` | no | `1` exposes the MCP write tools (page curation; journals stay read-only), except to read-only tokens |
| `SYNAPSE_MCP_ALLOWED_HOSTS` | no | `Host` headers MCP accepts; default loopback only. Set the public hostname behind a proxy (`*` = any) |
| `SYNAPSE_LOG_FORMAT` | no | `text` (default) or `json` |
| `RUST_LOG` | no | Log filter, default `info` |

Graphs are created on first use by an authenticated client (`PUT /v1/graphs/{id}`). Each is a
normal `synapse_core::Graph`, so a backup is a copy of its directory (use `sqlite3 .backup`
or stop the service for a consistent copy of `synapse.db`). End-to-end encrypted graphs
(`docs/sync.md`, "Encrypted graphs") have an `encrypted.db` instead, which only the clients can
read: the read API and MCP answer `409` for them. Back them up the same way. Never rename their
directory: the graph ID is part of the encryption.

## Restoring a backup
Stop the service, put the whole directory of the graph back (the database without `-wal` and
`-shm` files of the newer one, `blobs/`), and start it again. Then open Synapse on every device and
let it sync. Each one notices that the server went back, also if others have written since, and
uploads what the backup lacks (`docs/sync.md`, "Restored backups"). What only existed on a device that
never syncs again is lost.

Devices with Synapse 1.1 or older do not notice: update the server first, then them, before or after
the restore. The first
sync after the update uploads everything the server lacks.

## Deleting a graph
There is no endpoint for it, on purpose. Do it by hand, for example after moving to an encrypted
graph. Make sure that no device uses it any more: one with a read-write token would create it
again and upload its notes. As root:
```bash
systemctl stop synapse-server
rm -rf /var/lib/synapse/<graph_id>     # check the id twice: there is no undo
systemctl start synapse-server
```
Then delete it from every backup and snapshot of the server too, and remove the ID from the
[tokens](#access-tokens). On an SSD, or with snapshots by the hosting provider, deleted data may
remain readable: change the passwords and keys that were in the notes.

## Access tokens
`SYNAPSE_AUTH_TOKEN` gives full access to every graph. To give a person, a device or an
assistant less than that, use named tokens. Each has:
- a **name**, shown in the logs;
- a list of **graphs** (`*` = all). It may create the graphs it lists;
- **access**: read-only or read-write. A read-only device receives changes and keeps its own
  edits pending;
- a **service**: `sync` (default) or `mcp`. A token works for one of them, never both. A named
  MCP token enables the MCP endpoint, like `SYNAPSE_MCP_TOKEN`.

In the environment, `SYNAPSE_TOKENS` holds comma-separated `name:access:graphs:token` entries.
Access is `ro`, `rw`, `mcp-ro` or `mcp-rw`; graphs is `*` or ids joined with `+`:
```
SYNAPSE_TOKENS=laptop:rw:main+work:<token>,tablet:ro:main:<token>,assistant:mcp-ro:main:<token>
```
Or in a file, which only holds hashes, named by `SYNAPSE_TOKENS_FILE`
(e.g. `/etc/synapse/tokens.json`, readable by `synapse`):
```json
{ "tokens": [
  { "name": "laptop", "hash": "<hash>", "graphs": ["main", "work"], "access": "read-write" },
  { "name": "assistant", "hash": "<hash>", "graphs": ["*"], "access": "read-only", "service": "mcp" }
] }
```
Create a token and its hash (the token goes to the client, the hash to the file):
```bash
openssl rand -hex 32 | tee /dev/stderr | /opt/synapse/bin/synapse-server hash-token
```
Use random tokens: the hash is a plain blake3, which does not protect a guessable password.
Both sources can be combined, also with `SYNAPSE_AUTH_TOKEN`. They are read at startup: restart
the service to add or revoke a token. Without access a request gets `403`, with an unknown
token `401`.

## Storage limits and clean-up
Attachments (blobs) live in `<graph>/blobs/`, partial uploads in `<graph>/uploads/`.
- Over `SYNAPSE_MAX_BLOB_MB` an upload gets `413`; over `SYNAPSE_BLOB_QUOTA_MB`, or with the
  disk full, `507`. The client keeps the attachment, syncs everything else, shows the reason and
  offers it again about every 15 minutes. Notes themselves are not limited.
- Every 6 hours the server deletes the attachments and partial uploads older than
  `SYNAPSE_BLOB_GC_GRACE_HOURS` that nothing references: no asset record, no op of the log and
  no text. The grace period exists because clients upload an attachment before the op that
  references it. An attachment that was ever registered is kept, even if no note uses it any
  more: the history of the graph still does.
- The server cannot tell which attachments an end-to-end encrypted graph uses, so it only
  deletes its abandoned partial uploads. Encrypted attachments take up to 12 % more space, which
  counts for the limits.
- Restoring an old `synapse.db` next to newer blobs makes those look unreferenced. Set the
  grace period to `0` first if you need them.

## Install (Debian/Ubuntu, as root)
```bash
cd /
apt-get update && apt-get install -y git build-essential pkg-config curl caddy
useradd --system --create-home --home-dir /opt/synapse --shell /usr/sbin/nologin synapse
install -d -o synapse -g synapse /var/lib/synapse /etc/synapse
# Rust toolchain for the service user (the update script builds on the host)
su -s /bin/bash synapse -c 'curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal'
su -s /bin/bash synapse -c 'git clone --branch main <repo-url> /opt/synapse/src'
# Stable path for the update endpoint; the script resolves the link to find the checkout
install -d -o synapse -g synapse /opt/synapse/scripts
ln -sf /opt/synapse/src/scripts/update.sh /opt/synapse/scripts/update.sh
su -s /bin/bash synapse -c /opt/synapse/scripts/update.sh   # first build, exits 0
```
`update.sh` installs the binary in `/opt/synapse/bin` (override with `SYNAPSE_BIN_DIR`). Then
the unit:
```bash
cp /opt/synapse/src/crates/synapse-server/deploy/synapse-server.service /etc/systemd/system/
```
Create `/etc/synapse/server.env` (mode `0600`, owner `synapse`) with the variables above, e.g.
`SYNAPSE_DATA_DIR=/var/lib/synapse`, `SYNAPSE_BIND=127.0.0.1:7878`, and tokens generated with
`openssl rand -hex 32`. Never commit this file. Then:
```bash
systemctl daemon-reload && systemctl enable --now synapse-server
curl -s http://127.0.0.1:7878/healthz
```

### TLS
The server speaks plain HTTP; put a reverse proxy in front for HTTPS. With Caddy
(`/etc/caddy/Caddyfile`):
```
notes.example.com {
    reverse_proxy 127.0.0.1:7878 {
        flush_interval -1   # keep the SSE stream (/events) unbuffered
    }
}
```
Large blobs are streamed; do not set request-body limits or buffering in the proxy.

## Updating
`scripts/update.sh` is idempotent: `git fetch` + fast-forward of `main` (override with
`SYNAPSE_UPDATE_BRANCH`), `cargo build --release --locked`, atomic install of the binary; output goes to stdout (the endpoint logs it to
`$SYNAPSE_DATA_DIR/update.log`). It fails safely: on any error the running binary is untouched, and the
next run tries again (the installed revision is recorded in `bin/synapse-server.rev`). Only one
runs at a time, and it refuses to build local commits.
Exit codes: `0` updated, `10` already up to date, other = failed. SQLite schema migrations run
in `synapse-core` when a graph is opened, so a restart applies them.

By hand, as root:
```bash
su -s /bin/bash synapse -c /opt/synapse/scripts/update.sh && systemctl restart synapse-server
```
The unit's sandbox (`ProtectSystem=strict`) leaves `/opt/synapse` and `/var/lib/synapse`
writable: the checkout, the toolchain and cargo cache in the service user's home, and `bin/` must
stay below `/opt/synapse` for the endpoint to work.

### Authenticated update endpoint
Enabled only when `SYNAPSE_UPDATE_TOKEN` is set (otherwise 404).
```bash
curl -X POST -H "Authorization: Bearer $SYNAPSE_UPDATE_TOKEN" https://notes.example.com/admin/update   # 202
curl          -H "Authorization: Bearer $SYNAPSE_UPDATE_TOKEN" https://notes.example.com/admin/update   # status
```
- Asynchronous, one update at a time (`409` while running), at least 60 s between runs (`429`),
  and 20 admin requests/minute overall (`429`).
- Status: `{state: idle|running|up_to_date|succeeded|failed, started_at_ms, finished_at_ms,
  exit_code, log_tail}`. `log_tail` is the end of the script output, also while it runs.
- After a successful update (script exit 0) the server exits about 2 s later and systemd
  (`Restart=always`) starts the new binary, so no root privileges are needed. Open event streams are closed and
  other requests get up to 30 s to finish.
- The script does not receive the token variables of the server.

### From the app
With sync on, **Settings → Sync → Server** shows the version of the server and has an
**Update server** button. It asks once for `SYNAPSE_UPDATE_TOKEN` and keeps it in the OS
keystore of that device. It then follows the update, the restart included, and shows the output
of the script while it builds or if it fails. Devices can ask at the same time: they all see the
same run. Use `https://` outside your own network, since the token travels with each request.

## Encryption at rest
Graphs with end-to-end encryption (Settings → Sync in the app; `docs/sync.md`, "Encrypted
graphs") are unreadable for the server and for whoever controls it. It is the option for secrets.
The rest of this section is about the others, which the server stores in the clear
(`synapse.db` is plain SQLite), and still hides the metadata of the encrypted ones.

Encrypt the volume of the data directory with LUKS; the server needs no change.

On a VPS or a VM, with a spare disk or volume (`/dev/sdb` here; **this erases it**):
```bash
apt-get install -y cryptsetup
systemctl stop synapse-server
cryptsetup luksFormat /dev/sdb
cryptsetup open /dev/sdb synapse-data
mkfs.ext4 /dev/mapper/synapse-data
mount /dev/mapper/synapse-data /mnt
cp -a /var/lib/synapse/. /mnt/ && umount /mnt
mount /dev/mapper/synapse-data /var/lib/synapse
systemctl start synapse-server
```
The old files stay below the mount point: once the service works, unmount, delete them and mount
again. On an SSD deleted data may remain readable, so prefer encrypting before the first use.

To unlock at boot, add the volume to `/etc/crypttab` and `/etc/fstab`:
```
# /etc/crypttab: asks for the passphrase on the console
synapse-data UUID=<uuid of /dev/sdb, from blkid> none luks,nofail
# /etc/fstab
/dev/mapper/synapse-data /var/lib/synapse ext4 defaults,nofail 0 2
```
and make the service wait for it, so it never starts on the empty directory below
(`systemctl edit synapse-server`):
```
[Unit]
RequiresMountsFor=/var/lib/synapse
ConditionPathIsMountPoint=/var/lib/synapse
```
An unprivileged LXC container cannot open LUKS devices: do it on the host and bind-mount the
directory into the container.

What it gives, and what it does not:
- It protects a stolen, returned or resold disk, and copies of the raw volume made by the
  provider while it is locked.
- It does not protect against someone who gets into the running server: the data is readable while
  mounted. Only end-to-end encrypted graphs are safe from that.
- Somebody has to type the passphrase after each reboot. A key file on the same machine avoids
  it but gives up most of the protection; a TPM (`systemd-cryptenroll --tpm2-device=auto`) is a
  middle ground on real hardware.
- Backups of the directory are not encrypted by this: encrypt them separately. Without the
  passphrase the data is lost, so back up the LUKS header (`cryptsetup luksHeaderBackup`) and the
  passphrase.

Encrypting inside the server (SQLCipher) was rejected: the key would have to be in the service's
environment, on the same machine; blobs, partial uploads and logs would need their own
encryption; and it would replace the bundled SQLite of every app build.

## Operations
- Logs: `journalctl -u synapse-server -f`; set `SYNAPSE_LOG_FORMAT=json` for structured logs.
- Health: `GET /healthz` (public) → `{"status":"ok","version":...,"protocol":1}`.
