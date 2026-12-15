package main

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"image"
	"image/color"
	"image/draw"
	"image/jpeg"
	"image/png"
	"io"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/disintegration/imaging"
	"github.com/egoist/mygo"
	"github.com/gen2brain/webp"
	_ "golang.org/x/image/bmp"
	_ "golang.org/x/image/tiff"
)

const (
	appVersion = "0.1.0"

	statusReady   = "ready"
	statusWorking = "working"
	statusDone    = "done"
	statusError   = "error"

	thumbMaxSide   = 360
	previewMaxSide = 1600
	maxBatchSize   = 500
	maxFileSize    = 250 << 20
)

var supportedExtensions = map[string]bool{
	".jpg": true, ".jpeg": true, ".png": true, ".webp": true,
	".gif": true, ".bmp": true, ".tif": true, ".tiff": true,
	".heic": true, ".heif": true,
}

// unsupportedImageExtensions are formats a user can reasonably expect an
// image compressor to open but AnyPic cannot decode yet. Folder adds report
// these as skipped; everything else in a folder (.DS_Store, .mov, .txt) is
// ignored instead of turning the toast into noise (round-2 P0-E).
var unsupportedImageExtensions = map[string]bool{
	".avif": true, ".psd": true,
	".raw": true, ".dng": true, ".cr2": true, ".nef": true, ".arw": true,
	".ico": true, ".svg": true, ".jxl": true,
}

// Item is one image in the queue.
type Item struct {
	ID           int64    `json:"id"`
	Name         string   `json:"name"`
	Path         string   `json:"path"`
	Dir          string   `json:"dir"`
	Format       string   `json:"format"`
	Width        int      `json:"width"`
	Height       int      `json:"height"`
	OriginalSize int64    `json:"originalSize"`
	Status       string   `json:"status"`
	Thumb        string   `json:"thumb,omitempty"`
	HasAlpha     bool     `json:"hasAlpha"`
	Outcome      *Outcome `json:"-"`
	// Animated marks a multi-frame GIF/WebP that converts to animated WebP
	// instead of a still re-encode (#8).
	Animated bool `json:"animated"`
	// saved records that a copy of the compressed result already exists
	// outside the session temp directory (an export wrote it), so quitting
	// will not lose it. See UnsavedResults. savedPath is where that copy is.
	saved     bool
	savedPath string
	// clipboardLease is the ownership token a successful raw-capture write
	// returned; it stays valid only while the clipboard still holds that
	// write. clipboardPixels identifies an image AnyPic did not write (a
	// paste) by decoded pixels. Either proof lets the compressed result
	// replace the right image without clobbering a newer user copy.
	clipboardLease     uint64
	clipboardPixels    [32]byte
	clipboardHasPixels bool
	// parameters is captured at enqueue and replaced only by an explicit
	// manual parameter change; selecting/editing a preset never replaces it.
	parameters *compressionParameters
	// Watched items own their arrival-time recipe and output destination (#53).
	Watched  bool `json:"watched,omitempty"`
	watchJob *watchJob
	// Shared manual/watch additions can acknowledge the same input version
	// without creating a second task, while a later modification is new.
	sourceStamp watchStamp
	// Resolve aliases once, outside the state lock, for queue identity only.
	// Path retains the user's spelling (macOS /var and Windows short paths).
	sourcePathKey string
}

type ItemSnapshot struct {
	Item
	Outcome *OutcomeSnapshot `json:"outcome"`
}

func (item Item) snapshot() ItemSnapshot {
	snapshot := ItemSnapshot{Item: item}
	if item.Outcome != nil {
		result := item.Outcome.Snapshot()
		snapshot.Outcome = &result
		if item.Outcome.Successful() {
			snapshot.Width, snapshot.Height = result.Width, result.Height
			snapshot.HasAlpha = result.HasAlpha
		}
	}
	return snapshot
}

func (item Item) resultPath() string {
	if item.Outcome != nil && item.Outcome.Successful() && item.Outcome.Path() != "" {
		return item.Outcome.Path()
	}
	return item.Path
}

func (item Item) sourceKey() string {
	if item.sourcePathKey != "" {
		return item.sourcePathKey
	}
	return item.Path // Single-result helpers can construct items without enqueue.
}

func (item Item) completed() bool {
	return item.Status == statusDone && item.Outcome != nil && item.Outcome.Successful()
}

// Settings are the compression preferences, persisted between launches.
type Settings struct {
	Format       string `json:"format"`
	Quality      int    `json:"quality"`
	MaxDimension int    `json:"maxDimension"`
	OutputMode   string `json:"outputMode"`
	OutputFolder string `json:"outputFolder"`
	Suffix       string `json:"suffix"`
	Theme        string `json:"theme"`
	// Language is the language the interface shows: "system", "zh-Hans" or
	// "en" (#32).
	Language string `json:"language"`
	// AutoProcess compresses additions — files, folders and captures —
	// without the extra compress/export clicks: "on" or "off".
	AutoProcess string `json:"autoProcess"`
	// ScreenshotShortcut is the global accelerator that starts a capture.
	ScreenshotShortcut string `json:"screenshotShortcut"`
	// ScreenshotClipboard keeps a fresh capture on the clipboard: "on" or
	// "off". The capture tools write to the clipboard themselves, so "off"
	// clears it again once the image has been read.
	ScreenshotClipboard string `json:"screenshotClipboard"`
	// ScreenshotPipeline compresses a fresh capture and puts the compressed
	// result on the clipboard when it finishes: "on" or "off". It is opt-in
	// (default off) because it overwrites the clipboard the screenshot tool
	// just filled. With it on, the raw capture is written there first, so
	// pasting while compression runs still gets the shot; the compressed
	// result only replaces AnyPic's own copy. Requires ScreenshotClipboard.
	ScreenshotPipeline string `json:"screenshotPipeline"`
	// ScreenshotTool selects the Windows capture path: "anypic" (AnyPic's
	// own per-monitor region selector) or "system" (the Snipping Tool
	// through ms-screenclip). Other platforms ignore it. A failed or black
	// built-in capture falls back to the system tool on its own, with a
	// notice; this preference is the user's deliberate choice to skip it.
	ScreenshotTool string `json:"screenshotTool"`
	// TargetSize caps each result at this many bytes; 0 leaves the quality
	// setting in charge. JPEG, WebP and animated WebP search their quality to
	// meet it. PNG is lossless, so a PNG result can only report that it could
	// not.
	TargetSize int64 `json:"targetSize"`
	// HideDockWhenTray removes the Dock icon while the window is hidden to
	// the tray: "on" or "off". macOS only.
	HideDockWhenTray string `json:"hideDockWhenTray"`
	// OpenAtLogin starts AnyPic when the user logs in: "on" or "off". The
	// system login item is toggled through mygo, not stored only here.
	OpenAtLogin string   `json:"openAtLogin"`
	Presets     []Preset `json:"presets"`
	// ActivePreset is empty after a manual compression parameter change.
	ActivePreset string `json:"activePreset"`
	// WatchFolder enables the watched-folder flow (#53): "on" or "off". New
	// supported images in WatchFolderPath join the queue and are compressed
	// with the parameters captured when they arrive.
	WatchFolder string `json:"watchFolder"`
	// WatchFolderPath is the directory being watched; empty means none chosen.
	WatchFolderPath string `json:"watchFolderPath"`
	// WatchRecursive includes subdirectories of the watched folder: "on" or
	// "off" (default off, so a screenshot folder is just its own files).
	WatchRecursive string `json:"watchRecursive"`
	// WatchOutputFolder receives the watched flow's saved results. Empty
	// follows the ordinary output behaviour: OutputFolder in "folder" mode,
	// otherwise beside each original.
	WatchOutputFolder string `json:"watchOutputFolder"`
}

// Batch is the state of a running compression pass.
type Batch struct {
	Running  bool `json:"running"`
	Total    int  `json:"total"`
	Done     int  `json:"done"`
	Failed   int  `json:"failed"`
	Canceled bool `json:"canceled"`
	Watched  bool `json:"watched,omitempty"`
}

// Snapshot is everything the page needs to draw the queue.
type Snapshot struct {
	Items    []ItemSnapshot `json:"items"`
	Settings Settings       `json:"settings"`
	Batch    Batch          `json:"batch"`
	Watch    WatchStatus    `json:"watch"`
}

// SkippedFile says why a file was not added.
type SkippedFile struct {
	Name   string `json:"name"`
	Reason string `json:"reason"`
}

// AddResult reports what AddPaths accepted.
type AddResult struct {
	Snapshot Snapshot      `json:"snapshot"`
	Added    int           `json:"added"`
	Skipped  []SkippedFile `json:"skipped"`
	// Overflow is how many supported images were not added because one add
	// is capped at maxBatchSize. One aggregate number is reported instead of
	// one SkippedFile per image: a 520-file drop should say "20 over the
	// limit", not omit them (round-2 P0-D).
	Overflow int `json:"overflow"`
	// Copied reports that a screenshot was put on the clipboard.
	Copied bool `json:"copied"`
	// Notice reports that a capture had to take another path: the built-in
	// Windows selector could not see the screen ("overlay-black") or failed
	// ("overlay-failed"), and the system screenshot tool took the shot. The
	// page shows the matching message; empty on every ordinary capture.
	Notice string `json:"notice,omitempty"`
}

// Preview holds before and after previews for the comparison view.
type Preview struct {
	Before       string `json:"before"`
	After        string `json:"after"`
	Width        int    `json:"width"`
	Height       int    `json:"height"`
	BeforeWidth  int    `json:"beforeWidth"`
	BeforeHeight int    `json:"beforeHeight"`
	AfterWidth   int    `json:"afterWidth"`
	AfterHeight  int    `json:"afterHeight"`
}

// ExportResult reports where compressed images went.
type ExportResult struct {
	Count    int      `json:"count"`
	Folder   string   `json:"folder"`
	Paths    []string `json:"paths"`
	Canceled bool     `json:"canceled"`
}

// AppInfo describes the runtime of the app.
type AppInfo struct {
	Version            string `json:"version"`
	Platform           string `json:"platform"`
	Arch               string `json:"arch"`
	GoVersion          string `json:"goVersion"`
	ScreenshotShortcut string `json:"screenshotShortcut"`
	ScreenshotActive   bool   `json:"screenshotActive"`
}

