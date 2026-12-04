use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Operating systems understood by the Ludusavi manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    Linux,
    Mac,
    Android,
    Dos,
}

impl Platform {
    pub fn current() -> Self {
        #[cfg(target_os = "android")]
        {
            return Platform::Android;
        }
        #[cfg(target_os = "windows")]
        {
            return Platform::Windows;
        }
        #[cfg(target_os = "macos")]
        {
            return Platform::Mac;
        }
        #[cfg(target_os = "linux")]
        {
            return Platform::Linux;
        }
        #[allow(unreachable_code)]
        Platform::Linux
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::Mac => "mac",
            Platform::Android => "android",
            Platform::Dos => "dos",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "windows" | "win" => Some(Platform::Windows),
            "linux" => Some(Platform::Linux),
            "mac" | "macos" | "osx" => Some(Platform::Mac),
            "android" => Some(Platform::Android),
            "dos" => Some(Platform::Dos),
            _ => None,
        }
    }

    pub fn is_windows_family(self) -> bool {
        matches!(self, Platform::Windows | Platform::Dos)
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------
// Ludusavi manifest model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GameEntry {
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub files: IndexMap<String, FileSpec>,
    #[serde(
        default,
        rename = "installDir",
        skip_serializing_if = "IndexMap::is_empty"
    )]
    pub install_dir: IndexMap<String, serde_yaml::Value>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub registry: IndexMap<String, RegistrySpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam: Option<SteamInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gog: Option<GogInfo>,
    #[serde(default, rename = "id", skip_serializing_if = "Option::is_none")]
    pub ids: Option<StoreIds>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<CloudInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<Note>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileSpec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<Constraint>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RegistrySpec {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub when: Vec<Constraint>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Constraint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SteamInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GogInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StoreIds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flatpak: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lutris: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gog_extra: Option<Vec<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_extra: Option<Vec<u64>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CloudInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gog: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uplay: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Note {
    #[serde(default)]
    pub message: String,
}

impl GameEntry {
    pub fn has_any_save(&self) -> bool {
        self.files.values().any(|f| {
            f.tags.is_empty() || f.tags.iter().any(|t| t == "save" || t.starts_with("save"))
        })
    }

    pub fn steam_ids(&self) -> Vec<u64> {
        let mut ids = Vec::new();
        if let Some(id) = self.steam.as_ref().and_then(|s| s.id) {
            ids.push(id);
        }
        if let Some(extra) = self.ids.as_ref().and_then(|i| i.steam_extra.as_ref()) {
            ids.extend(extra.iter().copied());
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn install_names(&self, game_name: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .install_dir
            .keys()
            .filter(|k| !k.trim().is_empty())
            .cloned()
            .collect();
        if !names.iter().any(|n| n == game_name) {
            names.push(game_name.to_string());
        }
        names
    }

    pub fn merge_from(&mut self, other: GameEntry) {
        for (k, v) in other.files {
            self.files.insert(k, v);
        }
        for (k, v) in other.install_dir {
            self.install_dir.insert(k, v);
        }
        for (k, v) in other.registry {
            self.registry.insert(k, v);
        }
        if other.steam.is_some() {
            self.steam = other.steam;
        }
        if other.gog.is_some() {
            self.gog = other.gog;
        }
        if other.ids.is_some() {
            self.ids = other.ids;
        }
        if other.alias.is_some() {
            self.alias = other.alias;
        }
        if other.cloud.is_some() {
            self.cloud = other.cloud;
        }
        if other.notes.is_some() {
            self.notes = other.notes;
        }
    }
}

// ---------------------------------------------------------------------------
// Snapshot model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub version: u32,
    pub game_key: String,
    pub game_name: String,
    pub os: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub created_at: String,
    pub files: Vec<SnapshotFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dirs: Vec<SnapshotDir>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registry: Vec<RegistryBlob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotFile {
    pub template: String,
    /// Path relative to the literal root of `template`, always `/` separated.
    pub relative: String,
    /// Absolute path at capture time. Used as a same-machine fast path.
    pub abs_path: String,
    /// Resolved literal base directory at capture time. Restoring on the same
    /// machine prefers this over re-resolving ``<home>``/``<base>`` ambiguously.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_path: String,
    pub size: u64,
    pub sha256: String,
    /// Ciphertext hash used by the blob store.
    pub blob_id: String,
    #[serde(default)]
    pub mode: u32,
    #[serde(default)]
    pub mtime: i64,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub os: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symlink: Option<String>,
    /// True when the manifest path referred to a directory rather than a file.
    #[serde(default)]
    pub from_dir: bool,
    /// Context that produced this file (native, steam, home, wine, ...).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub context: String,
    /// Large files are split into independently encrypted/deduplicated chunks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunks: Vec<ChunkBlob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChunkBlob {
    pub blob_id: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotDir {
    pub template: String,
    pub relative: String,
    pub abs_path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_path: String,
    #[serde(default)]
    pub mode: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub context: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegistryBlob {
    pub key: String,
    pub blob_id: String,
    pub sha256: String,
    pub size: u64,
}

// ---------------------------------------------------------------------------
// Remote API model
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CryptoParams {
    pub version: u32,
    pub salt: String,
    pub m_cost: u32,
    pub t_cost: u32,
    pub p_cost: u32,
    pub key_check: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoginResponse {
    pub token: String,
    pub expires_at: String,
    pub user_id: String,
    pub username: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub id: String,
    pub game_id: String,
    pub device_id: String,
    #[serde(default)]
    pub parent: Option<String>,
    pub seq: i64,
    pub created_at: String,
    pub manifest_blob: String,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub is_head: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_status: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetPinRequest {
    pub pinned: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommitSnapshotRequest {
    pub game_id: String,
    pub device_id: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub expected_head: Option<String>,
    pub manifest_blob: String,
    #[serde(default)]
    pub blob_ids: Vec<String>,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub branch: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HeadResponse {
    #[serde(default)]
    pub head: Option<SnapshotMeta>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegisterDeviceRequest {
    pub name: String,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetHeadRequest {
    pub snapshot_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}
