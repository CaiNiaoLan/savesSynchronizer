use savesync_core::capture::capture_game;
use savesync_core::config::{AppConfig, RootConfig, RootKind};
use savesync_core::crypto::{content_blob_id, CryptoKey};
use savesync_core::manifest::Manifest;
use savesync_core::model::{
    CommitSnapshotRequest, CryptoParams, DeviceInfo, LoginResponse, RegisterDeviceRequest,
    SnapshotMeta,
};
use savesync_core::path_resolver::SharedDirs;
use savesync_core::remote::Remote;
use savesync_core::scan::{self, ScanOptions};
use savesync_core::state::LocalState;
use savesync_core::sync::{self, RestoreOptions};
use savesync_core::{Error, Result};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct MockRemote {
    inner: Arc<Mutex<Inner>>,
}

#[derive(Default)]
struct Inner {
    blobs: BTreeMap<String, Vec<u8>>,
    snapshots: Vec<SnapshotMeta>,
    heads: BTreeMap<String, String>,
}

impl MockRemote {
    fn blob_count(&self) -> usize {
        self.inner.lock().unwrap().blobs.len()
    }
    fn has_blob(&self, id: &str) -> bool {
        self.inner.lock().unwrap().blobs.contains_key(id)
    }
}

impl Remote for MockRemote {
    fn register(&self, _username: &str, _password: &str) -> Result<()> {
        Ok(())
    }
    fn login(&self, _username: &str, _password: &str) -> Result<LoginResponse> {
        Err(Error::other("unused"))
    }
    fn me(&self) -> Result<serde_json::Value> {
        Err(Error::other("unused"))
    }
    fn get_crypto(&self) -> Result<Option<CryptoParams>> {
        Ok(None)
    }
    fn put_crypto(&self, _params: &CryptoParams) -> Result<()> {
        Ok(())
    }
    fn register_device(&self, _req: &RegisterDeviceRequest) -> Result<DeviceInfo> {
        Err(Error::other("unused"))
    }
    fn head(&self, game_id: &str) -> Result<Option<SnapshotMeta>> {
        let inner = self.inner.lock().unwrap();
        let Some(id) = inner.heads.get(game_id) else {
            return Ok(None);
        };
        Ok(inner.snapshots.iter().find(|s| &s.id == id).cloned())
    }
    fn list_snapshots(&self, game_id: &str, limit: usize) -> Result<Vec<SnapshotMeta>> {
        let inner = self.inner.lock().unwrap();
        let mut snaps: Vec<_> = inner
            .snapshots
            .iter()
            .filter(|s| s.game_id == game_id)
            .cloned()
            .collect();
        snaps.sort_by_key(|s| -s.seq);
        snaps.truncate(limit);
        Ok(snaps)
    }
    fn get_snapshot(&self, id: &str) -> Result<SnapshotMeta> {
        let inner = self.inner.lock().unwrap();
        inner
            .snapshots
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| Error::NotFound("snapshot".into()))
    }
    fn commit(&self, req: &CommitSnapshotRequest) -> Result<SnapshotMeta> {
        let mut inner = self.inner.lock().unwrap();
        let current = inner.heads.get(&req.game_id).cloned();
        if current != req.expected_head {
            return Err(Error::Conflict("head mismatch".into()));
        }
        for blob in req
            .blob_ids
            .iter()
            .chain(std::iter::once(&req.manifest_blob))
        {
            if !inner.blobs.contains_key(blob) {
                return Err(Error::other(format!("missing blob {blob}")));
            }
        }
        let id = uuid::Uuid::new_v4().to_string();
        let seq = inner.snapshots.len() as i64 + 1;
        let meta = SnapshotMeta {
            id: id.clone(),
            game_id: req.game_id.clone(),
            device_id: req.device_id.clone(),
            parent: req.parent.clone(),
            seq,
            created_at: savesync_core::util::now_rfc3339(),
            manifest_blob: req.manifest_blob.clone(),
            conflict: req.conflict,
            is_head: !req.branch || current.is_none(),
            note: req.note.clone(),
            pinned: false,
            review_status: Some("approved".to_string()),
        };
        inner.snapshots.push(meta.clone());
        if !req.branch || current.is_none() {
            inner.heads.insert(req.game_id.clone(), id);
        }
        Ok(meta)
    }
    fn set_head(&self, game_id: &str, snapshot_id: &str) -> Result<()> {
        self.inner
            .lock()
            .unwrap()
            .heads
            .insert(game_id.to_string(), snapshot_id.to_string());
        Ok(())
    }
    fn set_pin(&self, snapshot_id: &str, pinned: bool) -> Result<()> {
        let mut inner = self.inner.lock().unwrap();
        let Some(snapshot) = inner.snapshots.iter_mut().find(|s| s.id == snapshot_id) else {
            return Err(Error::NotFound("snapshot".into()));
        };
        snapshot.pinned = pinned;
        Ok(())
    }
    fn blob_exists(&self, blob_id: &str) -> Result<bool> {
        Ok(self.inner.lock().unwrap().blobs.contains_key(blob_id))
    }
    fn put_blob(&self, blob_id: &str, bytes: Vec<u8>) -> Result<()> {
        // Idempotent: an existing blob is never overwritten.
        self.inner
            .lock()
            .unwrap()
            .blobs
            .entry(blob_id.to_string())
            .or_insert(bytes);
        Ok(())
    }
    fn get_blob(&self, blob_id: &str) -> Result<Vec<u8>> {
        self.inner
            .lock()
            .unwrap()
            .blobs
            .get(blob_id)
            .cloned()
            .ok_or_else(|| Error::NotFound("blob".into()))
    }
}

