package main

import (
	"context"
	"encoding/json"
	"net/url"
	"regexp"
	"slices"
	"strconv"
	"strings"
)

// Media server routes are literal method/path grants. A caller supplies only
// the query and body. Headers, origin and server identity belong to the operator.
var route = regexp.MustCompile("^(GET|POST|PUT|DELETE|PATCH) (/[A-Za-z0-9._~/-]+)$")

func (a *App) media(ctx context.Context, c Call) (any, error) {
	m := route.FindStringSubmatch(c.Op)
	if m == nil || strings.Contains(m[2], "..") || strings.Contains(m[2], "//") {
		return nil, invalid
	}
	var args struct {
		Query       map[string]string
		Body        raw
		Data        []byte
		ContentType string
	}
	if e := decode(c.Args, &args); e != nil {
		return nil, e
	}
	query := url.Values{}
	for k, v := range args.Query {
		switch strings.ToLower(k) {
		case "api_key", "x-emby-token", "access_token":
			return nil, invalid
		}
		query.Set(k, v)
	}
	path := m[2]
	if len(query) > 0 {
		path += "?" + query.Encode()
	}
	headers := map[string]string{"Accept": "application/json", "Content-Type": "application/json"}
	auth := "MediaBrowser Client=\"rex-addons\", Device=\"rex\", DeviceId=\"rex-" + a.id + "\", Version=\"1\""
	if a.Kind == "emby" {
		headers["X-Emby-Token"] = a.Token
	} else {
		auth += ", Token=\"" + a.Token + "\""
	}
	headers["Authorization"] = auth
	body := []byte(args.Body)
	if args.Data != nil {
		if len(body) > 0 || args.ContentType == "" {
			return nil, invalid
		}
		headers["Content-Type"] = args.ContentType
		body = args.Data
	}
	data, mime, err := httpCall(ctx, m[1], a.URL+path, headers, body)
	if err != nil {
		return nil, err
	}
	if len(data) == 0 {
		return object{"ok": true}, nil
	}
	if json.Valid(data) {
		return raw(data), nil
	}
	return object{"data": data, "contentType": mime}, nil
}

type resource struct {
	Type, ID string
	Extra    map[string]string
	VideoIDs []string
}
type descriptor struct {
	ID                      string
	Types, IDPrefixes       []string
	Resources               []raw
	Catalogs, AddonCatalogs []struct {
		Type, ID      string
		ExtraRequired []string
		Extra         []struct {
			Name       string
			IsRequired bool
		}
	}
}

func (d descriptor) accepts(op string, r resource) bool {
	if op == "catalog" || op == "addon_catalog" {
		catalogs := d.Catalogs
		if op == "addon_catalog" {
			catalogs = d.AddonCatalogs
		}
		for _, c := range catalogs {
			if c.ID != r.ID || c.Type != r.Type {
				continue
			}
			for _, name := range c.ExtraRequired {
				if r.Extra[name] == "" {
					return false
				}
			}
			for _, extra := range c.Extra {
				if extra.IsRequired && r.Extra[extra.Name] == "" {
					return false
				}
			}
			return true
		}
		return false
	}
	for _, entry := range d.Resources {
		var decl struct {
			Name              string
			Types, IDPrefixes []string
		}
		if json.Unmarshal(entry, &decl.Name) != nil && json.Unmarshal(entry, &decl) != nil {
			continue
		}
		if decl.Name != op {
			continue
		}
		if decl.Types == nil {
			decl.Types = d.Types
		}
		if decl.IDPrefixes == nil {
			decl.IDPrefixes = d.IDPrefixes
		}
		if len(decl.Types) > 0 && !slices.Contains(decl.Types, r.Type) {
			continue
		}
		if len(decl.IDPrefixes) == 0 {
			return true
		}
		for _, p := range decl.IDPrefixes {
			if strings.HasPrefix(r.ID, p) {
				return true
			}
		}
	}
	return false
}
func segment(s string) bool {
	return s != "" && s != ".." && s != "." && !strings.ContainsAny(s, "\\\x00")
}
func (a *App) stremio(ctx context.Context, c Call) (any, error) {
	switch c.Op {
	case "manifest", "catalog", "addon_catalog", "meta", "stream", "subtitles", "player", "library":
	default:
		return nil, invalid
	}
	data, _, err := httpCall(ctx, "GET", a.URL, nil, nil)
	var d descriptor
	if err != nil || json.Unmarshal(data, &d) != nil || d.ID == "" {
		return nil, offline
	}
	if c.Op == "manifest" {
		return raw(data), nil
	}
	var r resource
	if decode(c.Args, &r) != nil || !segment(r.Type) || !segment(r.ID) || !d.accepts(c.Op, r) {
		return nil, invalid
	}
	root := strings.TrimSuffix(a.URL, "manifest.json") + c.Op + "/" + url.PathEscape(r.Type) + "/" + url.PathEscape(r.ID)
	params := url.Values{}
	for k, v := range r.Extra {
		params.Set(k, v)
	}
	event := c.Op == "player" || c.Op == "library"
	if !event && len(r.VideoIDs) > 0 {
		return nil, invalid
	}
	if c.Op == "player" {
		if !slices.Contains([]string{"start", "pause", "stop"}, params.Get("action")) || len(r.VideoIDs) > 0 {
			return nil, invalid
		}
		for _, key := range []string{"currentTime", "duration"} {
			if _, e := strconv.ParseUint(params.Get(key), 10, 63); e != nil {
				return nil, invalid
			}
		}
	}
	if c.Op == "library" {
		switch params.Get("action") {
		case "watched", "unwatched":
		case "libraryAdd", "libraryRemove":
			if len(r.VideoIDs) > 0 {
				return nil, invalid
			}
		default:
			return nil, invalid
		}
		if params.Has("videoId") || len(r.VideoIDs) > 10000 {
			return nil, invalid
		}
		for _, v := range r.VideoIDs {
			if v == "" || strings.Contains(v, ",") {
				return nil, invalid
			}
		}
	}
	sent := 0
	for {
		if len(r.VideoIDs) > 0 {
			n := min(100, len(r.VideoIDs))
			params.Set("videoId", strings.Join(r.VideoIDs[:n], ","))
			r.VideoIDs = r.VideoIDs[n:]
		}
		address := root
		if len(params) > 0 {
			address += "/" + strings.ReplaceAll(params.Encode(), "+", "%20")
		}
		data, _, err = httpCall(ctx, "GET", address+".json", nil, nil)
		if err != nil {
			return nil, err
		}
		if !event {
			if !json.Valid(data) {
				return nil, offline
			}
			return raw(data), nil
		}
		sent++
		if len(r.VideoIDs) == 0 {
			return object{"sent": sent}, nil
		}
	}
}
