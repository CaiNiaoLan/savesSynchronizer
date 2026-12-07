CREATE TABLE IF NOT EXISTS lost_found (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    archived_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    generated_at TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending','reclaimed')),
    path_configs_json TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS idx_lost_found_status ON lost_found(status, generated_at);
