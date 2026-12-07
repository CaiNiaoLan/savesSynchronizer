package main

import (
	"bytes"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"time"

	"github.com/CaiNiaoLan/savesynchronizer/internal/reference"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

type client struct {
	base  string
	token string
	http  *http.Client
}

func main() {
	if len(os.Args) < 2 {
		usage()
		os.Exit(2)
	}
	command := os.Args[1]
	flags := flag.NewFlagSet(command, flag.ExitOnError)
	server := flags.String("server", "http://127.0.0.1:8787", "server URL")
	username := flags.String("username", "", "username")
	password := flags.String("password", "", "password")
	deviceID := flags.String("device-id", "test-device", "device id")
	deviceName := flags.String("device-name", "test client", "device name")
	pathConfigID := flags.String("path-config", "test-config", "path config id")
	displayName := flags.String("display-name", "Test Game", "display name")
	saveType := flags.String("save-type", "battery", "battery|state|config")
	path := flags.String("path", "", "local path")
	file := flags.String("file", "", "file to upload")
	expectedBase := flags.String("expected-baseline", "", "expected baseline hash")
	contentHash := flags.String("hash", "", "content hash for download")
	versionID := flags.String("version", "", "version id for download")
	output := flags.String("out", "", "download output file")
	platform := flags.String("platform", "", "win|linux|android for references")
	_ = flags.Parse(os.Args[2:])

	if *username == "" || *password == "" {
		fatal("username and password are required")
	}
	c := &client{base: *server, http: &http.Client{Timeout: 60 * time.Second}}
	token, err := c.login(*username, *password, *deviceID, *deviceName)
	if err != nil {
		fatal(err.Error())
	}
	c.token = token
	switch command {
	case "upload":
		if *file == "" || *path == "" {
			fatal("upload requires -file and -path")
		}
		if err := c.upload(*pathConfigID, *displayName, *saveType, *path, *file, *expectedBase); err != nil {
			fatal(err.Error())
		}
	case "references":
		if err := c.printReferences(*platform); err != nil {
			fatal(err.Error())
		}
	case "download":
		if *output == "" {
			fatal("download requires -out")
		}
		hash := *contentHash
		if *versionID != "" {
			meta, err := c.version(*versionID)
			if err != nil {
				fatal(err.Error())
			}
			hash = meta.ContentHash
			*pathConfigID = meta.PathConfigID
			*saveType = meta.SaveType
		}
		if hash == "" {
			fatal("download requires -hash or -version")
		}
		if err := c.download(*pathConfigID, *saveType, hash, *output); err != nil {
			fatal(err.Error())
		}
	default:
		usage()
		os.Exit(2)
	}
}

func usage() {
	fmt.Fprintln(os.Stderr, `usage:
  savesync-testclient upload -username U -password P -device-id D -path-config C -display-name N -path LOCAL_PATH -file FILE [-server URL]
  savesync-testclient download -username U -password P -device-id D -path-config C -save-type battery -hash HASH -out FILE`)
}

func randomID() string {
	buf := make([]byte, 16)
	_, _ = rand.Read(buf)
	return hex.EncodeToString(buf)
}

func fatal(message string) {
	fmt.Fprintln(os.Stderr, "error:", message)
	os.Exit(1)
}

func (c *client) printReferences(platform string) error {
	var response struct {
		Entries []store.ReferenceEntry `json:"entries"`
	}
	route := "/api/v1/reference-entries"
	if platform != "" {
		route += "?platform=" + platform
	}
	if err := c.doJSON(http.MethodGet, route, nil, &response); err != nil {
		return err
	}
	builtin, err := reference.Builtin()
	if err != nil {
		return err
	}
	for _, entry := range reference.Merge(builtin, response.Entries) {
		fmt.Printf("%s\t%s\t%s\t%s\n", entry.EntryID, entry.Platform, entry.ReferencePath, entry.Source)
	}
	fmt.Println("display-only: reference entries are never applied automatically")
	return nil
}

func (c *client) login(username, password, deviceID, deviceName string) (string, error) {
	var response struct {
		Token string `json:"token"`
	}
	err := c.doJSON(http.MethodPost, "/api/v1/auth/device-login", map[string]any{
		"username": username, "password": password, "device_id": deviceID, "device_name": deviceName,
	}, &response)
	return response.Token, err
}

func (c *client) upload(pathConfigID, displayName, saveType, path, file, expectedBase string) error {
	body := map[string]any{
		"display_name": displayName, "save_type": saveType, "runtime_lineage": "test-cli",
		"path": path, "sync_enabled": true,
	}
	var ignored map[string]any
	if err := c.doJSON(http.MethodPut, "/api/v1/path-configs/"+pathConfigID, body, &ignored); err != nil {
		return err
	}
	data, err := os.ReadFile(file)
	if err != nil {
		return err
	}
	sum := sha256.Sum256(data)
	hash := hex.EncodeToString(sum[:])
	req, err := http.NewRequest(http.MethodPut,
		c.base+"/api/v1/content/"+pathConfigID+"/"+saveType+"/"+hash, bytes.NewReader(data))
	if err != nil {
		return err
	}
	req.Header.Set("Authorization", "Bearer "+c.token)
	req.Header.Set("Content-Type", "application/octet-stream")
	req.Header.Set("X-Operation-ID", randomID())
	resp, err := c.http.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusCreated && resp.StatusCode != http.StatusOK {
		raw, _ := io.ReadAll(io.LimitReader(resp.Body, 4096))
		return fmt.Errorf("upload failed: %s: %s", resp.Status, raw)
	}
	var version map[string]any
	if err := c.doJSON(http.MethodPost, "/api/v1/versions", map[string]any{
		"path_config_id": pathConfigID, "save_type": saveType, "content_hash": hash,
		"expected_baseline_hash": expectedBase, "runtime_lineage": "test-cli",
	}, &version); err != nil {
		return err
	}
	fmt.Printf("uploaded %s (%d bytes), version=%v\n", hash, len(data), version["id"])
	return nil
}

func (c *client) version(id string) (struct {
	PathConfigID string `json:"path_config_id"`
	SaveType     string `json:"save_type"`
	ContentHash  string `json:"content_hash"`
}, error) {
	var meta struct {
		PathConfigID string `json:"path_config_id"`
		SaveType     string `json:"save_type"`
		ContentHash  string `json:"content_hash"`
	}
	err := c.doJSON(http.MethodGet, "/api/v1/versions/"+id, nil, &meta)
	return meta, err
}

func (c *client) download(pathConfigID, saveType, hash, output string) error {
	req, err := http.NewRequest(http.MethodGet, c.base+"/api/v1/content/"+pathConfigID+"/"+saveType+"/"+hash, nil)
	if err != nil {
		return err
	}
	req.Header.Set("Authorization", "Bearer "+c.token)
	resp, err := c.http.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("download failed: %s", resp.Status)
	}
	dir := filepath.Dir(output)
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(dir, ".savesync-download-*")
	if err != nil {
		return err
	}
	tmpName := tmp.Name()
	defer os.Remove(tmpName)
	hasher := sha256.New()
	size, err := io.Copy(io.MultiWriter(tmp, hasher), resp.Body)
	if err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Sync(); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if got := hex.EncodeToString(hasher.Sum(nil)); got != hash {
		return fmt.Errorf("downloaded hash mismatch: got %s", got)
	}
	if _, err := os.Stat(output); err == nil {
		backup := output + ".bak-" + strconv.FormatInt(time.Now().Unix(), 10)
		if err := os.Rename(output, backup); err != nil {
			return err
		}
	}
	if err := replaceFile(tmpName, output); err != nil {
		return err
	}
	fmt.Printf("downloaded %s (%d bytes) -> %s\n", hash, size, output)
	return nil
}

func (c *client) doJSON(method, route string, request any, response any) error {
	var body io.Reader
	if request != nil {
		raw, err := json.Marshal(request)
		if err != nil {
			return err
		}
		body = bytes.NewReader(raw)
	}
	req, err := http.NewRequest(method, c.base+route, body)
	if err != nil {
		return err
	}
	if request != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if c.token != "" {
		req.Header.Set("Authorization", "Bearer "+c.token)
	}
	resp, err := c.http.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		raw, _ := io.ReadAll(io.LimitReader(resp.Body, 4096))
		return fmt.Errorf("%s %s: %s: %s", method, route, resp.Status, raw)
	}
	if response == nil {
		return nil
	}
	if err := json.NewDecoder(resp.Body).Decode(response); err != nil && !errors.Is(err, io.EOF) {
		return err
	}
	return nil
}
