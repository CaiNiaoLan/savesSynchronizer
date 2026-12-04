use argon2::password_hash::rand_core::OsRng as ArgonOsRng;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use clap::{Parser, Subcommand};
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use savesync_core::model::{
    CommitSnapshotRequest, CryptoParams, DeviceInfo, ErrorBody, HeadResponse, LoginRequest,
    LoginResponse, RegisterDeviceRequest, RegisterRequest, SetHeadRequest, SetPinRequest,
    SnapshotMeta,
};
use savesync_core::util::{atomic_write, now_rfc3339, sha256_hex};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::Mutex;
use tower_http::trace::TraceLayer;
use tracing::{error, info};

#[derive(Parser, Debug)]
#[command(
    name = "savesync-server",
    version,
    about = "Self-hosted SaveSync server"
)]
struct Cli {
    /// Address to listen on.
    #[arg(long, default_value = "127.0.0.1:8787")]
    bind: String,
    /// Data directory (SQLite database and blobs).
    #[arg(long, default_value = "./data")]
    data: PathBuf,
    /// Allow anyone to create an account. The first user is always allowed.
    #[arg(long)]
    allow_registration: bool,
    /// Friendly server name shown in LAN discovery and /api/v1/info.
    #[arg(long)]
    name: Option<String>,
    /// UDP port used for LAN discovery.
    #[arg(long, default_value_t = 8788)]
    discovery_port: u16,
    /// Disable LAN discovery responses.
    #[arg(long)]
    no_discovery: bool,
    /// Token for the browser admin UI at /admin. Can also be set with SAVESYNC_ADMIN_TOKEN.
    #[arg(long, env = "SAVESYNC_ADMIN_TOKEN")]
    admin_token: Option<String>,
    /// Maximum accepted blob size in bytes.
    #[arg(long, default_value_t = 1024 * 1024 * 1024)]
    max_blob_size: usize,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Run the HTTP server (default).
    Serve,
    /// Manage users.
    User {
        #[command(subcommand)]
        command: UserCommand,
    },
    /// Review snapshots that were held because they look like duplicate content.
    Review {
        #[command(subcommand)]
        command: ReviewCommand,
    },
    /// Delete unreferenced blobs older than 24 hours.
    Gc,
    /// Show storage and deduplication statistics.
    Stats,
    /// Delete old non-head, non-pinned snapshots per game.
    Prune {
        /// Number of non-head, non-pinned snapshots to keep per game.
        #[arg(long, default_value_t = 20)]
        keep: usize,
        /// Show what would be deleted.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
enum ReviewCommand {
    /// List snapshots waiting for manual review.
    List,
    /// Approve a pending snapshot and move the game head to it.
    Approve {
        snapshot_id: String,
        /// Approve without changing the current head.
        #[arg(long)]
        keep_head: bool,
    },
    /// Reject a pending snapshot. It is hidden from clients but kept for audit.
    Reject { snapshot_id: String },
}

#[derive(Subcommand, Debug)]
enum UserCommand {
    Add {
        username: String,
        #[arg(long)]
        password: Option<String>,
    },
    List,
    Remove {
        username: String,
    },
}

#[derive(Clone)]
struct AppState {
    db: Arc<Mutex<Connection>>,
    blobs_dir: PathBuf,
    allow_registration: bool,
    server_name: String,
    admin_token: Option<String>,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }
    fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }
    fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }
    fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }
    fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorBody {
                error: self.message,
            }),
        )
            .into_response()
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<rusqlite::Error> for ApiError {
    fn from(err: rusqlite::Error) -> Self {
        error!("database error: {err}");
        ApiError::internal("database error")
    }
}

impl From<std::io::Error> for ApiError {
    fn from(err: std::io::Error) -> Self {
        error!("io error: {err}");
        ApiError::internal("storage error")
    }
}

