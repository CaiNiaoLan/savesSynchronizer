use crate::config::{AppConfig, RootKind};
use crate::detect;
use crate::model::{Constraint, GameEntry, Platform};
use crate::util::expand_home;
use crate::{Error, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct WinDirs {
    pub appdata: PathBuf,
    pub local_appdata: PathBuf,
    pub local_low: PathBuf,
    pub documents: PathBuf,
    pub public: PathBuf,
    pub programdata: PathBuf,
    pub windir: PathBuf,
    pub user_name: String,
}

impl WinDirs {
    #[cfg(windows)]
    pub fn native() -> Option<Self> {
        let home = dirs::home_dir()?;
        let profile = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or(home);
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| profile.join("AppData/Roaming"));
        let local_appdata = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| profile.join("AppData/Local"));
        let local_low = profile.join("AppData/LocalLow");
        let documents = dirs::document_dir().unwrap_or_else(|| profile.join("Documents"));
        let public = std::env::var_os("PUBLIC")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"));
        let programdata = std::env::var_os("PROGRAMDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let user_name = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_string());
        Some(Self {
            appdata,
            local_appdata,
            local_low,
            documents,
            public,
            programdata,
            windir,
            user_name,
        })
    }

    #[cfg(not(windows))]
    pub fn native() -> Option<Self> {
        None
    }

    /// Build Windows folders inside a Wine / Proton prefix.
    pub fn for_prefix(prefix: &Path) -> Self {
        let drive_c = if prefix.join("drive_c").is_dir() {
            prefix.join("drive_c")
        } else {
            prefix.to_path_buf()
        };
        let users = drive_c.join("users");
        let mut user_name = "steamuser".to_string();
        let mut user_dir = users.join(&user_name);
        if !user_dir.is_dir() {
            user_name = fs::read_dir(&users)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .find(|n| {
                    !n.eq_ignore_ascii_case("Public")
                        && !n.eq_ignore_ascii_case("Default")
                        && !n.eq_ignore_ascii_case("All Users")
                })
                .unwrap_or_else(|| "steamuser".to_string());
            user_dir = users.join(&user_name);
        }
        Self {
            appdata: user_dir.join("AppData/Roaming"),
            local_appdata: user_dir.join("AppData/Local"),
            local_low: user_dir.join("AppData/LocalLow"),
            documents: user_dir.join("Documents"),
            public: users.join("Public"),
            programdata: drive_c.join("ProgramData"),
            windir: drive_c.join("windows"),
            user_name,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SharedDirs {
    pub platform: Platform,
    pub home: PathBuf,
    pub xdg_data: PathBuf,
    pub xdg_config: PathBuf,
    pub win_native: Option<WinDirs>,
    pub os_user_name: String,
    pub store_user_id: Option<String>,
}

impl SharedDirs {
    pub fn new(cfg: &AppConfig) -> Self {
        let platform = Platform::current();
        #[allow(unused_mut)]
        let mut home = cfg
            .home_override
            .as_ref()
            .map(|p| expand_home(p))
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        #[cfg(target_os = "android")]
        {
            if cfg.home_override.is_none() {
                let shared = PathBuf::from("/storage/emulated/0");
                if shared.is_dir() {
                    home = shared;
                }
            }
        }
        let xdg_data = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let xdg_config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let os_user_name = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "user".to_string());
        let store_user_id = cfg.store_user_id.clone().or_else(|| {
            detect::steam_main_root(&cfg.roots).and_then(|root| detect::detect_steam_user_id(&root))
        });
        Self {
            platform,
            home,
            xdg_data,
            xdg_config,
            win_native: WinDirs::native(),
            os_user_name,
            store_user_id,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolveContext {
    pub platform: Platform,
    pub home: PathBuf,
    pub xdg_data: PathBuf,
    pub xdg_config: PathBuf,
    pub win: Option<WinDirs>,
    pub game_name: String,
    pub base: Option<PathBuf>,
    pub root: Option<PathBuf>,
    pub store: Option<String>,
    pub store_game_id: Option<String>,
    pub store_user_id: Option<String>,
    pub os_user_name: String,
    pub windows_compatible: bool,
    pub label: String,
}

fn base_context(shared: &SharedDirs, game_name: &str) -> ResolveContext {
    ResolveContext {
        platform: shared.platform,
        home: shared.home.clone(),
        xdg_data: shared.xdg_data.clone(),
        xdg_config: shared.xdg_config.clone(),
        win: shared.win_native.clone(),
        game_name: game_name.to_string(),
        base: None,
        root: None,
        store: None,
        store_game_id: None,
        store_user_id: shared.store_user_id.clone(),
        os_user_name: shared.os_user_name.clone(),
        windows_compatible: shared.platform.is_windows_family() || shared.win_native.is_some(),
        label: "native".to_string(),
    }
}

pub fn build_contexts(
    cfg: &AppConfig,
    shared: &SharedDirs,
    game_name: &str,
    entry: &GameEntry,
) -> Vec<ResolveContext> {
    let mut out = vec![base_context(shared, game_name)];
    for root in &cfg.roots {
        let path = root.resolved_path();
        match root.kind {
            RootKind::Steam => {
                let base = resolve_base(&path, Some("steam"), entry, game_name);
                let store_game_id = entry.steam_ids().first().map(|id| id.to_string());
                let win = if shared.platform.is_windows_family() {
                    shared.win_native.clone()
                } else {
                    entry
                        .steam_ids()
                        .iter()
                        .find_map(|id| detect::find_compat_prefix(&path, *id))
                        .map(|pfx| WinDirs::for_prefix(&pfx))
                };
                let mut ctx = base_context(shared, game_name);
                ctx.base = Some(base);
                ctx.root = Some(path);
                ctx.store = Some("steam".to_string());
                ctx.store_game_id = store_game_id;
                ctx.windows_compatible = ctx.win.is_some();
                ctx.win = win;
                ctx.label = "steam".to_string();
                out.push(ctx);
            }
            RootKind::Other => {
                let store = root.store.clone();
                let base = resolve_base(&path, store.as_deref(), entry, game_name);
                let mut ctx = base_context(shared, game_name);
                ctx.base = Some(base);
                ctx.root = Some(path);
                ctx.store = store.clone();
                ctx.windows_compatible = ctx.win.is_some();
                ctx.label = store.unwrap_or_else(|| "other".to_string());
                out.push(ctx);
            }
            RootKind::Wine => {
                let win = Some(WinDirs::for_prefix(&path));
                let mut ctx = base_context(shared, game_name);
                ctx.root = Some(path);
                ctx.store = root.store.clone();
                ctx.win = win;
                ctx.windows_compatible = true;
                ctx.label = "wine".to_string();
                out.push(ctx);
            }
            RootKind::Home => {
                let mut ctx = base_context(shared, game_name);
                ctx.home = path.clone();
                ctx.root = Some(path);
                ctx.label = "home".to_string();
                out.push(ctx);
            }
            RootKind::AndroidShared => {
                let mut ctx = base_context(shared, game_name);
                ctx.home = path.clone();
                ctx.root = Some(path.clone());
                ctx.base = Some(path);
                ctx.label = "android-shared".to_string();
                out.push(ctx);
            }
        }
    }

    // Synthetic store contexts let non-root paths (e.g. Microsoft Store
    // `Packages/...` or Epic `AppData/...`) satisfy `store:` constraints even
    // when only Steam roots were auto-detected. Path existence filters the rest.
    for store in ["epic", "gog", "microsoft", "origin", "uplay", "discord"] {
        if out.iter().any(|ctx| ctx.store.as_deref() == Some(store)) {
            continue;
        }
        let mut ctx = base_context(shared, game_name);
        ctx.store = Some(store.to_string());
        ctx.label = store.to_string();
        ctx.windows_compatible = ctx.win.is_some();
        out.push(ctx);
    }

    let mut seen = BTreeSet::new();
    out.retain(|ctx| {
        let key = format!(
            "{}|{}|{}|{}|{}|{}",
            ctx.base
                .as_ref()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            ctx.root
                .as_ref()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            ctx.home.to_string_lossy().to_lowercase(),
            ctx.win
                .as_ref()
                .map(|w| w.appdata.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            ctx.store.clone().unwrap_or_default(),
            ctx.store_user_id.clone().unwrap_or_default(),
        );
        seen.insert(key)
    });
    out
}

pub fn resolve_base(
    root: &Path,
    store: Option<&str>,
    entry: &GameEntry,
    game_name: &str,
) -> PathBuf {
    let dir = if store == Some("steam") {
        root.join("steamapps").join("common")
    } else {
        root.to_path_buf()
    };
    let names = entry.install_names(game_name);
    for name in &names {
        let candidate = dir.join(name);
        if candidate.is_dir() {
            return candidate;
        }
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                if names.iter().any(|n| n.eq_ignore_ascii_case(&file_name)) {
                    return entry.path();
                }
            }
        }
    }
    dir.join(
        names
            .first()
            .cloned()
            .unwrap_or_else(|| game_name.to_string()),
    )
}

pub fn when_matches(when: &[Constraint], ctx: &ResolveContext) -> bool {
    if when.is_empty() {
        return true;
    }
    when.iter().any(|c| constraint_matches(c, ctx))
}

fn constraint_matches(c: &Constraint, ctx: &ResolveContext) -> bool {
    if let Some(os) = &c.os {
        let ok = match Platform::parse(os) {
            Some(Platform::Windows) => ctx.platform == Platform::Windows || ctx.windows_compatible,
            Some(Platform::Dos) => ctx.platform == Platform::Dos,
            Some(other) => other == ctx.platform,
            None => false,
        };
        if !ok {
            return false;
        }
    }
    if let Some(store) = &c.store {
        let ok = ctx
            .store
            .as_ref()
            .map(|s| s.eq_ignore_ascii_case(store))
            .unwrap_or(false);
        if !ok {
            return false;
        }
    }
    true
}

pub fn expand_template(template: &str, ctx: &ResolveContext) -> Result<String> {
    let mut out = String::with_capacity(template.len() + 32);
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut name = String::new();
            let mut closed = false;
            for c in chars.by_ref() {
                if c == '>' {
                    closed = true;
                    break;
                }
                name.push(c);
            }
            if !closed {
                out.push('<');
                out.push_str(&name);
                continue;
            }
            let value = match name.as_str() {
                "root" => path_or_err(ctx.root.as_deref(), "root")?,
                "game" => ctx.game_name.clone(),
                "base" => path_or_err(ctx.base.as_deref(), "base")?,
                "home" => ctx.home.to_string_lossy().into_owned(),
                "storeGameId" => ctx.store_game_id.clone().ok_or_else(|| {
                    Error::Path("placeholder <storeGameId> is unavailable".into())
                })?,
                "storeUserId" => ctx.store_user_id.clone().ok_or_else(|| {
                    Error::Path("placeholder <storeUserId> is unavailable".into())
                })?,
                "osUserName" => ctx.os_user_name.clone(),
                "winAppData" => win_path(ctx, |w| &w.appdata, "winAppData")?,
                "winLocalAppData" => win_path(ctx, |w| &w.local_appdata, "winLocalAppData")?,
                "winLocalAppDataLow" => win_path(ctx, |w| &w.local_low, "winLocalAppDataLow")?,
                "winDocuments" => win_path(ctx, |w| &w.documents, "winDocuments")?,
                "winPublic" => win_path(ctx, |w| &w.public, "winPublic")?,
                "winProgramData" => win_path(ctx, |w| &w.programdata, "winProgramData")?,
                "winDir" => win_path(ctx, |w| &w.windir, "winDir")?,
                "xdgData" => ctx.xdg_data.to_string_lossy().into_owned(),
                "xdgConfig" => ctx.xdg_config.to_string_lossy().into_owned(),
                other => {
                    return Err(Error::Path(format!(
                        "unknown path placeholder <{other}> in {template}"
                    )));
                }
            };
            out.push_str(&value);
        } else {
            out.push(ch);
        }
    }
    Ok(expand_env_percent(&out))
}

fn path_or_err(path: Option<&Path>, name: &str) -> Result<String> {
    path.map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| {
            Error::Path(format!(
                "placeholder <{name}> is unavailable in this context"
            ))
        })
}

fn win_path(
    ctx: &ResolveContext,
    get: impl Fn(&WinDirs) -> &PathBuf,
    name: &str,
) -> Result<String> {
    let win = ctx.win.as_ref().ok_or_else(|| {
        Error::Path(format!(
            "placeholder <{name}> requires a Windows or Wine context"
        ))
    })?;
    Ok(get(win).to_string_lossy().into_owned())
}

fn expand_env_percent(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '%' {
            if let Some(end) = bytes[i + 1..].iter().position(|c| *c == '%') {
                let end = i + 1 + end;
                let name: String = bytes[i + 1..end].iter().collect();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    if let Ok(value) = std::env::var(&name) {
                        out.push_str(&value);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Constraint;

    fn ctx() -> ResolveContext {
        ResolveContext {
            platform: Platform::Linux,
            home: PathBuf::from("/home/u"),
            xdg_data: PathBuf::from("/home/u/.local/share"),
            xdg_config: PathBuf::from("/home/u/.config"),
            win: None,
            game_name: "Celeste".into(),
            base: Some(PathBuf::from("/games/Celeste")),
            root: Some(PathBuf::from("/games")),
            store: Some("steam".into()),
            store_game_id: Some("504230".into()),
            store_user_id: Some("12345".into()),
            os_user_name: "u".into(),
            windows_compatible: false,
            label: "test".into(),
        }
    }

    #[test]
    fn expands_placeholders() {
        let c = ctx();
        assert_eq!(
            expand_template("<base>/Saves/<storeUserId>/x", &c).unwrap(),
            "/games/Celeste/Saves/12345/x"
        );
        assert!(expand_template("<winAppData>/x", &c).is_err());
    }

    #[test]
    fn constraints_respect_store() {
        let c = ctx();
        let when = vec![Constraint {
            os: Some("linux".into()),
            store: Some("steam".into()),
        }];
        assert!(when_matches(&when, &c));
        let when = vec![Constraint {
            os: Some("linux".into()),
            store: Some("gog".into()),
        }];
        assert!(!when_matches(&when, &c));
    }
}
