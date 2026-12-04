use crate::model::Platform;
use crate::registry;
use crate::scan::{ScanOptions, ScannedGame};
use crate::state::{CachedHash, LocalState};
use crate::util::{file_mode, file_mtime, sha256_file, sha256_hex};
use crate::{Error, Result};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct CapturedFile {
    pub template: String,
    pub base: PathBuf,
    pub relative: String,
    pub abs_path: PathBuf,
    pub size: u64,
    pub sha256: String,
    pub mode: u32,
    pub mtime: i64,
    pub tags: Vec<String>,
    pub os: String,
    pub store: Option<String>,
    pub symlink: Option<String>,
    pub from_dir: bool,
    pub context: String,
}

#[derive(Clone, Debug)]
pub struct CapturedDir {
    pub template: String,
    pub base: PathBuf,
    pub relative: String,
    pub abs_path: PathBuf,
    pub mode: u32,
    pub context: String,
}

#[derive(Clone, Debug)]
pub struct CapturedRegistry {
    pub key: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct CapturedGame {
    pub game_key: String,
    pub game_name: String,
    pub os: String,
    pub store: Option<String>,
    pub files: Vec<CapturedFile>,
    pub dirs: Vec<CapturedDir>,
    pub registry: Vec<CapturedRegistry>,
    pub warnings: Vec<String>,
    /// True when a file could not be read consistently (changed/locked).
    pub unstable: bool,
}

impl CapturedGame {
    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum::<u64>()
            + self
                .registry
                .iter()
                .map(|r| r.bytes.len() as u64)
                .sum::<u64>()
    }

    pub fn fingerprint(&self) -> String {
        let mut items: Vec<String> = self
            .files
            .iter()
            .map(|f| format!("f\0{}\0{}\0{}", f.template, f.relative, f.sha256))
            .collect();
        items.extend(
            self.dirs
                .iter()
                .map(|d| format!("d\0{}\0{}", d.template, d.relative)),
        );
        items.extend(
            self.registry
                .iter()
                .map(|r| format!("r\0{}\0{}", r.key, r.sha256)),
        );
        items.sort();
        sha256_hex(items.join("\n").as_bytes())
    }
}

pub fn capture_game(
    scanned: &ScannedGame,
    options: &ScanOptions,
    state: &mut LocalState,
) -> Result<CapturedGame> {
    let mut warnings = scanned.warnings.clone();
    let mut unstable = false;
    let mut files = Vec::with_capacity(scanned.files.len());
    for file in &scanned.files {
        match capture_file(file, state) {
            Ok(captured) => files.push(captured),
            Err(err) => {
                unstable = true;
                warnings.push(format!("{}: {err}", file.abs_path.display()));
            }
        }
    }
    let dirs: Vec<CapturedDir> = scanned
        .dirs
        .iter()
        .map(|d| CapturedDir {
            template: d.template.clone(),
            base: d.base.clone(),
            relative: d.relative.clone(),
            abs_path: d.abs_path.clone(),
            mode: file_mode(&d.abs_path),
            context: d.context.clone(),
        })
        .collect();

    let mut registry_entries = Vec::new();
    if Platform::current() == Platform::Windows {
        for (key, spec) in &scanned.entry.registry {
            if !crate::scan::tags_selected(
                &spec.tags,
                options.include_config,
                options.include_save_states,
            ) {
                continue;
            }
            if !registry_when_matches(spec, scanned.source_store.as_deref()) {
                continue;
            }
            match registry::export_key(key) {
                Ok(bytes) => {
                    let sha256 = sha256_hex(&bytes);
                    registry_entries.push(CapturedRegistry {
                        key: key.clone(),
                        bytes,
                        sha256,
                    });
                }
                Err(err) => warnings.push(format!("registry {key}: {err}")),
            }
        }
    }

    let store = files
        .iter()
        .find_map(|f| f.store.clone())
        .or_else(|| scanned.source_store.clone());
    Ok(CapturedGame {
        game_key: scanned.game_key.clone(),
        game_name: scanned.game_name.clone(),
        os: Platform::current().as_str().to_string(),
        store,
        files,
        dirs,
        registry: registry_entries,
        warnings,
        unstable,
    })
}

fn capture_file(file: &crate::scan::ScannedFile, state: &mut LocalState) -> Result<CapturedFile> {
    let abs_key = file.abs_path.to_string_lossy().into_owned();
    let mut last_error = None;
    for _ in 0..2 {
        let meta_before = fs::metadata(&file.abs_path)?;
        let size = meta_before.len();
        let mtime = file_mtime(&file.abs_path);
        let sha256 = if let Some(cached) = state.cached_hash(&abs_key, size, mtime) {
            cached.sha256.clone()
        } else {
            let (_, hash) = sha256_file(&file.abs_path)?;
            state.put_hash(
                abs_key.clone(),
                CachedHash {
                    size,
                    mtime,
                    sha256: hash.clone(),
                },
            );
            hash
        };
        let meta_after = fs::metadata(&file.abs_path)?;
        if meta_after.len() == size && file_mtime(&file.abs_path) == mtime {
            let symlink = fs::symlink_metadata(&file.abs_path)
                .ok()
                .filter(|m| m.file_type().is_symlink())
                .and_then(|_| fs::read_link(&file.abs_path).ok())
                .map(|p| p.to_string_lossy().into_owned());
            return Ok(CapturedFile {
                template: file.template.clone(),
                base: file.base.clone(),
                relative: file.relative.clone(),
                abs_path: file.abs_path.clone(),
                size,
                sha256,
                mode: file_mode(&file.abs_path),
                mtime,
                tags: file.tags.clone(),
                os: file.os.clone(),
                store: file.store.clone(),
                symlink,
                from_dir: file.from_dir,
                context: file.context.clone(),
            });
        }
        last_error = Some(Error::other(format!(
            "file changed while reading: {}",
            file.abs_path.display()
        )));
    }
    Err(last_error.unwrap_or_else(|| Error::other("unstable file")))
}

fn registry_when_matches(spec: &crate::model::RegistrySpec, store: Option<&str>) -> bool {
    if spec.when.is_empty() {
        return true;
    }
    spec.when.iter().any(|c| {
        if let Some(expected) = &c.store {
            store
                .map(|s| s.eq_ignore_ascii_case(expected))
                .unwrap_or(false)
        } else {
            true
        }
    })
}
