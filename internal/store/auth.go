package store

import (
	"context"
	"database/sql"
	"errors"
	"time"
)

func (s *Store) CountUsers(ctx context.Context) (int, error) {
	var n int
	err := s.db.QueryRowContext(ctx, `SELECT COUNT(*) FROM users`).Scan(&n)
	return n, err
}

func (s *Store) CreateUser(ctx context.Context, username, passwordHash, role string) (User, error) {
	u := User{
		ID: id("usr_"), Username: username, PasswordHash: passwordHash, Role: role,
		Status: "active", CreatedAt: now(), UpdatedAt: now(),
	}
	_, err := s.db.ExecContext(ctx, `INSERT INTO users(id, username, password_hash, role, status, created_at, updated_at)
		VALUES (?, ?, ?, ?, 'active', ?, ?)`,
		u.ID, u.Username, u.PasswordHash, u.Role, u.CreatedAt, u.UpdatedAt)
	if err != nil {
		return User{}, err
	}
	return u, nil
}

func (s *Store) GetUserByUsername(ctx context.Context, username string) (User, error) {
	return scanUser(s.db.QueryRowContext(ctx, userSelect+` WHERE username=?`, username))
}

func (s *Store) GetUserByID(ctx context.Context, userID string) (User, error) {
	return scanUser(s.db.QueryRowContext(ctx, userSelect+` WHERE id=?`, userID))
}

const userSelect = `SELECT id, username, password_hash, role, status, created_at, updated_at, COALESCE(archived_at,'')
	FROM users`

func scanUser(row *sql.Row) (User, error) {
	var u User
	err := row.Scan(&u.ID, &u.Username, &u.PasswordHash, &u.Role, &u.Status, &u.CreatedAt, &u.UpdatedAt, &u.ArchivedAt)
	if errors.Is(err, sql.ErrNoRows) {
		return User{}, ErrNotFound
	}
	return u, err
}

