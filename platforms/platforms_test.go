package main

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	pb "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

func TestSDK(t *testing.T) {
	m := methods()
	// Of the 76 SDK operations, 16 are callbacks and three are owned by the worker.
	if len(m) != 57 {
		t.Fatalf("expected 57 dispatchable operations, got %d: %v", len(m), m)
	}
	for _, op := range m {
		if strings.HasPrefix(op, "Runtime") {
			t.Fatal(op)
		}
	}
	a := App{}
	if _, e := a.call(t.Context(), Call{Op: "ScheduledTask.Run"}); e != denied {
		t.Fatal(e)
	}
	for _, op := range []string{"Runtime.Configure", "RuntimeHost.GetHostInfo", "fake.Run", "Runtime.BindHostBroker"} {
		if _, e := a.invoke(t.Context(), Call{Op: op, Args: raw("{}")}); e != invalid {
			t.Fatal(op, e)
		}
	}
	_, e := a.authorize(t.Context(), nil, &grpc.UnaryServerInfo{FullMethod: "/silo.plugin.v1.RuntimeHost.ReadInstanceState"}, nil)
	if status.Code(e) != codes.PermissionDenied {
		t.Fatal(e)
	}
}
func TestPrivateState(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "a.json")
	h := &host{app: &App{}}
	if e := h.app.store.load(path, "first"); e != nil {
		t.Fatal(e)
	}
	zero := int64(0)
	q := &pb.WriteInstanceStateRequest{Key: "login", Value: []byte("private fixture data"), ExpectedVersion: &zero}
	v, e := h.WriteInstanceState(t.Context(), q)
	if e != nil || v.Version != 1 {
		t.Fatal(e)
	}
	if _, e = h.WriteInstanceState(t.Context(), q); status.Code(e) != codes.Aborted {
		t.Fatal(e)
	}
	data, e := os.ReadFile(path)
	if e != nil || bytes.Contains(data, q.Value) {
		t.Fatal("state was not encrypted")
	}
	var other Store
	if other.load(path, "different") == nil {
		t.Fatal("reused another plugin state")
	}
	if e = other.load(path, "first"); e != nil || !bytes.Equal(other.get("state/login").Data, q.Value) {
		t.Fatal("restart lost state")
	}
	data[len(data)-1] ^= 1
	if os.WriteFile(path, data, 0600) != nil || other.load(path, "first") == nil {
		t.Fatal("accepted corrupt state")
	}
}
func TestScopeAndLeases(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-Plex-Token") != "local" {
			t.Error("missing grant")
			w.WriteHeader(403)
			return
		}
		switch r.URL.Path {
		case "/library/sections":
			fmt.Fprint(w, `{"MediaContainer":{"Directory":[{"key":"1","title":"Films","type":"movie"},{"key":"2","title":"Private","type":"movie"}]}}`)
		case "/library/sections/1/all":
			fmt.Fprint(w, `{"MediaContainer":{"totalSize":1,"Metadata":[{"ratingKey":"100","title":"Orbit","year":2024,"thumb":"/library/metadata/100/thumb/1","Guid":[{"id":"tmdb://123"}],"Media":[{"height":720,"Part":[{"id":11,"key":"/library/parts/11/file.mkv"}]}]}]}}`)
		case "/library/parts/11/file.mkv":
			http.ServeContent(w, r, "file.mkv", time.Time{}, strings.NewReader("movie"))
		default:
			t.Error("unexpected request", r.URL.Path)
		}
	}))
	defer srv.Close()
	a := App{w: &Worker{rex: Server{URL: srv.URL, Token: "local"}}, Install: Install{Libraries: []string{"1"}, Callbacks: []string{"ResolveCatalogImageURLs"}}}
	h := &host{app: &a}
	ctx := t.Context()
	res, e := h.ListLibraryMedia(ctx, &pb.ListLibraryMediaRequest{Query: "orb", YearMin: 2020})
	if e != nil || len(res.Items) != 1 || res.Items[0].ExternalId != "123" {
		t.Fatal(res, e)
	}
	deniedRows, e := h.ListLibraryMedia(ctx, &pb.ListLibraryMediaRequest{LibraryIds: []string{"2"}})
	if e != nil || len(deniedRows.Items) != 0 {
		t.Fatal(deniedRows, e)
	}
	stats, e := h.GetCatalogStats(ctx, &pb.GetCatalogStatsRequest{})
	if e != nil || stats.TotalItems != 1 {
		t.Fatal(stats, e)
	}
	found, e := h.CheckMediaPresence(ctx, &pb.CheckMediaPresenceRequest{Provider: "tmdb", MediaType: "movie", Ids: []string{"123"}})
	if e != nil || len(found.Present) != 1 || found.Present[0].MediaId != "100" {
		t.Fatal(found, e)
	}
	images, e := h.ResolveCatalogImageURLs(ctx, &pb.ResolveCatalogImageURLsRequest{Paths: []string{"/library/metadata/100/thumb/1", "/private"}})
	if e != nil || len(images.Urls) != 1 {
		t.Fatal(images, e)
	}
	defer a.w.pool.server.Close()
	q := &pb.MintScopedStreamRequest{MediaFileId: 11, AllowDirectPlay: true, ExpiresAtUnix: time.Now().Unix() + 30}
	if _, e = h.MintScopedStream(ctx, q); e != denied {
		t.Fatal("offered a download against policy")
	}
	q.AllowDownloads = true
	stream, e := h.MintScopedStream(ctx, q)
	if e != nil || strings.Contains(stream.StreamUrl, "local") {
		t.Fatal(e)
	}
	r, _ := http.NewRequestWithContext(ctx, "GET", stream.StreamUrl, nil)
	r.Header.Set("Range", "bytes=1-3")
	resp, e := http.DefaultClient.Do(r)
	if e != nil {
		t.Fatal(e)
	}
	defer resp.Body.Close()
	data, _ := io.ReadAll(resp.Body)
	if resp.StatusCode != 206 || string(data) != "ovi" {
		t.Fatal("wrong leased bytes")
	}
}
func TestStremioAndLegacy(t *testing.T) {
	var hits atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		switch r.URL.Path {
		case "/manifest.json":
			fmt.Fprint(w, `{"id":"fixture","types":["movie"],"resources":[{"name":"meta","types":["series"],"idPrefixes":["custom:"]}]}`)
		case "/meta/series/custom:1.json":
			fmt.Fprint(w, `{"meta":{"id":"custom:1","extension":1}}`)
		case "/v1/q.json":
			data, _ := base64.StdEncoding.DecodeString(strings.TrimPrefix(r.URL.RawQuery, "b="))
			var b struct {
				Method string
				Params []map[string]map[string]any
			}
			if json.Unmarshal(data, &b) != nil || b.Method != "stream.find" || b.Params[1]["query"]["episode"] != float64(3) {
				t.Error("legacy request")
			}
			fmt.Fprint(w, `{"result":[{"ytId":"test"}]}`)
		default:
			t.Error("unexpected request")
		}
	}))
	defer srv.Close()
	ctx := t.Context()
	a := App{Install: Install{Kind: "stremio", URL: srv.URL + "/manifest.json", Allow: []string{"meta"}}}
	if _, e := a.call(ctx, Call{"meta", raw(`{"type":"series","id":"other:1"}`)}); e != invalid {
		t.Fatal(e)
	}
	if _, e := a.call(ctx, Call{"meta", raw(`{"type":"series","id":"custom:1"}`)}); e != nil {
		t.Fatal(e)
	}
	a.Install = Install{Kind: "stremio-legacy", URL: srv.URL + "/v1", Allow: []string{"stream"}}
	if _, e := a.call(ctx, Call{"stream", raw(`{"type":"series","id":"tt123:2:3"}`)}); e != nil {
		t.Fatal(e)
	}
	if hits.Load() != 4 {
		t.Fatal("unexpected extra request")
	}
}
func TestHTTPGrants(t *testing.T) {
	var hits atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits.Add(1)
		if r.Header.Get("X-Emby-Token") != "fixture" {
			t.Error("missing token")
		}
		http.Redirect(w, r, "/unapproved", 307)
	}))
	defer srv.Close()
	app := App{Install: Install{URL: srv.URL, Token: "fixture", Kind: "emby", Allow: []string{"GET /Plugins"}}}
	for _, op := range []string{"POST /Plugins", "GET /Users", "GET /Plugins/../Users"} {
		if _, e := app.call(context.Background(), Call{Op: op}); e != denied {
			t.Fatal(op)
		}
	}
	if _, e := app.call(t.Context(), Call{Op: "GET /Plugins"}); e != offline || hits.Load() != 1 {
		t.Fatal("followed redirect")
	}
	if !slices.Equal(app.Allow, []string{"GET /Plugins"}) {
		t.Fatal("permissions changed")
	}
}

// From a live rex 0.7.0 /library/sections/3/all after importing the Emby NFO
// fixture on 2026-12-13. Only selected fields are kept and Part.file is removed.
func TestRexSectionItem(t *testing.T) {
	b, err := os.ReadFile("testdata/section-item.json")
	if err != nil {
		t.Fatal(err)
	}
	var row record
	if err := json.Unmarshal(b, &row); err != nil {
		t.Fatal(err)
	}
	m := row.item(&pb.Library{Id: "3", MediaType: "movie"})
	if m.Title != "Orbit from NFO" || m.ExternalId != "" || len(row.Media) != 1 || len(row.Media[0].Part) != 1 || fmt.Sprint(row.Media[0].Part[0].ID) != "1000000" {
		t.Fatal("lost NFO title, provider identity or media part")
	}
}
