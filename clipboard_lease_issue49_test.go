package main

import (
	"bytes"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"sync/atomic"
	"testing"
	"time"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/transfer"
)

type issue49ClipboardOffer struct {
	data    transfer.Data
	options mygo.ClipboardOptions
}

// Only replace the native boundary: these tests execute the real file/image
// writers and their shared lease registry without touching an OS clipboard.
func stubIssue49NativeClipboard(t *testing.T, write func(transfer.Data, mygo.ClipboardOptions) error) {
	t.Helper()
	original := clipboardWriteTransfer
	platform := clipboardPlatform
	clipboardPlatform = "darwin" // Model the dual-format desktop unless a case selects Linux.
	clipboardLeaseMu.Lock()
	next, active := clipboardLeaseNext, clipboardLeaseActive
	clipboardLeaseNext, clipboardLeaseActive = 0, 0
	clipboardLeaseMu.Unlock()
	clipboardWriteTransfer = write
	t.Cleanup(func() {
		clipboardWriteTransfer = original
		clipboardPlatform = platform
		clipboardLeaseMu.Lock()
		clipboardLeaseNext, clipboardLeaseActive = next, active
		clipboardLeaseMu.Unlock()
	})
}

func TestIssue49FileLeaseOffersExistingFileURLWithoutPNG(t *testing.T) {
	path := filepath.Join(t.TempDir(), "compressed # 50% 中文 (1).jpg")
	writeJPEG(t, path, gradientImage(48, 32, false), 60)
	original, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var offers []issue49ClipboardOffer
	stubIssue49NativeClipboard(t, func(data transfer.Data, options mygo.ClipboardOptions) error {
		offers = append(offers, issue49ClipboardOffer{data: data, options: options})
		return nil
	})

	token, err := writeClipboardFileWithLease(path, nil)
	if err != nil || token == 0 || !clipboardLeaseStillActive(token) {
		t.Fatalf("file write token=%d active=%t: %v", token, clipboardLeaseStillActive(token), err)
	}
	if len(offers) != 1 {
		t.Fatalf("native writes=%d, want 1", len(offers))
	}
	offer := offers[0]
	if !slices.Equal(offer.data.Formats(), []transfer.Format{transfer.FileList, transfer.URIList}) {
		t.Fatalf("native formats=%v, want FileList and URIList only", offer.data.Formats())
	}
	if _, err := offer.data.Read(transfer.PNG); !errors.Is(err, transfer.ErrFormat) {
		t.Fatalf("file offer unexpectedly has a PNG representation: %v", err)
	}
	files, err := offer.data.Files()
	if err != nil || !slices.Equal(files, []string{path}) {
		t.Fatalf("file URL round-trip=%q: %v, want %q", files, err, path)
	}
	for _, format := range []transfer.Format{transfer.FileList, transfer.URIList} {
		serialized, err := offer.data.Read(format)
		if err != nil || !bytes.HasPrefix(serialized, []byte("file:///")) {
			t.Fatalf("%s=%q: %v, want a local file URL", format, serialized, err)
		}
		if !bytes.Contains(serialized, []byte("%23")) || !bytes.Contains(serialized, []byte("%25")) || bytes.Contains(serialized, []byte(" ")) {
			t.Fatalf("%s did not escape the file name: %q", format, serialized)
		}
	}
	if offer.options.OnRelease == nil {
		t.Fatal("file write omitted the lease release callback")
	}
	offer.options.OnRelease()
	if clipboardLeaseStillActive(token) {
		t.Fatal("released file lease remained active")
	}
	remaining, err := os.ReadFile(files[0])
	if err != nil || !bytes.Equal(remaining, original) {
		t.Fatalf("provider release removed or changed the referenced JPEG: %v", err)
	}
}

