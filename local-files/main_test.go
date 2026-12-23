package main

import (
	"encoding/json"
	"fmt"
	"io/fs"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
)

func put(t *testing.T, dir, name string) {
	t.Helper()
	full := filepath.Join(dir, name)
	if err := os.MkdirAll(filepath.Dir(full), 0700); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(full, []byte("0123456789"), 0600); err != nil {
		t.Fatal(err)
	}
}

func request(t *testing.T, l *library, method, url, token, part string, status int) *httptest.ResponseRecorder {
	t.Helper()
	r := httptest.NewRequest(method, url, nil)
	if token != "" {
		r.Header.Set("Authorization", "Bearer "+token)
	}
	if part != "" {
		r.Header.Set("Range", part)
	}
	w := httptest.NewRecorder()
	l.ServeHTTP(w, r)
	if w.Code != status {
		t.Fatalf("%s %s got %d, want %d", method, url, w.Code, status)
	}
	return w
}

func TestReadOnly(t *testing.T) {
	dir := t.TempDir()
	for _, name := range []string{"movie.MKV", "notes.txt", ".hidden.mp4", ".private/film.ts", "movie-thumb.jpg", "unrelated.jpg"} {
		put(t, dir, name)
	}
	l := &library{roots: map[string]string{dir: "folder"}, token: "test"}
	request(t, l, "GET", "/v1/list", "", "", 401)
	request(t, l, "GET", "/v1/list", l.token, "", 200)
	c := l.current.Load()
	if len(c.videos) != 1 || len(c.files) != 2 || c.videos[0].Thumb == "" {
		t.Fatalf("unexpected catalog: %+v", c.videos)
	}
	url := "/v1/file/" + c.videos[0].ID
	request(t, l, "GET", url, "wrong", "", 401)
	request(t, l, "DELETE", url, l.token, "", 405)
	request(t, l, "GET", "/v1/file/../notes.txt", l.token, "", 404)
	request(t, l, "GET", "/v1/file/movie.MKV", l.token, "", 404)
	request(t, l, "GET", url, l.token, "bytes=10-", 416)
	if w := request(t, l, "HEAD", url, l.token, "", 200); w.Body.Len() != 0 || w.Header().Get("Content-Length") != "10" {
		t.Fatal("HEAD")
	}
	if w := request(t, l, "GET", url, l.token, "bytes=3-5", 206); w.Body.String() != "345" || w.Header().Get("Content-Range") != "bytes 3-5/10" {
		t.Fatal("range")
	}
	if w := request(t, l, "GET", url, l.token, "bytes=-3", 206); w.Body.String() != "789" {
		t.Fatal("suffix")
	}
	if err := os.WriteFile(filepath.Join(dir, "movie.MKV"), []byte("replacement"), 0600); err != nil {
		t.Fatal(err)
	}
	request(t, l, "GET", url, l.token, "", 404)
	request(t, l, "GET", "/v1/list", l.token, "", 200)
	if l.current.Load().videos[0].ID == c.videos[0].ID {
		t.Fatal("the replacement would reuse the old probe")
	}
}

