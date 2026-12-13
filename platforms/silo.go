package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"

	pb "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
	sdk "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginsdk/runtime"
	"github.com/hashicorp/go-hclog"
	"github.com/hashicorp/go-plugin"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/encoding/protojson"
	"google.golang.org/protobuf/reflect/protoreflect"
	"google.golang.org/protobuf/reflect/protoregistry"
	"google.golang.org/protobuf/types/dynamicpb"
)

type Silo struct {
	process  *plugin.Client
	rt       *sdk.Client
	manifest *pb.PluginManifest
}

func (a *App) stop() {
	a.lock.Lock()
	defer a.lock.Unlock()
	if a.silo != nil {
		a.silo.process.Kill()
		a.silo = nil
	}
}
func (a *App) runtime(ctx context.Context) (*Silo, error) {
	a.lock.Lock()
	defer a.lock.Unlock()
	if a.silo != nil && !a.silo.process.Exited() {
		return a.silo, nil
	}
	if a.silo != nil {
		a.silo.process.Kill()
		a.silo = nil
	}
	sum, err := hex.DecodeString(a.SHA256)
	if err != nil || len(sum) != 32 {
		return nil, invalid
	}
	isolated, err := a.siloMode()
	if err != nil {
		return nil, err
	}
	dir := filepath.Join(a.w.root, "run-"+a.id)
	if os.MkdirAll(dir, 0700) != nil {
		return nil, offline
	}
	config := &plugin.ClientConfig{
		HandshakeConfig: sdk.HandshakeConfig(), Plugins: sdk.DefaultPluginSet(sdk.CapabilityServers{}),
		SkipHostEnv: true, AllowedProtocols: []plugin.Protocol{plugin.ProtocolGRPC},
		Logger: hclog.NewNullLogger(), StartTimeout: 12 * time.Second,
	}
	if isolated {
		// Never fall back to direct execution: every failure ends here.
		sockets, links, e := a.sandboxDirs()
		if e != nil {
			return nil, offline
		}
		run, e := a.sandboxRunner(sum, dir, sockets, links)
		if e != nil {
			return nil, offline
		}
		config.RunnerFunc = run
		config.UnixSocketConfig = &plugin.UnixSocketConfig{TempDir: sockets}
	} else {
		cmd := exec.Command(a.Binary)
		cmd.Dir = dir
		cmd.Env = []string{"HOME=" + dir, "PATH=/usr/bin:/bin"}
		config.Cmd = cmd
		config.SecureConfig = &plugin.SecureConfig{Checksum: sum, Hash: sha256.New()}
	}
	client := plugin.NewClient(config)
	defer func() {
		if a.silo == nil {
			client.Kill()
		}
	}()
	protocol, err := client.Client()
	if err != nil {
		return nil, offline
	}
	obj, err := protocol.Dispense(sdk.PluginSetName)
	if err != nil {
		return nil, offline
	}
	rt, ok := obj.(*sdk.Client)
	if !ok {
		return nil, offline
	}
	res, err := rt.Runtime().GetManifest(ctx, &pb.GetManifestRequest{})
	if err != nil {
		return nil, offline
	}
	m := res.GetManifest()
	if m.GetPluginId() != a.Plugin || m.GetVersion() != a.Version || m.GetSiloApiVersion() != "v1" {
		return nil, conflict
	}
	if len(a.Callbacks) > 0 {
		b := rt.Broker()
		id := b.NextId()
		go b.AcceptAndServe(id, func(opts []grpc.ServerOption) *grpc.Server {
			s := grpc.NewServer(append(opts, grpc.MaxRecvMsgSize(1<<20), grpc.UnaryInterceptor(a.authorize))...)
			pb.RegisterRuntimeHostServer(s, &host{app: a})
			return s
		})
		if _, err = rt.Runtime().BindHostBroker(ctx, &pb.BindHostBrokerRequest{BrokerId: id}); err != nil {
			return nil, offline
		}
	}
	if len(a.Configure) > 0 || a.canConfigure() {
		conf := &pb.ConfigureRequest{}
		if len(a.Configure) > 0 && protojson.Unmarshal(a.Configure, conf) != nil {
			return nil, invalid
		}
		for k, v := range a.store.values() {
			if !strings.HasPrefix(k, "config/") {
				continue
			}
			var entry pb.ConfigEntry
			if protojson.Unmarshal(v.Data, &entry) != nil {
				return nil, invalid
			}
			var kept []*pb.ConfigEntry
			for _, old := range conf.Config {
				if old.Key != entry.Key {
					kept = append(kept, old)
				}
			}
			conf.Config = append(kept, &entry)
		}
		if _, err = rt.Runtime().Configure(ctx, conf); err != nil {
			return nil, offline
		}
	}
	a.silo = &Silo{client, rt, m}
	return a.silo, nil
}

