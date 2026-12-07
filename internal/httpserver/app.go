package httpserver

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/CaiNiaoLan/savesynchronizer/internal/config"
	"github.com/CaiNiaoLan/savesynchronizer/internal/storage"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

type App struct {
	cfg       config.Config
	store     store.Repository
	cas       *storage.CAS
	log       *slog.Logger
	cookieKey string
	deltaMu   sync.Mutex
	deltas    map[string]*deltaSession
}

func New(cfg config.Config, st store.Repository, cas *storage.CAS, log *slog.Logger) *App {
	return &App{cfg: cfg, store: st, cas: cas, log: log, cookieKey: "savesync_admin", deltas: map[string]*deltaSession{}}
}

func (a *App) Handler() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /healthz", a.health)
	mux.HandleFunc("GET /api/v1/info", a.info)
	mux.HandleFunc("GET /api/v1/sync/parameters", a.device(a.syncParameters))
	mux.HandleFunc("POST /api/v1/admin/bootstrap", a.adminBootstrap)
	mux.HandleFunc("POST /api/v1/admin/login", a.adminLogin)
	mux.HandleFunc("POST /api/v1/admin/logout", a.admin(a.adminLogout))
	mux.HandleFunc("GET /api/v1/admin/me", a.admin(a.adminMe))
	mux.HandleFunc("GET /api/v1/admin/stats", a.admin(a.adminStats))
	mux.HandleFunc("GET /api/v1/admin/status", a.admin(a.adminStatus))
	mux.HandleFunc("GET /api/v1/admin/lost-found", a.admin(a.adminLostFound))
	mux.HandleFunc("POST /api/v1/admin/lost-found/expire", a.admin(a.adminExpireArchives))
	mux.HandleFunc("POST /api/v1/admin/users/{id}/reclaim", a.admin(a.adminReclaimUser))
	mux.HandleFunc("GET /api/v1/admin/users", a.admin(a.adminListUsers))
	mux.HandleFunc("POST /api/v1/admin/users", a.admin(a.adminCreateUser))
	mux.HandleFunc("POST /api/v1/admin/users/{id}/archive", a.admin(a.adminArchiveUser))
	mux.HandleFunc("POST /api/v1/admin/users/{id}/restore", a.admin(a.adminRestoreUser))
	mux.HandleFunc("POST /api/v1/admin/users/{id}/reset-password", a.admin(a.adminResetPassword))
	mux.HandleFunc("GET /api/v1/admin/users/{id}/path-configs", a.admin(a.adminUserPathConfigs))
	mux.HandleFunc("GET /api/v1/admin/conflicts", a.admin(a.adminConflicts))
	mux.HandleFunc("POST /api/v1/admin/conflicts/{id}/resolve", a.admin(a.adminResolveConflict))
	mux.HandleFunc("GET /api/v1/admin/reference-entries", a.admin(a.adminListReferences))
	mux.HandleFunc("POST /api/v1/admin/reference-entries", a.admin(a.adminUpsertReference))
	mux.HandleFunc("PUT /api/v1/admin/reference-entries/{id}", a.admin(a.adminUpsertReference))
	mux.HandleFunc("DELETE /api/v1/admin/reference-entries/{id}", a.admin(a.adminDeleteReference))
	mux.HandleFunc("POST /api/v1/auth/device-login", a.deviceLogin)
	mux.HandleFunc("POST /api/v1/auth/password", a.device(a.changePassword))
	mux.HandleFunc("GET /api/v1/path-configs", a.device(a.listPathConfigs))
	mux.HandleFunc("PUT /api/v1/path-configs/{id}", a.device(a.putPathConfig))
	mux.HandleFunc("DELETE /api/v1/path-configs/{id}", a.device(a.deletePathConfig))
	mux.HandleFunc("PUT /api/v1/path-configs/{id}/override", a.device(a.putPathOverride))
	mux.HandleFunc("GET /api/v1/reference-entries", a.device(a.listReferences))
	mux.HandleFunc("PUT /api/v1/content/{path_config_id}/{save_type}/{hash}", a.device(a.uploadContent))
	mux.HandleFunc("GET /api/v1/content/{path_config_id}/{save_type}/{hash}", a.device(a.downloadContent))
	mux.HandleFunc("POST /api/v1/delta/plan", a.device(a.deltaPlan))
	mux.HandleFunc("PUT /api/v1/delta/{id}/blocks/{hash}", a.device(a.deltaBlock))
	mux.HandleFunc("POST /api/v1/delta/{id}/commit", a.device(a.deltaCommit))
	mux.HandleFunc("GET /api/v1/status", a.device(a.clientStatus))
	mux.HandleFunc("GET /api/v1/pending-applies", a.device(a.listPendingApplies))
	mux.HandleFunc("POST /api/v1/pending-applies", a.device(a.createPendingApply))
	mux.HandleFunc("POST /api/v1/pending-applies/{id}/applied", a.device(a.markPendingApplied))
	mux.HandleFunc("POST /api/v1/versions", a.device(a.commitVersion))
	mux.HandleFunc("GET /api/v1/versions", a.device(a.listVersions))
	mux.HandleFunc("GET /api/v1/versions/{id}", a.device(a.getVersion))
	mux.HandleFunc("POST /api/v1/versions/{id}/milestone", a.device(a.setMilestone))
	mux.HandleFunc("POST /api/v1/versions/{id}/delete", a.device(a.deleteVersion))
	mux.HandleFunc("GET /api/v1/conflicts", a.device(a.listConflicts))
	mux.HandleFunc("POST /api/v1/conflicts/{id}/resolve", a.device(a.resolveConflict))
	a.mountAdmin(mux)
	return securityHeaders(mux)
}