func TestIssue49FileAndImageWritesShareLeaseOwnership(t *testing.T) {
	path := filepath.Join(t.TempDir(), "compressed.jpg")
	writeJPEG(t, path, gradientImage(12, 8, false), 60)
	pngData := otherClipboardPNG(t, 9, 7, true)
	var offers []issue49ClipboardOffer
	stubIssue49NativeClipboard(t, func(data transfer.Data, options mygo.ClipboardOptions) error {
		offers = append(offers, issue49ClipboardOffer{data: data, options: options})
		return nil
	})

	imageToken, err := writeClipboardImageWithLease(pngData)
	if err != nil || !clipboardLeaseStillActive(imageToken) {
		t.Fatalf("image write token=%d: %v", imageToken, err)
	}
	fileToken, err := writeClipboardFileWithLease(path, nil)
	if err != nil || fileToken == imageToken || !clipboardLeaseStillActive(fileToken) || clipboardLeaseStillActive(imageToken) {
		t.Fatalf("file write did not take shared ownership: image=%d file=%d err=%v", imageToken, fileToken, err)
	}
	if len(offers) != 2 || offers[0].options.OnRelease == nil || offers[1].options.OnRelease == nil {
		t.Fatalf("writes=%d, want image and file offers with release callbacks", len(offers))
	}
	writtenPNG, err := offers[0].data.Read(transfer.PNG)
	if err != nil || !bytes.Equal(writtenPNG, pngData) {
		t.Fatalf("image writer changed its PNG payload: %v", err)
	}
	offers[0].options.OnRelease()
	if !clipboardLeaseStillActive(fileToken) {
		t.Fatal("an old image release invalidated the new file lease")
	}

	newImageToken, err := writeClipboardImageWithLease(pngData)
	if err != nil || newImageToken == fileToken || !clipboardLeaseStillActive(newImageToken) || clipboardLeaseStillActive(fileToken) {
		t.Fatalf("new image did not replace file ownership: file=%d image=%d err=%v", fileToken, newImageToken, err)
	}
	if len(offers) != 3 || offers[2].options.OnRelease == nil {
		t.Fatal("new image write omitted its native offer or release callback")
	}
	offers[1].options.OnRelease()
	if !clipboardLeaseStillActive(newImageToken) {
		t.Fatal("an old file release invalidated the new image lease")
	}
	offers[2].options.OnRelease()
	offers[2].options.OnRelease()
	if clipboardLeaseStillActive(newImageToken) || clipboardLeaseStillActive(0) {
		t.Fatal("released or zero lease remained active")
	}
}

func TestIssue49FailedNativeWritesCannotLeaveALiveLease(t *testing.T) {
	path := filepath.Join(t.TempDir(), "compressed.jpg")
	writeJPEG(t, path, gradientImage(12, 8, false), 60)
	pngData := otherClipboardPNG(t, 9, 7, true)
	boom := errors.New("mock native clipboard failure")
	var offers []issue49ClipboardOffer
	stubIssue49NativeClipboard(t, func(data transfer.Data, options mygo.ClipboardOptions) error {
		offers = append(offers, issue49ClipboardOffer{data: data, options: options})
		if len(offers) == 1 {
			return nil
		}
		return boom
	})
	previous, err := writeClipboardImageWithLease(pngData)
	if err != nil || !clipboardLeaseStillActive(previous) {
		t.Fatalf("initial image write=%d: %v", previous, err)
	}
	for _, write := range []func() (uint64, error){
		func() (uint64, error) { return writeClipboardFileWithLease(path, nil) },
		func() (uint64, error) { return writeClipboardImageWithLease(pngData) },
	} {
		token, err := write()
		if token != 0 || !errors.Is(err, boom) {
			t.Fatalf("failed native write token=%d err=%v, want zero and native error", token, err)
		}
		clipboardLeaseMu.Lock()
		failedToken, active := clipboardLeaseNext, clipboardLeaseActive
		clipboardLeaseMu.Unlock()
		if active != 0 || clipboardLeaseStillActive(failedToken) || clipboardLeaseStillActive(previous) {
			t.Fatalf("failed write left ownership: failed=%d previous=%d active=%d", failedToken, previous, active)
		}
		// A late native callback must not revive ownership after failure.
		offers[len(offers)-1].options.OnRelease()
		if clipboardLeaseStillActive(failedToken) {
			t.Fatal("failed write's release callback revived its token")
		}
	}
}

