package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/egoist/mygo"
)

const (
	watchPollInterval = 1500 * time.Millisecond
	watchMaxDepth     = 8 // Root is depth 0; directory symlinks are never followed.
)

// WatchStatus is session state, never another settings file. ErrorKind is a
// stable code so the page can relabel an OS error when its language changes.
type WatchStatus struct {
	State     string `json:"state"` // off / starting / watching / error
	Folder    string `json:"folder"`
	Processed int    `json:"processed"`
	Pending   int    `json:"pending"`
	Overflow  int    `json:"overflow"` // Stable files retained for a later poll.
	Skipped   int    `json:"skipped"`
	Failed    int    `json:"failed"`
	ErrorKind string `json:"errorKind"`
	Error     string `json:"error"`
}

var WatchChanged = mygo.NewEvent[WatchStatus]("anypic:watch")

var errWatchVersionChanged = errors.New("watched input changed during export")

type watchConfig struct {
	folder    string
	output    string
	recursive bool
}

func watchConfigOf(s Settings) watchConfig {
	output := s.WatchOutputFolder
	if output == "" && s.OutputMode == "folder" {
		output = s.OutputFolder
	}
	return watchConfig{s.WatchFolderPath, output, s.WatchRecursive == "on"}
}

type watchRuntime struct {
	mu         sync.Mutex
	config     watchConfig
	generation uint64
	cancel     context.CancelFunc
	done       chan struct{}
	closed     bool
	status     WatchStatus
	outputs    map[string]bool
	// Tests drive scans through a channel and acknowledge each completed poll.
	newTicker func() (<-chan time.Time, func())
	afterPoll func()
}

type watchStamp struct {
	size    int64
	modTime int64
}

type watchVersion struct {
	path string
	watchStamp
}

func stampOf(info os.FileInfo) watchStamp {
	return watchStamp{info.Size(), info.ModTime().UnixNano()}
}

type watchCandidate struct {
	path     string
	stamp    watchStamp
	settings Settings
}

type watchJob struct {
	settings   Settings
	stamp      watchStamp
	generation uint64
}

type watchScanner struct {
	root        string
	output      string
	recursive   bool
	initialized bool
	observed    map[string]watchCandidate
	processed   map[string]watchStamp
	skipped     int
}

func newWatchScanner(root, output string, recursive bool) *watchScanner {
	return &watchScanner{
		root: root, output: output, recursive: recursive,
		observed: map[string]watchCandidate{}, processed: map[string]watchStamp{},
	}
}

// scan is a clock-free state transition. The first scan establishes a
// baseline. A new/changed version needs two consecutive identical scans;
// the first observation owns its settings even when capacity is unavailable.
func (w *watchScanner) scan(ctx context.Context, settings Settings, outputs map[string]bool) ([]watchCandidate, error) {
	files := map[string]watchStamp{}
	visited := map[string]bool{}
	var walk func(string, int) error
	walk = func(dir string, depth int) error {
		if err := ctx.Err(); err != nil {
			return err
		}
		if visited[dir] {
			return nil
		}
		visited[dir] = true
		entries, err := os.ReadDir(dir)
		if err != nil {
			if dir != w.root && os.IsNotExist(err) {
				return nil // A child may disappear between two directory reads.
			}
			return err
		}
		for _, entry := range entries {
			if err := ctx.Err(); err != nil {
				return err
			}
			if ignoredWatchName(entry.Name()) || entry.Type()&os.ModeSymlink != 0 {
				continue
			}
			path := filepath.Join(dir, entry.Name())
			if entry.IsDir() {
				if w.recursive && depth < watchMaxDepth && path != w.output {
					if err := walk(path, depth+1); err != nil {
						return err
					}
				}
				continue
			}
			if outputs[path] || !supportedExtensions[strings.ToLower(filepath.Ext(path))] {
				continue
			}
			info, err := entry.Info()
			if err != nil {
				if os.IsNotExist(err) {
					continue
				}
				return err
			}
			if info.Mode().IsRegular() {
				files[path] = stampOf(info)
			}
		}
		return nil
	}
	if err := walk(w.root, 0); err != nil {
		return nil, err
	}
	paths := make([]string, 0, len(files))
	for path := range files {
		paths = append(paths, path)
	}
	sort.Strings(paths)
	var ready []watchCandidate
	for _, path := range paths {
		stamp := files[path]
		if !w.initialized {
			w.processed[path] = stamp
		}
		previous, exists := w.observed[path]
		if !exists || previous.stamp != stamp {
			w.observed[path] = watchCandidate{path, stamp, cloneSettings(settings)}
			continue
		}
		if done, exists := w.processed[path]; exists && done == stamp {
			continue
		}
		if stamp.size > maxFileSize {
			w.skipped++
			w.processed[path] = stamp
			continue
		}
		valid, err := watchImageContent(path)
		if err != nil {
			if os.IsNotExist(err) {
				continue
			}
			return nil, err
		}
		if !valid {
			w.processed[path] = stamp // Text with an image suffix stays quiet.
			continue
		}
		ready = append(ready, previous)
	}
	for path := range w.observed {
		if _, exists := files[path]; !exists {
			delete(w.observed, path) // Reappearance still requires stability.
		}
	}
	w.initialized = true
	return ready, nil
}

