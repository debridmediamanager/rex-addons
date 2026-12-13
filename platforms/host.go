package main

import (
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"slices"
	"strings"
	"time"

	pb "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/encoding/protojson"
	"google.golang.org/protobuf/types/known/structpb"
)

type host struct {
	pb.UnimplementedRuntimeHostServer
	app *App
}

func (a *App) authorize(ctx context.Context, req any, info *grpc.UnaryServerInfo, next grpc.UnaryHandler) (any, error) {
	method := strings.TrimPrefix(info.FullMethod, "/silo.plugin.v1.RuntimeHost/")
	if !slices.Contains(a.Callbacks, method) {
		return nil, status.Error(codes.PermissionDenied, "callback not granted")
	}
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return next(ctx, req)
}
func (a *App) canConfigure() bool { return slices.Contains(a.Callbacks, "SetGlobalConfigEntry") }
func (a *App) number() int64 {
	b := sha256.Sum256([]byte(a.id))
	return int64(binary.BigEndian.Uint32(b[:])&0x7fffffff) + 1
}
func (h *host) GetHostInfo(context.Context, *pb.GetHostInfoRequest) (*pb.GetHostInfoResponse, error) {
	return &pb.GetHostInfoResponse{HostRole: "api", HostName: "rex-addons"}, nil
}
func (h *host) ReadInstanceState(_ context.Context, r *pb.ReadInstanceStateRequest) (*pb.ReadInstanceStateResponse, error) {
	if r.Key == "" || len(r.Key) > 256 {
		return nil, invalid
	}
	v := h.app.store.get("state/" + r.Key)
	return &pb.ReadInstanceStateResponse{Found: v.Version > 0, Version: v.Version, Versioned: true, Value: v.Data}, nil
}
func (h *host) WriteInstanceState(_ context.Context, r *pb.WriteInstanceStateRequest) (*pb.WriteInstanceStateResponse, error) {
	if r.Key == "" || len(r.Key) > 256 {
		return nil, invalid
	}
	n, e := h.app.store.put("state/"+r.Key, r.Value, r.ExpectedVersion)
	if e == conflict {
		return nil, status.Error(codes.Aborted, "state changed")
	}
	if e != nil {
		return nil, status.Error(codes.ResourceExhausted, "cannot write state")
	}
	return &pb.WriteInstanceStateResponse{Version: n}, nil
}
func (h *host) SetGlobalConfigEntry(_ context.Context, r *pb.SetGlobalConfigEntryRequest) (*pb.SetGlobalConfigEntryResponse, error) {
	if r.Key == "" {
		return nil, invalid
	}
	b, e := protojson.Marshal(&pb.ConfigEntry{Key: r.Key, Value: r.Value})
	if e != nil {
		return nil, invalid
	}
	_, e = h.app.store.put("config/"+r.Key, b, nil)
	return &pb.SetGlobalConfigEntryResponse{}, e
}
func (h *host) ReportNetworkAccessStatus(_ context.Context, r *pb.ReportNetworkAccessStatusRequest) (*pb.ReportNetworkAccessStatusResponse, error) {
	return &pb.ReportNetworkAccessStatusResponse{}, h.app.store.record("network", r.GetStatus())
}
func (h *host) peers() []*App {
	var apps []*App
	for _, id := range h.app.Peers {
		a := h.app.w.apps[id]
		if a != nil && a != h.app && a.Kind == "silo" {
			apps = append(apps, a)
		}
	}
	return apps
}
func (h *host) ListInstalledPlugins(context.Context, *pb.ListInstalledPluginsRequest) (*pb.ListInstalledPluginsResponse, error) {
	res := &pb.ListInstalledPluginsResponse{}
	for _, a := range h.peers() {
		p := &pb.InstalledPlugin{InstallationId: a.number(), PluginId: a.Plugin, Version: a.Version, Enabled: true}
		if a.lock.TryLock() {
			if a.silo != nil {
				p.Capabilities = a.silo.manifest.Capabilities
			}
			a.lock.Unlock()
		}
		res.Plugins = append(res.Plugins, p)
	}
	return res, nil
}
func (h *host) publish(ctx context.Context, name string, data *structpb.Struct, target string, num int64) error {
	if !idPattern.MatchString(name) {
		return invalid
	}
	var targets []*App
	for _, a := range h.peers() {
		if (target == "" || a.Plugin == target) && (num == 0 || a.number() == num) && a.can("EventConsumer.HandleEvent") {
			targets = append(targets, a)
		}
	}
	if len(targets) == 0 && (target != "" || num != 0) {
		return denied
	}
	if e := h.app.store.record(name, data.AsMap()); e != nil {
		return e
	}
	for _, a := range targets {
		event := &pb.HandleEventRequest{EventName: "plugin." + h.app.Plugin + "." + name, Payload: data, EventId: nonce()}
		b, _ := protojson.Marshal(event)
		if _, e := a.invoke(ctx, Call{"EventConsumer.HandleEvent", b}); e != nil {
			return e
		}
	}
	return nil
}
func (h *host) PublishEvent(ctx context.Context, r *pb.PublishEventRequest) (*pb.PublishEventResponse, error) {
	return &pb.PublishEventResponse{}, h.publish(ctx, r.EventName, r.Payload, "", 0)
}
func (h *host) PublishEventTo(ctx context.Context, r *pb.PublishEventToRequest) (*pb.PublishEventToResponse, error) {
	if r.TargetPluginId == "" {
		return nil, invalid
	}
	return &pb.PublishEventToResponse{}, h.publish(ctx, r.EventName, r.Payload, r.TargetPluginId, 0)
}
func (h *host) PublishEventToInstallation(ctx context.Context, r *pb.PublishEventToInstallationRequest) (*pb.PublishEventToInstallationResponse, error) {
	if r.TargetInstallationId <= 0 {
		return nil, invalid
	}
	return &pb.PublishEventToInstallationResponse{}, h.publish(ctx, r.EventName, r.Payload, "", r.TargetInstallationId)
}
func (h *host) CallPluginHTTP(ctx context.Context, r *pb.CallPluginHTTPRequest) (*pb.CallPluginHTTPResponse, error) {
	for _, a := range h.peers() {
		if a.number() != int64(r.InstallationId) || !a.can("HttpRoutes.Handle") {
			continue
		}
		headers := map[string]string{}
		for k, v := range r.Headers {
			if strings.EqualFold(k, "Content-Type") || strings.EqualFold(k, "Accept") {
				headers[k] = v
			}
		}
		b, _ := protojson.Marshal(&pb.HandleHTTPRequest{Method: r.Method, Path: r.Path, Headers: headers, Body: r.Body, Query: r.Query})
		v, e := a.invoke(ctx, Call{"HttpRoutes.Handle", b})
		if e != nil {
			return nil, e
		}
		var res pb.HandleHTTPResponse
		if protojson.Unmarshal(v.(json.RawMessage), &res) != nil {
			return nil, invalid
		}
		return &pb.CallPluginHTTPResponse{StatusCode: res.StatusCode, Headers: res.Headers, Body: res.Body}, nil
	}
	return nil, denied
}
