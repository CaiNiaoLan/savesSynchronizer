use crate::config::AppConfig;
use crate::util::slugify;
use crate::{Error, Result};
use std::collections::HashSet;
use sysinfo::{ProcessesToUpdate, System};

/// A point-in-time snapshot of process names. Reuse it when checking many games.
#[derive(Clone, Debug, Default)]
pub struct ProcessSnapshot {
    names: HashSet<String>,
}

impl ProcessSnapshot {
    pub fn current() -> Self {
        let mut system = System::new();
        system.refresh_processes(ProcessesToUpdate::All, true);
        let mut names = HashSet::new();
        for process in system.processes().values() {
            let name = normalize_process_name(&process.name().to_string_lossy());
            if !name.is_empty() {
                names.insert(name);
            }
            if let Some(exe) = process.exe() {
                let stem = exe
                    .file_stem()
                    .map(|s| normalize_process_name(&s.to_string_lossy()))
                    .unwrap_or_default();
                if !stem.is_empty() {
                    names.insert(stem);
                }
            }
        }
        Self { names }
    }

    pub fn is_running(&self, wanted: &[String]) -> Option<String> {
        for name in wanted {
            let name = normalize_process_name(name);
            if !name.is_empty() && self.names.contains(&name) {
                return Some(name);
            }
        }
        None
    }
}

pub fn is_running(names: &[String]) -> Option<String> {
    ProcessSnapshot::current().is_running(names)
}

fn normalize_process_name(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

pub fn is_emulator(game_name: &str) -> bool {
    let slug = slugify(game_name);
    [
        "retroarch",
        "dolphin",
        "pcsx2",
        "rpcs3",
        "yuzu",
        "ryujinx",
        "cemu",
        "ppsspp",
        "duckstation",
        "melonds",
        "mgba",
        "citra",
        "azahar",
        "vita3k",
        "xemu",
        "xenia",
        "scummvm",
        "mame",
        "shadps4",
        "drastic",
        "aethersx2",
        "nethersx2",
    ]
    .iter()
    .any(|e| slug == *e || slug.starts_with(e))
}

/// Refuse to touch a save while the game (or a relevant emulator) is running.
pub fn ensure_game_not_running(cfg: &AppConfig, game_key: &str, game_name: &str) -> Result<()> {
    let policy = cfg.policy(game_key);
    let mut names: Vec<String> = policy.processes.clone();
    names.push(game_name.to_string());
    names.push(game_key.to_string());
    if is_emulator(game_name) {
        names.extend(cfg.guard_processes.iter().cloned());
    }
    if let Some(found) = is_running(&names) {
        return Err(Error::other(format!(
            "{game_name} appears to be running ({found}); close it before syncing"
        )));
    }
    Ok(())
}
