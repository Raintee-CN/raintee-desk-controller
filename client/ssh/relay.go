package main

import (
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"net"
	"strconv"
	"strings"
	"time"

	"github.com/hashicorp/yamux"
)

type relayConfig struct {
	Address string `json:"address"`
	Agent   string `json:"agent"`
	Token   string `json:"token"`
	CAPath  string `json:"caPath,omitempty"`
}

var (
	errRelay     = errors.New("中继连接失败，请检查地址、证书和网络。")
	errRelayAuth = errors.New("中继身份验证失败，请检查客户端令牌。")
	errRoute     = errors.New("中继无法连接已选目标，请检查节点在线状态和目标授权。")
)

// The relay protocol uses length-prefixed JSON for its setup handshake only.
// Do not serialize a profile here: it contains the local authentication data.
func control(w io.Writer, msg map[string]string) error {
	body, err := json.Marshal(msg)
	if err != nil {
		return err
	}
	frame := binary.BigEndian.AppendUint32(nil, uint32(len(body)))
	frame = append(frame, body...)
	n, err := w.Write(frame)
	if err != nil {
		return err
	}
	if n != len(frame) {
		return io.ErrShortWrite
	}
	return nil
}

func approved(r io.Reader) bool {
	var n uint32
	if binary.Read(r, binary.BigEndian, &n) != nil || n > 64<<10 {
		return false
	}
	body := make([]byte, n)
	if _, err := io.ReadFull(r, body); err != nil {
		return false
	}
	var reply struct {
		OK bool `json:"ok"`
	}
	return json.Unmarshal(body, &reply) == nil && reply.OK
}

type relayConn struct {
	net.Conn
	mux *yamux.Session
}

func (c *relayConn) Close() error { return c.mux.Close() }

// Open exactly one SSH transport, with no outward-facing local port or
// general-purpose forwarding command. The target comes from the same profile
// whose host key is checked in connect.
func relayStream(ctx context.Context, c relayConfig, target string) (net.Conn, error) {
	host, port, err := net.SplitHostPort(c.Address)
	n, parseErr := strconv.Atoi(port)
	if err != nil || !validHost(host) || parseErr != nil || n < 1 || n > 65535 ||
		strings.TrimSpace(c.Agent) == "" || strings.TrimSpace(c.Token) == "" ||
		len(c.Agent) > 255 || len(c.Token) > 8192 {
		return nil, errRelay
	}
	cfg := &tls.Config{MinVersion: tls.VersionTLS13, ServerName: host}
	if c.CAPath != "" {
		ca, err := readLocalFile(c.CAPath)
		if err != nil {
			return nil, errRelay
		}
		cfg.RootCAs = x509.NewCertPool()
		if !cfg.RootCAs.AppendCertsFromPEM(ca) {
			return nil, errRelay
		}
	}
	dialer := tls.Dialer{Config: cfg, NetDialer: &net.Dialer{Timeout: 10 * time.Second}}
	raw, err := dialer.DialContext(ctx, "tcp", c.Address)
	if err != nil {
		return nil, errRelay
	}
	stop := context.AfterFunc(ctx, func() { raw.Close() })
	defer stop()
	options := yamux.DefaultConfig()
	options.LogOutput = io.Discard
	options.StreamOpenTimeout = 15 * time.Second
	mux, err := yamux.Client(raw, options)
	if err != nil {
		raw.Close()
		return nil, errRelay
	}
	ok := false
	defer func() {
		if !ok {
			mux.Close()
		}
	}()
	hs, err := mux.OpenStream()
	if err != nil {
		return nil, errRelay
	}
	_ = hs.SetDeadline(time.Now().Add(10 * time.Second))
	if control(hs, map[string]string{"role": "client", "token": c.Token}) != nil || !approved(hs) {
		return nil, errRelayAuth
	}
	hs.Close()
	stream, err := mux.OpenStream()
	if err != nil {
		return nil, errRoute
	}
	_ = stream.SetDeadline(time.Now().Add(15 * time.Second))
	if control(stream, map[string]string{"action": "open_session"}) != nil ||
		control(stream, map[string]string{"agent_id": c.Agent, "type": "tcp_forward", "target": target}) != nil ||
		!approved(stream) {
		return nil, errRoute
	}
	ok = true
	return &relayConn{Conn: stream, mux: mux}, nil
}
