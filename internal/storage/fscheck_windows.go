//go:build windows

package storage

import (
	"fmt"
	"path/filepath"
	"strings"

	"golang.org/x/sys/windows"
)

func CheckDataFilesystem(dataDir string) error {
	volume := filepath.VolumeName(dataDir)
	if volume == "" {
		return fmt.Errorf("cannot determine volume for %s", dataDir)
	}
	root, err := windows.UTF16PtrFromString(volume + `\`)
	if err != nil {
		return err
	}
	var fsName [windows.MAX_PATH + 1]uint16
	var volumeName [windows.MAX_PATH + 1]uint16
	var serial, maxComponent, flags uint32
	if err := windows.GetVolumeInformation(root, &volumeName[0], uint32(len(volumeName)), &serial, &maxComponent, &flags, &fsName[0], uint32(len(fsName))); err != nil {
		return fmt.Errorf("read filesystem type for %s: %w", volume, err)
	}
	name := strings.ToUpper(windows.UTF16ToString(fsName[:]))
	switch name {
	case "NTFS", "REFS":
		return nil
	default:
		return fmt.Errorf("data directory %s is on %s; atomic replace requires NTFS or ReFS", dataDir, name)
	}
}
