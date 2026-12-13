package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

const journalToken = "0123456789abcdef-journal"

// fakeRex serves /rex/extensions/events from a fixed journal and the automatic
// mapping feed; receiver records Stremio player calls.
type fakeRex struct {
	mu      sync.Mutex
	events  []journalEvent
	oldest  int64 // smallest cursor still retained
	tail    int64
	revoked bool
	afters  []string
	player  []string
	failing bool
	// sessions holds each Emby PlaySessionId; onPlayer runs after a Stremio player call.
	sessions []any
	onPlayer func()
}

func (f *fakeRex) server(t *testing.T) *httptest.Server {
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		f.mu.Lock()
		defer f.mu.Unlock()
		switch {
		case r.URL.Path == "/rex/extensions/events":
			if f.revoked || r.Header.Get("Authorization") != "Bearer "+journalToken || r.Header.Get("X-Plex-Token") != "" {
				w.WriteHeader(401)
				return
			}
			after := r.URL.Query().Get("after")
			f.afters = append(f.afters, after)
			page := struct {
				Next   int64          `json:"next"`
				Events []journalEvent `json:"events"`
			}{Next: f.tail, Events: []journalEvent{}}
			if r.URL.Query().Has("after") {
				var n int64
				fmt.Sscan(after, &n)
				if n > f.tail || (n != 0 && n < f.oldest-1) {
					w.WriteHeader(410)
					return
				}
				for _, ev := range f.events {
					if ev.Cursor > n {
						page.Events = append(page.Events, ev)
					}
				}
			}
			json.NewEncoder(w).Encode(page)
		case r.URL.Path == "/rex/feed/addon-x/items":
			fmt.Fprint(w, `{"items":[{"id":"addon-x:tt777:src%2F1","file":"/media/b.mkv","ratingKey":"20"}]}`)
		case r.URL.Path == "/manifest.json":
			fmt.Fprint(w, `{"id":"fixture","types":["movie"],"resources":["player"],"idPrefixes":["tt"]}`)
		case strings.HasPrefix(r.URL.Path, "/Sessions/Playing"):
			if r.Header.Get("X-Emby-Token") != "emby" {
				t.Error("missing emby token")
			}
			var body map[string]any
			json.NewDecoder(r.Body).Decode(&body)
			f.sessions = append(f.sessions, body["PlaySessionId"])
			f.player = append(f.player, fmt.Sprint(r.URL.Path, " ", body["ItemId"], " ", body["MediaSourceId"], " ", body["PositionTicks"], " ", body["IsPaused"], " ", body["PlaySessionId"] != ""))
			w.WriteHeader(204)
		case strings.HasPrefix(r.URL.Path, "/player/"):
			if f.failing {
				w.WriteHeader(500)
			}
			f.player = append(f.player, r.URL.Path)
			if f.onPlayer != nil {
				f.onPlayer()
			}
		default:
			t.Error("unexpected request", r.URL.Path)
			w.WriteHeader(404)
		}
	}))
}

func journalApp(t *testing.T, srv *httptest.Server, dir string) *App {
	t.Helper()
	a := &App{id: "history", w: &Worker{ctx: t.Context(), rex: Server{URL: srv.URL, Token: "owner"}}, Install: Install{
		Kind: "stremio", URL: srv.URL + "/manifest.json", Allow: []string{"events", "player"},
		Watch: &Watch{User: "1", JournalToken: journalToken, Items: map[string]Mapping{"10": {Type: "movie", ID: "tt123"}}},
	}}
	if e := a.store.load(filepath.Join(dir, "history.json"), "stremio:"); e != nil {
		t.Fatal(e)
	}
	if !a.validWatch() {
		t.Fatal("journal watch rejected")
	}
	return a
}

func playback(a *App) []map[string]any {
	var out []map[string]any
	for _, e := range a.store.events() {
		if e["name"] != "playback" {
			continue
		}
		var p map[string]any
		b, _ := json.Marshal(e["payload"])
		json.Unmarshal(b, &p)
		out = append(out, p)
	}
	return out
}