func (s *Store) ListUsers(ctx context.Context) ([]User, error) {
	rows, err := s.db.QueryContext(ctx, userSelect+` ORDER BY username`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var users []User
	for rows.Next() {
		var u User
		if err := rows.Scan(&u.ID, &u.Username, &u.PasswordHash, &u.Role, &u.Status, &u.CreatedAt, &u.UpdatedAt, &u.ArchivedAt); err != nil {
			return nil, err
		}
		users = append(users, u)
	}
	return users, rows.Err()
}

func (s *Store) UpdateUser(ctx context.Context, userID, username, role string) (User, error) {
	res, err := s.db.ExecContext(ctx, `UPDATE users SET username=?, role=?, updated_at=? WHERE id=?`, username, role, now(), userID)
	if err != nil {
		return User{}, err
	}
	n, _ := res.RowsAffected()
	if n == 0 {
		return User{}, ErrNotFound
	}
	return s.GetUserByID(ctx, userID)
}

func (s *Store) SetUserPassword(ctx context.Context, userID, passwordHash string) error {
	res, err := s.db.ExecContext(ctx, `UPDATE users SET password_hash=?, updated_at=? WHERE id=?`, passwordHash, now(), userID)
	if err != nil {
		return err
	}
	n, _ := res.RowsAffected()
	if n == 0 {
		return ErrNotFound
	}
	return s.RevokeUserTokens(ctx, userID)
}

func (s *Store) ArchiveUser(ctx context.Context, userID string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	ts := now()
	expires := time.Now().UTC().Add(30 * 24 * time.Hour).Format(time.RFC3339Nano)
	if _, err := tx.ExecContext(ctx, `UPDATE users SET status='archived', archived_at=?, updated_at=? WHERE id=? AND status='active'`, ts, ts, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE path_configs SET status='archived', updated_at=? WHERE user_id=?`, ts, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE devices SET status='archived' WHERE user_id=?`, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE device_tokens SET revoked_at=? WHERE user_id=? AND revoked_at IS NULL`, ts, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO archive_records(id,user_id,entity_type,entity_id,archived_at,expires_at)
		VALUES (?, ?, 'user', ?, ?, ?)`, id("arc_"), userID, userID, ts, expires); err != nil {
		return err
	}
	return tx.Commit()
}

func (s *Store) RestoreUser(ctx context.Context, userID string, configIDs []string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	ts := now()
	res, err := tx.ExecContext(ctx, `UPDATE users SET status='active', archived_at=NULL, updated_at=? WHERE id=? AND status='archived'`, ts, userID)
	if err != nil {
		return err
	}
	n, _ := res.RowsAffected()
	if n == 0 {
		return ErrNotFound
	}
	if _, err := tx.ExecContext(ctx, `UPDATE devices SET status='active' WHERE user_id=?`, userID); err != nil {
		return err
	}
	if len(configIDs) == 0 {
		_, err = tx.ExecContext(ctx, `UPDATE path_configs SET status='active', updated_at=? WHERE user_id=?`, ts, userID)
	} else {
		for _, configID := range configIDs {
			var count int
			if err := tx.QueryRowContext(ctx, `SELECT COUNT(*) FROM path_configs WHERE user_id=? AND config_id=?`, userID, configID).Scan(&count); err != nil {
				return err
			}
			if count == 0 {
				return errors.New("selected path config does not exist for user")
			}
		}
		for _, configID := range configIDs {
			if _, err := tx.ExecContext(ctx, `UPDATE path_configs SET status='active', updated_at=? WHERE user_id=? AND config_id=?`, ts, userID, configID); err != nil {
				return err
			}
		}
	}
	if _, err := tx.ExecContext(ctx, `UPDATE archive_records SET restored_at=? WHERE user_id=? AND restored_at IS NULL`, ts, userID); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE device_tokens SET revoked_at=? WHERE user_id=? AND revoked_at IS NULL`, ts, userID); err != nil {
		return err
	}
	return tx.Commit()
}

func (s *Store) CreateDevice(ctx context.Context, deviceID, userID, name string) (Device, error) {
	d := Device{ID: deviceID, UserID: userID, Name: name, Status: "active", CreatedAt: now(), LastSeenAt: now()}
	_, err := s.db.ExecContext(ctx, `INSERT INTO devices(id,user_id,name,status,created_at,last_seen_at)
		VALUES (?,?,?, 'active', ?, ?) ON CONFLICT(id) DO UPDATE SET name=excluded.name, last_seen_at=excluded.last_seen_at`,
		d.ID, d.UserID, d.Name, d.CreatedAt, d.LastSeenAt)
	if err != nil {
		return Device{}, err
	}
	return s.GetDevice(ctx, deviceID)
}

func (s *Store) GetDevice(ctx context.Context, deviceID string) (Device, error) {
	var d Device
	err := s.db.QueryRowContext(ctx, `SELECT id,user_id,name,status,created_at,last_seen_at FROM devices WHERE id=?`, deviceID).
		Scan(&d.ID, &d.UserID, &d.Name, &d.Status, &d.CreatedAt, &d.LastSeenAt)
	if errors.Is(err, sql.ErrNoRows) {
		return Device{}, ErrNotFound
	}
	return d, err
}

func (s *Store) RotateDeviceToken(ctx context.Context, userID, deviceID, deviceName, tokenHash string) (Device, error) {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return Device{}, err
	}
	defer tx.Rollback()
	var owner, status string
	err = tx.QueryRowContext(ctx, `SELECT user_id,status FROM devices WHERE id=?`, deviceID).Scan(&owner, &status)
	if err != nil && !errors.Is(err, sql.ErrNoRows) {
		return Device{}, err
	}
	if err == nil {
		if owner != userID {
			return Device{}, ErrConflict
		}
		if status == "archived" {
			return Device{}, ErrArchived
		}
		if _, err := tx.ExecContext(ctx, `UPDATE devices SET name=?, last_seen_at=? WHERE id=?`, deviceName, now(), deviceID); err != nil {
			return Device{}, err
		}
	} else {
		if _, err := tx.ExecContext(ctx, `INSERT INTO devices(id,user_id,name,status,created_at,last_seen_at)
			VALUES (?,?,?, 'active', ?, ?)`, deviceID, userID, deviceName, now(), now()); err != nil {
			return Device{}, err
		}
	}
	if _, err := tx.ExecContext(ctx, `UPDATE device_tokens SET revoked_at=? WHERE device_id=? AND revoked_at IS NULL`, now(), deviceID); err != nil {
		return Device{}, err
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO device_tokens(token_hash,device_id,user_id,created_at) VALUES (?,?,?,?)`,
		tokenHash, deviceID, userID, now(), now()); err != nil {
		return Device{}, err
	}
	if err := tx.Commit(); err != nil {
		return Device{}, err
	}
	return s.GetDevice(ctx, deviceID)
}

func (s *Store) RevokeUserTokens(ctx context.Context, userID string) error {
	_, err := s.db.ExecContext(ctx, `UPDATE device_tokens SET revoked_at=? WHERE user_id=? AND revoked_at IS NULL`, now(), userID)
	return err
}

