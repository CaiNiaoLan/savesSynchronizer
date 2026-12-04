# SaveSync

Cross-platform, client-side-encrypted game save synchronizer with a self-hosted server, CLI, and Tauri desktop GUI.

SaveSync is built around the [Ludusavi Manifest](https://github.com/mtkennerly/ludusavi-manifest), which covers 19,000+ PC games and is sourced primarily from PCGamingWiki. A bundled supplementary manifest adds emulator save locations. Custom games and per-game save paths are supported directly from the CLI and GUI.

```
┌──────────────────────┐        HTTPS / REST        ┌──────────────────────┐
│  savesync CLI        │  ───────────────────────▶  │  savesync-server     │
│  savesync-gui (Tauri)│  ◀───────────────────────  │  SQLite + blob store │
│  savesync-core       │                            │  no plaintext access │
└──────────────────────┘                            └──────────────────────┘
```

## Features

- **Ludusavi manifest support** — paths, OS/store constraints, globs, placeholders, aliases, registry saves.
- **Emulator support** — RetroArch, Dolphin, PCSX2, RPCS3, Yuzu, Ryujinx, Cemu, PPSSPP, DuckStation, melonDS, mGBA, Citra/Azahar, Vita3K, Xemu, Xenia, ScummVM, MAME, DraStic, and more.
- **Steam / Proton / Wine** — Steam library discovery, account ID detection, Proton prefix mapping.
- **Cross-platform** — Windows, Linux, macOS, plus an Android arm64 test APK for personal sideloading.
- **Client-side encryption** — Argon2id + XChaCha20-Poly1305. The server stores only ciphertext.
- **Content-addressed deduplication** — identical saves are stored once per account, regardless of game, path, snapshot, or compression setting.
- **Duplicate review queue** — if a custom game uploads content already stored under another game, the server holds the snapshot as `pending` and exposes a review CLI plus a browser admin app at `/admin`.
- **Manifest downloads that do not freeze the UI** — streamed progress, timeout, and a jsDelivr mirror fallback when the GitHub raw manifest is slow or blocked.
- **Version history** — list snapshots, inspect versions, diff files, restore by snapshot ID, move the remote head back to an old version, pin snapshots, and prune old history.
- **Safe restore** — file-level preview (`create` / `overwrite` / `unchanged`), confirmation, automatic local backup, and a local-change warning.
- **Conflict handling** — `keep-both` (default), `newest`, `local`, `remote`.
- **Custom games and per-game paths** — add games missing from the manifest, pick save folders or single files with the built-in browser or the system file picker, add/replace paths, exclude bad built-in paths, configure process guard and portability per game.
- **Clearer mobile flow** — an overview with the next required step, grouped quick actions, collapsible settings sections, and a compact card layout for game actions.
- **Chunked streaming** — files above a configurable threshold are split into independently encrypted chunks, enabling block-level dedup and bounded memory use.
- **CLI + Tauri GUI** — both use the same core engine and the same config/data files. The GUI includes a tray icon, per-game policy editing, conflict branch adoption, and auto-sync after a monitored game exits.
- **Languages** — the GUI ships with English and 简体中文; the language selector is in the sidebar.
- **LAN discovery** — the server answers UDP broadcast probes; the CLI `discover` and GUI **Scan LAN** also probe `/api/v1/info` on local /24 subnets when UDP broadcast is blocked, then offer a one-click Connect.
- **Unicode paths** — Chinese/Unicode game titles, directories and file names are supported end to end, including Windows UTF-8 console output.
- **Self-hosted server** — single Rust binary, SQLite metadata, filesystem blob store, Docker image included.

## Repository layout

```
crates/
  savesync-core/        core engine: manifest, paths, scan, capture, crypto, sync, history
  savesync-cli/         `savesync` command-line client
  savesync-server/      self-hosted REST server
apps/
  savesync-gui/         Tauri v2 desktop GUI
    src-tauri/          Rust backend commands
    ui/                 static HTML/CSS/JS frontend
    scripts/serve.mjs   tiny static server for Tauri dev
assets/
  manifests/emulators.yaml
docs/
  ARCHITECTURE.md       design, save mechanisms, protocol, crypto, performance analysis
deploy/
  Caddyfile.example     optional TLS reverse proxy
Dockerfile
docker-compose.yml
```

## Quick start

### 1. Server

**Docker (recommended):**

```bash
docker compose up -d --build

# Create an account (the first user can also register through the client if allowed).
docker compose run --rm savesync user add alice
```

The server listens on `http://127.0.0.1:8787` and answers LAN discovery on UDP `8788`. The data volume is `savesync-data`. Docker bridge networking may not forward UDP broadcast reliably; if `savesync discover` cannot see the container, use the host LAN URL printed by the server or host networking.

To enable the browser admin app, set a token and open `/admin`:

```bash
export SAVESYNC_ADMIN_TOKEN="choose-a-long-random-token"
docker compose up -d --build
# then open http://<server>:8787/admin
```

To allow open registration after the first user, uncomment the `command` line in `docker-compose.yml`:

```yaml
command: ["--allow-registration", "serve"]
```

**From source:**

```bash
cargo build --release -p savesync-server

./target/release/savesync-server --data ./data user add alice
./target/release/savesync-server --data ./data --bind 0.0.0.0:8787 serve

# Windows: builds if needed, generates data/admin-token.txt, starts the server
powershell -ExecutionPolicy Bypass -File deploy/start-server.ps1 -Build

# Linux/macOS
chmod +x deploy/start-server.sh
./deploy/start-server.sh --build
```

The helper scripts print the admin URL and token path. You can also pass `--admin-token <token>` manually or set `SAVESYNC_ADMIN_TOKEN`. For a systemd install, start from `deploy/savesync-server.service` and put the token in `/etc/savesync/server.env`.

The server itself speaks HTTP. For any non-local deployment, put it behind a TLS reverse proxy. `deploy/Caddyfile.example` shows a minimal Caddy configuration.

LAN helpers:

- Native server prints `LAN URL: http://<ip>:8787` at startup.
- `savesync discover` broadcasts on UDP 8788 and lists discovered servers.
- `GET /api/v1/info` is unauthenticated and returns the server name, version and registration flag (used by the GUI "Test connection" button).
- Server options: `--name "Home NAS"`, `--discovery-port 8788`, `--no-discovery`.

USB-only phone testing, without opening any firewall port:

```powershell
# Server can stay on 127.0.0.1:8787
.\deploy\adb-reverse.ps1

# In the Android app use:
# http://127.0.0.1:8787
```

`adb reverse` requires USB debugging and an authorized device. It forwards the phone's localhost port to the PC's localhost port over USB. Re-run the script after reconnecting the phone.

For wireless access without opening inbound ports, use a private tunnel such as Tailscale Serve (or another VPN/tunnel that initiates outbound connections).

### 2. Client

Build the CLI and server:

```bash
cargo build --release --workspace
```

On Windows the binaries are under `target\release\savesync.exe` and `target\release\savesync-server.exe`.

Initialize the first device:

```bash
savesync init --server https://saves.example.com --username alice
```

You will be prompted for the account password and a **sync passphrase**. The sync passphrase derives the encryption key; it is never stored. Use the same passphrase on every device.

Download the manifest and scan:

```bash
savesync discover
savesync manifest update
savesync scan --all
```

Steam libraries are detected automatically. Add other roots if needed:

```bash
savesync roots add --kind home "D:/Emulation"
savesync roots add --kind other "D:/EpicGames"
```

Sync:

```bash
savesync status
savesync sync --all
savesync backup --game "Celeste"
savesync restore --game "Celeste" --preview
```

### 3. GUI

```bash
cd apps/savesync-gui
npm install
npm run dev
```

`npm run build` produces a packaged desktop app. The GUI shares the CLI config and data directory, so either interface can be used on the same device.

The GUI supports: account init/login, unlock/lock, manifest update, root management, game scanning, backup/sync, per-game policy editing (processes, portability, config/states, excluded templates), snapshot history, file diff, restore preview/confirmation, custom games, pin/unpin, conflict branch adoption, set-head rollback, a tray icon, and optional auto-sync after a monitored game process exits. Settings and the top bar include **Scan LAN** (UDP discovery plus TCP fallback), the result list has a **Connect** button, and **Test connection** shows a network/firewall hint on failure. The sidebar has an English/简体中文 language selector.

GUI prerequisites: Rust + MSVC build tools on Windows, WebView2 runtime, and Node.js for the Tauri CLI/dev server.

### Background auto-sync resource model

Auto-sync is opt-in per monitored game (a game must have process names in its policy):

- The manifest is cached and only re-parsed when the YAML files change.
- Process detection runs every `process_poll_secs` (default 15s).
- Only **running** monitored games are considered for save comparison.
- In-game comparison runs every `save_poll_secs` (default 60s), uses the size+mtime hash cache, and skips unchanged files.
- A changed fingerprint must be observed `save_stable_polls` times (default 2) before upload, avoiding uploads while a game is mid-write.
- `auto_upload_while_playing`, `auto_sync_on_exit`, and the master `auto_sync_enabled` switch can all be turned off from Settings; manual Backup/Sync buttons always remain available.
- Per-game overrides are available in Games → Details → Edit policy.

## Android test APK

A personal-test APK is built at:

```
dist/SaveSync-android-arm64-test.apk
```

- arm64 (`aarch64`), ~22 MB
- signed with the Android **debug** certificate
- cleartext HTTP enabled for LAN testing
- package id: `dev.savesync.gui`
- SHA-256: `B7C5528C1080F09E8CEF9DC65970922010394A0A28704DB9801717F64842564D`

Install:

```bash
adb install -r dist/SaveSync-android-arm64-test.apk
```

or copy the APK to the phone and open it (allow installation from the file manager when prompted).

First launch:

1. On first launch the app shows an explanation dialog for the **All files access** permission with **Open settings** and **Later** buttons. Choose Open settings, then grant: Settings → Apps → SaveSync → Permissions → Files and media → **Allow management of all files**. This is required to read emulator/game save folders under `/storage/emulated/0` and `Android/data`. You can also grant it later; the Settings page keeps a reminder.
2. Start the server on the PC:

   ```bash
   savesync-server --data ./data --bind 0.0.0.0:8787 serve
   ```

3. In the app: Settings → Server URL = `http://<PC-LAN-IP>:8787`, then login with the same account and sync passphrase.
4. `/storage/emulated/0` is added as an Android shared-storage root automatically. If you granted file access after the first scan, run Scan again.
5. Use manual **Backup** / **Sync** on Android. Desktop-only tray and background auto-sync are intentionally disabled on mobile.
6. On phones the sidebar becomes a bottom navigation bar. Language, Lock and Logout are available in Settings → Session.
7. Custom game save paths and extra roots can be picked with **Choose folder…** instead of typing the path manually. The picker starts at `/storage/emulated/0` on Android.

Android notes:

- The app's config/state lives in app-private storage; saves are read/written in shared storage.
- Android UI is responsive for phones/tablets/landscape, with bottom navigation and window-inset padding for notches, waterdrop cutouts, status/navigation bars and the keyboard.
- **Scan LAN** uses UDP 8788 and also probes TCP 8787 on local /24 subnets, because some Android/Wi-Fi networks drop UDP broadcast.
- This APK is **not Play Store compliant** because it requests `MANAGE_EXTERNAL_STORAGE`. It is for personal sideloading/testing only.
- Scoped storage can still hide some `Android/data` folders on newer Android versions; grant All files access or use a custom root.
- The system picker fallback is available for **single files** on Android. Folder selection uses the built-in picker because Android SAF folder URIs are not ordinary filesystem paths.
- Debug signing means future upgrades must use the same signing key; uninstall if the signature differs.

Build prerequisites and command:

```bash
# JDK 17, Android SDK 36, NDK 27, Gradle 9.9.2
# AGP 9.5.2 requires Gradle >= 9.6.0; D:\gradle-9.3.1 is too old.
set ANDROID_HOME=E:\Android\Sdk
set ANDROID_SDK_ROOT=E:\Android\Sdk
set NDK_HOME=E:\Android\Sdk\ndk\27.0.12077973
set JAVA_HOME=C:\Program Files\Java\jdk-17

cd apps/savesync-gui
npx tauri android build --target aarch64 --apk --ci
```

The generated Gradle wrapper currently points to the local `D:/gradle-9.9.2/gradle-9.9.2-bin.zip` on this machine; on another machine switch it back to the official Gradle distribution URL.

## Custom games and per-game paths

Games that are not in the built-in manifest can be added with any name and one or more save paths:

```bash
savesync games add --name "My Custom Game" --path "<home>/MyGame/Saves"
savesync games add --name "Another Game" --path "D:/Saves/Another" --path "<winAppData>/Another/Saves"
```

Add paths to an existing game:

```bash
savesync games add-path --game "Celeste" --path "D:/CelesteSaves"
```

Hide a built-in path that is wrong or should be replaced:

```bash
savesync games exclude --game "Celeste" --template "<base>/Saves"
savesync games exclude --game "Celeste" --template "<base>/Saves" --undo
```

Remove custom paths or a custom game:

```bash
savesync games remove-path --game "Celeste" --template "D:/CelesteSaves"
savesync games remove --game "My Custom Game"
savesync games list --custom
```

Per-game policy:

```bash
savesync games policy --game "My Game" \
  --process MyGame.exe \
  --portability same-account \
  --include-config true
```

`--portability` values: `universal`, `same-account`, `same-machine`, `manual`.

- `same-machine` refuses to restore snapshots captured on another device.
- `same-account` warns that the store account must match (SteamID/UWP-bound saves).
- `manual` disables automatic `sync`; use `backup`/`restore` explicitly.

Custom entries are stored in `<manifest_dir>/custom.yaml` using the Ludusavi format. You can edit that file directly; the CLI/GUI will merge it with the primary and emulator manifests.

> PowerShell note: quote templates containing `<` and `>`: `--template '<base>/Saves'`.

## History, diff and safe restore

```bash
# List snapshots with file counts and sizes
savesync history --game "Celeste" --details

# Compare two versions (snapshot IDs can be shortened)
savesync diff --game "Celeste" --from 5691bd5b --to 0339461f

# Preview what a restore would do; nothing is written
savesync restore --game "Celeste" --snapshot 5691bd5b --preview

# Restore a specific version
savesync restore --game "Celeste" --snapshot 5691bd5b --yes

# Or restore the current head
savesync restore --game "Celeste"

# Roll the remote head back to an old snapshot
savesync set-head --game "Celeste" --snapshot 5691bd5b

# Keep a version across retention/prune
savesync pin --game "Celeste" --snapshot 5691bd5b
savesync pin --game "Celeste" --snapshot 5691bd5b --undo
```

`restore` behavior:

- Computes a file-level preview before writing.
- Warns when local saves have unsynced changes.
- Backs up replaced files under `<data_dir>/backups/<game>/<timestamp>/`.
- Requires `--yes` in non-interactive shells; an interactive terminal asks you to type `yes`.
- `--no-backup` disables the automatic local backup (not recommended).
- `sync` only auto-pulls when local saves are unchanged. If both sides changed, the configured conflict strategy applies.

## Configuration

Default locations (overridable with `SAVESYNC_CONFIG_DIR` and `SAVESYNC_DATA_DIR`):

| Platform | Config | Data |
|---|---|---|
| Windows | `%APPDATA%\savesync\config.json` | `%APPDATA%\savesync\` |
| Linux | `~/.config/savesync/config.json` | `~/.local/share/savesync/` |
| macOS | `~/Library/Application Support/savesync/config.json` | `~/Library/Application Support/savesync/` |

Important files:

- `config.json` — server, token, device, crypto parameters, roots, policies, mappings.
- `manifests/manifest.yaml` — primary Ludusavi manifest.
- `manifests/emulators.yaml` — bundled emulator manifest (user-editable).
- `manifests/custom.yaml` — custom games/paths.
- `state.json` — per-game sync state, content cache, file hash cache.
- `backups/` — local restore backups.

Useful config fields:

| Field | Meaning |
|---|---|
| `roots` | extra Steam/home/other/Wine roots |
| `store_user_id` | override detected Steam account ID for `userdata/<id>` |
| `include_config` | include files tagged `config` (default false) |
| `include_save_states` | include emulator save states (default false) |
| `compress` | zstd-compress content blobs before encryption (default false) |
| `strategy` | conflict strategy: `keep-both`, `newest`, `local`, `remote` |
| `backup_before_restore` | local backup before restore (default true) |
| `auto_pull` / `auto_push` | allow `sync` to download/upload automatically |
| `propagate_deletions` | allow a sync with no local saves to delete remote versions (default false) |
| `auto_sync_enabled` | master switch for the GUI background watcher (default true) |
| `auto_sync_on_exit` | sync after a configured game process exits (default true) |
| `auto_upload_while_playing` | compare saves while playing and upload changes (default true) |
| `process_poll_secs` | process detection interval (default 15) |
| `save_poll_secs` | in-game save comparison interval (default 60) |
| `save_stable_polls` | consecutive identical change checks before upload (default 2) |
| `chunk_threshold` | split files larger than this into chunks (default 8 MiB; 0 disables) |
| `chunk_size` | target chunk size (default 4 MiB) |
| `max_file_size` | skip files larger than this (default 512 MiB) |
| `games.<key>.processes` | process names that block sync and enable exit/in-game watching |
| `games.<key>.auto_sync` | per-game auto-sync override (`true`/`false`) |
| `games.<key>.auto_upload_while_playing` | per-game in-game upload override |
| `games.<key>.save_poll_secs` | per-game in-game comparison interval |
| `games.<key>.exclude_templates` | built-in path templates to ignore |
| `games.<key>.portability` | `universal`, `same_account`, `same_machine`, `manual` |
| `games.<key>.mappings` | explicit per-game path template mappings for cross-OS restores |
| `mappings.<game_key>` | same as above, keyed by game key |

Passphrase sources, in order: `SAVESYNC_PASSPHRASE`, `--passphrase-file`, interactive prompt.

## Security model

- The sync passphrase is never stored. It is stretched with Argon2id (64 MiB, 3 iterations, 1 lane, 16-byte salt).
- File contents and snapshot manifests are encrypted with XChaCha20-Poly1305.
- `game_id = HMAC(key, game_key)`, so the server cannot enumerate game names.
- Snapshot manifests contain file paths and hashes; they are encrypted. The server sees only blob IDs, sizes, timestamps, device IDs, and snapshot parent/head relationships.
- File blobs are content-addressed by `HMAC(key, SHA-256(plaintext))`; the server deduplicates per account.
- The server hashes account passwords with Argon2 and issues opaque bearer tokens (30-day expiry).
- The server never receives the passphrase or encryption key.
- Use TLS for all non-local deployments. The server does not terminate TLS itself.
- The server is designed for a trusted personal deployment. Add rate limiting and audit logging if exposed to the public internet.

### Deduplication details

```
plaintext
  └─ SHA-256 ──────────────┐
                           ▼
blob_id = HMAC(key, "content:" + sha256)
ciphertext = codec || nonce || XChaCha20-Poly1305(compressed-or-plain)
```

- `PUT /api/v1/blobs/{id}` is idempotent: an existing blob is never overwritten.
- Snapshots reference blobs through `snapshot_blobs`; the same content is stored once even if it appears in many games or versions.
- Files larger than `chunk_threshold` are split into `chunk_size` pieces; each chunk gets its own content blob, so similar large files deduplicate at block level and restore memory stays bounded.
- `savesync-server stats` shows unique blobs, references and average references per blob.
- `savesync-server gc` deletes blobs with no snapshot references after a 24-hour grace period.
- Deduplication is per account; different users have different keys and different blob IDs.
- Trade-off: the server can see that two snapshots reference the same blob (equality of identical files), but not the file name or content.

## Server administration

```bash
# Run in Docker
docker compose run --rm savesync user list
docker compose run --rm savesync user add bob
docker compose run --rm savesync user remove bob
docker compose run --rm savesync stats
docker compose run --rm savesync gc
docker compose run --rm savesync prune --keep 20

# From source
./target/release/savesync-server --data ./data user add bob
./target/release/savesync-server --data ./data stats
./target/release/savesync-server --data ./data gc
./target/release/savesync-server --data ./data prune --keep 20

# Review snapshots held for possible duplicate content
./target/release/savesync-server --data ./data review list
./target/release/savesync-server --data ./data review approve <snapshot-id>
./target/release/savesync-server --data ./data review approve <snapshot-id> --keep-head
./target/release/savesync-server --data ./data review reject <snapshot-id>
```

### Browser admin app

Start the server with `--admin-token <token>` (or `SAVESYNC_ADMIN_TOKEN`) and open `http://<server>:8787/admin`. The page shows storage stats and the pending review queue, and can approve/reject snapshots. The token is entered in the page and kept only in that browser session.

When a commit's content overlaps the current head of another game by at least half of both sides, or the content sets are identical, the snapshot is stored as `pending` and the head is not moved. This prevents a custom game B from silently duplicating game A's saves. `review approve` moves the head by default; use `--keep-head` if you only want to mark it accepted. The admin page has the same choice via a checkbox.

Server data:

- `savesync.sqlite3` — users, sessions, crypto parameters, devices, snapshots, heads, blob references.
- `blobs/<user-id>/<shard>/<blob-id>` — encrypted content and manifest blobs.

## Supported platforms and save mechanisms

- **Windows:** `%APPDATA%`, `%LOCALAPPDATA%`, `LocalLow`, Documents, Saved Games-style paths, install folders, registry keys, Steam `userdata`, Proton prefixes.
- **Linux:** XDG data/config, native Steam, Flatpak Steam/emulator paths, Wine/Proton prefixes.
- **macOS:** `~/Library/Application Support`, Steam, common emulator locations.
- **Android:** arm64 test APK; shared storage (`/storage/emulated/0`) and emulator paths via All-files access. SAF/Play-Store-friendly storage is still future work.
- **Emulators:** saves are synced by default; save states and `save-meta` are opt-in.
- **Unicode:** Chinese/Unicode titles, custom game names, save directories and file names are preserved through manifest parsing, hashing, snapshots and restore. Windows CLI/server set the console to UTF-8 on startup.
- **Steam Cloud / Epic / GOG cloud:** SaveSync does not write into store cloud state directly. If a game has store cloud saves enabled, disable the store cloud for that title or choose one authority to avoid double-sync conflicts.

## Known limitations

- Game identity is currently derived from `slugify(title)`. Renaming a custom game starts a new history. A stable game UUID is planned. Until then, uploads that reuse another game's save content are held for server-side review instead of silently duplicating history.
- SteamID/account-bound saves are not binary-patched. Use the `same-account` / `same-machine` / `manual` policies.
- Proton `*.reg` registry files are not yet imported/exported; Windows registry saves are supported.
- Pure-registry games with no file paths are not auto-detected as installed.
- Cross-OS restore is best-effort; games with different save layouts may need explicit `mappings` or `games policy`.
- Files above `chunk_threshold` are chunked; the default per-file limit is 512 MiB. Below the threshold, files are encrypted as a single blob.
- History prefix lookup searches the most recent 500 snapshots per game.
- Snapshot retention is manual: use `savesync-server prune --keep N` and pin important versions. There is no per-user automatic retention policy yet.
- The GUI is an early MVP; the CLI exposes the full feature set.
- The server has no built-in TLS, rate limiting, or password-change flow. Plain HTTP on a LAN protects save contents with E2E encryption but does not protect bearer tokens from LAN sniffing; use a trusted LAN or HTTPS.
- LAN discovery uses UDP broadcast plus a TCP `/api/v1/info` scan of local /24 subnets. Firewalls must allow TCP 8787 and UDP 8788, and Docker bridge networking may require host networking for discovery. If the phone and PC are on different subnets/VPNs, use the PC's reachable WLAN IPv4 manually.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the detailed design, protocol, save mechanism research, and optimization analysis.

## Development

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cargo fmt --all -- --check
cargo build --release --workspace
```

GUI:

```bash
cd apps/savesync-gui
npm install
npm run dev     # Tauri dev server + WebView
npm run build   # packaged app
```

Tests include unit coverage for manifest/path/glob/crypto/conflict logic and integration coverage for cross-game content deduplication, chunked upload/restore, and combined file integrity.

## Roadmap

1. Stable game IDs and history migration for renamed/custom games.
2. Per-user automatic retention policy and snapshot deletion UI (pin/prune already exist).
3. Parallel scanning, precompiled excludes, and cached path resolution.
4. Proton registry handling and registry-only game detection.
5. Android SAF/Play-Store packaging and mobile-specific UX.
6. Launcher integration and automatic sync on game launch/exit beyond configured process names.
7. Explicit cross-OS mapping wizard.
8. Server-side metadata padding/privacy improvements.
