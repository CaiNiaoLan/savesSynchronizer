use crate::state::AppState;
use savesync_core::capture::capture_game;
use savesync_core::config::{self, AppConfig, GamePolicy};
use savesync_core::crypto::CryptoKey;
use savesync_core::manifest::Manifest;
use savesync_core::path_resolver::SharedDirs;
use savesync_core::process::ProcessSnapshot;
use savesync_core::remote::{HttpRemote, Remote};
use savesync_core::scan::{self, ScanOptions, ScannedGame};
use savesync_core::state::{LocalState, StateLock};
use savesync_core::sync;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
struct WatchState {
    running: bool,
    baseline: Option<String>,
    pending: Option<String>,
    pending_count: u32,
    last_check: Option<Instant>,
    scanned: Option<ScannedGame>,
}

struct MonitoredGame {
    key: String,
    name: String,
    policy: GamePolicy,
}

struct ManifestCache {
    manifest: Arc<Manifest>,
    stamp: u64,
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let mut watch: HashMap<String, WatchState> = HashMap::new();
        let mut manifest_cache: Option<ManifestCache> = None;

        loop {
            let state = app.state::<AppState>();
            let cfg = state.cfg.lock().expect("config lock").clone();
            let poll_secs = cfg.process_poll_secs.clamp(5, 3600);
            if !cfg.auto_sync_enabled {
                watch.clear();
                manifest_cache = None;
                std::thread::sleep(Duration::from_secs(poll_secs));
                continue;
            }
            let key = state.key.lock().expect("key lock").clone();
            let Some(key) = key else {
                watch.clear();
                std::thread::sleep(Duration::from_secs(poll_secs));
                continue;
            };

            let manifest_dir = config::manifest_dir();
            let stamp = manifest_stamp(&manifest_dir);
            let manifest = match &manifest_cache {
                Some(cache) if cache.stamp == stamp => cache.manifest.clone(),
                _ => match Manifest::load_dir(&manifest_dir) {
                    Ok(manifest) => {
                        let manifest = Arc::new(manifest);
                        manifest_cache = Some(ManifestCache {
                            manifest: manifest.clone(),
                            stamp,
                        });
                        manifest
                    }
                    Err(_) => match &manifest_cache {
                        Some(cache) => cache.manifest.clone(),
                        None => {
                            std::thread::sleep(Duration::from_secs(poll_secs));
                            continue;
                        }
                    },
                },
            };

            let monitored: Vec<MonitoredGame> = cfg
                .games
                .iter()
                .filter(|(_, policy)| {
                    !policy.disabled
                        && !policy.processes.is_empty()
                        && policy.auto_sync != Some(false)
                })
                .map(|(game_key, policy)| MonitoredGame {
                    key: game_key.clone(),
                    name: manifest
                        .find(game_key)
                        .map(|(name, _)| name)
                        .unwrap_or_else(|| game_key.clone()),
                    policy: policy.clone(),
                })
                .collect();

            let active: HashSet<String> = monitored.iter().map(|game| game.key.clone()).collect();
            watch.retain(|game_key, _| active.contains(game_key));

            if monitored.is_empty() {
                std::thread::sleep(Duration::from_secs(poll_secs));
                continue;
            }

            let snapshot = ProcessSnapshot::current();
            let now = Instant::now();
            for game in monitored {
                let running = snapshot.is_running(&game.policy.processes).is_some();
                let entry = watch.entry(game.key.clone()).or_default();

                match (entry.running, running) {
                    (false, true) => {
                        entry.running = true;
                        entry.scanned = None;
                        entry.baseline = None;
                        entry.pending = None;
                        entry.pending_count = 0;
                        entry.last_check = Some(now);
                        // Establish a baseline without uploading. This also warms
                        // the size+mtime hash cache.
                        match capture_current(&state, &cfg, &manifest, &game) {
                            Ok(Some((scanned, fingerprint))) => {
                                entry.scanned = Some(scanned);
                                entry.baseline = Some(fingerprint);
                            }
                            Ok(None) => {}
                            Err(err) => emit(&app, &game.name, false, &err, true),
                        }
                    }
                    (true, true) => {
                        let interval = game
                            .policy
                            .save_poll_secs
                            .unwrap_or(cfg.save_poll_secs)
                            .clamp(10, 86_400);
                        let due = entry
                            .last_check
                            .map(|last| now.duration_since(last) >= Duration::from_secs(interval))
                            .unwrap_or(true);
                        if !due {
                            continue;
                        }
                        entry.last_check = Some(now);
                        let upload_enabled = game
                            .policy
                            .auto_upload_while_playing
                            .unwrap_or(cfg.auto_upload_while_playing);
                        if !upload_enabled {
                            continue;
                        }
                        match check_in_game(&state, &cfg, &key, &manifest, &game, entry) {
                            Ok(Some(message)) => emit(&app, &game.name, true, &message, true),
                            Ok(None) => {}
                            Err(err) => emit(&app, &game.name, false, &err, true),
                        }
                    }
                    (true, false) => {
                        entry.running = false;
                        entry.scanned = None;
                        entry.baseline = None;
                        entry.pending = None;
                        entry.pending_count = 0;
                        if cfg.auto_sync_on_exit {
                            match sync_after_exit(
                                &state, &cfg, &key, &manifest, &game.key, &game.name,
                            ) {
                                Ok(message) => emit(&app, &game.name, true, &message, false),
                                Err(err) => emit(&app, &game.name, false, &err, false),
                            }
                        }
                    }
                    (false, false) => {}
                }
            }

            std::thread::sleep(Duration::from_secs(poll_secs));
        }
    });
}