// AnyPic is the service bound to the frontend.
type AnyPic struct {
	mu sync.Mutex

	items     []*Item
	byID      map[int64]*Item
	nextID    int64
	settings  Settings
	batch     Batch
	running   bool
	cancel    context.CancelFunc
	batchDone chan struct{}

	statePath string
	tempDir   string
	thumbSem  chan struct{}
	// Serialize writers so rapid preset/parameter changes cannot leave an
	// older snapshot on disk after a newer write has completed.
	settingsWriteMu sync.Mutex

	// watch is the polled watched-folder flow (#53); watchConfigureMu
	// serializes starting and stopping it. The runtime has its own lock so a
	// tick never holds a.mu while reading the disk.
	watch            watchRuntime
	watchConfigureMu sync.Mutex

	// Clipboard copies outlive queue results. Writes are serialized, but quit
	// must not wait for a worker that is waiting on the native UI thread.
	clipboardCopyMu sync.Mutex
	clipboardClosed atomic.Bool
	clipboardCopies []string

	// The updater's remembered check result; downloading guards one
	// installer download at a time, and pendingInstaller is the one path
	// InstallUpdate may open (set on Windows and macOS).
	updateInfo       *UpdateInfo
	downloading      atomic.Bool
	pendingInstaller string

	// quitConfirmed records that the page resolved an interrupted quit (the
	// unsaved-results prompt) or already confirmed one on its own (the
	// update installer), so OnBeforeQuit may let the next quit through.
	quitConfirmed atomic.Bool

	// Files the OS handed over before the page was ready to listen (#6).
	pendingOpen  []string
	pageAttached bool

	// lastResultID is the last image whose compression finished, for the
	// tray's "copy the last compressed result again". 0 means none yet.
	lastResultID int64
}

// ItemChanged is sent whenever an image changes while a batch runs.
var ItemChanged = mygo.NewEvent[ItemSnapshot]("anypic:item")

// OpenRequested tells the page that the OS handed the app a file: a file
// association, a Dock drop, or a command line path.
var OpenRequested = mygo.NewEvent[string]("anypic:open")

// BatchChanged is sent while a compression batch progresses.
var BatchChanged = mygo.NewEvent[Batch]("anypic:batch")

// CommandRequested lets the native menu ask the page to do something.
var CommandRequested = mygo.NewEvent[string]("anypic:command")

// NewAnyPic creates the service and loads persisted settings.
func NewAnyPic() *AnyPic {
	cleanupStaleShotDirs()
	if cache, err := mygo.App.Path(mygo.PathCache); err == nil {
		cleanupStaleClipboardDirs(cache)
	}
	a := &AnyPic{
		byID:     map[int64]*Item{},
		settings: defaultSettings(),
		thumbSem: make(chan struct{}, 3),
	}
	if dir, err := mygo.App.Path(mygo.PathUserData); err == nil {
		a.statePath = filepath.Join(dir, "settings.json")
		a.loadSettings()
	}
	// A watched folder saved in settings.json resumes before the page loads.
	_ = a.reconfigureWatch()
	return a
}

func defaultSettings() Settings {
	return Settings{
		Format:              "auto",
		Quality:             82,
		OutputMode:          "alongside",
		Suffix:              "-anypic",
		Theme:               "system",
		Language:            "system",
		AutoProcess:         "on",
		ScreenshotShortcut:  DefaultScreenshotShortcut,
		ScreenshotClipboard: "on",
		ScreenshotPipeline:  "off",
		ScreenshotTool:      "anypic",
		HideDockWhenTray:    "on",
		OpenAtLogin:         "off",
		Presets:             defaultPresets(),
		// Watching is opt-in; an old settings file has none of its fields.
		WatchFolder:    "off",
		WatchRecursive: "off",
	}
}

func (a *AnyPic) loadSettings() {
	data, err := os.ReadFile(a.statePath)
	if err != nil {
		return
	}
	var s Settings
	if json.Unmarshal(data, &s) != nil {
		return
	}
	a.settings = normalizeSettings(s)
	// An explicit choice is known before the app is ready; "system" waits for
	// the desktop's languages (resolveLanguageNow, called at ready).
	if a.settings.Language != "system" {
		uiLang.Store(a.settings.Language)
	}
}

// State returns a snapshot of the queue.
func (a *AnyPic) State() Snapshot {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.snapshotLocked()
}

// HideDockWhenTray reports whether the Dock icon should be removed while the
// window is hidden to the tray.
func (a *AnyPic) HideDockWhenTray() bool {
	a.mu.Lock()
	defer a.mu.Unlock()
	return a.settings.HideDockWhenTray != "off"
}

// AddPaths adds files, or the images inside directories. Adding while a
// batch runs is allowed: the new images wait for the next pass, which the
// automatic flow starts as soon as the current one finishes.
func (a *AnyPic) AddPaths(paths []string) (AddResult, error) {
	return a.addPaths(paths)
}

// PasteImage stores the image currently on the clipboard in Pictures/AnyPic,
// the same place screenshots live, and adds it to the queue. An explicit paste
// is the only moment AnyPic reads the clipboard for images.
func (a *AnyPic) PasteImage() (AddResult, error) {
	data := clipboardReadImage()
	if len(data) == 0 {
		return AddResult{}, errNoClipboardImage
	}
	base, err := mygo.App.Path(mygo.PathPictures)
	if err != nil || base == "" {
		base, err = mygo.App.Path(mygo.PathUserData)
		if err != nil {
			return AddResult{}, errors.New(tr().GoErrNoSaveLocation())
		}
	}
	path, err := savePastedImage(data, base, time.Now().Format("2006-01-02 15.04.05"))
	if err != nil {
		return AddResult{}, fmt.Errorf("%s: %w", tr().GoErrSavePaste(), err)
	}
	result, err := a.AddPaths([]string{path})
	if err != nil {
		return AddResult{}, fmt.Errorf("%s: %w", tr().GoErrPastedNotQueued(path), err)
	}
	// The pipeline may replace the clipboard with this image's compressed
	// result later; remember its decoded pixels. There is no ownership lease:
	// the user, not AnyPic, wrote this image, so pixels are the only identity
	// that survives Windows/Linux re-encoding.
	a.rememberClipboardImage(path, data, 0)
	return result, nil
}

// savePastedImage writes a clipboard image into base/AnyPic and never
// overwrites an earlier paste. base is injected so tests do not touch the
// user's pictures folder.
func savePastedImage(data []byte, base, stamp string) (string, error) {
	if len(data) == 0 {
		return "", errNoClipboardImage
	}
	dir := filepath.Join(base, "AnyPic")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return "", err
	}
	path := uniquePath(filepath.Join(dir, tr().GoPastedName(stamp)+".png"))
	if err := os.WriteFile(path, data, 0o644); err != nil {
		return "", err
	}
	return path, nil
}

// OpenFile receives a path the OS opened with the app: a file association,
// a drop on the Dock or taskbar icon, or a command line argument (#6).
// Until the page drains the buffer it queues there; afterwards it goes out
// as an event.
func (a *AnyPic) OpenFile(path string) {
	a.mu.Lock()
	if !a.pageAttached {
		a.pendingOpen = append(a.pendingOpen, path)
		a.mu.Unlock()
		return
	}
	a.mu.Unlock()
	_ = OpenRequested.Broadcast(path)
}

// TakePendingOpen returns the paths opened before the page was ready and
// marks the page attached, so later opens arrive as events instead.
func (a *AnyPic) TakePendingOpen() []string {
	a.mu.Lock()
	defer a.mu.Unlock()
	a.pageAttached = true
	paths := a.pendingOpen
	a.pendingOpen = nil
	return paths
}

