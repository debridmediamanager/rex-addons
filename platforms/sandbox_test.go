package main

import (
	"crypto/sha256"
	"encoding/hex"
	"net"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

const pinned = "rust@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6"

// Unix socket paths must stay short; t.TempDir can exceed sun_path on macOS.
func shortDir(t *testing.T) string {
	t.Helper()
	d, err := os.MkdirTemp("/tmp", "rx")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(d) })
	d, _ = filepath.EvalSymlinks(d)
	return d
}

func TestSandboxMode(t *testing.T) {
	for _, c := range []struct {
		i        Install
		isolated bool
		ok       bool
	}{
		{Install{}, false, false},
		{Install{Trusted: true}, false, true},
		{Install{Sandbox: &Sandbox{Image: pinned}}, true, true},
		{Install{Sandbox: &Sandbox{Image: "sha256:" + strings.Repeat("a", 64), Network: "rex-native-1"}}, true, true},
		{Install{Trusted: true, Sandbox: &Sandbox{Image: pinned}}, false, false},
		{Install{Sandbox: &Sandbox{Image: "rust:latest"}}, false, false},
		{Install{Sandbox: &Sandbox{Image: "rust@sha256:abc"}}, false, false},
		{Install{Sandbox: &Sandbox{Image: pinned, Network: "host"}}, false, false},
		{Install{Sandbox: &Sandbox{Image: pinned, Network: "container:rex"}}, false, false},
		{Install{Sandbox: &Sandbox{Image: pinned, MemoryMB: -1}}, false, false},
	} {
		isolated, err := c.i.siloMode()
		if (err == nil) != c.ok || isolated != c.isolated {
			t.Fatalf("%+v: isolated=%v err=%v", c.i, isolated, err)
		}
	}
}

func TestDockerArgs(t *testing.T) {
	env := pluginEnv([]string{"PLUGIN_UNIX_SOCKET_DIR=/home/w/s/plugin-dir1", "PLUGIN_PROTOCOL_VERSIONS=1", "REX_ADDONS_TOKEN=secret", "HOME=/home/w", "DOCKER_HOST=unix:///var/run/docker.sock"})
	if !slices.Contains(env, "PLUGIN_UNIX_SOCKET_DIR="+sandboxSockets) || !slices.Contains(env, "PLUGIN_PROTOCOL_VERSIONS=1") {
		t.Fatal(env)
	}
	for _, kv := range env {
		if strings.Contains(kv, "secret") || strings.HasPrefix(kv, "DOCKER_") || strings.HasPrefix(kv, "HOME=") || strings.Contains(kv, "/home/w") {
			t.Fatal("leaked", kv)
		}
	}
	args := dockerArgs(&Sandbox{Image: pinned}, "rex-silo-x", "rex-silo-x", "/w/bin/p", "/w/run-p", "/w/s/plugin-dir1", 1000, 1000, env)
	joined := strings.Join(args, " ")
	for _, want := range []string{"--network none", "--cap-drop=ALL", "--security-opt=no-new-privileges", "--read-only", "--pull=never", "--user 1000:1000", "--ipc=none"} {
		if !strings.Contains(joined, want) {
			t.Fatal("missing", want, joined)
		}
	}
	if strings.Contains(joined, "docker.sock") || strings.Contains(joined, "--privileged") || args[len(args)-1] != pinned {
		t.Fatal(joined)
	}
	var mounts []string
	for i, a := range args {
		if a == "--mount" {
			mounts = append(mounts, args[i+1])
		}
		// go-plugin values travel in the CLI environment, never in argv.
		if a == "--env" && strings.HasPrefix(args[i+1], "PLUGIN_") && strings.Contains(args[i+1], "=") {
			t.Fatal("value in argv", args[i+1])
		}
	}
	if !strings.Contains(joined, "--env HOME="+sandboxState+" ") || !strings.Contains(joined, "--env PLUGIN_UNIX_SOCKET_DIR ") {
		t.Fatal(joined)
	}
	if len(mounts) != 3 || !strings.HasSuffix(mounts[0], ",readonly") || strings.Contains(mounts[1], "readonly") {
		t.Fatal(mounts)
	}
	if !strings.Contains(strings.Join(dockerArgs(&Sandbox{Image: pinned, Network: "rex-native-1"}, "n", "n", "/b", "/s", "/k", 1, 1, nil), " "), "--network rex-native-1") {
		t.Fatal("network override ignored")
	}
}

