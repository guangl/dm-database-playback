package main

import (
	"context"
	"database/sql"
)

// Manual mode persists across commits and rollbacks. Each subsequent statement
// starts a new transaction lazily until an A: frame switches auto-commit back on.
type transactionSession struct {
	conn   *sql.Conn
	tx     *sql.Tx
	manual bool
}

func (s *transactionSession) finish(commit bool) error {
	if s.tx == nil {
		return nil
	}
	tx := s.tx
	s.tx = nil
	if commit {
		return tx.Commit()
	}
	return tx.Rollback()
}

func (s *transactionSession) execute(ctx context.Context, frame request) error {
	switch frame.mode {
	case 'M':
		s.manual = true
	case 'A':
		if err := s.finish(true); err != nil {
			return err
		}
		s.manual = false
	case 'C', 'R':
		if s.manual {
			return s.finish(frame.mode == 'C')
		}
	}

	if !s.manual {
		_, err := s.conn.ExecContext(ctx, frame.query, frame.args...)
		return err
	}
	if s.tx == nil {
		tx, err := s.conn.BeginTx(ctx, nil)
		if err != nil {
			return err
		}
		s.tx = tx
	}
	_, err := s.tx.ExecContext(ctx, frame.query, frame.args...)
	return err
}