#[derive(Clone, Debug)]
struct UserRow {
    id: String,
    username: String,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    savesync_core::console::enable_utf8_console();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "savesync_server=info,tower_http=info".into()),
        )
        .init();

    let cli = Cli::parse();
    fs::create_dir_all(&cli.data)?;
    fs::create_dir_all(cli.data.join("blobs"))?;
    let db_path = cli.data.join("savesync.sqlite3");
    let mut conn = open_db(&db_path)?;

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            let server_name = cli
                .name
                .unwrap_or_else(|| format!("SaveSync ({})", savesync_core::config::host_name()));
            let state = AppState {
                db: Arc::new(Mutex::new(conn)),
                blobs_dir: cli.data.join("blobs"),
                allow_registration: cli.allow_registration,
                server_name: server_name.clone(),
                admin_token: cli
                    .admin_token
                    .clone()
                    .filter(|token| !token.trim().is_empty()),
            };
            let app = build_router(state.clone(), cli.max_blob_size);
            let listener = tokio::net::TcpListener::bind(&cli.bind).await?;
            let local = listener.local_addr()?;
            info!("listening on http://{}", local);
            info!("server name: {server_name}");
            info!("data directory: {}", cli.data.display());
            let loopback_only = local.ip().is_loopback();
            if loopback_only {
                tracing::warn!(
                    "server is bound to loopback; phones and other LAN devices cannot connect. \
                     Start with --bind 0.0.0.0:8787 for LAN access."
                );
            }
            if !cli.no_discovery {
                if loopback_only {
                    tracing::warn!(
                        "LAN discovery skipped because the HTTP listener is loopback-only"
                    );
                } else {
                    match savesync_core::discovery::start_responder(
                        cli.discovery_port,
                        server_name,
                        local.port(),
                    ) {
                        Ok(()) => info!("LAN discovery enabled on UDP {}", cli.discovery_port),
                        Err(err) => tracing::warn!("LAN discovery unavailable: {err}"),
                    }
                }
            }
            if !loopback_only {
                for ip in savesync_core::discovery::lan_ipv4_addresses() {
                    // Skip virtual/VPN-only addresses? They are still useful diagnostics.
                    info!("LAN URL: http://{}:{}", ip, local.port());
                }
            }
            axum::serve(listener, app).await?;
        }
        Command::User { command } => match command {
            UserCommand::Add { username, password } => {
                let password = match password {
                    Some(p) => p,
                    None => rpassword::prompt_password(format!("Password for {username}: "))?,
                };
                let user = create_user(&mut conn, &username, &password)?;
                println!("created user {} ({})", user.username, user.id);
            }
            UserCommand::List => {
                let mut stmt = conn.prepare("SELECT id, username FROM users ORDER BY username")?;
                let rows = stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (id, username) = row?;
                    println!("{username}\t{id}");
                }
            }
            UserCommand::Remove { username } => {
                let id: Option<String> = conn
                    .query_row(
                        "SELECT id FROM users WHERE username=?1",
                        params![username],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(id) = id else {
                    println!("user not found: {username}");
                    return Ok(());
                };
                conn.execute("DELETE FROM users WHERE id=?1", params![id])?;
                conn.execute("DELETE FROM sessions WHERE user_id=?1", params![id])?;
                conn.execute("DELETE FROM crypto WHERE user_id=?1", params![id])?;
                conn.execute("DELETE FROM devices WHERE user_id=?1", params![id])?;
                conn.execute("DELETE FROM snapshot_blobs WHERE snapshot_id IN (SELECT id FROM snapshots WHERE user_id=?1)", params![id])?;
                conn.execute("DELETE FROM snapshots WHERE user_id=?1", params![id])?;
                conn.execute("DELETE FROM heads WHERE user_id=?1", params![id])?;
                conn.execute("DELETE FROM blobs WHERE user_id=?1", params![id])?;
                let user_blobs = cli.data.join("blobs").join(&id);
                if user_blobs.exists() {
                    let _ = fs::remove_dir_all(user_blobs);
                }
                println!("removed user {username}");
            }
        },
        Command::Review { command } => match command {
            ReviewCommand::List => {
                let mut stmt = conn.prepare(
                    "SELECT id, user_id, game_id, created_at, COALESCE(review_reason, '') \
                     FROM snapshots WHERE review_status='pending' ORDER BY seq",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?;
                let mut count = 0usize;
                for row in rows {
                    let (id, user_id, game_id, created_at, reason) = row?;
                    count += 1;
                    println!("{id}\tuser={user_id}\tgame={game_id}\t{created_at}\t{reason}");
                }
                if count == 0 {
                    println!("no pending reviews");
                }
            }
            ReviewCommand::Approve {
                snapshot_id,
                keep_head,
            } => {
                let found: Option<(String, String, String, Option<String>)> = conn
                    .query_row(
                        "SELECT user_id, game_id, review_status, parent FROM snapshots WHERE id=?1",
                        params![snapshot_id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                    )
                    .optional()?;
                let Some((user_id, game_id, status, parent)) = found else {
                    println!("snapshot not found: {snapshot_id}");
                    return Ok(());
                };
                if status != "pending" {
                    println!("snapshot {snapshot_id} is not pending (status={status})");
                    return Ok(());
                }
                conn.execute(
                    "UPDATE snapshots SET review_status='approved', review_reason=NULL WHERE id=?1",
                    params![snapshot_id],
                )?;
                if !keep_head {
                    let current: Option<String> = conn
                        .query_row(
                            "SELECT snapshot_id FROM heads WHERE user_id=?1 AND game_id=?2",
                            params![user_id, game_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if current == parent {
                        conn.execute(
                            "INSERT INTO heads(user_id, game_id, snapshot_id) VALUES (?1, ?2, ?3) \
                             ON CONFLICT(user_id, game_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
                            params![user_id, game_id, snapshot_id],
                        )?;
                        println!("approved {snapshot_id} and moved head for game {game_id}");
                    } else {
                        println!(
                            "approved {snapshot_id}; head not moved because it changed since upload \
                             (current={}, parent={})",
                            current.as_deref().unwrap_or("<none>"),
                            parent.as_deref().unwrap_or("<none>")
                        );
                    }
                } else {
                    println!("approved {snapshot_id} without moving head");
                }
            }
            ReviewCommand::Reject { snapshot_id } => {
                let changed = conn.execute(
                    "UPDATE snapshots SET review_status='rejected' WHERE id=?1 AND review_status='pending'",
                    params![snapshot_id],
                )?;
                if changed == 0 {
                    println!("pending snapshot not found: {snapshot_id}");
                } else {
                    println!("rejected {snapshot_id}");
                }
            }
        },
        Command::Gc => {
            let (removed, bytes) = gc(&mut conn, &cli.data.join("blobs"))?;
            println!(
                "removed {removed} unreferenced blob(s), freed {} bytes",
                bytes
            );
        }
        Command::Stats => {
            print_stats(&conn)?;
        }
        Command::Prune { keep, dry_run } => {
            let removed = prune(&mut conn, keep, dry_run)?;
            println!(
                "{} {} snapshot(s) (keep={keep} non-head per game; head and pinned are always kept)",
                if dry_run {
                    "would remove"
                } else {
                    "removed"
                },
                removed
            );
        }
    }
    Ok(())
}

fn prune(conn: &mut Connection, keep: usize, dry_run: bool) -> anyhow::Result<usize> {
    let mut removed = 0usize;
    let users: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id FROM users")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<String>, _>>()?
    };
    for user in users {
        let games: Vec<String> = {
            let mut stmt =
                conn.prepare("SELECT DISTINCT game_id FROM snapshots WHERE user_id=?1")?;
            let rows = stmt.query_map(params![user], |row| row.get(0))?;
            rows.collect::<Result<Vec<String>, _>>()?
        };
        for game in games {
            let head: Option<String> = conn
                .query_row(
                    "SELECT snapshot_id FROM heads WHERE user_id=?1 AND game_id=?2",
                    params![user, game],
                    |row| row.get(0),
                )
                .optional()?;
            let rows: Vec<(String, i64)> = {
                let mut stmt = conn.prepare(
                    "SELECT id, pinned FROM snapshots WHERE user_id=?1 AND game_id=?2 \
                       AND review_status='approved' ORDER BY seq DESC",
                )?;
                let rows =
                    stmt.query_map(params![user, game], |row| Ok((row.get(0)?, row.get(1)?)))?;
                rows.collect::<Result<Vec<_>, _>>()?
            };
            let mut kept = 0usize;
            for (id, pinned) in rows {
                if head.as_deref() == Some(id.as_str()) || pinned != 0 {
                    continue;
                }
                kept += 1;
                if kept <= keep {
                    continue;
                }
                if !dry_run {
                    // Keep the remaining parent-linked history valid.
                    conn.execute(
                        "UPDATE snapshots SET parent=NULL WHERE user_id=?1 AND parent=?2",
                        params![user, id],
                    )?;
                    conn.execute(
                        "DELETE FROM snapshot_blobs WHERE snapshot_id=?1",
                        params![id],
                    )?;
                    conn.execute(
                        "DELETE FROM snapshots WHERE id=?1 AND user_id=?2",
                        params![id, user],
                    )?;
                }
                removed += 1;
            }
        }
    }
    Ok(removed)
}

fn print_stats(conn: &Connection) -> anyhow::Result<()> {
    let users: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
    let games: i64 = conn.query_row(
        "SELECT COUNT(*) FROM (SELECT DISTINCT user_id, game_id FROM snapshots)",
        [],
        |r| r.get(0),
    )?;
    let snapshots: i64 = conn.query_row("SELECT COUNT(*) FROM snapshots", [], |r| r.get(0))?;
    let blobs: i64 = conn.query_row("SELECT COUNT(*) FROM blobs", [], |r| r.get(0))?;
    let blob_bytes: i64 =
        conn.query_row("SELECT COALESCE(SUM(size), 0) FROM blobs", [], |r| r.get(0))?;
    let refs: i64 = conn.query_row("SELECT COUNT(*) FROM snapshot_blobs", [], |r| r.get(0))?;
    println!("users:           {users}");
    println!("games:           {games}");
    println!("snapshots:       {snapshots}");
    println!("unique blobs:    {blobs}");
    println!("stored bytes:    {blob_bytes}");
    println!("blob references: {refs}");
    if blobs > 0 {
        println!(
            "average refs/blob: {:.2} (higher means more deduplication)",
            refs as f64 / blobs as f64
        );
    }
    Ok(())
}

#[derive(Serialize)]
struct AdminReview {
    id: String,
    user_id: String,
    game_id: String,
    device_id: String,
    created_at: String,
    parent: Option<String>,
    reason: String,
}

#[derive(Deserialize)]
struct AdminApprove {
    #[serde(default)]
    set_head: bool,
}

fn require_admin(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let expected = state.admin_token.as_deref().ok_or_else(|| {
        ApiError::not_found("admin UI is disabled; start the server with --admin-token")
    })?;
    let provided = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or("");
    if provided != expected {
        return Err(ApiError::unauthorized("invalid admin token"));
    }
    Ok(())
}

async fn admin_page() -> Html<&'static str> {
    Html(include_str!("admin.html"))
}

