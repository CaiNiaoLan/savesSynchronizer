package store

import (
	"context"
	"database/sql"
	"errors"
	"fmt"
)

type ContentObject struct {
	Hash      string `json:"hash"`
	Size      int64  `json:"size"`
	RefCount  int64  `json:"ref_count"`
	CreatedAt string `json:"created_at"`
}

func (s *Store) ContentObject(ctx context.Context, userID, pathConfigID, saveType, hash string) (ContentObject, error) {
	var c ContentObject
	err := s.db.QueryRowContext(ctx, `SELECT content_hash,size,ref_count,created_at FROM content_objects
		WHERE user_id=? AND path_config_id=? AND save_type=? AND content_hash=?`, userID, pathConfigID, saveType, hash).
		Scan(&c.Hash, &c.Size, &c.RefCount, &c.CreatedAt)
	if errors.Is(err, sql.ErrNoRows) {
		return ContentObject{}, ErrNotFound
	}
	return c, err
}

func (s *Store) EnsureContentObject(ctx context.Context, userID, pathConfigID, saveType, hash string, size int64) (ContentObject, error) {
	ts := now()
	_, err := s.db.ExecContext(ctx, `INSERT INTO content_objects(user_id,path_config_id,save_type,content_hash,size,ref_count,created_at)
		VALUES (?,?,?,?,?,0,?) ON CONFLICT(user_id,path_config_id,save_type,content_hash) DO NOTHING`,
		userID, pathConfigID, saveType, hash, size, ts)
	if err != nil {
		return ContentObject{}, err
	}
	return s.ContentObject(ctx, userID, pathConfigID, saveType, hash)
}

type CommitRequest struct {
	UserID         string
	DeviceID       string
	PathConfigID   string
	SaveType       string
	ContentHash    string
	ExpectedBase   string
	RuntimeLineage string
	Size           int64
	HistoryLimit   int
}

type CommitResult struct {
	Version  SaveVersion
	Conflict *Conflict
}

func (s *Store) CommitVersion(ctx context.Context, req CommitRequest) (CommitResult, error) {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return CommitResult{}, err
	}
	defer tx.Rollback()
	var status string
	if err := tx.QueryRowContext(ctx, `SELECT status FROM path_configs WHERE user_id=? AND config_id=?`, req.UserID, req.PathConfigID).Scan(&status); err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return CommitResult{}, ErrNotFound
		}
		return CommitResult{}, err
	}
	if status != "active" {
		return CommitResult{}, ErrArchived
	}
	var baseline sql.NullString
	err = tx.QueryRowContext(ctx, `SELECT last_baseline_hash FROM save_slots WHERE user_id=? AND path_config_id=? AND save_type=?`,
		req.UserID, req.PathConfigID, req.SaveType).Scan(&baseline)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return CommitResult{}, err
	}
	current := ""
	if baseline.Valid {
		current = baseline.String
	}
	if !errors.Is(err, sql.ErrNoRows) && current != req.ExpectedBase && current != req.ContentHash {
		conflict := Conflict{
			ID: id("cnf_"), PathConfigID: req.PathConfigID, SaveType: req.SaveType,
			LocalHash: req.ContentHash, RemoteHash: current, SourceDeviceID: req.DeviceID, CreatedAt: now(),
		}
		if _, err := tx.ExecContext(ctx, `INSERT INTO conflicts(id,user_id,path_config_id,save_type,local_hash,remote_hash,source_device_id,created_at)
			VALUES (?,?,?,?,?,?,?,?)`, conflict.ID, req.UserID, conflict.PathConfigID, conflict.SaveType,
			conflict.LocalHash, conflict.RemoteHash, conflict.SourceDeviceID, conflict.CreatedAt); err != nil {
			return CommitResult{}, err
		}
		if err := tx.Commit(); err != nil {
			return CommitResult{}, err
		}
		return CommitResult{Conflict: &conflict}, ErrConflict
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO content_objects(user_id,path_config_id,save_type,content_hash,size,ref_count,created_at)
		VALUES (?,?,?,?,?,0,?) ON CONFLICT(user_id,path_config_id,save_type,content_hash) DO NOTHING`,
		req.UserID, req.PathConfigID, req.SaveType, req.ContentHash, req.Size, now()); err != nil {
		return CommitResult{}, err
	}
	version := SaveVersion{
		ID: id("ver_"), PathConfigID: req.PathConfigID, SaveType: req.SaveType,
		ContentHash: req.ContentHash, Size: req.Size, RuntimeLineage: req.RuntimeLineage,
		SourceDeviceID: req.DeviceID, CreatedAt: now(),
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO save_versions(id,user_id,path_config_id,save_type,content_hash,size,runtime_lineage,source_device_id,milestone,created_at)
		VALUES (?,?,?,?,?,?,?,?,0,?)`, version.ID, req.UserID, version.PathConfigID, version.SaveType,
		version.ContentHash, version.Size, version.RuntimeLineage, version.SourceDeviceID, version.CreatedAt); err != nil {
		return CommitResult{}, err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE content_objects SET ref_count=ref_count+1 WHERE user_id=? AND path_config_id=? AND save_type=? AND content_hash=?`,
		req.UserID, req.PathConfigID, req.SaveType, req.ContentHash); err != nil {
		return CommitResult{}, err
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO save_slots(user_id,path_config_id,save_type,last_baseline_hash,updated_at)
		VALUES (?,?,?,?,?) ON CONFLICT(user_id,path_config_id,save_type) DO UPDATE SET last_baseline_hash=excluded.last_baseline_hash,updated_at=excluded.updated_at`,
		req.UserID, req.PathConfigID, req.SaveType, req.ContentHash, now()); err != nil {
		return CommitResult{}, err
	}
	if err := pruneVersions(ctx, tx, req.UserID, req.PathConfigID, req.SaveType, req.ContentHash, req.HistoryLimit); err != nil {
		return CommitResult{}, err
	}
	if err := tx.Commit(); err != nil {
		return CommitResult{}, err
	}
	return CommitResult{Version: version}, nil
}

