//go:build !windows

package main

import "path/filepath"

func localPath(path string) bool { return filepath.IsAbs(path) }
