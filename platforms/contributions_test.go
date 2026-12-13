package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
)

func TestScannerSelectionAndWithdrawal(t *testing.T) {
	var puts []string
	rev := "edition1"
	scanned := "/media/Films/10-11/movie.mkv"
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/Items":
			if r.URL.Query().Get("Ids") != "123abc" {
				t.Error("missing scan identity")
			}
			fmt.Fprintf(w, `{"Items":[{"Id":"123abc","Path":%q}]}`, scanned)
		case "/MediaSegments/123abc":
			fmt.Fprint(w, `{"Items":[{"Type":"Intro","StartTicks":0,"EndTicks":30000000},{"Type":"Outro","StartTicks":90000000,"EndTicks":120230000}]}`)
		case "/rex/extensions/media/10/11":
			if r.Header.Get("Authorization") != "Bearer scanner" || r.Header.Get("X-Plex-Token") != "" {
				t.Error("wrong credentials")
			}
			fmt.Fprintf(w, `{"ratingKey":"10","part":"11","section":"3","durationMs":12023,"revision":%q}`, rev)
		case "/rex/extensions/media/10/11/markers":
			var doc struct {
				Revision string
				Markers  []struct {
					Type           string
					StartMs, EndMs int64
				}
			}
			if r.Method != "PUT" || r.Header.Get("Authorization") != "Bearer scanner" || json.NewDecoder(r.Body).Decode(&doc) != nil || doc.Revision != rev || doc.Markers == nil {
				t.Error("invalid write")
			}
			if len(doc.Markers) > 0 {
				if len(doc.Markers) != 2 || doc.Markers[0].Type != "intro" || doc.Markers[0].EndMs != 3000 || doc.Markers[1].Type != "credits" || doc.Markers[1].StartMs != 9000 || doc.Markers[1].EndMs != 12023 {
					t.Error("incorrect mapping")
				}
			}
			puts = append(puts, doc.Revision)
			fmt.Fprint(w, "{}")
		default:
			t.Errorf("unexpected path %s", r.URL.Path)
		}
	}))
	defer server.Close()
	root := t.TempDir()
	body := fmt.Sprintf(`{"rex":{"URL":%q,"token":"owner"},"installations":{"films":{"kind":"projection","libraries":["3"],"quotaBytes":1000,"allow":["importMarkers","withdrawMarkers"],"markers":{"token":"scanner","jellyfin":"analysis","mount":"/media/Films"}},"analysis":{"kind":"jellyfin","url":%q,"token":"test","allow":["readSegments"]}}}`, server.URL, server.URL)
	var config Config
	if err := decode([]byte(body), &config); err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	worker, err := newWorker(ctx, config, root)
	if err != nil {
		t.Fatal(err)
	}
	dir := filepath.Join(root, "media-films", "10-11")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	for f, data := range map[string]string{"movie.mkv": "test", ".rex-revision": "edition1"} {
		if err := os.WriteFile(filepath.Join(dir, f), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	call := func(op string) error {
		_, err := worker.dispatch(ctx, "films", Call{Op: op, Args: raw(`{"ratingKey":"10","part":"11","item":"123abc"}`)})
		return err
	}
	if err = call("importMarkers"); err != nil {
		t.Fatal(err)
	}
	scanned = "/media/Films/10-12/movie.mkv"
	if err = call("importMarkers"); err == nil {
		t.Fatal("unrelated scanner result accepted")
	}
	rev = "edition2"
	if err = call("withdrawMarkers"); err == nil {
		t.Fatal("stale revision accepted")
	}
	rev = "edition1"
	if err = call("withdrawMarkers"); err != nil {
		t.Fatal(err)
	}
	if len(puts) != 2 {
		t.Fatalf("got %d writes", len(puts))
	}
}
