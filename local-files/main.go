// Command local-files serves only the videos, subtitles and artwork in the
// configured folders. No URL component is ever interpreted as a file name.
package main

import (
	"crypto/sha256"
	"crypto/subtle"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io/fs"
	"log"
	"maps"
	"net"
	"net/http"
	"net/netip"
	"os"
	"path"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"
)

const version = "1.1.0"
const pageSize = 100

type file struct {
	root, name string
	info       fs.FileInfo
}

type video struct {
	Subtitles []subtitle `json:"subtitles"`
	ID        string     `json:"id"`
	Path      string     `json:"path"`
	Mode      string     `json:"mode"`
	Thumb     string     `json:"thumb,omitempty"`
	Poster    string     `json:"poster,omitempty"`
}

type catalog struct {
	generation string
	videos     []video
	files      map[string]file
}

type library struct {
	roots      map[string]string
	token      string
	allowEmpty bool
	scanning   sync.Mutex
	current    atomic.Pointer[catalog]
}

// rex-addons remembers the probe by id. Replacing a file needs a fresh
// probe, even when the new copy has the same filename.
func (c *catalog) add(f file) string {
	key := fmt.Sprintf("%s:%d:%d", identity(f.root, f.name, f.info), f.info.Size(), f.info.ModTime().UnixNano())
	id := fmt.Sprintf("%x", sha256.Sum256([]byte(key)))
	c.files[id] = f
	return id
}

func (c *catalog) scan(dir, mode string, allowEmpty bool) error {
	root, err := os.OpenRoot(dir)
	if err != nil {
		return err
	}
	defer root.Close()
	images := map[string]file{}
	var videos, captions []file
	tracks := map[string][]subtitle{}
	err = fs.WalkDir(root.FS(), ".", func(name string, d fs.DirEntry, err error) error {
		if err != nil {
			if d != nil && d.IsDir() && systemFolder(dir, name, err) {
				return fs.SkipDir
			}
			return err
		}
		if name == "." {
			return nil
		}
		if strings.HasPrefix(d.Name(), ".") {
			if d.IsDir() {
				return fs.SkipDir
			}
			return nil
		}
		if d.IsDir() && systemFolder(dir, name, nil) {
			return fs.SkipDir
		}
		if !d.Type().IsRegular() {
			return nil
		}
		ext := strings.ToLower(path.Ext(name))
		switch ext {
		case ".srt", ".ass", ".ssa", ".mp4", ".m4v", ".mov", ".mkv", ".webm", ".avi", ".mpg", ".mpeg", ".ts", ".m2ts", ".mts", ".wmv", ".flv", ".3gp", ".ogv", ".jpg", ".jpeg", ".png", ".webp":
		default:
			return nil
		}
		info, err := d.Info()
		if err != nil {
			return err
		}
		if !info.Mode().IsRegular() || info.Size() == 0 {
			return nil
		}
		f := file{dir, name, info}
		switch ext {
		case ".srt", ".ass", ".ssa":
			if info.Size() <= 4<<20 {
				captions = append(captions, f)
			}
		case ".jpg", ".jpeg", ".png", ".webp":
			images[strings.ToLower(name)] = f
		default:
			videos = append(videos, f)
			tracks[stemOf(name)] = []subtitle{}
		}
		return nil
	})
	if err != nil {
		return err
	}
	if len(videos) == 0 && !allowEmpty {
		return fmt.Errorf("no videos in %q (check the mount or start with -allow-empty)", dir)
	}
	image := func(stems ...string) string {
		for _, stem := range stems {
			for _, ext := range []string{".jpg", ".jpeg", ".png", ".webp"} {
				if pic, ok := images[strings.ToLower(stem)+ext]; ok {
					return c.add(pic)
				}
			}
		}
		return ""
	}
	for _, f := range captions {
		if stem, s := matchSubtitle(f.name, tracks); stem != "" {
			s.ID, s.Size = c.add(f), f.info.Size()
			tracks[stem] = append(tracks[stem], s)
		}
	}
	for _, v := range videos {
		stem := stemOf(v.name)
		parent := path.Dir(v.name)
		// Prefer art beside the file. TV posters can live above a season folder.
		poster := image(path.Join(parent, "poster"), path.Join(path.Dir(parent), "poster"))
		c.videos = append(c.videos, video{
			ID: c.add(v), Path: v.name, Mode: mode, Subtitles: tracks[stem],
			Thumb: image(stem+"-thumb", stem+"-poster", stem), Poster: poster,
		})
	}
	return nil
}

