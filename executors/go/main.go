package main

import (
	"bufio"
	"context"
	"database/sql"
	"encoding/hex"
	"fmt"
	"io"
	"os"
	"plugin"
	"strings"
)

// database/sql exposes transaction handles rather than an auto-commit switch.
type transactionSession struct {
	conn *sql.Conn
	tx   *sql.Tx
}

func (s *transactionSession) finish(commit bool) error {
	tx := s.tx
	s.tx = nil
	if commit {
		return tx.Commit()
	}
	return tx.Rollback()
}

func (s *transactionSession) execute(ctx context.Context, mode byte, query string, args []any) error {
	if s.tx != nil {
		switch mode {
		case 'C', 'R':
			return s.finish(mode == 'C')
		case 'A':
			if err := s.finish(true); err != nil {
				return err
			}
		}
	}
	if s.tx == nil && (mode == 'M' || mode == 'A') {
		tx, err := s.conn.BeginTx(ctx, nil)
		if err != nil {
			return err
		}
		s.tx = tx
	}
	if s.tx == nil {
		_, err := s.conn.ExecContext(ctx, query, args...)
		return err
	}
	if _, err := s.tx.ExecContext(ctx, query, args...); err != nil {
		return err
	}
	if mode == 'A' {
		return s.finish(true)
	}
	return nil
}

func run() (err error) {
	path := os.Getenv("PLAYBACK_DRIVER")
	p, err := plugin.Open(path)
	if err != nil {
		return err
	}
	factory, err := p.Lookup("Open")
	if err != nil {
		return err
	}
	open, ok := factory.(func(string) (*sql.DB, error))
	if !ok {
		return fmt.Errorf("adapter Open has incompatible signature")
	}
	symbol, err := p.Lookup("Version")
	if err != nil {
		return err
	}
	version, ok := symbol.(*string)
	if !ok {
		return fmt.Errorf("adapter Version must be a string variable")
	}
	db, err := open(os.Getenv("PLAYBACK_CONNECTION"))
	if err != nil {
		return err
	}
	defer func() {
		if e := db.Close(); err == nil {
			err = e
		}
	}()
	// Reserve one physical session throughout the replay.
	ctx := context.Background()
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if err = conn.PingContext(ctx); err != nil {
		return err
	}
	fmt.Println("READY", path, *version)
	session := transactionSession{conn: conn}
	defer func() {
		if session.tx != nil {
			_ = session.finish(false)
		}
	}()
	in := bufio.NewReader(os.Stdin)
	for {
		line, err := in.ReadString('\n')
		if err == io.EOF && len(line) == 0 {
			return nil
		}
		if err != nil {
			return err
		}
		var mode byte
		if len(line) > 1 && line[1] == ':' {
			mode, line = line[0], line[2:]
		}
		fields := strings.Split(strings.TrimRight(line, "\r\n"), "\t")
		sqlText, err := hex.DecodeString(fields[0])
		if err != nil {
			return err
		}
		args := make([]any, len(fields)-1)
		for i, field := range fields[1:] {
			if field == "N" {
				continue
			}
			if field == "" {
				return fmt.Errorf("empty parameter field")
			}
			value, err := hex.DecodeString(field[1:])
			if err != nil {
				return err
			}
			switch field[0] {
			case 'S':
				args[i] = string(value)
			case 'B':
				args[i] = value
			default:
				return fmt.Errorf("invalid parameter frame")
			}
		}
		if err = session.execute(ctx, mode, string(sqlText), args); err != nil {
			return err
		}
		fmt.Println("OK")
	}
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
