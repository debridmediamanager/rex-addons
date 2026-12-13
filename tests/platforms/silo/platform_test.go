package silo_test

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os/exec"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	pb "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
	sdk "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginsdk/runtime"
	"github.com/hashicorp/go-hclog"
	"github.com/hashicorp/go-plugin"
	"google.golang.org/grpc"
	"google.golang.org/protobuf/types/known/structpb"
)

// Keep structured observations separate from the Go test log.
func evidence(t *testing.T, fields map[string]any) {
	t.Helper()
	data, err := json.Marshal(fields)
	must(t, err)
	fmt.Printf("OBSERVED %s\n", data)
}

func must(t *testing.T, err error) {
	t.Helper()
	if err != nil {
		t.Fatal(err)
	}
}

func launch(t *testing.T, file, id, version string) *sdk.Client {
	t.Helper()
	client := plugin.NewClient(&plugin.ClientConfig{
		HandshakeConfig: sdk.HandshakeConfig(), Plugins: sdk.DefaultPluginSet(sdk.CapabilityServers{}),
		Cmd: exec.Command("./" + file), AllowedProtocols: []plugin.Protocol{plugin.ProtocolGRPC},
		Logger: hclog.NewNullLogger(), StartTimeout: 10 * time.Second,
	})
	t.Cleanup(client.Kill)
	protocol, err := client.Client()
	must(t, err)
	raw, err := protocol.Dispense(sdk.PluginSetName)
	must(t, err)
	rt := raw.(*sdk.Client)
	response, err := rt.Runtime().GetManifest(t.Context(), &pb.GetManifestRequest{})
	must(t, err)
	manifest := response.GetManifest()
	if manifest.GetPluginId() != id || manifest.GetVersion() != version || len(manifest.GetCapabilities()) == 0 {
		t.Fatalf("unexpected plugin %s %s", manifest.GetPluginId(), manifest.GetVersion())
	}
	return rt
}

// Only the upstream history service is a fixture. The released plugin parses
// the response, filters events and owns the cursor format.
func TestAutoscan(t *testing.T) {
	rt := launch(t, "autoscan-arr", "silo.autoscan.arr", "0.1.4")
	_, err := rt.Runtime().Configure(t.Context(), &pb.ConfigureRequest{})
	must(t, err)
	now := time.Now().UTC().Truncate(time.Second).Add(-time.Minute)
	var late atomic.Bool
	arr := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/api/v3/history" || r.Header.Get("X-Api-Key") != "fixture" {
			http.Error(w, "bad history request", 400)
			return
		}
		event := func(id int, kind string, data map[string]string) any {
			return map[string]any{"id": id, "date": now, "eventType": kind, "data": data}
		}
		rows := []any{
			event(3, "movieFileRenamed", map[string]string{"sourcePath": "/films/old.mkv", "path": "/films/new.mkv"}),
			event(2, "grabbed", map[string]string{"path": "/ignored.mkv"}),
			event(1, "downloadFolderImported", map[string]string{"importedPath": "/films/Orbit.mkv"}),
		}
		if late.Load() {
			rows = append([]any{event(4, "downloadFolderImported", map[string]string{"importedPath": "/films/late.mkv"})}, rows...)
		}
		w.Header().Set("Content-Type", "application/json")
		if err := json.NewEncoder(w).Encode(map[string]any{"page": 1, "pageSize": 200, "totalRecords": len(rows), "records": rows}); err != nil {
			t.Error(err)
		}
	}))
	defer arr.Close()
	req := &pb.PollChangesRequest{CapabilityId: "arr", Connection: &pb.ResolvedConnection{BaseUrl: arr.URL, ApiKey: "fixture"}, Marker: now.Add(-time.Hour).Format(time.RFC3339)}
	poll := func(id int, paths ...string) {
		t.Helper()
		res, err := rt.ScanSource().PollChanges(t.Context(), req)
		must(t, err)
		got := res.GetSourcePaths()
		slices.Sort(got)
		if !slices.Equal(got, paths) || res.GetNextMarker() != fmt.Sprintf("%s|%d", now.Format(time.RFC3339), id) {
			t.Fatalf("unexpected paths %v or marker %q", got, res.GetNextMarker())
		}
		req.Marker = res.GetNextMarker()
	}
	poll(3, "/films/Orbit.mkv", "/films/new.mkv", "/films/old.mkv")
	poll(3)
	late.Store(true)
	poll(4, "/films/late.mkv")
	poll(4)
	evidence(t, map[string]any{"paths_per_poll": []int{3, 0, 1, 0}, "final_marker": req.Marker})
}