func pruneVersions(ctx context.Context, tx *sql.Tx, userID, pathConfigID, saveType, baseline string, keep int) error {
	if keep <= 0 {
		keep = 30
	}
	rows, err := tx.QueryContext(ctx, `SELECT id,content_hash FROM save_versions
		WHERE user_id=? AND path_config_id=? AND save_type=? AND milestone=0 AND content_hash<>?
		ORDER BY created_at DESC`, userID, pathConfigID, saveType, baseline)
	if err != nil {
		return err
	}
	type oldVersion struct{ id, hash string }
	var all []oldVersion
	for rows.Next() {
		var v oldVersion
		if err := rows.Scan(&v.id, &v.hash); err != nil {
			rows.Close()
			return err
		}
		all = append(all, v)
	}
	rows.Close()
	if err := rows.Err(); err != nil {
		return err
	}
	for index, v := range all {
		if index < keep {
			continue
		}
		if _, err := tx.ExecContext(ctx, `DELETE FROM save_versions WHERE id=?`, v.id); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, `UPDATE content_objects SET ref_count=ref_count-1 WHERE user_id=? AND path_config_id=? AND save_type=? AND content_hash=?`,
			userID, pathConfigID, saveType, v.hash); err != nil {
			return err
		}
		if _, err := tx.ExecContext(ctx, `DELETE FROM content_objects WHERE user_id=? AND path_config_id=? AND save_type=? AND content_hash=? AND ref_count<=0`,
			userID, pathConfigID, saveType, v.hash); err != nil {
			return err
		}
	}
	return nil
}

func (s *Store) ListVersions(ctx context.Context, userID, pathConfigID, saveType string, limit int) ([]SaveVersion, error) {
	query := `SELECT id,path_config_id,save_type,content_hash,size,runtime_lineage,source_device_id,milestone,created_at
		FROM save_versions WHERE user_id=?`
	args := []any{userID}
	if pathConfigID != "" {
		query += ` AND path_config_id=?`
		args = append(args, pathConfigID)
	}
	if saveType != "" {
		query += ` AND save_type=?`
		args = append(args, saveType)
	}
	query += ` ORDER BY created_at DESC LIMIT ?`
	args = append(args, limit)
	rows, err := s.db.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []SaveVersion
	for rows.Next() {
		var v SaveVersion
		var milestone int
		if err := rows.Scan(&v.ID, &v.PathConfigID, &v.SaveType, &v.ContentHash, &v.Size, &v.RuntimeLineage, &v.SourceDeviceID, &milestone, &v.CreatedAt); err != nil {
			return nil, err
		}
		v.Milestone = milestone != 0
		out = append(out, v)
	}
	return out, rows.Err()
}

func (s *Store) GetVersion(ctx context.Context, userID, versionID string) (SaveVersion, error) {
	var v SaveVersion
	var milestone int
	err := s.db.QueryRowContext(ctx, `SELECT id,path_config_id,save_type,content_hash,size,runtime_lineage,source_device_id,milestone,created_at
		FROM save_versions WHERE user_id=? AND id=?`, userID, versionID).
		Scan(&v.ID, &v.PathConfigID, &v.SaveType, &v.ContentHash, &v.Size, &v.RuntimeLineage, &v.SourceDeviceID, &milestone, &v.CreatedAt)
	if errors.Is(err, sql.ErrNoRows) {
		return SaveVersion{}, ErrNotFound
	}
	v.Milestone = milestone != 0
	return v, err
}

