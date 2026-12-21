package main

import (
	"context"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/json"
	"encoding/pem"
	"io"
	"math/big"
	"net"
	"reflect"
	"testing"
	"time"

	"github.com/hashicorp/yamux"
)

func matchPacket(r io.Reader, expected map[string]string) bool {
	var n uint32
	var body map[string]string
	if binary.Read(r, binary.BigEndian, &n) != nil || n > 65536 {
		return false
	}
	b := make([]byte, n)
	_, err := io.ReadFull(r, b)
	return err == nil && json.Unmarshal(b, &body) == nil && reflect.DeepEqual(body, expected)
}

// The relay receives only a client token and a single destination. Serve the
// synthetic SSH fixture directly over its second stream. Never dial a target.
func fakeRelay(t *testing.T, accept bool) *fixture {
	t.Helper()
	f := newFixture(t, "")
	f.profile.Host = "target.invalid"
	f.profile.Port = 22
	key := ephemeral(t)
	cert := &x509.Certificate{
		SerialNumber: big.NewInt(1), BasicConstraintsValid: true, IsCA: true,
		NotBefore: time.Now().Add(-time.Minute), NotAfter: time.Now().Add(time.Hour),
		IPAddresses: []net.IP{net.ParseIP("127.0.0.1")},
		KeyUsage:    x509.KeyUsageDigitalSignature | x509.KeyUsageCertSign,
		ExtKeyUsage: []x509.ExtKeyUsage{x509.ExtKeyUsageServerAuth},
	}
	der, err := x509.CreateCertificate(rand.Reader, cert, cert, key.Public(), key)
	if err != nil {
		t.Fatal(err)
	}
	ca := tempPEM(t, &pem.Block{Type: "CERTIFICATE", Bytes: der})
	addr := loopback(t, func(c net.Conn) {
		conn := tls.Server(c, &tls.Config{Certificates: []tls.Certificate{{Certificate: [][]byte{der}, PrivateKey: key}}, MinVersion: tls.VersionTLS13})
		if conn.Handshake() != nil {
			return
		}
		cfg := yamux.DefaultConfig()
		cfg.LogOutput = io.Discard
		mux, err := yamux.Server(conn, cfg)
		if err != nil {
			return
		}
		defer mux.Close()
		hs, err := mux.AcceptStream()
		if err != nil || !matchPacket(hs, map[string]string{"role": "client", "token": "fixture"}) {
			return
		}
		hs.Write([]byte("\x00\x00\x00\x0b{\"ok\":true}"))
		hs.Close()
		wire, err := mux.AcceptStream()
		if err != nil || !matchPacket(wire, map[string]string{"action": "open_session"}) ||
			!matchPacket(wire, map[string]string{"type": "tcp_forward", "agent_id": "mock", "target": "target.invalid:22"}) {
			return
		}
		if !accept {
			wire.Write([]byte("\x00\x00\x00\x0c{\"ok\":false}"))
			wire.Close()
			<-mux.CloseChan()
			return
		}
		wire.Write([]byte("\x00\x00\x00\x0b{\"ok\":true}"))
		f.serveSSH(wire)
	})
	f.profile.Relay = &relayConfig{Address: addr.String(), Agent: "mock", Token: "fixture", CAPath: ca}
	return f
}

func TestTLSRelay(t *testing.T) {
	f := fakeRelay(t, true)
	c := openTest(t, f.profile)
	c.send(request{Op: "ai", Task: "uptime", ID: jobID})
	c.text(jobID, "diagnostic complete")
	c.code(jobID, 0)
	c.send(request{Op: "close"})
}

func TestRelayRejectsTarget(t *testing.T) {
	f := fakeRelay(t, false)
	_, err := connect(context.Background(), f.profile)
	if err != errRoute || f.auth.Load() != 0 {
		t.Fatalf("expected forwarding denial: %v", err)
	}
}

func TestRelayUntrustedCertificate(t *testing.T) {
	f := fakeRelay(t, true)
	f.profile.Relay.CAPath = ""
	_, err := connect(context.Background(), f.profile)
	if err != errRelay || f.auth.Load() != 0 {
		t.Fatalf("expected TLS rejection: %v", err)
	}
}