type recorder struct {
	pb.UnimplementedRuntimeHostServer
	events chan *pb.PublishEventRequest
}

func (h *recorder) PublishEvent(ctx context.Context, in *pb.PublishEventRequest) (*pb.PublishEventResponse, error) {
	select {
	case h.events <- in:
		return &pb.PublishEventResponse{}, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

func TestCallback(t *testing.T) {
	rt := launch(t, "hello", "example.hello-runtime-host", "0.1.0")
	h := &recorder{events: make(chan *pb.PublishEventRequest, 2)}
	run := func() {
		_, err := rt.ScheduledTask().Run(t.Context(), &pb.RunScheduledTaskRequest{})
		must(t, err)
	}
	// The SDK example succeeds even without a broker. Success alone proves nothing.
	run()
	b := rt.Broker()
	id := b.NextId()
	go b.AcceptAndServe(id, func(opts []grpc.ServerOption) *grpc.Server {
		s := grpc.NewServer(opts...)
		pb.RegisterRuntimeHostServer(s, h)
		return s
	})
	_, err := rt.Runtime().BindHostBroker(t.Context(), &pb.BindHostBrokerRequest{BrokerId: id})
	must(t, err)
	run()
	select {
	case event := <-h.events:
		if event.GetEventName() != "ping" || event.GetPayload().AsMap()["message"] != "hello" || len(h.events) != 0 {
			t.Fatal("wrong callback")
		}
		evidence(t, map[string]any{"event": event.GetEventName(), "message": event.GetPayload().AsMap()["message"]})
	case <-time.After(5 * time.Second):
		t.Fatal("no callback")
	}
}

func TestEbook(t *testing.T) {
	rt := launch(t, "metadata-ebook", "silo.ebook-metadata", "0.1.5")
	v, err := structpb.NewStruct(map[string]any{"value": "openlibrary"})
	must(t, err)
	_, err = rt.Runtime().Configure(t.Context(), &pb.ConfigureRequest{Config: []*pb.ConfigEntry{{Key: "enabled_sources", Value: v}}})
	must(t, err)
	res, err := rt.MetadataProvider().Search(t.Context(), &pb.SearchMetadataRequest{Query: "Pride and Prejudice", ItemType: "ebook"})
	must(t, err)
	for _, book := range res.GetResults() {
		if book.GetTitle() == "Pride and Prejudice" && strings.HasPrefix(book.GetProviderId(), "openlibrary:OL") {
			result, err := rt.MetadataProvider().GetMetadata(t.Context(), &pb.GetMetadataRequest{ProviderId: book.GetProviderId(), ProviderIds: book.GetProviderIds(), ItemType: "ebook"})
			must(t, err)
			item := result.GetItem()
			// Work and edition titles can differ in punctuation. Compare edition IDs as well.
			if strings.ReplaceAll(item.GetTitle(), "&", "and") != book.GetTitle() || item.GetProviderId() != book.GetProviderId() {
				t.Fatalf("search %q resolved to %q %q", book.GetProviderId(), item.GetTitle(), item.GetProviderId())
			}
			evidence(t, map[string]any{"matches": len(res.GetResults()), "edition": item.GetProviderId(), "title": item.GetTitle()})
			return
		}
	}
	t.Fatalf("missing title or provider ID in %d matches", len(res.GetResults()))
}
