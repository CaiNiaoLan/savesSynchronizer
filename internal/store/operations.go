package store

import (
	"context"
	"database/sql"
	"encoding/json"
	"errors"
	"time"
)

type PendingApply struct {
	ID           string `json:"id"`
	UserID       string `json:"user_id"`
	DeviceID     string `json:"device_id"`
	PathConfigID string `json:"path_config_id"`
	SaveType     string `json:"save_type"`
	OperationID  string `json:"operation_id"`
	PayloadJSON  []byte `json:"payload_json"`
	CreatedAt    string `json:"created_at"`
	ExpiresAt    string `json:"expires_at"`
	AppliedAt    string `json:"applied_at,omitempty"`
}

func (s *Store) CreatePendingApply(ctx context.Context, item PendingApply) (PendingApply, error) {
	if item.ID == "" {
		item.ID = id("pad_")
	}
	if item.CreatedAt == "" {
		item.CreatedAt = now()
	}
	if item.ExpiresAt == "" {
		item.ExpiresAt = time.Now().UTC().Add(7 * 24 * time.Hour).Format(time.RFC3339Nano)
	}
	_, err := s.db.ExecContext(ctx, `INSERT INTO pending_applies(id,user_id,device_id,path_config_id,save_type,operation_id,payload_json,created_at,expires_at)
		VALUES (?,?,?,?,?,?,?,?,?)`, item.ID, item.UserID, item.DeviceID, item.PathConfigID, item.SaveType, item.OperationID, item.PayloadJSON, item.CreatedAt, item.ExpiresAt)
	return item, err
}

func (s *Store) ListPendingApplies(ctx context.Context, userID, deviceID string) ([]PendingApply, error) {
	rows, err := s.db.QueryContext(ctx, `SELECT id,user_id,device_id,path_config_id,save_type,operation_id,payload_json,created_at,expires_at,COALESCE(applied_at,'')
		FROM pending_applies WHERE user_id=? AND device_id=? AND applied_at IS NULL ORDER BY created_at`, userID, deviceID)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []PendingApply
	for rows.Next() {
		var item PendingApply
		if err := rows.Scan(&item.ID, &item.UserID, &item.DeviceID, &item.PathConfigID, &item.SaveType, &item.OperationID, &item.PayloadJSON, &item.CreatedAt, &item.ExpiresAt, &item.AppliedAt); err != nil {
			return nil, err
		}
		out = append(out, item)
	}
	return out, rows.Err()
}

func (s *Store) MarkPendingApplied(ctx context.Context, userID, deviceID, itemID string) error {
	res, err := s.db.ExecContext(ctx, `UPDATE pending_applies SET applied_at=? WHERE id=? AND user_id=? AND device_id=?`, now(), itemID, userID, deviceID)
	if err != nil {
		return err
	}
	n, _ := res.RowsAffected()
	if n == 0 {
		return ErrNotFound
	}
	return nil
}

func (s *Store) PurgeExpiredPending(ctx context.Context, before string) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM pending_applies WHERE expires_at < ?`, before)
	return err
}

type LostFound struct {
	ID            string   `json:"id"`
	UserID        string   `json:"user_id"`
	ArchivedAt    string   `json:"archived_at"`
	ExpiresAt     string   `json:"expires_at"`
	GeneratedAt   string   `json:"generated_at"`
	Status        string   `json:"status"`
	PathConfigIDs []string `json:"path_config_ids"`
}

func (s *Store) ExpireArchives(ctx context.Context) ([]LostFound, error) {
	rows, err := s.db.QueryContext(ctx, `SELECT u.id,u.archived_at FROM users u
		WHERE u.status='archived' AND u.archived_at IS NOT NULL
		AND u.archived_at <= ?
		AND NOT EXISTS (SELECT 1 FROM lost_found lf WHERE lf.user_id=u.id)`,
		time.Now().UTC().Add(-30*24*time.Hour).Format(time.RFC3339Nano))
	if err != nil {
		return nil, err
	}
	type archivedUser struct{ id, archivedAt string }
	var users []archivedUser
	for rows.Next() {
		var u archivedUser
		if err := rows.Scan(&u.id, &u.archivedAt); err != nil {
			rows.Close()
			return nil, err
		}
		users = append(users, u)
	}
	rows.Close()
	var out []LostFound
	for _, user := range users {
		configRows, err := s.db.QueryContext(ctx, `SELECT config_id FROM path_configs WHERE user_id=?`, user.id)
		if err != nil {
			return nil, err
		}
		var ids []string
		for configRows.Next() {
			var configID string
			if err := configRows.Scan(&configID); err != nil {
				configRows.Close()
				return nil, err
			}
			ids = append(ids, configID)
		}
		configRows.Close()
		raw, _ := json.Marshal(ids)
		item := LostFound{
			ID: id("lf_"), UserID: user.id, ArchivedAt: user.archivedAt,
			ExpiresAt:   time.Now().UTC().Format(time.RFC3339Nano),
			GeneratedAt: now(), Status: "pending", PathConfigIDs: ids,
		}
		_, err = s.db.ExecContext(ctx, `INSERT INTO lost_found(id,user_id,archived_at,expires_at,generated_at,status,path_configs_json)
			VALUES (?,?,?,?,?,?,?)`, item.ID, item.UserID, item.ArchivedAt, item.ExpiresAt, item.GeneratedAt, item.Status, string(raw))
		if err != nil {
			return nil, err
		}
		out = append(out, item)
	}
	return out, nil
}

func (s *Store) ListLostFound(ctx context.Context) ([]LostFound, error) {
	rows, err := s.db.QueryContext(ctx, `SELECT id,user_id,archived_at,expires_at,generated_at,status,path_configs_json FROM lost_found ORDER BY generated_at DESC`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []LostFound
	for rows.Next() {
		var item LostFound
		var raw string
		if err := rows.Scan(&item.ID, &item.UserID, &item.ArchivedAt, &item.ExpiresAt, &item.GeneratedAt, &item.Status, &raw); err != nil {
			return nil, err
		}
		_ = json.Unmarshal([]byte(raw), &item.PathConfigIDs)
		out = append(out, item)
	}
	return out, rows.Err()
}

func (s *Store) ReclaimUser(ctx context.Context, userID string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	for _, statement := range []string{
		`DELETE FROM snapshot_placeholders WHERE user_id=?`,
	} {
		_ = statement
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM pending_applies WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM conflicts WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM save_versions WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM save_slots WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM content_objects WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM path_config_overrides WHERE config_id IN (SELECT config_id FROM path_configs WHERE user_id=?)`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM path_configs WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM device_tokens WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM devices WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM admin_sessions WHERE admin_user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE lost_found SET status='reclaimed' WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `DELETE FROM users WHERE id=?`, userID); err != nil {
		return err
	}
	return tx.Commit()
}

