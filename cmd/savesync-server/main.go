package main

import (
	"context"
	"flag"
	"fmt"
	"log/slog"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"
	"time"

	"github.com/CaiNiaoLan/savesynchronizer/internal/auth"
	"github.com/CaiNiaoLan/savesynchronizer/internal/config"
	"github.com/CaiNiaoLan/savesynchronizer/internal/httpserver"
	"github.com/CaiNiaoLan/savesynchronizer/internal/storage"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

func main() {
	if handled, err := maybeRunWindowsService(run); handled {
		if err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
		return
	}
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func run() error {
	configPath := flag.String("config", "", "YAML configuration file")
	listen := flag.String("listen", "", "override server listen address")
	dataDir := flag.String("data-dir", "", "override data directory")
	adminDir := flag.String("admin-dir", "", "override admin static directory")
	flag.Parse()

	cfg, err := config.Load(*configPath)
	if err != nil {
		return err
	}
	if *listen != "" {
		cfg.Server.Listen = *listen
	}
	if *adminDir != "" {
		cfg.Server.AdminDir = *adminDir
	}
	if *dataDir != "" {
		cfg.Storage.DataDir = *dataDir
		cfg.Storage.CASDir = filepath.Join(*dataDir, "cas")
		cfg.Database.DSN = filepath.Join(*dataDir, "savesync.db")
	}
	if err := os.MkdirAll(cfg.Storage.DataDir, 0o700); err != nil {
		return err
	}
	if err := storage.CheckDataFilesystem(cfg.Storage.DataDir); err != nil {
		return err
	}
	lock, err := storage.AcquireDataLock(cfg.Storage.DataDir)
	if err != nil {
		return err
	}
	defer lock.Unlock()
	if err := os.MkdirAll(cfg.Storage.CASDir, 0o700); err != nil {
		return err
	}
	logger := slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelInfo}))
	st, err := store.Open(cfg.Database.DSN)
	if err != nil {
		return err
	}
	defer st.Close()
	cas, err := storage.NewCAS(cfg.Storage.CASDir)
	if err != nil {
		return err
	}
	if err := bootstrapIfNeeded(context.Background(), st, cfg, logger); err != nil {
		return err
	}
	app := httpserver.New(cfg, st, cas, logger)
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	go maintenance(ctx, st, cfg, logger)
	return app.Run(ctx)
}

func bootstrapIfNeeded(ctx context.Context, st *store.Store, cfg config.Config, logger *slog.Logger) error {
	count, err := st.CountUsers(ctx)
	if err != nil {
		return err
	}
	if count > 0 {
		return nil
	}
	token, err := auth.RandomToken(32)
	if err != nil {
		return err
	}
	if err := st.SetBootstrapToken(ctx, auth.HashToken(token)); err != nil {
		return err
	}
	tokenPath := filepath.Join(cfg.Storage.DataDir, "initial-admin-token.txt")
	if err := os.WriteFile(tokenPath, []byte(token+"\n"), 0o600); err != nil {
		return err
	}
	logger.Warn("no users exist; one-time administrator bootstrap token generated",
		"token", token, "token_file", tokenPath,
		"endpoint", "/api/v1/admin/bootstrap")
	fmt.Printf("INITIAL ADMIN TOKEN: %s\n", token)
	fmt.Printf("Use it once with POST /api/v1/admin/bootstrap; it becomes invalid immediately.\n")
	return nil
}

func maintenance(ctx context.Context, st *store.Store, cfg config.Config, logger *slog.Logger) {
	ticker := time.NewTicker(6 * time.Hour)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
			cutoff := time.Now().UTC().Add(-cfg.IdempotencyWindow()).Format(time.RFC3339Nano)
			if err := st.PurgeOperations(ctx, cutoff); err != nil {
				logger.Warn("operation id cleanup failed", "error", err)
			}
			if err := st.PurgeExpiredSessions(ctx); err != nil {
				logger.Warn("session cleanup failed", "error", err)
			}
		}
	}
}
