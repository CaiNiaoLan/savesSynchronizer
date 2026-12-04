use crate::config::{RootConfig, RootKind};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const STEAM_ID64_BASE: u64 = 76_561_197_960_265_728;

/// Detect default roots for the current platform.
pub fn detect_roots() -> Vec<RootConfig> {
    let mut roots = Vec::new();
    for steam in steam_roots() {
        roots.push(RootConfig {
            kind: RootKind::Steam,
            path: steam.to_string_lossy().into_owned(),
            store: Some("steam".to_string()),
        });
    }
    #[cfg(target_os = "android")]
    {
        // Add shared storage even before the user grants "All files access";
        // a rescan after granting will pick up emulator/game folders.
        roots.push(RootConfig {
            kind: RootKind::AndroidShared,
            path: "/storage/emulated/0".to_string(),
            store: None,
        });
    }
    roots
}

pub fn steam_roots() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        if let Some(p) = steam_root_from_registry() {
            candidates.push(p);
        }
    }
    if let Some(home) = dirs::home_dir() {
        #[cfg(windows)]
        {
            candidates.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
            candidates.push(PathBuf::from(r"C:\Program Files\Steam"));
            candidates.push(home.join("Steam"));
        }
        #[cfg(target_os = "linux")]
        {
            candidates.push(home.join(".steam/steam"));
            candidates.push(home.join(".local/share/Steam"));
            candidates.push(home.join(".var/app/com.valvesoftware.Steam/data/Steam"));
            candidates.push(home.join(".steam/root"));
        }
        #[cfg(target_os = "macos")]
        {
            candidates.push(home.join("Library/Application Support/Steam"));
        }
        #[cfg(target_os = "android")]
        {
            candidates.push(home.join("Steam"));
            candidates.push(PathBuf::from("/storage/emulated/0/Steam"));
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if !candidate.is_dir() {
            continue;
        }
        let canonical = fs::canonicalize(&candidate).unwrap_or(candidate);
        if !roots.iter().any(|r| same_path(r, &canonical)) {
            roots.push(canonical.clone());
        }
        for lib in library_folders(&canonical) {
            let lib = fs::canonicalize(&lib).unwrap_or(lib);
            if lib.is_dir() && !roots.iter().any(|r| same_path(r, &lib)) {
                roots.push(lib);
            }
        }
    }
    roots
}

fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(any(windows, target_os = "macos"))]
    {
        fn normalized(path: &Path) -> String {
            let text = path.to_string_lossy().replace('/', "\\");
            text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()
        }
        normalized(a).eq_ignore_ascii_case(&normalized(b))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        a == b
    }
}

#[cfg(windows)]
fn steam_root_from_registry() -> Option<PathBuf> {
    use std::process::Command;
    let output = Command::new("reg")
        .args(["query", r"HKCU\Software\Valve\Steam", "/v", "SteamPath"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().find(|l| l.contains("SteamPath"))?;
    let value = line.split("REG_SZ").nth(1)?.trim();
    if value.is_empty() {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

/// Parse `steamapps/libraryfolders.vdf` for all `"path"` values.
pub fn library_folders(steam_root: &Path) -> Vec<PathBuf> {
    let path = steam_root.join("steamapps").join("libraryfolders.vdf");
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let mut found: BTreeSet<String> = BTreeSet::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let values = extract_quoted_values(trimmed);
        if values.len() < 2 {
            continue;
        }
        if values[0].eq_ignore_ascii_case("path") {
            found.insert(unescape_vdf(&values[1]));
        } else if values[0].chars().all(|c| c.is_ascii_digit())
            && (values[1].contains('/') || values[1].contains("\\\\") || values[1].contains(':'))
        {
            // Older libraryfolders.vdf format: "1" "D:\\SteamLibrary"
            found.insert(unescape_vdf(&values[1]));
        }
    }
    found.into_iter().map(PathBuf::from).collect()
}

fn extract_quoted(line: &str) -> Option<String> {
    extract_quoted_values(line).into_iter().next()
}

fn extract_quoted_values(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut value = String::new();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    if let Some(next) = chars.next() {
                        value.push(next);
                    }
                } else if c == '"' {
                    break;
                } else {
                    value.push(c);
                }
            }
            out.push(value);
        }
    }
    out
}

fn unescape_vdf(value: &str) -> String {
    value.replace("\\\\", "\\")
}

/// Find the Steam root that contains `userdata` / `config`.
pub fn steam_main_root(roots: &[RootConfig]) -> Option<PathBuf> {
    for root in roots {
        if root.kind == RootKind::Steam {
            let path = root.resolved_path();
            if path.join("userdata").is_dir() || path.join("config").is_dir() {
                return Some(path);
            }
        }
    }
    None
}

/// Determine the 32-bit Steam account id used in `userdata/<id>`.
pub fn detect_steam_user_id(steam_root: &Path) -> Option<String> {
    if let Some(id) = steam_id_from_loginusers(steam_root) {
        return Some(id);
    }
    // Fall back to the numeric userdata folder with the newest mtime / most files.
    let userdata = steam_root.join("userdata");
    let mut best: Option<(u128, usize, String)> = None;
    for entry in fs::read_dir(&userdata).ok()? {
        let Ok(entry) = entry else { continue };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let count = fs::read_dir(entry.path())
            .map(|rd| rd.filter_map(|e| e.ok()).count())
            .unwrap_or(0);
        let candidate = (modified, count, name);
        if best.as_ref().map(|b| candidate > *b).unwrap_or(true) {
            best = Some(candidate);
        }
    }
    best.map(|(_, _, name)| name)
}

fn steam_id_from_loginusers(steam_root: &Path) -> Option<String> {
    let path = steam_root.join("config").join("loginusers.vdf");
    let text = fs::read_to_string(path).ok()?;
    let mut current_id: Option<String> = None;
    let mut block_depth = 0i32;
    let mut most_recent: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(id) = extract_quoted(trimmed) {
            if id.chars().all(|c| c.is_ascii_digit()) && id.len() >= 15 {
                current_id = Some(id);
            }
        }
        if trimmed.contains('{') {
            block_depth += 1;
        }
        if trimmed.contains('}') {
            block_depth -= 1;
            if block_depth <= 1 {
                current_id = None;
            }
        }
        if trimmed.starts_with("\"MostRecent\"") && trimmed.contains("\"1\"") {
            if let Some(id) = &current_id {
                most_recent = Some(id.clone());
            }
        }
    }
    let id64: u64 = most_recent?.parse().ok()?;
    if id64 >= STEAM_ID64_BASE {
        Some((id64 - STEAM_ID64_BASE).to_string())
    } else {
        None
    }
}

pub fn find_compat_prefix(steam_root: &Path, app_id: u64) -> Option<PathBuf> {
    let pfx = steam_root
        .join("steamapps")
        .join("compatdata")
        .join(app_id.to_string())
        .join("pfx");
    if pfx.join("drive_c").is_dir() {
        Some(pfx)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_values() {
        assert_eq!(
            extract_quoted("\"path\"                \"/mnt/games/SteamLibrary\""),
            Some("path".to_string())
        );
    }

    #[test]
    fn steam_id_conversion() {
        assert_eq!((STEAM_ID64_BASE + 12345) - STEAM_ID64_BASE, 12345);
    }
}
