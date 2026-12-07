package store

import (
	"context"
	"database/sql"
	"errors"
)

const pathConfigSelect = `SELECT p.config_id,p.user_id,p.display_name,p.save_type,p.sync_enabled,p.allow_cross_core,
	p.runtime_lineage,p.path,p.device_scope,COALESCE(p.source_device_id,''),p.status,p.updated_at,
	COALESCE(o.path,'')
	FROM path_configs p LEFT JOIN path_config_overrides o ON o.config_id=p.config_id AND o.device_id=?`

func scanPathConfig(scanner interface{ Scan(...any) error }) (PathConfig, error) {
	var p PathConfig
	var syncEnabled, allowCross int
	err := scanner.Scan(&p.ConfigID, &p.UserID, &p.DisplayName, &p.SaveType, &syncEnabled, &allowCross,
		&p.RuntimeLineage, &p.Path, &p.DeviceScope, &p.SourceDeviceID, &p.Status, &p.UpdatedAt, &p.OverridePath)
	if errors.Is(err, sql.ErrNoRows) {
		return PathConfig{}, ErrNotFound
	}
	p.SyncEnabled = syncEnabled != 0
	p.AllowCrossCore = allowCross != 0
	return p, err
}

func (s *Store) ListPathConfigs(ctx context.Context, userID, deviceID string) ([]PathConfig, error) {
	rows, err := s.db.QueryContext(ctx, pathConfigSelect+` WHERE p.user_id=? AND p.status='active' ORDER BY p.display_name,p.config_id`, deviceID, userID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []PathConfig
	for rows.Next() {
		p, err := scanPathConfig(rows)
		if err != nil {
			return nil, err
		}
		out = append(out, p)
	}
	return out, rows.Err()
}

func (s *Store) GetPathConfig(ctx context.Context, userID, deviceID, configID string) (PathConfig, error) {
	return scanPathConfig(s.db.QueryRowContext(ctx, pathConfigSelect+` WHERE p.user_id=? AND p.config_id=?`, deviceID, userID, configID))
}

func (s *Store) UpsertPathConfig(ctx context.Context, p PathConfig) (PathConfig, error) {
	ts := now()
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return PathConfig{}, err
	}
	defer tx.Rollback()
	var owner string
	err = tx.QueryRowContext(ctx, `SELECT user_id FROM path_configs WHERE config_id=?`, p.ConfigID).Scan(&owner)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return PathConfig{}, err
	}
	if err == nil && owner != p.UserID {
		return PathConfig{}, ErrConflict
	}
	if err == nil {
		_, err = tx.ExecContext(ctx, `UPDATE path_configs SET display_name=?,save_type=?,sync_enabled=?,allow_cross_core=?,
			runtime_lineage=?,path=?,device_scope=?,source_device_id=?,status='active',updated_at=? WHERE config_id=? AND user_id=?`,
			p.DisplayName, p.SaveType, boolInt(p.SyncEnabled), boolInt(p.AllowCrossCore), p.RuntimeLineage, p.Path,
			p.DeviceScope, p.SourceDeviceID, ts, p.ConfigID, p.UserID)
	} else {
		if p.SourceDeviceID == "" {
			p.SourceDeviceID = ""
		}
		_, err = tx.ExecContext(ctx, `INSERT INTO path_configs(config_id,user_id,display_name,save_type,sync_enabled,allow_cross_core,
			runtime_lineage,path,device_scope,source_device_id,status,updated_at)
			VALUES (?,?,?,?,?,?,?,?,?,?, 'active', ?)`,
			p.ConfigID, p.UserID, p.DisplayName, p.SaveType, boolInt(p.SyncEnabled), boolInt(p.AllowCrossCore),
			p.RuntimeLineage, p.Path, p.DeviceScope, p.SourceDeviceID, ts)
	}
	if err != nil {
		return PathConfig{}, err
	}
	if err := tx.Commit(); err != nil {
		return PathConfig{}, err
	}
	return s.GetPathConfig(ctx, p.UserID, p.SourceDeviceID, p.ConfigID)
}

func (s *Store) UpsertPathOverride(ctx context.Context, userID, deviceID, configID, path string) error {
	var count int
	if err := s.db.QueryRowContext(ctx, `SELECT COUNT(*) FROM path_configs WHERE user_id=? AND config_id=? AND status='active'`, userID, configID).Scan(&count); err != nil {
		return err
	}
	if count == 0 {
		return ErrNotFound
	}
	_, err := s.db.ExecContext(ctx, `INSERT INTO path_config_overrides(config_id,device_id,path,source_device_id,updated_at)
		VALUES (?,?,?,?,?) ON CONFLICT(config_id,device_id) DO UPDATE SET path=excluded.path,source_device_id=excluded.source_device_id,updated_at=excluded.updated_at`,
		configID, deviceID, path, deviceID, now())
	return err
}

func (s *Store) ArchivePathConfig(ctx context.Context, userID, configID string) error {
	res, err := s.db.ExecContext(ctx, `UPDATE path_configs SET status='archived',updated_at=? WHERE user_id=? AND config_id=?`, now(), userID, configID)
	if err != nil {
		return err
	}
	n, _ := res.RowsAffected()
	if n == 0 {
		return ErrNotFound
	}
	return nil
}

func boolInt(v bool) int {
	if v {
		return 1
	}
	return 0
}

func (s *Store) ListReferenceEntries(ctx context.Context, platform string) ([]ReferenceEntry, error) {
	query := `SELECT id,entry_id,platform,reference_path,hint_text,operation,enabled,updated_at FROM reference_entries`
	args := []any{}
	if platform != "" {
		query += ` WHERE platform=?`
		args = append(args, platform)
	}
	query += ` ORDER BY entry_id,platform,operation,id`
	rows, err := s.db.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []ReferenceEntry
	for rows.Next() {
		var e ReferenceEntry
		var enabled int
		if err := rows.Scan(&e.ID, &e.EntryID, &e.Platform, &e.ReferencePath, &e.HintText, &e.Operation, &enabled, &e.UpdatedAt); err != nil {
			return nil, err
		}
		e.Enabled = enabled != 0
		out = append(out, e)
	}
	return out, rows.Err()
}

func (s *Store) UpsertReferenceEntry(ctx context.Context, e ReferenceEntry) (ReferenceEntry, error) {
	e.UpdatedAt = now()
	if e.ID == 0 {
		res, err := s.db.ExecContext(ctx, `INSERT INTO reference_entries(entry_id,platform,reference_path,hint_text,operation,enabled,updated_at)
			VALUES (?,?,?,?,?,?,?)`, e.EntryID, e.Platform, e.ReferencePath, e.HintText, e.Operation, boolInt(e.Enabled), e.UpdatedAt)
		if err != nil {
			return ReferenceEntry{}, err
		}
		e.ID, _ = res.LastInsertId()
		return e, nil
	}
	_, err := s.db.ExecContext(ctx, `UPDATE reference_entries SET entry_id=?,platform=?,reference_path=?,hint_text=?,operation=?,enabled=?,updated_at=? WHERE id=?`,
		e.EntryID, e.Platform, e.ReferencePath, e.HintText, e.Operation, boolInt(e.Enabled), e.UpdatedAt, e.ID)
	return e, err
}

func (s *Store) DeleteReferenceEntry(ctx context.Context, entryID int64) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM reference_entries WHERE id=?`, entryID)
	return err
}
