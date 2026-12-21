package main

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/x509"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"golang.org/x/crypto/ssh"
)

const jobID = "10203040-1234-4321-a409-987654321abc"

type fixture struct {
	config  *ssh.ServerConfig
	profile profile
	auth    atomic.Int32
}

func ephemeral(t *testing.T) ed25519.PrivateKey {
	t.Helper()
	_, k, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	return k
}

func tempPEM(t *testing.T, p *pem.Block) string {
	t.Helper()
	path := filepath.Join(t.TempDir(), "ephemeral.pem")
	if err := os.WriteFile(path, pem.EncodeToMemory(p), 0600); err != nil {
		t.Fatal(err)
	}
	return path
}

// Keys, endpoint, and responses exist for one test only. No command is run.
func newFixture(t *testing.T, passphrase string) *fixture {
	t.Helper()
	host, err := ssh.NewSignerFromKey(ephemeral(t))
	if err != nil {
		t.Fatal(err)
	}
	client := ephemeral(t)
	identity, err := ssh.NewSignerFromKey(client)
	if err != nil {
		t.Fatal(err)
	}
	var encoded *pem.Block
	if passphrase != "" {
		encoded, err = ssh.MarshalPrivateKeyWithPassphrase(client, "mock", []byte(passphrase))
	} else {
		var key []byte
		key, err = x509.MarshalPKCS8PrivateKey(client)
		encoded = &pem.Block{Type: "PRIVATE KEY", Bytes: key}
	}
	if err != nil {
		t.Fatal(err)
	}
	f := &fixture{profile: profile{Host: "127.0.0.1", User: "mock", KeyPath: tempPEM(t, encoded), Fingerprint: ssh.FingerprintSHA256(host.PublicKey()), Passphrase: passphrase}}
	f.config = &ssh.ServerConfig{PublicKeyCallback: func(c ssh.ConnMetadata, key ssh.PublicKey) (*ssh.Permissions, error) {
		f.auth.Add(1)
		if c.User() != f.profile.User || !bytes.Equal(key.Marshal(), identity.PublicKey().Marshal()) {
			return nil, errors.New("not test key")
		}
		return nil, nil
	}}
	f.config.AddHostKey(host)
	return f
}

func loopback(t *testing.T, serve func(net.Conn)) *net.TCPAddr {
	t.Helper()
	return oneConnection(t, serve, 15*time.Second)
}

func oneConnection(t *testing.T, serve func(net.Conn), timeout time.Duration) *net.TCPAddr {
	t.Helper()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { l.Close() })
	go func() {
		c, err := l.Accept()
		if err != nil {
			return
		}
		defer c.Close()
		_ = c.SetDeadline(time.Now().Add(timeout))
		serve(c)
	}()
	return l.Addr().(*net.TCPAddr)
}

func (f *fixture) serveSSH(c net.Conn) {
	conn, chans, requests, err := ssh.NewServerConn(c, f.config)
	if err != nil {
		return
	}
	defer conn.Close()
	go ssh.DiscardRequests(requests)
	for incoming := range chans {
		if incoming.ChannelType() != "session" {
			incoming.Reject(ssh.UnknownChannelType, "no")
			continue
		}
		ch, requests, err := incoming.Accept()
		if err != nil {
			return
		}
		go scriptedChannel(ch, requests)
	}
}

func scriptedChannel(ch ssh.Channel, requests <-chan *ssh.Request) {
	defer ch.Close()
	status := func(code uint32) { ch.SendRequest("exit-status", false, ssh.Marshal(struct{ Code uint32 }{code})) }
	pty := false
	for r := range requests {
		switch r.Type {
		case "exec":
			var exec struct{ Command string }
			if ssh.Unmarshal(r.Payload, &exec) != nil || pty {
				r.Reply(false, nil)
				return
			}
			r.Reply(true, nil)
			switch exec.Command {
			case "uptime":
				ch.Write([]byte("diagnostic complete"))
				status(0)
			case "free -h":
				ch.Stderr().Write([]byte("mock stderr"))
				status(7)
			case "df -h /":
				ch.Write(bytes.Repeat([]byte("x"), maxOutput+4096))
				status(0)
			case "cat /proc/loadavg":
				ch.Write([]byte("pending"))
				// This channel stays open until explicitly stopped.
				for range requests {
				}
			default:
				status(99)
			}
			return
		case "pty-req":
			pty = true
			r.Reply(true, nil)
		case "shell":
			r.Reply(pty, nil)
			if !pty {
				return
			}
			ch.Write([]byte("mock-terminal"))
			go func() { io.Copy(ch, ch) }()
		case "window-change":
			ch.Write([]byte("resized"))
		default:
			r.Reply(false, nil)
		}
	}
}