func TestIncompleteScanAndLinks(t *testing.T) {
	dir := t.TempDir()
	outside := t.TempDir()
	put(t, dir, "folder/film.mp4")
	put(t, outside, "film.mp4")
	l := &library{roots: map[string]string{dir: "folder"}, token: "test"}
	request(t, l, "GET", "/v1/list", l.token, "", 200)
	old := l.current.Load()
	if err := os.RemoveAll(filepath.Join(dir, "folder")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(outside, filepath.Join(dir, "folder")); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(filepath.Join(outside, "film.mp4"), filepath.Join(dir, "bad.mp4")); err != nil {
		t.Fatal(err)
	}
	request(t, l, "GET", "/v1/file/"+old.videos[0].ID, l.token, "", 404)
	request(t, l, "GET", "/v1/list", l.token, "", 503)
	if l.current.Load() != old {
		t.Fatal("failed scan replaced a complete one")
	}
	l.allowEmpty = true
	request(t, l, "GET", "/v1/list", l.token, "", 200)
	if len(l.current.Load().files) != 0 {
		t.Fatal("listed symlinks")
	}
}

func TestPages(t *testing.T) {
	dir := t.TempDir()
	for i := 0; i <= pageSize; i++ {
		put(t, dir, fmt.Sprintf("Episode-%03d.mp4", i))
	}
	l := &library{roots: map[string]string{dir: "shows"}, token: "test"}
	var page struct {
		Files []video
		Next  string
	}
	read := func(url string) {
		w := request(t, l, "GET", url, l.token, "", 200)
		if err := json.Unmarshal(w.Body.Bytes(), &page); err != nil {
			t.Fatal(err)
		}
	}
	read("/v1/list")
	if len(page.Files) != pageSize || page.Next == "" {
		t.Fatal("missing cursor")
	}
	url := "/v1/list?cursor=" + page.Next
	read("/v1/list")
	read(url)
	if len(page.Files) != 1 || page.Next != "" || page.Files[0].Path != "Episode-100.mp4" {
		t.Fatal("last page")
	}
	put(t, dir, "another.mp4")
	read("/v1/list")
	request(t, l, "GET", url, l.token, "", 409)
}

func TestTokenFile(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "token")
	token := "a-test-placeholder-12345"
	t.Setenv("REX_LOCAL_TOKEN", token)
	t.Setenv("REX_LOCAL_TOKEN_FILE", "")
	if got, err := readToken(); err != nil || got != token {
		t.Fatal("environment token was not accepted")
	}
	t.Setenv("REX_LOCAL_TOKEN_FILE", path)
	if _, err := readToken(); err == nil {
		t.Fatal("ambiguous token sources accepted")
	}
	t.Setenv("REX_LOCAL_TOKEN", "")
	if _, err := readToken(); err == nil {
		t.Fatal("missing secret accepted")
	}
	for _, tc := range []struct {
		value string
		valid bool
	}{{token, true}, {token + "\n", true}, {token + "\r\n", true},
		{"", false}, {"short", false}, {token + " ", false}, {token + "\nextra", false}} {
		if err := os.WriteFile(path, []byte(tc.value), 0600); err != nil {
			t.Fatal(err)
		}
		got, err := readToken()
		if (err == nil) != tc.valid || tc.valid && got != token {
			t.Fatal("incorrect token validation")
		}
	}
}

func TestVersion(t *testing.T) {
	// This is the command a fresh download can run before supplying any
	// password, folders or private network configuration.
	if os.Getenv("REX_PRINT_VERSION_TEST") == "1" {
		os.Args = []string{"rex-local-files", "--version"}
		main()
		return
	}
	cmd := exec.Command(os.Args[0], "-test.run=^TestVersion$")
	cmd.Env = append(os.Environ(), "REX_PRINT_VERSION_TEST=1")
	out, err := cmd.CombinedOutput()
	if err != nil || !strings.HasPrefix(string(out), "rex-local-files "+version+"\n") {
		t.Fatalf("version output: %q, %v", out, err)
	}
}

func TestSidecars(t *testing.T) {
	dir := t.TempDir()
	for _, name := range []string{
		"A.mkv", "A.en.mp4", "A.en.fr.SDH.SRT", "A.de.forced.ass", "A.hi.ssa",
		"A.srt", "A.en.srt", "A2.en.srt", "A2.mp4", "B.avi", "A.en.de.hi.srt",
		"elsewhere/A.en.srt", "A..srt", "A.cut-long.srt", "A.vtt", "A.es.srt", "A.en.fr.en.srt",
	} {
		put(t, dir, name)
	}
	if err := os.Truncate(filepath.Join(dir, "A.es.srt"), (4<<20)+1); err != nil {
		t.Fatal(err)
	}
	l := &library{roots: map[string]string{dir: "movies"}, token: "test"}
	var listing struct {
		Files []struct {
			Path      string
			Subtitles []struct {
				ID, Language, Format string
				Size                 int
				Forced               bool
				HI                   bool `json:"hearing_impaired"`
			}
		}
	}
	read := func() {
		w := request(t, l, "GET", "/v1/list", l.token, "", 200)
		listing.Files = nil
		if err := json.Unmarshal(w.Body.Bytes(), &listing); err != nil {
			t.Fatal(err)
		}
	}
	read()
	want := map[string]int{"A.mkv": 3, "A.en.mp4": 3, "A2.mp4": 1, "B.avi": 0}
	var old string
	for _, v := range listing.Files {
		if v.Subtitles == nil || len(v.Subtitles) != want[v.Path] {
			t.Fatalf("%s: %+v", v.Path, v.Subtitles)
		}
		for _, sub := range v.Subtitles {
			key := "/v1/file/" + sub.ID
			request(t, l, "GET", key, "", "", 401)
			request(t, l, "DELETE", key, l.token, "", 405)
			w := request(t, l, "GET", key, l.token, "bytes=3-5", 206)
			if w.Body.String() != "345" || sub.Size != 10 {
				t.Fatal(sub)
			}
			name := l.current.Load().files[sub.ID].name
			if sub.Forced != (name == "A.de.forced.ass") || sub.HI != (name == "A.en.fr.SDH.SRT" || name == "A.en.de.hi.srt") {
				t.Fatal(name, sub)
			}
			if name == "A.de.forced.ass" {
				if sub.Language != "de" || sub.Format != "ass" || v.Path != "A.mkv" {
					t.Fatal(sub)
				}
				old = key
			}
			if name == "A.hi.ssa" && sub.Language != "hi" {
				t.Fatal(sub)
			}
		}
	}
	if len(listing.Files) != 4 || len(l.current.Load().files) != 11 || old == "" {
		t.Fatal("wrong allowlist")
	}
	if err := os.Remove(filepath.Join(dir, "A.de.forced.ass")); err != nil {
		t.Fatal(err)
	}
	read()
	request(t, l, "GET", old, l.token, "", 404)
}

