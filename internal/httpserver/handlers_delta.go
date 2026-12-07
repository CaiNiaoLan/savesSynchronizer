package httpserver

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/CaiNiaoLan/savesynchronizer/internal/auth"
	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

type deltaSession struct {
	ID           string
	UserID       string
	DeviceID     string
	PathConfigID string
	SaveType     string
	TargetHash   string
	TargetSize   int64
	BlockSize    int64
	BaseHash     string
	BlockHashes  []string
	Dir          string
	CreatedAt    time.Time
}

type deltaPlanRequest struct {
	PathConfigID string   `json:"path_config_id"`
	SaveType     string   `json:"save_type"`
	TargetHash   string   `json:"target_hash"`
	TargetSize   int64    `json:"target_size"`
	BaseHash     string   `json:"base_hash"`
	BlockHashes  []string `json:"block_hashes"`
}

type deltaPlanResponse struct {
	SessionID string   `json:"session_id"`
	BlockSize int64    `json:"block_size"`
	Missing   []string `json:"missing_hashes"`
	Reused    int      `json:"reused_blocks"`
}

func (a *App) deltaPlan(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	var req deltaPlanRequest
	if err := decodeJSON(r, &req); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON body")
		return
	}
	req.TargetHash = strings.ToLower(strings.TrimSpace(req.TargetHash))
	req.BaseHash = strings.ToLower(strings.TrimSpace(req.BaseHash))
	if req.PathConfigID == "" || !validSaveType(req.SaveType) || !validHash(req.TargetHash) ||
		req.TargetSize <= 0 || len(req.BlockHashes) == 0 || len(req.BlockHashes) > 100000 {
		writeError(w, http.StatusBadRequest, "invalid delta plan")
		return
	}
	if _, err := a.store.GetPathConfig(r.Context(), device.UserID, device.DeviceID, req.PathConfigID); err != nil {
		writeError(w, statusForStoreError(err), "path config not found")
		return
	}
	blockSize := a.cfg.Sync.BlockSize
	if blockSize <= 0 {
		blockSize = 256 << 10
	}
	base := req.BaseHash
	if base == "" {
		if value, err := a.store.BaselineHash(r.Context(), device.UserID, req.PathConfigID, req.SaveType); err == nil {
			base = value
		}
	}
	reused := 0
	available := map[string]bool{}
	if base != "" && validHash(base) {
		if file, err := a.cas.Open(device.UserID, req.PathConfigID, req.SaveType, base); err == nil {
			buf := make([]byte, blockSize)
			for {
				n, readErr := file.Read(buf)
				if n > 0 {
					sum := sha256.Sum256(buf[:n])
					available[hex.EncodeToString(sum[:])] = true
				}
				if readErr != nil {
					break
				}
			}
			file.Close()
		}
	}
	missing := make([]string, 0)
	seen := map[string]bool{}
	for _, hash := range req.BlockHashes {
		hash = strings.ToLower(strings.TrimSpace(hash))
		if !validHash(hash) {
			writeError(w, http.StatusBadRequest, "invalid block hash")
			return
		}
		if available[hash] {
			reused++
			continue
		}
		if !seen[hash] {
			seen[hash] = true
			missing = append(missing, hash)
		}
	}
	id := auth.NewID()
	dir := filepath.Join(a.cfg.Storage.DataDir, "delta", id)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		writeError(w, http.StatusInternalServerError, "delta session failed")
		return
	}
	session := &deltaSession{
		ID: id, UserID: device.UserID, DeviceID: device.DeviceID,
		PathConfigID: req.PathConfigID, SaveType: req.SaveType, TargetHash: req.TargetHash,
		TargetSize: req.TargetSize, BlockSize: blockSize, BaseHash: base,
		BlockHashes: req.BlockHashes, Dir: dir, CreatedAt: time.Now(),
	}
	a.deltaMu.Lock()
	a.deltas[id] = session
	a.deltaMu.Unlock()
	writeJSON(w, http.StatusOK, deltaPlanResponse{SessionID: id, BlockSize: blockSize, Missing: missing, Reused: reused})
}

func (a *App) deltaBlock(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	session := a.deltaFor(device, r.PathValue("id"))
	if session == nil {
		writeError(w, http.StatusNotFound, "delta session not found")
		return
	}
	hash := strings.ToLower(r.PathValue("hash"))
	if !validHash(hash) {
		writeError(w, http.StatusBadRequest, "invalid block hash")
		return
	}
	body := http.MaxBytesReader(w, r.Body, session.BlockSize+1)
	defer body.Close()
	data, err := io.ReadAll(body)
	if err != nil {
		writeError(w, http.StatusBadRequest, "read block failed")
		return
	}
	sum := sha256.Sum256(data)
	if hex.EncodeToString(sum[:]) != hash {
		writeError(w, http.StatusBadRequest, "block hash mismatch")
		return
	}
	if err := os.WriteFile(filepath.Join(session.Dir, hash), data, 0o600); err != nil {
		writeError(w, http.StatusInternalServerError, "store block failed")
		return
	}
	w.WriteHeader(http.StatusCreated)
}

