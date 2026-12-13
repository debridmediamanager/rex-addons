package main

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/json"
	"os"
	"path/filepath"
	"sync"
	"time"
)

type value struct {
	Data    []byte
	Version int64
}
type snapshot struct {
	Owner   string
	KV      map[string]value
	Events  []object
	Journal journalState
}
type Store struct {
	mu     sync.Mutex
	path   string
	cipher cipher.AEAD
	data   snapshot
}

func (s *Store) load(path, owner string) error {
	s.path = path
	keyFile := filepath.Join(filepath.Dir(path), ".state-key")
	key, e := os.ReadFile(keyFile)
	if os.IsNotExist(e) {
		key = make([]byte, 32)
		if _, e = rand.Read(key); e != nil {
			return e
		}
		if e = os.WriteFile(keyFile, key, 0600); e != nil {
			return e
		}
	} else if e != nil {
		return e
	}
	block, e := aes.NewCipher(key)
	if e != nil {
		return e
	}
	s.cipher, e = cipher.NewGCMWithRandomNonce(block)
	if e != nil {
		return e
	}
	s.data = snapshot{Owner: owner, KV: map[string]value{}}
	b, e := os.ReadFile(path)
	if os.IsNotExist(e) {
		return nil
	}
	if e != nil {
		return e
	}
	b, e = s.cipher.Open(nil, nil, b, []byte(filepath.Base(path)))
	if e != nil || json.Unmarshal(b, &s.data) != nil || s.data.Owner != owner || s.data.KV == nil {
		return invalid
	}
	return nil
}
func (s *Store) save(next snapshot) error {
	b, e := json.Marshal(next)
	if e != nil || len(b) > 16<<20 {
		return invalid
	}
	b = s.cipher.Seal(nil, nil, b, []byte(filepath.Base(s.path)))
	tmp := s.path + ".tmp"
	f, e := os.OpenFile(tmp, os.O_CREATE|os.O_TRUNC|os.O_WRONLY, 0600)
	if e != nil {
		return e
	}
	defer os.Remove(tmp)
	_, e = f.Write(b)
	if e == nil {
		e = f.Sync()
	}
	if err := f.Close(); e == nil {
		e = err
	}
	if e == nil {
		e = os.Rename(tmp, s.path)
	}
	if e == nil {
		s.data = next
	}
	return e
}
func (s *Store) get(key string) value {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.data.KV[key]
}
func (s *Store) put(key string, b []byte, expected *int64) (int64, error) {
	if key == "" || len(key) > 512 || len(b) > 256<<10 {
		return 0, invalid
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	v := s.data.KV[key]
	if v.Version == 0 && len(s.data.KV) >= 256 {
		return 0, invalid
	}
	if expected != nil && *expected != v.Version {
		return 0, conflict
	}
	next := s.data
	next.KV = make(map[string]value, len(s.data.KV)+1)
	for k, x := range s.data.KV {
		next.KV[k] = x
	}
	next.KV[key] = value{b, v.Version + 1}
	return v.Version + 1, s.save(next)
}
func (s *Store) events() []object {
	s.mu.Lock()
	defer s.mu.Unlock()
	return append([]object{}, s.data.Events...)
}
func (s *Store) record(name string, payload any) error {
	b, e := json.Marshal(payload)
	if e != nil || len(b) > 64<<10 {
		return invalid
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	next := s.data
	next.Events = s.appendEvent(name, b)
	return s.save(next)
}
func (s *Store) appendEvent(name string, b []byte) []object {
	old := s.data.Events
	return append(append([]object{}, old[max(0, len(old)-99):]...), object{"name": name, "at": time.Now().UTC(), "payload": raw(b)})
}
func (s *Store) journal() journalState {
	s.mu.Lock()
	defer s.mu.Unlock()
	j := s.data.Journal
	if j.Pending != nil {
		p := *j.Pending
		j.Pending = &p
	}
	return j
}

// commitJournal saves the journal position and, when name is set, its local event in one write.
func (s *Store) commitJournal(j journalState, name string, payload any) error {
	var b []byte
	if name != "" {
		var e error
		if b, e = json.Marshal(payload); e != nil || len(b) > 64<<10 {
			return invalid
		}
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	next := s.data
	next.Journal = j
	if name != "" {
		next.Events = s.appendEvent(name, b)
	}
	return s.save(next)
}

func (s *Store) values() map[string]value {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.data.KV // snapshots are immutable
}
