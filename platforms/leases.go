package main

import (
	"context"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"sync"
	"time"

	pb "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
)

// Only exact paths from the approved catalog can be leased. Neither the rex
// credential nor a caller-selected URL can appear in the returned link.
type lease struct {
	path    string
	expires time.Time
	image   bool
}
type leases struct {
	mu      sync.Mutex
	server  *http.Server
	addr    string
	entries map[string]lease
}

func (w *Worker) grant(path string, expires time.Time, image bool) (string, error) {
	u, e := url.ParseRequestURI(path)
	if e != nil || u.Host != "" || u.Scheme != "" || strings.Contains(u.Path, "..") || u.RawQuery != "" {
		return "", invalid
	}
	if image {
		if !strings.HasPrefix(u.Path, "/library/metadata/") {
			return "", invalid
		}
	} else if !strings.HasPrefix(u.Path, "/library/parts/") {
		return "", invalid
	}
	pool := &w.pool
	pool.mu.Lock()
	defer pool.mu.Unlock()
	if pool.server == nil {
		l, e := net.Listen("tcp4", "127.0.0.1:0")
		if e != nil {
			return "", e
		}
		pool.server = &http.Server{Handler: http.HandlerFunc(w.serveLease), ReadHeaderTimeout: 5 * time.Second, IdleTimeout: 30 * time.Second}
		pool.entries = map[string]lease{}
		pool.addr = l.Addr().String()
		go pool.server.Serve(l)
	}
	for k, v := range pool.entries {
		if time.Now().After(v.expires) {
			delete(pool.entries, k)
		}
	}
	if len(pool.entries) >= 1024 {
		return "", denied
	}
	key := "/" + nonce()
	pool.entries[key] = lease{path, expires, image}
	return "http://" + pool.addr + key, nil
}
func (w *Worker) serveLease(out http.ResponseWriter, r *http.Request) {
	w.pool.mu.Lock()
	v, ok := w.pool.entries[r.URL.Path]
	w.pool.mu.Unlock()
	if !ok || r.Host != w.pool.addr || !time.Now().Before(v.expires) || (r.Method != "GET" && r.Method != "HEAD") {
		http.NotFound(out, r)
		return
	}
	ctx, cancel := context.WithDeadline(r.Context(), v.expires)
	defer cancel()
	req, e := http.NewRequestWithContext(ctx, r.Method, strings.TrimRight(w.rex.URL, "/")+v.path, nil)
	if e != nil {
		http.NotFound(out, r)
		return
	}
	req.Header.Set("X-Plex-Token", w.rex.Token)
	if value := r.Header.Get("Range"); value != "" {
		req.Header.Set("Range", value)
	}
	c := *client
	c.Timeout = 0
	res, e := c.Do(req)
	if e != nil {
		http.Error(out, "unavailable", 502)
		return
	}
	defer res.Body.Close()
	if res.StatusCode != 200 && res.StatusCode != 206 {
		http.NotFound(out, r)
		return
	}
	out.Header().Set("Cache-Control", "private, no-store")
	out.Header().Set("X-Content-Type-Options", "nosniff")
	out.Header().Set("Content-Security-Policy", "default-src 'none'; sandbox")
	out.Header().Set("Content-Type", "application/octet-stream")
	mime := res.Header.Get("Content-Type")
	if v.image && (mime == "image/jpeg" || mime == "image/png" || mime == "image/webp") || !v.image && (strings.HasPrefix(mime, "video/") || strings.HasPrefix(mime, "audio/")) {
		out.Header().Set("Content-Type", mime)
	}
	for _, k := range []string{"Content-Length", "Content-Range", "Accept-Ranges"} {
		if s := res.Header.Get(k); s != "" {
			out.Header().Set(k, s)
		}
	}
	out.WriteHeader(res.StatusCode)
	if r.Method == "GET" {
		io.Copy(out, res.Body)
	}
}
func (h *host) ResolveCatalogImageURLs(ctx context.Context, r *pb.ResolveCatalogImageURLsRequest) (*pb.ResolveCatalogImageURLsResponse, error) {
	if len(r.Paths) > 100 {
		return nil, invalid
	}
	wanted := map[string]bool{}
	for _, p := range r.Paths {
		if p != "" {
			wanted[p] = true
		}
	}
	available := map[string]bool{}
	e := h.app.each(ctx, nil, func(_ *pb.Library, item record) {
		for _, p := range []string{item.Thumb, item.Art} {
			if wanted[p] {
				available[p] = true
			}
		}
	})
	if e != nil {
		return nil, e
	}
	res := &pb.ResolveCatalogImageURLsResponse{Urls: map[string]string{}}
	for p := range available {
		if u, e := h.app.w.grant(p, time.Now().Add(5*time.Minute), true); e == nil {
			res.Urls[p] = u
		}
	}
	return res, nil
}
func (h *host) MintScopedStream(ctx context.Context, r *pb.MintScopedStreamRequest) (*pb.MintScopedStreamResponse, error) {
	// A direct file cannot enforce download prevention or watermarking.
	if !r.AllowDirectPlay || !r.AllowDownloads || r.DisableSeeking || r.WatermarkMode != "" || r.WatermarkText != "" || r.WatermarkLogoUrl != "" || r.MaxWatchMinutes < 0 || r.MaxResolutionHeight < 0 || r.MediaFileId <= 0 {
		return nil, denied
	}
	if r.PlayMethod != "" && r.PlayMethod != "direct" && r.PlayMethod != "auto" {
		return nil, denied
	}
	expires := time.Unix(r.ExpiresAtUnix, 0)
	now := time.Now()
	if !expires.After(now) {
		return nil, denied
	}
	if expires.After(now.Add(time.Hour)) {
		expires = now.Add(time.Hour)
	}
	if r.MaxWatchMinutes > 0 && r.MaxWatchMinutes < 60 {
		limit := now.Add(time.Duration(r.MaxWatchMinutes) * time.Minute)
		if expires.After(limit) {
			expires = limit
		}
	}
	var path string
	e := h.app.each(ctx, nil, func(_ *pb.Library, item record) {
		for _, m := range item.Media {
			if r.MaxResolutionHeight > 0 && (m.Height <= 0 || m.Height > r.MaxResolutionHeight) {
				continue
			}
			for _, p := range m.Part {
				if fmt.Sprint(p.ID) == strconv.FormatInt(r.MediaFileId, 10) {
					path = p.Key
				}
			}
		}
	})
	if e != nil || path == "" {
		return nil, denied
	}
	u, e := h.app.w.grant(path, expires, false)
	if e != nil {
		return nil, e
	}
	return &pb.MintScopedStreamResponse{StreamUrl: u, ExpiresAtUnix: expires.Unix(), PlayMethod: "direct"}, nil
}
