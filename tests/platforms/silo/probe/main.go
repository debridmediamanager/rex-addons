// Sandbox probe: a Silo plugin that reports what its own process can reach.
// Configure supplies host paths and TCP addresses to try; ScheduledTask.Run
// publishes the observations through the RuntimeHost broker, so a delivered
// event also proves the callback path works.
package main

import (
	"bufio"
	"context"
	"crypto/sha256"
	_ "embed"
	"encoding/hex"
	"errors"
	"net"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"github.com/hashicorp/go-hclog"

	pluginv1 "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
	publicmanifest "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginsdk/manifest"
	sdkruntime "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginsdk/runtime"
	"github.com/Silo-Server/silo-plugin-sdk/pkg/pluginsdk/runtimedefault"
)

//go:embed manifest.json
var manifestJSON []byte

var (
	mu      sync.Mutex
	targets = map[string][]string{}
)

type runtimeServer struct {
	runtimedefault.Server
	manifest *pluginv1.PluginManifest
}

func (s *runtimeServer) GetManifest(context.Context, *pluginv1.GetManifestRequest) (*pluginv1.GetManifestResponse, error) {
	return &pluginv1.GetManifestResponse{Manifest: s.manifest}, nil
}

// Each entry's value is {"items": ["..."]} under the key "paths" or "dial".
func (s *runtimeServer) Configure(_ context.Context, r *pluginv1.ConfigureRequest) (*pluginv1.ConfigureResponse, error) {
	mu.Lock()
	defer mu.Unlock()
	for _, e := range r.GetConfig() {
		for _, v := range e.GetValue().GetFields()["items"].GetListValue().GetValues() {
			targets[e.GetKey()] = append(targets[e.GetKey()], v.GetStringValue())
		}
	}
	return &pluginv1.ConfigureResponse{}, nil
}

type task struct {
	pluginv1.UnimplementedScheduledTaskServer
}

func (task) Run(ctx context.Context, _ *pluginv1.RunScheduledTaskRequest) (*pluginv1.RunScheduledTaskResponse, error) {
	host := sdkruntime.Host()
	if host == nil {
		return nil, errors.New("runtimehost not bound")
	}
	return &pluginv1.RunScheduledTaskResponse{}, host.PublishEvent(ctx, "probe", observe())
}

func observe() map[string]any {
	mu.Lock()
	paths, dial := append([]string{}, targets["paths"]...), append([]string{}, targets["dial"]...)
	mu.Unlock()
	visible := map[string]any{}
	for _, p := range append(paths, "/var/run/docker.sock", "/run/docker.sock") {
		_, err := os.Stat(p)
		visible[p] = err == nil
	}
	reached := map[string]any{}
	for _, addr := range dial {
		c, err := net.DialTimeout("tcp", addr, 2*time.Second)
		if err == nil {
			c.Close()
		}
		reached[addr] = err == nil
	}
	ifaces := []any{}
	if list, err := net.Interfaces(); err == nil {
		for _, i := range list {
			ifaces = append(ifaces, i.Name)
		}
	}
	home := os.Getenv("HOME")
	writable := map[string]any{}
	for _, dir := range []string{home, "/", "/etc", "/silo", os.Getenv("PLUGIN_UNIX_SOCKET_DIR")} {
		if dir == "" {
			continue
		}
		p := filepath.Join(dir, "probe-write")
		err := os.WriteFile(p, []byte("x"), 0600)
		if err == nil {
			os.Remove(p)
		}
		writable[dir] = err == nil
	}
	env := []any{}
	for _, kv := range os.Environ() {
		k, _, _ := strings.Cut(kv, "=")
		env = append(env, k)
	}
	status := map[string]any{}
	if f, err := os.Open("/proc/self/status"); err == nil {
		s := bufio.NewScanner(f)
		for s.Scan() {
			k, v, _ := strings.Cut(s.Text(), ":")
			if k == "NoNewPrivs" || k == "CapEff" || k == "CapBnd" || k == "Uid" || k == "Seccomp" {
				status[k] = strings.TrimSpace(v)
			}
		}
		f.Close()
	}
	return map[string]any{
		"home": home, "visible": visible, "reached": reached, "interfaces": ifaces,
		"writable": writable, "env": env, "status": status,
		"uid": float64(os.Getuid()),
	}
}

func main() {
	m, err := publicmanifest.Load(manifestJSON)
	if err != nil {
		os.Exit(1)
	}
	exe, _ := os.Executable()
	data, err := os.ReadFile(exe)
	if err != nil {
		os.Exit(1)
	}
	sum := sha256.Sum256(data)
	m.Checksum = hex.EncodeToString(sum[:])
	sdkruntime.Serve(sdkruntime.ServeConfig{
		Logger:  hclog.New(&hclog.LoggerOptions{Name: "sandbox-probe"}),
		Servers: sdkruntime.CapabilityServers{Runtime: &runtimeServer{manifest: m}, ScheduledTask: task{}},
	})
}