async fn admin_stats(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &headers)?;
    let db = state.db.lock().await;
    let users: i64 = db.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
    let snapshots: i64 = db.query_row("SELECT COUNT(*) FROM snapshots", [], |row| row.get(0))?;
    let pending: i64 = db.query_row(
        "SELECT COUNT(*) FROM snapshots WHERE review_status='pending'",
        [],
        |row| row.get(0),
    )?;
    let blobs: i64 = db.query_row("SELECT COUNT(*) FROM blobs", [], |row| row.get(0))?;
    let bytes: i64 = db.query_row("SELECT COALESCE(SUM(size), 0) FROM blobs", [], |row| {
        row.get(0)
    })?;
    Ok(Json(json!({
        "users": users,
        "snapshots": snapshots,
        "pending_reviews": pending,
        "unique_blobs": blobs,
        "stored_bytes": bytes,
    })))
}

async fn admin_reviews(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<AdminReview>>, ApiError> {
    require_admin(&state, &headers)?;
    let db = state.db.lock().await;
    let mut stmt = db.prepare(
        "SELECT id, user_id, game_id, device_id, created_at, parent, \
                COALESCE(review_reason, '') \
         FROM snapshots WHERE review_status='pending' ORDER BY seq",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(AdminReview {
            id: row.get(0)?,
            user_id: row.get(1)?,
            game_id: row.get(2)?,
            device_id: row.get(3)?,
            created_at: row.get(4)?,
            parent: row.get(5)?,
            reason: row.get(6)?,
        })
    })?;
    let mut reviews = Vec::new();
    for row in rows {
        reviews.push(row?);
    }
    Ok(Json(reviews))
}

