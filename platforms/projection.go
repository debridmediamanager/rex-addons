package main

import (
	"context"
	"encoding/xml"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"time"

	pb "github.com/Silo-Server/silo-plugin-sdk/pkg/pluginproto/silo/plugin/v1"
)

// A scanner that seeks in a local file needs an actual copy. The operator
// chooses each part. Only complete directories appear in the read-only mount.
type projection struct {
	mu     sync.Mutex
	cancel context.CancelFunc
	state  object
}
type movieFile struct {
	RatingKey string `json:"ratingKey"`
	Part      string `json:"part"`
	Title     string `json:"title"`
	Container string `json:"container"`
	Size      int64  `json:"size"`
	path      string
	summary   string
	year      int32
}

var digits = regexp.MustCompile("^[0-9]{1,19}$")
var videoExt = regexp.MustCompile("^(mkv|mp4|m4v|avi|ts|m2ts|webm|mov|mpg|mpeg|wmv)$")

func (a *App) project(ctx context.Context, c Call) (any, error) {
	p := &a.copyJob
	switch c.Op {
	case "cancel", "status":
		p.mu.Lock()
		defer p.mu.Unlock()
		if c.Op == "cancel" && p.cancel != nil {
			p.cancel()
		}
		if p.state == nil {
			return object{"state": "idle"}, nil
		}
		return p.state, nil
	case "importMarkers", "withdrawMarkers":
		return a.contribute(ctx, c)
	case "list", "stage":
	default:
		return nil, invalid
	}
	var q struct {
		RatingKey, Part, Query string
		Offset                 int
	}
	if decode(c.Args, &q) != nil || q.Offset < 0 {
		return nil, invalid
	}
	if c.Op == "stage" && (!digits.MatchString(q.RatingKey) || !digits.MatchString(q.Part)) {
		return nil, invalid
	}
	files := []movieFile{}
	total := 0
	err := a.each(ctx, nil, func(l *pb.Library, r record) {
		if !digits.MatchString(r.RatingKey) || (q.RatingKey != "" && q.RatingKey != r.RatingKey) || !strings.Contains(strings.ToLower(r.Title), strings.ToLower(q.Query)) {
			return
		}
		for index, m := range r.Media {
			if a.Markers != nil && (index != 0 || len(m.Part) != 1) {
				continue
			}
			for _, part := range m.Part {
				id := fmt.Sprint(part.ID)
				if !digits.MatchString(id) || (q.Part != "" && id != q.Part) || part.Size <= 0 || !videoExt.MatchString(part.Container) {
					continue
				}
				if total >= q.Offset && len(files) < 100 {
					files = append(files, movieFile{r.RatingKey, id, r.Title, part.Container, part.Size, part.Key, r.Summary, r.Year})
				}
				total++
			}
		}
	})
	if err != nil {
		return nil, err
	}
	if c.Op == "list" {
		return object{"files": files, "total": total}, nil
	}
	if total != 1 || len(files) != 1 {
		return nil, denied
	}
	f := files[0]
	if !strings.HasPrefix(f.path, "/library/parts/"+f.Part+"/") || strings.ContainsAny(f.path, "?#%\\") || strings.Contains(f.path, "..") {
		return nil, denied
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.cancel != nil {
		return nil, conflict
	}
	dir := filepath.Join(a.w.root, "media-"+a.id)
	if err := os.MkdirAll(dir, 0700); err != nil {
		return nil, offline
	}
	dest := filepath.Join(dir, f.RatingKey+"-"+f.Part)
	if _, err := os.Lstat(dest); !os.IsNotExist(err) {
		return nil, conflict
	}
	info, err := xml.Marshal(struct {
		XMLName xml.Name `xml:"movie"`
		Title   string   `xml:"title"`
		Plot    string   `xml:"plot"`
		Year    int32    `xml:"year,omitempty"`
	}{Title: f.Title, Plot: f.summary, Year: f.year})
	if err != nil {
		return nil, invalid
	}
	revision := ""
	if a.Markers != nil {
		e, err := a.edition(ctx, f.RatingKey, f.Part)
		if err != nil {
			return nil, err
		}
		revision = e.Revision
	}
	left := a.QuotaBytes - int64(len(revision))
	err = filepath.WalkDir(dir, func(_ string, e os.DirEntry, err error) error {
		if err != nil || e.Type()&os.ModeSymlink != 0 {
			return denied
		}
		if !e.IsDir() {
			i, err := e.Info()
			if err != nil {
				return err
			}
			left -= i.Size()
			if left < 0 {
				return denied
			}
		}
		return nil
	})
	if err != nil || left < int64(len(info)) || f.Size > left-int64(len(info)) {
		return nil, denied
	}
	job, cancel := context.WithTimeout(a.w.ctx, 6*time.Hour)
	p.cancel = cancel
	p.state = object{"state": "copying", "file": f}
	a.w.background(func() {
		defer cancel()
		state := "ready"
		if err := a.copyMovie(job, f, info, dest, revision); err != nil {
			state = "failed"
			if job.Err() == context.Canceled {
				state = "cancelled"
			}
		}
		p.mu.Lock()
		defer p.mu.Unlock()
		p.state = object{"state": state, "file": f}
		p.cancel = nil
		a.store.record("stage", object{"state": state, "ratingKey": f.RatingKey, "part": f.Part})
	})
	return p.state, nil
}

func (a *App) copyMovie(ctx context.Context, f movieFile, info []byte, dest, revision string) error {
	tmp, err := os.MkdirTemp(a.w.root, ".copy-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(tmp)
	req, err := http.NewRequestWithContext(ctx, "GET", strings.TrimRight(a.w.rex.URL, "/")+f.path, nil)
	if err != nil {
		return err
	}
	req.Header.Set("X-Plex-Token", a.w.rex.Token)
	req.Header.Set("Accept-Encoding", "identity")
	cl := *client
	cl.Timeout = 0
	response, err := cl.Do(req)
	if err != nil {
		return err
	}
	defer response.Body.Close()
	if response.StatusCode != 200 || response.ContentLength != f.Size {
		return offline
	}
	out, err := os.OpenFile(filepath.Join(tmp, "movie."+f.Container), os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return err
	}
	_, err = io.CopyN(out, response.Body, f.Size)
	if e := out.Close(); err != nil || e != nil {
		return offline
	}
	if err = os.WriteFile(filepath.Join(tmp, "movie.nfo"), info, 0600); err != nil {
		return err
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if revision != "" {
		e, err := a.edition(ctx, f.RatingKey, f.Part)
		if err != nil || e.Revision != revision {
			return conflict
		}
		if err = os.WriteFile(filepath.Join(tmp, ".rex-revision"), []byte(revision), 0600); err != nil {
			return err
		}
	}
	return os.Rename(tmp, dest)
}
