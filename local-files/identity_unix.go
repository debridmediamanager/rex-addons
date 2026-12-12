//go:build unix

package main

import (
	"fmt"
	"io/fs"
	"syscall"
)

// A move within the same library keeps the Plex rating key. Include the
// library as well, since two disks may use the same inode numbers.
func identity(root, name string, info fs.FileInfo) string {
	stat := info.Sys().(*syscall.Stat_t)
	if stat.Ino == 0 || stat.Nlink > 1 {
		return root + "/" + name
	}
	return fmt.Sprintf("%s:%d:%d", root, stat.Dev, stat.Ino)
}