// PickFiles shows the native open dialog and adds the chosen files.
func (a *AnyPic) PickFiles(ctx context.Context) (AddResult, error) {
	paths, err := mygo.Dialog.Open(mygo.OpenDialogOptions{
		Parent:      mygo.CallerWindow(ctx),
		Title:       tr().GoDialogPickTitle(),
		ButtonLabel: tr().GoDialogAddButton(),
		Message:     tr().GoDialogPickMessage(),
		Multiple:    true,
		Filters: []mygo.FileFilter{
			{Name: tr().GoDialogImagesFilter(), Extensions: []string{"jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "heif"}},
		},
	})
	if err != nil {
		return AddResult{}, err
	}
	if len(paths) == 0 {
		a.mu.Lock()
		snap := a.snapshotLocked()
		a.mu.Unlock()
		return AddResult{Snapshot: snap}, nil
	}
	return a.AddPaths(paths)
}

func (a *AnyPic) addPaths(paths []string) (AddResult, error) {
	a.mu.Lock()
	s := cloneSettings(a.settings)
	a.mu.Unlock()
	result, _, err := a.enqueuePaths(paths, s, nil, nil)
	return result, err
}

// inputPathKey makes directory/file aliases share queue identity. Keep the
// original path for reads, display and output names; read failures are still
// reported by enqueuePaths when an input cannot be resolved.
func inputPathKey(path string) string {
	abs, err := filepath.Abs(path)
	if err != nil {
		return filepath.Clean(path)
	}
	if resolved, err := filepath.EvalSymlinks(abs); err == nil {
		return resolved
	}
	return abs
}

// enqueuePaths shares decoding and queue insertion with the watcher. A watch
// job permits another version of an existing path and freezes its recipe.
func (a *AnyPic) enqueuePaths(paths []string, s Settings, jobs map[string]*watchJob, rejected func(string)) (AddResult, []*Item, error) {
	parameters := parametersOf(s)
	var candidates []string
	var skipped []SkippedFile
	overflow := 0
	if jobs == nil {
		candidates, skipped, overflow = collectImages(paths)
	} else {
		// The scanner already checked extensions and content. Bound metadata
		// and decoding work as well as insertion when the queue is full.
		a.mu.Lock()
		capacity := max(0, maxBatchSize-len(a.items))
		a.mu.Unlock()
		candidates = paths[:min(len(paths), capacity)]
		overflow = len(paths) - len(candidates)
	}
	skipFile := func(path, reason string) {
		skipped = append(skipped, SkippedFile{Name: filepath.Base(path), Reason: reason})
		if rejected != nil {
			rejected(path)
		}
	}

	a.mu.Lock()
	existing := make(map[string]bool, len(a.items))
	for _, item := range a.items {
		existing[item.sourceKey()] = true
	}
	// Copy cached identities under the lock; path resolution and image
	// decoding happen outside so the UI never waits on a large photo.
	a.mu.Unlock()

	var newItems []*Item
	for _, path := range candidates {
		pathKey := inputPathKey(path)
		info, err := os.Stat(path)
		if err != nil {
			skipFile(path, tr().GoSkippedUnreadable())
			continue
		}
		if info.Size() > maxFileSize {
			skipFile(path, tr().GoSkippedTooLarge())
			continue
		}
		if existing[pathKey] && jobs[path] == nil {
			continue
		}
		if job := jobs[path]; job != nil && stampOf(info) != job.stamp {
			continue // The writer resumed after the stability check; try next poll.
		}

		frames, err := animationFrameCount(path)
		if err != nil {
			skipFile(path, tr().GoSkippedUnreadable())
			continue
		}

		f, err := os.Open(path)
		if err != nil {
			skipFile(path, tr().GoSkippedUnreadable())
			continue
		}
		cfg, format, err := decodeImageConfig(f)
		f.Close()
		status := statusReady
		var outcome *Outcome
		if err != nil {
			if !isHEICPath(path) && format != "heic" {
				skipFile(path, tr().GoSkippedUnsupported())
				continue
			}
			// A damaged or unsupported HEIC remains visible and retryable,
			// including when its header cannot supply dimensions (#51).
			format = "heic"
			status = statusError
			outcome = newFailedOutcome(imageDecodeFailure(err, true))
		}
		item := &Item{
			Name:          filepath.Base(path),
			Path:          path,
			Dir:           filepath.Dir(path),
			Format:        displayFormat(format),
			Width:         cfg.Width,
			Height:        cfg.Height,
			OriginalSize:  info.Size(),
			Status:        status,
			Outcome:       outcome,
			Animated:      frames > 1,
			parameters:    &parameters,
			sourceStamp:   stampOf(info),
			sourcePathKey: pathKey,
		}
		if job := jobs[path]; job != nil {
			p := parametersOf(job.settings)
			item.parameters = &p
			item.Watched, item.watchJob = true, job
		}
		newItems = append(newItems, item)
		existing[pathKey] = true
	}

	a.mu.Lock()
	accepted := newItems[:0]
	for _, item := range newItems {
		duplicate := false
		for _, queued := range a.items {
			if queued.sourceKey() == item.sourceKey() && (!item.Watched || queued.sourceStamp == item.sourceStamp) {
				duplicate = true
				break
			}
		}
		if duplicate {
			if item.Watched && rejected != nil {
				rejected(item.Path)
			}
			continue
		}
		if item.Watched && (a.clipboardClosed.Load() || len(a.items) >= maxBatchSize) {
			overflow++
			continue
		}
		a.nextID++
		item.ID = a.nextID
		a.items = append(a.items, item)
		a.byID[item.ID] = item
		accepted = append(accepted, item)
	}
	newItems = accepted
	snap := a.snapshotLocked()
	a.mu.Unlock()

	for _, item := range newItems {
		if item.Watched {
			a.mu.Lock()
			snapshot := item.snapshot()
			a.mu.Unlock()
			_ = ItemChanged.Broadcast(snapshot)
		} else {
			go a.makeThumb(item.ID)
		}
	}

	return AddResult{Snapshot: snap, Added: len(newItems), Skipped: skipped, Overflow: overflow}, newItems, nil
}

// Remove deletes images from the queue.
func (a *AnyPic) Remove(ids []int64) (Snapshot, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.running {
		return Snapshot{}, errors.New(tr().GoErrBusyRemove())
	}
	drop := make(map[int64]bool, len(ids))
	for _, id := range ids {
		drop[id] = true
	}
	kept := a.items[:0]
	for _, item := range a.items {
		if drop[item.ID] {
			if a.lastResultID == item.ID {
				a.lastResultID = 0
			}
			a.resetOutcome(item)
			delete(a.byID, item.ID)
			continue
		}
		kept = append(kept, item)
	}
	a.items = kept
	return a.snapshotLocked(), nil
}

// Clear empties the queue.
func (a *AnyPic) Clear() (Snapshot, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.running {
		return Snapshot{}, errors.New(tr().GoErrBusyClear())
	}
	for _, item := range a.items {
		a.resetOutcome(item)
	}
	a.items = nil
	a.byID = map[int64]*Item{}
	a.nextID = 0
	a.batch = Batch{}
	a.lastResultID = 0
	return a.snapshotLocked(), nil
}

// setOpenAtLogin mirrors the preference to the system's login items. A
// variable so tests can refuse it without touching the real ones.
var setOpenAtLogin = func(on bool) error { return mygo.App.SetOpenAtLogin(on) }

// SaveSettings validates and persists settings.
func (a *AnyPic) SaveSettings(s Settings) (Settings, error) {
	s = normalizeSettings(s)
	a.mu.Lock()
	// The shortcut is only changed through SetScreenshotShortcut, which also
	// rebinds it; a stale page must not persist a binding it did not make.
	s.ScreenshotShortcut = a.settings.ScreenshotShortcut
	openAtLogin := s.OpenAtLogin == "on"
	changed := s.OpenAtLogin != a.settings.OpenAtLogin
	languageChanged := s.Language != a.settings.Language
	// Preserve the existing manual "recompress" workflow. Preset selection
	// carries its ID and must not change already queued images' parameters.
	if s.ActivePreset == "" && parametersOf(s) != parametersOf(a.settings) {
		parameters := parametersOf(s)
		for _, item := range a.items {
			if !item.Watched {
				item.parameters = &parameters
			}
		}
	}
	a.settings = cloneSettings(s)
	a.mu.Unlock()
	// Menus, dialogs and later errors take the new language at once (#32).
	if languageChanged {
		changeLanguage(s.Language)
		notifyLanguageChanged()
	}
	// Mirror the preference to the system login item before persisting; if
	// the system refuses, the stored value follows what the system has.
	if changed {
		if err := setOpenAtLogin(openAtLogin); err != nil {
			a.mu.Lock()
			a.settings.OpenAtLogin = "off"
			a.mu.Unlock()
			if openAtLogin {
				s.OpenAtLogin = "off"
			}
			_ = a.persistSettings()
			// The system's reason follows our own words (#32): on its own it
			// is the framework's English, whatever the app shows.
			return s, fmt.Errorf("%s: %w", tr().GoErrLoginItem(), err)
		}
	}
	watchErr := a.reconfigureWatch()
	a.mu.Lock()
	s = cloneSettings(a.settings)
	a.mu.Unlock()
	if err := a.persistSettings(); err != nil {
		return s, err
	}
	return s, watchErr
}

// OpenAtLoginSetting reports the app's startup-at-login preference as the
// system sees it, so a stale page or another way of toggling the login item
// keeps the switch honest.
func (a *AnyPic) OpenAtLoginSetting() (bool, error) {
	enabled := mygo.App.OpenAtLogin()
	a.mu.Lock()
	if (a.settings.OpenAtLogin == "on") != enabled {
		a.settings.OpenAtLogin = map[bool]string{true: "on", false: "off"}[enabled]
		_ = a.persistSettings()
	}
	a.mu.Unlock()
	return enabled, nil
}

// SetScreenshotShortcut rebinds the global screenshot shortcut and saves it.
// An empty accelerator restores the default.
func (a *AnyPic) SetScreenshotShortcut(acc string) (Settings, error) {
	acc = strings.TrimSpace(acc)
	if acc == "" {
		acc = DefaultScreenshotShortcut
	}
	a.mu.Lock()
	prev := a.settings.ScreenshotShortcut
	a.mu.Unlock()
	if acc == prev {
		return a.State().Settings, nil
	}
	if err := replaceScreenshotShortcut(prev, acc); err != nil {
		return a.State().Settings, fmt.Errorf("%s", tr().GoErrShortcutTaken(acc))
	}
	a.mu.Lock()
	a.settings.ScreenshotShortcut = acc
	s := cloneSettings(a.settings)
	a.mu.Unlock()
	if err := a.persistSettings(); err != nil {
		return s, err
	}
	return s, nil
}

// SetShortcutRecording releases the global binding while the page records a
// new accelerator, so pressing the old one does not start a capture.
func (a *AnyPic) SetShortcutRecording(active bool) {
	a.mu.Lock()
	acc := a.settings.ScreenshotShortcut
	a.mu.Unlock()
	shortcutMu.Lock()
	defer shortcutMu.Unlock()
	if active {
		mygo.GlobalShortcut.Unregister(acc)
		return
	}
	if !mygo.GlobalShortcut.IsRegistered(acc) {
		_ = mygo.GlobalShortcut.Register(acc, screenshotRequested)
	}
}

// RegisterScreenshotShortcut binds the stored shortcut once the app is ready.
func (a *AnyPic) RegisterScreenshotShortcut() error {
	a.mu.Lock()
	acc := a.settings.ScreenshotShortcut
	a.mu.Unlock()
	return replaceScreenshotShortcut("", acc)
}

// DecorateItem re-renders an image in the queue with the given FrameStyle —
// the beautify workbench's apply — and makes the decorated file the item's
// new source. The original file stays on disk untouched; the decorated image
// is written beside it as 原名-美化.png and the item resets to ready so the
// automatic flow picks it up.
func (a *AnyPic) DecorateItem(id int64, style FrameStyle) (Snapshot, error) {
	style = normalizeFrameStyle(style)

	a.mu.Lock()
	if a.running {
		a.mu.Unlock()
		return Snapshot{}, errors.New(tr().GoErrBusy())
	}
	item := a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return Snapshot{}, errors.New(tr().GoErrNoItem())
	}
	if item.Animated {
		// Beautify re-renders the source as a still PNG; an animation would
		// silently lose its frames.
		a.mu.Unlock()
		return Snapshot{}, errors.New(tr().GoErrAnimatedBeautify())
	}
	path, dir, name := item.Path, item.Dir, item.Name
	a.mu.Unlock()

	f, err := os.Open(path)
	if err != nil {
		return Snapshot{}, errors.New(tr().GoErrReadImage())
	}
	img, err := decodeImage(f, true)
	f.Close()
	if err != nil {
		return Snapshot{}, errors.New(tr().GoErrDecodeImage())
	}

	out := decorateScreenshot(img, style)
	var buf bytes.Buffer
	enc := png.Encoder{CompressionLevel: png.DefaultCompression}
	if err := enc.Encode(&buf, out); err != nil {
		return Snapshot{}, errors.New(tr().GoErrEncodeBeautify())
	}

	dest := uniquePath(filepath.Join(dir, outputFilename(name, tr().GoDecoratedSuffix(), "png")))
	if err := os.WriteFile(dest, buf.Bytes(), 0o644); err != nil {
		return Snapshot{}, errors.New(tr().GoErrSaveBeautify())
	}
	decoratedInfo, _ := os.Stat(dest)
	decoratedPathKey := inputPathKey(dest)

	a.mu.Lock()
	if a.running {
		// A pass may have started while the image was being decorated; the
		// batch owns the item's status, so step aside and clean up.
		a.mu.Unlock()
		_ = os.Remove(dest)
		return Snapshot{}, errors.New(tr().GoErrBusy())
	}
	item = a.byID[id]
	if item == nil {
		// The item was removed while the image was being decorated.
		a.mu.Unlock()
		_ = os.Remove(dest)
		return Snapshot{}, errors.New(tr().GoErrNoItem())
	}
	a.resetOutcome(item)
	item.Path = dest
	item.sourcePathKey = decoratedPathKey
	item.Dir = dir
	item.Name = filepath.Base(dest)
	item.Format = "PNG"
	item.OriginalSize = int64(buf.Len())
	item.Width = out.Bounds().Dx()
	item.Height = out.Bounds().Dy()
	item.Status = statusReady
	if decoratedInfo != nil {
		item.sourceStamp = stampOf(decoratedInfo)
	}
	if item.Watched {
		// Beautify explicitly creates a new manual input. The old watcher
		// source/version and frozen recipe must not own these new pixels.
		parameters := parametersOf(a.settings)
		item.parameters = &parameters
		item.Watched, item.watchJob = false, nil
	}
	snapshot := item.snapshot()
	snap := a.snapshotLocked()
	a.mu.Unlock()

	go a.makeThumb(id)
	_ = ItemChanged.Broadcast(snapshot)
	return snap, nil
}

// PreviewDecorated renders the beautify workbench preview for one item at the
// page's preview scale, together with its source content bounds for redaction
// input. It is read-only: nothing is written.
func (a *AnyPic) PreviewDecorated(id int64, style FrameStyle) (DecoratedPreview, error) {
	a.mu.Lock()
	item := a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return DecoratedPreview{}, errors.New(tr().GoErrNoItem())
	}
	if item.Animated {
		a.mu.Unlock()
		return DecoratedPreview{}, errors.New(tr().GoErrAnimatedBeautify())
	}
	path := item.Path
	a.mu.Unlock()

	f, err := os.Open(path)
	if err != nil {
		return DecoratedPreview{}, errors.New(tr().GoErrReadImage())
	}
	img, err := decodeImage(f, true)
	f.Close()
	if err != nil {
		return DecoratedPreview{}, errors.New(tr().GoErrDecodeImage())
	}

	// Render the frame at the preview's own scale instead of drawing a
	// 4600px canvas for a 1600px stage. decorateScaled computes the geometry
	// at full size and shrinks every length together, so the preview is the
	// exported frame, smaller — corners, shadow and pattern grain included.
	ob := img.Bounds()
	g := computeFrame(ob.Dx(), ob.Dy(), style)
	scale := min(1.0, float64(previewMaxSide)/float64(max(g.canvasW, g.canvasH)))
	// Independently rounded content and padding can add one extra pixel.
	// Fit that integer geometry before rendering so dataURL does not resize
	// again and drift away from the content bounds used by pointer input.
	if scaled := g.scaled(scale); max(scaled.canvasW, scaled.canvasH) > previewMaxSide {
		scale *= float64(previewMaxSide-1) / float64(max(scaled.canvasW, scaled.canvasH))
	}
	out := decorateScaled(img, style, scale)
	// Without a backdrop the canvas keeps transparent margins, so the preview
	// must carry alpha; a backdrop makes it fully opaque.
	url, err := dataURL(out, style.Background == "none", 90, previewMaxSide)
	if err != nil {
		return DecoratedPreview{}, err
	}
	return DecoratedPreview{Image: url, Content: previewContentRect(g.scaled(scale), out.Bounds())}, nil
}

