package reference

import (
	_ "embed"
	"encoding/json"
	"sort"

	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

//go:embed builtin.json
var builtinJSON []byte

type Entry struct {
	EntryID       string `json:"entry_id"`
	Platform      string `json:"platform"`
	ReferencePath string `json:"reference_path"`
	HintText      string `json:"hint_text"`
	Operation     string `json:"operation"`
	Source        string `json:"source"`
}

func Builtin() ([]Entry, error) {
	var entries []Entry
	if err := json.Unmarshal(builtinJSON, &entries); err != nil {
		return nil, err
	}
	for i := range entries {
		entries[i].Source = "builtin"
	}
	return entries, nil
}

// Merge implements the display-only reference merge:
// server override replaces the built-in entry with the same entry_id+platform;
// server append entries are added; built-ins not covered stay untouched.
func Merge(builtin []Entry, server []store.ReferenceEntry) []Entry {
	out := make([]Entry, 0, len(builtin)+len(server))
	servedKeys := map[string]bool{}
	overrides := map[string]store.ReferenceEntry{}
	for _, entry := range server {
		key := entry.EntryID + "\x00" + entry.Platform
		if entry.Operation == "override" {
			overrides[key] = entry
		}
	}
	for _, entry := range builtin {
		key := entry.EntryID + "\x00" + entry.Platform
		if override, ok := overrides[key]; ok {
			out = append(out, Entry{
				EntryID: override.EntryID, Platform: override.Platform,
				ReferencePath: override.ReferencePath, HintText: override.HintText,
				Operation: "override", Source: "server",
			})
			servedKeys[key] = true
			continue
		}
		out = append(out, entry)
	}
	for _, entry := range server {
		key := entry.EntryID + "\x00" + entry.Platform
		if entry.Operation == "override" && servedKeys[key] {
			continue
		}
		if entry.Operation == "override" {
			// Override without a built-in match is still a display entry.
			servedKeys[key] = true
		}
		out = append(out, Entry{
			EntryID: entry.EntryID, Platform: entry.Platform,
			ReferencePath: entry.ReferencePath, HintText: entry.HintText,
			Operation: entry.Operation, Source: "server",
		})
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].EntryID != out[j].EntryID {
			return out[i].EntryID < out[j].EntryID
		}
		return out[i].Platform < out[j].Platform
	})
	return out
}
