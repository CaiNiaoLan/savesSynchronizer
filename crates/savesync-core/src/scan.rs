use crate::config::AppConfig;
use crate::glob_path;
use crate::manifest::Manifest;
use crate::model::GameEntry;
use crate::path_resolver::{self, ResolveContext, SharedDirs};
use crate::util::{expand_home, relative_to_slash};
use crate::{Error, Result};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Clone, Debug)]
pub struct ScanOptions {
    pub include_config: bool,
    pub include_save_states: bool,
    pub exclude_globs: Vec<String>,
    pub max_file_size: u64,
}

impl ScanOptions {
    pub fn from_config(cfg: &AppConfig, game_key: &str) -> Self {
        Self {
            include_config: cfg.include_config_for(game_key),
            include_save_states: cfg.include_save_states_for(game_key),
            exclude_globs: cfg.exclude_globs.clone(),
            max_file_size: cfg.max_file_size,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScannedFile {
    pub template: String,
    pub base: PathBuf,
    pub relative: String,
    pub abs_path: PathBuf,
    pub tags: Vec<String>,
    pub store: Option<String>,
    pub os: String,
    /// True when the manifest path referred to a directory rather than a file.
    pub from_dir: bool,
    pub context: String,
}

#[derive(Clone, Debug)]
pub struct ScannedDir {
    pub template: String,
    pub base: PathBuf,
    pub relative: String,
    pub abs_path: PathBuf,
    pub context: String,
}

#[derive(Clone, Debug)]
pub struct ScannedGame {
    pub game_key: String,
    pub game_name: String,
    pub entry: GameEntry,
    pub files: Vec<ScannedFile>,
    pub dirs: Vec<ScannedDir>,
    pub warnings: Vec<String>,
    pub source_store: Option<String>,
}

impl ScannedGame {
    pub fn is_installed(&self) -> bool {
        !self.files.is_empty() || !self.dirs.is_empty()
    }

    pub fn total_bytes(&self) -> u64 {
        self.files
            .iter()
            .filter_map(|f| fs::metadata(&f.abs_path).ok().map(|m| m.len()))
            .sum()
    }
}

#[derive(Default)]
struct Collector {
    files: BTreeMap<String, ScannedFile>,
    dirs: BTreeMap<String, ScannedDir>,
    warnings: Vec<String>,
}

pub fn scan_game(
    cfg: &AppConfig,
    shared: &SharedDirs,
    game_key: &str,
    game_name: &str,
    entry: &GameEntry,
    options: &ScanOptions,
) -> Result<ScannedGame> {
    let policy = cfg.policy(game_key);
    if policy.disabled {
        return Ok(ScannedGame {
            game_key: game_key.to_string(),
            game_name: game_name.to_string(),
            entry: entry.clone(),
            files: Vec::new(),
            dirs: Vec::new(),
            warnings: vec!["game is disabled in config".to_string()],
            source_store: None,
        });
    }
    let contexts = path_resolver::build_contexts(cfg, shared, game_name, entry);
    let exclude = build_excludes(&options.exclude_globs)?;
    let mut collector = Collector::default();
    if let Some(cloud) = &entry.cloud {
        let mut providers = Vec::new();
        for (name, enabled) in [
            ("steam", cloud.steam),
            ("epic", cloud.epic),
            ("gog", cloud.gog),
            ("origin", cloud.origin),
            ("uplay", cloud.uplay),
        ] {
            if enabled == Some(true) {
                providers.push(name);
            }
        }
        if !providers.is_empty() {
            collector.warnings.push(format!(
                "store cloud saves are enabled ({}); disable them for this game to avoid conflicting sync",
                providers.join(", ")
            ));
        }
    }

    for (template, spec) in &entry.files {
        if policy.exclude_templates.iter().any(|t| t == template) {
            continue;
        }
        if !tags_selected(
            &spec.tags,
            options.include_config,
            options.include_save_states,
        ) {
            continue;
        }
        for ctx in &contexts {
            if !path_resolver::when_matches(&spec.when, ctx) {
                continue;
            }
            let expanded = match path_resolver::expand_template(template, ctx) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let expanded = expand_home(&expanded);
            let pattern = expanded.to_string_lossy().into_owned();
            let prefix = glob_path::literal_prefix(&pattern);
            if !prefix.exists() {
                continue;
            }
            let matches = match glob_path::expand(&pattern) {
                Ok(m) => m,
                Err(err) => {
                    collector.warnings.push(format!("{template}: {err}"));
                    continue;
                }
            };
            for matched in matches {
                collect_match(
                    &mut collector,
                    template,
                    spec,
                    ctx,
                    &matched,
                    &exclude,
                    options.max_file_size,
                );
            }
        }
    }

    // Only keep empty directories (directories that contain no captured file).
    let files: Vec<ScannedFile> = collector.files.into_values().collect();
    let installed = !files.is_empty() || !collector.dirs.is_empty();
    let file_paths: Vec<String> = files.iter().map(|f| path_key(&f.abs_path)).collect();
    let dirs: Vec<ScannedDir> = collector
        .dirs
        .into_values()
        .filter(|d| {
            let key = path_key(&d.abs_path);
            let prefix = format!("{key}{}", std::path::MAIN_SEPARATOR);
            !file_paths
                .iter()
                .any(|p| p.starts_with(&prefix) || p == &key)
        })
        .collect();

    let source_store = files.iter().find_map(|f| f.store.clone());

    Ok(ScannedGame {
        game_key: game_key.to_string(),
        game_name: game_name.to_string(),
        entry: if installed {
            entry.clone()
        } else {
            GameEntry::default()
        },
        files,
        dirs,
        warnings: collector.warnings,
        source_store,
    })
}

fn collect_match(
    collector: &mut Collector,
    template: &str,
    spec: &crate::model::FileSpec,
    ctx: &ResolveContext,
    matched: &glob_path::PathMatch,
    exclude: &Option<GlobSet>,
    max_file_size: u64,
) {
    if matched.is_dir {
        let walker = WalkDir::new(&matched.path)
            .follow_links(true)
            .max_depth(64)
            .into_iter();
        for item in walker {
            let entry = match item {
                Ok(e) => e,
                Err(err) => {
                    collector
                        .warnings
                        .push(format!("{}: {err}", matched.path.display()));
                    continue;
                }
            };
            let path = entry.path();
            if entry.file_type().is_dir() {
                let rel = path
                    .strip_prefix(&matched.base)
                    .map(relative_to_slash)
                    .unwrap_or_default();
                if rel.is_empty() {
                    continue;
                }
                if is_excluded(exclude, path, &rel) {
                    continue;
                }
                let key = path_key(path);
                collector.dirs.entry(key).or_insert_with(|| ScannedDir {
                    template: template.to_string(),
                    base: matched.base.clone(),
                    relative: rel,
                    abs_path: path.to_path_buf(),
                    context: ctx.label.clone(),
                });
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = match path.strip_prefix(&matched.base) {
                Ok(p) => relative_to_slash(p),
                Err(_) => continue,
            };
            if rel.is_empty() || is_excluded(exclude, path, &rel) {
                continue;
            }
            match fs::metadata(path) {
                Ok(meta) if meta.len() > max_file_size => {
                    collector.warnings.push(format!(
                        "skipping {} ({} bytes exceeds max_file_size)",
                        path.display(),
                        meta.len()
                    ));
                    continue;
                }
                _ => {}
            }
            let key = path_key(path);
            collector.files.entry(key).or_insert_with(|| ScannedFile {
                template: template.to_string(),
                base: matched.base.clone(),
                relative: rel,
                abs_path: path.to_path_buf(),
                tags: spec.tags.clone(),
                store: ctx.store.clone(),
                os: ctx.platform.as_str().to_string(),
                from_dir: true,
                context: ctx.label.clone(),
            });
        }
    } else if matched.path.is_file() {
        let rel = matched
            .path
            .strip_prefix(&matched.base)
            .map(relative_to_slash)
            .unwrap_or_else(|_| {
                matched
                    .path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
        if rel.is_empty() || is_excluded(exclude, &matched.path, &rel) {
            return;
        }
        match fs::metadata(&matched.path) {
            Ok(meta) if meta.len() > max_file_size => {
                collector.warnings.push(format!(
                    "skipping {} ({} bytes exceeds max_file_size)",
                    matched.path.display(),
                    meta.len()
                ));
                return;
            }
            _ => {}
        }
        let key = path_key(&matched.path);
        collector.files.entry(key).or_insert_with(|| ScannedFile {
            template: template.to_string(),
            base: matched.base.clone(),
            relative: rel,
            abs_path: matched.path.clone(),
            tags: spec.tags.clone(),
            store: ctx.store.clone(),
            os: ctx.platform.as_str().to_string(),
            from_dir: false,
            context: ctx.label.clone(),
        });
    }
}

fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if cfg!(any(windows, target_os = "macos")) {
        s.to_lowercase()
    } else {
        s
    }
}

pub fn build_excludes(patterns: &[String]) -> Result<Option<GlobSet>> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = GlobBuilder::new(pattern)
            .case_insensitive(cfg!(any(windows, target_os = "macos")))
            .build()
            .map_err(|e| Error::config(format!("invalid exclude glob {pattern:?}: {e}")))?;
        builder.add(glob);
    }
    let set = builder
        .build()
        .map_err(|e| Error::config(format!("invalid exclude globs: {e}")))?;
    Ok(Some(set))
}

fn is_excluded(exclude: &Option<GlobSet>, abs: &Path, relative: &str) -> bool {
    let Some(set) = exclude else {
        return false;
    };
    if set.is_match(abs) {
        return true;
    }
    let slash_abs = abs.to_string_lossy().replace('\\', "/");
    set.is_match(&slash_abs) || set.is_match(relative)
}

pub fn tags_selected(tags: &[String], include_config: bool, include_states: bool) -> bool {
    if tags.is_empty() {
        return true;
    }
    tags.iter().any(|tag| {
        let tag = tag.to_ascii_lowercase();
        if tag == "save" {
            return true;
        }
        if include_config && tag == "config" {
            return true;
        }
        if include_states && (tag.starts_with("save-state") || tag == "save-meta") {
            return true;
        }
        false
    })
}

/// Find installed games across the whole manifest.
pub fn scan_all(
    cfg: &AppConfig,
    shared: &SharedDirs,
    manifest: &Manifest,
    options: &ScanOptions,
) -> Vec<ScannedGame> {
    let mut out = Vec::new();
    for (name, entry) in manifest.iter() {
        if entry.files.is_empty() && entry.registry.is_empty() {
            continue;
        }
        if entry.alias.is_some() && entry.files.is_empty() {
            continue;
        }
        let game_key = crate::util::slugify(name);
        match scan_game(cfg, shared, &game_key, name, entry, options) {
            Ok(game) => {
                if game.is_installed() {
                    out.push(game);
                }
            }
            Err(err) => {
                tracing::debug!("scan failed for {name}: {err}");
            }
        }
    }
    out
}

pub fn find_installed(
    cfg: &AppConfig,
    shared: &SharedDirs,
    manifest: &Manifest,
    query: &str,
) -> Result<Option<ScannedGame>> {
    let Some((name, entry)) = manifest.find(query) else {
        return Ok(None);
    };
    let game_key = crate::util::slugify(&name);
    let options = ScanOptions::from_config(cfg, &game_key);
    let game = scan_game(cfg, shared, &game_key, &name, &entry, &options)?;
    if game.is_installed() {
        Ok(Some(game))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_policy() {
        assert!(tags_selected(&["save".into()], false, false));
        assert!(!tags_selected(&["config".into()], false, false));
        assert!(tags_selected(&["config".into()], true, false));
        assert!(!tags_selected(&["save-states".into()], false, false));
        assert!(tags_selected(&["save-states".into()], false, true));
    }
}
