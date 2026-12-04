use crate::state::AppState;
use savesync_core::capture::capture_game;
use savesync_core::config::{self, AppConfig, GamePolicy, Portability, RootConfig, RootKind};
use savesync_core::crypto::CryptoKey;
use savesync_core::custom;
use savesync_core::manifest::{Manifest, PRIMARY_MANIFEST_URL};
use savesync_core::model::{GameEntry, RegisterDeviceRequest, SnapshotMeta};
use savesync_core::path_resolver::SharedDirs;
use savesync_core::remote::{HttpRemote, Remote};
use savesync_core::scan::{self, ScanOptions, ScannedGame};
use savesync_core::state::{LocalState, StateLock};
use savesync_core::sync::{
    self, BackupReport, RestoreOptions, RestorePreview, RestoreReport, SnapshotDiff, SyncAction,
    SyncReport,
};
use savesync_core::util::{atomic_write, now_rfc3339, slugify};
use serde::Serialize;
use std::io::Read;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct StatusResponse {
    pub configured: bool,
    pub logged_in: bool,
    pub has_crypto: bool,
    pub unlocked: bool,
    pub server: Option<String>,
    pub username: Option<String>,
    pub auto_sync_on_exit: bool,
    pub auto_sync_enabled: bool,
    pub auto_upload_while_playing: bool,
    pub process_poll_secs: u64,
    pub save_poll_secs: u64,
    pub save_stable_polls: u32,
    pub device_id: String,
    pub device_name: String,
    pub config_path: String,
    pub manifest_dir: String,
    pub manifest_present: bool,
}

#[derive(Serialize)]
pub struct ServerTest {
    pub url: String,
    pub name: String,
    pub version: String,
    pub registration_enabled: bool,
    pub latency_ms: u128,
}

#[derive(serde::Deserialize)]
struct RemoteServerInfo {
    name: String,
    version: String,
    registration_enabled: bool,
}