// ChooseOutputFolder picks a folder where exports are written.
func (a *AnyPic) ChooseOutputFolder(ctx context.Context) (Settings, error) {
	folder, err := mygo.Dialog.Open(mygo.OpenDialogOptions{
		Parent:      mygo.CallerWindow(ctx),
		Title:       tr().GoDialogExportFolderTitle(),
		ButtonLabel: tr().GoDialogChooseButton(),
		Directory:   true,
	})
	if err != nil || len(folder) == 0 {
		a.mu.Lock()
		s := cloneSettings(a.settings)
		a.mu.Unlock()
		return s, err
	}
	a.mu.Lock()
	a.settings.OutputMode = "folder"
	a.settings.OutputFolder = folder[0]
	s := cloneSettings(a.settings)
	a.mu.Unlock()
	if err := a.persistSettings(); err != nil {
		return s, err
	}
	return s, nil
}

// Compress starts compressing every image in the queue.
func (a *AnyPic) Compress(s Settings) error {
	return a.startCompression(s, false)
}

// CompressIDs starts a pass over just the given ready images. The screenshot
// pipeline uses it when auto-process is off: compressing a capture must not
// sweep unrelated files the user deliberately left waiting.
func (a *AnyPic) CompressIDs(ids []int64, s Settings) error {
	s = normalizeSettings(s)
	return a.startCompressionIDs(s, true, ids)
}

// CompressReady starts a pass over the images that have not been compressed
// yet. The automatic flow uses it to pick up images added while an earlier
// pass was running without re-encoding the ones already finished.
func (a *AnyPic) CompressReady(s Settings) error {
	return a.startCompression(s, true)
}

// CompressFailed resets the images that failed the previous pass (#11) and
// starts the same kind of pass CompressReady runs, so finished images are
// never re-encoded by a retry. Watched failures are explicitly selected so
// retry also works after folder watching has been turned off.
func (a *AnyPic) CompressFailed(s Settings) error {
	a.mu.Lock()
	if a.running {
		a.mu.Unlock()
		return errors.New(tr().GoErrAlreadyRunning())
	}
	found := false
	var ids []int64
	for _, item := range a.items {
		failed := item.Status == statusError
		if failed {
			a.resetOutcome(item)
			item.Status = statusReady
			found = true
		}
		if item.Status == statusReady && (!item.Watched || failed) {
			ids = append(ids, item.ID)
		}
	}
	a.mu.Unlock()
	if !found {
		return errors.New(tr().GoErrNoFailed())
	}
	return a.startCompressionIDs(normalizeSettings(s), true, ids)
}

func (a *AnyPic) startCompression(s Settings, onlyReady bool) error {
	s = normalizeSettings(s)
	return a.startCompressionIDs(s, onlyReady, nil)
}

// startCompressionIDs is the shared body; onlyIDs != nil restricts the pass
// to those images (the pipeline's scoped pass).
func (a *AnyPic) startCompressionIDs(s Settings, onlyReady bool, onlyIDs []int64) error {
	return a.startCompressionBatch(s, onlyReady, onlyIDs, false)
}

func (a *AnyPic) startCompressionBatch(s Settings, onlyReady bool, onlyIDs []int64, watchOnly bool) error {
	a.mu.Lock()
	if watchOnly && a.clipboardClosed.Load() {
		a.mu.Unlock()
		return nil
	}
	if a.running {
		a.mu.Unlock()
		return errors.New(tr().GoErrAlreadyRunning())
	}
	var wanted map[int64]bool
	if onlyIDs != nil {
		wanted = make(map[int64]bool, len(onlyIDs))
		for _, id := range onlyIDs {
			wanted[id] = true
		}
	}
	ids := make([]int64, 0, len(a.items))
	runSettings := make(map[int64]Settings, len(a.items))
	manualChange := s.ActivePreset == "" && parametersOf(s) != parametersOf(a.settings)
	for _, item := range a.items {
		if (watchOnly && !item.Watched) || (!watchOnly && onlyReady && onlyIDs == nil && item.Watched) {
			continue
		}
		if wanted != nil && !wanted[item.ID] {
			continue
		}
		if onlyReady && item.Status != statusReady {
			continue
		}
		ids = append(ids, item.ID)
		if item.parameters == nil || (manualChange && !item.Watched) {
			parameters := parametersOf(s)
			item.parameters = &parameters
		}
		// Each worker owns a value captured before the batch starts. A later
		// preset switch, edit, or addition cannot change this pass's recipe.
		runSettings[item.ID] = item.parameters.apply(s)
		if item.watchJob != nil {
			runSettings[item.ID] = item.parameters.apply(item.watchJob.settings)
		}
		a.resetOutcome(item)
		item.Status = statusReady
	}
	if len(ids) == 0 {
		a.mu.Unlock()
		if onlyReady {
			// Nothing to do is not an error for an automatic pass.
			return nil
		}
		return errors.New(tr().GoErrAddFirst())
	}
	if !watchOnly {
		a.settings = cloneSettings(s)
	}
	a.running = true
	a.batch = Batch{Running: true, Total: len(ids), Watched: watchOnly}
	ctx, cancel := context.WithCancel(context.Background())
	a.cancel = cancel
	done := make(chan struct{})
	a.batchDone = done
	a.mu.Unlock()

	if !watchOnly {
		if err := a.persistSettings(); err != nil {
			// Settings persistence must not stop a compression pass.
			_ = err
		}
	}
	a.emitBatch()

	go func() {
		defer close(done)
		a.runBatch(ctx, ids, runSettings)
	}()
	return nil
}

// Cancel stops a compression pass.
func (a *AnyPic) Cancel() {
	a.mu.Lock()
	if !a.running || a.cancel == nil {
		a.mu.Unlock()
		return
	}
	a.batch.Canceled = true
	cancel := a.cancel
	a.mu.Unlock()
	cancel()
	a.emitBatch()
}

func (a *AnyPic) runBatch(ctx context.Context, ids []int64, runSettings map[int64]Settings) {
	workers := min(3, max(1, runtime.NumCPU()))
	jobs := make(chan int64)
	var wg sync.WaitGroup

	for range workers {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for id := range jobs {
				if ctx.Err() != nil {
					continue
				}
				a.compressItem(ctx, id, runSettings[id])
			}
		}()
	}

	for _, id := range ids {
		if ctx.Err() != nil {
			break
		}
		jobs <- id
	}
	close(jobs)
	wg.Wait()

	a.mu.Lock()
	a.running = false
	a.cancel = nil
	a.batch.Running = false
	a.batch.Canceled = a.batch.Canceled || ctx.Err() != nil
	batch := a.batch
	a.mu.Unlock()
	_ = BatchChanged.Broadcast(batch)
	// Turning acquisition off does not strand already accepted jobs behind a
	// manual pass. Enabled watchers dispatch at the next ordinary poll.
	if ctx.Err() == nil && !a.clipboardClosed.Load() {
		a.mu.Lock()
		s := cloneSettings(a.settings)
		a.mu.Unlock()
		if s.WatchFolder != "on" {
			_ = a.startCompressionBatch(s, true, nil, true)
		}
	}
}

