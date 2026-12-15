package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"
)

// #53 supplies a watched screenshot-folder workflow, with no attached input.
// Its images are synthesized in t.TempDir; the HEIC case reuses #51's actual
// HEVC fixture, copied to a temporary directory before watching it.
func TestIssue53LegacyWatchSettingsDefaultOff(t *testing.T) {
	raw, err := json.Marshal(normalizeSettings(Settings{}))
	if err != nil {
		t.Fatal(err)
	}
	var settings map[string]any
	if err := json.Unmarshal(raw, &settings); err != nil {
		t.Fatal(err)
	}
	for _, key := range []string{"watchFolder", "watchRecursive"} {
		if settings[key] != "off" {
			t.Errorf("old settings: %s = %v, want explicit off", key, settings[key])
		}
	}
}

func issue53JPEG(t *testing.T, path string, version int64) {
	t.Helper()
	writeJPEG(t, path, gradientImage(64, 48, false), 98)
	stamp := time.Unix(version, 0)
	if err := os.Chtimes(path, stamp, stamp); err != nil {
		t.Fatal(err)
	}
}

func issue53SameFile(t *testing.T, got, want string) bool {
	t.Helper()
	gotInfo, err := os.Stat(got)
	if err != nil {
		t.Fatal(err)
	}
	wantInfo, err := os.Stat(want)
	if err != nil {
		t.Fatal(err)
	}
	return os.SameFile(gotInfo, wantInfo)
}

func issue53DirectoryAlias(t *testing.T, root string) string {
	t.Helper()
	alias := filepath.Join(t.TempDir(), "watched")
	if err := os.Symlink(root, alias); err != nil {
		if runtime.GOOS == "windows" {
			t.Skipf("directory symlinks unavailable: %v", err)
		}
		t.Fatal(err)
	}
	return alias
}

func issue53Scan(t *testing.T, scanner *watchScanner, settings Settings, outputs map[string]bool) []watchCandidate {
	t.Helper()
	got, err := scanner.scan(context.Background(), settings, outputs)
	if err != nil {
		t.Fatal(err)
	}
	return got
}

func TestIssue53NewFileStabilizesDeduplicatesAndChanges(t *testing.T) {
	root := t.TempDir()
	scanner := newWatchScanner(root, "", false)
	s := defaultSettings()
	if got := issue53Scan(t, scanner, s, nil); len(got) != 0 {
		t.Fatal(got)
	}
	path := filepath.Join(root, "screenshot.jpg")
	issue53JPEG(t, path, 1)
	if got := issue53Scan(t, scanner, s, nil); len(got) != 0 {
		t.Fatalf("queued a file after only one observation: %+v", got)
	}
	got := issue53Scan(t, scanner, s, nil)
	if len(got) != 1 || got[0].path != path {
		t.Fatalf("stable new file = %+v", got)
	}
	scanner.processed[path] = got[0].stamp
	for range 3 {
		if got := issue53Scan(t, scanner, s, nil); len(got) != 0 {
			t.Fatalf("same version was rediscovered: %+v", got)
		}
	}
	// Only mtime changes, independently of size and wall-clock resolution.
	issue53JPEG(t, path, 2)
	if got := issue53Scan(t, scanner, s, nil); len(got) != 0 {
		t.Fatal("modified file skipped stabilization")
	}
	got = issue53Scan(t, scanner, s, nil)
	if len(got) != 1 || got[0].stamp.modTime != time.Unix(2, 0).UnixNano() {
		t.Fatalf("modified file = %+v", got)
	}
	scanner.processed[path] = got[0].stamp
	// Only size changes; even the same mtime must invalidate deduplication.
	f, err := os.OpenFile(path, os.O_APPEND|os.O_WRONLY, 0)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := f.Write([]byte("extra")); err != nil {
		t.Fatal(err)
	}
	f.Close()
	stamp := time.Unix(2, 0)
	if err := os.Chtimes(path, stamp, stamp); err != nil {
		t.Fatal(err)
	}
	issue53Scan(t, scanner, s, nil)
	if got := issue53Scan(t, scanner, s, nil); len(got) != 1 {
		t.Fatalf("size-only modification = %+v", got)
	}
}

func TestIssue53StartupBaselineDoesNotCompressHistory(t *testing.T) {
	root := t.TempDir()
	path := filepath.Join(root, "old.jpg")
	issue53JPEG(t, path, 1)
	scanner := newWatchScanner(root, "", false)
	for range 3 {
		if got := issue53Scan(t, scanner, defaultSettings(), nil); len(got) != 0 {
			t.Fatalf("startup compressed historical input: %+v", got)
		}
	}
	issue53JPEG(t, path, 2)
	issue53Scan(t, scanner, defaultSettings(), nil)
	if got := issue53Scan(t, scanner, defaultSettings(), nil); len(got) != 1 {
		t.Fatalf("baseline file modified later was ignored: %+v", got)
	}
}

