package main

import (
	"context"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"io"
	"net"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"time"

	"golang.org/x/crypto/ssh"
)

type profile struct {
	Host        string       `json:"host"`
	Port        int          `json:"port"`
	User        string       `json:"user"`
	Fingerprint string       `json:"fingerprint"`
	KeyPath     string       `json:"keyPath"`
	Passphrase  string       `json:"passphrase,omitempty"`
	Relay       *relayConfig `json:"relay,omitempty"`
}

// Never print lower-level errors. They may contain credentials, filesystem
// locations, server-provided strings, or other connection details.
var (
	errProfile = errors.New("请检查 SSH 地址、账号和 SHA256 主机指纹。")
	errKey     = errors.New("无法读取本机 SSH 私钥，请检查文件格式、路径和口令。")
	errNetwork = errors.New("SSH 连接失败，请检查目标地址和网络。")
	errHost    = errors.New("主机指纹不匹配，已在登录前中止连接。请通过可信渠道核对。")
	errLogin   = errors.New("SSH 握手或密钥认证失败，请核对账号和公钥授权。")
)

func validHost(host string) bool {
	if net.ParseIP(host) != nil {
		return true
	}
	if host == "" || len(host) > 253 {
		return false
	}
	for _, label := range strings.Split(strings.TrimSuffix(host, "."), ".") {
		if label == "" || len(label) > 63 || strings.HasPrefix(label, "-") || strings.HasSuffix(label, "-") {
			return false
		}
		for _, r := range label {
			if !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' || r == '_') {
				return false
			}
		}
	}
	return true
}

func readLocalFile(path string) ([]byte, error) {
	const limit = 1 << 20
	if !localPath(path) {
		return nil, errKey
	}
	resolved, err := filepath.EvalSymlinks(path)
	if err != nil || !localPath(resolved) {
		return nil, errKey
	}
	f, err := os.Open(resolved)
	if err != nil {
		return nil, errKey
	}
	defer f.Close()
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > limit {
		return nil, errKey
	}
	data, err := io.ReadAll(io.LimitReader(f, limit+1))
	if err != nil || len(data) > limit {
		clear(data)
		return nil, errKey
	}
	return data, nil
}

func (p profile) signer() (ssh.Signer, error) {
	raw, err := readLocalFile(p.KeyPath)
	if err != nil {
		return nil, errKey
	}
	defer clear(raw)
	if p.Passphrase != "" {
		secret := []byte(p.Passphrase)
		defer clear(secret)
		return ssh.ParsePrivateKeyWithPassphrase(raw, secret)
	}
	return ssh.ParsePrivateKey(raw)
}

func connect(ctx context.Context, p profile) (*ssh.Client, error) {
	digest, err := base64.RawStdEncoding.Strict().DecodeString(strings.TrimPrefix(p.Fingerprint, "SHA256:"))
	if !validHost(p.Host) || p.Port < 1 || p.Port > 65535 || strings.TrimSpace(p.User) == "" || len(p.User) > 255 || strings.ContainsAny(p.User, "\x00\r\n") ||
		!strings.HasPrefix(p.Fingerprint, "SHA256:") || err != nil || len(digest) != sha256.Size {
		return nil, errProfile
	}
	signer, err := p.signer()
	if err != nil {
		return nil, errKey
	}

	target := net.JoinHostPort(p.Host, strconv.Itoa(p.Port))
	var wire net.Conn
	if p.Relay != nil {
		wire, err = relayStream(ctx, *p.Relay, target)
		if err != nil {
			return nil, err
		}
	} else {
		wire, err = (&net.Dialer{Timeout: 10 * time.Second}).DialContext(ctx, "tcp", target)
		if err != nil {
			return nil, errNetwork
		}
	}
	// The relay terminates TLS, never the SSH layer. Only a pinned server
	// can receive a public-key authentication attempt from this client.
	if wire.SetDeadline(time.Now().Add(15*time.Second)) != nil {
		wire.Close()
		return nil, errNetwork
	}
	stop := context.AfterFunc(ctx, func() { wire.Close() })
	defer stop()
	// The rekey callback lives for the life of the connection. Capture the
	// public pin alone and drop the signer reference as login completes.
	pin := p.Fingerprint
	signers := []ssh.Signer{signer}
	defer clear(signers)
	algorithms := ssh.SupportedAlgorithms()
	cfg := &ssh.ClientConfig{
		Config: ssh.Config{
			KeyExchanges: algorithms.KeyExchanges,
			Ciphers:      algorithms.Ciphers,
			MACs:         algorithms.MACs,
		},
		User: p.User,
		Auth: []ssh.AuthMethod{ssh.PublicKeys(signers...)},
		HostKeyAlgorithms: []string{
			ssh.KeyAlgoED25519, ssh.KeyAlgoECDSA256, ssh.KeyAlgoECDSA384, ssh.KeyAlgoECDSA521,
			ssh.KeyAlgoRSASHA512, ssh.KeyAlgoRSASHA256,
		},
		HostKeyCallback: func(_ string, _ net.Addr, key ssh.PublicKey) error {
			if ssh.FingerprintSHA256(key) != pin {
				return errHost
			}
			return nil
		},
	}
	conn, chans, reqs, err := ssh.NewClientConn(wire, target, cfg)
	if err != nil {
		wire.Close()
		if errors.Is(err, errHost) {
			return nil, errHost
		}
		return nil, errLogin
	}
	if wire.SetDeadline(time.Time{}) != nil {
		conn.Close()
		return nil, errNetwork
	}
	return ssh.NewClient(conn, chans, reqs), nil
}
