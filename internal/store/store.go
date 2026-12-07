package store

import (
	"crypto/rand"
	"crypto/sha256"
	"database/sql"
	"embed"
	"encoding/hex"
	"errors"
	"fmt"
	"io/fs"
	"sort"
	"strconv"
	"strings"
	"time"

	_ "modernc.org/sqlite"
)

//go:embed migrations/*.sql
var migrationFiles embed.FS

type Store struct {
	db *sql.DB
}

func Open(dsn string) (*Store, error) {
	db, err := sql.Open("sqlite", dsn)
	if err != nil {
		return nil, fmt.Errorf("open sqlite: %w", err)
	}
	db.SetMaxOpenConns(1)
	if _, err := db.Exec(`PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;`); err != nil {
		db.Close()
		return nil, fmt.Errorf("configure sqlite: %w", err)
	}
	s := &Store{db: db}
	if err := s.migrate(); err != nil {
		db.Close()
		return nil, err
	}
	return s, nil
}

func (s *Store) Close() error { return s.db.Close() }
func (s *Store) DB() *sql.DB  { return s.db }

func (s *Store) migrate() error {
	if _, err := s.db.Exec(`CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL)`); err != nil {
		return fmt.Errorf("create schema_version: %w", err)
	}
	entries, err := fs.ReadDir(migrationFiles, "migrations")
	if err != nil {
		return err
	}
	sort.Slice(entries, func(i, j int) bool { return entries[i].Name() < entries[j].Name() })
	for _, entry := range entries {
		if entry.IsDir() || !strings.HasSuffix(entry.Name(), ".sql") {
			continue
		}
		version, err := strconv.Atoi(strings.SplitN(entry.Name(), "_", 2)[0])
		if err != nil {
			return fmt.Errorf("migration name %q: %w", entry.Name(), err)
		}
		var exists int
		if err := s.db.QueryRow(`SELECT COUNT(*) FROM schema_version WHERE version=?`, version).Scan(&exists); err != nil {
			return err
		}
		if exists > 0 {
			continue
		}
		body, err := migrationFiles.ReadFile("migrations/" + entry.Name())
		if err != nil {
			return err
		}
		if _, err := s.db.Exec(string(body)); err != nil {
			return fmt.Errorf("apply migration %s: %w", entry.Name(), err)
		}
		if _, err := s.db.Exec(`INSERT INTO schema_version(version, applied_at) VALUES (?, ?)`, version, now()); err != nil {
			return err
		}
	}
	return nil
}

func now() string { return time.Now().UTC().Format(time.RFC3339Nano) }

type User struct {
	ID           string `json:"id"`
	Username     string `json:"username"`
	PasswordHash string `json:"-"`
	Role         string `json:"role"`
	Status       string `json:"status"`
	CreatedAt    string `json:"created_at"`
	UpdatedAt    string `json:"updated_at"`
	ArchivedAt   string `json:"archived_at,omitempty"`
}

type Device struct {
	ID         string `json:"id"`
	UserID     string `json:"user_id"`
	Name       string `json:"name"`
	Status     string `json:"status"`
	CreatedAt  string `json:"created_at"`
	LastSeenAt string `json:"last_seen_at"`
}

type PathConfig struct {
	ConfigID       string `json:"config_id"`
	UserID         string `json:"-"`
	DisplayName    string `json:"display_name"`
	SaveType       string `json:"save_type"`
	SyncEnabled    bool   `json:"sync_enabled"`
	AllowCrossCore bool   `json:"allow_cross_core"`
	RuntimeLineage string `json:"runtime_lineage"`
	Path           string `json:"path"`
	DeviceScope    string `json:"device_scope"`
	SourceDeviceID string `json:"source_device_id,omitempty"`
	Status         string `json:"status"`
	UpdatedAt      string `json:"updated_at"`
	OverridePath   string `json:"override_path,omitempty"`
}

type ReferenceEntry struct {
	ID            int64  `json:"id"`
	EntryID       string `json:"entry_id"`
	Platform      string `json:"platform"`
	ReferencePath string `json:"reference_path"`
	HintText      string `json:"hint_text"`
	Operation     string `json:"operation"`
	Enabled       bool   `json:"enabled"`
	UpdatedAt     string `json:"updated_at"`
}

type SaveVersion struct {
	ID             string `json:"id"`
	PathConfigID   string `json:"path_config_id"`
	SaveType       string `json:"save_type"`
	ContentHash    string `json:"content_hash"`
	Size           int64  `json:"size"`
	RuntimeLineage string `json:"runtime_lineage"`
	SourceDeviceID string `json:"source_device_id"`
	Milestone      bool   `json:"milestone"`
	CreatedAt      string `json:"created_at"`
}

type Conflict struct {
	ID             string `json:"id"`
	PathConfigID   string `json:"path_config_id"`
	SaveType       string `json:"save_type"`
	LocalHash      string `json:"local_hash"`
	RemoteHash     string `json:"remote_hash"`
	SourceDeviceID string `json:"source_device_id"`
	CreatedAt      string `json:"created_at"`
	ResolvedAt     string `json:"resolved_at,omitempty"`
	Resolution     string `json:"resolution,omitempty"`
}

type AuthDevice struct {
	DeviceID string
	UserID   string
	Username string
	Role     string
	Status   string
}

var ErrNotFound = errors.New("not found")
var ErrConflict = errors.New("conflict")
var ErrArchived = errors.New("archived")

func id(prefix string) string {
	buf := make([]byte, 16)
	if _, err := rand.Read(buf); err != nil {
		panic(err)
	}
	return prefix + hex.EncodeToString(buf)
}

func hashBytes(data []byte) string {
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}
