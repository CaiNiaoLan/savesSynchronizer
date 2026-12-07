package config

import (
	"errors"
	"fmt"
	"os"
	"strconv"
	"strings"
	"time"

	"gopkg.in/yaml.v3"
)

type Config struct {
	Server   ServerConfig   `yaml:"server"`
	Database DatabaseConfig `yaml:"database"`
	Storage  StorageConfig  `yaml:"storage"`
	Auth     AuthConfig     `yaml:"auth"`
	Sync     SyncConfig     `yaml:"sync"`
}

type ServerConfig struct {
	Listen      string `yaml:"listen"`
	PublicURL   string `yaml:"public_url"`
	AdminOrigin string `yaml:"admin_origin"`
	AdminDir    string `yaml:"admin_dir"`
}

type DatabaseConfig struct {
	Driver string `yaml:"driver"`
	DSN    string `yaml:"dsn"`
}

type StorageConfig struct {
	DataDir        string `yaml:"data_dir"`
	CASDir         string `yaml:"cas_dir"`
	MaxUploadBytes int64  `yaml:"max_upload_bytes"`
}

type AuthConfig struct {
	TokenBytes      int    `yaml:"token_bytes"`
	SessionDays     int    `yaml:"session_days"`
	SecureCookie    bool   `yaml:"secure_cookie"`
	Argon2MemoryKiB uint32 `yaml:"argon2_memory_kib"`
	Argon2Time      uint32 `yaml:"argon2_time"`
	Argon2Parallel  uint8  `yaml:"argon2_parallelism"`
}

type SyncConfig struct {
	FullFileThreshold        int64 `yaml:"full_file_threshold"`
	MemoryCardThreshold      int64 `yaml:"memory_card_threshold"`
	BlockSize                int64 `yaml:"block_size"`
	IdempotencyDays          int   `yaml:"idempotency_days"`
	HistoryVersions          int   `yaml:"history_versions"`
	NonManualIntervalMinutes int   `yaml:"non_manual_interval_minutes"`
}

func Default() Config {
	return Config{
		Server:   ServerConfig{Listen: "0.0.0.0:8787", PublicURL: "http://127.0.0.1:8787"},
		Database: DatabaseConfig{Driver: "sqlite", DSN: "./data/savesync.db"},
		Storage: StorageConfig{
			DataDir: "./data", CASDir: "./data/cas", MaxUploadBytes: 1 << 30,
		},
		Auth: AuthConfig{
			TokenBytes: 32, SessionDays: 7, SecureCookie: true,
			Argon2MemoryKiB: 64 * 1024, Argon2Time: 3, Argon2Parallel: 2,
		},
		Sync: SyncConfig{
			FullFileThreshold: 1 << 20, MemoryCardThreshold: 256 << 10, BlockSize: 256 << 10,
			IdempotencyDays: 7, HistoryVersions: 30, NonManualIntervalMinutes: 15,
		},
	}
}

func Load(path string) (Config, error) {
	cfg := Default()
	if path != "" {
		raw, err := os.ReadFile(path)
		if err != nil {
			return cfg, fmt.Errorf("read config: %w", err)
		}
		if err := yaml.Unmarshal(raw, &cfg); err != nil {
			return cfg, fmt.Errorf("parse config: %w", err)
		}
	}
	applyEnv(&cfg)
	if err := cfg.Validate(); err != nil {
		return cfg, err
	}
	return cfg, nil
}

func (c Config) Validate() error {
	if c.Server.Listen == "" {
		return errors.New("server.listen is required")
	}
	if c.Database.Driver != "sqlite" {
		return fmt.Errorf("database.driver %q is not implemented in this batch", c.Database.Driver)
	}
	if c.Database.DSN == "" {
		return errors.New("database.dsn is required")
	}
	if c.Storage.DataDir == "" || c.Storage.CASDir == "" {
		return errors.New("storage.data_dir and storage.cas_dir are required")
	}
	if c.Auth.TokenBytes < 32 {
		return errors.New("auth.token_bytes must be at least 32")
	}
	if c.Auth.SessionDays <= 0 {
		return errors.New("auth.session_days must be positive")
	}
	return nil
}

func (c Config) IdempotencyWindow() time.Duration {
	return time.Duration(c.Sync.IdempotencyDays) * 24 * time.Hour
}

func (c Config) SessionTTL() time.Duration {
	return time.Duration(c.Auth.SessionDays) * 24 * time.Hour
}

func applyEnv(c *Config) {
	setString("SAVESYNC_LISTEN", &c.Server.Listen)
	setString("SAVESYNC_PUBLIC_URL", &c.Server.PublicURL)
	setString("SAVESYNC_ADMIN_ORIGIN", &c.Server.AdminOrigin)
	setString("SAVESYNC_ADMIN_DIR", &c.Server.AdminDir)
	setString("SAVESYNC_DB_DSN", &c.Database.DSN)
	setString("SAVESYNC_DATA_DIR", &c.Storage.DataDir)
	setString("SAVESYNC_CAS_DIR", &c.Storage.CASDir)
	setInt64("SAVESYNC_MAX_UPLOAD_BYTES", &c.Storage.MaxUploadBytes)
	setBool("SAVESYNC_ADMIN_SECURE_COOKIE", &c.Auth.SecureCookie)
	setInt("SAVESYNC_TOKEN_BYTES", &c.Auth.TokenBytes)
	setInt("SAVESYNC_SESSION_DAYS", &c.Auth.SessionDays)
	setUint32("SAVESYNC_ARGON2_MEMORY_KIB", &c.Auth.Argon2MemoryKiB)
	setUint32("SAVESYNC_ARGON2_TIME", &c.Auth.Argon2Time)
	setInt64("SAVESYNC_FULL_FILE_THRESHOLD", &c.Sync.FullFileThreshold)
	setInt64("SAVESYNC_MEMORY_CARD_THRESHOLD", &c.Sync.MemoryCardThreshold)
	setInt64("SAVESYNC_BLOCK_SIZE", &c.Sync.BlockSize)
	setInt("SAVESYNC_IDEMPOTENCY_DAYS", &c.Sync.IdempotencyDays)
	setInt("SAVESYNC_HISTORY_VERSIONS", &c.Sync.HistoryVersions)
	setInt("SAVESYNC_NON_MANUAL_INTERVAL_MINUTES", &c.Sync.NonManualIntervalMinutes)
}

func setString(key string, target *string) {
	if value := strings.TrimSpace(os.Getenv(key)); value != "" {
		*target = value
	}
}

func setInt(key string, target *int) {
	if value, err := strconv.Atoi(os.Getenv(key)); err == nil {
		*target = value
	}
}

func setInt64(key string, target *int64) {
	if value, err := strconv.ParseInt(os.Getenv(key), 10, 64); err == nil {
		*target = value
	}
}

func setUint32(key string, target *uint32) {
	if value, err := strconv.ParseUint(os.Getenv(key), 10, 32); err == nil {
		*target = uint32(value)
	}
}

func setBool(key string, target *bool) {
	if value, err := strconv.ParseBool(os.Getenv(key)); err == nil {
		*target = value
	}
}
