//go:build windows

package main

import (
	"errors"

	"golang.org/x/sys/windows/svc"
)

const serviceName = "savesync-server"

func maybeRunWindowsService(run func() error) (bool, error) {
	isService, err := svc.IsWindowsService()
	if err != nil || !isService {
		return false, err
	}
	return true, svc.Run(serviceName, &serviceHandler{run: run})
}

type serviceHandler struct {
	run func() error
}

func (h *serviceHandler) Execute(_ []string, requests <-chan svc.ChangeRequest, status chan<- svc.Status) (bool, uint32) {
	status <- svc.Status{State: svc.StartPending}
	errCh := make(chan error, 1)
	go func() { errCh <- h.run() }()
	status <- svc.Status{State: svc.Running, Accepts: svc.AcceptStop | svc.AcceptShutdown}
	for {
		select {
		case err := <-errCh:
			if err != nil {
				return false, 1
			}
			return false, 0
		case req := <-requests:
			switch req.Cmd {
			case svc.Interrogate:
				status <- req.CurrentStatus
			case svc.Stop, svc.Shutdown:
				status <- svc.Status{State: svc.StopPending}
				// The process is expected to be terminated by the service manager.
				return false, 0
			default:
				_ = errors.New("unknown service control")
			}
		}
	}
}