func ignoredWatchName(name string) bool {
	if strings.HasPrefix(name, ".") || strings.HasPrefix(name, "~") || strings.HasSuffix(name, "~") {
		return true
	}
	stem := strings.TrimSuffix(strings.ToLower(name), strings.ToLower(filepath.Ext(name)))
	for _, suffix := range []string{".tmp", ".temp", ".part", ".partial", ".crdownload", ".download", ".swp", ".bak"} {
		if strings.HasSuffix(stem, suffix) {
			return true
		}
	}
	return false
}

func watchImageContent(path string) (bool, error) {
	f, err := os.Open(path)
	if err != nil {
		return false, err
	}
	defer f.Close()
	cfg, format, err := decodeImageConfig(f)
	if err != nil || cfg.Width <= 0 || cfg.Height <= 0 {
		return false, nil
	}
	switch format {
	case "jpeg", "png", "webp", "gif", "bmp", "tiff", "heic":
		return true, nil
	}
	return false, nil
}

func readableWatchDirectory(path string) (string, error) {
	if path == "" {
		return "", errors.New("no directory selected")
	}
	abs, err := filepath.Abs(path)
	if err != nil {
		return "", err
	}
	resolved, err := filepath.EvalSymlinks(abs)
	if err != nil {
		return "", err
	}
	if _, err := os.ReadDir(resolved); err != nil {
		return "", err
	}
	return resolved, nil
}

// reconfigureWatch serializes the entire stop/join/start sequence. Disk I/O
// and waiting for done never hold a.mu or watch.mu. Recipe-only changes keep
// the same scanner, including arrival snapshots and its deduplication state.
func (a *AnyPic) reconfigureWatch() error {
	a.watchConfigureMu.Lock()
	defer a.watchConfigureMu.Unlock()
	a.mu.Lock()
	s := cloneSettings(a.settings)
	a.mu.Unlock()
	cfg := watchConfigOf(s)
	a.watch.mu.Lock()
	closed := a.watch.closed || a.clipboardClosed.Load()
	same := a.watch.config == cfg && a.watch.cancel != nil && a.watch.status.State != "error"
	if !closed && s.WatchFolder == "on" && same {
		a.watch.mu.Unlock()
		return nil
	}
	cancel, done := a.watch.cancel, a.watch.done
	a.watch.mu.Unlock()
	if cancel != nil {
		cancel()
		<-done
	}
	a.watch.mu.Lock()
	a.watch.cancel, a.watch.done = nil, nil
	if closed || s.WatchFolder != "on" {
		if a.watch.status.State != "error" || a.watch.config != cfg {
			a.watch.status = WatchStatus{State: "off", Folder: s.WatchFolderPath}
		}
		a.watch.config = cfg
		a.watch.mu.Unlock()
		a.emitWatch()
		return nil
	}
	a.watch.generation++
	generation := a.watch.generation
	a.watch.config = cfg
	a.watch.status = WatchStatus{State: "starting", Folder: cfg.folder}
	a.watch.mu.Unlock()
	a.emitWatch()
	root, err := readableWatchDirectory(cfg.folder)
	if err != nil {
		a.failWatch(generation, "input", err)
		return fmt.Errorf("%s: %w", tr().GoErrWatchInput(), err)
	}
	output := ""
	if cfg.output != "" {
		output, err = readableWatchDirectory(cfg.output)
		if err != nil {
			a.failWatch(generation, "output", err)
			return fmt.Errorf("%s: %w", tr().GoErrWatchOutput(), err)
		}
	}
	ctx, cancel := context.WithCancel(context.Background())
	done = make(chan struct{})
	a.watch.mu.Lock()
	a.watch.cancel, a.watch.done = cancel, done
	factory, afterPoll := a.watch.newTicker, a.watch.afterPoll
	a.watch.mu.Unlock()
	go a.runWatch(ctx, generation, newWatchScanner(root, output, cfg.recursive), factory, afterPoll, done)
	return nil
}

