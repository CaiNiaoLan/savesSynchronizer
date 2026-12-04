//! User-managed custom games and save paths.
//!
//! Custom entries live in `<manifest_dir>/custom.yaml` using the same format as
//! the Ludusavi manifest. They are merged after the primary manifest, so adding
//! a path under an existing title augments it; a new title creates a custom game.

use crate::config;
use crate::manifest::Manifest;
use crate::model::{FileSpec, GameEntry};
use crate::util::{atomic_write, slugify};
use crate::{Error, Result};
use indexmap::IndexMap;
use std::fs;
use std::path::PathBuf;

pub fn custom_manifest_path() -> PathBuf {
    config::manifest_dir().join("custom.yaml")
}

pub fn load_custom() -> Result<IndexMap<String, GameEntry>> {
    let path = custom_manifest_path();
    if !path.exists() {
        return Ok(IndexMap::new());
    }
    let text = fs::read_to_string(&path)?;
    if text.trim().is_empty() {
        return Ok(IndexMap::new());
    }
    let custom: IndexMap<String, GameEntry> = serde_yaml::from_str(&text)
        .map_err(|e| Error::manifest(format!("{}: {e}", path.display())))?;
    Ok(custom)
}

pub fn save_custom(custom: &IndexMap<String, GameEntry>) -> Result<()> {
    fs::create_dir_all(config::manifest_dir())?;
    let text = serde_yaml::to_string(custom)?;
    atomic_write(&custom_manifest_path(), text.as_bytes())
}

pub fn validate_path(path: &str) -> Result<()> {
    let path = path.trim();
    if path.is_empty() {
        return Err(Error::config("empty save path"));
    }
    let absolute = path.starts_with('/')
        || path.starts_with('~')
        || path.starts_with('<')
        || path.starts_with('%')
        || path.starts_with("\\\\")
        || (path.len() >= 2 && path.as_bytes()[1] == b':');
    if !absolute {
        return Err(Error::config(format!(
            "save path must be absolute, start with ~, or use a placeholder like <home>: {path}"
        )));
    }
    if path.contains("..") {
        return Err(Error::config(format!(
            "save path must not contain '..': {path}"
        )));
    }
    Ok(())
}

/// Resolve an existing canonical title when possible, otherwise use the query.
pub fn resolve_game_name(manifest: Option<&Manifest>, query: &str) -> (String, String) {
    if let Some(manifest) = manifest {
        if let Some((name, _)) = manifest.find(query) {
            return (name.clone(), slugify(&name));
        }
    }
    (query.to_string(), slugify(query))
}

pub fn find_custom_key(custom: &IndexMap<String, GameEntry>, query: &str) -> Option<String> {
    if let Some((key, _)) = custom.get_key_value(query) {
        return Some(key.clone());
    }
    let slug = slugify(query);
    custom.keys().find(|key| slugify(key) == slug).cloned()
}

/// Add one or more save paths to a game, creating a custom entry if needed.
pub fn add_paths(
    manifest: Option<&Manifest>,
    query: &str,
    paths: &[String],
    tag: &str,
    install_dir: Option<&str>,
) -> Result<String> {
    for path in paths {
        validate_path(path)?;
    }
    let (canonical, _) = resolve_game_name(manifest, query);
    let mut custom = load_custom()?;
    let entry = custom.entry(canonical.clone()).or_default();
    for path in paths {
        entry.files.insert(
            path.trim().to_string(),
            FileSpec {
                tags: vec![tag.to_string()],
                when: Vec::new(),
            },
        );
    }
    if let Some(dir) = install_dir {
        entry.install_dir.insert(
            dir.to_string(),
            serde_yaml::Value::Mapping(serde_yaml::Mapping::new()),
        );
    }
    save_custom(&custom)?;
    Ok(canonical)
}

pub fn remove_path(query: &str, template: &str) -> Result<()> {
    let mut custom = load_custom()?;
    let Some(key) = find_custom_key(&custom, query) else {
        return Err(Error::NotFound(format!(
            "{query} is not in the custom manifest"
        )));
    };
    let Some(entry) = custom.get_mut(&key) else {
        return Err(Error::NotFound(format!(
            "{query} is not in the custom manifest"
        )));
    };
    if entry.files.shift_remove(template).is_none() {
        return Err(Error::NotFound(format!(
            "path {template} is not in the custom manifest; use `games exclude` to hide built-in paths"
        )));
    }
    if entry.files.is_empty() && entry.install_dir.is_empty() {
        custom.shift_remove(&key);
    }
    save_custom(&custom)
}

pub fn remove_game(query: &str) -> Result<()> {
    let mut custom = load_custom()?;
    let Some(key) = find_custom_key(&custom, query) else {
        return Err(Error::NotFound(format!(
            "{query} is not in the custom manifest"
        )));
    };
    custom.shift_remove(&key);
    save_custom(&custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_custom_paths() {
        assert!(validate_path(r"D:\游戏\存档").is_ok());
        assert!(validate_path("<home>/游戏/存档").is_ok());
        assert!(validate_path("~/游戏/存档").is_ok());
        assert!(validate_path("游戏/存档").is_err());
    }
}
