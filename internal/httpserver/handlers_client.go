package httpserver

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"

	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

func (a *App) clientStatus(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	status, err := a.store.ClientStatus(r.Context(), device.UserID)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "status failed")
		return
	}
	writeJSON(w, http.StatusOK, status)
}

func (a *App) listPendingApplies(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	items, err := a.store.ListPendingApplies(r.Context(), device.UserID, device.DeviceID)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "pending applies failed")
		return
	}
	writeJSON(w, http.StatusOK, items)
}

type pendingApplyRequest struct {
	PathConfigID string `json:"path_config_id"`
	SaveType     string `json:"save_type"`
	OperationID  string `json:"operation_id"`
	PayloadJSON  []byte `json:"payload_json"`
}

func (a *App) createPendingApply(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	var req pendingApplyRequest
	if err := decodeJSON(r, &req); err != nil || req.PathConfigID == "" || !validSaveType(req.SaveType) || len(req.PayloadJSON) > 1<<20 {
		writeError(w, http.StatusBadRequest, "invalid pending apply")
		return
	}
	item, err := a.store.CreatePendingApply(r.Context(), store.PendingApply{
		UserID: device.UserID, DeviceID: device.DeviceID, PathConfigID: req.PathConfigID,
		SaveType: req.SaveType, OperationID: req.OperationID, PayloadJSON: req.PayloadJSON,
	})
	if err != nil {
		writeError(w, http.StatusInternalServerError, "create pending apply failed")
		return
	}
	writeJSON(w, http.StatusCreated, item)
}

func (a *App) markPendingApplied(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	if err := a.store.MarkPendingApplied(r.Context(), device.UserID, device.DeviceID, r.PathValue("id")); err != nil {
		writeError(w, statusForStoreError(err), "mark pending apply failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) listPathConfigs(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	configs, err := a.store.ListPathConfigs(r.Context(), device.UserID, device.DeviceID)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list path configs failed")
		return
	}
	filtered := configs[:0]
	for _, config := range configs {
		if deviceAllowed(config.DeviceScope, device.DeviceID) {
			filtered = append(filtered, config)
		}
	}
	writeJSON(w, http.StatusOK, filtered)
}

type pathConfigRequest struct {
	DisplayName    string `json:"display_name"`
	SaveType       string `json:"save_type"`
	SyncEnabled    *bool  `json:"sync_enabled"`
	AllowCrossCore bool   `json:"allow_cross_core"`
	RuntimeLineage string `json:"runtime_lineage"`
	Path           string `json:"path"`
	DeviceScope    string `json:"device_scope"`
}

func (a *App) putPathConfig(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	configID := strings.TrimSpace(r.PathValue("id"))
	var req pathConfigRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	if configID == "" || len(configID) > 128 {
		writeError(w, http.StatusBadRequest, "invalid config_id")
		return
	}
	req.DisplayName = strings.TrimSpace(req.DisplayName)
	req.RuntimeLineage = strings.TrimSpace(req.RuntimeLineage)
	req.Path = strings.TrimSpace(req.Path)
	req.DeviceScope = strings.TrimSpace(req.DeviceScope)
	if req.DisplayName == "" || len(req.DisplayName) > 200 || req.Path == "" || len(req.Path) > 4096 ||
		req.RuntimeLineage == "" || len(req.RuntimeLineage) > 200 {
		writeError(w, http.StatusBadRequest, "display_name, runtime_lineage and path are required and length-limited")
		return
	}
	if req.SaveType != "battery" && req.SaveType != "state" && req.SaveType != "config" {
		writeError(w, http.StatusBadRequest, "save_type must be battery|state|config")
		return
	}
	if req.DeviceScope == "" {
		req.DeviceScope = "all"
	}
	if len(req.DeviceScope) > 200 {
		writeError(w, http.StatusBadRequest, "device_scope is too long")
		return
	}
	syncEnabled := req.SaveType == "battery"
	if req.SyncEnabled != nil {
		syncEnabled = *req.SyncEnabled
	}
	config := store.PathConfig{
		ConfigID: configID, UserID: device.UserID, DisplayName: req.DisplayName,
		SaveType: req.SaveType, SyncEnabled: syncEnabled, AllowCrossCore: req.AllowCrossCore,
		RuntimeLineage: req.RuntimeLineage, Path: req.Path, DeviceScope: req.DeviceScope,
		SourceDeviceID: device.DeviceID,
	}
	saved, err := a.store.UpsertPathConfig(r.Context(), config)
	if err != nil {
		writeError(w, statusForStoreError(err), "save path config failed")
		return
	}
	writeJSON(w, http.StatusOK, saved)
}