func (s *Store) AuthenticateDeviceToken(ctx context.Context, tokenHash string) (AuthDevice, error) {
	var a AuthDevice
	err := s.db.QueryRowContext(ctx, `SELECT d.id, u.id, u.username, u.role, u.status
		FROM device_tokens t JOIN devices d ON d.id=t.device_id JOIN users u ON u.id=t.user_id
		WHERE t.token_hash=? AND t.revoked_at IS NULL`, tokenHash).
		Scan(&a.DeviceID, &a.UserID, &a.Username, &a.Role, &a.Status)
	if errors.Is(err, sql.ErrNoRows) {
		return AuthDevice{}, ErrNotFound
	}
	if err != nil {
		return AuthDevice{}, err
	}
	if a.Status != "active" {
		return AuthDevice{}, ErrArchived
	}
	_, _ = s.db.ExecContext(ctx, `UPDATE devices SET last_seen_at=? WHERE id=?`, now(), a.DeviceID)
	return a, nil
}

func (s *Store) SetBootstrapToken(ctx context.Context, tokenHash string) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	if _, err := tx.ExecContext(ctx, `DELETE FROM bootstrap_tokens`); err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `INSERT INTO bootstrap_tokens(token_hash,created_at) VALUES (?,?)`, tokenHash, now()); err != nil {
		return err
	}
	return tx.Commit()
}

func (s *Store) BootstrapAdmin(ctx context.Context, tokenHash, username, passwordHash string) (User, error) {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return User{}, err
	}
	defer tx.Rollback()
	var count int
	if err := tx.QueryRowContext(ctx, `SELECT COUNT(*) FROM users`).Scan(&count); err != nil {
		return User{}, err
	}
	if count != 0 {
		return User{}, ErrConflict
	}
	var used sql.NullString
	err = tx.QueryRowContext(ctx, `SELECT used_at FROM bootstrap_tokens WHERE token_hash=?`, tokenHash).Scan(&used)
	if errors.Is(err, sql.ErrNoRows) {
		return User{}, ErrNotFound
	}
	if err != nil {
		return User{}, err
	}
	if used.Valid {
		return User{}, ErrNotFound
	}
	u := User{ID: id("usr_"), Username: username, PasswordHash: passwordHash, Role: "admin", Status: "active", CreatedAt: now(), UpdatedAt: now()}
	if _, err := tx.ExecContext(ctx, `INSERT INTO users(id,username,password_hash,role,status,created_at,updated_at)
		VALUES (?,?,?,?, 'active', ?, ?)`, u.ID, u.Username, u.PasswordHash, u.Role, u.CreatedAt, u.UpdatedAt); err != nil {
		return User{}, err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE bootstrap_tokens SET used_at=? WHERE token_hash=?`, now(), tokenHash); err != nil {
		return User{}, err
	}
	if err := tx.Commit(); err != nil {
		return User{}, err
	}
	return u, nil
}

func (s *Store) CreateAdminSession(ctx context.Context, sessionHash, userID string, expires time.Time) error {
	_, err := s.db.ExecContext(ctx, `INSERT INTO admin_sessions(session_hash,admin_user_id,created_at,expires_at,last_seen_at)
		VALUES (?,?,?,?,?)`, sessionHash, userID, now(), expires.UTC().Format(time.RFC3339Nano), now())
	return err
}

func (s *Store) AdminSessionUser(ctx context.Context, sessionHash string) (User, error) {
	var userID, expires string
	err := s.db.QueryRowContext(ctx, `SELECT admin_user_id,expires_at FROM admin_sessions WHERE session_hash=?`, sessionHash).Scan(&userID, &expires)
	if errors.Is(err, sql.ErrNoRows) {
		return User{}, ErrNotFound
	}
	if err != nil {
		return User{}, err
	}
	exp, err := time.Parse(time.RFC3339Nano, expires)
	if err != nil || time.Now().After(exp) {
		_, _ = s.db.ExecContext(ctx, `DELETE FROM admin_sessions WHERE session_hash=?`, sessionHash)
		return User{}, ErrNotFound
	}
	if _, err := s.db.ExecContext(ctx, `UPDATE admin_sessions SET last_seen_at=? WHERE session_hash=?`, now(), sessionHash); err != nil {
		return User{}, err
	}
	return s.GetUserByID(ctx, userID)
}

func (s *Store) DeleteAdminSession(ctx context.Context, sessionHash string) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM admin_sessions WHERE session_hash=?`, sessionHash)
	return err
}

func (s *Store) PurgeExpiredSessions(ctx context.Context) error {
	_, err := s.db.ExecContext(ctx, `DELETE FROM admin_sessions WHERE expires_at < ?`, time.Now().UTC().Format(time.RFC3339Nano))
	return err
}
