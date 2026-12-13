package main

// Isolated Silo launches. Each installation runs as its own Docker container with
// only three mounts: the verified executable (read-only), its private state
// directory and a private go-plugin socket directory. go-plugin's RunnerFunc
// replaces the local exec, and the runner translates socket paths between the
// worker and the container so the gRPC broker keeps working without a network.

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"

	sdk "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginsdk/runtime"
	"github.com/hashicorp/go-hclog"
	"github.com/hashicorp/go-plugin"
	"github.com/hashicorp/go-plugin/runner"
)

// Sandbox selects isolated execution for a Silo installation. Image must be
// pinned by digest and already present: the worker never pulls.
type Sandbox struct {
	Image    string
	Network  string
	MemoryMB int
	Pids     int
}

const (
	sandboxSockets = "/silo/sockets"
	sandboxState   = "/silo/state"
	sandboxBinary  = "/silo/plugin"
	// sun_path holds 108 bytes including the terminator.
	maxSocketPath = 100
)

var digestImage = regexp.MustCompile(`^(?:[a-z0-9][a-z0-9._/:-]*@)?sha256:[0-9a-f]{64}$`)
var networkName = regexp.MustCompile(`^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,62}$`)
var errSandbox = errors.New("silo sandbox unavailable")

// Only these variables reach the Docker CLI. Everything the plugin receives is
// named explicitly with --env.
var dockerEnv = []string{"PATH", "HOME", "DOCKER_HOST", "DOCKER_CONTEXT", "DOCKER_CONFIG", "DOCKER_CERT_PATH", "DOCKER_TLS_VERIFY", "XDG_RUNTIME_DIR"}

// Callable for tests; production resolves the CLI on each launch.
var lookDocker = func() (string, error) { return exec.LookPath("docker") }

// siloMode refuses ambiguous configurations: direct execution needs an explicit
// trusted flag, and a sandboxed installation never falls back to it.
func (i *Install) siloMode() (bool, error) {
	switch {
	case i.Sandbox != nil && i.Trusted:
		return false, invalid
	case i.Trusted:
		return false, nil
	case i.Sandbox == nil:
		return false, invalid
	}
	s := i.Sandbox
	if !digestImage.MatchString(s.Image) || s.MemoryMB < 0 || s.Pids < 0 || s.MemoryMB > 1<<16 || s.Pids > 1<<15 {
		return false, invalid
	}
	if s.Network != "" && s.Network != "none" && (!networkName.MatchString(s.Network) || s.Network == "host" || s.Network == "default") {
		return false, invalid
	}
	return true, nil
}

// mountable rejects paths that Docker's CSV --mount syntax cannot carry literally.
func mountable(p string) bool {
	return filepath.IsAbs(p) && !strings.ContainsAny(p, ",\"'\n\r=")
}

func sandboxName(root, id string) string {
	h := sha256.Sum256([]byte(root + "\x00" + id))
	return "rex-silo-" + hex.EncodeToString(h[:8])
}

// dockerArgs builds the complete docker run argument list. It is pure so tests
// can check every flag.
func dockerArgs(s *Sandbox, name, label, binary, state, sockets string, uid, gid int, env []string) []string {
	network := s.Network
	if network == "" {
		network = "none"
	}
	memory, pids := s.MemoryMB, s.Pids
	if memory == 0 {
		memory = 512
	}
	if pids == 0 {
		pids = 256
	}
	args := []string{
		"run", "--rm", "--name", name, "--label", "rex-platforms.silo=" + label,
		"--pull=never", "--network", network, "--user", strconv.Itoa(uid) + ":" + strconv.Itoa(gid),
		"--cap-drop=ALL", "--security-opt=no-new-privileges", "--read-only", "--ipc=none",
		"--pids-limit=" + strconv.Itoa(pids), "--memory=" + strconv.Itoa(memory) + "m",
		"--memory-swap=" + strconv.Itoa(memory) + "m",
		"--tmpfs", "/tmp:rw,noexec,nosuid,nodev,size=64m",
		"--mount", "type=bind,src=" + binary + ",dst=" + sandboxBinary + ",readonly",
		"--mount", "type=bind,src=" + state + ",dst=" + sandboxState,
		"--mount", "type=bind,src=" + sockets + ",dst=" + sandboxSockets,
		"--workdir", sandboxState, "--entrypoint", sandboxBinary,
		"--env", "HOME=" + sandboxState, "--env", "TMPDIR=/tmp",
	}
	// go-plugin's values travel in the CLI environment, not in argv.
	for _, kv := range env {
		k, _, _ := strings.Cut(kv, "=")
		args = append(args, "--env", k)
	}
	return append(args, s.Image)
}