func (s *Store) ListConflicts(ctx context.Context, userID string) ([]Conflict, error) {
	rows, err := s.db.QueryContext(ctx, `SELECT id,path_config_id,save_type,local_hash,remote_hash,source_device_id,created_at,
		COALESCE(resolved_at,''),COALESCE(resolution,'') FROM conflicts WHERE user_id=? ORDER BY created_at DESC`, userID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Conflict
	for rows.Next() {
		var c Conflict
		if err := rows.Scan(&c.ID, &c.PathConfigID, &c.SaveType, &c.LocalHash, &c.RemoteHash, &c.SourceDeviceID, &c.CreatedAt, &c.ResolvedAt, &c.Resolution); err != nil {
			return nil, err
		}
		out = append(out, c)
	}
	return out, rows.Err()
}

func (s *Store) ResolveConflict(ctx context.Context, userID, conflictID, resolution string) error {
	res, err := s.db.ExecContext(ctx, `UPDATE conflicts SET resolved_at=?,resolution=? WHERE user_id=? AND id=?`,
		now(), resolution, userID, conflictID)
	if err != nil {
		return err
	}
	n, _ := res.RowsAffected()
	if n == 0 {
		return ErrNotFound
	}
	return nil
}

func (s *Store) OperationResponse(ctx context.Context, userID, deviceID, operationID string) (int, []byte, bool, error) {
	var status int
	var body []byte
	err := s.db.QueryRowContext(ctx, `SELECT response_status,response_body FROM operation_ids WHERE user_id=? AND device_id=? AND operation_id=?`,
		userID, deviceID, operationID).Scan(&status, &body)
	if errors.Is(err, sql.ErrNoRows) {
		return 0, nil, false, nil
	}
	return status, body, err == nil, err
}

func (s *Store) SaveOperationResponse(ctx context.Context, userID, deviceID, operationID, method, path string, status int, body []byte) error {
	_, err := s.db.ExecContext(ctx, `INSERT INTO operation_ids(user_id,device_id,operation_id,method,path,response_status,response_body,created_at)
		VALUES (?,?,?,?,?,?,?,?) ON CONFLICT(user_id,device_id,operation_id) DO NOTHING`,
		userID, deviceID, operationID, method, path, status, body, now())
	return err
}

func (s *Store) PurgeOperations(ctx context.Context, before string) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM operation_ids WHERE created_at < ?`, before)
	return err
}

func (s *Store) DeleteVersion(ctx context.Context, userID, versionID string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	var hash, pathConfigID, saveType string
	if err := tx.QueryRowContext(ctx, `SELECT content_hash,path_config_id,save_type FROM save_versions WHERE user_id=? AND id=?`, userID, versionID).Scan(&hash, &pathConfigID, &saveType); err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNotFound
		}
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM save_versions WHERE user_id=? AND id=?`, userID, versionID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE content_objects SET ref_count=ref_count-1 WHERE user_id=? AND path_config_id=? AND save_type=? AND content_hash=?`, userID, pathConfigID, saveType, hash); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM content_objects WHERE user_id=? AND path_config_id=? AND save_type=? AND content_hash=? AND ref_count<=0`, userID, pathConfigID, saveType, hash); err != nil {
		return err
	}
	return tx.Commit()
}

func (s *Store) MarkMilestone(ctx context.Context, userID, versionID string, milestone bool) error {
	res, err := s.db.ExecContext(ctx, `UPDATE save_versions SET milestone=? WHERE user_id=? AND id=?`, boolInt(milestone), userID, versionID)
	if err != nil {
		return err
	}
	n, _ := res.RowsAffected()
	if n == 0 {
		return ErrNotFound
	}
	return nil
}

func (s *Store) Stats(ctx context.Context) (map[string]any, error) {
	var users, devices, configs, versions, objects int
	rows := []struct {
		query  string
		target *int
	}{
		{`SELECT COUNT(*) FROM users WHERE status='active'`, &users},
		{`SELECT COUNT(*) FROM devices WHERE status='active'`, &devices},
		{`SELECT COUNT(*) FROM path_configs WHERE status='active'`, &configs},
		{`SELECT COUNT(*) FROM save_versions`, &versions},
		{`SELECT COUNT(*) FROM content_objects`, &objects},
	}
	for _, item := range rows {
		if err := s.db.QueryRowContext(ctx, item.query).Scan(item.target); err != nil {
			return nil, err
		}
	}
	return map[string]any{"users": users, "devices": devices, "path_configs": configs, "versions": versions, "content_objects": objects}, nil
}

func (s *Store) CheckUserActive(ctx context.Context, userID string) error {
	var status string
	if err := s.db.QueryRowContext(ctx, `SELECT status FROM users WHERE id=?`, userID).Scan(&status); err != nil {
		if errors.Is(err, sql.ErrNoRows) {
			return ErrNotFound
		}
		return err
	}
	if status != "active" {
		return ErrArchived
	}
	return nil
}

func scanVersionRow(row *sql.Row) (SaveVersion, error) {
	var v SaveVersion
	var milestone int
	err := row.Scan(&v.ID, &v.PathConfigID, &v.SaveType, &v.ContentHash, &v.Size, &v.RuntimeLineage, &v.SourceDeviceID, &milestone, &v.CreatedAt)
	if errors.Is(err, sql.ErrNoRows) {
		return SaveVersion{}, ErrNotFound
	}
	v.Milestone = milestone != 0
	return v, err
}

var _ = fmt.Sprintf
