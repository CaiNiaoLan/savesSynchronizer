//go:build linux

package storage

import (
	"fmt"
	"os"

	"golang.org/x/sys/unix"
)

const (
	ext4Magic  = 0xEF53
	btrfsMagic = 0x9123683E
	xfsMagic   = 0x58465342
	ntfsMagic  = 0x5346544E
)

func CheckDataFilesystem(dataDir string) error {
	var st unix.Statfs_t
	if err := unix.Statfs(dataDir, &st); err != nil {
		return fmt.Errorf("statfs %s: %w", dataDir, err)
	}
	fsType := uint32(st.Type)
	switch fsType {
	case ext4Magic, btrfsMagic, xfsMagic, ntfsMagic:
		return nil
	default:
		return fmt.Errorf("data directory %s is on unsupported filesystem type 0x%x; require ext4, btrfs, xfs, or ntfs", dataDir, fsType)
	}
}

var _ = os.ErrNotExist
