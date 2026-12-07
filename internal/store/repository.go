package store

import (
	"context"
	"time"
)

// Repository is the persistence boundary used by the HTTP layer.
// SQLite is the only adapter in the first batch. A PostgreSQL adapter can be
// added behind this interface without changing HTTP handlers.
type Repository interface {
	Close() error

	CountUsers(context.Context) (int, error)
	CreateUser(context.Context, string, string, string) (User, error)
	GetUserByUsername(context.Context, string) (User, error)
	GetUserByID(context.Context, string) (User, error)
	ListUsers(context.Context) ([]User, error)
	UpdateUser(context.Context, string, string, string) (User, error)
	SetUserPassword(context.Context, string, string) error
	ArchiveUser(context.Context, string) error
	RestoreUser(context.Context, string, []string) error

	RotateDeviceToken(context.Context, string, string, string, string) (Device, error)
	AuthenticateDeviceToken(context.Context, string) (AuthDevice, error)
	CreateAdminSession(context.Context, string, string, time.Time) error
	AdminSessionUser(context.Context, string) (User, error)
	DeleteAdminSession(context.Context, string) error
	PurgeExpiredSessions(context.Context) error
	SetBootstrapToken(context.Context, string) error
	BootstrapAdmin(context.Context, string, string, string) (User, error)

	ListPathConfigs(context.Context, string, string) ([]PathConfig, error)
	GetPathConfig(context.Context, string, string, string) (PathConfig, error)
	UpsertPathConfig(context.Context, PathConfig) (PathConfig, error)
	UpsertPathOverride(context.Context, string, string, string, string) error
	ArchivePathConfig(context.Context, string, string) error
	ListReferenceEntries(context.Context, string) ([]ReferenceEntry, error)
	UpsertReferenceEntry(context.Context, ReferenceEntry) (ReferenceEntry, error)
	DeleteReferenceEntry(context.Context, int64) error

	ContentObject(context.Context, string, string, string, string) (ContentObject, error)
	EnsureContentObject(context.Context, string, string, string, string, int64) (ContentObject, error)
	CommitVersion(context.Context, CommitRequest) (CommitResult, error)
	ListVersions(context.Context, string, string, string, int) ([]SaveVersion, error)
	GetVersion(context.Context, string, string) (SaveVersion, error)
	MarkMilestone(context.Context, string, string, bool) error
	DeleteVersion(context.Context, string, string) error
	ListConflicts(context.Context, string) ([]Conflict, error)
	ResolveConflict(context.Context, string, string, string) error
	OperationResponse(context.Context, string, string, string) (int, []byte, bool, error)
	SaveOperationResponse(context.Context, string, string, string, string, string, int, []byte) error
	PurgeOperations(context.Context, string) error
	Stats(context.Context) (map[string]any, error)
	AdminStatus(context.Context) (map[string]any, error)
	ClientStatus(context.Context, string) (map[string]any, error)
	CreatePendingApply(context.Context, PendingApply) (PendingApply, error)
	ListPendingApplies(context.Context, string, string) ([]PendingApply, error)
	MarkPendingApplied(context.Context, string, string, string) error
	PurgeExpiredPending(context.Context, string) error
	ExpireArchives(context.Context) ([]LostFound, error)
	ListLostFound(context.Context) ([]LostFound, error)
	ReclaimUser(context.Context, string) error
	BaselineHash(context.Context, string, string, string) (string, error)
}

var _ Repository = (*Store)(nil)