func (a *AnyPic) compressItem(ctx context.Context, id int64, s Settings) {
	a.mu.Lock()
	item := a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return
	}
	a.resetOutcome(item)
	item.Status = statusWorking
	source := *item
	snapshot := item.snapshot()
	a.mu.Unlock()
	_ = ItemChanged.Broadcast(snapshot)

	var outcome *Outcome
	if source.watchJob != nil && !watchSourceMatches(source.Path, source.watchJob.stamp) {
		outcome = newFailedOutcome(compressionError{reason: ReasonReadOriginal})
	} else {
		outcome = a.compressOne(ctx, id, source.Path, source.Format, source.Name, source.Animated, s)
		if source.watchJob != nil && outcome.Successful() && !watchSourceMatches(source.Path, source.watchJob.stamp) {
			// The version whose parameters we captured no longer exists. Do
			// not export the replacement under the old version's recipe.
			a.resetOutcome(&Item{Path: source.Path, Outcome: outcome})
			outcome = newFailedOutcome(compressionError{reason: ReasonReadOriginal})
		}
	}
	var savedPath string
	if source.watchJob != nil && outcome.Successful() && ctx.Err() == nil {
		var err error
		savedPath, err = a.saveWatchResult(ctx, source, outcome)
		if errors.Is(err, errWatchVersionChanged) {
			outcome = newFailedOutcome(compressionError{reason: ReasonReadOriginal})
		} else if err != nil && ctx.Err() == nil {
			a.failWatch(source.watchJob.generation, "output", err)
		}
	}

	a.mu.Lock()
	item = a.byID[id]
	if item == nil {
		a.resetOutcome(&Item{Path: source.Path, Outcome: outcome})
		a.mu.Unlock()
		return
	}
	item.Outcome = outcome
	if savedPath != "" {
		item.saved, item.savedPath = true, savedPath
	}
	if !outcome.Successful() {
		item.Status = statusError
	} else {
		item.Status = statusDone
		a.lastResultID = id
	}
	if !outcome.Successful() {
		a.batch.Failed++
	}
	a.batch.Done++
	batch := a.batch
	snapshot = item.snapshot()
	a.mu.Unlock()

	_ = ItemChanged.Broadcast(snapshot)
	_ = BatchChanged.Broadcast(batch)
	if source.watchJob != nil {
		a.finishWatchItem(source.watchJob.generation, savedPath != "", !outcome.Successful())
		// Thumbnails belong to the existing joined batch workers, rather than
		// spawning additional watcher goroutines on every arrival.
		if ctx.Err() == nil {
			a.makeThumb(id)
		}
	}
}

func (a *AnyPic) compressOne(ctx context.Context, id int64, path, srcFormat, name string, animated bool, s Settings) *Outcome {
	if animated {
		// Animations never take the still path: the pipeline must keep every
		// frame, never flatten to the first one (#8).
		if displayFormat(srcFormat) == "PNG" {
			// An APNG has no decoder here that keeps its frames, and the
			// still path would silently write frame one. Keep the original
			// and say why (round-2 P0-A).
			return newPassedThroughOutcome(path, name, srcFormat, s, ReasonAnimatedPNG, OutcomeSnapshot{SSIMMeasured: true})
		}
		return a.compressAnimated(ctx, id, path, srcFormat, name, s)
	}
	if err := ctx.Err(); err != nil {
		return newFailedOutcome(err)
	}
	f, err := os.Open(path)
	if err != nil {
		return newFailedOutcome(compressionError{reason: ReasonReadOriginal})
	}
	img, err := decodeImage(f, true)
	if err != nil {
		f.Close()
		return newFailedOutcome(imageDecodeFailure(err, displayFormat(srcFormat) == "HEIC"))
	}
	// The source's colour profile and EXIF are read from the file header;
	// the pixels above were already auto-oriented, which the EXIF handling
	// accounts for.
	meta := readSourceMetadata(f, srcFormat)
	f.Close()

	if _, ok := img.(*image.CMYK); ok {
		// Re-encoding would hand the JPEG encoder CMYK samples without a
		// colour transform, turning the colours into something visibly
		// wrong. There is no CMYK→RGB engine in this cgo-free build, so the
		// original is kept with its own profile (round-2 P0-B).
		return newPassedThroughOutcome(path, name, srcFormat, s, ReasonColorSpace, OutcomeSnapshot{SSIMMeasured: true})
	}

	resized := false
	if s.MaxDimension > 0 {
		b := img.Bounds()
		if max(b.Dx(), b.Dy()) > s.MaxDimension {
			img = imaging.Fit(img, s.MaxDimension, s.MaxDimension, imaging.Lanczos)
			resized = true
		}
	}

	hasAlpha := imageHasAlpha(img, srcFormat)
	outFormat := chooseOutputFormat(s.Format, srcFormat, hasAlpha)
	// The user asked for JPG but the image has transparency, so the output is
	// PNG; the page says so instead of silently flattening the image (#15).
	transparencyKept := s.Format == "jpeg" && hasAlpha && outFormat == "PNG"
	outputName := outputFilename(name, s.Suffix, extForFormat(outFormat))

	info, err := os.Stat(path)
	if err != nil {
		return newFailedOutcome(compressionError{reason: ReasonReadOriginal})
	}
	b := img.Bounds()
	target := s.TargetSize
	if target < 0 {
		target = 0
	}
	// Metadata travels with the re-encode, so the target budget has to pay
	// for it; otherwise a result that fits the cap without its ICC profile
	// would overshoot once the profile is written back. The profile is kept
	// only when its declared colour space matches the pixels this format
	// writes (P0-B): a CMYK profile on RGB output is worse than none.
	attachment, metadataReport := meta.prepare(outFormat, srcFormat, outputColorSpace(outFormat, img))
	encodeTarget := target
	if encodeTarget > 0 {
		encodeTarget -= int64(attachment.size())
		if encodeTarget < 1 {
			encodeTarget = 1
		}
	}

	// A file that is already within the target is the best possible result
	// while it keeps its own format and size: no re-encode can beat it.
	original := OutcomeSnapshot{
		Width: b.Dx(), Height: b.Dy(), HasAlpha: hasAlpha,
		TransparencyKept: transparencyKept, SSIMMeasured: true,
	}
	if target > 0 && !resized && strings.EqualFold(outFormat, srcFormat) && info.Size() <= target {
		return newPassedThroughOutcome(path, name, srcFormat, s, ReasonTargetMet, original)
	}

	var data []byte
	quality := 0
	missed := false
	largeFastMode := false
	switch {
	case target > 0 && (outFormat == "JPEG" || outFormat == "WEBP"):
		data, quality, missed, err = encodeToTarget(ctx, img, outFormat, encodeTarget)
	case outFormat == "PNG":
		data, largeFastMode, err = pngLosslessEncode(img)
	case outFormat == "JPEG" || outFormat == "WEBP":
		data, err = encodeStill(img, outFormat, s.Quality)
		quality = s.Quality
	default:
		return newFailedOutcome(compressionError{reason: ReasonUnsupportedOutput})
	}
	if err != nil {
		return newFailedOutcome(err)
	}
	if err := ctx.Err(); err != nil {
		return newFailedOutcome(err)
	}
	data = attachment.apply(data)
	// PNG has no quality knob; it can only report that the lossless result,
	// metadata included, is larger than the target.
	if target > 0 {
		missed = missed || int64(len(data)) > target
	}

	// Lossless mode's runtime invariant: the decoded result must be
	// pixel-identical to the image handed to the encoder. A future encoder
	// that loses a bit is then never allowed to ship; the original is kept
	// when its format matches, otherwise the item fails honestly.
	if outFormat == "PNG" && !losslessPixelsEqual(img, data) {
		if !resized && strings.EqualFold(outFormat, srcFormat) {
			return newPassedThroughOutcome(path, name, srcFormat, s, ReasonPixelsChanged, original)
		}
		return newFailedOutcome(compressionError{reason: ReasonLosslessCheckFailed})
	}

	// Never make a file larger when the format stays the same and no resize
	// was requested: the original is already better. "Winning" means
	// strictly smaller — equality is not a win.
	if !resized && strings.EqualFold(outFormat, srcFormat) && int64(len(data)) >= info.Size() {
		return newPassedThroughOutcome(path, name, srcFormat, s, ReasonNotSmaller, original)
	}

	// The score is measured against the image handed to the encoder, so a
	// deliberate MaxDimension resize is not counted as compression damage.
	ssim := 0.0
	ssimMeasured := false
	if decoded, decErr := imaging.Decode(bytes.NewReader(data)); decErr == nil {
		ssim, ssimMeasured = ssimScore(img, normalizeDecodedImage(decoded))
	}

	dir, err := a.ensureTempDir()
	if err != nil {
		return newFailedOutcome(compressionError{reason: ReasonCreateTemp})
	}
	ext := extForFormat(outFormat)
	tmp, err := os.CreateTemp(dir, fmt.Sprintf("%d-*.%s", id, ext))
	if err != nil {
		return newFailedOutcome(compressionError{reason: ReasonCreateTemp})
	}
	outPath := tmp.Name()
	tmp.Close()
	if err := os.WriteFile(outPath, data, 0o600); err != nil {
		_ = os.Remove(outPath)
		return newFailedOutcome(compressionError{reason: ReasonWriteResult})
	}

	// TargetQuality names the quality a size search settled on. A normal
	// quality-mode encode has no searched quality to report, even though it
	// ran at s.Quality, so it stays 0.
	if target == 0 {
		quality = 0
	}
	return newEncodedOutcome(outPath, info.Size(), OutcomeSnapshot{
		CompressedSize: int64(len(data)), OutputFormat: outFormat, OutputName: outputName,
		Width: b.Dx(), Height: b.Dy(), HasAlpha: hasAlpha,
		Metadata: metadataReport, TransparencyKept: transparencyKept,
		SSIM: ssim, SSIMMeasured: ssimMeasured, LargeImageFastMode: largeFastMode,
		TargetBytes: target, TargetQuality: quality, TargetMissed: missed,
	})
}

