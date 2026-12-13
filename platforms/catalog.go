package main

import (
	"cmp"
	"context"
	"encoding/json"
	"fmt"
	"slices"
	"strconv"
	"strings"
	"time"

	pb "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
)

// The rex token is confined to this worker. Only fields in this projection can
// cross the plugin boundary. Missing library grants always yield an empty set.
func (a *App) libraries(ctx context.Context, requested []string) ([]*pb.Library, error) {
	if len(a.Libraries) == 0 {
		return nil, nil
	}
	var res struct {
		MediaContainer struct {
			Directory []struct{ Key, Type, Title string }
		}
	}
	if err := a.w.get(ctx, "/library/sections", &res); err != nil {
		return nil, err
	}
	var list []*pb.Library
	for _, d := range res.MediaContainer.Directory {
		if !slices.Contains(a.Libraries, d.Key) || (len(requested) > 0 && !slices.Contains(requested, d.Key)) {
			continue
		}
		kind := d.Type
		if kind == "show" {
			kind = "tv"
		}
		if kind == "movie" || kind == "tv" {
			list = append(list, &pb.Library{Id: d.Key, Name: d.Title, MediaType: kind})
		}
	}
	return list, nil
}

type record struct {
	RatingKey, Title, Summary, ContentRating, Thumb, Art string
	Year                                                 int32
	Rating                                               float64
	Duration, AddedAt                                    int64
	Genre                                                []struct{ Tag string }
	// rex sends a local string "guid" and can also send a provider array
	// "Guid". Keep both exact matches ahead of encoding/json's case folding.
	Identity string                `json:"guid"`
	Guid     []struct{ ID string } `json:"Guid"`
	Media    []struct {
		Height int32
		Part   []struct {
			ID        json.Number
			Key       string
			Size      int64
			Container string
		}
	}
}