type console struct {
	input  *json.Encoder
	output *json.Decoder
	t      *testing.T
}

func openTest(t *testing.T, p profile) *console {
	t.Helper()
	parent, child := net.Pipe()
	t.Cleanup(func() { parent.Close() })
	_ = parent.SetDeadline(time.Now().Add(15 * time.Second))
	go func() {
		defer child.Close()
		out := json.NewEncoder(child)
		if err := serve(child, out); err != nil {
			out.Encode(event{Event: "error", Message: err.Error()})
		}
	}()
	c := &console{json.NewEncoder(parent), json.NewDecoder(parent), t}
	c.send(initial{Op: "connect", profile: p})
	c.want("ready", "")
	return c
}
func (c *console) send(r any) {
	c.t.Helper()
	if err := c.input.Encode(r); err != nil {
		c.t.Fatal(err)
	}
}
func (c *console) want(kind, id string) event {
	c.t.Helper()
	var e event
	if err := c.output.Decode(&e); err != nil {
		c.t.Fatal(err)
	}
	if e.Event != kind || e.ID != id {
		c.t.Fatalf("want %s %s, got %s %s %s", kind, id, e.Event, e.ID, e.Message)
	}
	return e
}
func (c *console) text(id, value string) {
	c.t.Helper()
	if string(c.want("output", id).Data) != value {
		c.t.Fatal("unexpected output")
	}
}
func (c *console) code(id string, want int) {
	c.t.Helper()
	if code := c.want("exit", id).Code; code == nil || *code != want {
		c.t.Fatalf("expected exit %d", want)
	}
}

func TestDirectTakeoverAndReturn(t *testing.T) {
	f := newFixture(t, "fixture-passphrase")
	f.profile.Port = loopback(t, f.serveSSH).Port
	c := openTest(t, f.profile)
	c.send(request{Op: "ai", Task: "load", ID: jobID})
	c.text(jobID, "pending")
	c.send(request{Op: "stop"})
	c.code(jobID, 130)
	c.send(request{Op: "manual", Cols: 80, Rows: 24})
	c.text(manualID, "mock-terminal")
	c.send(request{Op: "resize", Cols: 100, Rows: 30})
	c.text(manualID, "resized")
	c.send(request{Op: "input", Data: []byte("only-human-input")})
	c.text(manualID, "only-human-input")
	c.send(request{Op: "endManual"})
	c.code(manualID, 130)
	c.send(request{Op: "ai", Task: "uptime", ID: jobID})
	c.text(jobID, "diagnostic complete")
	c.code(jobID, 0)
	c.send(request{Op: "ai", Task: "memory", ID: jobID})
	c.text(jobID, "mock stderr")
	c.code(jobID, 7)
	c.send(request{Op: "close"})
}

func TestOutputBudget(t *testing.T) {
	f := newFixture(t, "")
	f.profile.Port = loopback(t, f.serveSSH).Port
	c := openTest(t, f.profile)
	c.send(request{Op: "ai", Task: "disk", ID: jobID})
	for n := 0; n < maxOutput; {
		b := c.want("output", jobID).Data
		if len(b) == 0 || len(b) > chunkSize || n+len(b) > maxOutput {
			t.Fatal("invalid chunk")
		}
		n += len(b)
	}
	c.code(jobID, 125)
}

func TestRejectUnsafeRequests(t *testing.T) {
	for _, r := range []any{
		request{Op: "ai", ID: jobID, Task: "not-a-diagnostic"},
		request{Op: "ai", ID: manualID, Task: "load"},
		request{Op: "input", Data: []byte("stale")},
		map[string]string{"op": "ai", "task": "load", "id": jobID, "command": "unexpected"},
	} {
		f := newFixture(t, "")
		f.profile.Port = loopback(t, f.serveSSH).Port
		c := openTest(t, f.profile)
		c.send(r)
		e := c.want("error", "")
		if e.Message != errInput.Error() {
			t.Fatal("unexpected error")
		}
	}
}

func TestHostMismatchBeforeAuthentication(t *testing.T) {
	f := newFixture(t, "")
	f.profile.Port = loopback(t, f.serveSSH).Port
	f.profile.Fingerprint = "SHA256:" + strings.Repeat("A", 43)
	_, err := connect(context.Background(), f.profile)
	if err != errHost || f.auth.Load() != 0 {
		t.Fatalf("expected host rejection before user authentication: %v", err)
	}
}
