package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// The reporter did not supply the original image. This fixture preserves the
// reported lossy WebP -> PNG expansion using a locally generated gradient.
func TestIssue49CopiesCompressedBytesWithoutPNGExpansion(t *testing.T) {
	service, item, _ := clipboardFixture(t)
	stub := stubClipboard(t)
	stub.fileErr = nil

	copy, err := service.CopyItemToClipboard(item.ID)
	if err != nil {
		t.Fatal(err)
	}
	encoded, err := json.Marshal(copy)
	if err != nil {
		t.Fatal(err)
	}
	var wire struct {
		File bool `json:"file"`
	}
	if err := json.Unmarshal(encoded, &wire); err != nil {
		t.Fatal(err)
	}
	if !wire.File || copy.Format != "WEBP" || copy.Bytes != copy.SourceBytes {
		t.Fatalf("copy = %s; want a file reference to the unchanged %d-byte WebP", encoded, copy.SourceBytes)
	}
	if len(stub.writes) != 0 {
		t.Fatal("successful file copying re-encoded the result as PNG")
	}
	if len(stub.files) != 1 {
		t.Fatalf("file references = %v, want one existing file", stub.files)
	}
	assertClipboardFileBytes(t, stub.files[0], item.resultPath())
}

func assertClipboardFileBytes(t *testing.T, path, source string) {
	t.Helper()
	got, err := os.ReadFile(path)
	if err != nil {
		t.Fatalf("clipboard reference %s: %v", path, err)
	}
	want, err := os.ReadFile(source)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, want) {
		t.Fatal("referenced file differs from the exact result bytes")
	}
	if path == source || !filepath.IsAbs(path) {
		t.Fatalf("reference %q must be an independent absolute path, source %q", path, source)
	}
}

func TestIssue49FileReferencesPreserveEveryFormat(t *testing.T) {
	for _, format := range []string{"JPEG", "PNG", "WEBP"} {
		t.Run(format, func(t *testing.T) {
			service, item, _ := clipboardFixture(t)
			stub := stubClipboard(t)
			stub.fileErr = nil
			data, err := encodeStill(gradientImage(120, 90, true), format, 80)
			if err != nil {
				t.Fatal(err)
			}
			service.resetOutcome(item)
			path := filepath.Join(service.tempDir, "result."+extForFormat(format))
			if err := os.WriteFile(path, data, 0o600); err != nil {
				t.Fatal(err)
			}
			name := "screen #100% (1)." + extForFormat(format)
			item.Outcome = newEncodedOutcome(path, item.OriginalSize, OutcomeSnapshot{
				CompressedSize: int64(len(data)), OutputFormat: format, OutputName: name,
				Width: 120, Height: 90,
			})
			copy, err := service.CopyItemToClipboard(item.ID)
			if err != nil {
				t.Fatal(err)
			}
			if !copy.File || copy.Format != format || copy.Bytes != len(data) || len(stub.writes) != 0 {
				t.Fatalf("copy = %+v, PNG writes = %d", copy, len(stub.writes))
			}
			if len(stub.files) != 1 || filepath.Base(stub.files[0]) != name {
				t.Fatalf("references = %v, want preserved output name %q", stub.files, name)
			}
			assertClipboardFileBytes(t, stub.files[0], path)
		})
	}
}

func TestIssue49FileReferencePreservesAnimationBytes(t *testing.T) {
	service, item, _ := clipboardFixture(t)
	stub := stubClipboard(t)
	stub.fileErr = nil
	// Use an actual multiframe fixture, rather than merely setting Animated.
	gifPath := filepath.Join(t.TempDir(), "animation.gif")
	writeAnimatedGIF(t, gifPath, 3, 40, 30)
	service.resetOutcome(item)
	item.Path, item.Name, item.Format, item.Animated = gifPath, "animation.gif", "GIF", true
	item.Outcome = newPassedThroughOutcome(gifPath, item.Name, "GIF", service.settings, ReasonNotSmaller, OutcomeSnapshot{})
	copy, err := service.CopyItemToClipboard(item.ID)
	if err != nil {
		t.Fatal(err)
	}
	if !copy.File || !copy.Animated || copy.Format != "GIF" || len(stub.writes) != 0 {
		t.Fatalf("animation copy = %+v, bitmap writes = %d", copy, len(stub.writes))
	}
	assertClipboardFileBytes(t, stub.files[0], gifPath)
	if frames, err := animationFrameCount(stub.files[0]); err != nil || frames < 2 {
		t.Fatalf("referenced animation frames = %d, error = %v", frames, err)
	}
}

