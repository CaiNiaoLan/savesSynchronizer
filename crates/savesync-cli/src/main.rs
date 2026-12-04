use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use savesync_core::capture::capture_game;
use savesync_core::config::{
    self, AppConfig, ConflictStrategy, GamePolicy, Portability, RootConfig, RootKind,
};
use savesync_core::crypto::CryptoKey;
use savesync_core::custom;
use savesync_core::manifest::{Manifest, PRIMARY_MANIFEST_URL};
use savesync_core::model::RegisterDeviceRequest;
use savesync_core::path_resolver::SharedDirs;
use savesync_core::remote::{HttpRemote, Remote};
use savesync_core::scan::{self, ScanOptions, ScannedGame};
use savesync_core::state::{LocalState, StateLock};
use savesync_core::sync::{self, DiffKind, PreviewAction, RestoreOptions};
use savesync_core::util::{human_bytes, slugify};
use serde::Serialize;
use std::fs;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

#[derive(Parser, Debug)]
#[command(
    name = "savesync",
    version,
    about = "Cross-platform, encrypted game save synchronizer"
)]
struct Cli {
    /// Alternate config file (defaults to the OS config directory).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Read the sync passphrase from this file (first line).
    #[arg(long, global = true, env = "SAVESYNC_PASSPHRASE_FILE")]
    passphrase_file: Option<PathBuf>,
    /// Print machine-readable JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Create an account, derive an encryption key and configure this device.
    Init {
        #[arg(long)]
        server: String,
        #[arg(long)]
        username: String,
        #[arg(long)]
        password: Option<String>,
        #[arg(long)]
        device_name: Option<String>,
        #[arg(long)]
        no_manifest: bool,
    },
    /// Sign in on an additional device and unlock the existing encryption key.
    Login {
        #[arg(long)]
        server: Option<String>,
        #[arg(long)]
        username: Option<String>,
        #[arg(long)]
        password: Option<String>,
        #[arg(long)]
        device_name: Option<String>,
    },
    /// Remove the local session token.
    Logout,
    /// Manage the Ludusavi manifest.
    Manifest {
        #[command(subcommand)]
        command: ManifestCommand,
    },
    /// Manage game installation roots.
    Roots {
        #[command(subcommand)]
        command: RootsCommand,
    },
    /// Scan local saves without touching the server.
    Scan {
        #[arg(long)]
        game: Option<String>,
        /// Also show games that are not installed.
        #[arg(long)]
        all: bool,
    },
    /// Compare local saves with the remote head.
    Status {
        #[arg(long)]
        game: Option<String>,
        /// Skip server checks (local state only).
        #[arg(long)]
        local: bool,
    },
    /// Upload snapshots to the server.
    Backup {
        #[arg(long)]
        game: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        note: Option<String>,
        #[arg(long)]
        include_config: bool,
        #[arg(long)]
        include_states: bool,
    },
    /// Download and apply a snapshot (previews and asks before overwriting).
    Restore {
        #[arg(long)]
        game: String,
        #[arg(long)]
        snapshot: Option<String>,
        /// Only show what would change; do not write files.
        #[arg(long)]
        preview: bool,
        /// Alias for --preview.
        #[arg(long)]
        dry_run: bool,
        /// Skip the interactive confirmation (for scripts).
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        require_all: bool,
        #[arg(long)]
        no_backup: bool,
    },
    /// List available snapshot versions for a game.
    History {
        #[arg(long)]
        game: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Decrypt each snapshot manifest to show file count and size.
        #[arg(long)]
        details: bool,
    },
    /// Compare two snapshot versions of a game.
    Diff {
        #[arg(long)]
        game: String,
        #[arg(long)]
        from: String,
        /// Defaults to the current head.
        #[arg(long)]
        to: Option<String>,
    },
    /// Pin or unpin a snapshot so retention/prune keeps it.
    Pin {
        #[arg(long)]
        game: String,
        #[arg(long)]
        snapshot: String,
        #[arg(long)]
        undo: bool,
    },
    /// Move the remote head to a historical snapshot (rollback).
    SetHead {
        #[arg(long)]
        game: String,
        #[arg(long)]
        snapshot: String,
    },
    /// Bidirectional sync with conflict handling.
    Sync {
        #[arg(long)]
        game: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long, value_enum)]
        strategy: Option<StrategyArg>,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        include_config: bool,
        #[arg(long)]
        include_states: bool,
    },
    /// Discover SaveSync servers on the local network.
    Discover {
        #[arg(long, default_value_t = 8788)]
        port: u16,
        #[arg(long, default_value_t = 3)]
        timeout_secs: u64,
    },
    /// Browse known games.
    Games {
        #[command(subcommand)]
        command: GamesCommand,
    },
    /// Inspect configuration.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(Subcommand, Debug)]
enum ManifestCommand {
    /// Download/update the primary Ludusavi manifest (uses ETag).
    Update {
        /// Override the manifest URL (for mirrors or self-hosted manifests).
        #[arg(long)]
        url: Option<String>,
    },
    /// Print the manifest directory.
    Path,
}

#[derive(Subcommand, Debug)]
enum RootsCommand {
    List,
    Add {
        #[arg(long, value_enum)]
        kind: RootKindArg,
        path: String,
        #[arg(long)]
        store: Option<String>,
    },
    Remove {
        path: String,
    },
}

