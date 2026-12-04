# SaveSync Architecture

This document describes the save mechanisms SaveSync targets, the data model, the synchronization protocol, the encryption/deduplication design, and the known performance constraints.

## 1. Goals and non-goals

### Goals

- Synchronize game saves across devices with a self-hosted server.
- Support a very large game catalog without maintaining a save-path database by hand.
- Support emulators and custom/unsupported games.
- Keep save content and file paths confidential from the server.
- Avoid storing the same file twice on the server.
- Make restore safe: preview, backup, confirm, and keep history.
- Work on Windows, Linux, and macOS from the same Rust core; keep Android paths representable.

### Non-goals (current)

- Intercepting or replacing official Steam Cloud / Epic Cloud behavior.
- Binary-patching saves tied to a SteamID, Microsoft account, or console account.
- Running on consoles.
- Providing a polished mobile app (Android path support exists in the core/manifest, but no APK is shipped).

## 2. Game save mechanisms research

### 2.1 PC save locations are not standardized

Typical Windows locations:

| Pattern | Example |
|---|---|
| Roaming AppData | `%APPDATA%\<Studio>\<Game>` |
| Local AppData | `%LOCALAPPDATA%\<Studio>\<Game>` |
| Unity LocalLow | `%USERPROFILE%\AppData\LocalLow\<Studio>\<Game>` |
| Documents / My Games | `%USERPROFILE%\Documents\My Games\<Game>` |
| Saved Games | `%USERPROFILE%\Saved Games\<Game>` |
| Install directory | `<game>/saves` or `<game>/userdata` |
| Registry | `HKEY_CURRENT_USER\Software\<Game>` |
| Steam userdata | `<Steam>/userdata/<account-id>/<appid>/remote` |
| Microsoft Store package | `%LOCALAPPDATA%\Packages\<PackageFamilyName>\SystemAppData\wgs` |

Linux adds XDG paths (`$XDG_DATA_HOME`, `$XDG_CONFIG_HOME`), native Steam locations, Flatpak sandboxes, and Wine/Proton prefixes. macOS uses `~/Library/Application Support`.

A single game may use several locations at once: a save directory, a settings file, and a registry key.

### 2.2 Ludusavi Manifest

SaveSync uses the Ludusavi Manifest format instead of inventing a new path database. Each game entry can contain:

```yaml
Game:
  files:
    "<base>/saves": { tags: [save] }
    "<winAppData>/Game/settings.json": { tags: [config], when: [{ os: windows }] }
  installDir: { GameFolder: {} }
  registry:
    HKEY_CURRENT_USER/Software/Game: { tags: [save] }
  steam: { id: 123 }
  gog: { id: 456 }
  cloud: { steam: true }
  alias: Other Game Title
```

Placeholders include `<root>`, `<game>`, `<base>`, `<home>`, `<storeGameId>`, `<storeUserId>`, `<osUserName>`, `<winAppData>`, `<winLocalAppData>`, `<winLocalAppDataLow>`, `<winDocuments>`, `<winPublic>`, `<winProgramData>`, `<winDir>`, `<xdgData>`, and `<xdgConfig>`.

The primary manifest is compiled from PCGamingWiki and the Steam API. SaveSync also ships `assets/manifests/emulators.yaml` and merges `custom.yaml` written by the CLI/GUI.

### 2.3 Steam Cloud, Epic Cloud, GOG Cloud

Store clouds are not simply "a folder". Steam keeps a `remote` directory per app/account plus metadata such as `remotecache.vdf`; the launcher decides conflict resolution. SaveSync does not write into `remotecache.vdf` or try to become Steam. Instead:

- It captures the underlying save files from `userdata` or the game's local paths.
- It warns when the game is known to have store cloud saves enabled.
- Users should disable the store cloud for a title, or treat SaveSync as the only authority, to avoid double synchronization.

### 2.4 Proton and Wine

On Linux, Windows games run inside a prefix:

```
<Steam>/steamapps/compatdata/<appid>/pfx/drive_c/users/steamuser/...
```

SaveSync detects `compatdata/<appid>/pfx` for Steam games and maps Windows placeholders into that prefix. A `when: [{ os: windows }]` entry is allowed in a Proton context because the Windows path is valid inside the prefix, even though the host OS is Linux. Native Linux entries are checked separately.

Registry-only games under Proton (`user.reg`, `system.reg`, `userdef.reg`) are a known gap; Windows registry export/import is implemented.

### 2.5 Emulators

