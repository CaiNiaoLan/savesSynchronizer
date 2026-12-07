//go:build !windows

package main

func maybeRunWindowsService(_ func() error) (bool, error) {
	return false, nil
}
