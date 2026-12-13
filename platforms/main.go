// rex-platforms is an optional worker for the local rex-addons management API.
// Only an operator-owned file can name upstream servers and native programs.
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"path/filepath"
	"regexp"
	"slices"
	"sort"
	"strings"
	"sync"
	"syscall"
	"time"
)

type object = map[string]any
type raw = json.RawMessage
type Config struct {
	Rex           Server
	Installations map[string]Install
}
type Server struct{ URL, Token string }
type Install struct {
	Markers                         *MarkerBridge
	Kind, URL, Token                string
	Allow                           []string
	Binary, SHA256, Plugin, Version string
	Trusted                         bool
	Sandbox                         *Sandbox
	Configure                       raw
	Callbacks                       []string
	Peers                           []string
	Libraries                       []string
	QuotaBytes                      int64
	Jobs                            []Job
	Watch                           *Watch
}
type Call struct {
	Op   string
	Args raw
}
type Job struct {
	Call
	Seconds int
}
type Worker struct {
	pool leases
	ctx  context.Context
	root string
	rex  Server
	apps map[string]*App
	ids  []string
	wg   sync.WaitGroup
}
type App struct {
	Install
	id      string
	w       *Worker
	lock    sync.Mutex
	silo    *Silo
	store   Store
	copyJob projection
}

var idPattern = regexp.MustCompile("^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,80}$")
var denied = errors.New("access not granted")
var invalid = errors.New("invalid request")
var offline = errors.New("upstream call failed")
var timeout = errors.New("operation timed out")
var conflict = errors.New("conflict")