Emulator saves are usually directories or memory-card images. Save states are tightly coupled to emulator/core versions and are often invalid across devices. SaveSync's emulator manifest tags them separately:

- `save` — synchronized by default.
- `save-states`, `save-meta` — opt-in (`include_save_states`).

EmuDeck-style symlinks are followed when the manifest points at a symlink; literal-prefix directories are traversed with `follow_links(true)` and a depth limit.

### 2.6 Account-bound saves

Some saves embed a SteamID, Microsoft account ID, or hardware ID. Moving the file to a different account may fail even when the path is correct. SaveSync exposes per-game portability policies:

- `universal` — expected to work across accounts/devices.
- `same-account` — warning when restored from another device; the user must ensure the store account matches.
- `same-machine` — restore from another device is refused.
- `manual` — automatic `sync` is disabled; use explicit `backup`/`restore`.

No binary patching is performed.

### 2.7 Cross-OS transfer is inherently ambiguous

The same game may use different directories, different internal file names, or incompatible formats on Windows/macOS/Linux. Ludusavi itself does not claim automatic cross-OS transfer.

SaveSync's approach:

1. Store the original manifest template, the resolved literal base, the relative path, and the origin context (`native`, `steam`, `home`, `wine`, `epic`, ...).
2. On restore, prefer the captured `base_path` if it still exists and belongs to a root configured on this device.
3. Otherwise resolve the same template on the current OS.
4. Otherwise choose a template for the same game that applies to the current OS, using tag/filename/store/context heuristics.
5. Allow explicit per-game mappings in config.
6. Report unmapped files instead of writing them somewhere arbitrary.

## 3. Component architecture

```
savesync-core
  manifest.rs        parse/merge Ludusavi + emulator + custom manifests
  path_resolver.rs   roots, placeholders, contexts, OS/store constraints
  glob_path.rs       component-wise glob expansion (**, *, ?, [..])
  detect.rs          Steam roots, libraryfolders.vdf, account IDs, Proton prefixes
  scan.rs            game detection, path filtering, walk directories
  capture.rs         hash files, cache hashes, export registry keys
  crypto.rs          Argon2id, XChaCha20-Poly1305, blob IDs
  custom.rs          custom.yaml management
  state.rs           local sync state + file/content caches + process lock
  remote.rs          REST client abstraction
  sync.rs            snapshots, history, diff, preview, restore, conflicts
  process.rs         running-game guard
  registry.rs        Windows `reg export` / `reg import`
  discovery.rs       UDP LAN discovery, TCP /24 fallback scan, interface helpers

savesync-cli         thin command layer over core
savesync-server      Axum REST API + SQLite + filesystem blobs
savesync-gui         Tauri v2 commands over core + static HTML/CSS/JS
```

The GUI uses `[workspace]` and is excluded from the root workspace so `cargo test --workspace` only builds the core, CLI, and server. It hosts a tray icon and a background process watcher that can trigger `sync_game` for games with configured process names after they exit.

The background watcher is deliberately bounded: it caches the parsed manifest (reloading only when YAML file stamps change), polls processes every process_poll_secs, only inspects saves for currently running monitored games, uses the size+mtime hash cache, and requires save_stable_polls consecutive identical changed fingerprints before an in-game upload. auto_sync_enabled, auto_sync_on_exit, and auto_upload_while_playing can disable the watcher or individual actions; per-game overrides live in GamePolicy.

## 4. Manifest subsystem

### 4.1 Merge order

1. Bundled emulator manifest (compiled into the binary).
2. `manifests/manifest.yaml` (primary Ludusavi manifest).
3. Every `*.yaml` / `*.yml` in `manifests/`, sorted; this includes user `emulators.yaml` and `custom.yaml`.
4. Legacy `manifests/manifests/*.yaml` is also read.

Merges are by exact game title. For the same title, later entries add/override `files`, `installDir`, `registry`, IDs, `alias`, `cloud`, and `notes`.

### 4.2 Custom manifest

`custom.yaml` uses the same schema. Adding a path to an existing title merges that path into the built-in entry. Using a new title creates a custom game.

The CLI/GUI expose:

- `games add --name ... --path ...`
- `games add-path --game ... --path ...`
- `games remove-path --game ... --template ...`
- `games remove --game ...`
- `games exclude --game ... --template ...` (writes `games.<key>.exclude_templates` in config)

## 5. Path resolution

### 5.1 Roots

Configured roots have a kind:

