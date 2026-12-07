package storage

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	"github.com/gofrs/flock"
)

var safePart = regexp.MustCompile(`^[A-Za-z0-9_-]{1,128}$`)

type CAS struct {
	root string
}

func NewCAS(root string) (*CAS, error) {
	if err := os.MkdirAll(root, 0o700); err != nil {
		return nil, err
	}
	return &CAS{root: root}, nil
}

func (c *CAS) Path(userID, pathConfigID, saveType, contentHash string) (string, error) {
	if !safePart.MatchString(userID) || !safePart.MatchString(pathConfigID) {
		return "", errors.New("invalid CAS scope")
	}
	if saveType != "battery" && saveType != "state" && saveType != "config" {
		return "", errors.New("invalid save type")
	}
	if len(contentHash) != 64 || !isHex(contentHash) {
		return "", errors.New("invalid content hash")
	}
	return filepath.Join(c.root, userID, pathConfigID, saveType, contentHash), nil
}

func (c *CAS) Put(userID, pathConfigID, saveType, contentHash string, r io.Reader) (int64, error) {
	target, err := c.Path(userID, pathConfigID, saveType, contentHash)
	if err != nil {
		return 0, err
	}
	if info, err := os.Stat(target); err == nil {
		return info.Size(), nil
	}
	if err := os.MkdirAll(filepath.Dir(target), 0o700); err != nil {
		return 0, err
	}
	tmp, err := os.CreateTemp(filepath.Dir(target), ".upload-*")
	if err != nil {
		return 0, err
	}
	tmpName := tmp.Name()
	defer os.Remove(tmpName)
	hasher := sha256.New()
	size, copyErr := io.Copy(io.MultiWriter(tmp, hasher), r)
	if copyErr != nil {
		tmp.Close()
		return 0, copyErr
	}
	if err := tmp.Sync(); err != nil {
		tmp.Close()
		return 0, err
	}
	if err := tmp.Close(); err != nil {
		return 0, err
	}
	if got := hex.EncodeToString(hasher.Sum(nil)); got != contentHash {
		return 0, fmt.Errorf("content hash mismatch: got %s", got)
	}
	if err := os.Chmod(tmpName, 0o600); err != nil {
		return 0, err
	}
	if err := os.Rename(tmpName, target); err != nil {
		return 0, err
	}
	return size, nil
}

func (c *CAS) Open(userID, pathConfigID, saveType, contentHash string) (*os.File, error) {
	target, err := c.Path(userID, pathConfigID, saveType, contentHash)
	if err != nil {
		return nil, err
	}
	return os.Open(target)
}

func (c *CAS) Exists(userID, pathConfigID, saveType, contentHash string) bool {
	target, err := c.Path(userID, pathConfigID, saveType, contentHash)
	if err != nil {
		return false
	}
	_, err = os.Stat(target)
	return err == nil
}

func (c *CAS) RemoveUser(userID string) error {
	if !safePart.MatchString(userID) {
		return errors.New("invalid user id")
	}
	return os.RemoveAll(filepath.Join(c.root, userID))
}

func (c *CAS) Remove(userID, pathConfigID, saveType, contentHash string) error {
	target, err := c.Path(userID, pathConfigID, saveType, contentHash)
	if err != nil {
		return err
	}
	return os.Remove(target)
}

func AcquireDataLock(dataDir string) (*flock.Flock, error) {
	if err := os.MkdirAll(dataDir, 0o700); err != nil {
		return nil, err
	}
	lock := flock.New(filepath.Join(dataDir, "savesync.lock"))
	ok, err := lock.TryLock()
	if err != nil {
		return nil, err
	}
	if !ok {
		return nil, errors.New("data directory is already in use by another server process")
	}
	return lock, nil
}

func isHex(s string) bool {
	for _, r := range s {
		if !strings.ContainsRune("0123456789abcdef", r) {
			return false
		}
	}
	return true
}