func (a *App) deletePathConfig(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	if err := a.store.ArchivePathConfig(r.Context(), device.UserID, r.PathValue("id")); err != nil {
		writeError(w, statusForStoreError(err), "archive path config failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type pathOverrideRequest struct {
	Path string `json:"path"`
}

func (a *App) putPathOverride(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	var req pathOverrideRequest
	if err := decodeJSON(r, &req); err != nil || strings.TrimSpace(req.Path) == "" || len(req.Path) > 4096 {
		writeError(w, http.StatusBadRequest, "path is required and length-limited")
		return
	}
	if err := a.store.UpsertPathOverride(r.Context(), device.UserID, device.DeviceID, r.PathValue("id"), strings.TrimSpace(req.Path)); err != nil {
		writeError(w, statusForStoreError(err), "save override failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) listReferences(w http.ResponseWriter, r *http.Request, _ store.AuthDevice) {
	entries, err := a.store.ListReferenceEntries(r.Context(), r.URL.Query().Get("platform"))
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list reference entries failed")
		return
	}
	enabled := entries[:0]
	for _, entry := range entries {
		if entry.Enabled {
			enabled = append(enabled, entry)
		}
	}
	raw, _ := json.Marshal(enabled)
	sum := sha256.Sum256(raw)
	version := ""
	for _, entry := range enabled {
		if entry.UpdatedAt > version {
			version = entry.UpdatedAt
		}
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"version": version, "content_hash": hex.EncodeToString(sum[:]), "entries": enabled,
	})
}

func (a *App) uploadContent(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	operationID := a.operationID(r)
	if a.replayOperation(w, r, device, operationID) {
		return
	}
	pathConfigID := r.PathValue("path_config_id")
	saveType := r.PathValue("save_type")
	contentHash := strings.ToLower(r.PathValue("hash"))
	if !validSaveType(saveType) || !validHash(contentHash) {
		writeError(w, http.StatusBadRequest, "invalid save_type or content hash")
		return
	}
	if _, err := a.store.GetPathConfig(r.Context(), device.UserID, device.DeviceID, pathConfigID); err != nil {
		writeError(w, statusForStoreError(err), "path config not found")
		return
	}
	body := http.MaxBytesReader(w, r.Body, a.cfg.Storage.MaxUploadBytes)
	defer body.Close()
	size, err := a.cas.Put(device.UserID, pathConfigID, saveType, contentHash, body)
	if err != nil {
		writeError(w, http.StatusBadRequest, "content upload failed: "+err.Error())
		return
	}
	if _, err := a.store.EnsureContentObject(r.Context(), device.UserID, pathConfigID, saveType, contentHash, size); err != nil {
		writeError(w, http.StatusInternalServerError, "content metadata failed")
		return
	}
	response := map[string]any{"hash": contentHash, "size": size, "path_config_id": pathConfigID, "save_type": saveType}
	bodyBytes, _ := json.Marshal(response)
	a.saveOperation(r, device, operationID, http.StatusCreated, bodyBytes)
	writeJSON(w, http.StatusCreated, response)
}

func (a *App) downloadContent(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	pathConfigID := r.PathValue("path_config_id")
	saveType := r.PathValue("save_type")
	contentHash := strings.ToLower(r.PathValue("hash"))
	if !validSaveType(saveType) || !validHash(contentHash) {
		writeError(w, http.StatusBadRequest, "invalid save_type or content hash")
		return
	}
	if _, err := a.store.ContentObject(r.Context(), device.UserID, pathConfigID, saveType, contentHash); err != nil {
		writeError(w, statusForStoreError(err), "content not found")
		return
	}
	file, err := a.cas.Open(device.UserID, pathConfigID, saveType, contentHash)
	if err != nil {
		writeError(w, http.StatusNotFound, "content file not found")
		return
	}
	defer file.Close()
	w.Header().Set("Content-Type", "application/octet-stream")
	http.ServeContent(w, r, contentHash, time.Time{}, file)
}

type commitRequest struct {
	PathConfigID   string `json:"path_config_id"`
	SaveType       string `json:"save_type"`
	ContentHash    string `json:"content_hash"`
	ExpectedBase   string `json:"expected_baseline_hash"`
	RuntimeLineage string `json:"runtime_lineage"`
}

func (a *App) commitVersion(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	var req commitRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	req.ContentHash = strings.ToLower(strings.TrimSpace(req.ContentHash))
	req.ExpectedBase = strings.ToLower(strings.TrimSpace(req.ExpectedBase))
	if req.PathConfigID == "" || !validSaveType(req.SaveType) || !validHash(req.ContentHash) {
		writeError(w, http.StatusBadRequest, "path_config_id, save_type and content_hash are required")
		return
	}
	content, err := a.store.ContentObject(r.Context(), device.UserID, req.PathConfigID, req.SaveType, req.ContentHash)
	if err != nil {
		writeError(w, statusForStoreError(err), "content must be uploaded first")
		return
	}
	result, err := a.store.CommitVersion(r.Context(), store.CommitRequest{
		UserID: device.UserID, DeviceID: device.DeviceID, PathConfigID: req.PathConfigID,
		SaveType: req.SaveType, ContentHash: req.ContentHash, ExpectedBase: req.ExpectedBase,
		RuntimeLineage: req.RuntimeLineage, Size: content.Size, HistoryLimit: a.cfg.Sync.HistoryVersions,
	})
	if errors.Is(err, store.ErrConflict) && result.Conflict != nil {
		writeJSON(w, http.StatusConflict, map[string]any{"error": "baseline conflict", "conflict": result.Conflict})
		return
	}
	if err != nil {
		writeError(w, statusForStoreError(err), "commit failed")
		return
	}
	writeJSON(w, http.StatusCreated, result.Version)
}

func (a *App) listVersions(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	if limit <= 0 || limit > 100 {
		limit = 30
	}
	versions, err := a.store.ListVersions(r.Context(), device.UserID, r.URL.Query().Get("path_config_id"), r.URL.Query().Get("save_type"), limit)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list versions failed")
		return
	}
	writeJSON(w, http.StatusOK, versions)
}

func (a *App) getVersion(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	version, err := a.store.GetVersion(r.Context(), device.UserID, r.PathValue("id"))
	if err != nil {
		writeError(w, statusForStoreError(err), "version not found")
		return
	}
	writeJSON(w, http.StatusOK, version)
}

type milestoneRequest struct {
	Milestone bool `json:"milestone"`
}

func (a *App) setMilestone(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	var req milestoneRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	if err := a.store.MarkMilestone(r.Context(), device.UserID, r.PathValue("id"), req.Milestone); err != nil {
		writeError(w, statusForStoreError(err), "milestone update failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) deleteVersion(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	if err := a.store.DeleteVersion(r.Context(), device.UserID, r.PathValue("id")); err != nil {
		writeError(w, statusForStoreError(err), "delete version failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) listConflicts(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	conflicts, err := a.store.ListConflicts(r.Context(), device.UserID)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list conflicts failed")
		return
	}
	writeJSON(w, http.StatusOK, conflicts)
}

type clientResolveRequest struct {
	Resolution string `json:"resolution"`
}

func (a *App) resolveConflict(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	var req clientResolveRequest
	if err := decodeJSON(r, &req); err != nil || req.Resolution == "" {
		writeError(w, http.StatusBadRequest, "resolution is required")
		return
	}
	if err := a.store.ResolveConflict(r.Context(), device.UserID, r.PathValue("id"), req.Resolution); err != nil {
		writeError(w, statusForStoreError(err), "resolve conflict failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func deviceAllowed(scope, deviceID string) bool {
	scope = strings.TrimSpace(scope)
	if scope == "" || scope == "all" || scope == "*" {
		return true
	}
	scope = strings.Trim(scope, "[]\"")
	for _, value := range strings.Split(scope, ",") {
		if strings.Trim(strings.TrimSpace(value), "\"") == deviceID {
			return true
		}
	}
	return false
}

func validSaveType(value string) bool {
	return value == "battery" || value == "state" || value == "config"
}

func validHash(value string) bool {
	if len(value) != 64 {
		return false
	}
	for _, r := range value {
		if !strings.ContainsRune("0123456789abcdef", r) {
			return false
		}
	}
	return true
}

var _ = io.EOF
