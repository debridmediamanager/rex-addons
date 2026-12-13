package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"net/url"
	"strconv"
	"strings"
	"time"
)

func nonce() string { var b [16]byte; rand.Read(b[:]); return hex.EncodeToString(b[:]) }

type Mapping struct{ Type, ID, MediaSource string }
type Watch struct {
	User   string
	Items  map[string]Mapping
	Source string
	// JournalToken opts this installation into rex's extension journal instead of session polling.
	JournalToken string
}
type session struct {
	SessionKey           any
	RatingKey            string
	ViewOffset, Duration int64
	User                 struct{ ID any }
	Player               struct{ State string }
	Media                []struct{ Part []struct{ File string } }
}
type tracked struct {
	Mapping
	token, state       string
	position, duration int64
	changed            time.Time
}

func (a *App) validWatch() bool {
	if a.w.rex.URL == "" || a.Watch.User == "" {
		return false
	}
	if len(a.Watch.Items) == 0 && a.Watch.Source == "" {
		return false
	}
	if a.Watch.JournalToken != "" && !validJournalToken(a.Watch.JournalToken) {
		return false
	}
	for k, m := range a.Watch.Items {
		if k == "" || m.ID == "" {
			return false
		}
	}
	switch a.Kind {
	case "silo":
		return a.Watch.Source == "" && a.can("EventConsumer.HandleEvent")
	case "stremio":
		return a.Watch.Source == "" && a.can("player")
	case "emby", "jellyfin":
		return (a.Watch.Source == "" || a.Watch.Source == "addon-"+a.Kind) && a.can("POST /Sessions/Playing") && a.can("POST /Sessions/Playing/Progress") && a.can("POST /Sessions/Playing/Stopped")
	default:
		return false
	}
}
func (w *Worker) get(ctx context.Context, path string, v any) error {
	data, _, e := httpCall(ctx, "GET", strings.TrimRight(w.rex.URL, "/")+path, map[string]string{"Accept": "application/json", "X-Plex-Token": w.rex.Token}, nil)
	if e != nil || json.Unmarshal(data, v) != nil {
		return offline
	}
	return nil
}
func (a *App) mapping(ctx context.Context, s session) (Mapping, bool) {
	if m, ok := a.Watch.Items[s.RatingKey]; ok {
		return m, true
	}
	if a.Watch.Source == "" || len(s.Media) != 1 || len(s.Media[0].Part) != 1 {
		return Mapping{}, false
	}
	var feed struct {
		Items []struct {
			ID, File, RatingKey string
			Deleted             bool
		}
	}
	if a.w.get(ctx, "/rex/feed/"+a.Watch.Source+"/items", &feed) != nil {
		return Mapping{}, false
	}
	for _, i := range feed.Items {
		if i.Deleted || i.RatingKey != s.RatingKey || i.File == "" || i.File != s.Media[0].Part[0].File {
			continue
		}
		parts := strings.Split(i.ID, ":")
		if len(parts) != 3 || parts[1] == "" {
			continue
		}
		source, e := url.PathUnescape(parts[2])
		if e == nil {
			return Mapping{ID: parts[1], MediaSource: source}, true
		}
	}
	return Mapping{}, false
}
func (a *App) notify(ctx context.Context, t tracked, action string) {
	sent, err := a.send(ctx, t, action, nonce())
	if sent {
		a.store.record("playback", object{"action": action, "success": err == nil, "positionMs": t.position})
	}
}

// send delivers one playback action; sent is false when the receiver takes no such action.
func (a *App) send(ctx context.Context, t tracked, action, eventID string) (sent bool, err error) {
	var c Call
	switch a.Kind {
	case "stremio":
		if action == "progress" {
			return false, nil
		}
		c.Op = "player"
		c.Args, _ = json.Marshal(resource{ID: t.ID, Type: t.Type, Extra: map[string]string{"action": action, "currentTime": strconv.FormatInt(t.position, 10), "duration": strconv.FormatInt(t.duration, 10)}})
	case "silo":
		c.Op = "EventConsumer.HandleEvent"
		c.Args, _ = json.Marshal(object{"eventId": eventID, "eventName": "rex.playback." + action, "payload": object{"id": t.ID, "type": t.Type, "positionMs": t.position, "durationMs": t.duration, "session": t.token}})
	default:
		c.Op = "POST /Sessions/Playing"
		if action == "stop" {
			c.Op += "/Stopped"
		} else if t.state != "" {
			c.Op += "/Progress"
		}
		c.Args, _ = json.Marshal(object{"body": object{"ItemId": t.ID, "MediaSourceId": t.MediaSource, "PlaySessionId": t.token, "PositionTicks": t.position * 10000, "IsPaused": action == "pause", "CanSeek": true, "PlayMethod": "DirectPlay"}})
	}
	_, err = a.call(ctx, c)
	return true, err
}

// Track observed user sessions, never HTTP reads. A failed poll cannot end a session.
// Do not replay sessions already active when the worker starts.
func (a *App) watch() {
	active := map[string]tracked{}
	existing := map[string]bool{}
	initial := true
	t := time.NewTicker(time.Second)
	defer t.Stop()
	for {
		select {
		case <-a.w.ctx.Done():
			return
		case now := <-t.C:
			var res struct {
				MediaContainer *struct {
					Metadata []session
					Size     int
				}
			}
			if a.w.get(a.w.ctx, "/status/sessions", &res) != nil || res.MediaContainer == nil || res.MediaContainer.Size != len(res.MediaContainer.Metadata) {
				continue
			}
			seen := map[string]bool{}
			for _, s := range res.MediaContainer.Metadata {
				if s.SessionKey == nil || s.User.ID == nil || fmt.Sprint(s.User.ID) != a.Watch.User {
					continue
				}
				key := fmt.Sprint(s.SessionKey) + "/" + s.RatingKey
				seen[key] = true
				if initial {
					existing[key] = true
				}
				if existing[key] || s.Player.State == "buffering" {
					continue
				}
				if s.Player.State != "playing" && s.Player.State != "paused" {
					continue
				}
				prev, ok := active[key]
				if !ok {
					m, found := a.mapping(a.w.ctx, s)
					if !found {
						continue
					}
					prev = tracked{Mapping: m, token: nonce()}
				}
				delta := s.ViewOffset - prev.position
				paused := s.Player.State == "paused"
				action := "start"
				if paused {
					action = "pause"
				}
				if prev.state == s.Player.State {
					if delta == 0 {
						continue
					}
					if !paused && delta > 0 && delta <= now.Sub(prev.changed).Milliseconds()+2000 {
						action = "progress"
					}
				}
				prev.position = s.ViewOffset
				prev.duration = s.Duration
				prev.changed = now
				a.notify(a.w.ctx, prev, action)
				prev.state = s.Player.State
				active[key] = prev
			}
			for key, v := range active {
				if !seen[key] {
					delete(active, key)
					a.notify(a.w.ctx, v, "stop")
				}
			}
			for key := range existing {
				if !seen[key] {
					delete(existing, key)
				}
			}
			initial = false
		}
	}
}
