use crate::model::Platform;
use crate::{Error, Result};
use std::path::Path;

pub fn normalize_key(key: &str) -> String {
    key.replace('/', "\\")
}

#[cfg(windows)]
pub fn export_key(key: &str) -> Result<Vec<u8>> {
    use std::fs;
    use std::process::Command;
    let temp = tempfile::NamedTempFile::new()?;
    let path = temp.path().to_string_lossy().into_owned();
    let normalized = normalize_key(key);
    let output = Command::new("reg")
        .args(["export", &normalized, &path, "/y"])
        .output()?;
    if !output.status.success() {
        return Err(Error::other(format!(
            "reg export failed for {key}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(fs::read(temp.path())?)
}

#[cfg(not(windows))]
pub fn export_key(key: &str) -> Result<Vec<u8>> {
    Err(Error::other(format!(
        "registry export is only supported on Windows (key: {key})"
    )))
}

#[cfg(windows)]
pub fn import_key(bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::process::Command;
    let mut temp = tempfile::NamedTempFile::new()?;
    temp.write_all(bytes)?;
    temp.flush()?;
    let output = Command::new("reg")
        .args(["import", &temp.path().to_string_lossy()])
        .output()?;
    if !output.status.success() {
        return Err(Error::other(format!(
            "reg import failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn import_key(bytes: &[u8]) -> Result<()> {
    let _ = bytes;
    Err(Error::other(
        "registry import is only supported on Windows".to_string(),
    ))
}

pub fn registry_supported(platform: Platform, store: Option<&str>) -> bool {
    let _ = store;
    platform == Platform::Windows
}

pub fn key_name(key: &str) -> String {
    normalize_key(key)
        .replace('\\', "/")
        .replace("HKEY_CURRENT_USER", "HKCU")
        .replace("HKEY_LOCAL_MACHINE", "HKLM")
}

pub fn _unused(_path: &Path) {}