// pluginEnv keeps go-plugin's handshake variables and rewrites the socket
// directory to its container path. Nothing from the worker environment passes.
func pluginEnv(cmd []string) []string {
	var out []string
	cookie := sdk.HandshakeConfig().MagicCookieKey
	for _, kv := range cmd {
		k, _, _ := strings.Cut(kv, "=")
		switch {
		case k == plugin.EnvUnixSocketDir:
			out = append(out, k+"="+sandboxSockets)
		case strings.HasPrefix(k, "PLUGIN_") || k == cookie:
			out = append(out, kv)
		}
	}
	return out
}

// containerRunner implements go-plugin's runner.Runner around one docker run.
type containerRunner struct {
	cmd     *exec.Cmd
	docker  string
	name    string
	sockets string // host socket directory, mounted into the container
	links   string // worker-only directory holding verified hard links
	stdout  io.ReadCloser
	stderr  io.ReadCloser
	once    sync.Once
}

var _ runner.Runner = (*containerRunner)(nil)

func (r *containerRunner) Start(ctx context.Context) error {
	if err := r.cmd.Start(); err != nil {
		return errSandbox
	}
	return nil
}
func (r *containerRunner) Diagnose(context.Context) string { return "" }
func (r *containerRunner) Stdout() io.ReadCloser           { return r.stdout }
func (r *containerRunner) Stderr() io.ReadCloser           { return r.stderr }
func (r *containerRunner) Name() string                    { return r.name }
func (r *containerRunner) ID() string                      { return r.name }
func (r *containerRunner) Wait(context.Context) error {
	err := r.cmd.Wait()
	r.cleanup()
	return err
}

// Killing the CLI alone can leave the container running.
func (r *containerRunner) Kill(context.Context) error {
	removeContainer(r.docker, r.name)
	if r.cmd.Process != nil {
		r.cmd.Process.Kill()
	}
	return nil
}
func (r *containerRunner) cleanup() {
	r.once.Do(func() { os.RemoveAll(r.links) })
}

func removeContainer(docker, name string) {
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	c := exec.CommandContext(ctx, docker, "rm", "-f", name)
	c.Env = hostDockerEnv()
	c.Run()
}

func hostDockerEnv() []string {
	var env []string
	for _, k := range dockerEnv {
		if v, ok := os.LookupEnv(k); ok {
			env = append(env, k+"="+v)
		}
	}
	return env
}

// PluginToHost accepts only a socket directly inside the shared directory. The
// address is plugin-controlled: a TCP address would let it aim the worker at
// rex, and a symlink could point at worker.sock. The worker dials a hard link
// in a directory the container cannot see. A link names the inode itself, so a
// later rename or swap inside the shared directory cannot redirect it.
func (r *containerRunner) PluginToHost(network, addr string) (string, string, error) {
	if network != "unix" {
		return "", "", errSandbox
	}
	base := strings.TrimPrefix(addr, sandboxSockets+"/")
	if base == addr || base == "" || strings.ContainsAny(base, "/\x00") || base == "." || base == ".." {
		return "", "", errSandbox
	}
	src := filepath.Join(r.sockets, base)
	if st, err := os.Lstat(src); err != nil || st.Mode()&os.ModeSocket == 0 {
		return "", "", errSandbox
	}
	dst := filepath.Join(r.links, base)
	if len(dst) > maxSocketPath {
		return "", "", errSandbox
	}
	os.Remove(dst)
	if err := os.Link(src, dst); err != nil {
		return "", "", errSandbox
	}
	if st, err := os.Lstat(dst); err != nil || st.Mode()&os.ModeSocket == 0 {
		os.Remove(dst)
		return "", "", errSandbox
	}
	return "unix", dst, nil
}