func (a *AnyPic) runWatch(ctx context.Context, generation uint64, scanner *watchScanner, factory func() (<-chan time.Time, func()), afterPoll func(), done chan struct{}) {
	defer close(done)
	if factory == nil {
		factory = func() (<-chan time.Time, func()) {
			ticker := time.NewTicker(watchPollInterval)
			return ticker.C, ticker.Stop
		}
	}
	ticks, stop := factory()
	defer stop()
	poll := func() bool {
		if afterPoll != nil {
			defer afterPoll()
		}
		a.mu.Lock()
		s := cloneSettings(a.settings)
		a.mu.Unlock()
		a.watch.mu.Lock()
		outputs := make(map[string]bool, len(a.watch.outputs))
		for path := range a.watch.outputs {
			outputs[path] = true
		}
		a.watch.mu.Unlock()
		candidates, err := scanner.scan(ctx, s, outputs)
		if err != nil {
			if ctx.Err() == nil {
				a.failWatch(generation, "input", err)
			}
			return false
		}
		if ctx.Err() != nil {
			return false
		}
		paths := make([]string, 0, len(candidates))
		jobs := make(map[string]*watchJob, len(candidates))
		a.mu.Lock()
		queued := make(map[watchVersion]bool, len(a.items))
		for _, item := range a.items {
			queued[watchVersion{item.sourceKey(), item.sourceStamp}] = true
		}
		a.mu.Unlock()
		for _, candidate := range candidates {
			if queued[watchVersion{candidate.path, candidate.stamp}] {
				scanner.processed[candidate.path] = candidate.stamp
				continue // Existing manual tasks retain their own parameters.
			}
			snapshot := cloneSettings(candidate.settings)
			if snapshot.WatchOutputFolder != "" {
				snapshot.OutputMode, snapshot.OutputFolder = "folder", snapshot.WatchOutputFolder
			}
			paths = append(paths, candidate.path)
			jobs[candidate.path] = &watchJob{snapshot, candidate.stamp, generation}
		}
		overflow, skipped := 0, scanner.skipped
		if len(paths) > 0 {
			result, added, _ := a.enqueuePaths(paths, s, jobs, func(path string) {
				scanner.processed[path] = jobs[path].stamp
			})
			overflow = result.Overflow
			skipped += len(result.Skipped)
			acceptedIDs := make(map[int64]bool, len(added))
			for _, item := range added {
				acceptedIDs[item.ID] = true
			}
			for _, item := range result.Snapshot.Items {
				if acceptedIDs[item.ID] && item.watchJob != nil {
					scanner.processed[item.Path] = item.watchJob.stamp
				}
			}
			// Metadata/read failures get one visible count per exact path and
			// version; overflow stays unacknowledged for a later capacity retry.
			scanner.skipped = skipped
		}
		a.watch.mu.Lock()
		if a.watch.generation == generation && a.watch.status.State != "error" {
			a.watch.status.State = "watching"
			a.watch.status.Overflow, a.watch.status.Skipped = overflow, skipped
		}
		a.watch.mu.Unlock()
		// The common batch lock rejects overlap with a manual pass. Only ready
		// watched items participate, with each item's own recipe/destination.
		if ctx.Err() == nil && !a.clipboardClosed.Load() {
			_ = a.startCompressionBatch(s, true, nil, true)
		}
		a.refreshWatchPending(generation)
		return true
	}
	if !poll() {
		return
	}
	for {
		select {
		case <-ctx.Done():
			return
		case _, ok := <-ticks:
			if !ok || !poll() {
				return
			}
		}
	}
}

func (a *AnyPic) watchStatus() WatchStatus {
	a.watch.mu.Lock()
	defer a.watch.mu.Unlock()
	status := a.watch.status
	if status.State == "" {
		status.State = "off"
	}
	return status
}

func (a *AnyPic) emitWatch() { _ = WatchChanged.Broadcast(a.watchStatus()) }

func (a *AnyPic) refreshWatchPending(generation uint64) {
	a.mu.Lock()
	pending := 0
	for _, item := range a.items {
		if item.watchJob != nil && item.watchJob.generation == generation && (item.Status == statusReady || item.Status == statusWorking) {
			pending++
		}
	}
	a.watch.mu.Lock()
	if a.watch.generation == generation {
		a.watch.status.Pending = pending
	}
	a.watch.mu.Unlock()
	a.mu.Unlock()
	a.emitWatch()
}

func (a *AnyPic) finishWatchItem(generation uint64, saved, failed bool) {
	a.watch.mu.Lock()
	if a.watch.generation == generation {
		if saved {
			a.watch.status.Processed++
		}
		if failed {
			a.watch.status.Failed++
		}
	}
	a.watch.mu.Unlock()
	a.refreshWatchPending(generation)
}