func (s *Store) AdminStatus(ctx context.Context) (map[string]any, error) {
	var users, devices, configs, versions, conflicts, pending, bytes, refs int64
	queries := []struct {
		query  string
		target *int64
	}{
		{`SELECT COUNT(*) FROM users`, &users},
		{`SELECT COUNT(*) FROM devices`, &devices},
		{`SELECT COUNT(*) FROM path_configs`, &configs},
		{`SELECT COUNT(*) FROM save_versions`, &versions},
		{`SELECT COUNT(*) FROM conflicts WHERE resolved_at IS NULL`, &conflicts},
		{`SELECT COUNT(*) FROM pending_applies WHERE applied_at IS NULL`, &pending},
		{`SELECT COALESCE(SUM(size),0) FROM content_objects`, &bytes},
		{`SELECT COALESCE(SUM(ref_count),0) FROM content_objects`, &refs},
	}
	for _, item := range queries {
		if err := s.db.QueryRowContext(ctx, item.query).Scan(item.target); err != nil {
			return nil, err
		}
	}
	dedupe := 0.0
	if versions > 0 {
		dedupe = 1 - float64(refs)/float64(versions)
	}
	return map[string]any{
		"users": users, "devices": devices, "path_configs": configs,
		"versions": versions, "conflicts": conflicts, "pending_applies": pending,
		"stored_bytes": bytes, "content_refs": refs, "dedupe_ratio": dedupe,
	}, nil
}

func (s *Store) ClientStatus(ctx context.Context, userID string) (map[string]any, error) {
	var configs, versions, conflicts, pending int64
	queries := []struct {
		query  string
		target *int64
	}{
		{`SELECT COUNT(*) FROM path_configs WHERE user_id=? AND status='active'`, &configs},
		{`SELECT COUNT(*) FROM save_versions WHERE user_id=?`, &versions},
		{`SELECT COUNT(*) FROM conflicts WHERE user_id=? AND resolved_at IS NULL`, &conflicts},
		{`SELECT COUNT(*) FROM pending_applies WHERE user_id=? AND applied_at IS NULL`, &pending},
	}
	for _, item := range queries {
		if err := s.db.QueryRowContext(ctx, item.query, userID).Scan(item.target); err != nil {
			return nil, err
		}
	}
	return map[string]any{"path_configs": configs, "versions": versions, "conflicts": conflicts, "pending_applies": pending}, nil
}

func (s *Store) BaselineHash(ctx context.Context, userID, pathConfigID, saveType string) (string, error) {
	var hash sql.NullString
	err := s.db.QueryRowContext(ctx, `SELECT last_baseline_hash FROM save_slots WHERE user_id=? AND path_config_id=? AND save_type=?`,
		userID, pathConfigID, saveType).Scan(&hash)
	if errors.Is(err, sql.ErrNoRows) {
		return "", ErrNotFound
	}
	if err != nil {
		return "", err
	}
	if !hash.Valid {
		return "", ErrNotFound
	}
	return hash.String, nil
}
