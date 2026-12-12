//go:build !unix

package main

import "io/fs"

func identity(root, name string, info fs.FileInfo) string {
	return root + "/" + name
}