// pngHasAlpha reads the IHDR colour type: 4 (gray+alpha) and 6 (RGBA) carry
// an alpha channel. Palette transparency (tRNS) is refined by makeThumb.
func pngHasAlpha(path string) bool {
	f, err := os.Open(path)
	if err != nil {
		return false
	}
	defer f.Close()
	var head [26]byte
	if _, err := io.ReadFull(f, head[:]); err != nil {
		return false
	}
	if !bytes.Equal(head[:8], pngSignature) || string(head[12:16]) != "IHDR" {
		return false
	}
	switch head[25] {
	case 4, 6:
		return true
	}
	return false
}

// pngLosslessEncode is the encoder for lossless PNG results: the pure-Go
// filter search in png_lossless.go, with the standard-library encoder as its
// own baseline. The second result reports large-image fast mode (P0-C). A
// variable so a test can substitute an encoder that changes pixels and prove
// the runtime guard refuses its output.
var pngLosslessEncode = func(img image.Image) ([]byte, bool, error) {
	data, fastMode, err := encodePNGLossless(img)
	if err != nil {
		return nil, false, compressionError{reason: ReasonEncodePNG}
	}
	return data, fastMode, nil
}

// encodeStill encodes one still image in its output format. Target-size
// passes call it repeatedly while they search for a quality.
func encodeStill(img image.Image, outFormat string, quality int) ([]byte, error) {
	var buf bytes.Buffer
	switch outFormat {
	case "JPEG":
		if err := jpeg.Encode(&buf, img, &jpeg.Options{Quality: quality}); err != nil {
			return nil, compressionError{reason: ReasonEncodeJPEG}
		}
	case "PNG":
		data, _, err := pngLosslessEncode(img)
		if err != nil {
			return nil, err
		}
		return data, nil
	case "WEBP":
		opts := webp.Options{Quality: quality, Method: 4}
		if err := webp.Encode(&buf, img, opts); err != nil {
			return nil, compressionError{reason: ReasonEncodeWebP}
		}
	default:
		return nil, compressionError{reason: ReasonUnsupportedOutput}
	}
	return buf.Bytes(), nil
}

// Preview returns before/after images for the comparison view.
func (a *AnyPic) Preview(id int64) (Preview, error) {
	a.mu.Lock()
	item := a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return Preview{}, errors.New(tr().GoErrNoItem())
	}
	if !item.completed() {
		a.mu.Unlock()
		return Preview{}, errors.New(tr().GoErrCompressFirst())
	}
	src := item.Path
	out := item.resultPath()
	a.mu.Unlock()

	before, beforeW, beforeH, err := previewImage(src)
	if err != nil {
		return Preview{}, errors.New(tr().GoErrPreviewOriginal())
	}
	after, afterW, afterH, err := previewImage(out)
	if err != nil {
		return Preview{}, errors.New(tr().GoErrPreviewCompressed())
	}
	w, h := beforeW, beforeH
	if w < 1 || h < 1 {
		w, h = 1, 1
	}
	return Preview{
		Before: before, After: after, Width: w, Height: h,
		BeforeWidth: beforeW, BeforeHeight: beforeH,
		AfterWidth: afterW, AfterHeight: afterH,
	}, nil
}

// ExportAll writes every compressed image to the chosen folder.
func (a *AnyPic) ExportAll(ctx context.Context) (ExportResult, error) {
	a.mu.Lock()
	if a.running {
		a.mu.Unlock()
		return ExportResult{}, errors.New(tr().GoErrWaitCompression())
	}
	done := make([]Item, 0, len(a.items))
	for _, item := range a.items {
		if item.completed() {
			done = append(done, *item)
		}
	}
	folder := a.settings.OutputFolder
	mode := a.settings.OutputMode
	a.mu.Unlock()

	if len(done) == 0 {
		return ExportResult{}, errors.New(tr().GoErrNothingToExport())
	}
	if mode != "folder" || folder == "" {
		chosen, err := mygo.Dialog.Open(mygo.OpenDialogOptions{
			Parent:      mygo.CallerWindow(ctx),
			Title:       tr().GoDialogExportFolderTitle(),
			ButtonLabel: tr().GoDialogExportHereButton(),
			Directory:   true,
		})
		if err != nil {
			return ExportResult{}, err
		}
		if len(chosen) == 0 {
			return ExportResult{Canceled: true}, nil
		}
		folder = chosen[0]
		a.mu.Lock()
		a.settings.OutputMode = "folder"
		a.settings.OutputFolder = folder
		a.mu.Unlock()
		_ = a.persistSettings()
	}
	if err := os.MkdirAll(folder, 0o755); err != nil {
		return ExportResult{}, errors.New(tr().GoErrCreateExportFolder())
	}

	result := ExportResult{Folder: folder}
	saved := make([]savedCopy, 0, len(done))
	for _, item := range done {
		src := item.resultPath()
		dest := uniquePath(filepath.Join(folder, item.Outcome.Snapshot().OutputName))
		if err := copyFile(src, dest); err != nil {
			a.markResultsSaved(saved)
			return result, fmt.Errorf("%s: %w", tr().GoErrExportItem(item.Name), err)
		}
		result.Paths = append(result.Paths, dest)
		result.Count++
		saved = append(saved, savedCopy{id: item.ID, path: dest})
	}
	a.markResultsSaved(saved)
	return result, nil
}

// ExportProcessed saves the listed compressed images without asking where:
// into the configured output folder, or beside each original. It is the
// saving half of the automatic flow, so it never opens a dialog.
func (a *AnyPic) ExportProcessed(ids []int64) (ExportResult, error) {
	a.mu.Lock()
	if a.running && !a.batch.Watched {
		a.mu.Unlock()
		return ExportResult{}, errors.New(tr().GoErrWaitCompression())
	}
	want := make(map[int64]bool, len(ids))
	for _, id := range ids {
		want[id] = true
	}
	done := make([]Item, 0, len(ids))
	for _, item := range a.items {
		if want[item.ID] && item.completed() {
			done = append(done, *item)
		}
	}
	folder := a.settings.OutputFolder
	mode := a.settings.OutputMode
	a.mu.Unlock()

	if len(done) == 0 {
		return ExportResult{}, errors.New(tr().GoErrNothingToExport())
	}

	result := ExportResult{}
	dirs := map[string]bool{}
	saved := make([]savedCopy, 0, len(done))
	for _, item := range done {
		destDir := item.Dir
		if mode == "folder" && folder != "" {
			destDir = folder
		}
		src := item.resultPath()
		dest := uniquePath(filepath.Join(destDir, item.Outcome.Snapshot().OutputName))
		if err := copyFile(src, dest); err != nil {
			a.markResultsSaved(saved)
			return result, fmt.Errorf("%s: %w", tr().GoErrSaveItem(item.Name), err)
		}
		result.Paths = append(result.Paths, dest)
		result.Count++
		saved = append(saved, savedCopy{id: item.ID, path: dest})
		if result.Folder == "" {
			result.Folder = destDir
		}
		dirs[destDir] = true
	}
	a.markResultsSaved(saved)
	// A single folder is worth offering to reveal; mixed "alongside" outputs
	// are spread over several folders, so the caller reveals the first file.
	if len(dirs) > 1 {
		result.Folder = ""
	}
	return result, nil
}

var pngSignature = []byte("\x89PNG\r\n\x1a\n")

// ClipboardCopy reports the exact file and its optional PNG alternative,
// or a PNG-only fallback. Every size describes its actual representation.
type ClipboardCopy struct {
	// File means an unchanged file reference is present (possibly with PNG).
	File bool `json:"file"`
	// Format is the file's format, or PNG for the bitmap fallback.
	Format string `json:"format"`
	// Bytes is the size of that representation.
	Bytes int `json:"bytes"`
	// SourceFormat and SourceBytes describe the file the representation was
	// made from: the compressed result, or the original for a passthrough.
	SourceFormat string `json:"sourceFormat"`
	SourceBytes  int    `json:"sourceBytes"`
	// BitmapBytes is the PNG alternative's size when File is true.
	BitmapBytes int `json:"bitmapBytes,omitempty"`
	// BitmapOmitted is memory/time/unavailable when a file has no PNG; the
	// notification must disclose this rather than imply browser compatibility.
	BitmapOmitted string `json:"bitmapOmitted,omitempty"`
	// Animated reports the source. Files keep all frames; every PNG alternative
	// holds only the first frame, which the toast must explicitly disclose.
	Animated bool `json:"animated"`
}

// CopyItemToClipboard puts a compressed image on the clipboard, falling back
// to the original when compression did not finish. Native file references
// preserve the bytes, with a budgeted PNG alternative for browsers/editors.
func (a *AnyPic) CopyItemToClipboard(id int64) (ClipboardCopy, error) {
	return a.copyItemToClipboard(id)
}

func (a *AnyPic) copyItemToClipboard(id int64) (ClipboardCopy, error) {
	a.clipboardCopyMu.Lock()
	defer a.clipboardCopyMu.Unlock()
	return a.copyItemToClipboardLocked(id)
}

// Caller holds clipboardCopyMu, including the capture ownership check.
func (a *AnyPic) copyItemToClipboardLocked(id int64) (ClipboardCopy, error) {
	if a.clipboardClosed.Load() {
		return ClipboardCopy{}, errors.New(tr().GoErrWriteClipboard())
	}
	a.mu.Lock()
	item := a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return ClipboardCopy{}, errors.New(tr().GoErrNoItem())
	}
	src := item.Path
	name := item.Name
	sourceFormat := item.Format
	animated := item.Animated
	if item.completed() && item.Outcome != nil && item.Outcome.Kind() == OutcomeEncoded {
		src = item.resultPath()
		name = item.Outcome.Snapshot().OutputName
		if name == "" {
			name = filepath.Base(src)
		}
		sourceFormat = item.Outcome.Snapshot().OutputFormat
		if sourceFormat == "" {
			sourceFormat = item.Format
		}
	}
	a.mu.Unlock()

	data, err := os.ReadFile(src)
	if err != nil {
		return ClipboardCopy{}, errors.New(tr().GoErrReadImage())
	}
	out := ClipboardCopy{
		Format:       "PNG",
		SourceFormat: strings.ToUpper(sourceFormat),
		SourceBytes:  len(data),
		Animated:     animated,
	}
	bitmap, omitted := prepareClipboardBitmap(data, clipboardBitmapBudget{
		maxBytes: clipboardBitmapMaxBytes, maxTime: clipboardBitmapMaxTime, now: time.Now,
	})
	// Linux Chrome 158 exposes only the file in ClipboardEvent when an item
	// also offers PNG: a PNG-only editor rejects it, while bitmap-only works.
	// Preserve that paste contract on Linux. The explicit budget/error escape
	// still copies a file if PNG is unavailable; see subsystems/clipboard.md.
	if clipboardPlatform != "linux" || len(bitmap) == 0 {
		if path, dir, err := a.prepareClipboardFile(data, name); err == nil {
			if a.clipboardClosed.Load() {
				_ = os.RemoveAll(dir)
				return ClipboardCopy{}, errors.New(tr().GoErrWriteClipboard())
			}
			if token, err := clipboardWriteFile(path, bitmap); err == nil && token != 0 {
				if !a.retainClipboardFile(dir) {
					_ = os.RemoveAll(dir)
					return ClipboardCopy{}, errors.New(tr().GoErrWriteClipboard())
				}
				out.File = true
				out.Format = out.SourceFormat
				out.Bytes = len(data)
				out.BitmapBytes = len(bitmap)
				out.BitmapOmitted = omitted
				return out, nil
			}
			_ = os.RemoveAll(dir)
		}
	}
	if a.clipboardClosed.Load() {
		return ClipboardCopy{}, errors.New(tr().GoErrWriteClipboard())
	}
	if len(bitmap) == 0 {
		return ClipboardCopy{}, errors.New(tr().GoErrCopyImage())
	}
	out.Bytes = len(bitmap)
	if a.clipboardClosed.Load() {
		return ClipboardCopy{}, errors.New(tr().GoErrWriteClipboard())
	}
	if _, err := clipboardWriteImage(bitmap); err != nil {
		return ClipboardCopy{}, errors.New(tr().GoErrWriteClipboard())
	}
	if a.clipboardClosed.Load() {
		return ClipboardCopy{}, errors.New(tr().GoErrWriteClipboard())
	}
	return out, nil
}

