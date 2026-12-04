use crate::model::GameEntry;
use crate::util::slugify;
use crate::{Error, Result};
use indexmap::IndexMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const PRIMARY_MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/refs/heads/data/data/manifest.yaml";
pub const EMULATORS_MANIFEST: &str = include_str!("../../../assets/manifests/emulators.yaml");

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    pub games: IndexMap<String, GameEntry>,
    pub sources: Vec<PathBuf>,
    pub etag: Option<String>,
}

impl Manifest {
    pub fn parse(yaml: &str) -> Result<Self> {
        let games: IndexMap<String, GameEntry> = serde_yaml::from_str(yaml)?;
        Ok(Self {
            games,
            sources: Vec::new(),
            etag: None,
        })
    }

    pub fn load_file(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)?;
        let mut manifest =
            Self::parse(&text).map_err(|e| Error::manifest(format!("{}: {e}", path.display())))?;
        manifest.sources.push(path.to_path_buf());
        Ok(manifest)
    }

    /// Load the primary manifest plus every supplementary YAML in `dir`.
    /// The bundled emulator manifest is merged first so user files can override it.
    pub fn load_dir(dir: &Path) -> Result<Self> {
        let mut manifest = Manifest::default();
        let bundled = Self::parse(EMULATORS_MANIFEST)
            .map_err(|e| Error::manifest(format!("bundled emulator manifest: {e}")))?;
        manifest.merge(bundled);
        manifest.sources.push(PathBuf::from("<bundled:emulators>"));

        let primary = dir.join("manifest.yaml");
        if primary.exists() {
            let m = Self::load_file(&primary)?;
            manifest.merge(m);
        }

        let mut files = yaml_files(dir)?;
        // Also support the older `<dir>/manifests` layout.
        if dir.join("manifests").is_dir() {
            files.extend(yaml_files(&dir.join("manifests"))?);
        }
        files.sort();
        files.dedup();
        for file in files {
            if file == primary {
                continue;
            }
            let m = Self::load_file(&file)?;
            manifest.merge(m);
        }
        Ok(manifest)
    }

    pub fn merge(&mut self, other: Manifest) {
        self.sources.extend(other.sources);
        if other.etag.is_some() {
            self.etag = other.etag;
        }
        for (name, entry) in other.games {
            match self.games.get_mut(&name) {
                Some(existing) => existing.merge_from(entry),
                None => {
                    self.games.insert(name, entry);
                }
            }
        }
    }

    pub fn find(&self, query: &str) -> Option<(String, GameEntry)> {
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        if let Some(entry) = self.games.get(query) {
            return Some((
                query.to_string(),
                self.follow_alias(query, entry.clone(), 0),
            ));
        }
        let lower = query.to_lowercase();
        let slug = slugify(query);
        for (name, entry) in &self.games {
            if name.to_lowercase() == lower || slugify(name) == slug {
                return Some((name.clone(), self.follow_alias(name, entry.clone(), 0)));
            }
        }
        // Nickname / alias lookup.
        for (name, entry) in &self.games {
            if let Some(alias) = &entry.alias {
                if alias.to_lowercase() == lower || slugify(alias) == slug {
                    return Some((name.clone(), self.follow_alias(name, entry.clone(), 0)));
                }
            }
        }
        None
    }

    fn follow_alias(&self, name: &str, entry: GameEntry, depth: usize) -> GameEntry {
        if depth > 5 {
            return entry;
        }
        if let Some(alias) = entry.alias.as_ref() {
            if let Some((_, target)) = self.find(alias) {
                return self.follow_alias(alias, target, depth + 1);
            }
        }
        let _ = name;
        entry
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &GameEntry)> {
        self.games.iter()
    }

    pub fn len(&self) -> usize {
        self.games.len()
    }

    pub fn is_empty(&self) -> bool {
        self.games.is_empty()
    }

    /// Write the bundled emulator manifest to `<dir>/emulators.yaml` if absent.
    pub fn install_bundled_emulators(dir: &Path) -> Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let target = dir.join("emulators.yaml");
        if !target.exists() {
            crate::util::atomic_write(&target, EMULATORS_MANIFEST.as_bytes())?;
        }
        Ok(target)
    }
}

fn yaml_files(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .map(|ext| ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml"))
                    .unwrap_or(false)
        })
        .collect();
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ludusavi_sample() {
        let yaml = r#"
An Example Game:
  files:
    "<base>/saves":
      tags: [save]
    "<home>/settings.json":
      when:
        - os: linux
      tags: [config]
  steam:
    id: 123
  cloud:
    steam: true
"#;
        let m = Manifest::parse(yaml).unwrap();
        let (key, entry) = m.find("an example game").unwrap();
        assert_eq!(key, "An Example Game");
        assert_eq!(entry.steam_ids(), vec![123]);
        assert!(entry.has_any_save());
    }

    #[test]
    fn bundled_emulators_parse() {
        let m = Manifest::parse(EMULATORS_MANIFEST).unwrap();
        assert!(m.games.contains_key("RetroArch"));
        assert!(m.games.contains_key("Dolphin"));
    }
}