#[derive(Subcommand, Debug)]
enum GamesCommand {
    List {
        #[arg(long)]
        installed: bool,
        /// List entries from the user's custom manifest instead of the built-in list.
        #[arg(long)]
        custom: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    Show {
        game: String,
    },
    /// Add a game or add save paths to an existing game (writes custom.yaml).
    Add {
        /// Game title; use your own name for games not in the built-in list.
        #[arg(long)]
        name: String,
        /// Absolute path, `~/...`, or a manifest template like `<home>/Game/Saves`.
        #[arg(long = "path", required = true)]
        paths: Vec<String>,
        #[arg(long, default_value = "save")]
        tag: String,
        /// Optional install folder name for `<base>` style paths.
        #[arg(long)]
        install_dir: Option<String>,
    },
    /// Add more save paths to an existing game.
    AddPath {
        #[arg(long)]
        game: String,
        #[arg(long = "path", required = true)]
        paths: Vec<String>,
        #[arg(long, default_value = "save")]
        tag: String,
    },
    /// Remove a path that was added to custom.yaml.
    RemovePath {
        #[arg(long)]
        game: String,
        /// The exact template/path string that was added.
        #[arg(long)]
        template: String,
    },
    /// Remove a custom game entry (built-in manifest entries remain).
    Remove {
        #[arg(long)]
        game: String,
    },
    /// Hide a built-in save path for a game (useful when replacing it with a custom path).
    Exclude {
        #[arg(long)]
        game: String,
        #[arg(long)]
        template: String,
        /// Remove the exclusion instead of adding it.
        #[arg(long)]
        undo: bool,
    },
    /// Configure per-game behavior (process guard, portability, config/state inclusion).
    Policy {
        #[arg(long)]
        game: String,
        #[arg(long)]
        process: Vec<String>,
        #[arg(long)]
        clear_processes: bool,
        #[arg(long, value_enum)]
        portability: Option<PortabilityArg>,
        #[arg(long)]
        include_config: Option<bool>,
        #[arg(long)]
        include_save_states: Option<bool>,
        #[arg(long)]
        disabled: Option<bool>,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigCommand {
    Path,
    Show,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum StrategyArg {
    Newest,
    Local,
    Remote,
    KeepBoth,
}

impl From<StrategyArg> for ConflictStrategy {
    fn from(value: StrategyArg) -> Self {
        match value {
            StrategyArg::Newest => ConflictStrategy::Newest,
            StrategyArg::Local => ConflictStrategy::Local,
            StrategyArg::Remote => ConflictStrategy::Remote,
            StrategyArg::KeepBoth => ConflictStrategy::KeepBoth,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum PortabilityArg {
    Universal,
    SameAccount,
    SameMachine,
    Manual,
}

impl From<PortabilityArg> for Portability {
    fn from(value: PortabilityArg) -> Self {
        match value {
            PortabilityArg::Universal => Portability::Universal,
            PortabilityArg::SameAccount => Portability::SameAccount,
            PortabilityArg::SameMachine => Portability::SameMachine,
            PortabilityArg::Manual => Portability::Manual,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum RootKindArg {
    Steam,
    Other,
    Wine,
    Home,
    AndroidShared,
}

impl From<RootKindArg> for RootKind {
    fn from(value: RootKindArg) -> Self {
        match value {
            RootKindArg::Steam => RootKind::Steam,
            RootKindArg::Other => RootKind::Other,
            RootKindArg::Wine => RootKind::Wine,
            RootKindArg::Home => RootKind::Home,
            RootKindArg::AndroidShared => RootKind::AndroidShared,
        }
    }
}

#[derive(Serialize)]
struct ScanSummary {
    game_key: String,
    game_name: String,
    installed: bool,
    files: usize,
    bytes: u64,
    store: Option<String>,
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct StatusRow {
    game_key: String,
    game_name: String,
    local_changed: bool,
    remote_changed: bool,
    remote_head: Option<String>,
    last_synced_at: Option<String>,
    files: usize,
    bytes: u64,
}

#[derive(Serialize)]
struct HistoryRow {
    seq: i64,
    id: String,
    parent: Option<String>,
    created_at: String,
    device_id: String,
    conflict: bool,
    is_head: bool,
    pinned: bool,
    note: Option<String>,
    files: Option<usize>,
    bytes: Option<u64>,
    registry: Option<usize>,
    os: Option<String>,
}

fn main() {
    savesync_core::console::enable_utf8_console();
    if let Err(err) = run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let cfg_path = cli.config.clone().unwrap_or_else(config::config_path);
    let mut cfg = AppConfig::load_or_default(&cfg_path)?;

    match cli.command {
        Commands::Init {
            server,
            username,
            password,
            device_name,
            no_manifest,
        } => {
            config::ensure_dirs()?;
            let server = config::resolve_server_url(&server);
            config::check_server_url(&server)?;
            let password = match password {
                Some(p) => p,
                None => rpassword::prompt_password("Account password: ")?,
            };
            if let Some(name) = device_name {
                cfg.device_name = name;
            }
            cfg.server_url = Some(server.clone());
            cfg.username = Some(username.clone());

            let public = HttpRemote::new(&server, None)?;
            // Registration may be disabled or the account may already exist; login is
            // the authoritative check either way.
            let _ = public.register(&username, &password);
            let login = public.login(&username, &password)?;
            let authed = HttpRemote::new(&server, Some(login.token.clone()))?;
            let existing = authed.get_crypto()?;
            let key = if let Some(params) = existing {
                let passphrase = passphrase(cli.passphrase_file.as_ref(), false)?;
                let key = CryptoKey::derive(&passphrase, &params)?;
                if !key.verify(&params) {
                    bail!("that passphrase does not match this account");
                }
                cfg.crypto = Some(params);
                key
            } else {
                let passphrase = passphrase(cli.passphrase_file.as_ref(), true)?;
                let (params, key) = CryptoKey::new_params(&passphrase)?;
                authed.put_crypto(&params)?;
                cfg.crypto = Some(params);
                key
            };
            let _ = key;

            let device = authed.register_device(&RegisterDeviceRequest {
                name: cfg.device_name.clone(),
                id: Some(cfg.device_id.clone()),
            })?;
            cfg.device_id = device.id;
            cfg.token = Some(login.token);
            cfg.user_id = Some(login.user_id);
            cfg.username = Some(login.username);
            cfg = cfg.with_detected_roots();
            cfg.save(&cfg_path)?;

            Manifest::install_bundled_emulators(&config::manifest_dir())?;
            if !no_manifest {
                update_manifest(&mut cfg, &cfg_path)?;
            }
            if cli.json {
                output_json(&serde_json::json!({
                    "server": cfg.server_url,
                    "username": cfg.username,
                    "device_id": cfg.device_id,
                    "config": cfg_path,
                    "manifest_dir": config::manifest_dir(),
                }))?;
            } else {
                println!("initialized SaveSync");
                println!("  server:  {}", cfg.server_url.as_deref().unwrap_or(""));
                println!("  user:    {}", cfg.username.as_deref().unwrap_or(""));
                println!("  device:  {} ({})", cfg.device_name, cfg.device_id);
                println!("  config:  {}", cfg_path.display());
                println!("  manifest: {}", config::manifest_dir().display());
                println!();
                println!(
                    "Next: `savesync scan` to see detected saves, then `savesync sync --all`."
                );
            }
        }

        Commands::Login {
            server,
            username,
            password,
            device_name,
        } => {
            config::ensure_dirs()?;
            let server = config::resolve_server_url(
                &server
                    .or_else(|| cfg.server_url.clone())
                    .context("server URL required (--server or config)")?,
            );
            let username = username
                .or_else(|| cfg.username.clone())
                .context("username required (--username or config)")?;
            let password = match password {
                Some(p) => p,
                None => rpassword::prompt_password("Account password: ")?,
            };
            if let Some(name) = device_name {
                cfg.device_name = name;
            }
            let public = HttpRemote::new(&server, None)?;
            let login = public.login(&username, &password)?;
            let authed = HttpRemote::new(&server, Some(login.token.clone()))?;
            let params = authed.get_crypto()?.context(
                "this account has no encryption parameters; run `init` on the first device",
            )?;
            let pass = passphrase(cli.passphrase_file.as_ref(), false)?;
            let key = CryptoKey::derive(&pass, &params)?;
            if !key.verify(&params) {
                bail!("wrong passphrase");
            }
            let device = authed.register_device(&RegisterDeviceRequest {
                name: cfg.device_name.clone(),
                id: Some(cfg.device_id.clone()),
            })?;
            cfg.server_url = Some(server);
            cfg.username = Some(login.username);
            cfg.user_id = Some(login.user_id);
            cfg.token = Some(login.token);
            cfg.crypto = Some(params);
            cfg.device_id = device.id;
            cfg = cfg.with_detected_roots();
            cfg.save(&cfg_path)?;
            Manifest::install_bundled_emulators(&config::manifest_dir())?;
            println!("logged in as {}", cfg.username.as_deref().unwrap_or(""));
            println!("device: {} ({})", cfg.device_name, cfg.device_id);
        }

        Commands::Logout => {
            cfg.token = None;
            cfg.save(&cfg_path)?;
            println!("session token removed");
        }

        Commands::Manifest { command } => match command {
            ManifestCommand::Update { url } => {
                config::ensure_dirs()?;
                if let Some(url) = url {
                    if cfg.manifest_url.as_deref() != Some(url.as_str()) {
                        cfg.manifest_etag = None;
                    }
                    cfg.manifest_url = Some(url);
                }
                Manifest::install_bundled_emulators(&config::manifest_dir())?;
                update_manifest(&mut cfg, &cfg_path)?;
            }
            ManifestCommand::Path => {
                println!("{}", config::manifest_dir().display());
            }
        },

        Commands::Roots { command } => match command {
            RootsCommand::List => {
                if cli.json {
                    output_json(&cfg.roots)?;
                } else {
                    for root in &cfg.roots {
                        println!(
                            "{:<14} {}{}",
                            format!("{:?}", root.kind).to_lowercase(),
                            root.path,
                            root.store
                                .as_ref()
                                .map(|s| format!("  [store={s}]"))
                                .unwrap_or_default()
                        );
                    }
                    if cfg.roots.is_empty() {
                        println!("no roots configured");
                    }
                }
            }
            RootsCommand::Add { kind, path, store } => {
                let root = RootConfig {
                    kind: kind.into(),
                    path,
                    store,
                };
                if !cfg
                    .roots
                    .iter()
                    .any(|r| r.kind == root.kind && r.path == root.path)
                {
                    cfg.roots.push(root);
                }
                cfg.save(&cfg_path)?;
                println!("root added");
            }
            RootsCommand::Remove { path } => {
                let before = cfg.roots.len();
                cfg.roots.retain(|r| !r.path.eq_ignore_ascii_case(&path));
                cfg.save(&cfg_path)?;
                println!("removed {} root(s)", before - cfg.roots.len());
            }
        },

        Commands::Scan { game, all } => {
            let manifest = load_manifest()?;
            let shared = SharedDirs::new(&cfg);
            let mut summaries = Vec::new();
            if let Some(query) = game {
                let (name, entry) = manifest
                    .find(&query)
                    .with_context(|| format!("game not found in manifest: {query}"))?;
                let game_key = slugify(&name);
                let options = ScanOptions::from_config(&cfg, &game_key);
                let scanned = scan::scan_game(&cfg, &shared, &game_key, &name, &entry, &options)?;
                summaries.push(summary(&scanned));
            } else if all {
                for (name, entry) in manifest.iter() {
                    if entry.files.is_empty() && entry.registry.is_empty() {
                        continue;
                    }
                    let game_key = slugify(name);
                    let options = ScanOptions::from_config(&cfg, &game_key);
                    let scanned = scan::scan_game(&cfg, &shared, &game_key, name, entry, &options)?;
                    summaries.push(summary(&scanned));
                }
            } else {
                let options = ScanOptions::from_config(&cfg, "global");
                for scanned in scan::scan_all(&cfg, &shared, &manifest, &options) {
                    summaries.push(summary(&scanned));
                }
            }
            if cli.json {
                output_json(&summaries)?;
            } else {
                let installed = summaries.iter().filter(|s| s.installed).count();
                for row in &summaries {
                    if !all && !row.installed {
                        continue;
                    }
                    println!(
                        "{}  [{}]  {} file(s), {}{}",
                        row.game_name,
                        row.game_key,
                        row.files,
                        human_bytes(row.bytes),
                        if row.installed {
                            ""
                        } else {
                            "  (not installed)"
                        }
                    );
                    for warning in &row.warnings {
                        println!("    ! {warning}");
                    }
                }
                println!();
                println!("{installed} installed game(s) with saves");
            }
        }

        Commands::Status { game, local } => {
            let manifest = load_manifest()?;
            let shared = SharedDirs::new(&cfg);
            let mut state = LocalState::load()?;
            let remote = if !local {
                Some(remote_from_config(&cfg)?)
            } else {
                None
            };
            let key = if local {
                None
            } else {
                Some(load_key(&cfg, cli.passphrase_file.as_ref())?)
            };
            let games = if let Some(query) = game {
                let (name, entry) = manifest
                    .find(&query)
                    .with_context(|| format!("game not found in manifest: {query}"))?;
                let game_key = slugify(&name);
                let options = ScanOptions::from_config(&cfg, &game_key);
                vec![scan::scan_game(
                    &cfg, &shared, &game_key, &name, &entry, &options,
                )?]
            } else {
                let options = ScanOptions::from_config(&cfg, "global");
                scan::scan_all(&cfg, &shared, &manifest, &options)
            };
            let mut rows = Vec::new();
            for scanned in &games {
                let options = ScanOptions::from_config(&cfg, &scanned.game_key);
                let captured = capture_game(scanned, &options, &mut state)?;
                let fingerprint = captured.fingerprint();
                let local_has = !captured.files.is_empty() || !captured.registry.is_empty();
                let game_state = state.game(&scanned.game_key);
                let mut local_changed =
                    game_state.last_local_fingerprint.as_deref() != Some(fingerprint.as_str());
                if !local_has && game_state.last_local_fingerprint.is_none() {
                    local_changed = false;
                }
                let head = if let (Some(remote), Some(key)) = (&remote, &key) {
                    remote.head(&key.game_id(&scanned.game_key))?
                } else {
                    None
                };
                let remote_changed = match (&head, &game_state.last_remote_snapshot) {
                    (Some(h), Some(last)) => &h.id != last,
                    (Some(_), None) => true,
                    (None, Some(_)) => true,
                    (None, None) => false,
                };
                rows.push(StatusRow {
                    game_key: scanned.game_key.clone(),
                    game_name: scanned.game_name.clone(),
                    local_changed,
                    remote_changed,
                    remote_head: head.map(|h| h.id),
                    last_synced_at: game_state.last_synced_at,
                    files: captured.files.len(),
                    bytes: captured.total_bytes(),
                });
            }
            if cli.json {
                output_json(&rows)?;
            } else {
                for row in &rows {
                    println!(
                        "{}  local:{}  remote:{}{}",
                        row.game_name,
                        if row.local_changed {
                            "changed"
                        } else {
                            "clean"
                        },
                        if row.remote_changed {
                            "changed"
                        } else {
                            "clean"
                        },
                        row.remote_head
                            .as_ref()
                            .map(|h| format!("  head={}", &h[..8.min(h.len())]))
                            .unwrap_or_default()
                    );
                    if let Some(ts) = &row.last_synced_at {
                        println!("    last sync: {ts}");
                    }
                }
            }
        }

        Commands::Backup {
            game,
            all,
            dry_run,
            note,
            include_config,
            include_states,
        } => {
            let _lock = StateLock::acquire()?;
            let manifest = load_manifest()?;
            let shared = SharedDirs::new(&cfg);
            let mut state = LocalState::load()?;
            let key = load_key(&cfg, cli.passphrase_file.as_ref())?;
            let remote = remote_from_config(&cfg)?;
            let games = select_games(&cfg, &shared, &manifest, game.as_deref(), all)?;
            if games.is_empty() {
                bail!("no installed games found; run `savesync scan` or configure roots");
            }
            let mut reports = Vec::new();
            let mut failures = Vec::new();
            for scanned in &games {
                let result = (|| -> Result<()> {
                    savesync_core::process::ensure_game_not_running(
                        &cfg,
                        &scanned.game_key,
                        &scanned.game_name,
                    )?;
                    let mut options = ScanOptions::from_config(&cfg, &scanned.game_key);
                    if include_config {
                        options.include_config = true;
                    }
                    if include_states {
                        options.include_save_states = true;
                    }
                    let captured = capture_game(scanned, &options, &mut state)?;
                    let gid = key.game_id(&scanned.game_key);
                    let head = remote.head(&gid)?;
                    if dry_run {
                        println!(
                            "would upload {}: {} file(s), {}",
                            scanned.game_name,
                            captured.files.len() + captured.registry.len(),
                            human_bytes(captured.total_bytes())
                        );
                        return Ok(());
                    }
                    let report = sync::upload_snapshot(
                        &cfg,
                        &key,
                        &remote,
                        &mut state,
                        &captured,
                        head.map(|h| h.id),
                        false,
                        false,
                        note.clone(),
                    )?;
                    reports.push(report);
                    Ok(())
                })();
                if let Err(err) = result {
                    failures.push(format!("{}: {err:#}", scanned.game_name));
                }
            }
            if cli.json {
                output_json(&reports)?;
            } else {
                for report in &reports {
                    println!(
                        "uploaded {}: {} object(s), {} (snapshot {})",
                        report.game_name,
                        report.files,
                        human_bytes(report.bytes),
                        report.snapshot_id
                    );
                    for warning in &report.warnings {
                        println!("  ! {warning}");
                    }
                }
            }
            if !failures.is_empty() {
                for failure in &failures {
                    eprintln!("error: {failure}");
                }
                bail!("{} game(s) failed to back up", failures.len());
            }
        }

        Commands::Restore {
            game,
            snapshot,
            preview,
            dry_run,
            yes,
            require_all,
            no_backup,
        } => {
            let _lock = StateLock::acquire()?;
            let manifest = load_manifest()?;
            let shared = SharedDirs::new(&cfg);
            let mut state = LocalState::load()?;
            let key = load_key(&cfg, cli.passphrase_file.as_ref())?;
            let remote = remote_from_config(&cfg)?;
            let (name, entry) = manifest
                .find(&game)
                .with_context(|| format!("game not found in manifest: {game}"))?;
            let game_key = slugify(&name);
            let gid = key.game_id(&game_key);
            let snapshot = match snapshot {
                Some(id) => Some(resolve_snapshot_id(&remote, &gid, &id)?),
                None => None,
            };
            savesync_core::process::ensure_game_not_running(&cfg, &game_key, &name)?;

            let options = ScanOptions::from_config(&cfg, &game_key);
            let scanned = scan::scan_game(&cfg, &shared, &game_key, &name, &entry, &options)?;
            let captured = capture_game(&scanned, &options, &mut state)?;
            let local_fingerprint = captured.fingerprint();
            let local_has = !captured.files.is_empty() || !captured.registry.is_empty();
            let game_state = state.game(&game_key);
            let mut local_changed =
                game_state.last_local_fingerprint.as_deref() != Some(local_fingerprint.as_str());
            if !local_has && game_state.last_local_fingerprint.is_none() {
                local_changed = false;
            }

            let preview_report = sync::preview_restore(
                &cfg,
                &key,
                &remote,
                &shared,
                &manifest,
                &game_key,
                snapshot.as_deref(),
                require_all,
            )?;
            if !cli.json || preview || dry_run {
                print_restore_preview(&preview_report, local_changed);
            }
            if preview || dry_run {
                if cli.json {
                    output_json(&preview_report)?;
                }
                return Ok(());
            }
            if local_changed && !cli.json {
                println!();
                println!(
                    "WARNING: local saves have unsynced changes; restoring will overwrite them."
                );
                println!("         A backup is created first unless --no-backup is used.");
            }
            std::io::stdout().flush()?;
            if !yes {
                if !std::io::stdin().is_terminal() {
                    bail!("refusing to overwrite saves without --yes in a non-interactive shell");
                }
                if local_changed {
                    println!();
                }
                print!(
                    "Type 'yes' to restore {} from {}: ",
                    name,
                    short_id(&preview_report.snapshot_id)
                );
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if answer.trim() != "yes" {
                    bail!("restore cancelled");
                }
            }

            let report = sync::restore_snapshot(
                &cfg,
                &key,
                &remote,
                &mut state,
                &shared,
                &manifest,
                &game_key,
                snapshot.as_deref(),
                &RestoreOptions {
                    backup: !no_backup && cfg.backup_before_restore,
                    dry_run: false,
                    require_all,
                },
            )?;
            if cli.json {
                output_json(&report)?;
            } else {
                println!(
                    "restored {} from snapshot {}: {} file(s), {}{}",
                    report.game_key,
                    report.snapshot_id,
                    report.files_written,
                    human_bytes(report.bytes),
                    report
                        .backup_dir
                        .as_ref()
                        .map(|d| format!("\n  backup: {d}"))
                        .unwrap_or_default()
                );
                for warning in &report.warnings {
                    println!("  ! {warning}");
                }
                for unmapped in &report.unmapped {
                    println!("  ? unmapped: {unmapped}");
                }
            }
        }

        Commands::History {
            game,
            limit,
            details,
        } => {
            let manifest = load_manifest()?;
            let key = load_key(&cfg, cli.passphrase_file.as_ref())?;
            let remote = remote_from_config(&cfg)?;
            let (name, _) = manifest
                .find(&game)
                .with_context(|| format!("game not found in manifest: {game}"))?;
            let game_key = slugify(&name);
            let gid = key.game_id(&game_key);
            let snapshots = remote.list_snapshots(&gid, limit)?;
            let mut rows = Vec::new();
            for meta in snapshots {
                let mut row = HistoryRow {
                    seq: meta.seq,
                    id: meta.id.clone(),
                    parent: meta.parent.clone(),
                    created_at: meta.created_at.clone(),
                    device_id: meta.device_id.clone(),
                    conflict: meta.conflict,
                    is_head: meta.is_head,
                    pinned: meta.pinned,
                    note: meta.note.clone(),
                    files: None,
                    bytes: None,
                    registry: None,
                    os: None,
                };
                if details {
                    if let Ok(snapshot) = sync::fetch_snapshot_manifest(&cfg, &key, &remote, &meta)
                    {
                        row.files = Some(snapshot.files.len());
                        row.bytes = Some(snapshot.files.iter().map(|f| f.size).sum());
                        row.registry = Some(snapshot.registry.len());
                        row.os = Some(snapshot.os);
                    }
                }
                rows.push(row);
            }
            if cli.json {
                output_json(&rows)?;
            } else if rows.is_empty() {
                println!("no snapshots for {name}");
            } else {
                println!("History for {name} ({game_key}):");
                for row in &rows {
                    let marker = if row.is_head {
                        "head"
                    } else if row.conflict {
                        "branch"
                    } else if row.pinned {
                        "pinned"
                    } else {
                        "     "
                    };
                    let details = match (row.files, row.bytes, row.registry, &row.os) {
                        (Some(files), Some(bytes), Some(registry), Some(os)) => format!(
                            "  files={files} bytes={} registry={registry} os={os}",
                            human_bytes(bytes)
                        ),
                        _ => String::new(),
                    };
                    println!(
                        "  #{:<3} {}  {}  {}  dev {}{}{}",
                        row.seq,
                        marker,
                        row.created_at,
                        short_id(&row.id),
                        short_id(&row.device_id),
                        details,
                        row.note
                            .as_ref()
                            .map(|n| format!("  note: {n}"))
                            .unwrap_or_default()
                    );
                }
            }
        }

        Commands::Diff { game, from, to } => {
            let manifest = load_manifest()?;
            let key = load_key(&cfg, cli.passphrase_file.as_ref())?;
            let remote = remote_from_config(&cfg)?;
            let (name, _) = manifest
                .find(&game)
                .with_context(|| format!("game not found in manifest: {game}"))?;
            let game_key = slugify(&name);
            let gid = key.game_id(&game_key);
            let from = resolve_snapshot_id(&remote, &gid, &from)?;
            let to = match to {
                Some(id) => Some(resolve_snapshot_id(&remote, &gid, &id)?),
                None => None,
            };
            let from_meta = remote.get_snapshot(&from)?;
            if from_meta.game_id != gid {
                bail!("snapshot {from} does not belong to {name}");
            }
            let to_meta = match to {
                Some(id) => remote.get_snapshot(&id)?,
                None => remote.head(&gid)?.context("no remote head for this game")?,
            };
            if to_meta.game_id != gid {
                bail!("snapshot {} does not belong to {name}", to_meta.id);
            }
            let from_snapshot = sync::fetch_snapshot_manifest(&cfg, &key, &remote, &from_meta)?;
            let to_snapshot = sync::fetch_snapshot_manifest(&cfg, &key, &remote, &to_meta)?;
            let diff = sync::diff_snapshots(&from_snapshot, &to_snapshot);
            if cli.json {
                output_json(&diff)?;
            } else {
                let mut added = 0;
                let mut removed = 0;
                let mut modified = 0;
                let mut unchanged = 0;
                println!(
                    "Diff {} (#{}) -> {} (#{})",
                    short_id(&from_meta.id),
                    from_meta.seq,
                    short_id(&to_meta.id),
                    to_meta.seq
                );
                for entry in &diff.files {
                    match entry.kind {
                        DiffKind::Added => {
                            added += 1;
                            println!(
                                "  + {}  ({})",
                                entry.relative,
                                human_bytes(entry.new_size.unwrap_or(0))
                            );
                        }
                        DiffKind::Removed => {
                            removed += 1;
                            println!("  - {}", entry.relative);
                        }
                        DiffKind::Modified => {
                            modified += 1;
                            println!(
                                "  ~ {}  ({} -> {})",
                                entry.relative,
                                human_bytes(entry.old_size.unwrap_or(0)),
                                human_bytes(entry.new_size.unwrap_or(0))
                            );
                        }
                        DiffKind::Unchanged => unchanged += 1,
                    }
                }
                for entry in &diff.registry {
                    match entry.kind {
                        DiffKind::Added => println!("  + registry {}", entry.key),
                        DiffKind::Removed => println!("  - registry {}", entry.key),
                        DiffKind::Modified => println!("  ~ registry {}", entry.key),
                        DiffKind::Unchanged => {}
                    }
                }
                println!(
                    "  added={added} removed={removed} modified={modified} unchanged={unchanged}"
                );
            }
        }

        Commands::SetHead { game, snapshot } => {
            let manifest = load_manifest()?;
            let key = load_key(&cfg, cli.passphrase_file.as_ref())?;
            let remote = remote_from_config(&cfg)?;
            let (name, _) = manifest
                .find(&game)
                .with_context(|| format!("game not found in manifest: {game}"))?;
            let game_key = slugify(&name);
            let gid = key.game_id(&game_key);
            let snapshot = resolve_snapshot_id(&remote, &gid, &snapshot)?;
            let meta = remote.get_snapshot(&snapshot)?;
            if meta.game_id != gid {
                bail!("snapshot {snapshot} does not belong to {name}");
            }
            remote.set_head(&gid, &snapshot)?;
            if cli.json {
                output_json(&serde_json::json!({
                    "game": name,
                    "snapshot": snapshot,
                    "seq": meta.seq,
                }))?;
            } else {
                println!(
                    "remote head for {} is now {} (#{})",
                    name,
                    short_id(&snapshot),
                    meta.seq
                );
            }
        }

        Commands::Pin {
            game,
            snapshot,
            undo,
        } => {
            let manifest = load_manifest()?;
            let key = load_key(&cfg, cli.passphrase_file.as_ref())?;
            let remote = remote_from_config(&cfg)?;
            let (name, _) = manifest
                .find(&game)
                .with_context(|| format!("game not found in manifest: {game}"))?;
            let game_key = slugify(&name);
            let gid = key.game_id(&game_key);
            let snapshot = resolve_snapshot_id(&remote, &gid, &snapshot)?;
            let meta = remote.get_snapshot(&snapshot)?;
            if meta.game_id != gid {
                bail!("snapshot {snapshot} does not belong to {name}");
            }
            remote.set_pin(&snapshot, !undo)?;
            if cli.json {
                output_json(&serde_json::json!({
                    "game": name,
                    "snapshot": snapshot,
                    "pinned": !undo,
                }))?;
            } else {
                println!(
                    "{} snapshot {} (#{})",
                    if undo { "unpinned" } else { "pinned" },
                    short_id(&snapshot),
                    meta.seq
                );
            }
        }

        Commands::Sync {
            game,
            all,
            strategy,
            dry_run,
            include_config,
            include_states,
        } => {
            let _lock = StateLock::acquire()?;
            let manifest = load_manifest()?;
            let shared = SharedDirs::new(&cfg);
            let mut state = LocalState::load()?;
            let key = load_key(&cfg, cli.passphrase_file.as_ref())?;
            let remote = remote_from_config(&cfg)?;
            let strategy = strategy.map(ConflictStrategy::from).unwrap_or(cfg.strategy);
            let games = select_games(&cfg, &shared, &manifest, game.as_deref(), all)?;
            if games.is_empty() {
                bail!("no installed games found");
            }
            let mut reports = Vec::new();
            let mut failures = Vec::new();
            for scanned in &games {
                let result = (|| -> Result<()> {
                    savesync_core::process::ensure_game_not_running(
                        &cfg,
                        &scanned.game_key,
                        &scanned.game_name,
                    )?;
                    let mut options = ScanOptions::from_config(&cfg, &scanned.game_key);
                    if include_config {
                        options.include_config = true;
                    }
                    if include_states {
                        options.include_save_states = true;
                    }
                    let report = sync::sync_game(
                        &cfg, &key, &remote, &mut state, &shared, &manifest, scanned, &options,
                        strategy, dry_run,
                    )?;
                    reports.push(report);
                    Ok(())
                })();
                if let Err(err) = result {
                    failures.push(format!("{}: {err:#}", scanned.game_name));
                }
            }
            if cli.json {
                output_json(&reports)?;
            } else {
                for report in &reports {
                    println!(
                        "{}: {:?} - {}",
                        report.game_name, report.action, report.message
                    );
                }
            }
            if !failures.is_empty() {
                for failure in &failures {
                    eprintln!("error: {failure}");
                }
                bail!("{} game(s) failed to sync", failures.len());
            }
        }

        Commands::Discover { port, timeout_secs } => {
            let result = savesync_core::discovery::scan_lan(
                std::time::Duration::from_secs(timeout_secs.max(1)),
                port,
            )?;
            if cli.json {
                output_json(&result.servers)?;
            } else {
                if !result.local_addresses.is_empty() {
                    println!("Local IPv4: {}", result.local_addresses.join(", "));
                }
                if result.servers.is_empty() {
                    println!("No SaveSync servers found on the LAN.");
                } else {
                    for server in result.servers {
                        println!("{}\t{}\t{}", server.url, server.name, server.version);
                    }
                }
            }
        }

        Commands::Games { command } => match command {
            GamesCommand::List {
                installed,
                custom,
                limit,
            } => {
                if custom {
                    let custom_games = custom::load_custom()?;
                    if cli.json {
                        let rows: Vec<_> = custom_games
                            .iter()
                            .map(|(name, entry)| {
                                serde_json::json!({
                                    "key": slugify(name),
                                    "name": name,
                                    "paths": entry.files.keys().collect::<Vec<_>>(),
                                })
                            })
                            .collect();
                        output_json(&rows)?;
                    } else if custom_games.is_empty() {
                        println!(
                            "no custom games (use `savesync games add --name ... --path ...`)"
                        );
                    } else {
                        for (name, entry) in &custom_games {
                            println!(
                                "{}\t{}  ({} path(s))",
                                slugify(name),
                                name,
                                entry.files.len()
                            );
                        }
                    }
                } else {
                    let manifest = load_manifest()?;
                    if installed {
                        let shared = SharedDirs::new(&cfg);
                        let options = ScanOptions::from_config(&cfg, "global");
                        let games = scan::scan_all(&cfg, &shared, &manifest, &options);
                        if cli.json {
                            output_json(
                                &games
                                    .iter()
                                    .map(|g| {
                                        serde_json::json!({
                                            "key": g.game_key,
                                            "name": g.game_name,
                                            "files": g.files.len(),
                                        })
                                    })
                                    .collect::<Vec<_>>(),
                            )?;
                        } else {
                            for game in games.iter().take(limit) {
                                println!("{}\t{}", game.game_key, game.game_name);
                            }
                            println!("({} installed games)", games.len());
                        }
                    } else {
                        let mut count = 0usize;
                        for (name, entry) in manifest.iter() {
                            if entry.files.is_empty() && entry.registry.is_empty() {
                                continue;
                            }
                            if count >= limit {
                                break;
                            }
                            println!("{}\t{}", slugify(name), name);
                            count += 1;
                        }
                        println!("(showing {count} of {} known games)", manifest.len());
                    }
                }
            }
            GamesCommand::Show { game } => {
                let manifest = load_manifest()?;
                let (name, entry) = manifest
                    .find(&game)
                    .with_context(|| format!("game not found: {game}"))?;
                let game_key = slugify(&name);
                println!("{name} ({game_key})");
                let custom_games = custom::load_custom()?;
                if custom_games.contains_key(&name) {
                    println!("custom entry: yes");
                }
                let policy = cfg.policy(&game_key);
                if !policy.exclude_templates.is_empty() {
                    println!("excluded templates:");
                    for template in &policy.exclude_templates {
                        println!("  {template}");
                    }
                }
                println!("files:");
                for (template, spec) in &entry.files {
                    println!("  {template}  tags={:?} when={:?}", spec.tags, spec.when);
                }
                if !entry.registry.is_empty() {
                    println!("registry:");
                    for key in entry.registry.keys() {
                        println!("  {key}");
                    }
                }
                let shared = SharedDirs::new(&cfg);
                let options = ScanOptions::from_config(&cfg, &game_key);
                let scanned = scan::scan_game(&cfg, &shared, &game_key, &name, &entry, &options)?;
                println!("installed: {}", scanned.is_installed());
                for file in &scanned.files {
                    println!("  -> {}  [{}]", file.abs_path.display(), file.relative);
                }
            }
            GamesCommand::Add {
                name,
                paths,
                tag,
                install_dir,
            } => {
                let manifest = load_manifest().ok();
                let canonical = custom::add_paths(
                    manifest.as_ref(),
                    &name,
                    &paths,
                    &tag,
                    install_dir.as_deref(),
                )?;
                println!(
                    "added {} path(s) to {} (custom manifest: {})",
                    paths.len(),
                    canonical,
                    custom::custom_manifest_path().display()
                );
            }
            GamesCommand::AddPath { game, paths, tag } => {
                let manifest = load_manifest().ok();
                let canonical = custom::add_paths(manifest.as_ref(), &game, &paths, &tag, None)?;
                println!(
                    "added {} path(s) to {} (custom manifest: {})",
                    paths.len(),
                    canonical,
                    custom::custom_manifest_path().display()
                );
            }
            GamesCommand::RemovePath { game, template } => {
                custom::remove_path(&game, &template)?;
                println!("removed custom path from {game}");
            }
            GamesCommand::Remove { game } => {
                custom::remove_game(&game)?;
                println!("removed custom entry {game} (built-in manifest entries remain)");
            }
            GamesCommand::Exclude {
                game,
                template,
                undo,
            } => {
                update_exclude(&mut cfg, &cfg_path, &game, &template, !undo)?;
                if undo {
                    println!("removed exclusion {template} from {game}");
                } else {
                    println!("excluded {template} for {game}");
                }
            }
            GamesCommand::Policy {
                game,
                process,
                clear_processes,
                portability,
                include_config,
                include_save_states,
                disabled,
            } => {
                update_policy(
                    &mut cfg,
                    &cfg_path,
                    &game,
                    &process,
                    clear_processes,
                    portability,
                    include_config,
                    include_save_states,
                    disabled,
                )?;
                println!("updated policy for {game}");
            }
        },

        Commands::Config { command } => match command {
            ConfigCommand::Path => println!("{}", cfg_path.display()),
            ConfigCommand::Show => {
                let mut redacted = cfg.clone();
                redacted.token = redacted.token.map(|_| "<redacted>".to_string());
                output_json(&redacted)?;
            }
        },
    }
    Ok(())
}

fn output_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn summary(scanned: &ScannedGame) -> ScanSummary {
    ScanSummary {
        game_key: scanned.game_key.clone(),
        game_name: scanned.game_name.clone(),
        installed: scanned.is_installed(),
        files: scanned.files.len() + scanned.dirs.len(),
        bytes: scanned.total_bytes(),
        store: scanned.source_store.clone(),
        warnings: scanned.warnings.clone(),
    }
}

fn short_id(id: &str) -> String {
    if id.len() > 8 {
        format!("{}…", &id[..8])
    } else {
        id.to_string()
    }
}

fn resolve_snapshot_id(remote: &dyn Remote, game_id: &str, input: &str) -> Result<String> {
    let input = input.trim();
    if input.is_empty() {
        bail!("empty snapshot id");
    }
    // Snapshot ids are UUIDs. Longer values are treated as complete ids.
    if input.len() >= 36 {
        return Ok(input.to_string());
    }
    let snapshots = remote.list_snapshots(game_id, 500)?;
    let matches: Vec<&savesync_core::model::SnapshotMeta> = snapshots
        .iter()
        .filter(|snapshot| snapshot.id.starts_with(input))
        .collect();
    match matches.len() {
        0 => bail!("snapshot not found: {input}"),
        1 => Ok(matches[0].id.clone()),
        _ => bail!(
            "snapshot prefix {input} is ambiguous: {}",
            matches
                .iter()
                .map(|s| short_id(&s.id))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn print_restore_preview(preview: &savesync_core::sync::RestorePreview, local_changed: bool) {
    println!(
        "Restore preview: {} from snapshot {} ({})",
        preview.game_key,
        short_id(&preview.snapshot_id),
        preview.snapshot_created_at
    );
    let mut create = 0usize;
    let mut overwrite = 0usize;
    let mut unchanged = 0usize;
    for item in preview.files.iter().take(100) {
        let (symbol, label) = match item.action {
            PreviewAction::Create => {
                create += 1;
                ("+", "create")
            }
            PreviewAction::Overwrite => {
                overwrite += 1;
                ("!", "overwrite")
            }
            PreviewAction::Unchanged => {
                unchanged += 1;
                ("=", "unchanged")
            }
        };
        println!(
            "  {symbol} {:<9} {}  ({})",
            label,
            item.target,
            human_bytes(item.size)
        );
    }
    for item in preview.files.iter().skip(100) {
        match item.action {
            PreviewAction::Create => create += 1,
            PreviewAction::Overwrite => overwrite += 1,
            PreviewAction::Unchanged => unchanged += 1,
        }
    }
    if preview.files.len() > 100 {
        println!("  ... and {} more file(s)", preview.files.len() - 100);
    }
    if preview.dirs > 0 {
        println!("  directories to ensure: {}", preview.dirs);
    }
    if preview.registry > 0 {
        println!("  registry keys: {}", preview.registry);
    }
    println!(
        "  summary: create={create} overwrite={overwrite} unchanged={unchanged} total={}",
        human_bytes(preview.bytes)
    );
    if local_changed {
        println!("  local saves have unsynced changes");
    }
    for warning in &preview.warnings {
        println!("  ! {warning}");
    }
    for unmapped in &preview.unmapped {
        println!("  ? unmapped: {unmapped}");
    }
}

fn update_exclude(
    cfg: &mut AppConfig,
    cfg_path: &Path,
    query: &str,
    template: &str,
    add: bool,
) -> Result<()> {
    let manifest = load_manifest().ok();
    let (_, game_key) = custom::resolve_game_name(manifest.as_ref(), query);
    let policy = cfg.games.entry(game_key).or_default();
    if add {
        if !policy.exclude_templates.iter().any(|t| t == template) {
            policy.exclude_templates.push(template.to_string());
        }
    } else {
        policy.exclude_templates.retain(|t| t != template);
    }
    cfg.save(cfg_path)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn update_policy(
    cfg: &mut AppConfig,
    cfg_path: &Path,
    query: &str,
    processes: &[String],
    clear_processes: bool,
    portability: Option<PortabilityArg>,
    include_config: Option<bool>,
    include_save_states: Option<bool>,
    disabled: Option<bool>,
) -> Result<()> {
    let manifest = load_manifest().ok();
    let (_, game_key) = custom::resolve_game_name(manifest.as_ref(), query);
    let policy: &mut GamePolicy = cfg.games.entry(game_key).or_default();
    if clear_processes {
        policy.processes.clear();
    } else {
        for process in processes {
            if !policy.processes.iter().any(|p| p == process) {
                policy.processes.push(process.clone());
            }
        }
    }
    if let Some(value) = portability {
        policy.portability = value.into();
    }
    if let Some(value) = include_config {
        policy.include_config = Some(value);
    }
    if let Some(value) = include_save_states {
        policy.include_save_states = Some(value);
    }
    if let Some(value) = disabled {
        policy.disabled = value;
    }
    cfg.save(cfg_path)?;
    Ok(())
}

fn load_manifest() -> Result<Manifest> {
    let dir = config::manifest_dir();
    if !dir.exists() {
        bail!(
            "manifest directory not found in {}; run `savesync manifest update` first",
            dir.display()
        );
    }
    Ok(Manifest::load_dir(&dir)?)
}

fn load_key(cfg: &AppConfig, passphrase_file: Option<&PathBuf>) -> Result<CryptoKey> {
    let params = cfg
        .crypto
        .as_ref()
        .context("no encryption parameters; run `savesync init` or `savesync login`")?;
    let pass = passphrase(passphrase_file, false)?;
    let key = CryptoKey::derive(&pass, params)?;
    if !key.verify(params) {
        bail!("wrong sync passphrase");
    }
    Ok(key)
}

fn remote_from_config(cfg: &AppConfig) -> Result<HttpRemote> {
    let server = cfg
        .server_url
        .as_deref()
        .context("server URL not configured; run `savesync init`")?;
    let token = cfg
        .token
        .clone()
        .context("not logged in; run `savesync login`")?;
    Ok(HttpRemote::new(server, Some(token))?)
}

fn passphrase(passphrase_file: Option<&PathBuf>, confirm: bool) -> Result<String> {
    if let Ok(value) = std::env::var("SAVESYNC_PASSPHRASE") {
        if !value.is_empty() {
            return Ok(value);
        }
    }
    if let Some(path) = passphrase_file {
        let text = fs::read_to_string(path)
            .with_context(|| format!("failed to read passphrase file {}", path.display()))?;
        let value = text.trim_end_matches(['\r', '\n']).to_string();
        if value.is_empty() {
            bail!("passphrase file is empty");
        }
        return Ok(value);
    }
    let value = rpassword::prompt_password("Sync passphrase: ")?;
    if value.is_empty() {
        bail!("passphrase cannot be empty");
    }
    if confirm {
        let again = rpassword::prompt_password("Confirm passphrase: ")?;
        if value != again {
            bail!("passphrases do not match");
        }
    }
    Ok(value)
}

fn select_games(
    cfg: &AppConfig,
    shared: &SharedDirs,
    manifest: &Manifest,
    game: Option<&str>,
    all: bool,
) -> Result<Vec<ScannedGame>> {
    if let Some(query) = game {
        let (name, entry) = manifest
            .find(query)
            .with_context(|| format!("game not found in manifest: {query}"))?;
        let game_key = slugify(&name);
        let options = ScanOptions::from_config(cfg, &game_key);
        let scanned = scan::scan_game(cfg, shared, &game_key, &name, &entry, &options)?;
        if !scanned.is_installed() {
            bail!("{name} does not appear to be installed (no save paths resolved)");
        }
        return Ok(vec![scanned]);
    }
    let _ = all;
    let options = ScanOptions::from_config(cfg, "global");
    Ok(scan::scan_all(cfg, shared, manifest, &options))
}

fn update_manifest(cfg: &mut AppConfig, cfg_path: &std::path::Path) -> Result<()> {
    let url = cfg
        .manifest_url
        .clone()
        .unwrap_or_else(|| PRIMARY_MANIFEST_URL.to_string());
    let target = config::manifest_dir().join("manifest.yaml");
    let client = reqwest::blocking::Client::builder()
        .user_agent(format!("savesync/{}", savesync_core::VERSION))
        .build()?;
    let mut request = client.get(&url);
    if let Some(etag) = &cfg.manifest_etag {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let response = request.send()?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        println!("manifest is up to date");
        return Ok(());
    }
    if !response.status().is_success() {
        bail!("manifest download failed: HTTP {}", response.status());
    }
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let bytes = response.bytes()?;
    // Parse before replacing the old manifest so a broken download cannot destroy it.
    let text = std::str::from_utf8(bytes.as_ref())?;
    let parsed = Manifest::parse(text).context("downloaded manifest is not valid YAML")?;
    savesync_core::util::atomic_write(&target, &bytes)?;
    cfg.manifest_url = Some(url);
    cfg.manifest_etag = etag;
    cfg.manifest_updated_at = Some(savesync_core::util::now_rfc3339());
    cfg.save(cfg_path)?;
    println!(
        "manifest updated: {} ({} games, {})",
        target.display(),
        parsed.len(),
        human_bytes(bytes.len() as u64)
    );
    Ok(())
}
