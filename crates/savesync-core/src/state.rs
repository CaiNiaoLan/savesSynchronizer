use crate::config;
use crate::util::{read_json, write_json};
use crate::{Error, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedHash {
    pub size: u64,
    pub mtime: i64,
    pub sha256: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GameSyncState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_remote_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_local_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_synced_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_known_head: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalState {
    pub version: u32,
    #[serde(default)]
    pub games: BTreeMap<String, GameSyncState>,
    /// plaintext SHA-256 -> ciphertext blob id, used to avoid re-encrypting unchanged data.
    #[serde(default)]
    pub content: BTreeMap<String, String>,
    /// absolute path -> cached hash, used to avoid re-hashing unchanged files.
    #[serde(default)]
    pub hashes: BTreeMap<String, CachedHash>,
}

impl Default for LocalState {
    fn default() -> Self {
        Self {
            version: 1,
            games: BTreeMap::new(),
            content: BTreeMap::new(),
            hashes: BTreeMap::new(),
        }
    }
}

impl LocalState {
    pub fn load() -> Result<Self> {
        let path = config::state_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let state: Self = read_json(&path)?;
        Ok(state)
    }

    pub fn save(&self) -> Result<()> {
        write_json(&config::state_path(), self)
    }

    pub fn cached_hash(&self, path: &str, size: u64, mtime: i64) -> Option<&CachedHash> {
        self.hashes
            .get(path)
            .filter(|h| h.size == size && h.mtime == mtime)
    }

    pub fn put_hash(&mut self, path: String, hash: CachedHash) {
        self.hashes.insert(path, hash);
    }

    pub fn game(&self, key: &str) -> GameSyncState {
        self.games.get(key).cloned().unwrap_or_default()
    }

    pub fn set_game(&mut self, key: &str, value: GameSyncState) {
        self.games.insert(key.to_string(), value);
    }

    pub fn blob_for(&self, sha256: &str) -> Option<String> {
        self.content.get(sha256).cloned()
    }

    pub fn put_blob_mapping(&mut self, sha256: String, blob_id: String) {
        self.content.insert(sha256, blob_id);
    }
}

/// Exclusive lock to prevent two SaveSync processes from mutating state concurrently.
pub struct StateLock {
    file: File,
}

impl StateLock {
    pub fn acquire() -> Result<Self> {
        fs::create_dir_all(config::data_dir())?;
        let path = config::lock_path();
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        file.try_lock_exclusive()
            .map_err(|_| Error::other("another SaveSync process is already running"))?;
        Ok(Self { file })
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}