- `steam` — contains `steamapps` and (optionally) `userdata`.
- `other` — direct children are games (Epic/GOG/custom).
- `wine` — contains `drive_c`; Windows placeholders map inside it.
- `home` — an additional home directory.
- `android_shared` — shared storage such as `/storage/emulated/0`.

Steam roots are auto-detected from the registry/common directories and all `libraryfolders.vdf` entries. The Steam account ID is read from `config/loginusers.vdf` (MostRecent) or inferred from `userdata/*`; `store_user_id` can override it.

### 5.2 Contexts

For each game, `build_contexts` creates:

- A native context: current home, XDG dirs, native Windows dirs if on Windows.
- One context per root: resolved `<base>`, store, Steam/Proton Windows dirs, account IDs.
- Synthetic store contexts for `epic`, `gog`, `microsoft`, `origin`, `uplay`, `discord` when no corresponding root exists. These allow non-root paths such as Microsoft Store `Packages/...` to satisfy `store:` constraints; path existence still filters false positives.

Deduplication removes contexts with the same base/root/home/win/store/account.

### 5.3 Constraints

A `when` entry matches if any constraint matches:

- `os` must match the current OS. For a Windows constraint, a Wine/Proton context with a usable prefix also matches.
- `store` must match the context's store when the context has one. Synthetic store contexts make non-root store-specific paths discoverable.
- An empty `when` matches everywhere.

### 5.4 Globs

Paths are expanded component by component:

- `**` descends into directories (depth-limited); a trailing `**` yields a directory that is walked recursively.
- `*`, `?`, `[..]` use `globset` per component; matching is case-insensitive on Windows/macOS.
- The literal prefix before the first wildcard is used as the base for relative paths.
- Paths containing `..` are rejected.

## 6. Scan and capture

### 6.1 Scan

`scan_game`:

1. Applies per-game `disabled` and `exclude_templates`.
2. Selects tags: `save` by default; `config` and `save-states`/`save-meta` only with opt-in.
3. For every context that satisfies `when`, expands the template and checks the literal prefix exists.
4. Expands globs, walks directories, applies exclude globs and `max_file_size`.
5. Deduplicates by absolute path (case-insensitive on Windows/macOS).
6. Records empty directories separately.

`scan_all` iterates the merged manifest. Entries with no files/registry or alias-only entries are skipped. Only installed games are returned. Installed entries are cloned into the result; non-installed entries are not, to reduce memory.

### 6.2 Capture

For each file:

- Compute SHA-256, using a `(size, mtime) -> hash` cache in `state.json`.
- Re-stat after hashing; retry once if the file changed.
- Record size, mode, mtime, tags, store, origin OS, origin context, template, relative path, absolute path, captured base, and symlink target.
- Symlinks are followed; restore writes through an existing symlink when possible.

On Windows, registry keys tagged for backup are exported with `reg export` and stored as encrypted blobs.

## 7. Snapshot model

A snapshot manifest is a JSON document encrypted before upload:

```json
{
  "version": 1,
  "game_key": "celeste",
  "game_name": "Celeste",
  "os": "windows",
  "store": "steam",
  "device_id": "...",
  "parent": "<previous snapshot id>",
  "created_at": "...",
  "files": [
    {
      "template": "<base>/Saves/*.celeste",
      "relative": "0.celeste",
      "abs_path": "C:/...",
      "base_path": "C:/.../Saves",
      "size": 1234,
      "sha256": "...",
      "blob_id": "...",
      "mode": 0,
      "mtime": 0,
      "tags": ["save"],
      "os": "windows",
      "store": "steam",
      "from_dir": true,
      "context": "steam"
    }
  ],
  "dirs": [],
  "registry": []
}
```

- `base_path` enables safe same-machine restores when multiple roots are configured.
- `context` lets cross-device restores prefer the same kind of root (`home`, `steam`, etc.).
- `from_dir` distinguishes a directory asset from a single file, which affects how the target base is derived.
- The server sees only the encrypted manifest blob ID.

## 8. Sync model

### 8.1 Identity

- `game_key = slugify(manifest title)`.
- `game_id = HMAC(key, "game:" + game_key)` — opaque server-side key.
- A snapshot ID is a server-generated UUID.

Stable identity is a known limitation: renaming a custom game changes `game_key` and therefore its history. A stable game UUID is on the roadmap.

### 8.2 Local state and fingerprint

`state.json` stores per game:

- last remote snapshot ID
- last local fingerprint
- last snapshot ID
- last sync time
- last known head

