package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/url"
	"os"
	"path"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
)

// Mount is the scanner's view of this particular projection's media-<id>.
// The grant secret is used only against rex. No API caller supplies an upstream
// address, arbitrary marker set, time range or filesystem path.
type MarkerBridge struct {
	Token, Jellyfin, Mount string
}
type edition struct {
	RatingKey, Part, Revision, Section string
	DurationMs                         int64
}

func (a *App) edition(ctx context.Context, key, part string) (edition, error) {
	var e edition
	if a.Markers == nil || !digits.MatchString(key) || !digits.MatchString(part) {
		return e, denied
	}
	endpoint := strings.TrimRight(a.w.rex.URL, "/") + "/rex/extensions/media/" + key + "/" + part
	data, _, err := httpCall(ctx, "GET", endpoint, map[string]string{"Authorization": "Bearer " + a.Markers.Token}, nil)
	if err != nil {
		return e, err
	}
	if json.Unmarshal(data, &e) != nil || e.RatingKey != key || e.Part != part || e.Revision == "" || len(e.Revision) > 256 || !slices.Contains(a.Libraries, e.Section) || e.DurationMs <= 0 {
		return e, denied
	}
	return e, nil
}

type marker struct {
	Type  string `json:"type"`
	Start int64  `json:"startMs"`
	End   int64  `json:"endMs"`
}

var jellyID = regexp.MustCompile("^[0-9a-fA-F-]{1,64}$")

func (a *App) segments(ctx context.Context, id, expected string, duration int64) ([]marker, error) {
	if a.Kind != "jellyfin" || !a.can("readSegments") {
		return nil, denied
	}
	if !jellyID.MatchString(id) {
		return nil, invalid
	}
	get := func(op string, query map[string]string, out any) error {
		args, _ := json.Marshal(object{"query": query})
		result, err := a.media(ctx, Call{Op: "GET " + op, Args: args})
		if err != nil {
			return err
		}
		body, ok := result.(raw)
		if !ok || json.Unmarshal(body, out) != nil {
			return offline
		}
		return nil
	}
	var found struct{ Items []struct{ ID, Path string } }
	if err := get("/Items", map[string]string{"Ids": id, "Fields": "Path", "Recursive": "true"}, &found); err != nil {
		return nil, err
	}
	if len(found.Items) != 1 || found.Items[0].ID != id || found.Items[0].Path != expected {
		return nil, denied
	}
	var results struct {
		Items []struct {
			Type                 string
			StartTicks, EndTicks *int64
		}
	}
	if err := get("/MediaSegments/"+url.PathEscape(id), nil, &results); err != nil {
		return nil, err
	}
	var out []marker
	for _, s := range results.Items {
		kind := ""
		switch s.Type {
		case "Intro":
			kind = "intro"
		case "Outro":
			kind = "credits"
		default:
			continue
		}
		if s.StartTicks == nil || s.EndTicks == nil || *s.StartTicks < 0 {
			return nil, invalid
		}
		start, end := *s.StartTicks/10000, *s.EndTicks/10000
		// Probe durations can round down by one millisecond.
		if end == duration+1 {
			end = duration
		}
		if start >= end || end > duration {
			return nil, invalid
		}
		out = append(out, marker{kind, start, end})
	}
	// A failed or unfinished scan must not wipe a previous result.
	if len(out) == 0 {
		return nil, conflict
	}
	return out, nil
}

func (a *App) contribute(ctx context.Context, c Call) (any, error) {
	var q struct{ RatingKey, Part, Item string }
	if decode(c.Args, &q) != nil {
		return nil, invalid
	}
	e, err := a.edition(ctx, q.RatingKey, q.Part)
	if err != nil {
		return nil, err
	}
	folder := e.RatingKey + "-" + e.Part
	dir := filepath.Join(a.w.root, "media-"+a.id, folder)
	receipt, err := os.ReadFile(filepath.Join(dir, ".rex-revision"))
	if err != nil || string(receipt) != e.Revision {
		return nil, conflict
	}
	markers := []marker{}
	if c.Op == "importMarkers" {
		files, err := os.ReadDir(dir)
		if err != nil {
			return nil, offline
		}
		var filename string
		for _, f := range files {
			ext, ok := strings.CutPrefix(f.Name(), "movie.")
			if !ok || !videoExt.MatchString(ext) {
				continue
			}
			if filename != "" || !f.Type().IsRegular() {
				return nil, conflict
			}
			filename = f.Name()
		}
		if filename == "" {
			return nil, conflict
		}
		scanner := a.w.apps[a.Markers.Jellyfin]
		if scanner == nil {
			return nil, denied
		}
		markers, err = scanner.segments(ctx, q.Item, path.Join(a.Markers.Mount, folder, filename), e.DurationMs)
		if err != nil {
			return nil, err
		}
	}
	body, _ := json.Marshal(object{"markers": markers, "revision": e.Revision})
	endpoint := fmt.Sprintf("%s/rex/extensions/media/%s/%s/markers", strings.TrimRight(a.w.rex.URL, "/"), e.RatingKey, e.Part)
	if _, _, err = httpCall(ctx, "PUT", endpoint, map[string]string{"Authorization": "Bearer " + a.Markers.Token, "Content-Type": "application/json"}, body); err != nil {
		return nil, err
	}
	return object{"ratingKey": e.RatingKey, "part": e.Part, "markers": markers}, nil
}
