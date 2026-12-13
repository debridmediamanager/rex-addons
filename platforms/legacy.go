package main

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"strconv"
	"strings"
)

// Stremio's older transport puts a standard (not URL-safe) base64 JSON-RPC
// envelope in b. It has no player, library or child-catalog RPCs.
func (a *App) legacy(ctx context.Context, c Call) (any, error) {
	var r resource
	if decode(c.Args, &r) != nil {
		return nil, invalid
	}
	if c.Op != "manifest" && (r.Type == "" || r.ID == "") {
		return nil, invalid
	}
	query := object{}
	opts := object{"query": query}
	var rpc string
	switch c.Op {
	case "manifest":
		rpc = "meta"
	case "catalog":
		rpc = "meta.find"
		query["type"] = r.Type
		if g := r.Extra["genre"]; g != "" {
			query["genre"] = g
		}
		var n uint64
		if value := r.Extra["skip"]; value != "" {
			var e error
			n, e = strconv.ParseUint(value, 10, 32)
			if e != nil {
				return nil, invalid
			}
		}
		opts["skip"] = n
		opts["limit"] = 100
		opts["sort"] = nil
		if r.ID != "top" {
			opts["sort"] = object{r.ID: -1, "popularity": -1}
		}
	case "meta", "stream":
		p := strings.Split(r.ID, ":")
		switch {
		case strings.HasPrefix(p[0], "tt"):
			query["imdb_id"] = p[0]
			if len(p) == 3 {
				season, e := strconv.ParseUint(p[1], 10, 16)
				if e != nil {
					return nil, invalid
				}
				episode, e := strconv.ParseUint(p[2], 10, 16)
				if e != nil {
					return nil, invalid
				}
				query["season"] = season
				query["episode"] = episode
			}
		case strings.HasPrefix(p[0], "UC"):
			query["yt_id"] = p[0]
			if len(p) == 2 {
				query["video_id"] = p[1]
			}
		case len(p) == 2 || len(p) == 3:
			query[p[0]] = p[1]
			if len(p) == 3 {
				query["video_id"] = p[2]
			}
		default:
			return nil, invalid
		}
		rpc = "meta.get"
		if c.Op == "stream" {
			rpc = "stream.find"
			query["type"] = r.Type
		}
	case "subtitles":
		rpc = "subtitles.find"
		query["itemHash"] = strings.ReplaceAll(r.ID, ":", " ")
		for _, k := range []string{"videoHash", "videoSize", "filename"} {
			if s := r.Extra[k]; s != "" {
				query[k] = s
				if k == "videoSize" {
					n, e := strconv.ParseUint(s, 10, 64)
					if e != nil {
						return nil, invalid
					}
					query[k] = n
				}
			}
		}
	default:
		return nil, invalid
	}
	params := []any{nil, opts}
	if c.Op == "manifest" {
		params = []any{}
	}
	request, _ := json.Marshal(struct {
		Params   []any  `json:"params"`
		Method   string `json:"method"`
		ID       int    `json:"id"`
		Protocol string `json:"jsonrpc"`
	}{params, rpc, 1, "2.0"})
	data, _, e := httpCall(ctx, "GET", a.URL+"/q.json?b="+base64.StdEncoding.EncodeToString(request), nil, nil)
	var response struct{ Result raw }
	if e != nil || json.Unmarshal(data, &response) != nil || response.Result == nil {
		return nil, offline
	}
	switch c.Op {
	case "manifest":
		return response.Result, nil
	case "subtitles":
		var subs struct{ All raw }
		if json.Unmarshal(response.Result, &subs) != nil || subs.All == nil {
			return nil, offline
		}
		return object{"subtitles": subs.All}, nil
	default:
		return object{map[string]string{"stream": "streams", "meta": "meta", "catalog": "metas"}[c.Op]: response.Result}, nil
	}
}