A fingerprint is the SHA-256 of sorted `(kind, template, relative, sha256)` tuples for files, dirs, and registry entries.

### 8.3 Decision table

| local saves | remote head | local changed | remote changed | action |
|---|---|---|---|---|
| no | no | — | — | no-op |
| no | yes | — | yes | download |
| no | yes | — | no | no-op |
| yes | no | — | — | upload |
| yes | yes | no | no | no-op |
| yes | yes | no | yes | download |
| yes | yes | yes | no | upload |
| yes | yes | yes | yes | conflict |

Special cases:

- A local save set that disappeared after a previous sync is not allowed to delete the remote unless `propagate_deletions=true`.
- `manual` portability disables automatic sync.
- Uploads use optimistic concurrency: the client sends `expected_head`; the server rejects the commit if the head changed.

### 8.4 Conflicts

- `keep-both` (default): upload the local state as a `conflict` branch without moving the head. Both versions remain available; `set-head` can adopt the branch later.
- `local`: upload local and move the head.
- `remote`: restore the remote head.
- `newest`: compare the newest local mtime with the remote snapshot's server timestamp; the newer side wins.

`keep-both` is the safest default because it never silently discards a side.

## 9. Restore

1. Fetch the snapshot metadata, verify `meta.game_id` and the manifest's `game_key`.
2. Apply portability policy checks (`same_machine` refusal; `same_account` warning).
3. Decrypt and parse the snapshot manifest.
4. Build restore targets:
   - same-machine `base_path` if it is under a configured root/home and exists;
   - otherwise resolve the template on the current OS;
   - otherwise choose a current-OS template with tag/filename/store/context heuristics;
   - otherwise apply explicit mappings;
   - otherwise use the captured absolute path if the OS matches and the parent exists;
   - otherwise mark the file unmapped.
5. Preview (for `restore`/GUI): compare target existence/size/hash to classify `create`/`overwrite`/`unchanged`.
6. Confirm (interactive or `--yes`), then:
   - back up existing files under `data/backups/<game>/<timestamp>/`;
   - write to a temp file in the same directory, fsync, rename;
   - restore mode and mtime;
   - create empty directories;
   - import registry keys on Windows.
7. Update local state to the restored snapshot.

Cross-OS restores are best-effort. Games with different internal structures require explicit mappings; the report lists unmapped files rather than guessing a path.

## 10. Encryption

### 10.1 Key derivation

- Argon2id, 64 MiB memory, 3 iterations, 1 lane, 16-byte salt, 32-byte output.
- The KDF salt and parameters are stored in server-side crypto metadata and in the client config. The passphrase is never stored.
- `key_check = HMAC(key, "savesync-key-check-v1")` verifies the passphrase without decrypting data.

### 10.2 Content blobs

```
plaintext
  → optional zstd
  → XChaCha20-Poly1305
  → ciphertext = version || codec || nonce || sealed

sha256      = SHA-256(plaintext)
blob_id     = HMAC(key, "savesync-content:" + sha256)
nonce       = HMAC(key, "savesync-content-nonce:" + sha256 + codec)[0..24]
AAD         = sha256 || codec
```

- The blob ID depends only on the plaintext hash and key, not on the ciphertext or compression output. Identical files therefore deduplicate even if one client compresses and another does not.
- The codec is authenticated; decode selects no-compression or zstd.
- The plaintext hash is verified after decryption.
- Files larger than `chunk_threshold` are split into `chunk_size` chunks. Each chunk is encrypted/uploaded independently with its own content ID, enabling block-level deduplication and bounded memory use. The snapshot records the chunk list and still verifies the whole-file SHA-256 after restore.

### 10.3 Snapshot manifests

- Encrypted with a random 24-byte nonce.
- AAD = `"savesync-manifest-v1:" + game_id`.
- Stored as a separate blob referenced by the snapshot row.

### 10.4 Threat model

Protects against:

- A curious or compromised storage provider reading save contents or file names.
- Cross-user data access (all queries and blob paths are scoped by user).
- Silent content corruption (SHA-256 after decryption).

Does not protect against:

- Server observing snapshot timing, device IDs, blob sizes, and which snapshots share a blob.
- A malicious client of the same account uploading wrong data for a blob ID (clients trust each other within an account).
- Compromise of a device or its config token.

## 11. Server

### 11.1 API

All `/api/v1` routes except auth/health require `Authorization: Bearer <token>`.