// HostToPlugin advertises the worker's broker listeners at their container path.
func (r *containerRunner) HostToPlugin(network, addr string) (string, string, error) {
	if network != "unix" || filepath.Dir(addr) != r.sockets {
		return "", "", errSandbox
	}
	return "unix", sandboxSockets + "/" + filepath.Base(addr), nil
}

// sandboxDirs prepares the short private directories go-plugin and the runner
// use. Both live beside the state directory, never inside a mounted one.
func (a *App) sandboxDirs() (sockets, links string, err error) {
	h := sha256.Sum256([]byte(a.id))
	tag := hex.EncodeToString(h[:4])
	sockets = filepath.Join(a.w.root, "s"+tag)
	links = filepath.Join(a.w.root, "l"+tag)
	for _, d := range []string{sockets, links} {
		os.RemoveAll(d)
		if os.Mkdir(d, 0700) != nil {
			return "", "", errSandbox
		}
	}
	// plugin-dir + 10 digits, then plugin + 10 digits.
	if len(sockets)+len("/plugin-dir0123456789/plugin0123456789") > maxSocketPath || len(links)+len("/plugin0123456789") > maxSocketPath {
		return "", "", fmt.Errorf("worker data path too long for sockets")
	}
	return sockets, links, nil
}

// verify hashes the executable before it is mounted. RunnerFunc excludes Cmd,
// so go-plugin's SecureConfig cannot check it.
func verify(path string, sum []byte) bool {
	f, err := os.Open(path)
	if err != nil {
		return false
	}
	defer f.Close()
	h := sha256.New()
	if _, err = io.Copy(h, f); err != nil {
		return false
	}
	return bytes.Equal(h.Sum(nil), sum)
}

// sandboxRunner returns the RunnerFunc for this installation. Any failure is
// returned to go-plugin; there is no direct-exec fallback.
func (a *App) sandboxRunner(sum []byte, state, temp, links string) (func(hclog.Logger, *exec.Cmd, string) (runner.Runner, error), error) {
	uid, gid := os.Getuid(), os.Getgid()
	if uid == 0 || !mountable(a.Binary) || !mountable(state) || !mountable(links) {
		return nil, errSandbox
	}
	docker, err := lookDocker()
	if err != nil {
		return nil, errSandbox
	}
	name := sandboxName(a.w.root, a.id)
	return func(_ hclog.Logger, spec *exec.Cmd, sockets string) (runner.Runner, error) {
		if !mountable(sockets) || filepath.Dir(sockets) != temp {
			return nil, errSandbox
		}
		if !verify(a.Binary, sum) {
			return nil, plugin.ErrChecksumsDoNotMatch
		}
		removeContainer(docker, name)
		env := pluginEnv(spec.Env)
		cmd := exec.Command(docker, dockerArgs(a.Sandbox, name, name, a.Binary, state, sockets, uid, gid, env)...)
		cmd.Env = append(hostDockerEnv(), env...)
		cmd.Stdin = nil
		stdout, err := cmd.StdoutPipe()
		if err != nil {
			return nil, errSandbox
		}
		stderr, err := cmd.StderrPipe()
		if err != nil {
			return nil, errSandbox
		}
		return &containerRunner{cmd: cmd, docker: docker, name: name, sockets: sockets, links: links, stdout: stdout, stderr: stderr}, nil
	}, nil
}
