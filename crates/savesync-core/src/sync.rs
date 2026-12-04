use crate::capture::{capture_game, CapturedGame};
use crate::config::{AppConfig, ConflictStrategy, Portability};
use crate::crypto::{
    decode_content_blob, decode_manifest_blob, encode_content_blob, encode_manifest_blob, CryptoKey,
};
use crate::glob_path;
use crate::manifest::Manifest;
use crate::model::{
    ChunkBlob, CommitSnapshotRequest, GameEntry, RegistryBlob, SnapshotDir, SnapshotFile,
    SnapshotManifest, SnapshotMeta,
};
use crate::path_resolver::{self, SharedDirs};
use crate::remote::Remote;
use crate::scan::{ScanOptions, ScannedGame};
use crate::state::LocalState;
use crate::util::{
    atomic_write, expand_home, join_relative, now_rfc3339, set_file_mode, sha256_file, sha256_hex,
};
use crate::{Error, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize)]
pub struct BackupReport {
    pub game_key: String,
    pub game_name: String,
    pub snapshot_id: String,
    pub files: usize,
    pub bytes: u64,
    pub uploaded_blobs: usize,
    pub fingerprint: String,
    pub branch: bool,
    pub conflict: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RestoreReport {
    pub game_key: String,
    pub snapshot_id: String,
    pub files_written: usize,
    pub dirs_created: usize,
    pub registry_imported: usize,
    pub bytes: u64,
    pub backup_dir: Option<String>,
    pub unmapped: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncAction {
    Noop,
    Upload,
    Download,
    Conflict,
}

#[derive(Clone, Debug, Serialize)]
pub struct SyncReport {
    pub game_key: String,
    pub game_name: String,
    pub action: SyncAction,
    pub local_fingerprint: String,
    pub remote_head_before: Option<String>,
    pub remote_head_after: Option<String>,
    pub snapshot_id: Option<String>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewAction {
    Create,
    Overwrite,
    Unchanged,
}

#[derive(Clone, Debug, Serialize)]
pub struct RestorePreviewItem {
    pub target: String,
    pub relative: String,
    pub action: PreviewAction,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RestorePreview {
    pub game_key: String,
    pub snapshot_id: String,
    pub snapshot_created_at: String,
    pub files: Vec<RestorePreviewItem>,
    pub dirs: usize,
    pub registry: usize,
    pub bytes: u64,
    pub unmapped: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffKind {
    Added,
    Removed,
    Modified,
    Unchanged,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileDiff {
    pub template: String,
    pub relative: String,
    pub kind: DiffKind,
    pub old_size: Option<u64>,
    pub new_size: Option<u64>,
    pub old_sha256: Option<String>,
    pub new_sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RegistryDiff {
    pub key: String,
    pub kind: DiffKind,
}

#[derive(Clone, Debug, Serialize)]
pub struct SnapshotDiff {
    pub files: Vec<FileDiff>,
    pub registry: Vec<RegistryDiff>,
}

#[derive(Clone, Debug)]
pub struct RestoreOptions {
    pub backup: bool,
    pub dry_run: bool,
    pub require_all: bool,
}

impl Default for RestoreOptions {
    fn default() -> Self {
        Self {
            backup: true,
            dry_run: false,
            require_all: false,
        }
    }
}

struct RestorePlan {
    items: Vec<(SnapshotFile, PathBuf)>,
    dirs: Vec<(SnapshotDir, PathBuf)>,
    registry: Vec<(RegistryBlob, String)>,
    unmapped: Vec<String>,
    warnings: Vec<String>,
}

pub fn game_id(key: &CryptoKey, game_key: &str) -> String {
    key.game_id(game_key)
}

fn encode_and_upload(
    key: &CryptoKey,
    remote: &dyn Remote,
    state: &mut LocalState,
    plaintext: &[u8],
    compress: bool,
    uploaded: &mut usize,
) -> Result<(String, String)> {
    let sha = sha256_hex(plaintext);
    let (blob_id, ciphertext) = match state.blob_for(&sha) {
        Some(id) if remote.blob_exists(&id).unwrap_or(false) => (id, None),
        _ => {
            let (id, cipher, _computed_sha) = encode_content_blob(key, plaintext, compress)?;
            debug_assert_eq!(_computed_sha, sha);
            (id, Some(cipher))
        }
    };
    if let Some(cipher) = ciphertext {
        if !remote.blob_exists(&blob_id)? {
            remote.put_blob(&blob_id, cipher)?;
            *uploaded += 1;
        }
    }
    state.put_blob_mapping(sha.clone(), blob_id.clone());
    Ok((blob_id, sha))
}

#[allow(clippy::too_many_arguments)]
pub fn upload_snapshot(
    cfg: &AppConfig,
    key: &CryptoKey,
    remote: &dyn Remote,
    state: &mut LocalState,
    captured: &CapturedGame,
    expected_head: Option<String>,
    conflict: bool,
    branch: bool,
    note: Option<String>,
) -> Result<BackupReport> {
    let gid = game_id(key, &captured.game_key);
    let mut uploaded_blobs = 0usize;
    let mut file_blob_ids = Vec::new();
    let mut snapshot_files = Vec::with_capacity(captured.files.len());
    let warnings = captured.warnings.clone();

    for file in &captured.files {
        let mut snapshot_file = SnapshotFile {
            template: file.template.clone(),
            relative: file.relative.clone(),
            abs_path: file.abs_path.to_string_lossy().into_owned(),
            base_path: file.base.to_string_lossy().into_owned(),
            size: file.size,
            sha256: file.sha256.clone(),
            blob_id: String::new(),
            mode: file.mode,
            mtime: file.mtime,
            tags: file.tags.clone(),
            os: file.os.clone(),
            store: file.store.clone(),
            symlink: file.symlink.clone(),
            from_dir: file.from_dir,
            context: file.context.clone(),
            chunks: Vec::new(),
        };
        let chunked =
            cfg.chunk_threshold > 0 && cfg.chunk_size > 0 && file.size > cfg.chunk_threshold;
        if chunked {
            let chunk_size = usize::try_from(cfg.chunk_size).unwrap_or(usize::MAX).max(1);
            let mut handle = fs::File::open(&file.abs_path)?;
            let mut buffer = vec![0u8; chunk_size];
            let mut whole = Sha256::new();
            loop {
                let n = handle.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                let chunk = &buffer[..n];
                whole.update(chunk);
                let (blob_id, chunk_sha) = encode_and_upload(
                    key,
                    remote,
                    state,
                    chunk,
                    cfg.compress,
                    &mut uploaded_blobs,
                )?;
                file_blob_ids.push(blob_id.clone());
                snapshot_file.chunks.push(ChunkBlob {
                    blob_id,
                    sha256: chunk_sha,
                    size: n as u64,
                });
            }
            let actual = hex::encode(whole.finalize());
            if actual != file.sha256 {
                return Err(Error::other(format!(
                    "{} changed while uploading; retry the backup",
                    file.abs_path.display()
                )));
            }
        } else {
            let bytes = fs::read(&file.abs_path)?;
            let (blob_id, sha) = encode_and_upload(
                key,
                remote,
                state,
                &bytes,
                cfg.compress,
                &mut uploaded_blobs,
            )?;
            if sha != file.sha256 {
                return Err(Error::other(format!(
                    "{} changed while uploading; retry the backup",
                    file.abs_path.display()
                )));
            }
            snapshot_file.blob_id = blob_id;
        }
        snapshot_files.push(snapshot_file);
    }

    let mut registry_blobs = Vec::with_capacity(captured.registry.len());
    for entry in &captured.registry {
        let (blob_id, cipher, sha) = encode_content_blob(key, &entry.bytes, cfg.compress)?;
        if sha != entry.sha256 {
            return Err(Error::other(format!(
                "registry {} changed while exporting; retry the backup",
                entry.key
            )));
        }
        if !remote.blob_exists(&blob_id)? {
            remote.put_blob(&blob_id, cipher)?;
            uploaded_blobs += 1;
        }
        file_blob_ids.push(blob_id.clone());
        registry_blobs.push(RegistryBlob {
            key: entry.key.clone(),
            blob_id: blob_id.clone(),
            sha256: sha,
            size: entry.bytes.len() as u64,
        });
    }

    let snapshot_manifest = SnapshotManifest {
        version: 1,
        game_key: captured.game_key.clone(),
        game_name: captured.game_name.clone(),
        os: captured.os.clone(),
        store: captured.store.clone(),
        device_id: cfg.device_id.clone(),
        parent: expected_head.clone(),
        created_at: now_rfc3339(),
        files: snapshot_files,
        dirs: captured
            .dirs
            .iter()
            .map(|d| SnapshotDir {
                template: d.template.clone(),
                relative: d.relative.clone(),
                abs_path: d.abs_path.to_string_lossy().into_owned(),
                base_path: d.base.to_string_lossy().into_owned(),
                mode: d.mode,
                context: d.context.clone(),
            })
            .collect(),
        registry: registry_blobs,
    };

    let manifest_json = serde_json::to_vec(&snapshot_manifest)?;
    let manifest_cipher = encode_manifest_blob(key, &manifest_json, &gid)?;
    let manifest_blob = sha256_hex(&manifest_cipher);
    if !remote.blob_exists(&manifest_blob)? {
        remote.put_blob(&manifest_blob, manifest_cipher)?;
        uploaded_blobs += 1;
    }
    file_blob_ids.push(manifest_blob.clone());

    let request = CommitSnapshotRequest {
        game_id: gid,
        device_id: cfg.device_id.clone(),
        parent: expected_head.clone(),
        expected_head: expected_head.clone(),
        manifest_blob,
        blob_ids: file_blob_ids,
        conflict,
        branch,
        note,
    };
    let meta = remote.commit(&request)?;

    let fingerprint = captured.fingerprint();
    let mut game = state.game(&captured.game_key);
    game.last_local_fingerprint = Some(fingerprint.clone());
    game.last_snapshot_id = Some(meta.id.clone());
    if meta.review_status.as_deref() == Some("pending") {
        game.last_synced_at = Some(now_rfc3339());
        state.set_game(&captured.game_key, game);
        state.save()?;
        return Err(Error::Review(format!(
            "snapshot {} is awaiting server review; ask the server admin to approve or reject it",
            meta.id
        )));
    }
    if branch {
        game.last_remote_snapshot = expected_head.clone();
        game.last_known_head = expected_head.clone();
    } else {
        game.last_remote_snapshot = Some(meta.id.clone());
        game.last_known_head = Some(meta.id.clone());
    }
    game.last_synced_at = Some(now_rfc3339());
    state.set_game(&captured.game_key, game);
    state.save()?;

    Ok(BackupReport {
        game_key: captured.game_key.clone(),
        game_name: captured.game_name.clone(),
        snapshot_id: meta.id,
        files: captured.files.len() + captured.registry.len(),
        bytes: captured.total_bytes(),
        uploaded_blobs,
        fingerprint,
        branch,
        conflict,
        warnings,
    })
}

pub fn fetch_snapshot_manifest(
    cfg: &AppConfig,
    key: &CryptoKey,
    remote: &dyn Remote,
    meta: &SnapshotMeta,
) -> Result<SnapshotManifest> {
    let cipher = remote.get_blob(&meta.manifest_blob)?;
    let json = decode_manifest_blob(key, &cipher, &meta.game_id)?;
    let manifest: SnapshotManifest = serde_json::from_slice(&json)?;
    if manifest.game_key.is_empty() {
        return Err(Error::other("snapshot manifest has no game key"));
    }
    let _ = cfg;
    Ok(manifest)
}

pub fn snapshot_fingerprint(manifest: &SnapshotManifest) -> String {
    let mut items: Vec<String> = manifest
        .files
        .iter()
        .map(|f| format!("f\0{}\0{}\0{}", f.template, f.relative, f.sha256))
        .collect();
    items.extend(
        manifest
            .dirs
            .iter()
            .map(|d| format!("d\0{}\0{}", d.template, d.relative)),
    );
    items.extend(
        manifest
            .registry
            .iter()
            .map(|r| format!("r\0{}\0{}", r.key, r.sha256)),
    );
    items.sort();
    sha256_hex(items.join("\n").as_bytes())
}

pub fn diff_snapshots(from: &SnapshotManifest, to: &SnapshotManifest) -> SnapshotDiff {
    let file_key = |f: &SnapshotFile| format!("{}\0{}", f.template, f.relative);
    let from_files: BTreeMap<String, &SnapshotFile> =
        from.files.iter().map(|f| (file_key(f), f)).collect();
    let to_files: BTreeMap<String, &SnapshotFile> =
        to.files.iter().map(|f| (file_key(f), f)).collect();
    let mut files = Vec::new();
    for (key, old) in &from_files {
        match to_files.get(key) {
            Some(new) => {
                let kind = if old.sha256 == new.sha256 {
                    DiffKind::Unchanged
                } else {
                    DiffKind::Modified
                };
                files.push(FileDiff {
                    template: old.template.clone(),
                    relative: old.relative.clone(),
                    kind,
                    old_size: Some(old.size),
                    new_size: Some(new.size),
                    old_sha256: Some(old.sha256.clone()),
                    new_sha256: Some(new.sha256.clone()),
                });
            }
            None => files.push(FileDiff {
                template: old.template.clone(),
                relative: old.relative.clone(),
                kind: DiffKind::Removed,
                old_size: Some(old.size),
                new_size: None,
                old_sha256: Some(old.sha256.clone()),
                new_sha256: None,
            }),
        }
    }
    for (key, new) in &to_files {
        if !from_files.contains_key(key) {
            files.push(FileDiff {
                template: new.template.clone(),
                relative: new.relative.clone(),
                kind: DiffKind::Added,
                old_size: None,
                new_size: Some(new.size),
                old_sha256: None,
                new_sha256: Some(new.sha256.clone()),
            });
        }
    }
    files.sort_by(|a, b| {
        a.relative
            .cmp(&b.relative)
            .then_with(|| a.template.cmp(&b.template))
    });

    let from_reg: BTreeMap<&str, &RegistryBlob> =
        from.registry.iter().map(|r| (r.key.as_str(), r)).collect();
    let to_reg: BTreeMap<&str, &RegistryBlob> =
        to.registry.iter().map(|r| (r.key.as_str(), r)).collect();
    let mut registry = Vec::new();
    for (key, old) in &from_reg {
        let kind = match to_reg.get(key) {
            Some(new) if old.sha256 == new.sha256 => DiffKind::Unchanged,
            Some(_) => DiffKind::Modified,
            None => DiffKind::Removed,
        };
        registry.push(RegistryDiff {
            key: key.to_string(),
            kind,
        });
    }
    for key in to_reg.keys() {
        if !from_reg.contains_key(key) {
            registry.push(RegistryDiff {
                key: key.to_string(),
                kind: DiffKind::Added,
            });
        }
    }
    registry.sort_by(|a, b| a.key.cmp(&b.key));

    SnapshotDiff { files, registry }
}

fn plan_restore(
    cfg: &AppConfig,
    shared: &SharedDirs,
    entry: Option<&GameEntry>,
    manifest: &SnapshotManifest,
    game_key: &str,
) -> RestorePlan {
    let mut unmapped = Vec::new();
    let mut warnings = Vec::new();
    let empty = GameEntry::default();
    let entry = entry.unwrap_or(&empty);
    let contexts = path_resolver::build_contexts(cfg, shared, &manifest.game_name, entry);
    let mut cache: BTreeMap<String, Option<(String, PathBuf)>> = BTreeMap::new();
    let policy = cfg.policy(game_key);
    let mut items = Vec::new();

    for file in &manifest.files {
        let cache_key = format!("{}\0{}", file.template, file.base_path);
        let resolved = if let Some(cached) = cache.get(&cache_key) {
            cached.clone()
        } else {
            let resolved = same_machine_base(cfg, shared, file)
                .or_else(|| resolve_from_template(cfg, entry, &contexts, game_key, &policy, file));
            cache.insert(cache_key, resolved.clone());
            resolved
        };
        match resolved {
            Some((_, base)) => match join_relative(&base, &file.relative) {
                Ok(target) => items.push((file.clone(), target)),
                Err(err) => unmapped.push(format!("{}: {err}", file.template)),
            },
            None => {
                if let Some(abs) = same_machine_path(file) {
                    items.push((file.clone(), abs));
                } else {
                    unmapped.push(format!("{} ({})", file.template, file.relative));
                }
            }
        }
    }

    let mut dirs = Vec::new();
    for dir in &manifest.dirs {
        let pseudo = SnapshotFile {
            template: dir.template.clone(),
            relative: dir.relative.clone(),
            abs_path: dir.abs_path.clone(),
            base_path: dir.base_path.clone(),
            size: 0,
            sha256: String::new(),
            blob_id: String::new(),
            mode: dir.mode,
            mtime: 0,
            tags: vec!["save".to_string()],
            os: String::new(),
            store: None,
            symlink: None,
            from_dir: true,
            context: dir.context.clone(),
            chunks: Vec::new(),
        };
        if let Some((_, base)) =
            resolve_from_template(cfg, entry, &contexts, game_key, &policy, &pseudo)
        {
            if let Ok(target) = join_relative(&base, &dir.relative) {
                dirs.push((dir.clone(), target));
            }
        }
    }

    if !unmapped.is_empty() {
        warnings.push(format!(
            "{} file(s) could not be mapped to this OS; use per-game mappings",
            unmapped.len()
        ));
    }
    RestorePlan {
        items,
        dirs,
        registry: manifest
            .registry
            .iter()
            .map(|r| (r.clone(), r.key.clone()))
            .collect(),
        unmapped,
        warnings,
    }
}

fn same_machine_base(
    cfg: &AppConfig,
    shared: &SharedDirs,
    file: &SnapshotFile,
) -> Option<(String, PathBuf)> {
    if file.os != crate::model::Platform::current().as_str() || file.base_path.is_empty() {
        return None;
    }
    let base = PathBuf::from(&file.base_path);
    let reachable = if file.context.is_empty() {
        path_under(&base, &shared.home)
            || cfg
                .roots
                .iter()
                .any(|root| path_under(&base, &root.resolved_path()))
    } else if file.context == "native" {
        // Native saves live in OS folders; using the captured path is correct on
        // the same machine regardless of which configured root produced it.
        true
    } else {
        cfg.roots.iter().any(|root| {
            root_label(root) == file.context && path_under(&base, &root.resolved_path())
        })
    };
    if !reachable {
        return None;
    }
    if base.exists() || base.parent().map(|p| p.exists()).unwrap_or(false) {
        Some((file.template.clone(), base))
    } else {
        None
    }
}

fn root_label(root: &crate::config::RootConfig) -> String {
    match root.kind {
        crate::config::RootKind::Steam => "steam".to_string(),
        crate::config::RootKind::Home => "home".to_string(),
        crate::config::RootKind::Wine => "wine".to_string(),
        crate::config::RootKind::AndroidShared => "android-shared".to_string(),
        crate::config::RootKind::Other => root.store.clone().unwrap_or_else(|| "other".to_string()),
    }
}

fn path_under(path: &Path, root: &Path) -> bool {
    let canonical = |value: &Path| fs::canonicalize(value).unwrap_or_else(|_| value.to_path_buf());
    let path = canonical(path);
    let root = canonical(root);
    if path.starts_with(&root) {
        return true;
    }
    #[cfg(windows)]
    {
        path.to_string_lossy()
            .to_lowercase()
            .starts_with(&root.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn same_machine_path(file: &SnapshotFile) -> Option<PathBuf> {
    if file.os != crate::model::Platform::current().as_str() {
        return None;
    }
    let path = PathBuf::from(&file.abs_path);
    if path.parent().map(|p| p.exists()).unwrap_or(false) {
        Some(path)
    } else {
        None
    }
}

fn resolve_from_template(
    cfg: &AppConfig,
    entry: &GameEntry,
    contexts: &[path_resolver::ResolveContext],
    game_key: &str,
    policy: &crate::config::GamePolicy,
    file: &SnapshotFile,
) -> Option<(String, PathBuf)> {
    // 1. Explicit per-game mappings.
    let mut mappings = cfg.mappings.get(game_key).cloned().unwrap_or_default();
    mappings.extend(policy.mappings.clone());
    for mapping in &mappings {
        if mapping.from == file.template {
            if let Some(resolved) = resolve_mapping(&mapping.to, contexts, file.from_dir) {
                return Some(resolved);
            }
        }
    }

    // 2. Same template on the current OS.
    for ctx in ordered_contexts(contexts, file.store.as_deref(), &file.context) {
        if let Some(base) = template_base(&file.template, ctx, file.from_dir) {
            return Some((file.template.clone(), base));
        }
    }

    // 3. Cross-OS heuristic: find a template for this game that applies here.
    let mut best: Option<(i32, String, PathBuf)> = None;
    let file_name = file.relative.rsplit('/').next().unwrap_or(&file.relative);
    for (candidate, spec) in &entry.files {
        if candidate == &file.template {
            continue;
        }
        if !tags_overlap(&spec.tags, &file.tags) {
            continue;
        }
        for ctx in ordered_contexts(contexts, file.store.as_deref(), &file.context) {
            if !path_resolver::when_matches(&spec.when, ctx) {
                continue;
            }
            let Some(base) = template_base(candidate, ctx, file.from_dir) else {
                continue;
            };
            let mut score = 0;
            if spec.tags == file.tags {
                score += 6;
            }
            if candidate.contains(file_name) {
                score += 4;
            }
            if spec.tags.iter().any(|t| t == "save") {
                score += 2;
            }
            if ctx.store == file.store {
                score += 3;
            }
            if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
                best = Some((score, candidate.clone(), base));
            }
        }
    }
    if let Some((score, template, base)) = best {
        if score >= 6 {
            return Some((template, base));
        }
    }
    None
}

fn resolve_mapping(
    to: &str,
    contexts: &[path_resolver::ResolveContext],
    from_dir: bool,
) -> Option<(String, PathBuf)> {
    if to.contains('<') {
        for ctx in contexts {
            if let Some(base) = template_base(to, ctx, from_dir) {
                return Some((to.to_string(), base));
            }
        }
        None
    } else {
        mapped_target(to, from_dir).map(|base| (to.to_string(), base))
    }
}

fn ordered_contexts<'a>(
    contexts: &'a [path_resolver::ResolveContext],
    store: Option<&str>,
    origin_context: &str,
) -> Vec<&'a path_resolver::ResolveContext> {
    let mut ordered: Vec<_> = contexts.iter().collect();
    ordered.sort_by_key(|c| {
        let mut rank = 0i32;
        if !origin_context.is_empty() && c.label == origin_context {
            rank -= 100;
        }
        if let Some(store) = store {
            if c.store
                .as_deref()
                .map(|s| s.eq_ignore_ascii_case(store))
                .unwrap_or(false)
            {
                rank -= 10;
            }
        }
        rank
    });
    ordered
}

fn tags_overlap(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    a.iter()
        .any(|x| b.iter().any(|y| x.eq_ignore_ascii_case(y)))
}

fn mapped_target(to: &str, from_dir: bool) -> Option<PathBuf> {
    if to.contains('<') {
        return None;
    }
    let looks_absolute =
        to.starts_with('/') || to.starts_with('~') || (to.len() >= 2 && to.as_bytes()[1] == b':');
    if !looks_absolute {
        return None;
    }
    let path = expand_home(to);
    if from_dir || path.is_dir() {
        Some(path)
    } else {
        path.parent().map(|p| p.to_path_buf())
    }
}

fn template_base(
    template: &str,
    ctx: &path_resolver::ResolveContext,
    from_dir: bool,
) -> Option<PathBuf> {
    let expanded = path_resolver::expand_template(template, ctx).ok()?;
    let expanded = expand_home(&expanded);
    let pattern = expanded.to_string_lossy().into_owned();
    let has_wildcard = pattern.contains('*') || pattern.contains('?') || pattern.contains('[');
    let prefix = glob_path::literal_prefix(&pattern);
    let base = if from_dir {
        if has_wildcard {
            prefix
        } else {
            PathBuf::from(&pattern)
        }
    } else if has_wildcard {
        prefix
    } else {
        PathBuf::from(&pattern).parent()?.to_path_buf()
    };
    if base.is_file() {
        return None;
    }
    if base.ancestors().any(|p| p.exists()) {
        Some(base)
    } else {
        None
    }
}

struct LoadedRestore {
    meta: SnapshotMeta,
    snapshot: SnapshotManifest,
    plan: RestorePlan,
}

#[allow(clippy::too_many_arguments)]
fn load_restore(
    cfg: &AppConfig,
    key: &CryptoKey,
    remote: &dyn Remote,
    shared: &SharedDirs,
    manifest: &Manifest,
    game_key: &str,
    snapshot_id: Option<&str>,
    require_all: bool,
) -> Result<LoadedRestore> {
    let gid = game_id(key, game_key);
    let meta = match snapshot_id {
        Some(id) => remote.get_snapshot(id)?,
        None => remote
            .head(&gid)?
            .ok_or_else(|| Error::NotFound(format!("no snapshots for {game_key}")))?,
    };
    if meta.game_id != gid {
        return Err(Error::other("snapshot does not belong to this game"));
    }
    let policy = cfg.policy(game_key);
    if policy.portability == Portability::SameMachine && meta.device_id != cfg.device_id {
        return Err(Error::other(format!(
            "{game_key} is marked same-machine; refusing to restore a snapshot from another device"
        )));
    }
    let snapshot = fetch_snapshot_manifest(cfg, key, remote, &meta)?;
    if !snapshot.game_key.is_empty() && snapshot.game_key != game_key {
        return Err(Error::other(format!(
            "snapshot belongs to {} ({}), not {game_key}",
            snapshot.game_name, snapshot.game_key
        )));
    }
    let entry = manifest
        .find(&snapshot.game_name)
        .map(|(_, e)| e)
        .or_else(|| manifest.find(game_key).map(|(_, e)| e));
    if entry.is_none() {
        tracing::warn!("game {} not found in current manifest", snapshot.game_name);
    }
    let mut plan = plan_restore(cfg, shared, entry.as_ref(), &snapshot, game_key);
    if policy.portability == Portability::SameAccount && meta.device_id != cfg.device_id {
        plan.warnings.push(
            "this game is marked same-account; make sure the target store account matches"
                .to_string(),
        );
    }
    if require_all && !plan.unmapped.is_empty() {
        return Err(Error::other(format!(
            "{} file(s) could not be mapped: {}",
            plan.unmapped.len(),
            plan.unmapped.join(", ")
        )));
    }
    Ok(LoadedRestore {
        meta,
        snapshot,
        plan,
    })
}

/// Inspect what a restore would do without downloading blobs or writing files.
#[allow(clippy::too_many_arguments)]
pub fn preview_restore(
    cfg: &AppConfig,
    key: &CryptoKey,
    remote: &dyn Remote,
    shared: &SharedDirs,
    manifest: &Manifest,
    game_key: &str,
    snapshot_id: Option<&str>,
    require_all: bool,
) -> Result<RestorePreview> {
    let LoadedRestore { meta, plan, .. } = load_restore(
        cfg,
        key,
        remote,
        shared,
        manifest,
        game_key,
        snapshot_id,
        require_all,
    )?;
    let mut files = Vec::with_capacity(plan.items.len());
    let mut bytes = 0u64;
    for (file, target) in &plan.items {
        bytes += file.size;
        let write_target = resolve_write_target(target);
        let action = if write_target.exists() {
            match fs::metadata(&write_target) {
                Ok(local) if local.len() != file.size => PreviewAction::Overwrite,
                Ok(_) => {
                    let (_, local_sha) = sha256_file(&write_target)?;
                    if local_sha == file.sha256 {
                        PreviewAction::Unchanged
                    } else {
                        PreviewAction::Overwrite
                    }
                }
                Err(_) => PreviewAction::Overwrite,
            }
        } else {
            PreviewAction::Create
        };
        files.push(RestorePreviewItem {
            target: write_target.to_string_lossy().into_owned(),
            relative: file.relative.clone(),
            action,
            size: file.size,
        });
    }
    Ok(RestorePreview {
        game_key: game_key.to_string(),
        snapshot_id: meta.id,
        snapshot_created_at: meta.created_at,
        files,
        dirs: plan.dirs.len(),
        registry: plan.registry.len(),
        bytes,
        unmapped: plan.unmapped,
        warnings: plan.warnings,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn restore_snapshot(
    cfg: &AppConfig,
    key: &CryptoKey,
    remote: &dyn Remote,
    state: &mut LocalState,
    shared: &SharedDirs,
    manifest: &Manifest,
    game_key: &str,
    snapshot_id: Option<&str>,
    options: &RestoreOptions,
) -> Result<RestoreReport> {
    let LoadedRestore {
        meta,
        snapshot,
        plan,
    } = load_restore(
        cfg,
        key,
        remote,
        shared,
        manifest,
        game_key,
        snapshot_id,
        options.require_all,
    )?;
    if options.dry_run {
        return Ok(RestoreReport {
            game_key: game_key.to_string(),
            snapshot_id: meta.id,
            files_written: plan.items.len(),
            dirs_created: plan.dirs.len(),
            registry_imported: plan.registry.len(),
            bytes: plan.items.iter().map(|(f, _)| f.size).sum(),
            backup_dir: None,
            unmapped: plan.unmapped,
            warnings: plan.warnings,
        });
    }

    let mut warnings = plan.warnings;
    let mut backup_dir = None;
    let mut backup_records: Vec<serde_json::Value> = Vec::new();
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let ts = format!("{ts}-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let backup_root = crate::config::backups_dir().join(game_key).join(&ts);
    let mut files_written = 0usize;
    let mut dirs_created = 0usize;
    let mut bytes_written = 0u64;
    let mut blob_cache: HashMap<String, Vec<u8>> = HashMap::new();

    for (dir, target) in &plan.dirs {
        fs::create_dir_all(target)?;
        set_file_mode(target, dir.mode)?;
        dirs_created += 1;
    }

    for (file, target) in &plan.items {
        let write_target = resolve_write_target(target);
        if write_target.exists() && options.backup {
            fs::create_dir_all(&backup_root)?;
            let name = write_target
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "file".to_string());
            let backup_path = backup_root.join(format!("{files_written:04}_{name}"));
            fs::copy(&write_target, &backup_path)?;
            backup_records.push(serde_json::json!({
                "original": write_target.to_string_lossy(),
                "backup": backup_path.to_string_lossy(),
            }));
            backup_dir = Some(backup_root.to_string_lossy().into_owned());
        }
        if let Some(parent) = write_target.parent() {
            fs::create_dir_all(parent)?;
        }
        if file.chunks.is_empty() {
            let cipher = if let Some(cached) = blob_cache.get(&file.blob_id) {
                cached.clone()
            } else {
                let fetched = remote.get_blob(&file.blob_id)?;
                blob_cache.insert(file.blob_id.clone(), fetched.clone());
                fetched
            };
            let plaintext = decode_content_blob(key, &cipher, &file.sha256)?;
            atomic_write(&write_target, &plaintext)?;
            set_file_mode(&write_target, file.mode)?;
            if file.mtime > 0 {
                let modified = std::time::UNIX_EPOCH
                    + std::time::Duration::from_secs(file.mtime.max(0) as u64);
                if let Ok(handle) = fs::OpenOptions::new().write(true).open(&write_target) {
                    let times = fs::FileTimes::new().set_modified(modified);
                    let _ = handle.set_times(times);
                }
            }
            bytes_written += plaintext.len() as u64;
        } else {
            write_chunked_target(key, remote, file, &write_target)?;
            bytes_written += file.size;
        }
        files_written += 1;
    }

    let mut registry_imported = 0usize;
    if crate::model::Platform::current() == crate::model::Platform::Windows {
        for (reg, key_name) in &plan.registry {
            let cipher = if let Some(cached) = blob_cache.get(&reg.blob_id) {
                cached.clone()
            } else {
                let fetched = remote.get_blob(&reg.blob_id)?;
                blob_cache.insert(reg.blob_id.clone(), fetched.clone());
                fetched
            };
            let plaintext = decode_content_blob(key, &cipher, &reg.sha256)?;
            if options.backup {
                if let Ok(existing) = crate::registry::export_key(key_name) {
                    fs::create_dir_all(&backup_root)?;
                    let path = backup_root.join(format!("registry_{registry_imported}.reg"));
                    fs::write(&path, existing)?;
                    backup_records.push(serde_json::json!({
                        "registry": key_name,
                        "backup": path.to_string_lossy(),
                    }));
                    backup_dir = Some(backup_root.to_string_lossy().into_owned());
                }
            }
            crate::registry::import_key(&plaintext)?;
            registry_imported += 1;
        }
    } else if !plan.registry.is_empty() {
        warnings.push(format!(
            "{} registry key(s) skipped: registry saves are Windows-only",
            plan.registry.len()
        ));
    }

    if !backup_records.is_empty() {
        fs::create_dir_all(&backup_root)?;
        fs::write(
            backup_root.join("restore.json"),
            serde_json::to_vec_pretty(&backup_records)?,
        )?;
    }

    let mut game = state.game(game_key);
    game.last_remote_snapshot = Some(meta.id.clone());
    game.last_snapshot_id = Some(meta.id.clone());
    game.last_known_head = Some(meta.id.clone());
    game.last_synced_at = Some(now_rfc3339());
    if plan.unmapped.is_empty() {
        game.last_local_fingerprint = Some(snapshot_fingerprint(&snapshot));
    } else {
        game.last_local_fingerprint = None;
    }
    state.set_game(game_key, game);
    state.save()?;

    Ok(RestoreReport {
        game_key: game_key.to_string(),
        snapshot_id: meta.id,
        files_written,
        dirs_created,
        registry_imported,
        bytes: bytes_written,
        backup_dir,
        unmapped: plan.unmapped,
        warnings,
    })
}

fn resolve_write_target(target: &Path) -> PathBuf {
    if let Ok(meta) = fs::symlink_metadata(target) {
        if meta.file_type().is_symlink() {
            if let Ok(real) = fs::canonicalize(target) {
                return real;
            }
        }
    }
    target.to_path_buf()
}

fn write_chunked_target(
    key: &CryptoKey,
    remote: &dyn Remote,
    file: &SnapshotFile,
    target: &Path,
) -> Result<()> {
    let parent = target
        .parent()
        .ok_or_else(|| Error::Path(format!("no parent for {}", target.display())))?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut whole = Sha256::new();
    {
        let handle = temp.as_file_mut();
        for chunk in &file.chunks {
            let cipher = remote.get_blob(&chunk.blob_id)?;
            let plaintext = decode_content_blob(key, &cipher, &chunk.sha256)?;
            if plaintext.len() as u64 != chunk.size {
                return Err(Error::crypto("chunk size mismatch"));
            }
            whole.update(&plaintext);
            handle.write_all(&plaintext)?;
        }
        handle.sync_all()?;
    }
    let actual = hex::encode(whole.finalize());
    if actual != file.sha256 {
        return Err(Error::crypto("chunked file hash mismatch"));
    }
    set_file_mode(temp.path(), file.mode)?;
    if file.mtime > 0 {
        let modified =
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(file.mtime.max(0) as u64);
        let times = fs::FileTimes::new().set_modified(modified);
        let _ = temp.as_file().set_times(times);
    }
    #[cfg(windows)]
    {
        if target.exists() {
            let _ = fs::remove_file(target);
        }
    }
    temp.persist(target).map_err(|err| Error::Io(err.error))?;
    Ok(())
}

fn decide(
    local_has: bool,
    remote_has: bool,
    local_changed: bool,
    remote_changed: bool,
) -> SyncAction {
    match (local_has, remote_has) {
        (false, false) => SyncAction::Noop,
        (false, true) => {
            if remote_changed {
                SyncAction::Download
            } else {
                SyncAction::Noop
            }
        }
        (true, false) => SyncAction::Upload,
        (true, true) => {
            if local_changed && remote_changed {
                SyncAction::Conflict
            } else if local_changed {
                SyncAction::Upload
            } else if remote_changed {
                SyncAction::Download
            } else {
                SyncAction::Noop
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn sync_game(
    cfg: &AppConfig,
    key: &CryptoKey,
    remote: &dyn Remote,
    state: &mut LocalState,
    shared: &SharedDirs,
    manifest: &Manifest,
    scanned: &ScannedGame,
    options: &ScanOptions,
    strategy: ConflictStrategy,
    dry_run: bool,
) -> Result<SyncReport> {
    let game_key = &scanned.game_key;
    let gid = game_id(key, game_key);
    let policy = cfg.policy(game_key);
    if policy.portability == Portability::Manual {
        let head = remote.head(&gid)?;
        return Ok(SyncReport {
            game_key: game_key.clone(),
            game_name: scanned.game_name.clone(),
            action: SyncAction::Noop,
            local_fingerprint: String::new(),
            remote_head_before: head.as_ref().map(|h| h.id.clone()),
            remote_head_after: head.map(|h| h.id),
            snapshot_id: None,
            message: "manual portability: use `backup`/`restore` explicitly".to_string(),
        });
    }
    let head = remote.head(&gid)?;
    let captured = capture_game(scanned, options, state)?;
    let local_fp = captured.fingerprint();
    let local_has = !captured.files.is_empty() || !captured.registry.is_empty();
    let game_state = state.game(game_key);
    let mut local_changed = game_state.last_local_fingerprint.as_deref() != Some(local_fp.as_str());
    if !local_has && game_state.last_local_fingerprint.is_none() {
        local_changed = false;
    }
    if !local_has
        && head.is_some()
        && game_state.last_local_fingerprint.is_some()
        && !cfg.propagate_deletions
    {
        let head_id = head.as_ref().map(|h| h.id.clone());
        return Ok(SyncReport {
            game_key: game_key.clone(),
            game_name: scanned.game_name.clone(),
            action: SyncAction::Noop,
            local_fingerprint: local_fp,
            remote_head_before: head_id.clone(),
            remote_head_after: head_id,
            snapshot_id: None,
            message: "local saves are missing; refusing to delete remote snapshots \
                      (set propagate_deletions=true to allow)"
                .to_string(),
        });
    }
    let remote_changed = match (&head, &game_state.last_remote_snapshot) {
        (Some(h), Some(last)) => &h.id != last,
        (Some(_), None) => true,
        (None, Some(_)) => true,
        (None, None) => false,
    };
    let action = decide(local_has, head.is_some(), local_changed, remote_changed);

    let head_before = head.as_ref().map(|h| h.id.clone());
    let mut report = SyncReport {
        game_key: game_key.clone(),
        game_name: scanned.game_name.clone(),
        action,
        local_fingerprint: local_fp.clone(),
        remote_head_before: head_before.clone(),
        remote_head_after: head_before.clone(),
        snapshot_id: None,
        message: String::new(),
    };

    if dry_run {
        report.message = format!("would {:?}", action).to_lowercase();
        return Ok(report);
    }

    match action {
        SyncAction::Noop => {
            report.message = "already in sync".to_string();
        }
        SyncAction::Upload => {
            if !cfg.auto_push {
                report.message = "local changes detected, but auto_push is disabled".to_string();
                return Ok(report);
            }
            let backup = upload_snapshot(
                cfg,
                key,
                remote,
                state,
                &captured,
                head_before.clone(),
                false,
                false,
                None,
            )?;
            report.action = SyncAction::Upload;
            report.remote_head_after = Some(backup.snapshot_id.clone());
            report.snapshot_id = Some(backup.snapshot_id);
            report.message = format!(
                "uploaded {} file(s), {}",
                backup.files,
                crate::util::human_bytes(backup.bytes)
            );
        }
        SyncAction::Download => {
            if !cfg.auto_pull {
                report.message = "remote changes detected, but auto_pull is disabled".to_string();
                return Ok(report);
            }
            let restore = restore_snapshot(
                cfg,
                key,
                remote,
                state,
                shared,
                manifest,
                game_key,
                head_before.as_deref(),
                &RestoreOptions {
                    backup: cfg.backup_before_restore,
                    dry_run: false,
                    require_all: false,
                },
            )?;
            report.remote_head_after = Some(restore.snapshot_id.clone());
            report.snapshot_id = Some(restore.snapshot_id);
            report.message = format!(
                "downloaded {} file(s), {}",
                restore.files_written,
                crate::util::human_bytes(restore.bytes)
            );
        }
        SyncAction::Conflict => {
            report.message = "both local and remote changed".to_string();
            match strategy {
                ConflictStrategy::Remote => {
                    let restore = restore_snapshot(
                        cfg,
                        key,
                        remote,
                        state,
                        shared,
                        manifest,
                        game_key,
                        head_before.as_deref(),
                        &RestoreOptions {
                            backup: true,
                            dry_run: false,
                            require_all: false,
                        },
                    )?;
                    report.remote_head_after = Some(restore.snapshot_id.clone());
                    report.snapshot_id = Some(restore.snapshot_id);
                    report.message = "conflict: kept remote snapshot".to_string();
                }
                ConflictStrategy::Local => {
                    let backup = upload_snapshot(
                        cfg,
                        key,
                        remote,
                        state,
                        &captured,
                        head_before.clone(),
                        true,
                        false,
                        Some("conflict: local wins".to_string()),
                    )?;
                    report.remote_head_after = Some(backup.snapshot_id.clone());
                    report.snapshot_id = Some(backup.snapshot_id);
                    report.message = "conflict: kept local snapshot".to_string();
                }
                ConflictStrategy::KeepBoth => {
                    let backup = upload_snapshot(
                        cfg,
                        key,
                        remote,
                        state,
                        &captured,
                        head_before.clone(),
                        true,
                        true,
                        Some("conflict: local branch".to_string()),
                    )?;
                    report.snapshot_id = Some(backup.snapshot_id);
                    report.message =
                        "conflict: uploaded local copy as a branch; remote head unchanged"
                            .to_string();
                }
                ConflictStrategy::Newest => {
                    let local_mtime = captured.files.iter().map(|f| f.mtime).max().unwrap_or(0);
                    let remote_time = head
                        .as_ref()
                        .and_then(|h| chrono::DateTime::parse_from_rfc3339(&h.created_at).ok())
                        .map(|d| d.timestamp())
                        .unwrap_or(0);
                    if local_mtime >= remote_time {
                        let backup = upload_snapshot(
                            cfg,
                            key,
                            remote,
                            state,
                            &captured,
                            head_before.clone(),
                            true,
                            false,
                            Some("conflict: newest local".to_string()),
                        )?;
                        report.remote_head_after = Some(backup.snapshot_id.clone());
                        report.snapshot_id = Some(backup.snapshot_id);
                        report.message = "conflict: local is newest, uploaded".to_string();
                    } else {
                        let restore = restore_snapshot(
                            cfg,
                            key,
                            remote,
                            state,
                            shared,
                            manifest,
                            game_key,
                            head_before.as_deref(),
                            &RestoreOptions {
                                backup: true,
                                dry_run: false,
                                require_all: false,
                            },
                        )?;
                        report.remote_head_after = Some(restore.snapshot_id.clone());
                        report.snapshot_id = Some(restore.snapshot_id);
                        report.message = "conflict: remote is newest, restored".to_string();
                    }
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decisions() {
        assert_eq!(decide(false, false, false, false), SyncAction::Noop);
        assert_eq!(decide(true, false, true, false), SyncAction::Upload);
        assert_eq!(decide(false, true, false, true), SyncAction::Download);
        assert_eq!(decide(true, true, false, true), SyncAction::Download);
        assert_eq!(decide(true, true, true, false), SyncAction::Upload);
        assert_eq!(decide(true, true, true, true), SyncAction::Conflict);
        assert_eq!(decide(true, true, false, false), SyncAction::Noop);
    }
}