// saveDialog asks where to write one exported image. A package variable so
// tests can answer without a native save dialog; the app always uses mygo's.
var saveDialog = mygo.Dialog.Save

// ExportOne asks where to save one compressed image.
func (a *AnyPic) ExportOne(ctx context.Context, id int64) (ExportResult, error) {
	a.mu.Lock()
	item := a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return ExportResult{}, errors.New(tr().GoErrNoItem())
	}
	if !item.completed() {
		a.mu.Unlock()
		return ExportResult{}, errors.New(tr().GoErrCompressFirst())
	}
	copyItem := *item
	folder := a.settings.OutputFolder
	a.mu.Unlock()

	outputName := copyItem.Outcome.Snapshot().OutputName
	defaultPath := filepath.Join(copyItem.Dir, outputName)
	if folder != "" {
		defaultPath = filepath.Join(folder, outputName)
	}
	dest, err := saveDialog(mygo.SaveDialogOptions{
		Parent:      mygo.CallerWindow(ctx),
		Title:       tr().GoDialogExportImageTitle(),
		DefaultPath: defaultPath,
		ButtonLabel: tr().GoDialogExportButton(),
	})
	if err != nil {
		return ExportResult{}, err
	}
	if dest == "" {
		return ExportResult{Canceled: true}, nil
	}
	src := copyItem.resultPath()
	if err := copyFile(src, dest); err != nil {
		// As exporting every image says it (ExportAll).
		return ExportResult{}, fmt.Errorf("%s: %w", tr().GoErrExportItem(copyItem.Name), err)
	}
	a.markResultsSaved([]savedCopy{{id: id, path: dest}})
	return ExportResult{Count: 1, Folder: filepath.Dir(dest), Paths: []string{dest}}, nil
}

// RevealPath shows a file or folder in Finder or Explorer.
func (a *AnyPic) RevealPath(path string) {
	if path == "" {
		return
	}
	info, err := os.Stat(path)
	if err == nil && info.IsDir() {
		_ = mygo.Shell.OpenPath(path)
		return
	}
	mygo.Shell.ShowItemInFolder(path)
}

// Info returns app and runtime information.
func (a *AnyPic) Info() AppInfo {
	a.mu.Lock()
	shortcut := a.settings.ScreenshotShortcut
	a.mu.Unlock()
	// The packaged app's version comes from the bundle (mygo.config.ts at
	// build time), so releases stop depending on remembering to bump a
	// constant; the constant only covers unpackaged dev builds.
	version := mygo.App.Version()
	if version == "" {
		version = appVersion
	}
	return AppInfo{
		Version:            version,
		Platform:           runtime.GOOS,
		Arch:               runtime.GOARCH,
		GoVersion:          runtime.Version(),
		ScreenshotShortcut: shortcut,
		ScreenshotActive:   mygo.GlobalShortcut.IsRegistered(shortcut),
	}
}

// savedCopy records one exported result: which item, and where its durable
// copy landed.
type savedCopy struct {
	id   int64
	path string
}

// markResultsSaved records that copies of the given items' compressed results
// now exist outside the session temp directory, so quitting will not lose
// them (see UnsavedResults). The path lets the Markdown copy point at a file
// that outlives the session.
func (a *AnyPic) markResultsSaved(copies []savedCopy) {
	a.mu.Lock()
	defer a.mu.Unlock()
	for _, copy := range copies {
		if item := a.byID[copy.id]; item != nil {
			item.saved = true
			item.savedPath = copy.path
		}
	}
}

// UnsavedResults reports how many compressed images exist only in this
// session's temporary directory: the item is done, it did not pass through
// (a passed-through result is the original file), and no export has written a
// copy to disk. Cleanup removes the temp files on quit (invariant 5), so
// these results would be lost.
func (a *AnyPic) UnsavedResults() int {
	a.mu.Lock()
	defer a.mu.Unlock()
	count := 0
	for _, item := range a.items {
		if item.completed() && !item.saved && item.Outcome != nil && item.Outcome.Kind() == OutcomeEncoded && item.Outcome.Path() != "" {
			count++
		}
	}
	return count
}

// Cleanup removes this session's temporary files.
func (a *AnyPic) Cleanup() {
	a.clipboardClosed.Store(true)
	a.stopWatch()
	a.mu.Lock()
	if a.cancel != nil {
		a.cancel()
	}
	done := a.batchDone
	a.mu.Unlock()
	if done != nil {
		<-done
	}
	a.mu.Lock()
	defer a.mu.Unlock()
	for _, item := range a.items {
		a.resetOutcome(item)
	}
	if a.tempDir != "" {
		_ = os.RemoveAll(a.tempDir)
		a.tempDir = ""
	}
	a.clipboardCopies = nil
}

func (a *AnyPic) snapshotLocked() Snapshot {
	items := make([]ItemSnapshot, 0, len(a.items))
	for _, item := range a.items {
		items = append(items, item.snapshot())
	}
	return Snapshot{Items: items, Settings: cloneSettings(a.settings), Batch: a.batch, Watch: a.watchStatus()}
}

func (a *AnyPic) emitBatch() {
	a.mu.Lock()
	batch := a.batch
	a.mu.Unlock()
	_ = BatchChanged.Broadcast(batch)
}

func (a *AnyPic) persistSettings() error {
	a.settingsWriteMu.Lock()
	defer a.settingsWriteMu.Unlock()
	a.mu.Lock()
	data, err := json.MarshalIndent(a.settings, "", "  ")
	a.mu.Unlock()
	if err == nil && a.statePath == "" {
		return nil
	}
	if err == nil {
		err = os.MkdirAll(filepath.Dir(a.statePath), 0o755)
	}
	if err == nil {
		err = os.WriteFile(a.statePath, data, 0o644)
	}
	if err != nil {
		// The system's reason follows our own words (#32).
		return fmt.Errorf("%s: %w", tr().GoErrSaveSettings(), err)
	}
	return nil
}

// decodeImage decodes an image, falling back to the JPEG-strip TIFF reader
// for files the standard decoder rejects (see tiff_jpeg.go).
func decodeImage(f *os.File, autoOrientation bool) (image.Image, error) {
	if isHEICFile(f) {
		return decodeHEIC(f)
	}
	var img image.Image
	var err error
	if autoOrientation {
		img, err = imaging.Decode(f, imaging.AutoOrientation(true))
	} else {
		img, err = imaging.Decode(f)
	}
	if err == nil {
		return normalizeDecodedImage(img), nil
	}
	if _, seekErr := f.Seek(0, io.SeekStart); seekErr != nil {
		return nil, err
	}
	if img, tiffErr := decodeJPEGTIFF(f); tiffErr == nil {
		return normalizeDecodedImage(img), nil
	}
	return nil, err
}

func (a *AnyPic) makeThumb(id int64) {
	a.thumbSem <- struct{}{}
	defer func() { <-a.thumbSem }()

	a.mu.Lock()
	item := a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return
	}
	path := item.Path
	a.mu.Unlock()

	f, err := os.Open(path)
	if err != nil {
		return
	}
	img, err := decodeImage(f, false)
	f.Close()
	if err != nil {
		return
	}
	b := img.Bounds()
	hasAlpha := imageHasAlpha(img, "")
	if max(b.Dx(), b.Dy()) > thumbMaxSide {
		img = imaging.Fit(img, thumbMaxSide, thumbMaxSide, imaging.Lanczos)
	}
	thumb, err := dataURL(img, hasAlpha, 80, thumbMaxSide)
	if err != nil {
		return
	}

	a.mu.Lock()
	item = a.byID[id]
	if item == nil {
		a.mu.Unlock()
		return
	}
	item.Thumb = thumb
	item.HasAlpha = hasAlpha
	snapshot := item.snapshot()
	a.mu.Unlock()
	_ = ItemChanged.Broadcast(snapshot)
}

func (a *AnyPic) ensureTempDir() (string, error) {
	a.mu.Lock()
	defer a.mu.Unlock()
	if a.clipboardClosed.Load() {
		return "", errors.New("application is shutting down")
	}
	if a.tempDir != "" {
		return a.tempDir, nil
	}
	cache, err := mygo.App.Path(mygo.PathCache)
	if err != nil {
		return "", err
	}
	dir, err := os.MkdirTemp(cache, "session-")
	if err != nil {
		return "", err
	}
	a.tempDir = dir
	return dir, nil
}

func (a *AnyPic) resetOutcome(item *Item) {
	if item.Outcome != nil && item.Outcome.Kind() == OutcomeEncoded && item.Outcome.Path() != item.Path {
		_ = os.Remove(item.Outcome.Path())
	}
	item.Outcome = nil
	item.saved = false
	item.savedPath = ""
}