func TestIssue49InvalidFileOrBitmapNeverCallsNativeClipboard(t *testing.T) {
	dir := t.TempDir()
	existing := filepath.Join(dir, "existing.jpg")
	writeJPEG(t, existing, gradientImage(12, 8, false), 60)
	cwd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	invalidPaths := []string{filepath.Join(dir, "missing.jpg"), dir, "", "invalid\x00.jpg"}
	if relative, err := filepath.Rel(cwd, existing); err == nil {
		// Stat can find this file; FileData must still reject its relative path.
		invalidPaths = append(invalidPaths, relative)
	}
	calls := 0
	stubIssue49NativeClipboard(t, func(transfer.Data, mygo.ClipboardOptions) error {
		calls++
		return nil
	})
	for _, path := range invalidPaths {
		token, err := writeClipboardFileWithLease(path, nil)
		if err == nil || token != 0 {
			t.Fatalf("invalid file %q token=%d err=%v", path, token, err)
		}
	}
	for _, data := range [][]byte{nil, []byte("invalid PNG"), pngSignature} {
		token, err := writeClipboardImageWithLease(data)
		if err == nil || token != 0 {
			t.Fatalf("invalid bitmap token=%d err=%v", token, err)
		}
	}
	if calls != 0 {
		t.Fatalf("invalid data made %d native calls, want none", calls)
	}
	clipboardLeaseMu.Lock()
	next, active := clipboardLeaseNext, clipboardLeaseActive
	clipboardLeaseMu.Unlock()
	if next != 0 || active != 0 {
		t.Fatalf("invalid data allocated ownership: next=%d active=%d", next, active)
	}
}

func TestIssue49GuardedCopyWaitsForPrecedingManualClipboardWrite(t *testing.T) {
	for _, kind := range []string{"file", "text"} {
		t.Run(kind, func(t *testing.T) {
			service, item, raw := clipboardFixture(t)
			stub := stubClipboard(t)
			var current atomic.Pointer[clipboardState]
			current.Store(&clipboardState{image: raw})
			var activeLease atomic.Uint64
			activeLease.Store(9)
			service.rememberClipboardImage(item.Path, raw, 9)
			clipboardLeaseValid = func(token uint64) bool { return token != 0 && activeLease.Load() == token }

			entered, release := make(chan struct{}), make(chan struct{})
			readBeforeManualFinished := make(chan struct{}, 1)
			var nativeWrites atomic.Int32
			var manualFinished atomic.Bool
			clipboardReadState = func() clipboardState {
				state := *current.Load()
				if !manualFinished.Load() {
					select {
					case readBeforeManualFinished <- struct{}{}:
					default:
					}
				}
				return state
			}
			clipboardWriteFile = func(path string, bitmap []byte) (uint64, error) {
				if _, err := os.Stat(path); err != nil {
					return 0, err
				}
				if nativeWrites.Add(1) == 1 {
					close(entered)
					<-release // The preceding manual copy has not yet acquired the native clipboard.
				}
				state := &clipboardState{} // A native file reference has no bitmap or text.
				if kind == "text" {
					state.text = "newer copied text"
				}
				current.Store(state)
				activeLease.Store(0)
				manualFinished.Store(true)
				return 1, nil
			}
			type manualResult struct {
				copy ClipboardCopy
				err  error
			}
			manualDone := make(chan manualResult, 1)
			go func() {
				copy, err := service.CopyItemToClipboard(item.ID)
				manualDone <- manualResult{copy: copy, err: err}
			}()
			<-entered
			type guardedResult struct {
				out CopyOutcome
				err error
			}
			guardedStarted, guardedDone := make(chan struct{}), make(chan guardedResult, 1)
			go func() {
				close(guardedStarted)
				out, err := service.CopyCaptureResult(item.ID)
				guardedDone <- guardedResult{out: out, err: err}
			}()
			<-guardedStarted
			checkedTooEarly := false
			select {
			case <-readBeforeManualFinished:
				checkedTooEarly = true
			case <-time.After(50 * time.Millisecond):
				// A queued guarded copy must wait; it cannot inspect the old capture here.
			}
			close(release)
			manual := <-manualDone
			guarded := <-guardedDone
			if checkedTooEarly {
				t.Error("guard checked capture ownership before the preceding native write finished")
			}
			if manual.err != nil || !manual.copy.File {
				t.Fatalf("preceding manual copy=%+v, err=%v", manual.copy, manual.err)
			}
			if guarded.err != nil || !guarded.out.Skipped || guarded.out.Copied {
				t.Fatalf("guarded copy=%+v, err=%v; want newer %s clipboard preserved", guarded.out, guarded.err, kind)
			}
			if nativeWrites.Load() != 1 || len(stub.writes) != 0 {
				t.Fatalf("native file writes=%d bitmap writes=%d, want only the preceding manual file write", nativeWrites.Load(), len(stub.writes))
			}
		})
	}
}
