package httpserver

import (
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/CaiNiaoLan/savesynchronizer/internal/auth"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

type bootstrapRequest struct {
	Token    string `json:"token"`
	Username string `json:"username"`
	Password string `json:"password"`
}

func (a *App) adminBootstrap(w http.ResponseWriter, r *http.Request) {
	var req bootstrapRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	hash, err := auth.HashPassword(req.Password, a.argonParams())
	if err != nil {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	user, err := a.store.BootstrapAdmin(r.Context(), auth.HashToken(strings.TrimSpace(req.Token)), strings.TrimSpace(req.Username), hash)
	if err != nil {
		writeError(w, statusForStoreError(err), "bootstrap token is invalid, used, or users already exist")
		return
	}
	_ = os.Remove(filepath.Join(a.cfg.Storage.DataDir, "initial-admin-token.txt"))
	writeJSON(w, http.StatusCreated, map[string]any{"user": publicUser(user)})
}

type loginRequest struct {
	Username   string `json:"username"`
	Password   string `json:"password"`
	DeviceID   string `json:"device_id"`
	DeviceName string `json:"device_name"`
}

func (a *App) deviceLogin(w http.ResponseWriter, r *http.Request) {
	var req loginRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	req.Username = strings.TrimSpace(req.Username)
	req.DeviceID = strings.TrimSpace(req.DeviceID)
	if req.Username == "" || req.Password == "" || req.DeviceID == "" || len(req.DeviceID) > 128 {
		writeError(w, http.StatusBadRequest, "username, password and device_id are required")
		return
	}
	if req.DeviceName == "" {
		req.DeviceName = req.DeviceID
	}
	user, err := a.store.GetUserByUsername(r.Context(), req.Username)
	if err != nil || user.Status != "active" || !auth.VerifyPassword(req.Password, user.PasswordHash) {
		writeError(w, http.StatusUnauthorized, "invalid username or password")
		return
	}
	token, err := auth.RandomToken(a.cfg.Auth.TokenBytes)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "token generation failed")
		return
	}
	device, err := a.store.RotateDeviceToken(r.Context(), user.ID, req.DeviceID, req.DeviceName, auth.HashToken(token))
	if err != nil {
		writeError(w, statusForStoreError(err), "device login failed")
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{
		"token":      token,
		"device":     device,
		"user":       publicUser(user),
		"expires_at": time.Now().UTC().Add(365 * 24 * time.Hour).Format(time.RFC3339Nano),
	})
}

type changePasswordRequest struct {
	OldPassword string `json:"old_password"`
	NewPassword string `json:"new_password"`
}

func (a *App) changePassword(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	var req changePasswordRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	user, err := a.store.GetUserByID(r.Context(), device.UserID)
	if err != nil || !auth.VerifyPassword(req.OldPassword, user.PasswordHash) {
		writeError(w, http.StatusUnauthorized, "old password is incorrect")
		return
	}
	hash, err := auth.HashPassword(req.NewPassword, a.argonParams())
	if err != nil {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	if err := a.store.SetUserPassword(r.Context(), user.ID, hash); err != nil {
		writeError(w, statusForStoreError(err), "password change failed")
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

type adminLoginRequest struct {
	Username string `json:"username"`
	Password string `json:"password"`
}

func (a *App) adminLogin(w http.ResponseWriter, r *http.Request) {
	var req adminLoginRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	user, err := a.store.GetUserByUsername(r.Context(), strings.TrimSpace(req.Username))
	if err != nil || user.Role != "admin" || user.Status != "active" || !auth.VerifyPassword(req.Password, user.PasswordHash) {
		writeError(w, http.StatusUnauthorized, "invalid administrator credentials")
		return
	}
	session, err := auth.RandomToken(32)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "session generation failed")
		return
	}
	expires := time.Now().UTC().Add(a.cfg.SessionTTL())
	if err := a.store.CreateAdminSession(r.Context(), auth.HashToken(session), user.ID, expires); err != nil {
		writeError(w, http.StatusInternalServerError, "session creation failed")
		return
	}
	http.SetCookie(w, &http.Cookie{
		Name: a.cookieKey, Value: session, Path: "/", HttpOnly: true,
		Secure: a.cfg.Auth.SecureCookie, SameSite: http.SameSiteLaxMode,
		Expires: expires, MaxAge: int(a.cfg.SessionTTL().Seconds()),
	})
	writeJSON(w, http.StatusOK, map[string]any{"user": publicUser(user), "expires_at": expires.Format(time.RFC3339Nano)})
}

func (a *App) adminLogout(w http.ResponseWriter, r *http.Request, _ store.User) {
	if cookie, err := r.Cookie(a.cookieKey); err == nil {
		_ = a.store.DeleteAdminSession(r.Context(), auth.HashToken(cookie.Value))
	}
	http.SetCookie(w, &http.Cookie{Name: a.cookieKey, Value: "", Path: "/", MaxAge: -1, HttpOnly: true, Secure: a.cfg.Auth.SecureCookie, SameSite: http.SameSiteLaxMode})
	w.WriteHeader(http.StatusNoContent)
}

func (a *App) adminMe(w http.ResponseWriter, _ *http.Request, user store.User) {
	writeJSON(w, http.StatusOK, map[string]any{"user": publicUser(user)})
}

func (a *App) argonParams() auth.Params {
	return auth.Params{
		Memory: a.cfg.Auth.Argon2MemoryKiB, Iterations: a.cfg.Auth.Argon2Time,
		Parallelism: a.cfg.Auth.Argon2Parallel, SaltLength: 16, KeyLength: 32,
	}
}

func publicUser(user store.User) map[string]any {
	return map[string]any{
		"id": user.ID, "username": user.Username, "role": user.Role,
		"status": user.Status, "created_at": user.CreatedAt, "updated_at": user.UpdatedAt,
		"archived_at": user.ArchivedAt,
	}
}
