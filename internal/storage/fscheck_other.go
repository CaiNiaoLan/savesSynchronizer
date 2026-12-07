//go:build !windows && !linux

package storage

import "fmt"

func CheckDataFilesystem(dataDir string) error {
	return fmt.Errorf("atomic filesystem validation is only implemented for Windows and Linux (%s)", dataDir)
}