| Method | Path | Purpose |
|---|---|---|
| GET | `/health` | liveness |
| GET | `/api/v1/info` | unauthenticated server name/version/registration info |
| POST | `/api/v1/auth/register` | create account (first user always; others if enabled) |
| POST | `/api/v1/auth/login` | issue bearer token (30 days) |
| POST | `/api/v1/auth/logout` | revoke current token |
| GET | `/api/v1/me` | current user |
| GET/PUT | `/api/v1/crypto` | KDF salt/params/key check |
| POST | `/api/v1/devices` | register/update device |
| GET | `/api/v1/games/{game_id}/head` | current head |
| POST | `/api/v1/games/{game_id}/head` | move head |
| GET | `/api/v1/games/{game_id}/snapshots?limit=` | history |
| POST | `/api/v1/snapshots` | commit snapshot |
| GET | `/api/v1/snapshots/{id}` | snapshot metadata |
| POST | `/api/v1/snapshots/{id}/pin` | pin/unpin a snapshot |
| PUT/GET/HEAD | `/api/v1/blobs/{blob_id}` | idempotent upload/download/exists |
| GET | `/admin` | optional browser admin app (`--admin-token`) |
| GET | `/api/v1/admin/reviews` | pending review queue |
| POST | `/api/v1/admin/reviews/{id}/approve` | approve, optionally move head |
| POST | `/api/v1/admin/reviews/{id}/reject` | reject a pending snapshot |

The server CLI also provides `prune --keep N`, which keeps the head and pinned snapshots and removes older non-pinned history. Referenced blobs are reclaimed by `gc` after the grace period. `review list|approve|reject` resolves snapshots held for manual duplicate review, and `/admin` exposes the same workflow in a browser when `--admin-token` is set.

### 11.2 Commit semantics

Within one SQLite transaction:

1. Compare `expected_head` with the current head. Mismatch → HTTP 409.
2. Require `parent == current_head`.
3. Verify every referenced blob (including the manifest blob) exists for this user.
4. Compare the new content blob set with the current heads of **other games** for this user. If at least half of both sides overlap (or the sets are identical), mark the snapshot `pending` with a review reason instead of committing it to the head.
5. Insert the snapshot (auto-increment `seq`) with `review_status`.
6. Insert `snapshot_blobs` references.
7. If `approved` and not a branch (or there is no head), update `heads`.

This gives optimistic concurrency and prevents lost updates. Branch commits preserve both sides of a conflict without moving the head. Pending snapshots return HTTP 202 and are resolved with `savesync-server review approve|reject` or the `/admin` browser UI. Approved snapshots without a moved head can be adopted with `set-head`.

The check catches the common case where a custom game name B uploads the save files already stored under game A. It is deliberately conservative; ambiguous overlaps go to a human instead of creating a duplicate history.

### 11.3 Schema

```
users(id, username unique, password_hash, created_at)
sessions(token_hash pk, user_id, expires_at)
crypto(user_id pk, params json)
devices(id pk, user_id, name, created_at)
snapshots(seq pk autoincrement, id unique, user_id, game_id, device_id,
          parent, created_at, manifest_blob, conflict, pinned, note,
          review_status, review_reason)
snapshot_blobs(snapshot_id, blob_id, primary key)
blobs(user_id, blob_id, size, created_at, primary key(user_id, blob_id))
heads(user_id, game_id, snapshot_id, primary key(user_id, game_id))
```

### 11.4 Blob deduplication and GC

- `PUT /blobs/{id}` writes only if the file does not exist; the DB row is `INSERT OR IGNORE`.
- Snapshots only create references; they do not duplicate content.
- `stats` reports unique blobs, references, and storage bytes.
- `gc` deletes blobs older than 24 hours with no references and removes expired sessions.

## 12. Security details

- Passwords: Argon2 PHC hashes.
- Tokens: random 32 bytes, stored as SHA-256 hashes; expiry checked as RFC3339 UTC.
- All SQL is parameterized.
- Blob IDs and game IDs must be 64 lowercase hex characters; blob paths use the user ID and a two-character shard.
- Path traversal is rejected for relative paths, glob components, and restore targets.
- The server runs as an unprivileged user in Docker.
- TLS is delegated to a reverse proxy (Caddy/Nginx/Traefik).
- LAN HTTP keeps save content E2E encrypted, but bearer tokens can be observed by the LAN; use a trusted network or HTTPS.
- UDP discovery is unauthenticated and only advertises name/version/port; it does not expose save data.
- `scan_lan` falls back to probing `/api/v1/info` on TCP 8787 across local /24 subnets when UDP broadcast is blocked. Replies are merged by server name/version/port, preferring an address in the client's active subnet.