func TestIssue49FileFailureFallsBackAndRemovesUnusedCopy(t *testing.T) {
	service, item, _ := clipboardFixture(t)
	stub := stubClipboard(t)
	copy, err := service.CopyItemToClipboard(item.ID)
	if err != nil {
		t.Fatal(err)
	}
	if copy.File || copy.Format != "PNG" || copy.Bytes <= copy.SourceBytes || len(stub.writes) != 1 {
		t.Fatalf("fallback = %+v, bitmap writes = %d", copy, len(stub.writes))
	}
	if !bytes.HasPrefix(stub.writes[0], pngSignature) || stub.activeLease == 0 {
		t.Fatal("fallback must still use the PNG writer with an ownership lease")
	}
	if len(stub.fileAttempts) != 1 {
		t.Fatalf("file attempts = %d, want priority attempt before PNG", len(stub.fileAttempts))
	}
	if _, err := os.Stat(stub.fileAttempts[0]); !os.IsNotExist(err) {
		t.Fatalf("failed file reference left an unused copy: %v", err)
	}
	if len(service.clipboardCopies) != 0 {
		t.Fatal("failed write was retained")
	}
	stub.writeErr = errors.New("bitmap write rejected too")
	if _, err := service.CopyItemToClipboard(item.ID); err == nil {
		t.Fatal("both failed writes were reported as success")
	}
	if dirs, _ := filepath.Glob(filepath.Join(service.tempDir, "clipboard-*")); len(dirs) != 0 {
		t.Fatalf("failed attempts leaked directories: %v", dirs)
	}
}

func TestIssue49TempFileFailureStillFallsBack(t *testing.T) {
	service, item, _ := clipboardFixture(t)
	stub := stubClipboard(t)
	// A file cannot contain a clipboard subdirectory; all paths are in TempDir.
	service.tempDir = filepath.Join(t.TempDir(), "not-a-directory")
	if err := os.WriteFile(service.tempDir, nil, 0o600); err != nil {
		t.Fatal(err)
	}
	copy, err := service.CopyItemToClipboard(item.ID)
	if err != nil || copy.File || len(stub.writes) != 1 || len(stub.fileAttempts) != 0 {
		t.Fatalf("fallback on staging failure = %+v, err = %v", copy, err)
	}
}

func TestIssue49ReferencesSurviveQueueChanges(t *testing.T) {
	service, item, _ := clipboardFixture(t)
	stub := stubClipboard(t)
	stub.fileErr = nil
	want, err := os.ReadFile(item.resultPath())
	if err != nil {
		t.Fatal(err)
	}
	if _, err := service.CopyItemToClipboard(item.ID); err != nil {
		t.Fatal(err)
	}
	first := stub.files[0]
	// Recompression removes the old encoded result via resetOutcome.
	service.resetOutcome(item)
	if _, err := service.CopyItemToClipboard(item.ID); err != nil {
		t.Fatal(err)
	}
	if first == stub.files[1] {
		t.Fatal("next copy reused the earlier reference path")
	}
	if _, err := service.Remove([]int64{item.ID}); err != nil {
		t.Fatal(err)
	}
	got, err := os.ReadFile(first)
	if err != nil || !bytes.Equal(got, want) {
		t.Fatalf("remove/recompression invalidated or changed copied bytes: %v", err)
	}
	service.Cleanup()
	for _, path := range stub.files {
		if _, err := os.Stat(path); !os.IsNotExist(err) {
			t.Fatalf("quit did not clean clipboard file %s: %v", path, err)
		}
	}
}

func TestIssue49ClipboardFileRetentionIsBounded(t *testing.T) {
	service, item, _ := clipboardFixture(t)
	stub := stubClipboard(t)
	stub.fileErr = nil
	for range maxClipboardFiles + 1 {
		if _, err := service.CopyItemToClipboard(item.ID); err != nil {
			t.Fatal(err)
		}
	}
	if len(service.clipboardCopies) != maxClipboardFiles {
		t.Fatalf("retained = %d, want %d", len(service.clipboardCopies), maxClipboardFiles)
	}
	if _, err := os.Stat(stub.files[0]); !os.IsNotExist(err) {
		t.Fatalf("oldest reference was not pruned: %v", err)
	}
	for _, path := range stub.files[1:] {
		assertClipboardFileBytes(t, path, item.resultPath())
	}
	if dirs, _ := filepath.Glob(filepath.Join(service.tempDir, "clipboard-*")); len(dirs) != maxClipboardFiles {
		t.Fatalf("clipboard directories = %d, want bounded %d", len(dirs), maxClipboardFiles)
	}
}