func TestJournalDeliversOwnViewerAndResumesAfterRestart(t *testing.T) {
	f := &fakeRex{tail: 5, oldest: 1}
	srv := f.server(t)
	defer srv.Close()
	dir := t.TempDir()
	a := journalApp(t, srv, dir)
	st, active := a.resumeJournal(), map[string]tracked{}
	ctx := context.Background()

	// First read tails the journal: nothing that happened before opt-in is replayed.
	f.events = []journalEvent{{ID: "old", Cursor: 5, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "start"}}
	if e := a.journalStep(ctx, &st, active); e != nil || !st.Started || st.Cursor != 5 || len(f.player) != 0 {
		t.Fatal("tail", e, st, f.player)
	}
	f.events = []journalEvent{
		{ID: "e6", Cursor: 6, Viewer: "2", Section: "1", RatingKey: "10", Session: "other", Action: "start", PositionMs: 1},
		{ID: "e7", Cursor: 7, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "start", PositionMs: 1000, DurationMs: 9000},
		{ID: "e8", Cursor: 8, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "progress", PositionMs: 2000, DurationMs: 9000},
		{ID: "e9", Cursor: 9, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "pause", PositionMs: 2500, DurationMs: 9000},
		{ID: "e10", Cursor: 10, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "watched", PositionMs: 9000, DurationMs: 9000},
		{ID: "e11", Cursor: 11, Viewer: "1", Section: "1", RatingKey: "99", Session: "s", Action: "start"}, // unmapped
	}
	f.tail = 12
	if e := a.journalStep(ctx, &st, active); e != nil || st.Cursor != 12 {
		t.Fatal("deliver", e, st)
	}
	want := []string{
		"/player/movie/tt123/action=start&currentTime=1000&duration=9000.json",
		"/player/movie/tt123/action=pause&currentTime=2500&duration=9000.json",
	}
	if fmt.Sprint(f.player) != fmt.Sprint(want) {
		t.Fatal("receiver got", f.player)
	}
	p := playback(a)
	if len(p) != 2 || p[0]["eventId"] != "e7" || p[0]["status"] != "delivered" || p[1]["eventId"] != "e9" {
		t.Fatal("local events", p)
	}

	// A restart reads on from the persisted cursor and re-sends nothing.
	b := journalApp(t, srv, dir)
	st2 := b.resumeJournal()
	if !st2.Started || st2.Cursor != 12 || st2.Pending != nil {
		t.Fatal("cursor lost", st2)
	}
	if e := b.journalStep(ctx, &st2, map[string]tracked{}); e != nil || len(f.player) != 2 || f.afters[len(f.afters)-1] != "12" {
		t.Fatal("restart", e, f.player, f.afters)
	}
}

func TestJournalNeverResendsUncertainDeliveries(t *testing.T) {
	f := &fakeRex{tail: 0, oldest: 1, failing: true}
	srv := f.server(t)
	defer srv.Close()
	dir := t.TempDir()
	a := journalApp(t, srv, dir)
	st, active := a.resumeJournal(), map[string]tracked{}
	ctx := context.Background()
	if e := a.journalStep(ctx, &st, active); e != nil || st.Cursor != 0 || !st.Started {
		t.Fatal(e, st)
	}
	f.events = []journalEvent{{ID: "u1", Cursor: 1, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "start", PositionMs: 5, DurationMs: 10}}
	f.tail = 1
	if e := a.journalStep(ctx, &st, active); e != nil || st.Cursor != 1 {
		t.Fatal(e, st)
	}
	if fmt.Sprint(f.player) != "[/player/movie/tt123/action=start&currentTime=5&duration=10.json]" {
		t.Fatal("mapping", f.player)
	}
	if p := playback(a); len(p) != 1 || p[0]["status"] != "uncertain" || p[0]["success"] != false {
		t.Fatal("failure not surfaced", p)
	}
	f.failing = false
	if e := a.journalStep(ctx, &st, active); e != nil || len(f.player) != 1 {
		t.Fatal("re-sent an uncertain delivery", f.player)
	}

	// A delivery booked before a crash is recorded as uncertain and skipped.
	booked := st
	booked.Pending = &journalPending{ID: "u2", Action: "pause", Cursor: 2}
	if a.store.commitJournal(booked, "", nil) != nil {
		t.Fatal("booking")
	}
	f.events = append(f.events, journalEvent{ID: "u2", Cursor: 2, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "pause"})
	f.tail = 2
	b := journalApp(t, srv, dir)
	st2 := b.resumeJournal()
	if st2.Cursor != 2 || st2.Pending != nil {
		t.Fatal("pending not settled", st2)
	}
	if e := b.journalStep(ctx, &st2, map[string]tracked{}); e != nil || len(f.player) != 1 {
		t.Fatal("re-sent an interrupted delivery", f.player)
	}
	p := playback(b)
	if len(p) != 2 || p[1]["eventId"] != "u2" || p[1]["status"] != "uncertain" {
		t.Fatal("interruption not surfaced", p)
	}
}