func (r record) item(l *pb.Library) *pb.CatalogMediaItem {
	item := &pb.CatalogMediaItem{MediaId: r.RatingKey, LibraryId: l.Id, MediaType: l.MediaType, Title: r.Title, Year: r.Year, Overview: r.Summary, RuntimeMinutes: int32(r.Duration / 60000), Rating: r.Rating, ContentRating: r.ContentRating}
	if r.AddedAt > 0 {
		item.AddedAt = time.Unix(r.AddedAt, 0).UTC().Format(time.RFC3339)
	}
	for _, g := range r.Genre {
		item.Genres = append(item.Genres, g.Tag)
	}
	for _, g := range r.Guid {
		if id, ok := strings.CutPrefix(g.ID, "tmdb://"); ok {
			item.ExternalProvider = "tmdb"
			item.ExternalId = id
		}
	}
	return item
}
func (a *App) each(ctx context.Context, ids []string, visit func(*pb.Library, record)) error {
	libraries, e := a.libraries(ctx, ids)
	if e != nil {
		return e
	}
	for _, l := range libraries {
		start := 0
		for {
			var res struct {
				MediaContainer struct {
					Metadata  []record
					TotalSize int
				}
			}
			path := fmt.Sprintf("/library/sections/%s/all?includeGuids=1&X-Plex-Container-Start=%d&X-Plex-Container-Size=100", l.Id, start)
			// A TV section lists shows by default. Only the scanner needs its playable leaves.
			if a.Kind == "projection" && l.MediaType == "tv" {
				path += "&type=4"
			}
			if e := a.w.get(ctx, path, &res); e != nil {
				return e
			}
			page := res.MediaContainer
			for _, r := range page.Metadata {
				visit(l, r)
			}
			start += len(page.Metadata)
			if start >= page.TotalSize {
				break
			}
			if len(page.Metadata) == 0 || start > 50000 {
				return offline
			}
		}
	}
	return nil
}
func (h *host) ListLibraries(ctx context.Context, q *pb.ListLibrariesRequest) (*pb.ListLibrariesResponse, error) {
	if q.UserId != "" {
		return nil, denied
	}
	list, e := h.app.libraries(ctx, nil)
	return &pb.ListLibrariesResponse{Libraries: list}, e
}
func (h *host) CheckMediaPresence(ctx context.Context, q *pb.CheckMediaPresenceRequest) (*pb.CheckMediaPresenceResponse, error) {
	if q.Provider != "tmdb" || len(q.Ids) > 100 {
		return nil, invalid
	}
	res := &pb.CheckMediaPresenceResponse{}
	err := h.app.each(ctx, nil, func(l *pb.Library, r record) {
		m := r.item(l)
		if m.MediaType == q.MediaType && m.ExternalId != "" && slices.Contains(q.Ids, m.ExternalId) {
			res.Present = append(res.Present, &pb.MediaPresence{MediaId: r.RatingKey, ExternalId: m.ExternalId, LibraryId: l.Id, Title: r.Title})
		}
	})
	return res, err
}
func (h *host) GetCatalogStats(ctx context.Context, q *pb.GetCatalogStatsRequest) (*pb.GetCatalogStatsResponse, error) {
	res := &pb.GetCatalogStatsResponse{}
	kinds := map[string]*pb.CatalogTypeCount{}
	libs := map[string]*pb.CatalogLibraryCount{}
	e := h.app.each(ctx, q.LibraryIds, func(l *pb.Library, _ record) {
		if kinds[l.MediaType] == nil {
			kinds[l.MediaType] = &pb.CatalogTypeCount{MediaType: l.MediaType}
			res.MediaTypeCounts = append(res.MediaTypeCounts, kinds[l.MediaType])
		}
		if libs[l.Id] == nil {
			libs[l.Id] = &pb.CatalogLibraryCount{LibraryId: l.Id, LibraryName: l.Name, MediaType: l.MediaType}
			res.LibraryCounts = append(res.LibraryCounts, libs[l.Id])
		}
		libs[l.Id].Count++
		kinds[l.MediaType].Count++
		res.TotalItems++
	})
	return res, e
}
func (h *host) ListLibraryMedia(ctx context.Context, q *pb.ListLibraryMediaRequest) (*pb.ListLibraryMediaResponse, error) {
	offset := 0
	if q.PageToken != "" {
		n, e := strconv.Atoi(q.PageToken)
		if e != nil || n < 0 {
			return nil, invalid
		}
		offset = n
	}
	if !slices.Contains([]string{"", "title", "year", "added_at", "runtime", "rating"}, q.Sort) {
		return nil, invalid
	}
	var items []*pb.CatalogMediaItem
	e := h.app.each(ctx, q.LibraryIds, func(l *pb.Library, r record) {
		if len(q.MediaTypes) > 0 && !slices.Contains(q.MediaTypes, l.MediaType) {
			return
		}
		if !strings.Contains(strings.ToLower(r.Title), strings.ToLower(q.Query)) || r.Year < q.YearMin || (q.YearMax > 0 && r.Year > q.YearMax) {
			return
		}
		item := r.item(l)
		if q.Genre != "" && !slices.Contains(item.Genres, q.Genre) {
			return
		}
		if slices.Contains(h.app.Callbacks, "ResolveCatalogImageURLs") {
			item.PosterUrl = r.Thumb
			item.BackdropUrl = r.Art
		}
		items = append(items, item)
	})
	if e != nil {
		return nil, e
	}
	slices.SortFunc(items, func(a, b *pb.CatalogMediaItem) int {
		var n int
		switch q.Sort {
		case "year":
			n = cmp.Compare(a.Year, b.Year)
		case "rating":
			n = cmp.Compare(a.Rating, b.Rating)
		case "runtime":
			n = cmp.Compare(a.RuntimeMinutes, b.RuntimeMinutes)
		case "added_at":
			n = cmp.Compare(a.AddedAt, b.AddedAt)
		default:
			n = cmp.Compare(a.Title, b.Title)
		}
		if n == 0 {
			n = cmp.Compare(a.MediaId, b.MediaId)
		}
		if q.Descending {
			return -n
		}
		return n
	})
	count := len(items)
	if offset > count {
		return nil, invalid
	}
	size := int(q.PageSize)
	if size <= 0 {
		size = 50
	}
	end := min(count, offset+min(200, size))
	res := &pb.ListLibraryMediaResponse{Items: items[offset:end], TotalCount: int32(count)}
	if end < count {
		res.NextPageToken = strconv.Itoa(end)
	}
	return res, nil
}
