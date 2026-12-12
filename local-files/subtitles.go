package main

import (
	"path"
	"strings"
)

type subtitle struct {
	ID       string `json:"id"`
	Format   string `json:"format"`
	Language string `json:"language,omitempty"`
	Forced   bool   `json:"forced,omitempty"`
	SDH      bool   `json:"hearing_impaired,omitempty"`
	Size     int64  `json:"size"`
}

func stemOf(name string) string {
	return strings.TrimSuffix(name, path.Ext(name))
}

// Strip at most one language and two flags. Stop at the longest exact
// video stem in this directory, even if it ends in a language code.
func matchSubtitle(name string, videos map[string][]subtitle) (string, subtitle) {
	stem := stemOf(name)
	var labels []string
	for {
		if _, ok := videos[stem]; ok {
			break
		}
		i := strings.LastIndexByte(stem, '.')
		if len(labels) == 3 || i <= strings.LastIndexByte(stem, '/') {
			return "", subtitle{}
		}
		labels = append(labels, strings.ToLower(stem[i+1:]))
		stem = stem[:i]
	}
	s := subtitle{Format: strings.ToLower(path.Ext(name)[1:])}
	for i := len(labels) - 1; i >= 0; i-- {
		label := labels[i]
		switch {
		case label == "forced" && !s.Forced:
			s.Forced = true
		case (label == "sdh" || label == "hi" && s.Language != "") && !s.SDH:
			s.SDH = true
		case i == len(labels)-1 && (len(label) == 2 || len(label) == 3):
			for _, r := range label {
				if r < 'a' || r > 'z' {
					return "", subtitle{}
				}
			}
			s.Language = label
		default:
			return "", subtitle{}
		}
	}
	return stem, s
}