func (a *AnyPic) failWatch(generation uint64, kind string, err error) {
	// Lock order matches State: a.mu before watch.mu. A stale worker may
	// finish its saved output, but cannot turn off a newly configured folder.
	a.mu.Lock()
	a.watch.mu.Lock()
	current := a.watch.generation == generation && watchConfigOf(a.settings) == a.watch.config
	if current {
		a.watch.status.State, a.watch.status.ErrorKind, a.watch.status.Error = "error", kind, err.Error()
		if watchConfigOf(a.settings) == a.watch.config {
			a.settings.WatchFolder = "off"
		}
		if a.watch.cancel != nil {
			a.watch.cancel()
		}
	}
	a.watch.mu.Unlock()
	a.mu.Unlock()
	if current {
		_ = a.persistSettings()
		a.emitWatch()
	}
}

func (a *AnyPic) stopWatch() {
	a.watchConfigureMu.Lock()
	defer a.watchConfigureMu.Unlock()
	a.watch.mu.Lock()
	a.watch.closed = true
	cancel, done := a.watch.cancel, a.watch.done
	a.watch.mu.Unlock()
	if cancel != nil {
		cancel()
		<-done
	}
	a.watch.mu.Lock()
	a.watch.cancel, a.watch.done = nil, nil
	a.watch.status.State = "off"
	a.watch.mu.Unlock()
}

func (a *AnyPic) saveWatchResult(ctx context.Context, item Item, outcome *Outcome) (string, error) {
	dir := item.Dir
	if s := item.watchJob.settings; s.OutputMode == "folder" && s.OutputFolder != "" {
		dir = s.OutputFolder
	}
	dir, err := readableWatchDirectory(dir)
	if err != nil {
		return "", err
	}
	// Stage the complete output first. The exclusive final create protects
	// existing files even when another writer wins after uniquePath checked.
	tempDir, err := a.ensureTempDir()
	if err != nil {
		return "", err
	}
	stage, err := os.CreateTemp(tempDir, ".anypic-watch-*.tmp")
	if err != nil {
		return "", err
	}
	defer os.Remove(stage.Name())
	in, err := os.Open(outcome.Path())
	if err != nil {
		stage.Close()
		return "", err
	}
	_, err = io.Copy(stage, watchContextReader{ctx, in})
	in.Close()
	closeErr := stage.Close()
	if err == nil {
		err = closeErr
	}
	if err != nil {
		return "", err
	}
	if outcome.Path() == item.Path && item.watchJob.stamp.size > 0 && !watchSourceMatches(item.Path, item.watchJob.stamp) {
		return "", errWatchVersionChanged
	}
	base := filepath.Join(dir, outcome.Snapshot().OutputName)
	for {
		if err := ctx.Err(); err != nil {
			return "", err
		}
		var lookupErr error
		dest := uniquePath(base, &lookupErr)
		if lookupErr != nil {
			return "", lookupErr
		}
		out, err := os.OpenFile(dest, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
		if os.IsExist(err) {
			continue
		}
		if err != nil {
			return "", err
		}
		a.watch.mu.Lock()
		if a.watch.outputs == nil {
			a.watch.outputs = map[string]bool{}
		}
		a.watch.outputs[dest] = true
		a.watch.mu.Unlock()
		in, err := os.Open(stage.Name())
		if err == nil {
			_, err = io.Copy(out, watchContextReader{ctx, in})
			in.Close()
		}
		closeErr := out.Close()
		if err == nil {
			err = closeErr
		}
		if err != nil {
			_ = os.Remove(dest)
			a.watch.mu.Lock()
			delete(a.watch.outputs, dest)
			a.watch.mu.Unlock()
			return "", err
		}
		return dest, nil
	}
}

func watchSourceMatches(path string, stamp watchStamp) bool {
	info, err := os.Stat(path)
	return err == nil && info.Mode().IsRegular() && stampOf(info) == stamp
}

type watchContextReader struct {
	ctx context.Context
	io.Reader
}

func (r watchContextReader) Read(p []byte) (int, error) {
	if err := r.ctx.Err(); err != nil {
		return 0, err
	}
	return r.Reader.Read(p)
}

// Directory pickers return a path; the page saves its patch through the same
// ordered settings chain as presets, avoiding stale compression parameters.
func (a *AnyPic) ChooseWatchFolder(ctx context.Context) (string, error) {
	return chooseWatchDirectory(ctx, tr().GoDialogWatchFolderTitle())
}

func (a *AnyPic) ChooseWatchOutputFolder(ctx context.Context) (string, error) {
	return chooseWatchDirectory(ctx, tr().GoDialogWatchOutputTitle())
}

func chooseWatchDirectory(ctx context.Context, title string) (string, error) {
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{
		Parent: mygo.CallerWindow(ctx), Title: title,
		ButtonLabel: tr().GoDialogChooseButton(), Directory: true,
	})
	if err != nil || len(paths) == 0 {
		return "", err
	}
	return paths[0], nil
}