fn emit(app: &AppHandle, game: &str, ok: bool, message: &str, in_game: bool) {
    let _ = app.emit(
        "auto-sync-result",
        serde_json::json!({
            "game": game,
            "ok": ok,
            "message": message,
            "in_game": in_game,
        }),
    );
}

fn manifest_stamp(dir: &Path) -> u64 {
    let mut paths = Vec::new();
    for dir in [dir.to_path_buf(), dir.join("manifests")] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .map(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"))
                    .unwrap_or(false)
            {
                paths.push(path);
            }
        }
    }
    paths.sort();
    let mut hasher = DefaultHasher::new();
    for path in paths {
        path.hash(&mut hasher);
        if let Ok(meta) = fs::metadata(&path) {
            meta.len().hash(&mut hasher);
            let mtime = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            mtime.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn remote_from(cfg: &AppConfig) -> Result<HttpRemote, String> {
    let server = cfg
        .server_url
        .as_deref()
        .ok_or_else(|| "server URL not configured".to_string())?;
    let token = cfg
        .token
        .clone()
        .ok_or_else(|| "not logged in".to_string())?;
    HttpRemote::new(server, Some(token)).map_err(|err| err.to_string())
}

/// Capture a running game's current saves for a baseline, without uploading.
fn capture_current(
    state: &AppState,
    cfg: &AppConfig,
    manifest: &Manifest,
    game: &MonitoredGame,
) -> Result<Option<(ScannedGame, String)>, String> {
    let Ok(_guard) = state.op_lock.try_lock() else {
        return Err("another SaveSync operation is running".to_string());
    };
    let _file_lock = StateLock::acquire().map_err(|err| err.to_string())?;
    let (name, entry) = manifest
        .find(&game.name)
        .or_else(|| manifest.find(&game.key))
        .ok_or_else(|| format!("game not found in manifest: {}", game.name))?;
    let shared = SharedDirs::new(cfg);
    let options = ScanOptions::from_config(cfg, &game.key);
    let scanned = scan::scan_game(cfg, &shared, &game.key, &name, &entry, &options)
        .map_err(|e| e.to_string())?;
    if !scanned.is_installed() {
        return Ok(None);
    }
    let mut local_state = LocalState::load().map_err(|e| e.to_string())?;
    let captured = capture_game(&scanned, &options, &mut local_state).map_err(|e| e.to_string())?;
    local_state.save().map_err(|e| e.to_string())?;
    if captured.unstable {
        return Ok(None);
    }
    let fingerprint = captured.fingerprint();
    Ok(Some((scanned, fingerprint)))
}

fn check_in_game(
    state: &AppState,
    cfg: &AppConfig,
    key: &CryptoKey,
    manifest: &Manifest,
    game: &MonitoredGame,
    watch: &mut WatchState,
) -> Result<Option<String>, String> {
    let Ok(_guard) = state.op_lock.try_lock() else {
        return Ok(None);
    };
    let _file_lock = StateLock::acquire().map_err(|err| err.to_string())?;

    if watch.scanned.is_none() {
        let (name, entry) = manifest
            .find(&game.name)
            .or_else(|| manifest.find(&game.key))
            .ok_or_else(|| format!("game not found in manifest: {}", game.name))?;
        let shared = SharedDirs::new(cfg);
        let options = ScanOptions::from_config(cfg, &game.key);
        let scanned = scan::scan_game(cfg, &shared, &game.key, &name, &entry, &options)
            .map_err(|e| e.to_string())?;
        if !scanned.is_installed() {
            return Ok(None);
        }
        watch.scanned = Some(scanned);
    }

    let options = ScanOptions::from_config(cfg, &game.key);
    let mut local_state = LocalState::load().map_err(|e| e.to_string())?;
    let captured = capture_game(
        watch.scanned.as_ref().expect("scanned game"),
        &options,
        &mut local_state,
    )
    .map_err(|e| e.to_string())?;
    local_state.save().map_err(|e| e.to_string())?;

    if captured.unstable {
        return Ok(None);
    }
    if captured.files.is_empty() && captured.registry.is_empty() {
        return Ok(None);
    }
    let fingerprint = captured.fingerprint();
    if watch.baseline.as_deref() == Some(fingerprint.as_str()) {
        watch.pending = None;
        watch.pending_count = 0;
        return Ok(None);
    }
    if watch.pending.as_deref() == Some(fingerprint.as_str()) {
        watch.pending_count += 1;
    } else {
        watch.pending = Some(fingerprint.clone());
        watch.pending_count = 1;
    }
    if watch.pending_count < cfg.save_stable_polls.max(1) {
        return Ok(None);
    }

    let remote = remote_from(cfg)?;
    let gid = key.game_id(&game.key);
    let head = remote.head(&gid).map_err(|e| e.to_string())?;
    let report = sync::upload_snapshot(
        cfg,
        key,
        &remote,
        &mut local_state,
        &captured,
        head.map(|snapshot| snapshot.id),
        false,
        false,
        Some("auto (in-game)".to_string()),
    )
    .map_err(|e| e.to_string())?;
    watch.baseline = Some(fingerprint);
    watch.pending = None;
    watch.pending_count = 0;
    Ok(Some(format!(
        "uploaded {} file(s), {}",
        report.files, report.bytes
    )))
}

fn sync_after_exit(
    state: &AppState,
    cfg: &AppConfig,
    key: &CryptoKey,
    manifest: &Manifest,
    game_key: &str,
    game_name: &str,
) -> Result<String, String> {
    let Ok(_guard) = state.op_lock.try_lock() else {
        return Err("another SaveSync operation is running".to_string());
    };
    let _file_lock = StateLock::acquire().map_err(|err| err.to_string())?;
    let (name, entry) = manifest
        .find(game_name)
        .or_else(|| manifest.find(game_key))
        .ok_or_else(|| format!("game not found in manifest: {game_name}"))?;
    let shared = SharedDirs::new(cfg);
    let options = ScanOptions::from_config(cfg, game_key);
    let scanned = scan::scan_game(cfg, &shared, game_key, &name, &entry, &options)
        .map_err(|e| e.to_string())?;
    if !scanned.is_installed() {
        return Ok("no local saves found; skipped".to_string());
    }
    savesync_core::process::ensure_game_not_running(cfg, game_key, &name)
        .map_err(|e| e.to_string())?;
    let mut local_state = LocalState::load().map_err(|e| e.to_string())?;
    let remote = remote_from(cfg)?;
    let report = sync::sync_game(
        cfg,
        key,
        &remote,
        &mut local_state,
        &shared,
        manifest,
        &scanned,
        &options,
        cfg.strategy,
        false,
    )
    .map_err(|e| e.to_string())?;
    Ok(format!("{:?}: {}", report.action, report.message))
}