func TestIssue53FileWritingResetsStabilityAndSnapshot(t *testing.T) {
	root := t.TempDir()
	scanner := newWatchScanner(root, "", false)
	first := defaultSettings()
	first.Quality, first.Suffix = 41, "-arrival"
	issue53Scan(t, scanner, first, nil)
	path := filepath.Join(root, "shot.jpg")
	issue53JPEG(t, path, 1)
	issue53Scan(t, scanner, first, nil)
	second := first
	second.Quality, second.Suffix = 73, "-continued"
	issue53JPEG(t, path, 2)
	if got := issue53Scan(t, scanner, second, nil); len(got) != 0 {
		t.Fatalf("file still being written was queued: %+v", got)
	}
	third := second
	third.Quality = 91
	got := issue53Scan(t, scanner, third, nil)
	if len(got) != 1 || got[0].settings.Quality != 73 || got[0].settings.Suffix != "-continued" {
		t.Fatalf("stable version did not keep its first-observation recipe: %+v", got)
	}
	if got := issue53Scan(t, scanner, third, nil); len(got) != 1 || got[0].settings.Quality != 73 {
		t.Fatalf("waiting for queue capacity changed the recipe: %+v", got)
	}
}

func TestIssue53ExtensionAndContentFilteringIncludesHEIC(t *testing.T) {
	root := t.TempDir()
	scanner := newWatchScanner(root, "", false)
	s := defaultSettings()
	issue53Scan(t, scanner, s, nil)
	for _, name := range []string{".hidden.jpg", "~draft.jpg", "shot.tmp.jpg", "shot.part.jpg", "unsupported.avif", "image.txt"} {
		issue53JPEG(t, filepath.Join(root, name), 1)
	}
	for _, name := range []string{".DS_Store", "text.jpg", "text.heic", "clip.mp4"} {
		if err := os.WriteFile(filepath.Join(root, name), []byte("plain text"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	issue53JPEG(t, filepath.Join(root, "valid.JPG"), 1)
	issue53JPEG(t, filepath.Join(root, "jpeg-renamed.png"), 1)
	heic, err := os.ReadFile(issue51Fixture("still.heic"))
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"iphone.HEIC", "iphone.heif"} {
		if err := os.WriteFile(filepath.Join(root, name), heic, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	issue53Scan(t, scanner, s, nil)
	got := issue53Scan(t, scanner, s, nil)
	var names []string
	for _, candidate := range got {
		names = append(names, filepath.Base(candidate.path))
	}
	want := []string{"iphone.HEIC", "iphone.heif", "jpeg-renamed.png", "valid.JPG"}
	if !reflect.DeepEqual(names, want) {
		t.Fatalf("filtered candidates = %v, want %v", names, want)
	}
}

func TestIssue53RecursiveDepthAndSymlinkLoops(t *testing.T) {
	for _, recursive := range []bool{false, true} {
		t.Run(fmt.Sprint(recursive), func(t *testing.T) {
			root := t.TempDir()
			scanner := newWatchScanner(root, "", recursive)
			issue53Scan(t, scanner, defaultSettings(), nil)
			issue53JPEG(t, filepath.Join(root, "root.jpg"), 1)
			dir := root
			for depth := 1; depth <= watchMaxDepth+1; depth++ {
				dir = filepath.Join(dir, "nested")
				if err := os.Mkdir(dir, 0o755); err != nil {
					t.Fatal(err)
				}
				issue53JPEG(t, filepath.Join(dir, "child.jpg"), 1)
			}
			if err := os.Symlink(root, filepath.Join(root, "nested", "ancestor")); err != nil && runtime.GOOS != "windows" {
				t.Fatal(err)
			}
			issue53Scan(t, scanner, defaultSettings(), nil)
			got := issue53Scan(t, scanner, defaultSettings(), nil)
			want := 1
			if recursive {
				want += watchMaxDepth
			}
			if len(got) != want {
				t.Fatalf("recursive=%v candidates=%d, want %d (root + bounded children)", recursive, len(got), want)
			}
		})
	}
}

func TestIssue53OutputAndHiddenDirectoriesAreExcluded(t *testing.T) {
	root := t.TempDir()
	output := filepath.Join(root, "exports")
	scanner := newWatchScanner(root, output, true)
	issue53Scan(t, scanner, defaultSettings(), nil)
	for _, name := range []string{"exports", ".hidden", "input"} {
		dir := filepath.Join(root, name)
		if err := os.Mkdir(dir, 0o755); err != nil {
			t.Fatal(err)
		}
		issue53JPEG(t, filepath.Join(dir, "photo.jpg"), 1)
	}
	ignored := filepath.Join(root, "own-output.jpg")
	issue53JPEG(t, ignored, 1)
	outputs := map[string]bool{ignored: true}
	issue53Scan(t, scanner, defaultSettings(), outputs)
	got := issue53Scan(t, scanner, defaultSettings(), outputs)
	if len(got) != 1 || got[0].path != filepath.Join(root, "input", "photo.jpg") {
		t.Fatalf("output/hidden folders entered the queue: %+v", got)
	}
}

type issue53Clock struct {
	ticks   chan time.Time
	polled  chan struct{}
	active  atomic.Int32
	peak    atomic.Int32
	started atomic.Int32
}

func issue53Runtime(t *testing.T) (*AnyPic, *issue53Clock) {
	t.Helper()
	a := newTestService(t)
	clock := &issue53Clock{ticks: make(chan time.Time), polled: make(chan struct{}, 32)}
	a.watch.newTicker = func() (<-chan time.Time, func()) {
		active := clock.active.Add(1)
		clock.started.Add(1)
		for peak := clock.peak.Load(); active > peak && !clock.peak.CompareAndSwap(peak, active); peak = clock.peak.Load() {
		}
		return clock.ticks, func() { clock.active.Add(-1) }
	}
	a.watch.afterPoll = func() { clock.polled <- struct{}{} }
	t.Cleanup(a.Cleanup)
	return a, clock
}

func issue53Await(t *testing.T, done <-chan struct{}, what string) {
	t.Helper()
	select {
	case <-done:
	case <-time.After(30 * time.Second):
		t.Fatalf("timed out waiting for %s", what)
	}
}

func (clock *issue53Clock) pulse(t *testing.T) {
	t.Helper()
	select {
	case clock.ticks <- time.Time{}: // Timestamp is immaterial; scans use file metadata.
	case <-time.After(30 * time.Second):
		t.Fatal("watcher did not accept injected tick")
	}
	issue53Await(t, clock.polled, "injected poll")
}

func issue53Start(t *testing.T, a *AnyPic, clock *issue53Clock, s Settings) Settings {
	t.Helper()
	next, err := a.SaveSettings(s)
	if err != nil {
		t.Fatal(err)
	}
	issue53Await(t, clock.polled, "startup baseline")
	return next
}

func issue53BatchDone(t *testing.T, a *AnyPic) {
	t.Helper()
	a.mu.Lock()
	done := a.batchDone
	a.mu.Unlock()
	if done == nil {
		t.Fatal("watcher never started a batch")
	}
	issue53Await(t, done, "compression workers")
}

func TestIssue53AutomaticallyQueuesCompressesAndExportsOnlyNewImages(t *testing.T) {
	a, clock := issue53Runtime(t)
	root, output := t.TempDir(), t.TempDir()
	manual := filepath.Join(t.TempDir(), "manual.jpg")
	issue53JPEG(t, manual, 1)
	if _, err := a.AddPaths([]string{manual}); err != nil {
		t.Fatal(err)
	}
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.WatchOutputFolder, s.AutoProcess = "on", root, output, "off"
	s.Format, s.Quality, s.Suffix = "jpeg", 43, "-arrival"
	issue53Start(t, a, clock, s)
	path := filepath.Join(root, "shot.jpg")
	issue53JPEG(t, path, 1)
	original, _ := os.ReadFile(path)
	clock.pulse(t)
	clock.pulse(t)
	issue53BatchDone(t, a)
	state := a.State()
	if len(state.Items) != 2 || state.Items[0].Status != statusReady || state.Items[1].Status != statusDone || !state.Items[1].Watched {
		t.Fatalf("watcher swept the manual queue or failed to process its own item: %+v", state)
	}
	if state.Watch.Processed != 1 || state.Watch.Pending != 0 || state.Settings.Quality != 43 || state.Settings.AutoProcess != "off" {
		t.Fatalf("watch result/settings = %+v", state)
	}
	a.mu.Lock()
	item := *a.items[1]
	a.mu.Unlock()
	if !item.saved || !issue53SameFile(t, filepath.Dir(item.savedPath), output) || filepath.Base(item.savedPath) != "shot-arrival.jpg" {
		t.Fatalf("watched output was not saved: %+v", item)
	}
	if saved, err := os.ReadFile(item.savedPath); err != nil || len(saved) == 0 {
		t.Fatalf("saved output = %d bytes, %v", len(saved), err)
	}
	if after, _ := os.ReadFile(path); !bytes.Equal(after, original) {
		t.Fatal("watcher overwrote the original")
	}
	for range 3 {
		clock.pulse(t)
	}
	if got := a.State(); len(got.Items) != 2 || got.Watch.Processed != 1 {
		t.Fatalf("watcher repeated an unchanged file: %+v", got)
	}
	issue53JPEG(t, path, 2)
	clock.pulse(t)
	clock.pulse(t)
	issue53BatchDone(t, a)
	if got := a.State(); len(got.Items) != 3 || got.Watch.Processed != 2 {
		t.Fatalf("modified path was not processed again: %+v", got)
	}
}

func TestIssue53ArrivalSnapshotSurvivesManualChangesWhileWaiting(t *testing.T) {
	a, clock := issue53Runtime(t)
	root, output := t.TempDir(), t.TempDir()
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.WatchOutputFolder = "on", root, output
	s.Quality, s.Suffix = 41, "-first"
	issue53Start(t, a, clock, s)
	a.mu.Lock()
	a.running = true // A manual pass occupies the existing compression slot.
	a.mu.Unlock()
	issue53JPEG(t, filepath.Join(root, "waiting.jpg"), 1)
	clock.pulse(t) // First observation captures 41/-first.
	s.Quality, s.Suffix = 73, "-second"
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	clock.pulse(t) // Stable, accepted, still waiting behind the manual pass.
	s.Quality, s.Suffix = 91, "-third"
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	a.mu.Lock()
	if len(a.items) != 1 || a.items[0].parameters.quality != 41 || a.items[0].watchJob.settings.Suffix != "-first" {
		t.Errorf("queued watched recipe changed: %+v", a.items)
	}
	a.running = false
	a.mu.Unlock()
	clock.pulse(t)
	issue53BatchDone(t, a)
	state := a.State()
	if state.Items[0].Outcome.OutputName != "waiting-first.jpg" || state.Settings.Quality != 91 || state.Watch.Processed != 1 {
		t.Fatalf("watch batch overwrote settings or used later parameters: %+v", state)
	}
	if clock.started.Load() != 1 {
		t.Fatalf("recipe-only changes restarted the scanner %d times", clock.started.Load())
	}
}

func TestIssue53QueueLimitReportsAndRetainsOverflow(t *testing.T) {
	a, clock := issue53Runtime(t)
	root, output := t.TempDir(), t.TempDir()
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.WatchOutputFolder, s.Suffix = "on", root, output, "-first"
	issue53Start(t, a, clock, s)
	a.mu.Lock()
	for i := range maxBatchSize {
		item := &Item{ID: int64(i + 1), Name: "manual", Status: statusDone}
		a.items = append(a.items, item)
		a.byID[item.ID] = item
	}
	a.nextID = maxBatchSize
	a.mu.Unlock()
	for i := range 3 {
		issue53JPEG(t, filepath.Join(root, fmt.Sprintf("new-%d.jpg", i)), 1)
	}
	clock.pulse(t)
	clock.pulse(t)
	if state := a.State(); state.Watch.Overflow != 3 || len(state.Items) != maxBatchSize {
		t.Fatalf("full queue silently lost files: %+v", state.Watch)
	}
	s.Suffix = "-later"
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	clock.pulse(t)
	if state := a.State(); state.Watch.Overflow != 3 {
		t.Fatalf("overflow was acknowledged/dropped: %+v", state.Watch)
	}
	if _, err := a.Remove([]int64{1, 2, 3}); err != nil {
		t.Fatal(err)
	}
	clock.pulse(t)
	issue53BatchDone(t, a)
	state := a.State()
	if len(state.Items) != maxBatchSize || state.Watch.Overflow != 0 || state.Watch.Processed != 3 {
		t.Fatalf("freed capacity did not retry all pending files: %+v", state.Watch)
	}
	for _, item := range state.Items[maxBatchSize-3:] {
		if item.Outcome == nil || !strings.HasSuffix(item.Outcome.OutputName, "-first.jpg") {
			t.Fatalf("overflow lost its arrival-time recipe: %+v", item)
		}
	}
}

func TestIssue53HotSwitchJoinsBeforeStartingAndCleanupStops(t *testing.T) {
	a, clock := issue53Runtime(t)
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath = "on", t.TempDir()
	issue53Start(t, a, clock, s)
	var previous <-chan struct{}
	for range 2 {
		a.watch.mu.Lock()
		previous = a.watch.done
		a.watch.mu.Unlock()
		s.WatchFolderPath = t.TempDir()
		issue53Start(t, a, clock, s)
		select {
		case <-previous:
		default:
			t.Fatal("new watcher started before old goroutine exited")
		}
	}
	if clock.active.Load() != 1 || clock.peak.Load() != 1 || clock.started.Load() != 3 {
		t.Fatalf("watcher lifetime: active=%d peak=%d starts=%d", clock.active.Load(), clock.peak.Load(), clock.started.Load())
	}
	a.watch.mu.Lock()
	last := a.watch.done
	a.watch.mu.Unlock()
	a.Cleanup()
	issue53Await(t, last, "watcher exit on cleanup")
	if clock.active.Load() != 0 || a.State().Watch.State != "off" {
		t.Fatal("cleanup left a watcher running")
	}
	if err := a.reconfigureWatch(); err != nil || clock.active.Load() != 0 {
		t.Fatal("settings restarted a watcher after cleanup")
	}
}

func TestIssue53RecursiveAndOutputChangesRestartButOffDoesNotLeak(t *testing.T) {
	a, clock := issue53Runtime(t)
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath = "on", t.TempDir()
	issue53Start(t, a, clock, s)
	s.WatchRecursive = "on"
	issue53Start(t, a, clock, s)
	s.WatchOutputFolder = t.TempDir()
	issue53Start(t, a, clock, s)
	s.WatchFolder = "off"
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	if clock.active.Load() != 0 || clock.peak.Load() != 1 || clock.started.Load() != 3 {
		t.Fatalf("switch leaked: active=%d peak=%d starts=%d", clock.active.Load(), clock.peak.Load(), clock.started.Load())
	}
}

func TestIssue53InvalidInputAndOutputTurnOffVisibly(t *testing.T) {
	for _, outputFailure := range []bool{false, true} {
		t.Run(fmt.Sprint(outputFailure), func(t *testing.T) {
			a, clock := issue53Runtime(t)
			s := defaultSettings()
			s.WatchFolder, s.WatchFolderPath = "on", filepath.Join(t.TempDir(), "missing")
			kind := "input"
			if outputFailure {
				s.WatchFolderPath, s.WatchOutputFolder = t.TempDir(), filepath.Join(t.TempDir(), "missing")
				kind = "output"
			}
			next, err := a.SaveSettings(s)
			if err == nil || next.WatchFolder != "off" {
				t.Fatalf("invalid directory remained enabled: %+v, %v", next, err)
			}
			state := a.State()
			if state.Watch.State != "error" || state.Watch.ErrorKind != kind || state.Watch.Error == "" || clock.active.Load() != 0 {
				t.Fatalf("directory failure was hidden: %+v", state.Watch)
			}
			raw, err := os.ReadFile(a.statePath)
			if err != nil {
				t.Fatal(err)
			}
			var saved Settings
			if err := json.Unmarshal(raw, &saved); err != nil || saved.WatchFolder != "off" {
				t.Fatalf("failure did not persist off: %s, %v", raw, err)
			}
		})
	}
}

func TestIssue53RemovedWatchedFolderStopsItsGoroutine(t *testing.T) {
	a, clock := issue53Runtime(t)
	root := filepath.Join(t.TempDir(), "watched")
	if err := os.Mkdir(root, 0o755); err != nil {
		t.Fatal(err)
	}
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath = "on", root
	issue53Start(t, a, clock, s)
	a.watch.mu.Lock()
	done := a.watch.done
	a.watch.mu.Unlock()
	if err := os.Remove(root); err != nil {
		t.Fatal(err)
	}
	clock.pulse(t)
	issue53Await(t, done, "failed input watcher")
	if state := a.State(); state.Watch.State != "error" || state.Settings.WatchFolder != "off" || clock.active.Load() != 0 {
		t.Fatalf("removed directory did not stop cleanly: %+v", state.Watch)
	}
}

func TestIssue53SettingsPersistAndStartupResumes(t *testing.T) {
	a, clock := issue53Runtime(t)
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.WatchRecursive, s.WatchOutputFolder = "on", t.TempDir(), "on", t.TempDir()
	want := issue53Start(t, a, clock, s)
	statePath := a.statePath
	a.Cleanup()
	restarted, nextClock := issue53Runtime(t)
	restarted.statePath = statePath
	restarted.loadSettings()
	if err := restarted.reconfigureWatch(); err != nil {
		t.Fatal(err)
	}
	issue53Await(t, nextClock.polled, "restored baseline")
	if got := restarted.State(); !reflect.DeepEqual(got.Settings, want) || got.Watch.State != "watching" || nextClock.active.Load() != 1 {
		t.Fatalf("restart did not restore watching/settings: %+v", got)
	}
}

func TestIssue53OutputFallbackCollisionAndNoFeedback(t *testing.T) {
	for _, mode := range []string{"override", "folder", "alongside"} {
		t.Run(mode, func(t *testing.T) {
			a, clock := issue53Runtime(t)
			root, ordinary, override := t.TempDir(), t.TempDir(), t.TempDir()
			s := defaultSettings()
			s.WatchFolder, s.WatchFolderPath = "on", root
			s.Format, s.Quality = "jpeg", 41
			dest := root
			if mode != "alongside" {
				s.OutputMode, s.OutputFolder = "folder", ordinary
				dest = ordinary
			}
			if mode == "override" {
				s.WatchOutputFolder, dest = override, override
			}
			collision := filepath.Join(dest, "shot-anypic.jpg")
			if err := os.WriteFile(collision, []byte("keep existing"), 0o600); err != nil {
				t.Fatal(err)
			}
			issue53Start(t, a, clock, s)
			path := filepath.Join(root, "shot.jpg")
			issue53JPEG(t, path, 1)
			clock.pulse(t)
			clock.pulse(t)
			issue53BatchDone(t, a)
			a.mu.Lock()
			savedPath := a.items[0].savedPath
			a.mu.Unlock()
			if !issue53SameFile(t, savedPath, filepath.Join(dest, "shot-anypic 2.jpg")) {
				t.Fatalf("output/collision path = %q", savedPath)
			}
			if data, _ := os.ReadFile(collision); string(data) != "keep existing" {
				t.Fatal("filename collision overwrote an existing file")
			}
			for range 3 {
				clock.pulse(t)
			}
			if got := a.State(); len(got.Items) != 1 || got.Watch.Processed != 1 {
				t.Fatalf("own output fed back into compression: %+v", got.Watch)
			}
			entries, err := os.ReadDir(dest)
			if err != nil {
				t.Fatal(err)
			}
			for _, entry := range entries {
				if strings.HasPrefix(entry.Name(), ".anypic-watch-") {
					t.Fatalf("temporary output left behind: %s", entry.Name())
				}
			}
		})
	}
}

func TestIssue53OutputFailureRemainsVisibleAndStopsInput(t *testing.T) {
	a, clock := issue53Runtime(t)
	root := t.TempDir()
	output := filepath.Join(t.TempDir(), "output")
	if err := os.Mkdir(output, 0o755); err != nil {
		t.Fatal(err)
	}
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.WatchOutputFolder = "on", root, output
	issue53Start(t, a, clock, s)
	if err := os.Remove(output); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(output, []byte("directory replaced"), 0o600); err != nil {
		t.Fatal(err)
	}
	issue53JPEG(t, filepath.Join(root, "shot.jpg"), 1)
	clock.pulse(t)
	clock.pulse(t)
	issue53BatchDone(t, a)
	a.watch.mu.Lock()
	done := a.watch.done
	a.watch.mu.Unlock()
	issue53Await(t, done, "watcher after output failure")
	if got := a.State(); got.Settings.WatchFolder != "off" || got.Watch.State != "error" || got.Watch.ErrorKind != "output" || got.Watch.Processed != 0 {
		t.Fatalf("output failure was reported as a processed file: %+v", got.Watch)
	}
}

func TestIssue53ConcurrentOutputsAndBrokenSymlinkNeverOverwrite(t *testing.T) {
	a := newTestService(t)
	t.Cleanup(a.Cleanup)
	root := t.TempDir()
	path := filepath.Join(root, "shot.jpg")
	issue53JPEG(t, path, 1)
	item := Item{Name: "shot.jpg", Path: path, Dir: root, watchJob: &watchJob{settings: defaultSettings()}}
	outcome := newPassedThroughOutcome(path, item.Name, "JPEG", defaultSettings(), ReasonNotSmaller, OutcomeSnapshot{})
	if runtime.GOOS != "windows" {
		link := filepath.Join(root, "shot-anypic.jpg")
		if err := os.Symlink(filepath.Join(root, "missing.jpg"), link); err != nil {
			t.Fatal(err)
		}
	}
	var wg sync.WaitGroup
	paths := make(chan string, 2)
	errors := make(chan error, 2)
	for range 2 {
		wg.Go(func() {
			path, err := a.saveWatchResult(context.Background(), item, outcome)
			paths <- path
			errors <- err
		})
	}
	wg.Wait()
	first, second := <-paths, <-paths
	if err := <-errors; err != nil {
		t.Fatal(err)
	}
	if err := <-errors; err != nil {
		t.Fatal(err)
	}
	if first == "" || first == second || first == path || second == path {
		t.Fatalf("outputs collided: %q, %q", first, second)
	}
	if runtime.GOOS != "windows" {
		if _, err := os.Readlink(filepath.Join(root, "shot-anypic.jpg")); err != nil {
			t.Fatalf("broken symlink was overwritten: %v", err)
		}
	}
}

func TestIssue53RewrittenQueuedVersionIsNotExportedTwice(t *testing.T) {
	a, clock := issue53Runtime(t)
	root, output := t.TempDir(), t.TempDir()
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.WatchOutputFolder = "on", root, output
	s.Suffix = "-old"
	issue53Start(t, a, clock, s)
	a.mu.Lock()
	a.running = true // Hold both versions behind the manual compression slot.
	a.mu.Unlock()
	path := filepath.Join(root, "shot.jpg")
	issue53JPEG(t, path, 1)
	clock.pulse(t)
	clock.pulse(t)
	s.Suffix = "-new"
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	issue53JPEG(t, path, 2)
	clock.pulse(t)
	clock.pulse(t)
	a.mu.Lock()
	a.running = false
	a.mu.Unlock()
	clock.pulse(t)
	issue53BatchDone(t, a)
	got := a.State()
	if len(got.Items) != 2 || got.Items[0].Status != statusError || got.Items[1].Status != statusDone || got.Watch.Processed != 1 || got.Watch.Failed != 1 {
		t.Fatalf("lost version used the replacement: old=%s new=%s watch=%+v", got.Items[0].Status, got.Items[1].Status, got.Watch)
	}
}

func TestIssue53CleanupWaitsForBatchDoneWithoutHoldingStateLock(t *testing.T) {
	a, clock := issue53Runtime(t)
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath = "on", t.TempDir()
	issue53Start(t, a, clock, s)
	batchDone, canceled, cleaned := make(chan struct{}), make(chan struct{}), make(chan struct{})
	a.mu.Lock()
	a.batchDone = batchDone
	a.cancel = func() { close(canceled) }
	a.mu.Unlock()
	go func() { a.Cleanup(); close(cleaned) }()
	issue53Await(t, canceled, "cleanup cancellation")
	if clock.active.Load() != 0 {
		t.Fatal("cleanup canceled compression before joining the watcher")
	}
	// State needs a.mu, just like workers publishing their last outcome.
	stateRead := make(chan struct{})
	go func() { _ = a.State(); close(stateRead) }()
	issue53Await(t, stateRead, "state access during cleanup join")
	select {
	case <-cleaned:
		t.Fatal("cleanup returned before its compression goroutine exited")
	default:
	}
	close(batchDone)
	issue53Await(t, cleaned, "cleanup after batch done")
	a.mu.Lock()
	a.cancel = nil // The test cancellation channel is deliberately single-use.
	a.mu.Unlock()
}

func TestIssue53ManualAdditionOfTheSameVersionIsNotDuplicated(t *testing.T) {
	a, clock := issue53Runtime(t)
	root := t.TempDir()
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.AutoProcess = "on", root, "off"
	issue53Start(t, a, clock, s)
	path := filepath.Join(root, "manual-shot.jpg")
	issue53JPEG(t, path, 1)
	if _, err := a.AddPaths([]string{path}); err != nil {
		t.Fatal(err)
	}
	clock.pulse(t)
	clock.pulse(t)
	got := a.State()
	if len(got.Items) != 1 || got.Items[0].Status != statusReady || got.Watch.Processed != 0 || got.Watch.Overflow != 0 {
		t.Fatalf("watcher duplicated or swept the manually queued version: items=%d status=%s watch=%+v", len(got.Items), got.Items[0].Status, got.Watch)
	}
	// A later modification is a genuinely new version, even though the path
	// remains in the manual queue with the old input metadata.
	issue53JPEG(t, path, 2)
	clock.pulse(t)
	clock.pulse(t)
	issue53BatchDone(t, a)
	if got := a.State(); len(got.Items) != 2 || got.Items[0].Status != statusReady || got.Watch.Processed != 1 {
		t.Fatalf("existing manual path prevented the modified version: items=%d watch=%+v", len(got.Items), got.Watch)
	}
}

func TestIssue53DirectoryAliasesShareQueuedVersions(t *testing.T) {
	// CI uses /var -> /private/var on macOS and RUNNER~1 -> runneradmin on
	// Windows. A directory link reproduces the same two spellings locally;
	// retain the screenshot format, dimensions and mtime from the CI failures.
	for _, order := range []string{"manual-first", "watch-first"} {
		t.Run(order, func(t *testing.T) {
			a, clock := issue53Runtime(t)
			root := t.TempDir()
			alias := issue53DirectoryAlias(t, root)
			s := defaultSettings()
			s.WatchFolder, s.WatchFolderPath, s.AutoProcess = "on", alias, "off"
			s.Format, s.Quality = "jpeg", 41
			issue53Start(t, a, clock, s)
			path := filepath.Join(root, "manual-shot.jpg")
			aliasPath := filepath.Join(alias, "manual-shot.jpg")
			issue53JPEG(t, path, 1)
			manualFirst := order == "manual-first"
			if manualFirst {
				if _, err := a.AddPaths([]string{aliasPath}); err != nil {
					t.Fatal(err)
				}
			}
			clock.pulse(t)
			clock.pulse(t)
			if !manualFirst {
				issue53BatchDone(t, a)
				if _, err := a.AddPaths([]string{aliasPath}); err != nil {
					t.Fatal(err)
				}
			}
			got := a.State()
			if len(got.Items) != 1 || got.Watch.Pending != 0 || got.Watch.Overflow != 0 {
				t.Fatalf("directory alias duplicated one version: items=%d watch=%+v", len(got.Items), got.Watch)
			}
			wantStatus, wantProcessed := statusDone, 1
			if manualFirst {
				wantStatus, wantProcessed = statusReady, 0
				if got.Items[0].Path != aliasPath {
					t.Fatalf("manual input spelling changed: %q", got.Items[0].Path)
				}
			}
			if got.Items[0].Status != wantStatus || got.Watch.Processed != wantProcessed {
				t.Fatalf("directory alias changed existing task: status=%s watch=%+v", got.Items[0].Status, got.Watch)
			}
			issue53JPEG(t, path, 2)
			clock.pulse(t)
			clock.pulse(t)
			issue53BatchDone(t, a)
			got = a.State()
			if len(got.Items) != 2 || got.Items[0].Status != wantStatus || got.Items[1].Status != statusDone || got.Watch.Processed != wantProcessed+1 {
				t.Fatalf("directory alias hid a modified version: items=%d watch=%+v", len(got.Items), got.Watch)
			}
		})
	}
}

func TestIssue53DirectoryAliasesDoNotConsumeCollectionCapacity(t *testing.T) {
	root := t.TempDir()
	alias := issue53DirectoryAlias(t, root)
	first := filepath.Join(root, "shot-000.jpg")
	issue53JPEG(t, first, 1)
	data, err := os.ReadFile(first)
	if err != nil {
		t.Fatal(err)
	}
	count := maxBatchSize/2 + 1
	paths := make([]string, 0, count*2)
	for i := range count {
		name := fmt.Sprintf("shot-%03d.jpg", i)
		path := filepath.Join(root, name)
		if i > 0 {
			if err := os.WriteFile(path, data, 0o600); err != nil {
				t.Fatal(err)
			}
		}
		paths = append(paths, path, filepath.Join(alias, name))
	}
	images, skipped, overflow := collectImages(paths)
	if len(images) != count || len(skipped) != 0 || overflow != 0 {
		t.Fatalf("aliases consumed capacity twice: images=%d skipped=%d overflow=%d", len(images), len(skipped), overflow)
	}
	if images[0] != first {
		t.Fatalf("collection changed the selected input spelling: %q", images[0])
	}
}

func TestIssue53BeautifyingAWatchResultCreatesAnOrdinaryTask(t *testing.T) {
	a, clock := issue53Runtime(t)
	root := t.TempDir()
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.Quality = "on", root, 41
	issue53Start(t, a, clock, s)
	issue53JPEG(t, filepath.Join(root, "shot.jpg"), 1)
	clock.pulse(t)
	clock.pulse(t)
	issue53BatchDone(t, a)
	s.Quality = 73
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	id := a.State().Items[0].ID
	snapshot, err := a.DecorateItem(id, FrameStyle{Padding: "compact", Shadow: "off", Radius: "none"})
	if err != nil {
		t.Fatal(err)
	}
	if snapshot.Items[0].Watched || snapshot.Items[0].Status != statusReady {
		t.Fatal("beautified input kept the old watcher version and bypassed the ordinary queue")
	}
	a.mu.Lock()
	if a.byID[id].watchJob != nil || a.byID[id].parameters.quality != 73 {
		t.Error("explicit beautify did not capture the current manual recipe")
	}
	a.mu.Unlock()
	clock.pulse(t)
	clock.pulse(t)
	if got := a.State(); len(got.Items) != 1 {
		t.Fatal("watcher duplicated the beautified input already in the manual queue")
	}
}

func TestIssue53FailedWatchItemsCanBeRetriedWithWatchingOff(t *testing.T) {
	a, clock := issue53Runtime(t)
	root := t.TempDir()
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath = "on", root
	issue53Start(t, a, clock, s)
	a.mu.Lock()
	a.running = true
	a.mu.Unlock()
	path := filepath.Join(root, "retry.jpg")
	issue53JPEG(t, path, 1)
	clock.pulse(t)
	clock.pulse(t)
	s.WatchFolder = "off"
	if _, err := a.SaveSettings(s); err != nil {
		t.Fatal(err)
	}
	a.mu.Lock()
	a.running = false
	id := a.items[0].ID
	a.mu.Unlock()
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	if err := a.CompressIDs([]int64{id}, s); err != nil {
		t.Fatal(err)
	}
	issue53BatchDone(t, a)
	if a.State().Items[0].Status != statusError {
		t.Fatal("missing watched source did not produce a real failure")
	}
	// Repair the exact missing version, including mtime, with watching still
	// disabled. Explicit retry must work without waiting for another poll.
	issue53JPEG(t, path, 1)
	a.mu.Lock()
	previous := a.batchDone
	a.mu.Unlock()
	if err := a.CompressFailed(s); err != nil {
		t.Fatal(err)
	}
	a.mu.Lock()
	started := a.batchDone != previous
	a.mu.Unlock()
	if !started {
		t.Fatal("retry skipped watched failures when no watcher was active")
	}
	issue53BatchDone(t, a)
	if got := a.State(); got.Items[0].Status != statusDone || got.Watch.Processed != 1 || clock.active.Load() != 0 {
		t.Fatalf("explicit retry did not finish/save with watching off: status=%s watch=%+v", got.Items[0].Status, got.Watch)
	}
}

func TestIssue53OutputWithoutDirectorySearchPermissionReturnsAnError(t *testing.T) {
	if runtime.GOOS == "windows" || os.Geteuid() == 0 {
		t.Skip("Unix directory search permissions require an unprivileged user")
	}
	a := newTestService(t)
	t.Cleanup(a.Cleanup)
	root, output := t.TempDir(), t.TempDir()
	path := filepath.Join(root, "shot.jpg")
	issue53JPEG(t, path, 1)
	s := defaultSettings()
	s.OutputMode, s.OutputFolder = "folder", output
	item := Item{Name: "shot.jpg", Path: path, Dir: root, watchJob: &watchJob{settings: s}}
	outcome := newPassedThroughOutcome(path, item.Name, "JPEG", s, ReasonNotSmaller, OutcomeSnapshot{})
	if err := os.Chmod(output, 0o600); err != nil {
		t.Fatal(err)
	}
	defer os.Chmod(output, 0o700)
	// ReadDir may still succeed with read permission, while looking up or
	// creating any child needs search permission. Naming must not spin.
	if dest, err := a.saveWatchResult(context.Background(), item, outcome); err == nil || dest != "" {
		t.Fatalf("inaccessible output: dest=%q err=%v", dest, err)
	}
}

func TestIssue53SupersededConfigurationCannotReportANewFolderError(t *testing.T) {
	a, clock := issue53Runtime(t)
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath = "on", t.TempDir()
	issue53Start(t, a, clock, s)
	a.watch.mu.Lock()
	previous := a.watch.generation
	a.watch.mu.Unlock()
	// SaveSettings publishes a requested configuration before stop/join/start.
	// A worker of the old configuration may finish during precisely this gap.
	a.mu.Lock()
	a.settings.WatchFolderPath = t.TempDir()
	a.mu.Unlock()
	a.failWatch(previous, "output", fmt.Errorf("old output is unavailable"))
	if got := a.State(); got.Settings.WatchFolder != "on" || got.Watch.State == "error" {
		t.Fatalf("old worker poisoned the requested folder: %+v", got.Watch)
	}
	if err := a.reconfigureWatch(); err != nil {
		t.Fatal(err)
	}
	issue53Await(t, clock.polled, "new folder baseline")
	if clock.active.Load() != 1 || clock.peak.Load() != 1 || a.State().Watch.State != "watching" {
		t.Fatal("new folder did not survive the stale worker error")
	}
}
