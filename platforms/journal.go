package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net/http"
	"strconv"
	"strings"
	"time"
)

// The rex extension journal replaces session polling for an installation that
// sets watch.journalToken. It never falls back to polling: a revoked or broken
// grant is surfaced in the installation's local events instead.

var gone = errors.New("journal cursor gone")

type journalState struct {
	// Started is false until rex has told us its tail; Cursor 0 is then a real position.
	Started bool
	Cursor  int64
	// Pending is the event booked before its delivery. If it survives a restart the
	// delivery may or may not have happened, so it is recorded as uncertain, never re-sent.
	Pending *journalPending `json:",omitempty"`
}
type journalPending struct {
	ID, Action string
	Cursor     int64
}
type journalEvent struct {
	Paused     bool   `json:"paused"`
	ID         string `json:"id"`
	Cursor     int64  `json:"cursor"`
	Viewer     string `json:"viewer"`
	Section    string `json:"section"`
	RatingKey  string `json:"ratingKey"`
	Session    string `json:"session"`
	Action     string `json:"action"`
	PositionMs int64  `json:"positionMs"`
	DurationMs int64  `json:"durationMs"`
	File       string `json:"file"`
}
type journalPage struct {
	Next   *int64         `json:"next"`
	Events []journalEvent `json:"events"`
}

func validJournalToken(s string) bool {
	if len(s) < 16 || len(s) > 512 {
		return false
	}
	for _, c := range s {
		if c <= ' ' || c > '~' {
			return false
		}
	}
	return true
}

func (a *App) fetchJournal(ctx context.Context, st journalState) (journalPage, error) {
	address := strings.TrimRight(a.w.rex.URL, "/") + "/rex/extensions/events"
	if st.Started {
		address += "?after=" + strconv.FormatInt(st.Cursor, 10)
	}
	var page journalPage
	ctx, cancel := context.WithTimeout(ctx, 50*time.Second)
	defer cancel()
	r, e := http.NewRequestWithContext(ctx, "GET", address, nil)
	if e != nil {
		return page, invalid
	}
	r.Header.Set("Accept", "application/json")
	r.Header.Set("Authorization", "Bearer "+a.Watch.JournalToken)
	r.Header.Set("User-Agent", "rex-platforms/1")
	res, e := client.Do(r)
	if e != nil {
		return page, offline
	}
	defer res.Body.Close()
	switch {
	case res.StatusCode == http.StatusGone:
		return page, gone
	case res.StatusCode == 401 || res.StatusCode == 403 || res.StatusCode == 404:
		return page, denied
	case res.StatusCode != 200:
		return page, offline
	}
	data, e := io.ReadAll(io.LimitReader(res.Body, (10<<20)+1))
	if e != nil || len(data) > 10<<20 || json.Unmarshal(data, &page) != nil || page.Next == nil || *page.Next < 0 {
		return journalPage{}, offline
	}
	last := int64(-1)
	if st.Started {
		if *page.Next < st.Cursor {
			return journalPage{}, offline
		}
		last = st.Cursor
	}
	for _, ev := range page.Events {
		// Out-of-order or overreaching pages are rejected whole rather than half-applied.
		if ev.Cursor <= last || ev.Cursor > *page.Next {
			return journalPage{}, offline
		}
		last = ev.Cursor
	}
	return page, nil
}

// journalAction maps a rex journal action onto the vocabulary existing receivers
// already accept (start, pause, progress, stop). Empty means nothing to send.
func journalAction(action, state string) string {
	switch action {
	case "start", "resume":
		return "start"
	case "pause", "progress", "stop":
		return action
	case "seek":
		if state == "paused" {
			return "pause"
		}
		return "start"
	default: // watched and unwatched have no receiver yet
		return ""
	}
}

// A stable per-installation playback session, so a restart keeps the same id
// at the destination and the rex session id itself is not forwarded.
func (a *App) journalSession(ev journalEvent) string {
	h := sha256.Sum256([]byte(a.id + "\x00" + ev.Session + "\x00" + ev.RatingKey))
	return hex.EncodeToString(h[:16])
}

func failure(err error) string {
	switch err {
	case nil:
		return "delivered"
	case denied, invalid:
		return "failed" // rejected locally, nothing went out
	default:
		return "uncertain"
	}
}

// resumeJournal settles a delivery booked before the worker stopped.
func (a *App) resumeJournal() journalState {
	st := a.store.journal()
	if p := st.Pending; p != nil {
		st.Cursor = max(st.Cursor, p.Cursor)
		st.Pending = nil
		a.store.commitJournal(st, "playback", object{"action": p.Action, "success": false, "status": "uncertain", "eventId": p.ID, "reason": "interrupted"})
	}
	return st
}