func (l *library) refresh() (*catalog, error) {
	l.scanning.Lock()
	defer l.scanning.Unlock()
	c := &catalog{videos: []video{}, files: map[string]file{}}
	for _, dir := range slices.Sorted(maps.Keys(l.roots)) {
		mode := l.roots[dir]
		if err := c.scan(dir, mode, l.allowEmpty); err != nil {
			return nil, err
		}
	}
	// A second player scanning the same list must not invalidate an active
	// cursor. A changed listing must never splice pages from different scans.
	digest := sha256.New()
	if err := json.NewEncoder(digest).Encode(c.videos); err != nil {
		return nil, err
	}
	c.generation = fmt.Sprintf("%x", digest.Sum(nil))
	// No partial result on an unreadable directory. Playback can use the
	// previous complete scan while this one runs, even on a slow NAS.
	l.current.Store(c)
	return c, nil
}

func (l *library) list(w http.ResponseWriter, r *http.Request) {
	var c *catalog
	start := 0
	if cursor := r.URL.Query().Get("cursor"); cursor != "" {
		generation, offset, _ := strings.Cut(cursor, ".")
		n, err := strconv.Atoi(offset)
		c = l.current.Load()
		if err != nil || c == nil || generation != c.generation || n <= 0 || n >= len(c.videos) {
			http.Error(w, "scan expired", http.StatusConflict)
			return
		}
		start = n
	} else {
		var err error
		c, err = l.refresh()
		if err != nil {
			log.Printf("scan: %v", err)
			http.Error(w, "scan failed", http.StatusServiceUnavailable)
			return
		}
	}
	end := min(start+pageSize, len(c.videos))
	next := ""
	if end < len(c.videos) {
		next = c.generation + "." + strconv.Itoa(end)
	}
	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(map[string]any{"files": c.videos[start:end], "next": next})
}

func (l *library) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "private, no-store")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	if subtle.ConstantTimeCompare([]byte(r.Header.Get("Authorization")), []byte("Bearer "+l.token)) != 1 {
		http.Error(w, "authentication required", http.StatusUnauthorized)
		return
	}
	if r.Method != "GET" && r.Method != "HEAD" {
		w.Header().Set("Allow", "GET, HEAD")
		http.Error(w, "read only", http.StatusMethodNotAllowed)
		return
	}
	if r.URL.Path == "/v1/list" {
		l.list(w, r)
		return
	}
	id, ok := strings.CutPrefix(r.URL.Path, "/v1/file/")
	if !ok {
		http.NotFound(w, r)
		return
	}
	f, ok := l.current.Load().files[id]
	if !ok {
		http.NotFound(w, r)
		return
	}
	root, err := os.OpenRoot(f.root)
	if err != nil {
		http.NotFound(w, r)
		return
	}
	defer root.Close()
	name := filepath.FromSlash(f.name)
	info, err := root.Lstat(name)
	if err != nil || !info.Mode().IsRegular() {
		http.NotFound(w, r)
		return
	}
	src, err := root.Open(name)
	if err != nil {
		http.NotFound(w, r)
		return
	}
	defer src.Close()
	actual, err := src.Stat()
	if err != nil || !sameFile(f.info, info, actual) || actual.Size() != f.info.Size() || !actual.ModTime().Equal(f.info.ModTime()) {
		http.NotFound(w, r)
		return
	}
	http.ServeContent(w, r, f.name, actual.ModTime(), src)
}

// sameFile reports whether the opened file is the listed one. Windows lists files on exFAT without
// their ID, so there the file is looked up again; its size and time are compared either way.
func sameFile(listed, now, opened fs.FileInfo) bool {
	if runtime.GOOS == "windows" {
		listed = now
	}
	return os.SameFile(listed, opened)
}

