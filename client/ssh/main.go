// Command lingkong-ssh is a private stdio child of LingKong Desktop. One
// invocation owns one authenticated SSH connection. There are no flags,
// listening sockets, log files, credential stores, or automatic reconnects.
package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"regexp"
	"time"

	"golang.org/x/crypto/ssh"
)

type request struct {
	Op   string `json:"op"`
	ID   string `json:"id,omitempty"`
	Task string `json:"task,omitempty"`
	Data []byte `json:"data,omitempty"`
	Cols int    `json:"cols,omitempty"`
	Rows int    `json:"rows,omitempty"`
}
type initial struct {
	Op string `json:"op"`
	profile
}
type event struct {
	Event   string `json:"event"`
	ID      string `json:"id,omitempty"`
	Data    []byte `json:"data,omitempty"`
	Code    *int   `json:"code,omitempty"`
	Message string `json:"message,omitempty"`
}

func exit(id string, code int) event { return event{Event: "exit", ID: id, Code: &code} }

var (
	errInput  = errors.New("SSH 会话请求无效或已过期。")
	errClosed = errors.New("SSH 连接已断开。")
	idPattern = regexp.MustCompile(`(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`)
)

func decode(line []byte, v any) bool {
	d := json.NewDecoder(bytes.NewReader(line))
	d.DisallowUnknownFields()
	return d.Decode(v) == nil && d.Decode(new(any)) == io.EOF
}

func commands(ctx context.Context, scan *bufio.Scanner, output chan<- request, stop context.CancelFunc) {
	defer stop()
	for scan.Scan() {
		var req request
		if !decode(scan.Bytes(), &req) {
			req = request{}
		}
		select {
		case output <- req:
		case <-ctx.Done():
			return
		}
		if req.Op == "close" {
			return
		}
	}
	if scan.Err() != nil {
		select {
		case output <- request{}:
		case <-ctx.Done():
		}
	}
}

func (r request) validSize() bool { return r.Cols > 0 && r.Cols <= 500 && r.Rows > 0 && r.Rows <= 300 }

// Only this loop writes to the parent. State changes and exit events are
// serialized, even when a remote shell ends just as the operator takes over.
func controlLoop(ctx context.Context, client *ssh.Client, requests <-chan request, out *json.Encoder) error {
	lost := make(chan struct{})
	go func() { client.Wait(); close(lost) }()
	var current *operation
	defer func() {
		if current != nil {
			current.cancel()
		}
	}()
	for {
		var events <-chan event
		var deadline <-chan time.Time
		if current != nil {
			events = current.events
			deadline = current.deadline
		}
		var e event
		select {
		case <-ctx.Done():
			return nil
		case <-lost:
			return errClosed
		case <-deadline:
			e = exit(current.id, 124)
		case e = <-events:
			if e.Event == "pty-open" {
				current.deadline = nil
				continue
			}
		case r := <-requests:
			switch r.Op {
			case "close":
				return nil
			case "manual", "ai":
				if current != nil {
					return errInput
				}
				if r.Op == "manual" {
					if !r.validSize() {
						return errInput
					}
				} else if _, ok := diagnostics[r.Task]; !ok || !idPattern.MatchString(r.ID) {
					return errInput
				}
				current = launch(ctx, client, r)
				continue
			case "input", "resize":
				if current == nil || current.id != manualID {
					return errInput
				}
				if r.Op == "resize" && !r.validSize() || r.Op == "input" && (len(r.Data) == 0 || len(r.Data) > 16<<10) {
					return errInput
				}
				// Never buffer unlimited keystrokes or let a stalled host block handoff.
				select {
				case current.keys <- r:
					continue
				default:
					e = exit(manualID, failure)
				}
			case "endManual", "stop":
				if current == nil || (r.Op == "endManual") != (current.id == manualID) {
					continue
				}
				e = exit(current.id, 130)
			default:
				return errInput
			}
		}
		if e.Event == "exit" {
			// Hand back control only after the old channel has stopped. If a
			// remote refuses to close, retire this entire connection instead.
			current.cancel()
			select {
			case <-current.finished:
			case <-ctx.Done():
				return nil
			case <-time.After(3 * time.Second):
				return errors.New("旧通道未能及时关闭，SSH 已断开。")
			}
			current = nil
		}
		if out.Encode(e) != nil {
			return nil
		}
	}
}

func serve(stdin io.Reader, out *json.Encoder) error {
	scan := bufio.NewScanner(stdin)
	scan.Buffer(make([]byte, 64<<10), 64<<10)
	var first initial
	if !scan.Scan() || !decode(scan.Bytes(), &first) || first.Op != "connect" {
		return errInput
	}
	clear(scan.Bytes())
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	requests := make(chan request, 1)
	go commands(ctx, scan, requests, cancel)
	dial, stop := context.WithTimeout(ctx, 35*time.Second)
	client, err := connect(dial, first.profile)
	first = initial{}
	stop()
	if err != nil {
		return err
	}
	defer client.Close()
	if out.Encode(event{Event: "ready"}) != nil {
		return nil
	}
	return controlLoop(ctx, client, requests, out)
}

func main() {
	out := json.NewEncoder(os.Stdout)
	if err := serve(os.Stdin, out); err != nil {
		_ = out.Encode(event{Event: "error", Message: err.Error()})
		os.Exit(1)
	}
}