func TestSandboxAddresses(t *testing.T) {
	root := shortDir(t)
	sockets, links, outside := filepath.Join(root, "s"), filepath.Join(root, "l"), filepath.Join(root, "o")
	for _, d := range []string{sockets, links, outside} {
		os.Mkdir(d, 0700)
	}
	listen := func(p string) {
		l, err := net.Listen("unix", p)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { l.Close() })
	}
	listen(filepath.Join(sockets, "plugin1"))
	listen(filepath.Join(outside, "worker.sock"))
	os.Symlink(filepath.Join(outside, "worker.sock"), filepath.Join(sockets, "plugin2"))
	os.WriteFile(filepath.Join(sockets, "plugin3"), nil, 0600)
	r := &containerRunner{sockets: sockets, links: links}
	for _, bad := range [][2]string{
		{"tcp", "127.0.0.1:32400"},
		{"unix", filepath.Join(outside, "worker.sock")},
		{"unix", sandboxSockets + "/../worker.sock"},
		{"unix", sandboxSockets + "/sub/plugin1"},
		{"unix", sandboxSockets + "/plugin2"},
		{"unix", sandboxSockets + "/plugin3"},
		{"unix", sandboxSockets + "/missing"},
		{"unix", "/tmp/plugin1"},
	} {
		if _, _, err := r.PluginToHost(bad[0], bad[1]); err == nil {
			t.Fatal("accepted", bad)
		}
	}
	network, addr, err := r.PluginToHost("unix", sandboxSockets+"/plugin1")
	if err != nil || network != "unix" || filepath.Dir(addr) != links {
		t.Fatal(addr, err)
	}
	// The worker dials the verified link, which reaches the original socket.
	c, err := net.Dial("unix", addr)
	if err != nil {
		t.Fatal(err)
	}
	c.Close()
	if _, p, err := r.HostToPlugin("unix", filepath.Join(sockets, "plugin9")); err != nil || p != sandboxSockets+"/plugin9" {
		t.Fatal(p, err)
	}
	if _, _, err := r.HostToPlugin("unix", filepath.Join(outside, "plugin9")); err == nil {
		t.Fatal("advertised a path outside the shared directory")
	}
	if _, _, err := r.HostToPlugin("tcp", "127.0.0.1:1"); err == nil {
		t.Fatal("advertised tcp")
	}
}

// An isolated installation must never execute its binary directly, whether the
// Docker CLI is missing or fails. A legacy one needs an explicit trusted flag.
func TestSandboxNoFallback(t *testing.T) {
	if os.Getuid() == 0 {
		t.Skip("isolation refuses root")
	}
	root := shortDir(t)
	marker := filepath.Join(root, "ran")
	plugin := filepath.Join(root, "plugin")
	script := []byte("#!/bin/sh\ntouch " + marker + "\nexit 1\n")
	os.WriteFile(plugin, script, 0700)
	sum := sha256.Sum256(script)
	install := Install{Kind: "silo", Binary: plugin, SHA256: hex.EncodeToString(sum[:]), Plugin: "p", Version: "1", Allow: []string{"manifest"}}
	app := func(i Install) *App { return &App{Install: i, id: "probe", w: &Worker{root: root}} }

	if _, err := app(install).call(t.Context(), Call{Op: "manifest"}); err != invalid {
		t.Fatal("ran without trusted or sandbox", err)
	}
	install.Sandbox = &Sandbox{Image: pinned}
	old := lookDocker
	t.Cleanup(func() { lookDocker = old })
	lookDocker = func() (string, error) { return "", os.ErrNotExist }
	if _, err := app(install).call(t.Context(), Call{Op: "manifest"}); err != offline {
		t.Fatal(err)
	}

	args := filepath.Join(root, "args")
	docker := filepath.Join(root, "docker")
	os.WriteFile(docker, []byte("#!/bin/sh\nprintf '%s\\n' \"$@\" >> "+args+"\nexit 1\n"), 0700)
	lookDocker = func() (string, error) { return docker, nil }
	a := app(install)
	if _, err := a.call(t.Context(), Call{Op: "manifest"}); err != offline {
		t.Fatal(err)
	}
	a.stop()
	if _, err := os.Stat(marker); err == nil {
		t.Fatal("isolated plugin fell back to direct execution")
	}
	data, _ := os.ReadFile(args)
	got := string(data)
	if !strings.Contains(got, "run\n--rm\n") || !strings.Contains(got, "--network\nnone\n") || strings.Contains(got, "docker.sock") || !strings.Contains(got, ",dst="+sandboxBinary+",readonly") {
		t.Fatal(got)
	}
	// A changed binary is refused before Docker starts.
	os.Remove(args)
	os.WriteFile(plugin, append(script, '#'), 0700)
	if _, err := app(install).call(t.Context(), Call{Op: "manifest"}); err != offline {
		t.Fatal(err)
	}
	if data, _ := os.ReadFile(args); strings.Contains(string(data), "run\n") {
		t.Fatal("started a container for a modified binary")
	}

	os.WriteFile(plugin, script, 0700)
	install.Sandbox, install.Trusted = nil, true
	if _, err := app(install).call(t.Context(), Call{Op: "manifest"}); err != offline {
		t.Fatal(err)
	}
	if _, err := os.Stat(marker); err != nil {
		t.Fatal("trusted installation did not run directly")
	}
}
