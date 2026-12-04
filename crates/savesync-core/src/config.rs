use crate::model::CryptoParams;
use crate::util::{expand_home, write_json};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RootKind {
    Steam,
    #[default]
    Other,
    Wine,
    Home,
    AndroidShared,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RootConfig {
    pub kind: RootKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
}

impl RootConfig {
    pub fn resolved_path(&self) -> PathBuf {
        expand_home(&self.path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictStrategy {
    Newest,
    Local,
    Remote,
    #[default]
    KeepBoth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Portability {
    #[default]
    Universal,
    SameAccount,
    SameMachine,
    Manual,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PathMapping {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GamePolicy {
    #[serde(default)]
    pub portability: Portability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_config: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_save_states: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processes: Vec<String>,
    /// Manifest path templates to ignore for this game (e.g. a built-in path
    /// that is replaced by a custom path).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_templates: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_upload_while_playing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_poll_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mappings: Vec<PathMapping>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppConfig {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    pub device_id: String,
    pub device_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crypto: Option<CryptoParams>,
    #[serde(default)]
    pub roots: Vec<RootConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_updated_at: Option<String>,
    #[serde(default)]
    pub include_config: bool,
    #[serde(default)]
    pub include_save_states: bool,
    /// Compress blobs before encryption. Off by default: saves are often already
    /// compressed and dedupe works across clients regardless of codec.
    #[serde(default)]
    pub compress: bool,
    #[serde(default)]
    pub exclude_globs: Vec<String>,
    #[serde(default)]
    pub strategy: ConflictStrategy,
    #[serde(default = "default_true")]
    pub backup_before_restore: bool,
    #[serde(default = "default_true")]
    pub auto_pull: bool,
    #[serde(default = "default_true")]
    pub auto_push: bool,
    /// Allow a sync with no local saves to delete the remote snapshots.
    #[serde(default)]
    pub propagate_deletions: bool,
    /// Master switch for the GUI background watcher.
    #[serde(default = "default_true")]
    pub auto_sync_enabled: bool,
    /// Sync a game after its configured process exits.
    #[serde(default = "default_true")]
    pub auto_sync_on_exit: bool,
    /// While a game is running, check its saves periodically and upload changes.
    #[serde(default = "default_true")]
    pub auto_upload_while_playing: bool,
    /// Process detection interval in seconds.
    #[serde(default = "default_process_poll_secs")]
    pub process_poll_secs: u64,
    /// In-game save comparison interval in seconds.
    #[serde(default = "default_save_poll_secs")]
    pub save_poll_secs: u64,
    /// Require this many consecutive identical changed fingerprints before upload.
    #[serde(default = "default_save_stable_polls")]
    pub save_stable_polls: u32,
    #[serde(default = "default_max_file_size")]
    pub max_file_size: u64,
    /// Files larger than this are split into chunks (0 disables chunking).
    #[serde(default = "default_chunk_threshold")]
    pub chunk_threshold: u64,
    /// Target chunk size in bytes.
    #[serde(default = "default_chunk_size")]
    pub chunk_size: u64,
    #[serde(default)]
    pub guard_processes: Vec<String>,
    #[serde(default)]
    pub games: BTreeMap<String, GamePolicy>,
    #[serde(default)]
    pub mappings: BTreeMap<String, Vec<PathMapping>>,
}

fn default_true() -> bool {
    true
}

fn default_max_file_size() -> u64 {
    512 * 1024 * 1024
}

fn default_chunk_threshold() -> u64 {
    8 * 1024 * 1024
}

fn default_chunk_size() -> u64 {
    4 * 1024 * 1024
}

fn default_process_poll_secs() -> u64 {
    15
}

fn default_save_poll_secs() -> u64 {
    60
}

fn default_save_stable_polls() -> u32 {
    2
}

pub fn default_guard_processes() -> Vec<String> {
    [
        "retroarch",
        "dolphin",
        "dolphin-emu",
        "pcsx2",
        "rpcs3",
        "yuzu",
        "ryujinx",
        "cemu",
        "ppsspp",
        "duckstation",
        "melonds",
        "mgba",
        "citra",
        "azahar",
        "vita3k",
        "xemu",
        "xenia",
        "scummvm",
        "mame",
        "shadps4",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 1,
            server_url: None,
            token: None,
            user_id: None,
            username: None,
            device_id: uuid::Uuid::new_v4().to_string(),
            device_name: host_name(),
            crypto: None,
            roots: Vec::new(),
            home_override: None,
            store_user_id: None,
            manifest_url: None,
            manifest_etag: None,
            manifest_updated_at: None,
            include_config: false,
            include_save_states: false,
            compress: false,
            exclude_globs: Vec::new(),
            strategy: ConflictStrategy::KeepBoth,
            backup_before_restore: true,
            auto_pull: true,
            auto_push: true,
            propagate_deletions: false,
            auto_sync_enabled: true,
            auto_sync_on_exit: true,
            auto_upload_while_playing: true,
            process_poll_secs: default_process_poll_secs(),
            save_poll_secs: default_save_poll_secs(),
            save_stable_polls: default_save_stable_polls(),
            max_file_size: default_max_file_size(),
            chunk_threshold: default_chunk_threshold(),
            chunk_size: default_chunk_size(),
            guard_processes: default_guard_processes(),
            games: BTreeMap::new(),
            mappings: BTreeMap::new(),
        }
    }
}

impl AppConfig {
    pub fn load(path: &Path) -> Result<Self> {
        let data = fs::read(path)?;
        let mut cfg: AppConfig = serde_json::from_slice(&data)?;
        if cfg.device_id.trim().is_empty() {
            cfg.device_id = uuid::Uuid::new_v4().to_string();
        }
        if cfg.device_name.trim().is_empty() {
            cfg.device_name = host_name();
        }
        if cfg.guard_processes.is_empty() {
            cfg.guard_processes = default_guard_processes();
        }
        Ok(cfg)
    }

    pub fn load_or_default(path: &Path) -> Result<Self> {
        if path.exists() {
            Self::load(path)
        } else {
            Ok(Self::default())
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_json(path, self)?;
        #[cfg(unix)]
        {
            crate::util::set_file_mode(path, 0o600)?;
        }
        Ok(())
    }

    pub fn with_detected_roots(mut self) -> Self {
        let mut roots = crate::detect::detect_roots();
        for existing in &self.roots {
            if !roots
                .iter()
                .any(|r| r.kind == existing.kind && r.path == existing.path)
            {
                roots.push(existing.clone());
            }
        }
        self.roots = roots;
        self
    }

    pub fn policy(&self, game_key: &str) -> GamePolicy {
        self.games.get(game_key).cloned().unwrap_or_default()
    }

    pub fn include_config_for(&self, game_key: &str) -> bool {
        self.games
            .get(game_key)
            .and_then(|p| p.include_config)
            .unwrap_or(self.include_config)
    }

    pub fn include_save_states_for(&self, game_key: &str) -> bool {
        self.games
            .get(game_key)
            .and_then(|p| p.include_save_states)
            .unwrap_or(self.include_save_states)
    }
}

pub fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "device".to_string())
}

pub fn config_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("SAVESYNC_CONFIG_DIR") {
        return PathBuf::from(path);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("savesync")
}

pub fn data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("SAVESYNC_DATA_DIR") {
        return PathBuf::from(path);
    }
    dirs::data_dir().unwrap_or_else(config_dir).join("savesync")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn state_path() -> PathBuf {
    data_dir().join("state.json")
}

pub fn manifest_dir() -> PathBuf {
    data_dir().join("manifests")
}

pub fn backups_dir() -> PathBuf {
    data_dir().join("backups")
}

pub fn lock_path() -> PathBuf {
    data_dir().join("state.lock")
}

pub fn ensure_dirs() -> Result<()> {
    fs::create_dir_all(config_dir())?;
    fs::create_dir_all(data_dir())?;
    fs::create_dir_all(manifest_dir())?;
    fs::create_dir_all(backups_dir())?;
    #[cfg(unix)]
    {
        crate::util::set_file_mode(&config_dir(), 0o700)?;
        crate::util::set_file_mode(&data_dir(), 0o700)?;
    }
    Ok(())
}

pub fn resolve_server_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

pub fn check_server_url(url: &str) -> Result<()> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(())
    } else {
        Err(Error::config(
            "server URL must start with http:// or https://".to_string(),
        ))
    }
}
