package main

import (
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// For the opt-in Desktop integration test only. Never runs in the shipped
// helper. This fixture accepts one loopback SSH connection, uses disposable
// keys in the Go test's private temp directory, and returns canned output.
func TestDesktopFixture(t *testing.T) {
	dir := os.Getenv("LINGKONG_SSH_FIXTURE")
	if dir == "" {
		t.Skip("requires a temporary directory from the Desktop test")
	}
	if !filepath.IsAbs(dir) || !localPath(dir) {
		t.Fatal("fixture directory must be local and absolute")
	}
	root, err := os.OpenRoot(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Close()
	for _, name := range []string{"fixture.json", "done"} {
		if _, err := root.Lstat(name); !errors.Is(err, os.ErrNotExist) {
			t.Fatal("use a fresh fixture directory")
		}
	}
	f := newFixture(t, "")
	f.profile.User = "fixture"
	f.profile.Port = oneConnection(t, f.serveSSH, 75*time.Second).Port
	descriptor, err := json.Marshal(struct {
		ID   string `json:"id"`
		Name string `json:"name"`
		profile
	}{Name: "fixture", profile: f.profile})
	if err != nil {
		t.Fatal(err)
	}
	tmp, err := root.OpenFile("fixture.tmp", os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0600)
	if err != nil {
		t.Fatal(err)
	}
	defer root.Remove("fixture.tmp")
	if _, err = tmp.Write(descriptor); err != nil {
		tmp.Close()
		t.Fatal(err)
	}
	if err = tmp.Close(); err != nil {
		t.Fatal(err)
	}
	if err = root.Rename("fixture.tmp", "fixture.json"); err != nil {
		t.Fatal(err)
	}
	end := time.Now().Add(75 * time.Second)
	for time.Now().Before(end) {
		if _, err = root.Lstat("done"); err == nil {
			return
		}
		time.Sleep(40 * time.Millisecond)
	}
	t.Fatal("Desktop did not release its SSH test fixture")
}
