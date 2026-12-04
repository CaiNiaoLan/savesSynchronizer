use crate::{Error, Result};
use globset::{GlobBuilder, GlobMatcher};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug)]
pub struct PathMatch {
    pub path: PathBuf,
    /// Literal directory before the first wildcard. `relative` paths are based on it.
    pub base: PathBuf,
    pub is_dir: bool,
}

pub fn has_wildcard(component: &str) -> bool {
    component.contains('*') || component.contains('?') || component.contains('[')
}

/// Path made of the components before the first wildcard.
pub fn literal_prefix(pattern: &str) -> PathBuf {
    let (start, parts) = split_path(pattern);
    let mut out = start;
    for part in parts {
        if has_wildcard(&part) {
            break;
        }
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn split_path(pattern: &str) -> (PathBuf, Vec<String>) {
    let path = Path::new(pattern);
    let mut start = PathBuf::new();
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => start.push(prefix.as_os_str()),
            Component::RootDir => {
                start.push(std::path::MAIN_SEPARATOR.to_string());
            }
            Component::CurDir => {}
            Component::ParentDir => parts.push("..".to_string()),
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
        }
    }
    (start, parts)
}

fn component_matcher(component: &str) -> Result<GlobMatcher> {
    let mut builder = GlobBuilder::new(component);
    builder
        .literal_separator(true)
        .backslash_escape(false)
        .case_insensitive(cfg!(any(windows, target_os = "macos")));
    let glob = builder
        .build()
        .map_err(|e| Error::Path(format!("invalid glob component {component:?}: {e}")))?;
    Ok(glob.compile_matcher())
}

pub fn expand(pattern: &str) -> Result<Vec<PathMatch>> {
    let (start, parts) = split_path(pattern);
    if parts.iter().any(|p| p == "..") {
        return Err(Error::Path(format!(
            "path traversal rejected in glob: {pattern}"
        )));
    }
    let first = parts.iter().position(|p| has_wildcard(p));
    let mut out = Vec::new();
    match first {
        None => {
            let path = join_parts(&start, &parts);
            if path.exists() {
                let is_dir = path.is_dir();
                let base = if is_dir {
                    path.clone()
                } else {
                    path.parent().unwrap_or(&start).to_path_buf()
                };
                out.push(PathMatch { path, base, is_dir });
            }
        }
        Some(index) => {
            let base = join_parts(&start, &parts[..index]);
            if base.exists() {
                let current = base.clone();
                let rest = &parts[index..];
                recursive_expand(&current, rest, Some(base), &mut out, 0)?;
            }
        }
    }
    Ok(out)
}

fn join_parts(start: &Path, parts: &[String]) -> PathBuf {
    let mut out = start.to_path_buf();
    for part in parts {
        out.push(part);
    }
    out
}

fn recursive_expand(
    current: &Path,
    comps: &[String],
    base: Option<PathBuf>,
    out: &mut Vec<PathMatch>,
    depth: usize,
) -> Result<()> {
    if depth > 128 {
        return Ok(());
    }
    if comps.is_empty() {
        if current.exists() {
            let is_dir = current.is_dir();
            let base = base.unwrap_or_else(|| {
                if is_dir {
                    current.to_path_buf()
                } else {
                    current
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_default()
                }
            });
            out.push(PathMatch {
                path: current.to_path_buf(),
                base,
                is_dir,
            });
        }
        return Ok(());
    }

    let component = &comps[0];
    if component == "**" {
        let next_base = base.clone().or_else(|| Some(current.to_path_buf()));
        recursive_expand(current, &comps[1..], next_base.clone(), out, depth + 1)?;
        if current.is_dir() {
            if let Ok(entries) = fs::read_dir(current) {
                for entry in entries.flatten() {
                    let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    if is_dir {
                        recursive_expand(&entry.path(), comps, next_base.clone(), out, depth + 1)?;
                    }
                }
            }
        }
        return Ok(());
    }

    if has_wildcard(component) {
        if !current.is_dir() {
            return Ok(());
        }
        let matcher = component_matcher(component)?;
        if let Ok(entries) = fs::read_dir(current) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if matcher.is_match(&name) {
                    recursive_expand(&entry.path(), &comps[1..], base.clone(), out, depth + 1)?;
                }
            }
        }
        return Ok(());
    }

    let next = current.join(component);
    if next.exists() {
        recursive_expand(&next, &comps[1..], base, out, depth + 1)?;
    } else if cfg!(any(windows, target_os = "macos")) {
        // The filesystem is usually case-insensitive, but a literal path component
        // from the manifest may use different casing.
        if let Ok(entries) = fs::read_dir(current) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(component)
                {
                    recursive_expand(&entry.path(), &comps[1..], base.clone(), out, depth + 1)?;
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn literal_prefix_of_glob() {
        let p = literal_prefix("/tmp/a/*/b");
        assert_eq!(p, PathBuf::from("/tmp/a"));
    }

    #[test]
    fn expands_star_and_double_star() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        fs::create_dir_all(base.join("saves/sub")).unwrap();
        fs::write(base.join("saves/one.sav"), b"1").unwrap();
        fs::write(base.join("saves/sub/two.sav"), b"2").unwrap();
        fs::write(base.join("saves/ignore.txt"), b"3").unwrap();

        let pattern = format!("{}/*.sav", base.join("saves").display());
        let matches = expand(&pattern).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].base, base.join("saves"));

        let pattern = format!("{}/**/*.sav", base.join("saves").display());
        let matches = expand(&pattern).unwrap();
        assert_eq!(matches.len(), 2);
        for m in matches {
            assert_eq!(m.base, base.join("saves").to_path_buf());
        }
    }
}
