package main

import (
	"context"
	"errors"
	"io"
	"sync"
	"time"

	"golang.org/x/crypto/ssh"
)

const (
	manualID  = "manual"
	maxOutput = 64 << 10
	chunkSize = 8 << 10
	failure   = 255
)

// These commands are constants, not templates. No command text, parameters,
// terminal data or environment variables from an AI request are interpreted.
var diagnostics = map[string]string{
	"uptime": "uptime",
	"memory": "free -h",
	"disk":   "df -h /",
	"load":   "cat /proc/loadavg",
}

type operation struct {
	id       string
	ctx      context.Context
	cancel   context.CancelFunc
	keys     chan request
	events   chan event
	finished chan struct{}
	deadline <-chan time.Time
}

func launch(parent context.Context, client *ssh.Client, r request) *operation {
	ctx, cancel := context.WithCancel(parent)
	op := &operation{
		id: r.ID, ctx: ctx, cancel: cancel,
		events: make(chan event), finished: make(chan struct{}),
		deadline: time.After(25 * time.Second),
	}
	if r.Op == "manual" {
		op.id = manualID
		op.keys = make(chan request, 32)
		op.deadline = time.After(15 * time.Second)
	}
	go func() {
		defer close(op.finished)
		code := op.run(client, r)
		op.send(exit(op.id, code))
	}()
	return op
}

// Give each operation a private event stream. Retiring it on handoff means
// an old SSH channel can never publish data to the next terminal.
func (o *operation) send(e event) bool {
	select {
	case <-o.ctx.Done():
		return false
	case o.events <- e:
		return true
	}
}

type output struct {
	mu   sync.Mutex
	op   *operation
	used int
}

func (w *output) Write(data []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	count := 0
	for len(data) > 0 {
		n := min(chunkSize, len(data))
		if w.op.id != manualID {
			n = min(n, maxOutput-w.used)
			if n == 0 {
				w.op.send(exit(w.op.id, 125))
				return count, io.ErrShortWrite
			}
			w.used += n
		}
		// The SSH copier may reuse its buffer as soon as Write returns.
		if !w.op.send(event{Event: "output", ID: w.op.id, Data: append([]byte(nil), data[:n]...)}) {
			return count, io.ErrClosedPipe
		}
		count += n
		data = data[n:]
	}
	return count, nil
}

func (o *operation) manualKeys(s *ssh.Session, stdin io.Writer) {
	for {
		select {
		case <-o.ctx.Done():
			return
		case r := <-o.keys:
			if o.ctx.Err() != nil {
				return
			}
			var err error
			if r.Op == "resize" {
				err = s.WindowChange(r.Rows, r.Cols)
			} else {
				_, err = stdin.Write(r.Data)
			}
			if err != nil {
				o.send(exit(o.id, failure))
				return
			}
		}
	}
}

func (o *operation) run(client *ssh.Client, r request) int {
	s, err := client.NewSession()
	if err != nil {
		return failure
	}
	defer s.Close()
	stop := context.AfterFunc(o.ctx, func() { s.Close() })
	defer stop()
	if o.ctx.Err() != nil {
		return failure
	}
	stream := &output{op: o}
	s.Stdout, s.Stderr = stream, stream
	if o.id == manualID {
		input, err := s.StdinPipe()
		if err != nil || s.RequestPty("xterm-256color", r.Rows, r.Cols, ssh.TerminalModes{ssh.ECHO: 1}) != nil ||
			o.ctx.Err() != nil || s.Shell() != nil {
			return failure
		}
		// Internal marker. A PTY can live indefinitely after successful setup.
		if !o.send(event{Event: "pty-open"}) {
			return failure
		}
		go o.manualKeys(s, input)
	} else {
		command, ok := diagnostics[r.Task]
		if !ok || s.Start(command) != nil {
			return failure
		}
	}
	err = s.Wait()
	if err == nil {
		return 0
	}
	var ee *ssh.ExitError
	if errors.As(err, &ee) && ee.ExitStatus() >= 0 && ee.ExitStatus() <= 255 {
		return ee.ExitStatus()
	}
	return failure
}