## 13. History and versioning

Snapshots form a parent-linked history with a separate head pointer. Branch snapshots created by `keep-both` are visible in history and can be adopted with `set-head`.

The CLI/GUI can:

- list metadata and (optionally) decrypt file counts/sizes;
- diff two snapshots (files and registry);
- preview a restore;
- restore any snapshot by ID or unique prefix (searching the latest 500);
- move the remote head to a prior snapshot;
- pin/unpin snapshots so retention keeps them;
- prune old non-head, non-pinned snapshots with `savesync-server prune --keep N`.

There is no per-user automatic retention policy yet. Content deduplication keeps storage proportional to unique content, but snapshot metadata grows with history until pruned.

## 14. Performance analysis and known bottlenecks

### 14.1 Scanning

`scan_all` walks every manifest game (19k+ entries) and builds contexts per game. For each game it checks install directories and path prefixes, then expands only matching templates. Synthetic store contexts add up to six contexts per game. This is I/O-bound and currently single-threaded.

Opportunities:

- parallelize with rayon;
- precompile exclude globs once per scan;
- cache root/base resolution per `(root, installDir)`;
- cache the parsed manifest in a compact binary format keyed by ETag/mtime;
- filter by configured roots/stores before building contexts.

### 14.2 Hashing and capture

- Files larger than `chunk_threshold` are streamed in `chunk_size` pieces, encrypted per chunk, and restored into a temporary file before an atomic rename. This bounds memory and enables block-level dedup.
- Smaller files are still read whole and encrypted whole. The default maximum is 512 MiB.
- Hash caching uses size + mtime; unchanged files do not get re-read.
- Restore preview hashes local targets to detect `unchanged`; a real restore may hash again.
- Future: content-defined chunking (CDC) and a true streaming AEAD pipeline for multi-GB files.

### 14.3 Network

- The client performs a HEAD per candidate blob to avoid duplicate uploads. Within one snapshot, the content cache avoids re-encrypting identical files.
- Snapshot manifests are small; history `--details` downloads/decrypts one manifest per snapshot.
- Blob uploads/downloads are currently whole-body in memory.

### 14.4 Server

- SQLite with WAL; a single `Mutex<Connection>` serializes DB operations. This is fine for personal use but limits concurrent writers.
- Blobs are stored as individual files under a two-character shard.
- `gc` is a full scan of a user's blob tree and should run when the server is idle.
- History queries are indexed by `(user_id, game_id, seq)`.

### 14.5 Restore

- Per-file atomic writes; the whole restore is not transactional yet.
- Local backups use file copies, not reflinks, so restore time is proportional to replaced bytes.
- Cross-OS mapping heuristics can be ambiguous; explicit mappings avoid trial-and-error.

## 15. Testing

- Unit tests: manifest parsing, bundled emulator manifest, path placeholder expansion, OS/store constraints, glob expansion, slugging, path traversal rejection, tag policy, crypto round-trips, dedup ID stability across codecs, conflict decisions.
- Integration test: two games with identical content produce one content blob; changing one file adds exactly one content blob and one manifest; restore writes the expected version.
- Manual end-to-end: init → scan → backup → same-machine restore → second-device login → cross-device restore → upload/download/no-op sync → history → diff → preview/confirm restore → set-head rollback → custom games/paths.
- GUI: `cargo check`, `cargo clippy`, and `npx tauri build --no-bundle` in `apps/savesync-gui`.
- Docker: image built and `docker compose up` verified; CLI init/backup/history/restore, pin/prune and chunked large-file restore tested against the container.
- Unicode: integration test uses a Chinese game title, directory and file name through capture/upload/restore.
- LAN: UDP discovery, TCP `/api/v1/info` /24 fallback, and `/admin` tested against a local server; server prints LAN URLs at startup.

## 16. Roadmap

1. Stable game IDs and history migration for renamed/custom games.
2. Per-user automatic retention policy and snapshot deletion UI (pin/prune already exist).
3. Parallel scans, precompiled excludes, and cached path resolution.
4. Proton registry (`user.reg`, `system.reg`, `userdef.reg`) and registry-only game detection.
5. Android packaging with SAF/Termux support.
6. Launcher integration and automatic sync on game launch/exit beyond configured process names.
7. Explicit cross-OS mapping wizard.
8. Metadata padding/privacy improvements.
