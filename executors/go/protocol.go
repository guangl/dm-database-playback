package main

import (
	"bufio"
	"context"
	"encoding/hex"
	"fmt"
	"io"
	"strings"
)

type request struct {
	mode  byte
	query string
	args  []any
}

func decodeParameter(field string) (any, error) {
	if field == "N" {
		return nil, nil
	}
	if field == "" {
		return nil, fmt.Errorf("empty parameter field")
	}
	value, err := hex.DecodeString(field[1:])
	if err != nil {
		return nil, err
	}
	switch field[0] {
	case 'S':
		return string(value), nil
	case 'B':
		return value, nil
	default:
		return nil, fmt.Errorf("invalid parameter frame")
	}
}

func decodeRequest(line string) (request, error) {
	var frame request
	if len(line) > 1 && line[1] == ':' {
		frame.mode, line = line[0], line[2:]
	}
	fields := strings.Split(strings.TrimRight(line, "\r\n"), "\t")
	query, err := hex.DecodeString(fields[0])
	if err != nil {
		return request{}, err
	}
	frame.query = string(query)
	if frame.query == "" || strings.IndexByte(frame.query, 0) >= 0 {
		return request{}, fmt.Errorf("invalid SQL frame")
	}
	frame.args = make([]any, len(fields)-1)
	for i, field := range fields[1:] {
		frame.args[i], err = decodeParameter(field)
		if err != nil {
			return request{}, err
		}
	}
	return frame, nil
}

func (s *transactionSession) replay(ctx context.Context, input io.Reader, output io.Writer) error {
	in := bufio.NewReader(input)
	for {
		line, err := in.ReadString('\n')
		if err == io.EOF && len(line) == 0 {
			return nil
		}
		if err != nil {
			return err
		}
		frame, err := decodeRequest(line)
		if err != nil {
			return err
		}
		if err := s.execute(ctx, frame); err != nil {
			return err
		}
		if _, err := fmt.Fprintln(output, "OK"); err != nil {
			return err
		}
	}
}
