CREATE TABLE IF NOT EXISTS schema_version (
    version INTEGER PRIMARY KEY,
    applied_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('admin','user')),
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','archived')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    archived_at TEXT
);

CREATE TABLE IF NOT EXISTS devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','archived')),
    created_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_devices_user ON devices(user_id, status);

CREATE TABLE IF NOT EXISTS device_tokens (
    token_hash TEXT PRIMARY KEY,
    device_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    revoked_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_device_tokens_device ON device_tokens(device_id, revoked_at);

CREATE TABLE IF NOT EXISTS admin_sessions (
    session_hash TEXT PRIMARY KEY,
    admin_user_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_admin_sessions_expiry ON admin_sessions(expires_at);

CREATE TABLE IF NOT EXISTS bootstrap_tokens (
    token_hash TEXT PRIMARY KEY,
    created_at TEXT NOT NULL,
    used_at TEXT
);

CREATE TABLE IF NOT EXISTS path_configs (
    config_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    display_name TEXT NOT NULL,
    save_type TEXT NOT NULL CHECK (save_type IN ('battery','state','config')),
    sync_enabled INTEGER NOT NULL DEFAULT 0,
    allow_cross_core INTEGER NOT NULL DEFAULT 0,
    runtime_lineage TEXT NOT NULL,
    path TEXT NOT NULL,
    device_scope TEXT NOT NULL DEFAULT 'all',
    source_device_id TEXT,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active','archived')),
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_path_configs_user ON path_configs(user_id, status, updated_at);

CREATE TABLE IF NOT EXISTS path_config_overrides (
    config_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    path TEXT NOT NULL,
    source_device_id TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (config_id, device_id)
);

CREATE TABLE IF NOT EXISTS reference_entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    entry_id TEXT NOT NULL,
    platform TEXT NOT NULL CHECK (platform IN ('win','linux','android')),
    reference_path TEXT NOT NULL,
    hint_text TEXT NOT NULL DEFAULT '',
    operation TEXT NOT NULL CHECK (operation IN ('append','override')),
    enabled INTEGER NOT NULL DEFAULT 1,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_reference_merge ON reference_entries(entry_id, platform, enabled, updated_at);

CREATE TABLE IF NOT EXISTS save_slots (
    user_id TEXT NOT NULL,
    path_config_id TEXT NOT NULL,
    save_type TEXT NOT NULL,
    last_baseline_hash TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (user_id, path_config_id, save_type)
);

CREATE TABLE IF NOT EXISTS content_objects (
    user_id TEXT NOT NULL,
    path_config_id TEXT NOT NULL,
    save_type TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    size INTEGER NOT NULL,
    ref_count INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    PRIMARY KEY (user_id, path_config_id, save_type, content_hash)
);

CREATE TABLE IF NOT EXISTS save_versions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    path_config_id TEXT NOT NULL,
    save_type TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    size INTEGER NOT NULL,
    runtime_lineage TEXT NOT NULL,
    source_device_id TEXT NOT NULL,
    milestone INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_save_versions_slot ON save_versions(user_id, path_config_id, save_type, created_at);

CREATE TABLE IF NOT EXISTS conflicts (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    path_config_id TEXT NOT NULL,
    save_type TEXT NOT NULL,
    local_hash TEXT NOT NULL,
    remote_hash TEXT NOT NULL,
    source_device_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    resolved_at TEXT,
    resolution TEXT
);
CREATE INDEX IF NOT EXISTS idx_conflicts_user ON conflicts(user_id, created_at);

CREATE TABLE IF NOT EXISTS operation_ids (
    user_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    method TEXT NOT NULL,
    path TEXT NOT NULL,
    response_status INTEGER NOT NULL,
    response_body BLOB,
    created_at TEXT NOT NULL,
    PRIMARY KEY (user_id, device_id, operation_id)
);
CREATE INDEX IF NOT EXISTS idx_operation_ids_created ON operation_ids(created_at);

CREATE TABLE IF NOT EXISTS pending_applies (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    path_config_id TEXT NOT NULL,
    save_type TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    payload_json BLOB,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    applied_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_pending_applies_device ON pending_applies(user_id, device_id, applied_at);

CREATE TABLE IF NOT EXISTS archive_records (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    entity_type TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    archived_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    restored_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_archive_user ON archive_records(user_id, expires_at);