func decode(data []byte, v any) error {
	d := json.NewDecoder(bytes.NewReader(data))
	d.DisallowUnknownFields()
	if d.Decode(v) != nil || d.Decode(&struct{}{}) != io.EOF {
		return invalid
	}
	return nil
}
func parseURL(s string) (*url.URL, error) {
	u, e := url.Parse(s)
	if e != nil || u.Hostname() == "" || u.User != nil || u.Fragment != "" || u.RawQuery != "" || (u.Scheme != "https" && u.Scheme != "http") {
		return nil, invalid
	}
	return u, nil
}
func newWorker(ctx context.Context, c Config, root string) (*Worker, error) {
	w := &Worker{ctx: ctx, root: root, rex: c.Rex, apps: map[string]*App{}}
	if c.Rex.URL != "" {
		if _, e := parseURL(c.Rex.URL); e != nil || c.Rex.Token == "" {
			return nil, errors.New("invalid rex settings")
		}
	}
	for id, i := range c.Installations {
		if !idPattern.MatchString(id) {
			return nil, invalid
		}
		i.URL = strings.TrimRight(i.URL, "/")
		if m := i.Markers; m != nil && (i.Kind != "projection" || m.Token == "" || !idPattern.MatchString(m.Jellyfin) || !strings.HasPrefix(m.Mount, "/") || strings.Contains(m.Mount, "..")) {
			return nil, invalid
		}
		switch i.Kind {
		case "projection":
			if c.Rex.URL == "" || i.QuotaBytes <= 0 || len(i.Libraries) == 0 {
				return nil, invalid
			}
		case "silo":
			if _, err := i.siloMode(); err != nil || !filepath.IsAbs(i.Binary) || len(i.SHA256) != 64 || i.Plugin == "" || i.Version == "" {
				return nil, invalid
			}
		case "jellyfin", "emby", "stremio", "stremio-legacy":
			if _, e := parseURL(i.URL); e != nil {
				return nil, invalid
			}
			if i.Kind == "stremio" {
				if !strings.HasSuffix(i.URL, "/manifest.json") {
					return nil, invalid
				}
			} else if i.Kind != "stremio-legacy" && i.Token == "" {
				return nil, invalid
			}
		default:
			return nil, invalid
		}
		a := &App{Install: i, w: w, id: id}
		if err := a.store.load(filepath.Join(root, id+".json"), i.Kind+":"+i.Plugin); err != nil {
			return nil, fmt.Errorf("cannot open state for %s", id)
		}
		for _, j := range i.Jobs {
			if j.Seconds < 10 || j.Seconds > 86400*30 || !a.can(j.Op) || i.Kind == "projection" {
				return nil, invalid
			}
		}
		if i.Watch != nil && !a.validWatch() {
			return nil, errors.New("invalid watch mapping")
		}
		w.ids = append(w.ids, id)
		w.apps[id] = a
	}
	// A callback cycle could block two plugins configuring each other.
	visiting, done := map[string]bool{}, map[string]bool{}
	var valid func(string) bool
	valid = func(id string) bool {
		if done[id] {
			return true
		}
		if visiting[id] || w.apps[id] == nil {
			return false
		}
		visiting[id] = true
		for _, peer := range w.apps[id].Peers {
			if !valid(peer) {
				return false
			}
		}
		done[id] = true
		return true
	}
	for _, id := range w.ids {
		if !valid(id) {
			return nil, errors.New("invalid or cyclic peer grants")
		}
	}
	sort.Strings(w.ids)
	return w, nil
}
func (a *App) can(op string) bool { return slices.Contains(a.Allow, op) }
func (a *App) call(ctx context.Context, c Call) (any, error) {
	if !a.can(c.Op) {
		return nil, denied
	}
	if len(c.Args) == 0 {
		c.Args = raw("{}")
	}
	switch c.Op {
	case "events":
		return a.store.events(), nil
	case "restart":
		if a.Kind != "silo" {
			return nil, invalid
		}
		a.stop()
		return a.invoke(ctx, Call{Op: "manifest"})
	}
	switch a.Kind {
	case "projection":
		return a.project(ctx, c)
	case "stremio-legacy":
		return a.legacy(ctx, c)
	case "stremio":
		return a.stremio(ctx, c)
	case "silo":
		if c.Op == "poll" || c.Op == "ack" {
			return a.scan(ctx, c)
		}
		return a.invoke(ctx, c)
	default:
		return a.media(ctx, c)
	}
}
func (w *Worker) dispatch(ctx context.Context, id string, c Call) (any, error) {
	if id == "" {
		list := []object{}
		for _, key := range w.ids {
			a := w.apps[key]
			list = append(list, object{"id": key, "kind": a.Kind, "allow": a.Allow, "callbacks": a.Callbacks, "jobs": len(a.Jobs), "watch": a.Watch != nil})
		}
		return object{"installations": list, "siloMethods": methods()}, nil
	}
	a := w.apps[id]
	if a == nil {
		return nil, denied
	}
	return a.call(ctx, c)
}
func (w *Worker) serve(conn net.Conn) {
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(60 * time.Second))
	ctx, cancel := context.WithTimeout(w.ctx, 55*time.Second)
	defer cancel()
	var req struct {
		Installation string
		Request      Call
	}
	data, err := io.ReadAll(io.LimitReader(conn, 2<<20))
	var body any
	if err != nil || decode(data, &req) != nil {
		err = invalid
	} else {
		body, err = w.dispatch(ctx, req.Installation, req.Request)
	}
	code := 200
	if err != nil {
		switch err {
		case denied:
			code = 403
		case invalid:
			code = 400
		case conflict:
			code = 409
		case timeout:
			code = 504
		default:
			code = 502
			err = offline
		}
		body = object{"error": err.Error()}
	}
	out, e := json.Marshal(object{"status": code, "body": body})
	if e != nil || len(out) > 16<<20 {
		out = []byte("{\"status\":502,\"body\":{\"error\":\"invalid or oversized result\"}}")
	}
	conn.Write(out)
}
func (w *Worker) background(fn func()) {
	w.wg.Add(1)
	go func() { defer w.wg.Done(); fn() }()
}
func (w *Worker) start() {
	for _, a := range w.apps {
		if a.Watch != nil && a.Watch.JournalToken != "" {
			w.background(a.journal)
		} else if a.Watch != nil {
			w.background(a.watch)
		}
		for n, j := range a.Jobs {
			w.background(func() {
				t := time.NewTicker(time.Duration(j.Seconds) * time.Second)
				defer t.Stop()
				for {
					select {
					case <-w.ctx.Done():
						return
					case <-t.C:
						ctx, cancel := context.WithTimeout(w.ctx, 50*time.Second)
						_, err := a.call(ctx, j.Call)
						cancel()
						a.store.record("job", object{"index": n, "success": err == nil})
					}
				}
			})
		}
	}
}
func main() {
	conf := flag.String("config", "", "operator configuration file")
	dir := flag.String("data", "", "private worker directory")
	flag.Parse()
	if *dir == "" || *conf == "" {
		flag.Usage()
		os.Exit(2)
	}
	syscall.Umask(0077)
	info, err := os.Stat(*conf)
	if err != nil || info.Mode().Perm()&0077 != 0 {
		log.Fatal("use a private config file (0600)")
	}
	data, err := os.ReadFile(*conf)
	var c Config
	if err != nil || decode(data, &c) != nil {
		log.Fatal("invalid configuration")
	}
	root, err := filepath.Abs(*dir)
	if err != nil || os.MkdirAll(root, 0700) != nil {
		log.Fatal("cannot create data directory")
	}
	st, err := os.Stat(root)
	if err != nil || st.Mode().Perm()&0077 != 0 {
		log.Fatal("use a private data directory (0700)")
	}
	ctx, cancel := signal.NotifyContext(context.Background(), syscall.SIGTERM, os.Interrupt)
	defer cancel()
	lock, err := os.OpenFile(filepath.Join(root, "worker.lock"), os.O_CREATE|os.O_RDWR, 0600)
	if err != nil || syscall.Flock(int(lock.Fd()), syscall.LOCK_EX|syscall.LOCK_NB) != nil {
		log.Fatal("worker directory in use")
	}
	defer lock.Close()
	w, err := newWorker(ctx, c, root)
	if err != nil {
		log.Fatal(err)
	}
	socket := filepath.Join(root, "worker.sock")
	if st, e := os.Lstat(socket); e == nil && st.Mode()&os.ModeSocket != 0 {
		os.Remove(socket)
	}
	l, err := net.Listen("unix", socket)
	if err != nil {
		log.Fatal("cannot open worker socket")
	}
	go func() { <-ctx.Done(); l.Close() }()
	w.start()
	slots := make(chan struct{}, 32)
	for {
		conn, err := l.Accept()
		if err != nil {
			break
		}
		select {
		case slots <- struct{}{}:
			w.background(func() { defer func() { <-slots }(); w.serve(conn) })
		default:
			conn.Close()
		}
	}
	cancel()
	w.wg.Wait()
	if w.pool.server != nil {
		w.pool.server.Close()
	}
	for _, a := range w.apps {
		a.stop()
	}
}

// Disable redirects to avoid forwarding credentials and replaying mutations.
var client = &http.Client{Timeout: 30 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}

func httpCall(ctx context.Context, method, address string, headers map[string]string, body []byte) ([]byte, string, error) {
	r, e := http.NewRequestWithContext(ctx, method, address, bytes.NewReader(body))
	if e != nil {
		return nil, "", invalid
	}
	for k, v := range headers {
		r.Header.Set(k, v)
	}
	r.Header.Set("User-Agent", "rex-platforms/1")
	res, e := client.Do(r)
	if e != nil {
		return nil, "", offline
	}
	defer res.Body.Close()
	if res.StatusCode < 200 || res.StatusCode >= 300 {
		return nil, "", offline
	}
	data, e := io.ReadAll(io.LimitReader(res.Body, (10<<20)+1))
	if e != nil || len(data) > 10<<20 {
		return nil, "", offline
	}
	return data, res.Header.Get("Content-Type"), nil
}