async fn admin_approve(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<AdminApprove>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &headers)?;
    let mut db = state.db.lock().await;
    let tx = db.transaction()?;
    let found: Option<(String, String, String, Option<String>)> = tx
        .query_row(
            "SELECT user_id, game_id, review_status, parent FROM snapshots WHERE id=?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((user_id, game_id, status, parent)) = found else {
        return Err(ApiError::not_found("snapshot not found"));
    };
    if status != "pending" {
        return Err(ApiError::bad_request(format!(
            "snapshot is not pending (status={status})"
        )));
    }
    tx.execute(
        "UPDATE snapshots SET review_status='approved', review_reason=NULL WHERE id=?1",
        params![id],
    )?;
    let mut head_moved = false;
    if req.set_head {
        let current: Option<String> = tx
            .query_row(
                "SELECT snapshot_id FROM heads WHERE user_id=?1 AND game_id=?2",
                params![user_id, game_id],
                |row| row.get(0),
            )
            .optional()?;
        if current != parent {
            return Err(ApiError::conflict(format!(
                "head changed since upload (current {}, parent {}); approve without moving head",
                current.as_deref().unwrap_or("<none>"),
                parent.as_deref().unwrap_or("<none>")
            )));
        }
        tx.execute(
            "INSERT INTO heads(user_id, game_id, snapshot_id) VALUES (?1, ?2, ?3) \
             ON CONFLICT(user_id, game_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
            params![user_id, game_id, id],
        )?;
        head_moved = true;
    }
    tx.commit()?;
    Ok(Json(json!({"ok": true, "head_moved": head_moved})))
}

async fn admin_reject(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    require_admin(&state, &headers)?;
    let db = state.db.lock().await;
    let changed = db.execute(
        "UPDATE snapshots SET review_status='rejected' WHERE id=?1 AND review_status='pending'",
        params![id],
    )?;
    if changed == 0 {
        return Err(ApiError::not_found("pending snapshot not found"));
    }
    Ok(Json(json!({"ok": true})))
}

fn build_router(state: AppState, max_blob_size: usize) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/admin", get(admin_page))
        .route("/api/v1/admin/stats", get(admin_stats))
        .route("/api/v1/admin/reviews", get(admin_reviews))
        .route("/api/v1/admin/reviews/:id/approve", post(admin_approve))
        .route("/api/v1/admin/reviews/:id/reject", post(admin_reject))
        .route("/api/v1/info", get(server_info))
        .route("/api/v1/auth/register", post(register))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/me", get(me))
        .route("/api/v1/crypto", get(get_crypto).put(put_crypto))
        .route("/api/v1/devices", post(register_device))
        .route("/api/v1/games/:game_id/head", get(head))
        .route("/api/v1/games/:game_id/head", post(set_head))
        .route("/api/v1/games/:game_id/snapshots", get(list_snapshots))
        .route("/api/v1/snapshots", post(commit_snapshot))
        .route("/api/v1/snapshots/:id", get(get_snapshot))
        .route("/api/v1/snapshots/:id/pin", post(set_pin))
        .route(
            "/api/v1/blobs/:blob_id",
            put(put_blob).get(get_blob).head(head_blob),
        )
        .with_state(state)
        .layer(DefaultBodyLimit::max(max_blob_size))
        .layer(TraceLayer::new_for_http())
}