func TestIssue49StartupOnlyCleansStaleClipboardDirectories(t *testing.T) {
	cache := t.TempDir()
	stale := filepath.Join(cache, "session-old", "clipboard-old")
	keep := []string{
		filepath.Join(cache, "session-old", "result.webp"),
		filepath.Join(cache, "not-a-session", "clipboard-other", "keep.webp"),
	}
	for _, path := range append([]string{filepath.Join(stale, "result.webp")}, keep...) {
		if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(path, []byte("local fixture"), 0o600); err != nil {
			t.Fatal(err)
		}
	}
	cleanupStaleClipboardDirs(cache)
	if _, err := os.Stat(stale); !os.IsNotExist(err) {
		t.Fatalf("crashed-session clipboard copies survive startup: %v", err)
	}
	for _, path := range keep {
		if _, err := os.Stat(path); err != nil {
			t.Fatalf("startup removed an unrelated file: %s: %v", path, err)
		}
	}
}

func TestIssue49FilePriorityCannotBypassCaptureOwnership(t *testing.T) {
	for _, scenario := range []string{"empty", "text", "new-image", "expired-lease", "no-digest"} {
		t.Run(scenario, func(t *testing.T) {
			service, item, raw := clipboardFixture(t)
			stub := stubClipboard(t)
			stub.fileErr = nil
			stub.read, stub.activeLease = raw, 7
			if scenario != "no-digest" {
				service.rememberClipboardImage(item.Path, raw, 7)
			}
			switch scenario {
			case "empty":
				stub.read = nil
			case "text":
				stub.read, stub.readText = nil, "new user text"
			case "new-image":
				stub.read = otherClipboardPNG(t, 32, 32, true)
			case "expired-lease":
				stub.activeLease = 0
			}
			out, err := service.CopyCaptureResult(item.ID)
			if err != nil || !out.Skipped || out.Copied || len(stub.fileAttempts) != 0 || len(stub.writes) != 0 {
				t.Fatalf("%s: outcome=%+v, file attempts=%d, PNG writes=%d, err=%v", scenario, out, len(stub.fileAttempts), len(stub.writes), err)
			}
		})
	}
}

func TestIssue49GuardedAndLastCopiesReportTheActualFile(t *testing.T) {
	service, item, raw := clipboardFixture(t)
	stub := stubClipboard(t)
	stub.fileErr = nil
	stub.read, stub.activeLease = reencodePNG(t, raw), 9
	service.rememberClipboardImage(item.Path, raw, 9)
	out, err := service.CopyCaptureResult(item.ID)
	if err != nil || !out.Copied || out.Clipboard == nil || !out.Clipboard.File {
		t.Fatalf("guarded file copy = %+v, err = %v", out, err)
	}
	last, err := service.CopyLastResult()
	if err != nil || last.Clipboard == nil || !last.Clipboard.File || last.Clipboard.Bytes != out.Clipboard.Bytes {
		t.Fatalf("last file copy = %+v, err = %v", last, err)
	}
	if len(stub.files) != 2 || len(stub.writes) != 0 {
		t.Fatalf("file writes=%d, PNG writes=%d", len(stub.files), len(stub.writes))
	}
}

func TestIssue49QuitDoesNotWaitForANativeClipboardWrite(t *testing.T) {
	for _, kind := range []string{"file", "bitmap"} {
		t.Run(kind, func(t *testing.T) {
			service, item, _ := clipboardFixture(t)
			stubClipboard(t)
			entered, release := make(chan struct{}), make(chan struct{})
			write := func() (uint64, error) {
				close(entered)
				<-release // Models a worker waiting for Clipboard.Write's UI thread.
				return 1, nil
			}
			if kind == "file" {
				clipboardWriteFile = func(string, []byte) (uint64, error) { return write() }
			} else {
				clipboardWriteImage = func([]byte) (uint64, error) { return write() }
			}
			done := make(chan error, 1)
			go func() {
				_, err := service.CopyItemToClipboard(item.ID)
				done <- err
			}()
			<-entered
			cleaned := make(chan struct{})
			go func() { service.Cleanup(); close(cleaned) }()
			blocked := false
			select {
			case <-cleaned:
			case <-time.After(time.Second):
				blocked = true
			}
			close(release)
			<-cleaned
			if err := <-done; err == nil {
				t.Error("copy finishing after quit was reported as successful")
			}
			if blocked {
				t.Error("quit waited for a worker that was waiting for the UI thread")
			}
			if service.tempDir != "" || len(service.clipboardCopies) != 0 {
				t.Fatal("late clipboard write recreated or retained files after quit")
			}
			if _, err := service.ensureTempDir(); err == nil {
				t.Fatal("quit allowed a new session directory")
			}
		})
	}
}
