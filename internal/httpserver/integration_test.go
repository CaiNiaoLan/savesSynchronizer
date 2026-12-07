package httpserver_test

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/cookiejar"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"

	"github.com/CaiNiaoLan/savesynchronizer/internal/auth"
	"github.com/CaiNiaoLan/savesynchronizer/internal/config"
	"github.com/CaiNiaoLan/savesynchronizer/internal/httpserver"
	"github.com/CaiNiaoLan/savesynchronizer/internal/storage"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

func TestFirstBatchFlow(t *testing.T) {
	root := t.TempDir()
	cfg := config.Default()
	cfg.Storage.DataDir = root
	cfg.Storage.CASDir = filepath.Join(root, "cas")
	cfg.Database.DSN = filepath.Join(root, "test.db")
	cfg.Auth.Argon2MemoryKiB = 8 * 1024
	cfg.Auth.Argon2Time = 1
	cfg.Auth.Argon2Parallel = 1
	cfg.Auth.SecureCookie = false

	st, err := store.Open(cfg.Database.DSN)
	if err != nil {
		t.Fatal(err)
	}
	defer st.Close()
	cas, err := storage.NewCAS(cfg.Storage.CASDir)
	if err != nil {
		t.Fatal(err)
	}
	bootstrap := "bootstrap-token-for-test-only-123456"
	if err := st.SetBootstrapToken(context.Background(), auth.HashToken(bootstrap)); err != nil {
		t.Fatal(err)
	}
	app := httpserver.New(cfg, st, cas, discardLogger())
	server := httptest.NewServer(app.Handler())
	defer server.Close()

	jar, _ := cookiejar.New(nil)
	adminClient := &http.Client{Jar: jar}
	userClient := &http.Client{}
	base := server.URL

	callJSON(t, adminClient, http.MethodPost, base+"/api/v1/admin/bootstrap", "", map[string]any{
		"token": bootstrap, "username": "admin", "password": "AdminPass123!",
	}, http.StatusCreated, nil)
	callJSON(t, adminClient, http.MethodPost, base+"/api/v1/admin/login", "", map[string]any{
		"username": "admin", "password": "AdminPass123!",
	}, http.StatusOK, nil)
	callJSON(t, adminClient, http.MethodPost, base+"/api/v1/admin/users", "", map[string]any{
		"username": "alice", "password": "AlicePass123!", "role": "user",
	}, http.StatusCreated, nil)

	var login struct {
		Token string `json:"token"`
	}
	callJSON(t, userClient, http.MethodPost, base+"/api/v1/auth/device-login", "", map[string]any{
		"username": "alice", "password": "AlicePass123!", "device_id": "device-a", "device_name": "A",
	}, http.StatusOK, &login)
	if login.Token == "" {
		t.Fatal("missing device token")
	}

	callJSON(t, userClient, http.MethodPut, base+"/api/v1/path-configs/cfg-1", login.Token, map[string]any{
		"display_name": "Test Game", "save_type": "battery", "runtime_lineage": "native-windows",
		"path": `C:\Saves\Test`,
	}, http.StatusOK, nil)

	data := []byte("save content")
	sum := sha256.Sum256(data)
	hash := hex.EncodeToString(sum[:])
	upload, err := http.NewRequest(http.MethodPut, base+"/api/v1/content/cfg-1/battery/"+hash, bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	upload.Header.Set("Authorization", "Bearer "+login.Token)
	upload.Header.Set("X-Operation-ID", "op-1")
	response, err := userClient.Do(upload)
	if err != nil {
		t.Fatal(err)
	}
	response.Body.Close()
	if response.StatusCode != http.StatusCreated {
		t.Fatalf("upload status: %s", response.Status)
	}

	callJSON(t, userClient, http.MethodPost, base+"/api/v1/versions", login.Token, map[string]any{
		"path_config_id": "cfg-1", "save_type": "battery", "content_hash": hash,
		"expected_baseline_hash": "", "runtime_lineage": "native-windows",
	}, http.StatusCreated, nil)

	var loginB struct {
		Token string `json:"token"`
	}
	callJSON(t, userClient, http.MethodPost, base+"/api/v1/auth/device-login", "", map[string]any{
		"username": "alice", "password": "AlicePass123!", "device_id": "device-b", "device_name": "B",
	}, http.StatusOK, &loginB)
	var configs []struct {
		ConfigID string `json:"config_id"`
		Path     string `json:"path"`
	}
	callJSON(t, userClient, http.MethodGet, base+"/api/v1/path-configs", loginB.Token, nil, http.StatusOK, &configs)
	if len(configs) != 1 || configs[0].ConfigID != "cfg-1" {
		t.Fatalf("unexpected path configs: %+v", configs)
	}
	callJSON(t, userClient, http.MethodPut, base+"/api/v1/path-configs/cfg-1/override", loginB.Token, map[string]any{
		"path": `D:\Saves\Test`,
	}, http.StatusNoContent, nil)

	var versions []struct {
		ID          string `json:"id"`
		ContentHash string `json:"content_hash"`
	}
	callJSON(t, userClient, http.MethodGet, base+"/api/v1/versions?path_config_id=cfg-1&save_type=battery", loginB.Token, nil, http.StatusOK, &versions)
	if len(versions) != 1 || versions[0].ContentHash != hash {
		t.Fatalf("unexpected versions: %+v", versions)
	}

	// A stale baseline with different content must create a conflict, not overwrite.
	other := []byte("different")
	otherSum := sha256.Sum256(other)
	otherHash := hex.EncodeToString(otherSum[:])
	uploadOther, _ := http.NewRequest(http.MethodPut, base+"/api/v1/content/cfg-1/battery/"+otherHash, bytes.NewReader(other))
	uploadOther.Header.Set("Authorization", "Bearer "+loginB.Token)
	uploadOther.Header.Set("X-Operation-ID", "op-2")
	resp, err := userClient.Do(uploadOther)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusCreated {
		t.Fatalf("second upload: %s", resp.Status)
	}
	callJSON(t, userClient, http.MethodPost, base+"/api/v1/versions", loginB.Token, map[string]any{
		"path_config_id": "cfg-1", "save_type": "battery", "content_hash": otherHash,
		"expected_baseline_hash": "stale", "runtime_lineage": "native-windows",
	}, http.StatusConflict, nil)

	// Archive removes API access; restore requires re-authentication with device_id + password.
	var users []struct {
		ID       string `json:"id"`
		Username string `json:"username"`
	}
	callJSON(t, adminClient, http.MethodGet, base+"/api/v1/admin/users", "", nil, http.StatusOK, &users)
	var aliceID string
	for _, user := range users {
		if user.Username == "alice" {
			aliceID = user.ID
		}
	}
	if aliceID == "" {
		t.Fatal("alice not found")
	}
	callJSON(t, adminClient, http.MethodPost, base+"/api/v1/admin/users/"+aliceID+"/archive", "", nil, http.StatusNoContent, nil)
	callJSON(t, userClient, http.MethodGet, base+"/api/v1/path-configs", login.Token, nil, http.StatusUnauthorized, nil)
	callJSON(t, adminClient, http.MethodPost, base+"/api/v1/admin/users/"+aliceID+"/restore", "", map[string]any{}, http.StatusNoContent, nil)
	callJSON(t, userClient, http.MethodPost, base+"/api/v1/auth/device-login", "", map[string]any{
		"username": "alice", "password": "AlicePass123!", "device_id": "device-a", "device_name": "A",
	}, http.StatusOK, nil)
}

func callJSON(t *testing.T, client *http.Client, method, url, token string, body any, want int, out any) {
	t.Helper()
	var reader io.Reader
	if body != nil {
		raw, err := json.Marshal(body)
		if err != nil {
			t.Fatal(err)
		}
		reader = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, url, reader)
	if err != nil {
		t.Fatal(err)
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	resp, err := client.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != want {
		raw, _ := io.ReadAll(resp.Body)
		t.Fatalf("%s %s: got %d want %d: %s", method, url, resp.StatusCode, want, raw)
	}
	if out != nil {
		if err := json.NewDecoder(resp.Body).Decode(out); err != nil && err != io.EOF {
			t.Fatal(err)
		}
	}
}

func discardLogger() *slog.Logger {
	return slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelError}))
}