func TestJournalGapAndRevocation(t *testing.T) {
	f := &fakeRex{tail: 3, oldest: 1}
	srv := f.server(t)
	defer srv.Close()
	a := journalApp(t, srv, t.TempDir())
	st, active := a.resumeJournal(), map[string]tracked{}
	ctx := context.Background()
	if e := a.journalStep(ctx, &st, active); e != nil || st.Cursor != 3 {
		t.Fatal(e)
	}
	// rex lost its journal: the cursor is now in the future. Record the gap and re-tail.
	f.tail, f.events = 1, nil
	if e := a.journalStep(ctx, &st, active); e != gone || st.Started {
		t.Fatal("gap", e, st)
	}
	found := false
	for _, e := range a.store.events() {
		found = found || e["name"] == "journal"
	}
	if !found {
		t.Fatal("gap not surfaced")
	}
	if e := a.journalStep(ctx, &st, active); e != nil || st.Cursor != 1 || f.afters[len(f.afters)-1] != "" {
		t.Fatal("re-tail", e, st)
	}
	// A revoked grant is an error, never a silent switch to session polling.
	f.revoked = true
	if e := a.journalStep(ctx, &st, active); e != denied || st.Cursor != 1 {
		t.Fatal("revocation", e)
	}
}

func TestJournalActions(t *testing.T) {
	for _, c := range [][3]string{
		{"start", "", "start"}, {"resume", "paused", "start"}, {"pause", "playing", "pause"},
		{"progress", "playing", "progress"}, {"seek", "paused", "pause"}, {"seek", "playing", "start"},
		{"stop", "playing", "stop"}, {"watched", "", ""}, {"unwatched", "", ""}, {"other", "", ""},
	} {
		if got := journalAction(c[0], c[1]); got != c[2] {
			t.Fatal(c, got)
		}
	}
	a := &App{w: &Worker{rex: Server{URL: "http://127.0.0.1:1", Token: "x"}}, Install: Install{Kind: "stremio", Allow: []string{"player"}, Watch: &Watch{User: "1", Items: map[string]Mapping{"1": {ID: "tt1"}}, JournalToken: "short"}}}
	if a.validWatch() {
		t.Fatal("accepted a weak journal token")
	}
	a.Watch.JournalToken = ""
	if !a.validWatch() {
		t.Fatal("polling watch rejected")
	}
}

// Automatic watch.source matching through the event's existing Part.file, with
// Emby's start/progress/stop shape kept from session polling.
func TestJournalAutomaticSourceMapping(t *testing.T) {
	f := &fakeRex{tail: 0, oldest: 1}
	srv := f.server(t)
	defer srv.Close()
	a := &App{id: "emby", w: &Worker{ctx: t.Context(), rex: Server{URL: srv.URL, Token: "owner"}}, Install: Install{
		Kind: "emby", URL: srv.URL, Token: "emby",
		Allow: []string{"POST /Sessions/Playing", "POST /Sessions/Playing/Progress", "POST /Sessions/Playing/Stopped"},
		Watch: &Watch{User: "1", Source: "addon-emby", JournalToken: journalToken},
	}}
	if e := a.store.load(filepath.Join(t.TempDir(), "emby.json"), "emby:"); e != nil || !a.validWatch() {
		t.Fatal(e)
	}
	a.Watch.Source = "addon-x" // the fake feed's name
	st, active := a.resumeJournal(), map[string]tracked{}
	ctx := context.Background()
	if e := a.journalStep(ctx, &st, active); e != nil {
		t.Fatal(e)
	}
	ev := journalEvent{Viewer: "1", Section: "1", RatingKey: "20", Session: "s", File: "/media/b.mkv", DurationMs: 9000}
	for i, action := range []string{"start", "seek", "pause", "stop"} {
		ev.ID, ev.Cursor, ev.Action, ev.PositionMs = fmt.Sprint("m", i), int64(i+1), action, int64(1000*(i+1))
		f.events = append(f.events, ev)
	}
	other := ev
	other.ID, other.Cursor, other.RatingKey, other.Session, other.Action, other.File = "wrongfile", 5, "20", "t", "start", "/media/other.mkv"
	f.events = append(f.events, other)
	f.tail = 5
	if e := a.journalStep(ctx, &st, active); e != nil || st.Cursor != 5 || len(active) != 0 {
		t.Fatal(e, st, active)
	}
	want := "[/Sessions/Playing tt777 src/1 1e+07 false true /Sessions/Playing/Progress tt777 src/1 2e+07 false true /Sessions/Playing/Progress tt777 src/1 3e+07 true true /Sessions/Playing/Stopped tt777 src/1 4e+07 false true]"
	if fmt.Sprint(f.player) != want {
		t.Fatal(f.player)
	}
}

