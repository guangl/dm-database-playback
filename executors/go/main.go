package main

import (
	"context"
	"database/sql"
	"fmt"
	"os"
	"plugin"
)

type adapter struct {
	open    func(string) (*sql.DB, error)
	version *string
}

func loadAdapter(path string) (*adapter, error) {
	p, err := plugin.Open(path)
	if err != nil {
		return nil, err
	}
	factory, err := p.Lookup("Open")
	if err != nil {
		return nil, err
	}
	open, ok := factory.(func(string) (*sql.DB, error))
	if !ok {
		return nil, fmt.Errorf("adapter Open has incompatible signature")
	}
	symbol, err := p.Lookup("Version")
	if err != nil {
		return nil, err
	}
	version, ok := symbol.(*string)
	if !ok {
		return nil, fmt.Errorf("adapter Version must be a string variable")
	}
	return &adapter{open: open, version: version}, nil
}

func run() (err error) {
	path := os.Getenv("PLAYBACK_DRIVER")
	driver, err := loadAdapter(path)
	if err != nil {
		return err
	}
	db, err := driver.open(os.Getenv("PLAYBACK_CONNECTION"))
	if err != nil {
		return err
	}
	defer func() {
		if e := db.Close(); err == nil {
			err = e
		}
	}()

	// Reserve one physical connection for the entire input stream.
	ctx := context.Background()
	conn, err := db.Conn(ctx)
	if err != nil {
		return err
	}
	defer conn.Close()
	if err = conn.PingContext(ctx); err != nil {
		return err
	}
	fmt.Println("READY", path, *driver.version)
	session := transactionSession{conn: conn}
	defer session.finish(false)
	return session.replay(ctx, os.Stdin, os.Stdout)
}

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}