// isAnimatedFile reports whether a file holds more than one frame. Detection
// is by content — GIF, WebP or APNG — never by extension: a five-frame GIF
// renamed to .png must still take the animation path (round-2 P0-A). Frame
// counting walks the file structure without decoding pixels (animation.go).
func isAnimatedFile(path string) (bool, error) {
	frames, err := animationFrameCount(path)
	if err != nil {
		return false, err
	}
	return frames > 1, nil
}

// collectImages walks the dropped paths. It returns at most maxBatchSize
// supported images and the number of supported images left out; the caller
// reports that count as one aggregate sentence (P0-D) instead of silently
// truncating the queue.
func collectImages(paths []string) ([]string, []SkippedFile, int) {
	var out []string
	var skipped []SkippedFile
	overflow := 0
	seen := map[string]bool{}

	addFile := func(path string) {
		path = filepath.Clean(path)
		pathKey := inputPathKey(path)
		if seen[pathKey] {
			return
		}
		seen[pathKey] = true
		ext := strings.ToLower(filepath.Ext(path))
		if !supportedExtensions[ext] {
			skipped = append(skipped, SkippedFile{Name: filepath.Base(path), Reason: tr().GoSkippedUnsupportedShort()})
			return
		}
		if len(out) >= maxBatchSize {
			overflow++
			return
		}
		out = append(out, path)
	}

	for _, path := range paths {
		info, err := os.Stat(path)
		if err != nil {
			skipped = append(skipped, SkippedFile{Name: filepath.Base(path), Reason: tr().GoSkippedUnreadableShort()})
			continue
		}
		if !info.IsDir() {
			addFile(path)
			continue
		}
		err = filepath.WalkDir(path, func(p string, d os.DirEntry, err error) error {
			if err != nil {
				return nil
			}
			if d.IsDir() {
				name := d.Name()
				if p != path && (strings.HasPrefix(name, ".") || name == "node_modules") {
					return filepath.SkipDir
				}
				return nil
			}
			ext := strings.ToLower(filepath.Ext(p))
			// Unsupported images are reported (P0-E); ordinary file types
			// stay silent so a normal folder does not turn the notice into noise.
			if supportedExtensions[ext] || unsupportedImageExtensions[ext] {
				addFile(p)
			}
			return nil
		})
		if err != nil {
			skipped = append(skipped, SkippedFile{Name: filepath.Base(path), Reason: tr().GoSkippedFolderUnreadable()})
		}
	}
	return out, skipped, overflow
}

func normalizeSettings(s Settings) Settings {
	s = parametersOf(s).normalized().apply(s)
	if s.OutputMode != "folder" {
		s.OutputMode = "alongside"
	}
	switch s.Theme {
	case "system", "light", "dark":
	default:
		s.Theme = "system"
	}
	switch s.Language {
	case "system", "zh-Hans", "en":
	default:
		s.Language = "system"
	}
	// Auto-process is the default: older settings files have no preference,
	// and turning the one-step flow on is the friendlier reading of that.
	if s.AutoProcess != "off" {
		s.AutoProcess = "on"
	}
	s.ScreenshotShortcut = strings.TrimSpace(s.ScreenshotShortcut)
	if s.ScreenshotShortcut == "" {
		s.ScreenshotShortcut = DefaultScreenshotShortcut
	}
	// Older settings files have no clipboard preference; copy is the default.
	if s.ScreenshotClipboard != "off" {
		s.ScreenshotClipboard = "on"
	}
	// AnyPic's own selector is the default on Windows; "system" is the
	// explicit opt-out. The values are closed: a typo must not silently
	// change which tool opens.
	if s.ScreenshotTool != "system" {
		s.ScreenshotTool = "anypic"
	}
	// The capture pipeline is opt-in: anything but an explicit "on" — the
	// zero value, an older settings file, or a user who turned it off — is
	// off. It must never write an image the user asked not to copy, so a
	// disabled capture clipboard forces it off as well.
	if s.ScreenshotPipeline != "on" {
		s.ScreenshotPipeline = "off"
	}
	if s.ScreenshotClipboard == "off" {
		s.ScreenshotPipeline = "off"
	}
	// Older settings files have no Dock preference; hiding it is the default.
	if s.HideDockWhenTray != "off" {
		s.HideDockWhenTray = "on"
	}
	// The stored value only mirrors the system login item; anything unknown
	// reads as off, which OpenAtLoginSetting reports.
	if s.OpenAtLogin != "on" {
		s.OpenAtLogin = "off"
	}
	if s.WatchFolder != "on" {
		s.WatchFolder = "off"
	}
	if s.WatchRecursive != "on" {
		s.WatchRecursive = "off"
	}
	s.WatchFolderPath = strings.TrimSpace(s.WatchFolderPath)
	s.WatchOutputFolder = strings.TrimSpace(s.WatchOutputFolder)
	return normalizePresetSettings(s)
}

func displayFormat(format string) string {
	switch strings.ToLower(format) {
	case "jpeg", "jpg":
		return "JPEG"
	case "png":
		return "PNG"
	case "webp":
		return "WEBP"
	case "gif":
		return "GIF"
	case "bmp":
		return "BMP"
	case "tiff", "tif":
		return "TIFF"
	case "heic", "heif":
		return "HEIC"
	}
	return strings.ToUpper(format)
}

func extForFormat(format string) string {
	switch strings.ToLower(format) {
	case "jpeg", "jpg":
		return "jpg"
	case "png":
		return "png"
	case "webp":
		return "webp"
	case "gif":
		return "gif"
	case "bmp":
		return "bmp"
	case "tiff", "tif":
		return "tif"
	}
	return "jpg"
}

// pngBestCompressionMaxPixels is #10's threshold: up to 16 million pixels
// (about 4K²) PNG buys the smallest file; above it the default level keeps
// the output lossless but much faster to produce. The PNG filter search in
// png_lossless.go shares this cutoff because it multiplies BestCompression's
// cost by the number of filters.
const pngBestCompressionMaxPixels = 16 << 20

// pngCompressionLevel picks the deflate effort by pixel count (#10):
// BestCompression saves a few percent on small images but costs seconds on
// multi-megapixel ones, where DefaultCompression keeps the output lossless,
// nearly as small, and much faster to produce.
func pngCompressionLevel(pixels int) png.CompressionLevel {
	if pixels <= pngBestCompressionMaxPixels {
		return png.BestCompression
	}
	return png.DefaultCompression
}

func chooseOutputFormat(setting, srcFormat string, hasAlpha bool) string {
	switch setting {
	case "jpeg":
		if hasAlpha {
			// JPG cannot store transparency and flattening would silently
			// paint a white background, so a transparent image is saved as
			// lossless PNG instead (invariant 3, #15).
			return "PNG"
		}
		return "JPEG"
	case "png":
		return "PNG"
	case "webp":
		return "WEBP"
	}
	switch strings.ToLower(srcFormat) {
	case "jpeg", "jpg":
		return "JPEG"
	case "png":
		return "PNG"
	case "webp":
		return "WEBP"
	}
	if hasAlpha {
		return "PNG"
	}
	return "JPEG"
}

func outputFilename(name, suffix, ext string) string {
	base := strings.TrimSuffix(filepath.Base(name), filepath.Ext(name))
	if base == "" {
		base = "image"
	}
	return base + suffix + "." + ext
}

func imageHasAlpha(img image.Image, srcFormat string) bool {
	switch displayFormat(srcFormat) {
	case "JPEG", "BMP":
		return false
	}
	switch img.(type) {
	case *image.YCbCr, *image.Gray, *image.Gray16:
		return false
	}
	if o, ok := img.(interface{ Opaque() bool }); ok {
		return !o.Opaque()
	}
	b := img.Bounds()
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			if _, _, _, a := img.At(x, y).RGBA(); a < 0xffff {
				return true
			}
		}
	}
	return false
}

func flattenOnWhite(img image.Image) *image.RGBA {
	b := img.Bounds()
	dst := image.NewRGBA(b)
	draw.Draw(dst, b, &image.Uniform{C: color.White}, image.Point{}, draw.Src)
	draw.Draw(dst, b, img, b.Min, draw.Over)
	return dst
}

// dataURL encodes an image for the page, capping its larger side at maxSide.
// The queue thumbnails and the larger preview use the same encoding but very
// different limits, so the limit belongs to the caller.
func dataURL(img image.Image, alpha bool, quality, maxSide int) (string, error) {
	b := img.Bounds()
	if max(b.Dx(), b.Dy()) > maxSide {
		img = imaging.Fit(img, maxSide, maxSide, imaging.Lanczos)
	}
	var buf bytes.Buffer
	mime := "image/jpeg"
	if alpha {
		// PNG keeps transparency; quality does not apply to this branch.
		enc := png.Encoder{CompressionLevel: png.BestSpeed}
		if err := enc.Encode(&buf, img); err != nil {
			return "", err
		}
		mime = "image/png"
	} else {
		if err := jpeg.Encode(&buf, flattenOnWhite(img), &jpeg.Options{Quality: quality}); err != nil {
			return "", err
		}
	}
	return "data:" + mime + ";base64," + base64.StdEncoding.EncodeToString(buf.Bytes()), nil
}

func previewImage(path string) (string, int, int, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", 0, 0, err
	}
	defer f.Close()
	img, err := decodeImage(f, true)
	if err != nil {
		return "", 0, 0, err
	}
	b := img.Bounds()
	w, h := b.Dx(), b.Dy()
	if max(w, h) > previewMaxSide {
		img = imaging.Fit(img, previewMaxSide, previewMaxSide, imaging.Lanczos)
		b = img.Bounds()
		w, h = b.Dx(), b.Dy()
	}
	alpha := imageHasAlpha(img, "")
	s, err := dataURL(img, alpha, 90, previewMaxSide)
	return s, w, h, err
}

func uniquePath(path string, lookupError ...*error) string {
	// Broken symlinks occupy names too. The watcher opts into error reporting
	// so revoked directory access stops it instead of spinning in this loop.
	available := func(candidate string) bool {
		_, err := os.Lstat(candidate)
		if os.IsNotExist(err) {
			return true
		}
		if err != nil && len(lookupError) > 0 && lookupError[0] != nil {
			*lookupError[0] = err
			return true
		}
		return false
	}
	if available(path) {
		return path
	}
	ext := filepath.Ext(path)
	base := strings.TrimSuffix(path, ext)
	for i := 2; ; i++ {
		candidate := fmt.Sprintf("%s %d%s", base, i, ext)
		if available(candidate) {
			return candidate
		}
	}
}

func copyFile(src, dest string) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	if err := os.MkdirAll(filepath.Dir(dest), 0o755); err != nil {
		return err
	}
	out, err := os.Create(dest)
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}