func (a *App) mountAdmin(mux *http.ServeMux) {
	dist := a.cfg.Server.AdminDir
	if dist == "" {
		dist = adminDist()
	}
	if dist == "" {
		mux.HandleFunc("GET /admin", func(w http.ResponseWriter, r *http.Request) {
			http.Error(w, "admin UI not built; run npm --prefix admin run build", http.StatusServiceUnavailable)
		})
		return
	}
	fileServer := http.FileServer(http.Dir(dist))
	mux.HandleFunc("GET /admin", func(w http.ResponseWriter, r *http.Request) {
		http.ServeFile(w, r, filepath.Join(dist, "index.html"))
	})
	mux.HandleFunc("GET /admin/", func(w http.ResponseWriter, r *http.Request) {
		rel := strings.TrimPrefix(r.URL.Path, "/admin/")
		if rel == "" {
			rel = "index.html"
		}
		full := filepath.Join(dist, filepath.FromSlash(rel))
		if info, err := os.Stat(full); err == nil && !info.IsDir() {
			fileServer.ServeHTTP(w, r)
			return
		}
		http.ServeFile(w, r, filepath.Join(dist, "index.html"))
	})
}

func adminDist() string {
	candidates := []string{"admin/dist", filepath.Join("..", "..", "admin", "dist")}
	for _, candidate := range candidates {
		if info, err := os.Stat(filepath.Join(candidate, "index.html")); err == nil && !info.IsDir() {
			return candidate
		}
	}
	return ""
}

func (a *App) Run(ctx context.Context) error {
	server := &http.Server{
		Addr:              a.cfg.Server.Listen,
		Handler:           a.Handler(),
		ReadHeaderTimeout: 10 * time.Second,
		IdleTimeout:       120 * time.Second,
	}
	listener, err := net.Listen("tcp", a.cfg.Server.Listen)
	if err != nil {
		return err
	}
	errCh := make(chan error, 1)
	go func() {
		a.log.Info("server listening", "address", listener.Addr().String(), "public_url", a.cfg.Server.PublicURL)
		errCh <- server.Serve(listener)
	}()
	select {
	case <-ctx.Done():
		shutdown, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		return server.Shutdown(shutdown)
	case err := <-errCh:
		if errors.Is(err, http.ErrServerClosed) {
			return nil
		}
		return err
	}
}

func (a *App) health(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{"status": "ok"})
}

func (a *App) info(w http.ResponseWriter, r *http.Request) {
	writeJSON(w, http.StatusOK, map[string]any{
		"name": "SaveSync", "version": "0.8.0", "protocol": "openapi-3.1",
		"registration_enabled": false,
	})
}

func (a *App) syncParameters(w http.ResponseWriter, r *http.Request, _ store.AuthDevice) {
	writeJSON(w, http.StatusOK, map[string]any{
		"full_file_threshold":         a.cfg.Sync.FullFileThreshold,
		"memory_card_threshold":       a.cfg.Sync.MemoryCardThreshold,
		"idempotency_days":            a.cfg.Sync.IdempotencyDays,
		"history_versions":            a.cfg.Sync.HistoryVersions,
		"non_manual_interval_minutes": a.cfg.Sync.NonManualIntervalMinutes,
	})
}

func securityHeaders(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("X-Content-Type-Options", "nosniff")
		w.Header().Set("X-Frame-Options", "DENY")
		w.Header().Set("Referrer-Policy", "same-origin")
		next.ServeHTTP(w, r)
	})
}

func writeJSON(w http.ResponseWriter, status int, value any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(value)
}

func writeError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]string{"error": message})
}
