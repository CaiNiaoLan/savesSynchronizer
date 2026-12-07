package httpserver

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strings"

	"github.com/CaiNiaoLan/savesynchronizer/internal/auth"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

type deviceHandler func(http.ResponseWriter, *http.Request, store.AuthDevice)
type adminHandler func(http.ResponseWriter, *http.Request, store.User)

func (a *App) device(next deviceHandler) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		header := r.Header.Get("Authorization")
		if !strings.HasPrefix(header, "Bearer ") {
			writeError(w, http.StatusUnauthorized, "missing device token")
			return
		}
		token := strings.TrimSpace(strings.TrimPrefix(header, "Bearer "))
		device, err := a.store.AuthenticateDeviceToken(r.Context(), auth.HashToken(token))
		if err != nil {
			writeError(w, http.StatusUnauthorized, "invalid or revoked device token")
			return
		}
		next(w, r, device)
	}
}

func (a *App) admin(next adminHandler) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		cookie, err := r.Cookie(a.cookieKey)
		if err != nil || cookie.Value == "" {
			writeError(w, http.StatusUnauthorized, "admin session required")
			return
		}
		user, err := a.store.AdminSessionUser(r.Context(), auth.HashToken(cookie.Value))
		if err != nil {
			writeError(w, http.StatusUnauthorized, "admin session expired")
			return
		}
		if user.Role != "admin" || user.Status != "active" {
			writeError(w, http.StatusForbidden, "administrator required")
			return
		}
		next(w, r, user)
	}
}

func decodeJSON(r *http.Request, value any) error {
	defer r.Body.Close()
	decoder := json.NewDecoder(io.LimitReader(r.Body, 1<<20))
	decoder.DisallowUnknownFields()
	return decoder.Decode(value)
}

func (a *App) operationID(r *http.Request) string {
	return strings.TrimSpace(r.Header.Get("X-Operation-ID"))
}

func (a *App) replayOperation(w http.ResponseWriter, r *http.Request, device store.AuthDevice, operationID string) bool {
	if operationID == "" {
		return false
	}
	status, body, found, err := a.store.OperationResponse(r.Context(), device.UserID, device.DeviceID, operationID)
	if err != nil {
		writeError(w, http.StatusInternalServerError, "idempotency lookup failed")
		return true
	}
	if !found {
		return false
	}
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("X-Idempotent-Replay", "true")
	w.WriteHeader(status)
	_, _ = w.Write(body)
	return true
}

func (a *App) saveOperation(r *http.Request, device store.AuthDevice, operationID string, status int, body []byte) {
	if operationID == "" {
		return
	}
	_ = a.store.SaveOperationResponse(context.Background(), device.UserID, device.DeviceID, operationID, r.Method, r.URL.Path, status, body)
}

func statusForStoreError(err error) int {
	switch {
	case errors.Is(err, store.ErrNotFound):
		return http.StatusNotFound
	case errors.Is(err, store.ErrConflict):
		return http.StatusConflict
	case errors.Is(err, store.ErrArchived):
		return http.StatusForbidden
	default:
		return http.StatusInternalServerError
	}
}