func readToken() (string, error) {
	token := os.Getenv("REX_LOCAL_TOKEN")
	if file := os.Getenv("REX_LOCAL_TOKEN_FILE"); file != "" {
		if token != "" {
			return "", fmt.Errorf("set only one of REX_LOCAL_TOKEN and REX_LOCAL_TOKEN_FILE")
		}
		data, err := os.ReadFile(file)
		if err != nil {
			return "", fmt.Errorf("read REX_LOCAL_TOKEN_FILE: %w", err)
		}
		token = strings.TrimSuffix(strings.TrimSuffix(string(data), "\n"), "\r")
	}
	if len(token) < 24 || strings.IndexFunc(token, func(r rune) bool { return r < 33 || r > 126 }) != -1 {
		return "", fmt.Errorf("set REX_LOCAL_TOKEN or REX_LOCAL_TOKEN_FILE to supply at least 24 printable ASCII characters without spaces")
	}
	return token, nil
}

// systemFolder reports whether a folder is one Windows keeps at the top of every drive: its own data,
// deleted files, and Recovery where it is closed. Any other unreadable folder fails the scan, so
// that videos behind it never look deleted.
func systemFolder(dir, name string, err error) bool {
	if filepath.VolumeName(dir) == "" || filepath.Dir(dir) != dir {
		return false
	}
	return strings.EqualFold(name, "System Volume Information") || strings.EqualFold(name, "$RECYCLE.BIN") ||
		strings.EqualFold(name, "Recovery") && errors.Is(err, fs.ErrPermission)
}

// holdsSystem reports whether dir is the top of the disk the system runs from, which is no media
// folder: / anywhere, and on Windows the system drive. Another Windows drive may hold only videos.
func holdsSystem(dir string) bool {
	if filepath.Dir(dir) != dir {
		return false
	}
	drive, system := filepath.VolumeName(dir), os.Getenv("SystemDrive")
	drive = strings.TrimPrefix(strings.TrimPrefix(drive, `\\?\`), `\\.\`)
	return drive == "" || system == "" || strings.EqualFold(drive, system)
}

func main() {
	l := &library{roots: map[string]string{}}
	showVersion := flag.Bool("version", false, "print the helper version and exit")
	addr := flag.String("listen", "", "LAN or Tailscale IPv4 address and port, e.g. 192.168.1.20:32411")
	flag.BoolVar(&l.allowEmpty, "allow-empty", false, "accept empty media folders during a scan")
	for mode, description := range map[string]string{"folder": "mixed videos", "movies": "movies only", "shows": "numbered TV episodes only"} {
		flag.Func(mode, description+" (repeatable)", func(dir string) error {
			abs, err := filepath.Abs(dir)
			if err != nil {
				return err
			}
			if dir == "" || holdsSystem(abs) {
				return fmt.Errorf("choose a media directory")
			}
			if _, exists := l.roots[abs]; exists {
				return fmt.Errorf("duplicate directory")
			}
			l.roots[abs] = mode
			return nil
		})
	}
	flag.Parse()
	if *showVersion {
		fmt.Println("rex-local-files", version)
		return
	}
	if len(l.roots) == 0 || flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	token, err := readToken()
	if err != nil {
		log.Fatal(err)
	}
	l.token = token
	ap, err := netip.ParseAddrPort(*addr)
	if err != nil || !ap.Addr().Is4() || !(ap.Addr().IsPrivate() || netip.MustParsePrefix("100.64.0.0/10").Contains(ap.Addr())) {
		log.Fatal("-listen needs a private IPv4 address and port, e.g. 192.168.1.20:32411")
	}
	c, err := l.refresh()
	if err != nil {
		log.Fatal(err)
	}
	listener, err := net.Listen("tcp4", *addr)
	if err != nil {
		log.Fatal(err)
	}
	log.Printf("Local Files at http://%s (%d videos)", listener.Addr(), len(c.videos))
	server := http.Server{Handler: l, ReadHeaderTimeout: 10 * time.Second, IdleTimeout: 60 * time.Second}
	log.Fatal(server.Serve(listener))
}
