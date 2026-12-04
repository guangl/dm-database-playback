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
	in := bufio.NewReader(os.Stdin)
	for {
		line, err := in.ReadString('\n')
		if err == io.EOF && len(line) == 0 {
			return nil
		}
		if err != nil {
			return err
		}
		sqlText, err := hex.DecodeString(strings.TrimSpace(line))
		if err != nil {
			return err
		}
		if _, err = conn.ExecContext(ctx, string(sqlText)); err != nil {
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