// Discover only the services compiled into this exact SDK. Never send a caller's
// arbitrary method path or allow it to rebind the broker or replace configuration.
func methods() []string {
	var result []string
	protoregistry.GlobalFiles.RangeFilesByPackage("silo.plugin.v1", func(f protoreflect.FileDescriptor) bool {
		for i := 0; i < f.Services().Len(); i++ {
			s := f.Services().Get(i)
			if s.Name() == "RuntimeHost" || s.Name() == "Runtime" {
				continue
			}
			for j := 0; j < s.Methods().Len(); j++ {
				result = append(result, string(s.Name())+"."+string(s.Methods().Get(j).Name()))
			}
		}
		return true
	})
	sort.Strings(result)
	return result
}
func (a *App) invoke(ctx context.Context, c Call) (any, error) {
	if c.Op == "manifest" {
		runtime, err := a.runtime(ctx)
		if err != nil {
			return nil, err
		}
		data, e := protojson.Marshal(runtime.manifest)
		return raw(data), e
	}
	service, method, ok := strings.Cut(c.Op, ".")
	if !ok || service == "Runtime" || service == "RuntimeHost" || strings.ContainsAny(service+method, "./") {
		return nil, invalid
	}
	name := "silo.plugin.v1." + service
	desc, err := protoregistry.GlobalFiles.FindDescriptorByName(protoreflect.FullName(name + "." + method))
	m, ok := desc.(protoreflect.MethodDescriptor)
	if err != nil || !ok {
		return nil, invalid
	}
	request := dynamicpb.NewMessage(m.Input())
	if protojson.Unmarshal(c.Args, request) != nil {
		return nil, invalid
	}
	reply := dynamicpb.NewMessage(m.Output())
	runtime, err := a.runtime(ctx)
	if err != nil {
		return nil, err
	}
	err = runtime.rt.Conn().Invoke(ctx, "/"+name+"/"+method, request, reply, grpc.MaxCallRecvMsgSize(8<<20))
	if err != nil {
		switch status.Code(err) {
		case codes.InvalidArgument:
			return nil, invalid
		case codes.PermissionDenied:
			return nil, denied
		case codes.DeadlineExceeded:
			return nil, timeout
		default:
			return nil, offline
		}
	}
	b, e := protojson.Marshal(reply)
	return raw(b), e
}

// Poll cursors are opaque and advance only after an explicit acknowledgement.
// A client can retry processing the returned batch after a crash.
func (a *App) scan(ctx context.Context, c Call) (any, error) {
	var q struct {
		Key     string
		Request raw
		Version *int64
		Marker  string
	}
	if decode(c.Args, &q) != nil || !idPattern.MatchString(q.Key) {
		return nil, invalid
	}
	key := "scan/" + q.Key
	if c.Op == "ack" {
		if q.Version == nil || q.Marker == "" {
			return nil, invalid
		}
		n, e := a.store.put(key, []byte(q.Marker), q.Version)
		return object{"version": n}, e
	}
	var args map[string]raw
	if json.Unmarshal(q.Request, &args) != nil || args == nil {
		return nil, invalid
	}
	previous := a.store.get(key)
	if previous.Version > 0 {
		args["marker"], _ = json.Marshal(string(previous.Data))
	}
	b, _ := json.Marshal(args)
	v, err := a.invoke(ctx, Call{"ScanSource.PollChanges", b})
	return object{"version": previous.Version, "batch": v}, err
}
