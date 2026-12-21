package main

import (
	"bytes"
	"context"
	"image"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

// #51's HEIC decoder worked in unsigned development tests but killed v0.1.20
// under macOS hardened runtime. Run the real watched-folder pipeline in a
// separately signed process: a kernel SIGKILL cannot be recovered in Go.
// The reporter supplied crash reports, but no HEIC. Reuse #51's real HEVC
// portrait fixtures; all settings, inputs and outputs stay in t.TempDir().
func TestIssue51HardenedRuntimeHEIC(t *testing.T) {
	const childEnv = "ANYPIC_HEIC_HARDENED_TEST_CHILD"
	if os.Getenv(childEnv) == "1" {
		// The single h265 backend is pure Go on every platform (#54); still
		// exercise it in a real hardened runtime process to preserve #51.
		t.Run("JPEGThenHEICInWatchedFolder", issue51HardenedWatch)
		t.Run("12MPPortrait", TestIssue51HEIC12MPRealPortrait)
		t.Run("QueuePreviewExport", TestIssue51HEICQueueCompressPreviewExport)
		t.Run("AuxiliaryAlpha", TestIssue51TransparentHEICKeepsActualAlpha)
		return
	}

	app := filepath.Join(t.TempDir(), "AnyPic.app")
	bin := filepath.Join(app, "Contents", "MacOS", "AnyPic")
	if err := os.MkdirAll(filepath.Dir(bin), 0o700); err != nil {
		t.Fatal(err)
	}
	info := `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>AnyPic</string>
<key>CFBundleIdentifier</key><string>com.anypic.heic-runtime-test</string>
<key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>`
	if err := os.WriteFile(filepath.Join(app, "Contents", "Info.plist"), []byte(info), 0o600); err != nil {
		t.Fatal(err)
	}
	source, err := os.Open(os.Args[0])
	if err != nil {
		t.Fatal(err)
	}
	defer source.Close()
	dest, err := os.OpenFile(bin, os.O_CREATE|os.O_EXCL|os.O_WRONLY, 0o700)
	if err != nil {
		t.Fatal(err)
	}
	_, copyErr := io.Copy(dest, source)
	closeErr := dest.Close()
	if copyErr != nil || closeErr != nil {
		t.Fatalf("copy test executable: %v; close: %v", copyErr, closeErr)
	}
	for _, args := range [][]string{
		{"--force", "--deep", "--sign", "-", "--options", "runtime", app},
		{"--verify", "--deep", "--strict", app},
	} {
		if out, err := exec.Command("codesign", args...).CombinedOutput(); err != nil {
			t.Fatalf("codesign %v: %v\n%s", args, err, out)
		}
	}
	if out, err := exec.Command("codesign", "-dvv", app).CombinedOutput(); err != nil || !bytes.Contains(out, []byte("runtime)")) || !bytes.Contains(out, []byte("Signature=adhoc")) {
		t.Fatalf("child must have hardened runtime and ad-hoc signing: %v\n%s", err, out)
	}
	t.Log("codesign --force --deep --sign - --options runtime", app)
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Minute)
	defer cancel()
	cmd := exec.CommandContext(ctx, bin, "-test.run=^TestIssue51HardenedRuntimeHEIC$", "-test.v")
	cmd.Env = append(os.Environ(), childEnv+"=1")
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("hardened HEIC process: %v (context: %v)\n%s", err, ctx.Err(), out)
	}
	t.Logf("hardened HEIC process exited successfully:\n%s", out)
}

func issue51HardenedWatch(t *testing.T) {
	a, clock := issue53Runtime(t)
	root := t.TempDir()
	s := defaultSettings()
	s.WatchFolder, s.WatchFolderPath, s.AutoProcess = "on", root, "off"
	s.Format, s.Suffix = "auto", "-anypic"
	issue53Start(t, a, clock, s)

	for i, name := range []string{"photo.jpg", "iphone.heic"} {
		path := filepath.Join(root, name)
		if i == 0 {
			issue53JPEG(t, path, 1)
		} else {
			data, err := os.ReadFile(issue51Fixture("portrait-large.heic"))
			if err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(path, data, 0o600); err != nil {
				t.Fatal(err)
			}
		}
		original, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		clock.pulse(t)
		clock.pulse(t)
		issue53BatchDone(t, a)
		state := a.State()
		if state.Watch.Processed != i+1 || len(state.Items) != i+1 || state.Items[i].Status != statusDone {
			t.Fatalf("watched %s did not finish: %+v", name, state)
		}
		output := filepath.Join(root, []string{"photo-anypic.jpg", "iphone-anypic.jpg"}[i])
		f, err := os.Open(output)
		if err != nil {
			t.Fatal(err)
		}
		cfg, format, decodeErr := image.DecodeConfig(f)
		f.Close()
		if decodeErr != nil || format != "jpeg" || (i == 1 && (cfg.Width != 480 || cfg.Height != 640)) {
			t.Fatalf("watched JPEG output: %+v %s %v", cfg, format, decodeErr)
		}
		if after, err := os.ReadFile(path); err != nil || !bytes.Equal(after, original) {
			t.Fatalf("original %s changed: %v", name, err)
		}
		t.Logf("%s -> %s (%dx%d), original preserved", name, filepath.Base(output), cfg.Width, cfg.Height)
	}
}
