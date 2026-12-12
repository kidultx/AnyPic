package main

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"sync"
	"testing"
	"time"
)

// #52 is a settings/queue report, with no original image attached. These
// literal settings preserve the requested format, quality, size cap and
// suffix; the queue fixture is an opaque 384x256 JPEG synthesized locally.
func issue52SceneSettings(t *testing.T, id string) Settings {
	t.Helper()
	first := map[string]any{"id": "user-first", "name": "First", "format": "jpeg", "quality": 60, "maxDimension": 640, "targetBytes": 0, "suffix": "-first"}
	second := map[string]any{"id": "user-second", "name": "Second", "format": "png", "quality": 82, "maxDimension": 320, "targetBytes": 123456, "suffix": "-second"}
	p := first
	if id == "user-second" {
		p = second
	}
	raw, err := json.Marshal(map[string]any{
		"format": p["format"], "quality": p["quality"], "maxDimension": p["maxDimension"],
		"targetSize": p["targetBytes"], "suffix": p["suffix"], "autoProcess": "off",
		"presets": []any{first, second}, "activePreset": id,
	})
	if err != nil {
		t.Fatal(err)
	}
	var s Settings
	if err := json.Unmarshal(raw, &s); err != nil {
		t.Fatal(err)
	}
	return s
}

func issue52WaitBatch(t *testing.T, a *AnyPic) {
	t.Helper()
	// The lossless filter search and SSIM loops are heavily instrumented by
	// -race; allow a bounded minute instead of the ordinary thumbnail budget.
	deadline := time.Now().Add(time.Minute)
	for time.Now().Before(deadline) {
		if !a.State().Batch.Running {
			return
		}
		time.Sleep(20 * time.Millisecond)
	}
	a.Cancel()
	t.Fatalf("compression did not finish: %+v", a.State().Batch)
}

func TestIssue52PresetsPersistAndRestart(t *testing.T) {
	a := newTestService(t)
	want, err := a.SaveSettings(issue52SceneSettings(t, "user-second"))
	if err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(a.statePath)
	if err != nil {
		t.Fatal(err)
	}
	var disk map[string]json.RawMessage
	if err := json.Unmarshal(raw, &disk); err != nil {
		t.Fatal(err)
	}
	if string(disk["activePreset"]) != `"user-second"` || len(disk["presets"]) == 0 {
		t.Fatalf("settings.json lost presets/selection: %s", raw)
	}
	restarted := newTestService(t)
	restarted.statePath = a.statePath
	restarted.loadSettings()
	if got := restarted.State().Settings; !reflect.DeepEqual(got, want) {
		t.Fatalf("restart settings = %+v, want %+v", got, want)
	}
	if got := restarted.State().Settings.TargetSize; got != 123456 {
		t.Fatalf("preset target bytes = %d, want exact custom cap 123456", got)
	}
}

func TestIssue52RestartUsesEditedActivePreset(t *testing.T) {
	a := newTestService(t)
	raw := `{"format":"jpeg","quality":60,"maxDimension":320,"targetSize":0,"suffix":"-stale","presets":[{"id":"user-edited","name":"Edited","format":"webp","quality":85,"maxDimension":1600,"targetBytes":512000,"suffix":"-edited"}],"activePreset":"user-edited"}`
	if err := os.WriteFile(a.statePath, []byte(raw), 0o600); err != nil {
		t.Fatal(err)
	}
	a.loadSettings()
	got := a.State().Settings
	if got.Format != "webp" || got.Quality != 85 || got.MaxDimension != 1600 || got.TargetSize != 512000 || got.Suffix != "-edited" {
		t.Fatalf("restart used stale toolbar parameters instead of the edited active preset: %+v", got)
	}
}

