package httpserver

import (
	"net/http"
	"strconv"
	"strings"

	"github.com/CaiNiaoLan/savesynchronizer/internal/auth"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

func (a *App) adminStats(w http.ResponseWriter, r *http.Request, _ store.User) {
	stats, err := a.store.Stats(r.Context())
	if err != nil {
		writeError(w, http.StatusInternalServerError, "stats failed")
		return
	}
	writeJSON(w, http.StatusOK, stats)
}

func (a *App) adminStatus(w http.ResponseWriter, r *http.Request, _ store.User) {
	status, err := a.store.AdminStatus(r.Context())
	if err != nil {
		writeError(w, http.StatusInternalServerError, "status failed")
		return
	}
	writeJSON(w, http.StatusOK, status)
}

func (a *App) adminLostFound(w http.ResponseWriter, r *http.Request, _ store.User) {
	items, err := a.store.ListLostFound(r.Context())
	if err != nil {
		writeError(w, http.StatusInternalServerError, "lost found failed")
		return
	}
	writeJSON(w, http.StatusOK, items)
}

func (a *App) adminExpireArchives(w http.ResponseWriter, r *http.Request, _ store.User) {
	items, err := a.store.ExpireArchives(r.Context())
	if err != nil {
		writeError(w, http.StatusInternalServerError, "archive expiry failed")
		return
	}
	writeJSON(w, http.StatusOK, items)
}

func (a *App) adminReclaimUser(w http.ResponseWriter, r *http.Request, _ store.User) {
	items, err := a.store.ListLostFound(r.Context())
	if err != nil {
		writeError(w, http.StatusInternalServerError, "lost found lookup failed")
		return
	}
	found := false
	for _, item := range items {
		if item.UserID == r.PathValue("id") && item.Status == "pending" {
			found = true
			break
		}
	}
	if !found {
		writeError(w, http.StatusConflict, "user is not in pending lost-found state")
		return
	}
	if err := a.store.ReclaimUser(r.Context(), r.PathValue("id")); err != nil {
		writeError(w, statusForStoreError(err), "reclaim failed")
		return
	}
	_ = a.cas.RemoveUser(r.PathValue("id"))
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) adminListUsers(w http.ResponseWriter, r *http.Request, _ store.User) {
	users, err := a.store.ListUsers(r.Context())
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list users failed")
		return
	}
	out := make([]map[string]any, 0, len(users))
	for _, user := range users {
		out = append(out, publicUser(user))
	}
	writeJSON(w, http.StatusOK, out)
}

type adminCreateUserRequest struct {
	Username string `json:"username"`
	Password string `json:"password"`
	Role     string `json:"role"`
}