fn open_db(path: &Path) -> anyhow::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.execute_batch(
        r#"
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT UNIQUE NOT NULL,
    password_hash TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS crypto (
    user_id TEXT PRIMARY KEY,
    params TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS snapshots (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT UNIQUE NOT NULL,
    user_id TEXT NOT NULL,
    game_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    parent TEXT,
    created_at TEXT NOT NULL,
    manifest_blob TEXT NOT NULL,
    conflict INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    note TEXT,
    review_status TEXT NOT NULL DEFAULT 'approved',
    review_reason TEXT
);
CREATE INDEX IF NOT EXISTS idx_snapshots_game ON snapshots(user_id, game_id, seq);
CREATE TABLE IF NOT EXISTS snapshot_blobs (
    snapshot_id TEXT NOT NULL,
    blob_id TEXT NOT NULL,
    PRIMARY KEY (snapshot_id, blob_id)
);
CREATE INDEX IF NOT EXISTS idx_snapshot_blobs_blob ON snapshot_blobs(blob_id);
CREATE TABLE IF NOT EXISTS blobs (
    user_id TEXT NOT NULL,
    blob_id TEXT NOT NULL,
    size INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (user_id, blob_id)
);
CREATE TABLE IF NOT EXISTS heads (
    user_id TEXT NOT NULL,
    game_id TEXT NOT NULL,
    snapshot_id TEXT NOT NULL,
    PRIMARY KEY (user_id, game_id)
);
"#,
    )?;
    let columns: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(snapshots)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    if !columns.iter().any(|name| name == "pinned") {
        conn.execute(
            "ALTER TABLE snapshots ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !columns.iter().any(|name| name == "review_status") {
        conn.execute(
            "ALTER TABLE snapshots ADD COLUMN review_status TEXT NOT NULL DEFAULT 'approved'",
            [],
        )?;
    }
    if !columns.iter().any(|name| name == "review_reason") {
        conn.execute("ALTER TABLE snapshots ADD COLUMN review_reason TEXT", [])?;
    }
    Ok(conn)
}

// ---------------------------------------------------------------------------
// Auth helpers
// ---------------------------------------------------------------------------

fn hash_password(password: &str) -> Result<String, ApiError> {
    let salt = SaltString::generate(&mut ArgonOsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|err| ApiError::internal(format!("password hashing failed: {err}")))
}

fn verify_password(password: &str, hash: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

fn validate_username(username: &str) -> Result<(), ApiError> {
    if username.len() < 3 || username.len() > 64 {
        return Err(ApiError::bad_request("username must be 3-64 characters"));
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(ApiError::bad_request(
            "username may only contain letters, digits, '_' and '-'",
        ));
    }
    Ok(())
}

fn create_user(conn: &mut Connection, username: &str, password: &str) -> Result<UserRow, ApiError> {
    validate_username(username)?;
    if password.len() < 8 {
        return Err(ApiError::bad_request(
            "password must be at least 8 characters",
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let hash = hash_password(password)?;
    conn.execute(
        "INSERT INTO users(id, username, password_hash, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, username, hash, now_rfc3339()],
    )
    .map_err(|err| {
        if let rusqlite::Error::SqliteFailure(e, _) = &err {
            if e.code == rusqlite::ErrorCode::ConstraintViolation {
                return ApiError::conflict("username already taken");
            }
        }
        ApiError::from(err)
    })?;
    Ok(UserRow {
        id,
        username: username.to_string(),
    })
}

async fn require_user(state: &AppState, headers: &HeaderMap) -> Result<UserRow, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
    let token_hash = sha256_hex(token.as_bytes());
    let db = state.db.lock().await;
    let user = db
        .query_row(
            "SELECT u.id, u.username FROM sessions s JOIN users u ON u.id=s.user_id \
             WHERE s.token_hash=?1 AND s.expires_at>?2",
            params![token_hash, now_rfc3339()],
            |row| {
                Ok(UserRow {
                    id: row.get(0)?,
                    username: row.get(1)?,
                })
            },
        )
        .optional()?;
    user.ok_or_else(|| ApiError::unauthorized("invalid or expired token"))
}

async fn the_blob_exists(state: &AppState, user_id: &str, blob_id: &str) -> Result<(), ApiError> {
    let db = state.db.lock().await;
    let exists: Option<i64> = db
        .query_row(
            "SELECT 1 FROM blobs WHERE user_id=?1 AND blob_id=?2",
            params![user_id, blob_id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        Ok(())
    } else {
        Err(ApiError::not_found("blob not found"))
    }
}

fn validate_hex64(value: &str, what: &str) -> Result<(), ApiError> {
    if value.len() != 64 || !value.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::bad_request(format!("invalid {what}")));
    }
    Ok(())
}

fn validate_crypto(params: &CryptoParams) -> Result<(), ApiError> {
    if params.version != 1
        || params.m_cost == 0
        || params.t_cost == 0
        || params.p_cost == 0
        || params.salt.len() < 16
        || params.key_check.len() != 64
        || !params.key_check.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(ApiError::bad_request("invalid crypto parameters"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn health() -> &'static str {
    "ok"
}

#[derive(Serialize)]
struct ServerInfo {
    name: String,
    version: String,
    registration_enabled: bool,
}

async fn server_info(State(state): State<AppState>) -> Json<ServerInfo> {
    Json(ServerInfo {
        name: state.server_name.clone(),
        version: savesync_core::VERSION.to_string(),
        registration_enabled: state.allow_registration,
    })
}

async fn register(
    State(state): State<AppState>,
    Json(req): Json<RegisterRequest>,
) -> Result<StatusCode, ApiError> {
    let mut db = state.db.lock().await;
    let count: i64 = db.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
    if count > 0 && !state.allow_registration {
        return Err(ApiError::forbidden(
            "registration is disabled; ask the administrator to create an account",
        ));
    }
    create_user(&mut db, &req.username, &req.password)?;
    Ok(StatusCode::CREATED)
}

async fn login(
    State(state): State<AppState>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, ApiError> {
    let db = state.db.lock().await;
    let row: Option<(String, String, String)> = db
        .query_row(
            "SELECT id, username, password_hash FROM users WHERE username=?1",
            params![req.username],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, username, password_hash)) = row else {
        return Err(ApiError::unauthorized("invalid username or password"));
    };
    if !verify_password(&req.password, &password_hash) {
        return Err(ApiError::unauthorized("invalid username or password"));
    }
    let mut token_bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut token_bytes);
    let token = hex::encode(token_bytes);
    let token_hash = sha256_hex(token.as_bytes());
    let expires = chrono::Utc::now() + chrono::Duration::days(30);
    let expires_at = expires.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    db.execute(
        "INSERT INTO sessions(token_hash, user_id, expires_at) VALUES (?1, ?2, ?3)",
        params![token_hash, id, expires_at],
    )?;
    Ok(Json(LoginResponse {
        token,
        expires_at,
        user_id: id,
        username,
    }))
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
    let token_hash = sha256_hex(token.as_bytes());
    let db = state.db.lock().await;
    db.execute(
        "DELETE FROM sessions WHERE token_hash=?1",
        params![token_hash],
    )?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiError> {
    let user = require_user(&state, &headers).await?;
    Ok(Json(json!({"id": user.id, "username": user.username})))
}

async fn get_crypto(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<CryptoParams>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let db = state.db.lock().await;
    let raw: Option<String> = db
        .query_row(
            "SELECT params FROM crypto WHERE user_id=?1",
            params![user.id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Err(ApiError::not_found("crypto parameters not configured"));
    };
    let params: CryptoParams =
        serde_json::from_str(&raw).map_err(|_| ApiError::internal("corrupt crypto row"))?;
    Ok(Json(params))
}

async fn put_crypto(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(params): Json<CryptoParams>,
) -> Result<StatusCode, ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_crypto(&params)?;
    let db = state.db.lock().await;
    let existing: Option<String> = db
        .query_row(
            "SELECT params FROM crypto WHERE user_id=?1",
            params![user.id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(raw) = existing {
        let old: CryptoParams =
            serde_json::from_str(&raw).map_err(|_| ApiError::internal("corrupt crypto row"))?;
        if old.salt != params.salt || old.key_check != params.key_check {
            return Err(ApiError::conflict(
                "crypto parameters are already configured for this account",
            ));
        }
        return Ok(StatusCode::OK);
    }
    let raw = serde_json::to_string(&params).map_err(|_| ApiError::internal("encode crypto"))?;
    db.execute(
        "INSERT INTO crypto(user_id, params) VALUES (?1, ?2)",
        params![user.id, raw],
    )?;
    Ok(StatusCode::CREATED)
}

async fn register_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<RegisterDeviceRequest>,
) -> Result<Json<DeviceInfo>, ApiError> {
    let user = require_user(&state, &headers).await?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err(ApiError::bad_request("invalid device name"));
    }
    let id = req.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    if id.is_empty() || id.len() > 100 {
        return Err(ApiError::bad_request("invalid device id"));
    }
    let db = state.db.lock().await;
    let owner: Option<String> = db
        .query_row(
            "SELECT user_id FROM devices WHERE id=?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(owner) = owner {
        if owner != user.id {
            return Err(ApiError::conflict("device id belongs to another account"));
        }
    }
    let created_at = now_rfc3339();
    db.execute(
        "INSERT INTO devices(id, user_id, name, created_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(id) DO UPDATE SET name=excluded.name",
        params![id, user.id, name, created_at],
    )?;
    let (created_at, name): (String, String) = db.query_row(
        "SELECT created_at, name FROM devices WHERE id=?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(Json(DeviceInfo {
        id,
        name,
        created_at,
    }))
}

fn snapshot_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SnapshotMeta> {
    Ok(SnapshotMeta {
        id: row.get(0)?,
        game_id: row.get(1)?,
        device_id: row.get(2)?,
        parent: row.get(3)?,
        seq: row.get(4)?,
        created_at: row.get(5)?,
        manifest_blob: row.get(6)?,
        conflict: row.get::<_, i64>(7)? != 0,
        note: row.get(8)?,
        pinned: row.get::<_, i64>(9)? != 0,
        is_head: row.get::<_, i64>(10)? != 0,
        review_status: row.get(11)?,
    })
}

fn head_for(
    db: &Connection,
    user_id: &str,
    game_id: &str,
) -> Result<Option<SnapshotMeta>, ApiError> {
    let head = db
        .query_row(
            "SELECT s.id, s.game_id, s.device_id, s.parent, s.seq, s.created_at, \
                    s.manifest_blob, s.conflict, s.note, s.pinned, 1, s.review_status \
             FROM heads h JOIN snapshots s ON s.id=h.snapshot_id \
             WHERE h.user_id=?1 AND h.game_id=?2 AND s.review_status='approved'",
            params![user_id, game_id],
            snapshot_from_row,
        )
        .optional()?;
    if head.is_some() {
        return Ok(head);
    }
    let latest = db
        .query_row(
            "SELECT id, game_id, device_id, parent, seq, created_at, manifest_blob, conflict, note, pinned, 1, review_status \
             FROM snapshots WHERE user_id=?1 AND game_id=?2 AND review_status='approved' ORDER BY seq DESC LIMIT 1",
            params![user_id, game_id],
            snapshot_from_row,
        )
        .optional()?;
    Ok(latest)
}

async fn head(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(game_id): AxumPath<String>,
) -> Result<Json<HeadResponse>, ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_hex64(&game_id, "game id")?;
    let db = state.db.lock().await;
    Ok(Json(HeadResponse {
        head: head_for(&db, &user.id, &game_id)?,
    }))
}

async fn list_snapshots(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(game_id): AxumPath<String>,
    axum::extract::Query(query): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Vec<SnapshotMeta>>, ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_hex64(&game_id, "game id")?;
    let limit = query
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(20)
        .clamp(1, 200);
    let db = state.db.lock().await;
    let head_id: Option<String> = db
        .query_row(
            "SELECT snapshot_id FROM heads WHERE user_id=?1 AND game_id=?2",
            params![user.id, game_id],
            |row| row.get(0),
        )
        .optional()?;
    let mut stmt = db.prepare(
        "SELECT id, game_id, device_id, parent, seq, created_at, manifest_blob, conflict, note, pinned, review_status \
         FROM snapshots WHERE user_id=?1 AND game_id=?2 AND review_status != 'rejected' \
         ORDER BY seq DESC LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![user.id, game_id, limit], |row| {
        let mut meta = snapshot_from_row_min(row)?;
        meta.is_head = head_id.as_deref() == Some(meta.id.as_str());
        Ok(meta)
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(Json(out))
}

fn snapshot_from_row_min(row: &rusqlite::Row<'_>) -> rusqlite::Result<SnapshotMeta> {
    Ok(SnapshotMeta {
        id: row.get(0)?,
        game_id: row.get(1)?,
        device_id: row.get(2)?,
        parent: row.get(3)?,
        seq: row.get(4)?,
        created_at: row.get(5)?,
        manifest_blob: row.get(6)?,
        conflict: row.get::<_, i64>(7)? != 0,
        note: row.get(8)?,
        pinned: row.get::<_, i64>(9)? != 0,
        is_head: false,
        review_status: row.get(10)?,
    })
}

async fn get_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SnapshotMeta>, ApiError> {
    let user = require_user(&state, &headers).await?;
    if id.len() > 100 {
        return Err(ApiError::bad_request("invalid snapshot id"));
    }
    let db = state.db.lock().await;
    let meta = db
        .query_row(
            "SELECT id, game_id, device_id, parent, seq, created_at, manifest_blob, conflict, note, pinned, review_status \
             FROM snapshots WHERE id=?1 AND user_id=?2",
            params![id, user.id],
            snapshot_from_row_min,
        )
        .optional()?;
    let Some(mut meta) = meta else {
        return Err(ApiError::not_found("snapshot not found"));
    };
    let head_id: Option<String> = db
        .query_row(
            "SELECT snapshot_id FROM heads WHERE user_id=?1 AND game_id=?2",
            params![user.id, meta.game_id],
            |row| row.get(0),
        )
        .optional()?;
    meta.is_head = head_id.as_deref() == Some(meta.id.as_str());
    Ok(Json(meta))
}

fn detect_review_reason(
    tx: &rusqlite::Transaction<'_>,
    user_id: &str,
    game_id: &str,
    manifest_blob: &str,
    content_blobs: &BTreeSet<String>,
) -> Result<Option<String>, ApiError> {
    if content_blobs.is_empty() {
        let same_manifest: Option<String> = tx
            .query_row(
                "SELECT s.game_id FROM heads h JOIN snapshots s ON s.id=h.snapshot_id \
                 WHERE h.user_id=?1 AND h.game_id<>?2 AND s.review_status='approved' \
                   AND s.manifest_blob=?3 LIMIT 1",
                params![user_id, game_id, manifest_blob],
                |row| row.get(0),
            )
            .optional()?;
        return Ok(same_manifest.map(|other| {
            format!(
                "same save manifest already exists under game {other}; possible duplicate upload"
            )
        }));
    }

    let mut by_snapshot: HashMap<(String, String), BTreeSet<String>> = HashMap::new();
    let mut stmt = tx.prepare(
        "SELECT s.game_id, s.id, sb.blob_id \
         FROM snapshots s JOIN snapshot_blobs sb ON sb.snapshot_id=s.id \
         WHERE s.user_id=?1 AND s.game_id<>?2 AND s.review_status='approved' \
           AND sb.blob_id<>s.manifest_blob",
    )?;
    let rows = stmt.query_map(params![user_id, game_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (other_game, snapshot_id, blob) = row?;
        by_snapshot
            .entry((other_game, snapshot_id))
            .or_default()
            .insert(blob);
    }
    drop(stmt);

    for ((other_game, snapshot_id), existing) in by_snapshot {
        let shared = content_blobs.intersection(&existing).count();
        if shared == 0 {
            continue;
        }
        let new_count = content_blobs.len();
        let existing_count = existing.len();
        let exact = shared == new_count && shared == existing_count;
        let strong_overlap = shared >= 2 && shared * 2 >= new_count && shared * 2 >= existing_count;
        if exact || strong_overlap {
            let percent = (shared as f64 / new_count.max(existing_count) as f64) * 100.0;
            return Ok(Some(format!(
                "save content overlaps {percent:.0}% with game {other_game} snapshot {snapshot_id} ({shared} shared file(s)); possible duplicate upload under a new game name"
            )));
        }
    }
    Ok(None)
}

async fn commit_snapshot(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CommitSnapshotRequest>,
) -> Result<(StatusCode, Json<SnapshotMeta>), ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_hex64(&req.game_id, "game id")?;
    validate_hex64(&req.manifest_blob, "manifest blob id")?;
    for blob in &req.blob_ids {
        validate_hex64(blob, "blob id")?;
    }
    if req.device_id.len() > 100 || req.device_id.is_empty() {
        return Err(ApiError::bad_request("invalid device id"));
    }

    let mut db = state.db.lock().await;
    let tx = db.transaction()?;
    let current_head: Option<String> = tx
        .query_row(
            "SELECT snapshot_id FROM heads WHERE user_id=?1 AND game_id=?2",
            params![user.id, req.game_id],
            |row| row.get(0),
        )
        .optional()?;
    if current_head != req.expected_head {
        return Err(ApiError::conflict(format!(
            "head mismatch; current head is {}",
            current_head.as_deref().unwrap_or("<none>")
        )));
    }
    if req.parent != current_head {
        return Err(ApiError::conflict("parent does not match current head"));
    }

    let mut all_blobs = BTreeSet::new();
    all_blobs.insert(req.manifest_blob.clone());
    all_blobs.extend(req.blob_ids.iter().cloned());
    for blob in &all_blobs {
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM blobs WHERE user_id=?1 AND blob_id=?2",
                params![user.id, blob],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(ApiError::bad_request(format!("blob not uploaded: {blob}")));
        }
    }

    let content_blobs: BTreeSet<String> = req
        .blob_ids
        .iter()
        .filter(|blob| *blob != &req.manifest_blob)
        .cloned()
        .collect();
    let review_reason = detect_review_reason(
        &tx,
        &user.id,
        &req.game_id,
        &req.manifest_blob,
        &content_blobs,
    )?;
    let review_status = if review_reason.is_some() {
        "pending"
    } else {
        "approved"
    };
    let is_head = review_status == "approved" && (!req.branch || current_head.is_none());

    let snapshot_id = uuid::Uuid::new_v4().to_string();
    let created_at = now_rfc3339();
    tx.execute(
        "INSERT INTO snapshots(id, user_id, game_id, device_id, parent, created_at, manifest_blob, conflict, note, review_status, review_reason) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            snapshot_id,
            user.id,
            req.game_id,
            req.device_id,
            req.parent,
            created_at,
            req.manifest_blob,
            i64::from(req.conflict),
            req.note,
            review_status,
            review_reason
        ],
    )?;
    let seq = tx.last_insert_rowid();
    for blob in &all_blobs {
        tx.execute(
            "INSERT OR IGNORE INTO snapshot_blobs(snapshot_id, blob_id) VALUES (?1, ?2)",
            params![snapshot_id, blob],
        )?;
    }
    if is_head {
        tx.execute(
            "INSERT INTO heads(user_id, game_id, snapshot_id) VALUES (?1, ?2, ?3) \
             ON CONFLICT(user_id, game_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
            params![user.id, req.game_id, snapshot_id],
        )?;
    }
    tx.commit()?;

    let status = if is_head || review_status == "approved" {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok((
        status,
        Json(SnapshotMeta {
            id: snapshot_id,
            game_id: req.game_id,
            device_id: req.device_id,
            parent: req.parent,
            seq,
            created_at,
            manifest_blob: req.manifest_blob,
            conflict: req.conflict,
            is_head,
            note: req.note.clone(),
            pinned: false,
            review_status: Some(review_status.to_string()),
        }),
    ))
}

async fn set_head(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(game_id): AxumPath<String>,
    Json(req): Json<SetHeadRequest>,
) -> Result<StatusCode, ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_hex64(&game_id, "game id")?;
    let db = state.db.lock().await;
    let belongs: Option<i64> = db
        .query_row(
            "SELECT 1 FROM snapshots WHERE id=?1 AND user_id=?2 AND game_id=?3 AND review_status='approved'",
            params![req.snapshot_id, user.id, game_id],
            |row| row.get(0),
        )
        .optional()?;
    if belongs.is_none() {
        return Err(ApiError::not_found("snapshot not found for this game"));
    }
    db.execute(
        "INSERT INTO heads(user_id, game_id, snapshot_id) VALUES (?1, ?2, ?3) \
         ON CONFLICT(user_id, game_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
        params![user.id, game_id, req.snapshot_id],
    )?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_pin(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<SetPinRequest>,
) -> Result<StatusCode, ApiError> {
    let user = require_user(&state, &headers).await?;
    let db = state.db.lock().await;
    let updated = db.execute(
        "UPDATE snapshots SET pinned=?1 WHERE id=?2 AND user_id=?3",
        params![i64::from(req.pinned), id, user.id],
    )?;
    if updated == 0 {
        return Err(ApiError::not_found("snapshot not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

fn blob_path(blobs_dir: &Path, user_id: &str, blob_id: &str) -> PathBuf {
    blobs_dir.join(user_id).join(&blob_id[..2]).join(blob_id)
}

async fn put_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(blob_id): AxumPath<String>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_hex64(&blob_id, "blob id")?;
    let path = blob_path(&state.blobs_dir, &user.id, &blob_id);
    let db = state.db.lock().await;
    if path.exists() {
        db.execute(
            "INSERT OR IGNORE INTO blobs(user_id, blob_id, size, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![user.id, blob_id, body.len() as i64, now_rfc3339()],
        )?;
        return Ok(StatusCode::OK);
    }
    atomic_write(&path, &body)
        .map_err(|err| ApiError::internal(format!("failed to store blob: {err}")))?;
    db.execute(
        "INSERT OR IGNORE INTO blobs(user_id, blob_id, size, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![user.id, blob_id, body.len() as i64, now_rfc3339()],
    )?;
    Ok(StatusCode::CREATED)
}

async fn head_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(blob_id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_hex64(&blob_id, "blob id")?;
    let db = state.db.lock().await;
    let exists: Option<i64> = db
        .query_row(
            "SELECT 1 FROM blobs WHERE user_id=?1 AND blob_id=?2",
            params![user.id, blob_id],
            |row| row.get(0),
        )
        .optional()?;
    let path = blob_path(&state.blobs_dir, &user.id, &blob_id);
    if exists.is_some() && path.exists() {
        Ok(StatusCode::OK)
    } else {
        Ok(StatusCode::NOT_FOUND)
    }
}

async fn get_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(blob_id): AxumPath<String>,
) -> Result<Response, ApiError> {
    let user = require_user(&state, &headers).await?;
    validate_hex64(&blob_id, "blob id")?;
    the_blob_exists(&state, &user.id, &blob_id).await?;
    let path = blob_path(&state.blobs_dir, &user.id, &blob_id);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| ApiError::not_found("blob file missing"))?;
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/octet-stream")],
        bytes,
    )
        .into_response())
}

fn gc(conn: &mut Connection, blobs_dir: &Path) -> anyhow::Result<(usize, u64)> {
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(24 * 3600))
        .unwrap_or(SystemTime::UNIX_EPOCH);
    let mut removed = 0usize;
    let mut freed = 0u64;
    let users: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id FROM users")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        rows.collect::<Result<Vec<String>, _>>()?
    };
    for user in users {
        let referenced: BTreeSet<String> = {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT sb.blob_id FROM snapshot_blobs sb \
                 JOIN snapshots s ON s.id=sb.snapshot_id WHERE s.user_id=?1",
            )?;
            let rows = stmt.query_map(params![user], |row| row.get(0))?;
            rows.collect::<Result<Vec<String>, _>>()?
                .into_iter()
                .collect()
        };
        let user_dir = blobs_dir.join(&user);
        if user_dir.is_dir() {
            for shard in fs::read_dir(&user_dir)? {
                let shard = shard?;
                if !shard.file_type()?.is_dir() {
                    continue;
                }
                for file in fs::read_dir(shard.path())? {
                    let file = file?;
                    let name = file.file_name().to_string_lossy().into_owned();
                    if name.len() != 64 || !name.chars().all(|c| c.is_ascii_hexdigit()) {
                        continue;
                    }
                    if referenced.contains(&name) {
                        continue;
                    }
                    let meta = file.metadata()?;
                    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    if modified > cutoff {
                        continue;
                    }
                    let size = meta.len();
                    fs::remove_file(file.path())?;
                    conn.execute(
                        "DELETE FROM blobs WHERE user_id=?1 AND blob_id=?2",
                        params![user, name],
                    )?;
                    removed += 1;
                    freed += size;
                }
            }
        }
    }
    conn.execute(
        "DELETE FROM sessions WHERE expires_at<=?1",
        params![now_rfc3339()],
    )?;
    Ok((removed, freed))
}