func TestIssue52ManualParametersSurviveRestart(t *testing.T) {
	a := newTestService(t)
	s := defaultSettings()
	s.Format, s.Quality, s.MaxDimension, s.TargetSize, s.Suffix = "jpeg", 85, 1920, 321123, "-manual"
	want, err := a.SaveSettings(s)
	if err != nil {
		t.Fatal(err)
	}
	restarted := newTestService(t)
	restarted.statePath = a.statePath
	restarted.loadSettings()
	if got := restarted.State().Settings; !reflect.DeepEqual(got, want) {
		t.Fatalf("manual restart = %+v, want %+v", got, want)
	}
}

func TestIssue52PresetSwitchLeavesExistingQueueAlone(t *testing.T) {
	a := newTestService(t)
	src := t.TempDir()
	firstPath, waitingPath, nextPath := filepath.Join(src, "done.jpg"), filepath.Join(src, "waiting.jpg"), filepath.Join(src, "new.jpg")
	for _, path := range []string{firstPath, waitingPath, nextPath} {
		writeJPEG(t, path, gradientImage(384, 256, false), 98)
	}
	first, err := a.SaveSettings(issue52SceneSettings(t, "user-first"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := a.AddPaths([]string{firstPath}); err != nil {
		t.Fatal(err)
	}
	if err := a.CompressReady(first); err != nil {
		t.Fatal(err)
	}
	issue52WaitBatch(t, a)
	before := a.State().Items[0].Outcome
	if before == nil || before.OutputFormat != "JPEG" {
		t.Fatalf("first scene did not produce JPEG: %+v", before)
	}
	if _, err := a.AddPaths([]string{waitingPath}); err != nil {
		t.Fatal(err)
	}
	second, err := a.SaveSettings(issue52SceneSettings(t, "user-second"))
	if err != nil {
		t.Fatal(err)
	}
	if after := a.State().Items[0].Outcome; !reflect.DeepEqual(after, before) {
		t.Fatalf("preset selection changed a completed result: before %+v, after %+v", before, after)
	}
	if _, err := a.AddPaths([]string{nextPath}); err != nil {
		t.Fatal(err)
	}
	if err := a.CompressReady(second); err != nil {
		t.Fatal(err)
	}
	issue52WaitBatch(t, a)
	state := a.State()
	for _, item := range state.Items {
		if item.Status != statusDone || item.Outcome == nil {
			t.Fatalf("%s did not finish: %+v", item.Name, item.Outcome)
		}
		switch item.Path {
		case firstPath:
			if !reflect.DeepEqual(item.Outcome, before) {
				t.Fatal("the next ready pass replaced an already completed result")
			}
		case waitingPath:
			if item.Outcome.OutputFormat != "JPEG" || item.Outcome.Width != 384 || !strings.HasSuffix(item.Outcome.OutputName, "-first.jpg") || item.Outcome.TargetBytes != 0 {
				t.Fatalf("existing ready image took the new preset: %+v", item.Outcome)
			}
		case nextPath:
			if item.Outcome.OutputFormat != "PNG" || item.Outcome.Width != 320 || !strings.HasSuffix(item.Outcome.OutputName, "-second.png") || item.Outcome.TargetBytes != 123456 {
				t.Fatalf("new image did not take the new preset and custom target: %+v", item.Outcome)
			}
		}
	}
	waitFor(t, "queue thumbnails", func() bool {
		for _, item := range a.State().Items {
			if item.Thumb == "" {
				return false
			}
		}
		return true
	})
	for _, path := range []string{firstPath, waitingPath, nextPath} {
		if _, err := os.Stat(path); err != nil {
			t.Fatalf("original disappeared: %v", err)
		}
	}
}

func TestIssue52PresetCRUDAndDiskRoundTrips(t *testing.T) {
	a := newTestService(t)
	s := a.State().Settings
	s.OutputMode, s.OutputFolder, s.Theme, s.Language = "folder", t.TempDir(), "dark", "system"
	s.ScreenshotClipboard, s.ScreenshotPipeline, s.AutoProcess = "off", "off", "off"
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	checkDisk := func(want Settings) {
		t.Helper()
		restarted := newTestService(t)
		restarted.statePath = a.statePath
		restarted.loadSettings()
		if got := restarted.State().Settings; !reflect.DeepEqual(got, want) {
			t.Fatalf("disk round trip changed settings: got %+v, want %+v", got, want)
		}
		if want.OutputMode != s.OutputMode || want.OutputFolder != s.OutputFolder || want.Theme != s.Theme || want.Language != s.Language || want.ScreenshotShortcut != s.ScreenshotShortcut || want.ScreenshotClipboard != s.ScreenshotClipboard || want.AutoProcess != s.AutoProcess {
			t.Fatal("a preset operation overwrote unrelated preferences")
		}
	}
	p := Preset{Name: "My upload <draft>", Format: "webp", Quality: 73, MaxDimension: 1600, TargetBytes: 543210, Suffix: "-upload"}
	created, err := a.SavePreset(p)
	if err != nil {
		t.Fatal(err)
	}
	if len(created.Presets) != 4 || created.ActivePreset == "" {
		t.Fatalf("new preset was not created and selected: %+v", created)
	}
	p.ID = created.ActivePreset
	if got := created.Presets[3]; got != p {
		t.Fatalf("created preset = %+v, want %+v", got, p)
	}
	checkDisk(created)
	p.Name, p.Format, p.Quality, p.MaxDimension, p.TargetBytes, p.Suffix = "Updated", "jpeg", 85, 1920, 0, "-updated"
	edited, err := a.SavePreset(p)
	if err != nil {
		t.Fatal(err)
	}
	if len(edited.Presets) != 4 || edited.Presets[3] != p || parametersOf(edited) != p.parameters() {
		t.Fatalf("editing the active recipe did not update its contents/parameters: %+v", edited)
	}
	checkDisk(edited)
	if _, err := a.SelectPreset(presetDocument); err != nil {
		t.Fatal(err)
	}
	p.TargetBytes = 765432
	inactive, err := a.SavePreset(p)
	if err != nil {
		t.Fatal(err)
	}
	if inactive.ActivePreset != presetDocument || inactive.TargetSize != 500*1024 {
		t.Fatal("editing an inactive preset switched the current recipe")
	}
	checkDisk(inactive)
	selected, err := a.SelectPreset(p.ID)
	if err != nil || selected.TargetSize != p.TargetBytes {
		t.Fatalf("selecting an edited preset used old target bytes: %+v, %v", selected, err)
	}
	deleted, err := a.DeletePreset(p.ID)
	if err != nil {
		t.Fatal(err)
	}
	if len(deleted.Presets) != 3 || deleted.ActivePreset != "" || parametersOf(deleted) != parametersOf(selected) {
		t.Fatal("deleting the active recipe did not keep its last parameters in manual mode")
	}
	checkDisk(deleted)
	for _, builtin := range defaultPresets() {
		if _, err := a.DeletePreset(builtin.ID); err != nil {
			t.Fatal(err)
		}
	}
	empty := a.State().Settings
	if empty.Presets == nil || len(empty.Presets) != 0 {
		t.Fatal("deleting every recipe must store [] rather than null")
	}
	checkDisk(empty)
	before := a.State().Settings
	for _, run := range []func() error{
		func() error { _, err := a.SelectPreset("missing"); return err },
		func() error { _, err := a.DeletePreset("missing"); return err },
		func() error { _, err := a.SavePreset(Preset{ID: "missing", Name: "Missing"}); return err },
		func() error { _, err := a.SavePreset(Preset{Name: "  "}); return err },
	} {
		if err := run(); err == nil {
			t.Fatal("invalid preset operation was accepted")
		}
		if got := a.State().Settings; !reflect.DeepEqual(got, before) {
			t.Fatal("an invalid operation mutated the settings")
		}
	}
}

func TestIssue52PresetMigrationAndDefaultValues(t *testing.T) {
	for _, tc := range []struct {
		name, raw string
		count     int
	}{
		{"old settings", `{"format":"jpeg","quality":85,"maxDimension":1920,"targetSize":123456,"suffix":"-old"}`, 3},
		{"deleted all", `{"format":"jpeg","quality":85,"maxDimension":1920,"targetSize":123456,"suffix":"-old","presets":[]}`, 0},
		{"deleted some", `{"format":"jpeg","quality":85,"maxDimension":1920,"targetSize":123456,"suffix":"-old","presets":[{"id":"builtin-lossless","name":"","format":"png","quality":82,"suffix":"-anypic"}]}`, 1},
		{"missing selection", `{"format":"jpeg","quality":85,"maxDimension":1920,"targetSize":123456,"suffix":"-old","presets":[],"activePreset":"deleted"}`, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			a := newTestService(t)
			if err := os.WriteFile(a.statePath, []byte(tc.raw), 0o600); err != nil {
				t.Fatal(err)
			}
			a.loadSettings()
			s := a.State().Settings
			if len(s.Presets) != tc.count || s.ActivePreset != "" || s.Format != "jpeg" || s.Quality != 85 || s.MaxDimension != 1920 || s.TargetSize != 123456 || s.Suffix != "-old" {
				t.Fatalf("migration changed explicit parameters or resurrected recipes: %+v", s)
			}
			if err := a.persistSettings(); err != nil {
				t.Fatal(err)
			}
			a.loadSettings()
			if got := a.State().Settings; !reflect.DeepEqual(got, s) {
				t.Fatal("migration was not stable on the second restart")
			}
		})
	}
	want := []Preset{
		{ID: "builtin-document", Format: "webp", Quality: 82, MaxDimension: 1600, TargetBytes: 512000, Suffix: "-anypic"},
		{ID: "builtin-social", Format: "jpeg", Quality: 85, MaxDimension: 1920, Suffix: "-anypic"},
		{ID: "builtin-lossless", Format: "png", Quality: 82, Suffix: "-anypic"},
	}
	if got := defaultSettings().Presets; !reflect.DeepEqual(got, want) {
		t.Fatalf("built-ins = %+v, want %+v", got, want)
	}
	fields := reflect.TypeOf(Preset{})
	if fields.NumField() != 7 {
		t.Fatal("preset schema includes fields outside the seven requested parameters/identity fields")
	}
}

func TestIssue52ManualSettingsClearSelectionAndKeepPreset(t *testing.T) {
	a := newTestService(t)
	s, err := a.SelectPreset(presetDocument)
	if err != nil {
		t.Fatal(err)
	}
	wantPreset := s.Presets[0]
	s.ActivePreset, s.Format, s.Quality, s.MaxDimension, s.TargetSize, s.Suffix = "", "jpeg", 91, 2560, 234567, "-manual"
	want, err := a.SaveSettings(s)
	if err != nil {
		t.Fatal(err)
	}
	a.loadSettings()
	if got := a.State().Settings; !reflect.DeepEqual(got, want) || got.ActivePreset != "" || got.Presets[0] != wantPreset {
		t.Fatal("restart restored the selected recipe over the last manual parameters, or edited the recipe")
	}
	// Neither callers' input slices nor returned settings/snapshots alias the
	// stored list. This also guards races between IPC snapshots and edits.
	s.Presets[0].Name = "Changed input"
	want.Presets[0].Quality = 1
	snapshot := a.State()
	snapshot.Settings.Presets[0].TargetBytes = 1
	if got := a.State().Settings.Presets[0]; got != wantPreset {
		t.Fatalf("a settings copy mutated the service: %+v", got)
	}
}

func TestIssue52PresetSwitchDuringRunningBatch(t *testing.T) {
	a := newTestService(t)
	src := t.TempDir()
	for _, name := range []string{"one.jpg", "two.jpg", "later.jpg"} {
		writeJPEG(t, filepath.Join(src, name), gradientImage(384, 256, false), 98)
	}
	first, err := a.SaveSettings(issue52SceneSettings(t, "user-first"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := a.AddPaths([]string{filepath.Join(src, "one.jpg"), filepath.Join(src, "two.jpg")}); err != nil {
		t.Fatal(err)
	}
	if err := a.CompressReady(first); err != nil {
		t.Fatal(err)
	}
	if !a.State().Batch.Running {
		t.Fatal("fixture finished before the running-batch switch was exercised")
	}
	second, err := a.SelectPreset("user-second")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := a.AddPaths([]string{filepath.Join(src, "later.jpg")}); err != nil {
		t.Fatal(err)
	}
	issue52WaitBatch(t, a)
	state := a.State()
	if state.Batch.Total != 2 || state.Batch.Done != 2 || state.Batch.Canceled || state.Settings.ActivePreset != "user-second" {
		t.Fatalf("preset switch interrupted the pass or overwrote the next recipe: %+v", state)
	}
	for _, item := range state.Items {
		if item.Name == "later.jpg" {
			if item.Status != statusReady {
				t.Fatal("an image added during the pass was swept into it")
			}
			continue
		}
		if item.Outcome == nil || item.Outcome.OutputFormat != "JPEG" || item.Outcome.TargetBytes != 0 || !strings.HasSuffix(item.Outcome.OutputName, "-first.jpg") {
			t.Fatalf("running image took mutable parameters: %+v", item.Outcome)
		}
	}
	if err := a.CompressReady(second); err != nil {
		t.Fatal(err)
	}
	issue52WaitBatch(t, a)
	for _, item := range a.State().Items {
		if item.Name == "later.jpg" && (item.Outcome == nil || item.Outcome.OutputFormat != "PNG" || item.Outcome.TargetBytes != 123456) {
			t.Fatalf("the next pass did not use the newly selected preset: %+v", item.Outcome)
		}
	}
	waitFor(t, "running-pass thumbnails", func() bool {
		for _, item := range a.State().Items {
			if item.Thumb == "" {
				return false
			}
		}
		return true
	})
}

func TestIssue52PresetQueueParametersAcrossCompressionEntrypoints(t *testing.T) {
	for _, mode := range []string{"ready", "all", "ids", "failed"} {
		t.Run(mode, func(t *testing.T) {
			a := newTestService(t)
			path := filepath.Join(t.TempDir(), "source.jpg")
			writeJPEG(t, path, gradientImage(96, 64, false), 98)
			first, err := a.SaveSettings(issue52SceneSettings(t, "user-first"))
			if err != nil {
				t.Fatal(err)
			}
			added, err := a.AddPaths([]string{path})
			if err != nil || added.Added != 1 {
				t.Fatalf("add fixture: %+v, %v", added, err)
			}
			waitFor(t, "entrypoint thumbnail", func() bool { return a.State().Items[0].Thumb != "" })
			if mode == "failed" {
				// A real failed read followed by restoring the same bytes, rather
				// than faking an error status, exercises the existing retry path.
				original, err := os.ReadFile(path)
				if err != nil {
					t.Fatal(err)
				}
				if err := os.Remove(path); err != nil {
					t.Fatal(err)
				}
				if err := a.CompressReady(first); err != nil {
					t.Fatal(err)
				}
				issue52WaitBatch(t, a)
				if item := a.State().Items[0]; item.Status != statusError || item.Outcome == nil || item.Outcome.Kind != OutcomeFailed {
					t.Fatal("missing fixture did not produce a genuine failure")
				}
				if err := os.WriteFile(path, original, 0o600); err != nil {
					t.Fatal(err)
				}
			}
			second, err := a.SelectPreset("user-second")
			if err != nil {
				t.Fatal(err)
			}
			switch mode {
			case "ready":
				err = a.CompressReady(second)
			case "all":
				err = a.Compress(second)
			case "ids":
				err = a.CompressIDs([]int64{added.Snapshot.Items[0].ID}, second)
			case "failed":
				err = a.CompressFailed(second)
			}
			if err != nil {
				t.Fatal(err)
			}
			issue52WaitBatch(t, a)
			item := a.State().Items[0]
			if item.Status != statusDone || item.Outcome == nil || item.Outcome.OutputFormat != "JPEG" || item.Outcome.TargetBytes != 0 || !strings.HasSuffix(item.Outcome.OutputName, "-first.jpg") {
				t.Fatalf("%s changed the queued recipe after a preset switch: %+v", mode, item)
			}
		})
	}
}

func TestIssue52ManualRecompressionStillUpdatesQueuedParameters(t *testing.T) {
	a := newTestService(t)
	path := filepath.Join(t.TempDir(), "source.jpg")
	writeJPEG(t, path, gradientImage(96, 64, false), 98)
	s, err := a.SaveSettings(issue52SceneSettings(t, "user-first"))
	if err != nil {
		t.Fatal(err)
	}
	if _, err := a.AddPaths([]string{path}); err != nil {
		t.Fatal(err)
	}
	s.ActivePreset, s.Format, s.Suffix, s.TargetSize = "", "png", "-manual", 654321
	s, err = a.SaveSettings(s)
	if err != nil {
		t.Fatal(err)
	}
	if err := a.Compress(s); err != nil {
		t.Fatal(err)
	}
	issue52WaitBatch(t, a)
	item := a.State().Items[0]
	if item.Status != statusDone || item.Outcome == nil || item.Outcome.OutputFormat != "PNG" || item.Outcome.TargetBytes != 654321 || item.Outcome.OutputName != "source-manual.png" {
		t.Fatalf("explicit manual parameters no longer apply on recompression: %+v", item)
	}
	waitFor(t, "manual thumbnail", func() bool { return a.State().Items[0].Thumb != "" })
}

func TestIssue52PresetNormalizationUsesExistingParameterBounds(t *testing.T) {
	p := Preset{ID: "user-normalized", Name: "Normalized", Format: "unknown", Quality: 101, MaxDimension: 319, TargetBytes: 1, Suffix: " a/b\\c:\x00 "}
	s := normalizeSettings(Settings{Presets: []Preset{p, p, {ID: "", Name: "Invalid"}}, ActivePreset: p.ID})
	if len(s.Presets) != 1 || s.Format != "auto" || s.Quality != 100 || s.MaxDimension != 320 || s.TargetSize != 1024 || s.Suffix != "abc" {
		t.Fatalf("preset/current settings use different validation rules: %+v", s)
	}
	p.Quality, p.MaxDimension, p.TargetBytes, p.Suffix = 0, -1, maxFileSize+1, ""
	got := normalizePreset(p)
	if got.Quality != 82 || got.MaxDimension != 0 || got.TargetBytes != maxFileSize || got.Suffix != "-anypic" {
		t.Fatalf("preset defaults/bounds differ from current parameters: %+v", got)
	}
}

func TestIssue52ConcurrentPresetWritesRemainReadable(t *testing.T) {
	a := newTestService(t)
	var wg sync.WaitGroup
	for i := range 20 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			_, err := a.SavePreset(Preset{Name: fmt.Sprintf("Recipe %d", i), Format: "webp", Quality: 82, TargetBytes: int64(123456 + i), Suffix: "-concurrent"})
			if err != nil {
				t.Error(err)
			}
			snapshot := a.State()
			snapshot.Settings.Presets[0].Name = "Detached snapshot"
		}()
	}
	wg.Wait()
	want := a.State().Settings
	if len(want.Presets) != 23 || want.Presets[0].Name != "" {
		t.Fatal("concurrent edits lost recipes or leaked a snapshot mutation")
	}
	restarted := newTestService(t)
	restarted.statePath = a.statePath
	restarted.loadSettings()
	if got := restarted.State().Settings; !reflect.DeepEqual(got, want) {
		t.Fatalf("the last concurrent disk write was stale or unreadable: got %+v, want %+v", got, want)
	}
}
