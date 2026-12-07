# SaveSync v0.8 — First Delivery Batch

Self-hosted game-save synchronization for Windows, Linux, and Android, built against
the requirements baseline **v0.8 (development input)**.

This repository was replaced with the v0.8 implementation. The previous Rust/Tauri
prototype remains only in Git history; it is not part of the build.

## Scope of this batch

Implemented:

- Go single-process server, pure Go (`CGO_ENABLED=0`), SQLite via `modernc.org/sqlite`.
- YAML configuration + `SAVESYNC_*` environment overrides; structured `log/slog`.
- Argon2id user passwords, 256-bit CSPRNG device tokens stored as SHA-256.
- Device-token rotation and replay rejection; device_id + password re-authentication.
- Separate administrator Session Cookie channel (`HttpOnly`, `Secure` by default,
  `SameSite=Lax`), persisted in SQLite.
- One-time first-administrator bootstrap token.
- `PathConfig` + per-device path overrides, last-write-wins without 409.
- Server-side reference table (display-only), merge key `entry_id + platform`.
- Per-user/PathConfig/save_type CAS content objects, SHA-256 verification, atomic temp-file rename.
- Baseline conflict detection with 409 + conflict records.
- Operation ID table with a 7-day cleanup window.
- Version pruning (30 non-milestone versions + milestones/baseline protection).
- User archive/restore, selected PathConfig restore, token revocation and re-auth.
- Embedded administrator UI source (Vue 3 + TypeScript + Element Plus), served at `/admin`.
- OpenAPI 3.1 contract in `api/openapi.yaml`.
- Linux Docker image and Windows service/NSIS deployment assets.
- CLI test client for upload/download and atomic local replacement.

Not implemented in this batch (planned for later batches per v0.8):

- rsync block differential transfer.
- Desktop Tauri client and Flutter Android client.
- Client-side process gate and offline queue.
- Reference merging in the CLI/desktop/Android clients.
- Archive-expiry GC / Lost & found.
- mDNS/UDP LAN discovery.

## Requirements

- Go 1.25+
- Node.js 20+ and npm for the Vue admin UI
- Windows: NTFS or ReFS data directory
- Linux: ext4, Btrfs, XFS, or NTFS data directory

The server refuses to start on unsupported filesystems such as FAT32/exFAT.
It also takes an exclusive lock on the data directory to protect the SQLite
single-process constraint.

## Local development

Build the admin UI and server:

```bash
npm --prefix admin install
npm --prefix admin run build
go build -o bin/savesync-server ./cmd/savesync-server
go build -o bin/savesync-testclient ./cmd/savesync-testclient
```

Run the server locally. `Secure` cookies require HTTPS; for local HTTP only,
disable it explicitly:

```powershell
$env:SAVESYNC_ADMIN_SECURE_COOKIE = "false"
.\bin\savesync-server.exe --data-dir .\data --listen 127.0.0.1:8787 --admin-dir .\admin\dist
```

On first start, the server prints a one-time bootstrap token and writes it to
`data/initial-admin-token.txt`. Create the first administrator:

```bash
curl -X POST http://127.0.0.1:8787/api/v1/admin/bootstrap \
  -H "Content-Type: application/json" \
  -d '{"token":"<token>","username":"admin","password":"change-me-123"}'
```

The token is invalidated immediately after use. Then log in at:

```text
http://127.0.0.1:8787/admin
```

In production, keep `SAVESYNC_ADMIN_SECURE_COOKIE=true` and terminate TLS with a
reverse proxy.

## CLI test client

Create a user in the admin UI, then upload a save:

```powershell
.\bin\savesync-testclient.exe upload `
  -server http://127.0.0.1:8787 `
  -username alice -password AlicePass123! `
  -device-id device-a -device-name "Desktop A" `
  -path-config cfg-1 -display-name "Test Game" `
  -path "C:\Saves\Test" -file .\save.dat
```

Download a version on another device (uses temp file in the output directory,
SHA-256 verification, backup of an existing target, and atomic replacement):

```powershell
.\bin\savesync-testclient.exe download `
  -server http://127.0.0.1:8787 `
  -username alice -password AlicePass123! `
  -device-id device-b -device-name "Desktop B" `
  -path-config cfg-1 -save-type battery `
  -version <version-id> -out .\restored.dat
```

## Docker (Linux)

```bash
docker compose up -d --build
docker compose exec savesync cat /data/initial-admin-token.txt
```

The container runs as UID/GID `10001`, stores data in the `savesync-data` volume,
and serves the admin UI at `/admin`. Put TLS in front for production because the
default administrator cookie is `Secure`.

## Windows service

`deploy/windows/install-service.ps1` installs `SaveSync` as a native Windows service.
By default it creates a dedicated local account `SaveSyncSvc`, grants it modify
access only to the data directory, and runs the service as that account. The NSIS
installer is in `deploy/windows/savesync-server.nsi`.

```powershell
.\deploy\windows\install-service.ps1 `
  -InstallDir "C:\Program Files\SaveSync" `
  -AdminDir "C:\Program Files\SaveSync\admin\dist" `
  -DataDir "C:\ProgramData\SaveSync\data"
```

## Configuration

Copy `config.example.yaml` and override with environment variables. Important keys:

| Key | Environment | Default |
|---|---|---|
| `server.listen` | `SAVESYNC_LISTEN` | `0.0.0.0:8787` |
| `storage.data_dir` | `SAVESYNC_DATA_DIR` | `./data` |
| `database.dsn` | `SAVESYNC_DB_DSN` | `./data/savesync.db` |
| `storage.cas_dir` | `SAVESYNC_CAS_DIR` | `./data/cas` |
| `server.admin_dir` | `SAVESYNC_ADMIN_DIR` | `./admin/dist` |
| `auth.secure_cookie` | `SAVESYNC_ADMIN_SECURE_COOKIE` | `true` |
| `sync.idempotency_days` | `SAVESYNC_IDEMPOTENCY_DAYS` | `7` |
| `sync.history_versions` | `SAVESYNC_HISTORY_VERSIONS` | `30` |

## Encryption and transport\n\nSaveSync v0.8 intentionally does **not** implement E2EE. In transit, use HTTPS via a reverse proxy. At rest, rely on the host data directory/volume encryption and filesystem ACLs. Content SHA-256 integrity is verified on upload and download.\n\n## Safety properties

- Temporary files are created in the target CAS directory, then SHA-256 verified
  and atomically renamed.
- A stale synchronization baseline with different content creates a conflict and
  returns 409; it never silently overwrites.
- Archive/restore revokes device tokens; a device must re-authenticate with
  `device_id` + user password.
- User data is scoped by `user_id`; CAS objects are scoped by
  `user_id + path_config_id + save_type + content_hash`.
- Administrator and device authentication are separate channels.
- Reference entries are display-only and never auto-write `PathConfig`.

## Tests

```bash
go test ./...
go vet ./...
npm --prefix admin run build
```

The HTTP integration test covers bootstrap, admin login, user creation, device
login, PathConfig creation, content upload, version commit, second-device login,
baseline conflict, archive, restore, and re-authentication.