// journalStep reads one page and delivers it. It returns the error of the read.
func (a *App) journalStep(ctx context.Context, st *journalState, active map[string]tracked) error {
	page, err := a.fetchJournal(ctx, *st)
	if err == gone {
		lost := st.Cursor
		st.Started, st.Cursor = false, 0
		clear(active) // their stops may be among the lost events
		a.store.commitJournal(*st, "journal", object{"status": "gap", "cursor": lost})
		return err
	}
	if err != nil {
		return err
	}
	if !st.Started {
		// Like session polling, never replay what happened before the worker joined.
		st.Started, st.Cursor = true, *page.Next
		return a.store.commitJournal(*st, "", nil)
	}
	start := st.Cursor
	for _, ev := range page.Events {
		if e := a.journalDeliver(ctx, st, active, ev); e != nil {
			return e
		}
	}
	st.Cursor = max(st.Cursor, *page.Next)
	if st.Cursor != start && a.store.journal().Cursor != st.Cursor {
		return a.store.commitJournal(*st, "", nil)
	}
	return nil
}

func (a *App) journalDeliver(ctx context.Context, st *journalState, active map[string]tracked, ev journalEvent) error {
	// A stopping worker leaves the rest of the page for the next run.
	if e := ctx.Err(); e != nil {
		return e
	}
	if ev.Viewer != a.Watch.User || ev.ID == "" || ev.Session == "" || ev.RatingKey == "" {
		st.Cursor = ev.Cursor
		return nil
	}
	key := ev.Session + "/" + ev.RatingKey
	t, ok := active[key]
	if ev.Action == "stop" {
		delete(active, key)
	}
	library := ev.Action == "watched" || ev.Action == "unwatched"
	if library && (a.Kind != "stremio" || !a.can("library")) {
		st.Cursor = ev.Cursor
		return nil
	}
	if !ok {
		// A session that began before a restart is picked up again, its stop included,
		// under the same derived session id.
		s := session{RatingKey: ev.RatingKey}
		if ev.File != "" {
			s.Media = make([]struct{ Part []struct{ File string } }, 1)
			s.Media[0].Part = []struct{ File string }{{File: ev.File}}
		}
		mctx, cancel := context.WithTimeout(ctx, 30*time.Second)
		m, found := a.mapping(mctx, s)
		cancel()
		if !found {
			st.Cursor = ev.Cursor
			return nil
		}
		t = tracked{Mapping: m, token: a.journalSession(ev)}
		// A continuation after restart is a progress update to the original session.
		if ev.Action != "start" {
			t.state = "playing"
		}
	}
	if ev.Action == "seek" && ev.Paused {
		t.state = "paused"
	}
	action := journalAction(ev.Action, t.state)
	if library {
		action = ev.Action
	}
	t.position, t.duration, t.changed = ev.PositionMs, ev.DurationMs, time.Now()
	if action == "" || (a.Kind == "stremio" && action == "progress") {
		if ev.Action != "stop" {
			active[key] = t
		}
		st.Cursor = ev.Cursor
		return nil
	}
	// Book the attempt before sending, so a crash cannot lead to a blind re-send.
	booked := *st
	booked.Pending = &journalPending{ID: ev.ID, Action: action, Cursor: ev.Cursor}
	if e := a.store.commitJournal(booked, "", nil); e != nil {
		return e // nothing sent; the event is read again next time
	}
	cctx, cancel := context.WithTimeout(ctx, 50*time.Second)
	var err error
	if library {
		args, _ := json.Marshal(resource{ID: t.ID, Type: t.Type, Extra: map[string]string{"action": action}})
		_, err = a.call(cctx, Call{Op: "library", Args: args})
	} else {
		_, err = a.send(cctx, t, action, ev.ID)
	}
	cancel()
	st.Cursor, st.Pending = ev.Cursor, nil
	err = a.store.commitJournal(*st, "playback", object{"action": action, "rexAction": ev.Action, "success": err == nil, "status": failure(err), "eventId": ev.ID, "positionMs": t.position})
	if action == "pause" {
		t.state = "paused"
	} else if action == "start" || t.state == "" {
		t.state = "playing"
	}
	if ev.Action != "stop" && !library {
		active[key] = t
	}
	return err
}

func (a *App) journal() {
	st := a.resumeJournal()
	active := map[string]tracked{}
	var last error
	t := time.NewTicker(time.Second)
	defer t.Stop()
	for {
		select {
		case <-a.w.ctx.Done():
			return
		case <-t.C:
			err := a.journalStep(a.w.ctx, &st, active)
			if a.w.ctx.Err() != nil {
				return
			}
			if err == gone {
				err = nil
			}
			// Report each change of read failure once, and the recovery.
			if err != last {
				if err != nil {
					a.store.record("journal", object{"status": "unavailable", "error": err.Error()})
				} else {
					a.store.record("journal", object{"status": "recovered"})
				}
				last = err
			}
		}
	}
}