#[test]
fn identical_files_deduplicate_and_restore() {
    let temp = tempfile::tempdir().unwrap();
    std::env::set_var("SAVESYNC_DATA_DIR", temp.path().join("data"));
    std::env::set_var("SAVESYNC_CONFIG_DIR", temp.path().join("config"));

    let home = temp.path().join("home");
    let folder_a = "savesync-test-a";
    let folder_b = "savesync-test-b";
    std::fs::create_dir_all(home.join(folder_a)).unwrap();
    std::fs::write(home.join(folder_a).join("save.dat"), b"version-1").unwrap();

    let folder_c = "savesync-test-c";
    let yaml = format!(
        "GameA:\n  files:\n    \"<home>/{folder_a}\":\n      tags: [save]\n\
         GameB:\n  files:\n    \"<home>/{folder_b}\":\n      tags: [save]\n\
         GameC:\n  files:\n    \"<home>/{folder_c}\":\n      tags: [save]\n\
         中文游戏:\n  files:\n    \"<home>/中文目录/存档\":\n      tags: [save]\n"
    );
    let manifest = Manifest::parse(&yaml).unwrap();
    let mut cfg = AppConfig {
        roots: vec![RootConfig {
            kind: RootKind::Home,
            path: home.to_string_lossy().into_owned(),
            store: None,
        }],
        ..AppConfig::default()
    };
    cfg.device_name = "test-device".into();
    let shared = SharedDirs::new(&cfg);
    let (_, entry_a) = manifest.find("GameA").unwrap();
    let options_a = ScanOptions::from_config(&cfg, "gamea");
    let scanned_a = scan::scan_game(&cfg, &shared, "gamea", "GameA", &entry_a, &options_a).unwrap();
    let mut state = LocalState::default();
    let (_, key) = CryptoKey::new_params("test-passphrase").unwrap();
    let remote = MockRemote::default();

    let captured_a = capture_game(&scanned_a, &options_a, &mut state).unwrap();
    let sha_v1 = captured_a.files[0].sha256.clone();
    let first = sync::upload_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &captured_a,
        None,
        false,
        false,
        None,
    )
    .unwrap();
    assert_eq!(remote.blob_count(), 2, "content blob + manifest blob");
    assert!(remote.has_blob(&content_blob_id(&key, &sha_v1).unwrap()));

    // Same content in a second game must reuse the content blob.
    std::fs::create_dir_all(home.join(folder_b)).unwrap();
    std::fs::write(home.join(folder_b).join("save.dat"), b"version-1").unwrap();
    let (_, entry_b) = manifest.find("GameB").unwrap();
    let options_b = ScanOptions::from_config(&cfg, "gameb");
    let scanned_b = scan::scan_game(&cfg, &shared, "gameb", "GameB", &entry_b, &options_b).unwrap();
    let captured_b = capture_game(&scanned_b, &options_b, &mut state).unwrap();
    sync::upload_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &captured_b,
        None,
        false,
        false,
        None,
    )
    .unwrap();
    assert_eq!(remote.blob_count(), 3, "only a new manifest blob was added");

    // Changing one game adds exactly one content blob and one manifest blob.
    std::fs::write(home.join(folder_a).join("save.dat"), b"version-2").unwrap();
    let scanned_a = scan::scan_game(&cfg, &shared, "gamea", "GameA", &entry_a, &options_a).unwrap();
    let captured_a2 = capture_game(&scanned_a, &options_a, &mut state).unwrap();
    let sha_v2 = captured_a2.files[0].sha256.clone();
    sync::upload_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &captured_a2,
        Some(first.snapshot_id.clone()),
        false,
        false,
        None,
    )
    .unwrap();
    assert_eq!(remote.blob_count(), 5);
    assert!(remote.has_blob(&content_blob_id(&key, &sha_v1).unwrap()));
    assert!(remote.has_blob(&content_blob_id(&key, &sha_v2).unwrap()));

    // Restore the latest GameA snapshot to the same machine root.
    std::fs::remove_file(home.join(folder_a).join("save.dat")).unwrap();
    let restore = sync::restore_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &shared,
        &manifest,
        "gamea",
        None,
        &RestoreOptions {
            backup: false,
            dry_run: false,
            require_all: false,
        },
    )
    .unwrap();
    assert_eq!(restore.files_written, 1);
    assert_eq!(
        std::fs::read(home.join(folder_a).join("save.dat")).unwrap(),
        b"version-2"
    );

    // Chunked upload/restore: force 8-byte chunks for a 20-byte file.
    let chunked_content = b"chunked-file-content";
    std::fs::create_dir_all(home.join(folder_c)).unwrap();
    std::fs::write(home.join(folder_c).join("save.dat"), chunked_content).unwrap();
    cfg.chunk_threshold = 1;
    cfg.chunk_size = 8;
    let (_, entry_c) = manifest.find("GameC").unwrap();
    let options_c = ScanOptions::from_config(&cfg, "gamec");
    let scanned_c = scan::scan_game(&cfg, &shared, "gamec", "GameC", &entry_c, &options_c).unwrap();
    let captured_c = capture_game(&scanned_c, &options_c, &mut state).unwrap();
    let before = remote.blob_count();
    sync::upload_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &captured_c,
        None,
        false,
        false,
        None,
    )
    .unwrap();
    assert_eq!(
        remote.blob_count(),
        before + 4,
        "3 chunk blobs + 1 manifest blob"
    );
    std::fs::remove_file(home.join(folder_c).join("save.dat")).unwrap();
    let restore_c = sync::restore_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &shared,
        &manifest,
        "gamec",
        None,
        &RestoreOptions {
            backup: false,
            dry_run: false,
            require_all: false,
        },
    )
    .unwrap();
    assert_eq!(restore_c.files_written, 1);
    assert_eq!(
        std::fs::read(home.join(folder_c).join("save.dat")).unwrap(),
        chunked_content
    );

    // Chinese title, directory and file name round-trip.
    cfg.chunk_threshold = 8 * 1024 * 1024;
    let folder_cn = "中文目录/存档";
    let content_cn = "中文存档内容".as_bytes();
    std::fs::create_dir_all(home.join(folder_cn)).unwrap();
    std::fs::write(home.join(folder_cn).join("进度.dat"), content_cn).unwrap();
    let (_, entry_cn) = manifest.find("中文游戏").unwrap();
    let options_cn = ScanOptions::from_config(&cfg, "中文游戏");
    let scanned_cn = scan::scan_game(
        &cfg,
        &shared,
        "中文游戏",
        "中文游戏",
        &entry_cn,
        &options_cn,
    )
    .unwrap();
    let captured_cn = capture_game(&scanned_cn, &options_cn, &mut state).unwrap();
    sync::upload_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &captured_cn,
        None,
        false,
        false,
        None,
    )
    .unwrap();
    std::fs::remove_file(home.join(folder_cn).join("进度.dat")).unwrap();
    let restore_cn = sync::restore_snapshot(
        &cfg,
        &key,
        &remote,
        &mut state,
        &shared,
        &manifest,
        "中文游戏",
        None,
        &RestoreOptions {
            backup: false,
            dry_run: false,
            require_all: false,
        },
    )
    .unwrap();
    assert_eq!(restore_cn.files_written, 1);
    assert_eq!(
        std::fs::read(home.join(folder_cn).join("进度.dat"))
            .unwrap()
            .as_slice(),
        content_cn
    );
}
