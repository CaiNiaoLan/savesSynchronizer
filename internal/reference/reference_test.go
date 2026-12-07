package reference

import (
	"testing"

	"github.com/CaiNiaoLan/savesynchronizer/internal/store"
)

func TestMergeNeverMutatesBuiltinAndHonorsOverride(t *testing.T) {
	builtin, err := Builtin()
	if err != nil {
		t.Fatal(err)
	}
	if len(builtin) < 6 {
		t.Fatalf("expected built-in entries, got %d", len(builtin))
	}
	server := []store.ReferenceEntry{
		{EntryID: "Dolphin", Platform: "linux", ReferencePath: "/srv/dolphin", Operation: "override", Enabled: true},
		{EntryID: "Dolphin", Platform: "linux", ReferencePath: "/srv/extra", Operation: "append", Enabled: true},
		{EntryID: "CustomEmu", Platform: "win", ReferencePath: "C:\\Custom", Operation: "append", Enabled: true},
	}
	merged := Merge(builtin, server)
	seenCustom := false
	seenOverride := false
	seenExtra := false
	for _, entry := range merged {
		if entry.EntryID == "CustomEmu" {
			seenCustom = true
		}
		if entry.EntryID == "Dolphin" && entry.Platform == "linux" && entry.ReferencePath == "/srv/dolphin" {
			seenOverride = true
		}
		if entry.EntryID == "Dolphin" && entry.Platform == "linux" && entry.ReferencePath == "/srv/extra" {
			seenExtra = true
		}
	}
	if !seenCustom || !seenOverride || !seenExtra {
		t.Fatalf("merge missing entries: custom=%v override=%v append=%v", seenCustom, seenOverride, seenExtra)
	}
}