func (a *App) adminCreateUser(w http.ResponseWriter, r *http.Request, _ store.User) {
	var req adminCreateUserRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	req.Username = strings.TrimSpace(req.Username)
	if req.Role == "" {
		req.Role = "user"
	}
	if req.Username == "" || (req.Role != "user" && req.Role != "admin") {
		writeError(w, http.StatusBadRequest, "username and role user|admin are required")
		return
	}
	hash, err := auth.HashPassword(req.Password, a.argonParams())
	if err != nil {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	user, err := a.store.CreateUser(r.Context(), req.Username, hash, req.Role)
	if err != nil {
		writeError(w, http.StatusConflict, "username already exists")
		return
	}
	writeJSON(w, http.StatusCreated, publicUser(user))
}

type adminUpdateUserRequest struct {
	Username string `json:"username"`
	Role     string `json:"role"`
}

func (a *App) adminUpdateUser(w http.ResponseWriter, r *http.Request, _ store.User) {
	var req adminUpdateUserRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	req.Username = strings.TrimSpace(req.Username)
	if req.Username == "" || (req.Role != "user" && req.Role != "admin") {
		writeError(w, http.StatusBadRequest, "username and role user|admin are required")
		return
	}
	user, err := a.store.UpdateUser(r.Context(), r.PathValue("id"), req.Username, req.Role)
	if err != nil {
		writeError(w, statusForStoreError(err), "update user failed")
		return
	}
	writeJSON(w, http.StatusOK, publicUser(user))
}

func (a *App) adminArchiveUser(w http.ResponseWriter, r *http.Request, _ store.User) {
	if err := a.store.ArchiveUser(r.Context(), r.PathValue("id")); err != nil {
		writeError(w, statusForStoreError(err), "archive failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type restoreRequest struct {
	PathConfigIDs []string `json:"path_config_ids"`
}

func (a *App) adminRestoreUser(w http.ResponseWriter, r *http.Request, _ store.User) {
	var req restoreRequest
	if r.ContentLength != 0 {
		if err := decodeJSON(r, &req); err != nil {
			writeError(w, http.StatusBadRequest, "invalid JSON body")
			return
		}
	}
	if err := a.store.RestoreUser(r.Context(), r.PathValue("id"), req.PathConfigIDs); err != nil {
		writeError(w, statusForStoreError(err), "restore failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type resetPasswordRequest struct {
	Password string `json:"password"`
}

func (a *App) adminResetPassword(w http.ResponseWriter, r *http.Request, _ store.User) {
	var req resetPasswordRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	hash, err := auth.HashPassword(req.Password, a.argonParams())
	if err != nil {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	if err := a.store.SetUserPassword(r.Context(), r.PathValue("id"), hash); err != nil {
		writeError(w, statusForStoreError(err), "reset password failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) adminUserPathConfigs(w http.ResponseWriter, r *http.Request, _ store.User) {
	configs, err := a.store.ListPathConfigs(r.Context(), r.PathValue("id"), "")
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list path configs failed")
		return
	}
	writeJSON(w, http.StatusOK, configs)
}

func (a *App) adminConflicts(w http.ResponseWriter, r *http.Request, _ store.User) {
	userID := r.URL.Query().Get("user_id")
	if userID == "" {
		writeError(w, http.StatusBadRequest, "user_id is required")
		return
	}
	conflicts, err := a.store.ListConflicts(r.Context(), userID)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list conflicts failed")
		return
	}
	writeJSON(w, http.StatusOK, conflicts)
}

type resolveConflictRequest struct {
	Resolution string `json:"resolution"`
}

func (a *App) adminResolveConflict(w http.ResponseWriter, r *http.Request, _ store.User) {
	userID := r.URL.Query().Get("user_id")
	if userID == "" {
		writeError(w, http.StatusBadRequest, "user_id is required")
		return
	}
	var req resolveConflictRequest
	if err := decodeJSON(r, &req); err != nil || req.Resolution == "" {
		writeError(w, http.StatusBadRequest, "resolution is required")
		return
	}
	if err := a.store.ResolveConflict(r.Context(), userID, r.PathValue("id"), req.Resolution); err != nil {
		writeError(w, statusForStoreError(err), "resolve conflict failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) adminListReferences(w http.ResponseWriter, r *http.Request, _ store.User) {
	entries, err := a.store.ListReferenceEntries(r.Context(), r.URL.Query().Get("platform"))
	if err != nil {
		writeError(w, http.StatusInternalServerError, "list reference entries failed")
		return
	}
	writeJSON(w, http.StatusOK, entries)
}

func (a *App) adminUpsertReference(w http.ResponseWriter, r *http.Request, _ store.User) {
	var entry store.ReferenceEntry
	if err := decodeJSON(r, &entry); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	if entry.ID == 0 && r.PathValue("id") != "" {
		entry.ID, _ = strconv.ParseInt(r.PathValue("id"), 10, 64)
	}
	if entry.EntryID == "" || entry.ReferencePath == "" || !validPlatform(entry.Platform) ||
		(entry.Operation != "append" && entry.Operation != "override") {
		writeError(w, http.StatusBadRequest, "entry_id, platform, reference_path and operation are required")
		return
	}
	saved, err := a.store.UpsertReferenceEntry(r.Context(), entry)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "save reference entry failed")
		return
	}
	writeJSON(w, http.StatusOK, saved)
}

func (a *App) adminDeleteReference(w http.ResponseWriter, r *http.Request, _ store.User) {
	id, err := strconv.ParseInt(r.PathValue("id"), 10, 64)
	if err != nil {
		writeError(w, http.StatusBadRequest, "invalid reference id")
		return
	}
	if err := a.store.DeleteReferenceEntry(r.Context(), id); err != nil {
		writeError(w, http.StatusInternalServerError, "delete reference entry failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func validPlatform(value string) bool {
	return value == "win" || value == "linux" || value == "android"
}