#[derive(Serialize)]
pub struct GameSummary {
    pub key: String,
    pub name: String,
    pub files: usize,
    pub bytes: u64,
    pub store: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
pub struct GameFileInfo {
    pub template: String,
    pub relative: String,
    pub abs_path: String,
    pub tags: Vec<String>,
}

#[derive(Serialize)]
pub struct GameDetails {
    pub key: String,
    pub name: String,
    pub installed: bool,
    pub custom: bool,
    pub paths: Vec<String>,
    pub files: Vec<GameFileInfo>,
    pub policy: GamePolicy,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
pub struct HistoryEntry {
    pub meta: SnapshotMeta,
    pub files: Option<usize>,
    pub bytes: Option<u64>,
    pub os: Option<String>,
    pub registry: Option<usize>,
}

#[derive(Serialize)]
pub struct CustomGameView {
    pub key: String,
    pub name: String,
    pub paths: Vec<String>,
}

#[derive(Serialize)]
pub struct ManifestUpdateResponse {
    pub updated: bool,
    pub games: usize,
    pub bytes: u64,
    pub etag: Option<String>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn cfg_snapshot(state: &AppState) -> AppConfig {
    state.cfg.lock().expect("config lock").clone()
}

fn status_from(state: &AppState) -> StatusResponse {
    let cfg = state.cfg.lock().expect("config lock");
    let unlocked = state.key.lock().expect("key lock").is_some();
    let manifest_dir = config::manifest_dir();
    StatusResponse {
        configured: cfg.server_url.is_some() && cfg.token.is_some(),
        logged_in: cfg.token.is_some(),
        has_crypto: cfg.crypto.is_some(),
        unlocked,
        server: cfg.server_url.clone(),
        username: cfg.username.clone(),
        auto_sync_on_exit: cfg.auto_sync_on_exit,
        auto_sync_enabled: cfg.auto_sync_enabled,
        auto_upload_while_playing: cfg.auto_upload_while_playing,
        process_poll_secs: cfg.process_poll_secs,
        save_poll_secs: cfg.save_poll_secs,
        save_stable_polls: cfg.save_stable_polls,
        device_id: cfg.device_id.clone(),
        device_name: cfg.device_name.clone(),
        config_path: state.cfg_path.to_string_lossy().into_owned(),
        manifest_dir: manifest_dir.to_string_lossy().into_owned(),
        manifest_present: manifest_dir.join("manifest.yaml").exists(),
    }
}

fn get_key(state: &AppState) -> Result<CryptoKey, String> {
    state
        .key
        .lock()
        .expect("key lock")
        .clone()
        .ok_or_else(|| "SaveSync is locked; enter the sync passphrase first".to_string())
}

fn load_manifest() -> Result<Manifest, String> {
    let dir = config::manifest_dir();
    if !dir.exists() {
        return Err("manifest directory missing; run `manifest update` first".to_string());
    }
    Manifest::load_dir(&dir).map_err(err)
}

fn remote_from(cfg: &AppConfig) -> Result<HttpRemote, String> {
    let server = cfg
        .server_url
        .as_deref()
        .ok_or_else(|| "server URL is not configured".to_string())?;
    let token = cfg
        .token
        .clone()
        .ok_or_else(|| "not logged in".to_string())?;
    HttpRemote::new(server, Some(token)).map_err(err)
}

fn find_game(manifest: &Manifest, query: &str) -> Result<(String, GameEntry), String> {
    manifest
        .find(query)
        .ok_or_else(|| format!("game not found in manifest: {query}"))
}

fn summary(scanned: &ScannedGame) -> GameSummary {
    GameSummary {
        key: scanned.game_key.clone(),
        name: scanned.game_name.clone(),
        files: scanned.files.len() + scanned.dirs.len(),
        bytes: scanned.total_bytes(),
        store: scanned.source_store.clone(),
        warnings: scanned.warnings.clone(),
    }
}

fn resolve_snapshot_id(remote: &dyn Remote, game_id: &str, input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("empty snapshot id".to_string());
    }
    if input.len() >= 36 {
        return Ok(input.to_string());
    }
    let snapshots = remote.list_snapshots(game_id, 500).map_err(err)?;
    let matches: Vec<_> = snapshots
        .iter()
        .filter(|snapshot| snapshot.id.starts_with(input))
        .collect();
    match matches.len() {
        0 => Err(format!("snapshot not found: {input}")),
        1 => Ok(matches[0].id.clone()),
        _ => Err(format!("snapshot prefix {input} is ambiguous")),
    }
}

fn parse_root_kind(value: &str) -> Result<RootKind, String> {
    match value {
        "steam" => Ok(RootKind::Steam),
        "other" => Ok(RootKind::Other),
        "wine" => Ok(RootKind::Wine),
        "home" => Ok(RootKind::Home),
        "android_shared" | "android-shared" => Ok(RootKind::AndroidShared),
        other => Err(format!("unknown root kind: {other}")),
    }
}

fn parse_portability(value: &str) -> Result<Portability, String> {
    match value {
        "universal" => Ok(Portability::Universal),
        "same_account" | "same-account" => Ok(Portability::SameAccount),
        "same_machine" | "same-machine" => Ok(Portability::SameMachine),
        "manual" => Ok(Portability::Manual),
        other => Err(format!("unknown portability: {other}")),
    }
}

fn apply_new_session(
    state: &AppState,
    cfg: AppConfig,
    key: CryptoKey,
) -> Result<StatusResponse, String> {
    cfg.save(&state.cfg_path).map_err(err)?;
    *state.cfg.lock().expect("config lock") = cfg;
    *state.key.lock().expect("key lock") = Some(key);
    Ok(status_from(state))
}

// ---------------------------------------------------------------------------
// Session / account
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn app_status(state: State<'_, AppState>) -> StatusResponse {
    status_from(state.inner())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn discover_servers(
    timeout_ms: u64,
) -> Result<Vec<savesync_core::discovery::DiscoveredServer>, String> {
    let timeout = Duration::from_millis(timeout_ms.clamp(300, 10_000));
    tauri::async_runtime::spawn_blocking(move || {
        savesync_core::discovery::discover(
            timeout,
            savesync_core::discovery::DEFAULT_DISCOVERY_PORT,
        )
        .map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn scan_lan(
    timeout_ms: u64,
) -> Result<savesync_core::discovery::LanScanResult, String> {
    let timeout = Duration::from_millis(timeout_ms.clamp(800, 10_000));
    tauri::async_runtime::spawn_blocking(move || {
        savesync_core::discovery::scan_lan(
            timeout,
            savesync_core::discovery::DEFAULT_DISCOVERY_PORT,
        )
        .map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn test_server(url: String) -> Result<ServerTest, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<ServerTest, String> {
        let base = config::resolve_server_url(&url);
        config::check_server_url(&base).map_err(err)?;
        let started = Instant::now();
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(err)?;
        let response = client
            .get(format!("{base}/api/v1/info"))
            .send()
            .map_err(|error| {
                format!(
                    "Cannot reach {base}: {error}. Check that the server is running with \
                     --bind 0.0.0.0:8787, the phone and PC are on the same Wi-Fi, and Windows \
                     Firewall allows TCP 8787 and UDP 8788."
                )
            })?;
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let info: RemoteServerInfo = response.json().map_err(err)?;
        Ok(ServerTest {
            url: base,
            name: info.name,
            version: info.version,
            registration_enabled: info.registration_enabled,
            latency_ms: started.elapsed().as_millis(),
        })
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub fn unlock(state: State<'_, AppState>, passphrase: String) -> Result<StatusResponse, String> {
    let cfg = cfg_snapshot(state.inner());
    let params = cfg
        .crypto
        .as_ref()
        .ok_or_else(|| "no encryption parameters; run init/login first".to_string())?;
    let key = CryptoKey::derive(&passphrase, params).map_err(err)?;
    if !key.verify(params) {
        return Err("wrong sync passphrase".to_string());
    }
    *state.key.lock().expect("key lock") = Some(key);
    Ok(status_from(state.inner()))
}

#[tauri::command]
pub fn lock(state: State<'_, AppState>) -> StatusResponse {
    *state.key.lock().expect("key lock") = None;
    status_from(state.inner())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn init_account(
    state: State<'_, AppState>,
    server: String,
    username: String,
    password: String,
    passphrase: String,
    device_name: Option<String>,
) -> Result<StatusResponse, String> {
    let cfg_path = state.cfg_path.clone();
    let mut cfg = cfg_snapshot(state.inner());
    let device_name = device_name.unwrap_or_else(|| cfg.device_name.clone());
    let (cfg, key) =
        tauri::async_runtime::spawn_blocking(move || -> Result<(AppConfig, CryptoKey), String> {
            config::ensure_dirs().map_err(err)?;
            let server = config::resolve_server_url(&server);
            config::check_server_url(&server).map_err(err)?;
            cfg.server_url = Some(server.clone());
            cfg.username = Some(username.clone());
            cfg.device_name = device_name;

            let public = HttpRemote::new(&server, None).map_err(err)?;
            let _ = public.register(&username, &password);
            let login = public.login(&username, &password).map_err(err)?;
            let authed = HttpRemote::new(&server, Some(login.token.clone())).map_err(err)?;
            let key = if let Some(params) = authed.get_crypto().map_err(err)? {
                let key = CryptoKey::derive(&passphrase, &params).map_err(err)?;
                if !key.verify(&params) {
                    return Err("that passphrase does not match this account".to_string());
                }
                cfg.crypto = Some(params);
                key
            } else {
                let (params, key) = CryptoKey::new_params(&passphrase).map_err(err)?;
                authed.put_crypto(&params).map_err(err)?;
                cfg.crypto = Some(params);
                key
            };
            let device = authed
                .register_device(&RegisterDeviceRequest {
                    name: cfg.device_name.clone(),
                    id: Some(cfg.device_id.clone()),
                })
                .map_err(err)?;
            cfg.device_id = device.id;
            cfg.token = Some(login.token);
            cfg.user_id = Some(login.user_id);
            cfg.username = Some(login.username);
            cfg = cfg.with_detected_roots();
            cfg.save(&cfg_path).map_err(err)?;
            Manifest::install_bundled_emulators(&config::manifest_dir()).map_err(err)?;
            Ok((cfg, key))
        })
        .await
        .map_err(err)??;
    apply_new_session(state.inner(), cfg, key)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn login(
    state: State<'_, AppState>,
    server: String,
    username: String,
    password: String,
    passphrase: String,
    device_name: Option<String>,
) -> Result<StatusResponse, String> {
    let cfg_path = state.cfg_path.clone();
    let mut cfg = cfg_snapshot(state.inner());
    let device_name = device_name.unwrap_or_else(|| cfg.device_name.clone());
    let (cfg, key) =
        tauri::async_runtime::spawn_blocking(move || -> Result<(AppConfig, CryptoKey), String> {
            config::ensure_dirs().map_err(err)?;
            let server = config::resolve_server_url(&server);
            config::check_server_url(&server).map_err(err)?;

            let public = HttpRemote::new(&server, None).map_err(err)?;
            let login = public.login(&username, &password).map_err(err)?;
            let authed = HttpRemote::new(&server, Some(login.token.clone())).map_err(err)?;
            let params = authed.get_crypto().map_err(err)?.ok_or_else(|| {
                "this account has no encryption parameters; run init on the first device"
                    .to_string()
            })?;
            let key = CryptoKey::derive(&passphrase, &params).map_err(err)?;
            if !key.verify(&params) {
                return Err("wrong sync passphrase".to_string());
            }
            cfg.device_name = device_name;
            let device = authed
                .register_device(&RegisterDeviceRequest {
                    name: cfg.device_name.clone(),
                    id: Some(cfg.device_id.clone()),
                })
                .map_err(err)?;
            cfg.server_url = Some(server);
            cfg.username = Some(login.username);
            cfg.user_id = Some(login.user_id);
            cfg.token = Some(login.token);
            cfg.crypto = Some(params);
            cfg.device_id = device.id;
            cfg = cfg.with_detected_roots();
            cfg.save(&cfg_path).map_err(err)?;
            Manifest::install_bundled_emulators(&config::manifest_dir()).map_err(err)?;
            Ok((cfg, key))
        })
        .await
        .map_err(err)??;
    apply_new_session(state.inner(), cfg, key)
}

#[tauri::command(rename_all = "snake_case")]
pub fn set_auto_sync(state: State<'_, AppState>, enabled: bool) -> Result<StatusResponse, String> {
    let mut cfg = cfg_snapshot(state.inner());
    cfg.auto_sync_on_exit = enabled;
    cfg.save(&state.cfg_path).map_err(err)?;
    *state.cfg.lock().expect("config lock") = cfg;
    Ok(status_from(state.inner()))
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "snake_case")]
pub fn set_auto_sync_settings(
    state: State<'_, AppState>,
    enabled: bool,
    on_exit: bool,
    while_playing: bool,
    process_poll_secs: u64,
    save_poll_secs: u64,
    stable_polls: u32,
) -> Result<StatusResponse, String> {
    let mut cfg = cfg_snapshot(state.inner());
    cfg.auto_sync_enabled = enabled;
    cfg.auto_sync_on_exit = on_exit;
    cfg.auto_upload_while_playing = while_playing;
    cfg.process_poll_secs = process_poll_secs.clamp(5, 3600);
    cfg.save_poll_secs = save_poll_secs.clamp(10, 86_400);
    cfg.save_stable_polls = stable_polls.clamp(1, 10);
    cfg.save(&state.cfg_path).map_err(err)?;
    *state.cfg.lock().expect("config lock") = cfg;
    Ok(status_from(state.inner()))
}

#[tauri::command]
pub fn logout(state: State<'_, AppState>) -> Result<StatusResponse, String> {
    let mut cfg = cfg_snapshot(state.inner());
    cfg.token = None;
    cfg.save(&state.cfg_path).map_err(err)?;
    *state.cfg.lock().expect("config lock") = cfg;
    *state.key.lock().expect("key lock") = None;
    Ok(status_from(state.inner()))
}

// ---------------------------------------------------------------------------
// Manifest / roots
// ---------------------------------------------------------------------------

const MANIFEST_MIRROR_URL: &str =
    "https://cdn.jsdelivr.net/gh/mtkennerly/ludusavi-manifest@data/data/manifest.yaml";

#[derive(Serialize)]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
}

#[derive(Serialize)]
pub struct DirectoryListing {
    pub current: String,
    pub parent: Option<String>,
    pub directories: Vec<DirectoryEntry>,
    pub files: Vec<DirectoryEntry>,
}

#[tauri::command(rename_all = "snake_case")]
pub async fn list_directories(path: Option<String>) -> Result<DirectoryListing, String> {
    tauri::async_runtime::spawn_blocking(move || -> Result<DirectoryListing, String> {
        let start = path
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(default_directory);
        let current = std::path::absolute(&start)
            .map_err(|error| format!("cannot open {start}: {error}"))?;
        if !current.is_dir() {
            return Err(format!("not a directory: {}", current.display()));
        }
        let parent = current.parent().map(|value| value.to_path_buf());
        let mut directories = Vec::new();
        let mut files = Vec::new();
        let entries =
            std::fs::read_dir(&current).map_err(|error| format!("cannot list directories: {error}"))?;
        for entry in entries.flatten().take(4000) {
            let entry_path = entry.path();
            let Ok(metadata) = std::fs::metadata(&entry_path) else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            if metadata.is_dir() {
                directories.push(DirectoryEntry {
                    name,
                    path: entry_path.to_string_lossy().to_string(),
                    size: 0,
                });
            } else if metadata.is_file() {
                files.push(DirectoryEntry {
                    name,
                    path: entry_path.to_string_lossy().to_string(),
                    size: metadata.len(),
                });
            }
        }
        directories.sort_by_key(|entry| entry.name.to_lowercase());
        files.sort_by_key(|entry| entry.name.to_lowercase());
        Ok(DirectoryListing {
            current: current.to_string_lossy().to_string(),
            parent: parent
                .filter(|value| value != &current)
                .map(|value| value.to_string_lossy().to_string()),
            directories,
            files,
        })
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pick_system_path(
    app: AppHandle,
    directory: bool,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let picked = if directory {
        #[cfg(desktop)]
        {
            app.dialog().file().blocking_pick_folder()
        }
        #[cfg(not(desktop))]
        {
            return Err(
                "System folder picker is not available on this platform; use the built-in picker."
                    .to_string(),
            );
        }
    } else {
        app.dialog().file().blocking_pick_file()
    };
    Ok(picked.map(|path| normalize_picked_path(&path.to_string())))
}

fn normalize_picked_path(raw: &str) -> String {
    if let Some(path) = content_uri_to_path(raw) {
        return path;
    }
    if let Some(path) = raw.strip_prefix("file://") {
        return percent_decode(path);
    }
    raw.to_string()
}

fn content_uri_to_path(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix("content://")?;
    let (_, document) = rest.split_once('/')?;
    let document = document
        .strip_prefix("tree/")
        .or_else(|| document.strip_prefix("document/"))
        .unwrap_or(document);
    let decoded = percent_decode(document);
    if let Some(path) = decoded.strip_prefix("primary:") {
        return Some(format!("/storage/emulated/0/{path}"));
    }
    if let Some(path) = decoded.strip_prefix("home:") {
        return Some(format!("/storage/emulated/0/Documents/{path}"));
    }
    if let Some(path) = decoded.strip_prefix("raw:") {
        return Some(path.to_string());
    }
    if let Some((volume, path)) = decoded.split_once(':') {
        if volume.len() >= 4
            && volume
                .chars()
                .all(|ch| ch.is_ascii_hexdigit() || ch == '-')
        {
            return Some(format!("/storage/{volume}/{path}"));
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &value[index + 1..index + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                output.push(byte);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).to_string()
}

fn default_directory() -> String {
    if cfg!(target_os = "android") {
        return "/storage/emulated/0".to_string();
    }
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn manifest_update(
    state: State<'_, AppState>,
    app: AppHandle,
    url: Option<String>,
) -> Result<ManifestUpdateResponse, String> {
    let cfg_path = state.cfg_path.clone();
    let mut cfg = cfg_snapshot(state.inner());
    let (response, updated_cfg) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(ManifestUpdateResponse, AppConfig), String> {
            config::ensure_dirs().map_err(err)?;
            Manifest::install_bundled_emulators(&config::manifest_dir()).map_err(err)?;
            let primary = url
                .or_else(|| cfg.manifest_url.clone())
                .unwrap_or_else(|| PRIMARY_MANIFEST_URL.to_string());
            if cfg.manifest_url.as_deref() != Some(primary.as_str()) {
                cfg.manifest_etag = None;
            }
            let target = config::manifest_dir().join("manifest.yaml");
            let client = reqwest::blocking::Client::builder()
                .user_agent(format!("savesync-gui/{}", savesync_core::VERSION))
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(err)?;

            let is_primary = primary == PRIMARY_MANIFEST_URL
                || primary.contains("raw.githubusercontent.com");
            let is_mirror = primary == MANIFEST_MIRROR_URL;
            let mut candidates = vec![primary.clone()];
            if is_primary {
                candidates.push(MANIFEST_MIRROR_URL.to_string());
            } else if is_mirror {
                candidates.push(PRIMARY_MANIFEST_URL.to_string());
            }

            let mut last_error = String::new();
            for (index, candidate) in candidates.iter().enumerate() {
                let _ = app.emit(
                    "manifest-progress",
                    serde_json::json!({
                        "phase": "trying",
                        "url": candidate,
                        "attempt": index + 1,
                    }),
                );
                let mut request = client.get(candidate);
                if index == 0 {
                    if let Some(etag) = &cfg.manifest_etag {
                        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
                    }
                }
                let mut response = match request.send() {
                    Ok(response) => response,
                    Err(error) => {
                        last_error = error.to_string();
                        let _ = app.emit(
                            "manifest-progress",
                            serde_json::json!({
                                "phase": "error",
                                "url": candidate,
                                "message": last_error,
                            }),
                        );
                        continue;
                    }
                };
                if index == 0 && response.status() == reqwest::StatusCode::NOT_MODIFIED {
                    let _ = app.emit(
                        "manifest-progress",
                        serde_json::json!({"phase": "done", "bytes": 0}),
                    );
                    return Ok((
                        ManifestUpdateResponse {
                            updated: false,
                            games: 0,
                            bytes: 0,
                            etag: cfg.manifest_etag.clone(),
                        },
                        cfg,
                    ));
                }
                if !response.status().is_success() {
                    last_error = format!("HTTP {}", response.status());
                    let _ = app.emit(
                        "manifest-progress",
                        serde_json::json!({
                            "phase": "error",
                            "url": candidate,
                            "message": last_error,
                        }),
                    );
                    continue;
                }
                let etag = response
                    .headers()
                    .get(reqwest::header::ETAG)
                    .and_then(|value| value.to_str().ok())
                    .map(|value| value.to_string());
                let total = response.content_length().unwrap_or(0);
                let mut bytes = Vec::with_capacity(total.min(32 * 1024 * 1024) as usize);
                let mut downloaded = 0u64;
                let mut buffer = [0u8; 64 * 1024];
                let mut read_failed = false;
                loop {
                    match response.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(size) => {
                            bytes.extend_from_slice(&buffer[..size]);
                            downloaded += size as u64;
                            if downloaded % (256 * 1024) < size as u64 {
                                let _ = app.emit(
                                    "manifest-progress",
                                    serde_json::json!({
                                        "phase": "progress",
                                        "url": candidate,
                                        "downloaded": downloaded,
                                        "total": total,
                                    }),
                                );
                            }
                        }
                        Err(error) => {
                            last_error = error.to_string();
                            read_failed = true;
                            let _ = app.emit(
                                "manifest-progress",
                                serde_json::json!({
                                    "phase": "error",
                                    "url": candidate,
                                    "message": last_error,
                                }),
                            );
                            break;
                        }
                    }
                }
                if read_failed || bytes.is_empty() {
                    continue;
                }
                let parsed = match std::str::from_utf8(&bytes)
                    .map_err(|error| format!("manifest is not UTF-8: {error}"))
                    .and_then(|text| {
                        Manifest::parse(text).map_err(|error| format!("invalid manifest: {error}"))
                    }) {
                    Ok(parsed) => parsed,
                    Err(error) => {
                        last_error = error;
                        let _ = app.emit(
                            "manifest-progress",
                            serde_json::json!({
                                "phase": "error",
                                "url": candidate,
                                "message": last_error,
                            }),
                        );
                        continue;
                    }
                };
                atomic_write(&target, &bytes).map_err(err)?;
                cfg.manifest_url = Some(candidate.clone());
                cfg.manifest_etag = etag.clone();
                cfg.manifest_updated_at = Some(now_rfc3339());
                cfg.save(&cfg_path).map_err(err)?;
                let _ = app.emit(
                    "manifest-progress",
                    serde_json::json!({"phase": "done", "bytes": bytes.len()}),
                );
                return Ok((
                    ManifestUpdateResponse {
                        updated: true,
                        games: parsed.len(),
                        bytes: bytes.len() as u64,
                        etag,
                    },
                    cfg,
                ));
            }
            Err(if last_error.is_empty() {
                "manifest download failed".to_string()
            } else {
                last_error
            })
        },
    )
    .await
    .map_err(err)??;
    *state.cfg.lock().expect("config lock") = updated_cfg;
    Ok(response)
}

#[tauri::command]
pub fn list_roots(state: State<'_, AppState>) -> Vec<RootConfig> {
    cfg_snapshot(state.inner()).roots
}

#[tauri::command(rename_all = "snake_case")]
pub fn add_root(
    state: State<'_, AppState>,
    kind: String,
    path: String,
    store: Option<String>,
) -> Result<Vec<RootConfig>, String> {
    let path = path.trim().to_string();
    if path.is_empty() {
        return Err("root path is empty".to_string());
    }
    let kind = parse_root_kind(&kind)?;
    let mut cfg = cfg_snapshot(state.inner());
    if !cfg
        .roots
        .iter()
        .any(|root| root.kind == kind && root.path.eq_ignore_ascii_case(&path))
    {
        cfg.roots.push(RootConfig { kind, path, store });
    }
    cfg.save(&state.cfg_path).map_err(err)?;
    let roots = cfg.roots.clone();
    *state.cfg.lock().expect("config lock") = cfg;
    Ok(roots)
}

#[tauri::command(rename_all = "snake_case")]
pub fn remove_root(state: State<'_, AppState>, path: String) -> Result<Vec<RootConfig>, String> {
    let mut cfg = cfg_snapshot(state.inner());
    cfg.roots
        .retain(|root| !root.path.eq_ignore_ascii_case(&path));
    cfg.save(&state.cfg_path).map_err(err)?;
    let roots = cfg.roots.clone();
    *state.cfg.lock().expect("config lock") = cfg;
    Ok(roots)
}

// ---------------------------------------------------------------------------
// Scan / backup / sync
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn scan_games(state: State<'_, AppState>) -> Result<Vec<GameSummary>, String> {
    let cfg = cfg_snapshot(state.inner());
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<GameSummary>, String> {
        let _guard = lock.lock().map_err(err)?;
        let manifest = load_manifest()?;
        let shared = SharedDirs::new(&cfg);
        let options = ScanOptions::from_config(&cfg, "global");
        Ok(scan::scan_all(&cfg, &shared, &manifest, &options)
            .iter()
            .map(summary)
            .collect())
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn game_details(state: State<'_, AppState>, game: String) -> Result<GameDetails, String> {
    let cfg = cfg_snapshot(state.inner());
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<GameDetails, String> {
        let _guard = lock.lock().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, entry) = find_game(&manifest, &game)?;
        let key = slugify(&name);
        let shared = SharedDirs::new(&cfg);
        let options = ScanOptions::from_config(&cfg, &key);
        let scanned = scan::scan_game(&cfg, &shared, &key, &name, &entry, &options).map_err(err)?;
        let custom = custom::load_custom()
            .map(|c| c.contains_key(&name))
            .unwrap_or(false);
        Ok(GameDetails {
            key: key.clone(),
            name,
            installed: scanned.is_installed(),
            custom,
            paths: entry.files.keys().cloned().collect(),
            files: scanned
                .files
                .iter()
                .map(|file| GameFileInfo {
                    template: file.template.clone(),
                    relative: file.relative.clone(),
                    abs_path: file.abs_path.to_string_lossy().into_owned(),
                    tags: file.tags.clone(),
                })
                .collect(),
            policy: cfg.policy(&key),
            warnings: scanned.warnings,
        })
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn backup_game(state: State<'_, AppState>, game: String) -> Result<BackupReport, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<BackupReport, String> {
        let _guard = lock.lock().map_err(err)?;
        let _file_lock = StateLock::acquire().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, entry) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        savesync_core::process::ensure_game_not_running(&cfg, &game_key, &name).map_err(err)?;
        let shared = SharedDirs::new(&cfg);
        let options = ScanOptions::from_config(&cfg, &game_key);
        let scanned =
            scan::scan_game(&cfg, &shared, &game_key, &name, &entry, &options).map_err(err)?;
        let mut local_state = LocalState::load().map_err(err)?;
        let captured = capture_game(&scanned, &options, &mut local_state).map_err(err)?;
        let remote = remote_from(&cfg)?;
        let gid = key.game_id(&game_key);
        let head = remote.head(&gid).map_err(err)?;
        sync::upload_snapshot(
            &cfg,
            &key,
            &remote,
            &mut local_state,
            &captured,
            head.map(|h| h.id),
            false,
            false,
            Some("GUI backup".to_string()),
        )
        .map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub async fn sync_all(state: State<'_, AppState>) -> Result<Vec<SyncReport>, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<SyncReport>, String> {
        let _guard = lock.lock().map_err(err)?;
        let _file_lock = StateLock::acquire().map_err(err)?;
        let manifest = load_manifest()?;
        let shared = SharedDirs::new(&cfg);
        let options = ScanOptions::from_config(&cfg, "global");
        let games = scan::scan_all(&cfg, &shared, &manifest, &options);
        let mut local_state = LocalState::load().map_err(err)?;
        let remote = remote_from(&cfg)?;
        let mut reports = Vec::new();
        for scanned in &games {
            let result = (|| -> Result<SyncReport, String> {
                savesync_core::process::ensure_game_not_running(
                    &cfg,
                    &scanned.game_key,
                    &scanned.game_name,
                )
                .map_err(err)?;
                let options = ScanOptions::from_config(&cfg, &scanned.game_key);
                sync::sync_game(
                    &cfg,
                    &key,
                    &remote,
                    &mut local_state,
                    &shared,
                    &manifest,
                    scanned,
                    &options,
                    cfg.strategy,
                    false,
                )
                .map_err(err)
            })();
            match result {
                Ok(report) => reports.push(report),
                Err(err) => reports.push(SyncReport {
                    game_key: scanned.game_key.clone(),
                    game_name: scanned.game_name.clone(),
                    action: SyncAction::Noop,
                    local_fingerprint: String::new(),
                    remote_head_before: None,
                    remote_head_after: None,
                    snapshot_id: None,
                    message: format!("error: {err}"),
                }),
            }
        }
        Ok(reports)
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn sync_game(state: State<'_, AppState>, game: String) -> Result<SyncReport, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<SyncReport, String> {
        let _guard = lock.lock().map_err(err)?;
        let _file_lock = StateLock::acquire().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, entry) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        savesync_core::process::ensure_game_not_running(&cfg, &game_key, &name).map_err(err)?;
        let shared = SharedDirs::new(&cfg);
        let options = ScanOptions::from_config(&cfg, &game_key);
        let scanned =
            scan::scan_game(&cfg, &shared, &game_key, &name, &entry, &options).map_err(err)?;
        let mut local_state = LocalState::load().map_err(err)?;
        let remote = remote_from(&cfg)?;
        sync::sync_game(
            &cfg,
            &key,
            &remote,
            &mut local_state,
            &shared,
            &manifest,
            &scanned,
            &options,
            cfg.strategy,
            false,
        )
        .map_err(err)
    })
    .await
    .map_err(err)?
}

// ---------------------------------------------------------------------------
// History / restore
// ---------------------------------------------------------------------------

#[tauri::command(rename_all = "snake_case")]
pub async fn history(
    state: State<'_, AppState>,
    game: String,
    limit: usize,
    details: bool,
) -> Result<Vec<HistoryEntry>, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Vec<HistoryEntry>, String> {
        let _guard = lock.lock().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, _) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        let gid = key.game_id(&game_key);
        let remote = remote_from(&cfg)?;
        let snapshots = remote.list_snapshots(&gid, limit).map_err(err)?;
        let mut out = Vec::new();
        for meta in snapshots {
            let mut files = None;
            let mut bytes = None;
            let mut os = None;
            let mut registry = None;
            if details {
                if let Ok(snapshot) = sync::fetch_snapshot_manifest(&cfg, &key, &remote, &meta) {
                    files = Some(snapshot.files.len());
                    bytes = Some(snapshot.files.iter().map(|f| f.size).sum());
                    os = Some(snapshot.os);
                    registry = Some(snapshot.registry.len());
                }
            }
            out.push(HistoryEntry {
                meta,
                files,
                bytes,
                os,
                registry,
            });
        }
        Ok(out)
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn preview_restore(
    state: State<'_, AppState>,
    game: String,
    snapshot: Option<String>,
) -> Result<RestorePreview, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<RestorePreview, String> {
        let _guard = lock.lock().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, _) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        let shared = SharedDirs::new(&cfg);
        let remote = remote_from(&cfg)?;
        sync::preview_restore(
            &cfg,
            &key,
            &remote,
            &shared,
            &manifest,
            &game_key,
            snapshot.as_deref(),
            false,
        )
        .map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn restore_game(
    state: State<'_, AppState>,
    game: String,
    snapshot: Option<String>,
    backup: bool,
) -> Result<RestoreReport, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<RestoreReport, String> {
        let _guard = lock.lock().map_err(err)?;
        let _file_lock = StateLock::acquire().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, _) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        savesync_core::process::ensure_game_not_running(&cfg, &game_key, &name).map_err(err)?;
        let shared = SharedDirs::new(&cfg);
        let mut local_state = LocalState::load().map_err(err)?;
        let remote = remote_from(&cfg)?;
        sync::restore_snapshot(
            &cfg,
            &key,
            &remote,
            &mut local_state,
            &shared,
            &manifest,
            &game_key,
            snapshot.as_deref(),
            &RestoreOptions {
                backup,
                dry_run: false,
                require_all: false,
            },
        )
        .map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn diff(
    state: State<'_, AppState>,
    game: String,
    from: String,
    to: Option<String>,
) -> Result<SnapshotDiff, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<SnapshotDiff, String> {
        let _guard = lock.lock().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, _) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        let gid = key.game_id(&game_key);
        let remote = remote_from(&cfg)?;
        let from = resolve_snapshot_id(&remote, &gid, &from)?;
        let from_meta = remote.get_snapshot(&from).map_err(err)?;
        let to_meta = match to {
            Some(id) => {
                let id = resolve_snapshot_id(&remote, &gid, &id)?;
                remote.get_snapshot(&id).map_err(err)?
            }
            None => remote
                .head(&gid)
                .map_err(err)?
                .ok_or_else(|| "no remote head".to_string())?,
        };
        let from_snapshot =
            sync::fetch_snapshot_manifest(&cfg, &key, &remote, &from_meta).map_err(err)?;
        let to_snapshot =
            sync::fetch_snapshot_manifest(&cfg, &key, &remote, &to_meta).map_err(err)?;
        Ok(sync::diff_snapshots(&from_snapshot, &to_snapshot))
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn pin_snapshot(
    state: State<'_, AppState>,
    game: String,
    snapshot: String,
    pinned: bool,
) -> Result<(), String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let _guard = lock.lock().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, _) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        let gid = key.game_id(&game_key);
        let remote = remote_from(&cfg)?;
        let snapshot = resolve_snapshot_id(&remote, &gid, &snapshot)?;
        let meta = remote.get_snapshot(&snapshot).map_err(err)?;
        if meta.game_id != gid {
            return Err(format!("snapshot {snapshot} does not belong to {name}"));
        }
        remote.set_pin(&snapshot, pinned).map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command(rename_all = "snake_case")]
pub async fn set_head(
    state: State<'_, AppState>,
    game: String,
    snapshot: String,
) -> Result<SnapshotMeta, String> {
    let cfg = cfg_snapshot(state.inner());
    let key = get_key(state.inner())?;
    let lock = state.op_lock.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<SnapshotMeta, String> {
        let _guard = lock.lock().map_err(err)?;
        let manifest = load_manifest()?;
        let (name, _) = find_game(&manifest, &game)?;
        let game_key = slugify(&name);
        let gid = key.game_id(&game_key);
        let remote = remote_from(&cfg)?;
        let snapshot = resolve_snapshot_id(&remote, &gid, &snapshot)?;
        let meta = remote.get_snapshot(&snapshot).map_err(err)?;
        if meta.game_id != gid {
            return Err(format!("snapshot {snapshot} does not belong to {name}"));
        }
        remote.set_head(&gid, &snapshot).map_err(err)?;
        Ok(meta)
    })
    .await
    .map_err(err)?
}

// ---------------------------------------------------------------------------
// Custom games / policies
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn list_custom_games() -> Result<Vec<CustomGameView>, String> {
    let custom = custom::load_custom().map_err(err)?;
    Ok(custom
        .into_iter()
        .map(|(name, entry)| CustomGameView {
            key: slugify(&name),
            name,
            paths: entry.files.keys().cloned().collect(),
        })
        .collect())
}

#[tauri::command(rename_all = "snake_case")]
pub fn add_custom_game(
    name: String,
    paths: Vec<String>,
    tag: Option<String>,
) -> Result<String, String> {
    let manifest = load_manifest().ok();
    custom::add_paths(
        manifest.as_ref(),
        &name,
        &paths,
        tag.as_deref().unwrap_or("save"),
        None,
    )
    .map_err(err)
}

#[tauri::command(rename_all = "snake_case")]
pub fn add_custom_path(
    game: String,
    paths: Vec<String>,
    tag: Option<String>,
) -> Result<String, String> {
    let manifest = load_manifest().ok();
    custom::add_paths(
        manifest.as_ref(),
        &game,
        &paths,
        tag.as_deref().unwrap_or("save"),
        None,
    )
    .map_err(err)
}

#[tauri::command(rename_all = "snake_case")]
pub fn remove_custom_game(game: String) -> Result<(), String> {
    custom::remove_game(&game).map_err(err)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command(rename_all = "snake_case")]
pub fn save_game_policy(
    state: State<'_, AppState>,
    game: String,
    processes: Vec<String>,
    portability: Option<String>,
    include_config: Option<bool>,
    include_save_states: Option<bool>,
    exclude_templates: Vec<String>,
    disabled: Option<bool>,
    auto_sync: Option<bool>,
    auto_upload_while_playing: Option<bool>,
    save_poll_secs: Option<u64>,
) -> Result<GamePolicy, String> {
    let mut cfg = cfg_snapshot(state.inner());
    let manifest = load_manifest().ok();
    let (_, game_key) = custom::resolve_game_name(manifest.as_ref(), &game);
    let policy = cfg.games.entry(game_key).or_default();
    policy.processes = processes;
    if let Some(value) = portability {
        policy.portability = parse_portability(&value)?;
    }
    if let Some(value) = include_config {
        policy.include_config = Some(value);
    }
    if let Some(value) = include_save_states {
        policy.include_save_states = Some(value);
    }
    policy.exclude_templates = exclude_templates;
    if let Some(value) = disabled {
        policy.disabled = value;
    }
    policy.auto_sync = auto_sync;
    policy.auto_upload_while_playing = auto_upload_while_playing;
    policy.save_poll_secs = save_poll_secs;
    let result = policy.clone();
    cfg.save(&state.cfg_path).map_err(err)?;
    *state.cfg.lock().expect("config lock") = cfg;
    Ok(result)
}