func (a *App) deltaCommit(w http.ResponseWriter, r *http.Request, device store.AuthDevice) {
	session := a.deltaFor(device, r.PathValue("id"))
	if session == nil {
		writeError(w, http.StatusNotFound, "delta session not found")
		return
	}
	baseOffsets := map[string]int64{}
	var baseFile *os.File
	if session.BaseHash != "" {
		file, err := a.cas.Open(device.UserID, session.PathConfigID, session.SaveType, session.BaseHash)
		if err == nil {
			baseFile = file
			buf := make([]byte, session.BlockSize)
			var offset int64
			for {
				n, readErr := file.Read(buf)
				if n > 0 {
					sum := sha256.Sum256(buf[:n])
					baseOffsets[hex.EncodeToString(sum[:])] = offset
					offset += int64(n)
				}
				if readErr != nil {
					break
				}
			}
		}
	}
	if baseFile != nil {
		defer baseFile.Close()
	}
	target, err := a.cas.Path(device.UserID, session.PathConfigID, session.SaveType, session.TargetHash)
	if err != nil {
		writeError(w, http.StatusBadRequest, "invalid target")
		return
	}
	if err := os.MkdirAll(filepath.Dir(target), 0o700); err != nil {
		writeError(w, http.StatusInternalServerError, "prepare delta target failed")
		return
	}
	tmp, err := os.CreateTemp(filepath.Dir(target), ".delta-*")
	if err != nil {
		writeError(w, http.StatusInternalServerError, "prepare delta target failed")
		return
	}
	tmpName := tmp.Name()
	defer os.Remove(tmpName)
	for _, hash := range session.BlockHashes {
		hash = strings.ToLower(strings.TrimSpace(hash))
		data, err := os.ReadFile(filepath.Join(session.Dir, hash))
		if err != nil && baseFile != nil {
			if offset, ok := baseOffsets[hash]; ok {
				buf := make([]byte, session.BlockSize)
				n, readErr := baseFile.ReadAt(buf, offset)
				if readErr != nil && !errors.Is(readErr, io.EOF) {
					tmp.Close()
					writeError(w, http.StatusBadRequest, "read base block failed")
					return
				}
				data = buf[:n]
			}
		}
		if data == nil {
			tmp.Close()
			writeError(w, http.StatusBadRequest, "missing delta block")
			return
		}
		if _, err := tmp.Write(data); err != nil {
			tmp.Close()
			writeError(w, http.StatusInternalServerError, "write delta target failed")
			return
		}
	}
	if err := tmp.Sync(); err != nil {
		tmp.Close()
		writeError(w, http.StatusInternalServerError, "sync delta target failed")
		return
	}
	if _, err := tmp.Seek(0, io.SeekStart); err != nil {
		tmp.Close()
		writeError(w, http.StatusInternalServerError, "rewind delta target failed")
		return
	}
	size, err := a.cas.Put(device.UserID, session.PathConfigID, session.SaveType, session.TargetHash, tmp)
	tmp.Close()
	if err != nil {
		writeError(w, http.StatusBadRequest, "delta verify failed: "+err.Error())
		return
	}
	if _, err := a.store.EnsureContentObject(r.Context(), device.UserID, session.PathConfigID, session.SaveType, session.TargetHash, size); err != nil {
		writeError(w, http.StatusInternalServerError, "content metadata failed")
		return
	}
	a.removeDelta(session.ID)
	response, _ := json.Marshal(map[string]any{"hash": session.TargetHash, "size": size, "path_config_id": session.PathConfigID, "save_type": session.SaveType})
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.WriteHeader(http.StatusCreated)
	_, _ = w.Write(response)
}

func (a *App) deltaFor(device store.AuthDevice, id string) *deltaSession {
	a.deltaMu.Lock()
	defer a.deltaMu.Unlock()
	session := a.deltas[id]
	if session == nil || session.UserID != device.UserID || session.DeviceID != device.DeviceID {
		return nil
	}
	if time.Since(session.CreatedAt) > time.Hour {
		delete(a.deltas, id)
		_ = os.RemoveAll(session.Dir)
		return nil
	}
	return session
}

func (a *App) removeDelta(id string) {
	a.deltaMu.Lock()
	session := a.deltas[id]
	delete(a.deltas, id)
	a.deltaMu.Unlock()
	if session != nil {
		_ = os.RemoveAll(session.Dir)
	}
}