// A worker stopping mid-page must not consume the rest of the page.
func TestJournalCancelledStepKeepsEvents(t *testing.T) {
	f := &fakeRex{tail: 0, oldest: 1}
	srv := f.server(t)
	defer srv.Close()
	a := journalApp(t, srv, t.TempDir())
	st, active := a.resumeJournal(), map[string]tracked{}
	if e := a.journalStep(context.Background(), &st, active); e != nil {
		t.Fatal(e)
	}
	f.events = []journalEvent{
		{ID: "c1", Cursor: 1, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "start", PositionMs: 1, DurationMs: 2},
		{ID: "c2", Cursor: 2, Viewer: "1", Section: "1", RatingKey: "10", Session: "s", Action: "pause", PositionMs: 2, DurationMs: 2},
	}
	f.tail = 2
	// The worker is told to stop while the first event is being delivered.
	done, cancel := context.WithCancel(context.Background())
	f.onPlayer = cancel
	if e := a.journalStep(done, &st, active); e == nil || st.Cursor != 1 || len(playback(a)) != 1 || a.store.journal().Cursor != 1 {
		t.Fatal("cancelled step consumed events", e, st)
	}
	f.onPlayer = nil
	if e := a.journalStep(context.Background(), &st, active); e != nil || st.Cursor != 2 || len(f.player) != 2 {
		t.Fatal(e, st, f.player)
	}
}

// A session that spans a worker restart keeps one session id and still ends with a stop.
func TestJournalSessionAcrossRestart(t *testing.T) {
	f := &fakeRex{tail: 0, oldest: 1}
	srv := f.server(t)
	defer srv.Close()
	dir := t.TempDir()
	app := func() *App {
		a := &App{id: "emby", w: &Worker{ctx: t.Context(), rex: Server{URL: srv.URL, Token: "owner"}}, Install: Install{
			Kind: "emby", URL: srv.URL, Token: "emby",
			Allow: []string{"POST /Sessions/Playing", "POST /Sessions/Playing/Progress", "POST /Sessions/Playing/Stopped"},
			Watch: &Watch{User: "1", JournalToken: journalToken, Items: map[string]Mapping{"10": {ID: "item", MediaSource: "ms"}}},
		}}
		if e := a.store.load(filepath.Join(dir, "emby.json"), "emby:"); e != nil {
			t.Fatal(e)
		}
		return a
	}
	ctx := context.Background()
	a := app()
	st := a.resumeJournal()
	a.journalStep(ctx, &st, map[string]tracked{})
	ev := journalEvent{Viewer: "1", Section: "1", RatingKey: "10", Session: "s", DurationMs: 9000}
	ev.ID, ev.Cursor, ev.Action, ev.PositionMs = "r1", 1, "start", 1000
	f.events, f.tail = []journalEvent{ev}, 1
	if e := a.journalStep(ctx, &st, map[string]tracked{}); e != nil {
		t.Fatal(e)
	}
	b := app()
	st = b.resumeJournal()
	active := map[string]tracked{}
	for i, action := range []string{"progress", "progress", "stop"} {
		ev.ID, ev.Cursor, ev.Action, ev.PositionMs = fmt.Sprint("r", i+2), int64(i+2), action, int64(1000*(i+2))
		f.events = append(f.events, ev)
	}
	f.tail = 4
	if e := b.journalStep(ctx, &st, active); e != nil || len(active) != 0 {
		t.Fatal(e)
	}
	// The first sighting after the restart re-announces the session; later ones are progress.
	want := "[/Sessions/Playing item ms 1e+07 false true /Sessions/Playing/Progress item ms 2e+07 false true /Sessions/Playing/Progress item ms 3e+07 false true /Sessions/Playing/Stopped item ms 4e+07 false true]"
	if fmt.Sprint(f.player) != want {
		t.Fatal(f.player)
	}
	for _, id := range f.sessions {
		if id != f.sessions[0] || id == "s" {
			t.Fatal("session id changed or leaked", f.sessions)
		}
	}
}