func TestHoldsSystem(t *testing.T) {
	refused, allowed := []string{"/"}, []string{"/media", t.TempDir()}
	if runtime.GOOS == "windows" {
		t.Setenv("SystemDrive", "C:")
		refused, allowed = []string{`C:\`, `c:\`, `\\?\C:\`}, []string{`A:\`, `C:\Videos`, `\\nas\tv\`, t.TempDir()}
	}
	for _, dir := range refused {
		if !holdsSystem(dir) {
			t.Errorf("%s was accepted", dir)
		}
	}
	for _, dir := range allowed {
		if holdsSystem(dir) {
			t.Errorf("%s was refused", dir)
		}
	}
}

// Drives of a user's PC, December 2026: the helper stopped on "openat Recovery: Access is denied."
func TestSystemFolder(t *testing.T) {
	denied := &fs.PathError{Op: "openat", Path: "x", Err: fs.ErrPermission}
	if systemFolder(t.TempDir(), "System Volume Information", denied) || systemFolder("/", "Recovery", denied) {
		t.Error("skipped outside the top of a Windows drive")
	}
	if runtime.GOOS != "windows" {
		return
	}
	for _, name := range []string{"System Volume Information", "$Recycle.Bin", "Recovery"} {
		if !systemFolder(`E:\`, name, denied) {
			t.Errorf("%s fails the scan", name)
		}
	}
	if systemFolder(`E:\`, "Recovery", nil) || systemFolder(`E:\`, "Movies", denied) || systemFolder(`E:\`, "Show/$RECYCLE.BIN", denied) {
		t.Error("a scan that misses videos counts as complete")
	}
}

// A drive made of a folder, with the folders Windows adds, scans to its videos.
func TestDriveRoot(t *testing.T) {
	if runtime.GOOS != "windows" {
		t.Skip("Windows drives")
	}
	dir := t.TempDir()
	put(t, dir, "Airwolf/Airwolf S01E01.mkv")
	put(t, dir, "$Recycle.Bin/S-1-5-21/deleted.mkv")
	put(t, dir, "System Volume Information/tracking.mkv")
	if out, err := exec.Command("subst", "Q:", dir).CombinedOutput(); err != nil {
		t.Skipf("subst: %s", out)
	}
	defer exec.Command("subst", "Q:", "/D").Run()
	l := &library{roots: map[string]string{`Q:\`: "shows"}, token: "test"}
	request(t, l, "GET", "/v1/list", l.token, "", 200)
	if c := l.current.Load(); len(c.videos) != 1 {
		t.Fatalf("got %d videos, want Airwolf only: %+v", len(c.videos), c.videos)
	}
}

// A user's exFAT drive, December 2026: Windows lists its files with ID 0 but opens them with a real
// one, so each file looked replaced and answered 404. Run it on such a drive with REX_LOCAL_TEST_DIR.
func TestServesListed(t *testing.T) {
	dir := t.TempDir()
	if drive := os.Getenv("REX_LOCAL_TEST_DIR"); drive != "" {
		var err error
		if dir, err = os.MkdirTemp(drive, "rex-local-files-"); err != nil {
			t.Fatal(err)
		}
		defer os.RemoveAll(dir)
	}
	put(t, dir, "Wings/Wings S06E14.ts")
	put(t, dir, "Wings/Wings S06E15.ts")
	l := &library{roots: map[string]string{dir: "shows"}, token: "test"}
	request(t, l, "GET", "/v1/list", l.token, "", 200)
	for _, v := range l.current.Load().videos {
		request(t, l, "GET", "/v1/file/"+v.ID, l.token, "", 200)
	}
}
