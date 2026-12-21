package main

import (
	"bytes"
	"context"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/gen2brain/h265/heic"
)

func TestIssue51HEICQueueCompressPreviewExport(t *testing.T) {
	dir := t.TempDir()
	data, err := os.ReadFile(issue51Fixture("portrait-large.heic"))
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"iphone.HEIC", "camera.heif"} {
		if err := os.WriteFile(filepath.Join(dir, name), data, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	service := newTestService(t)
	result, err := service.AddPaths([]string{dir})
	if err != nil || result.Added != 2 || len(result.Skipped) != 0 {
		t.Fatalf("HEIC/HEIF add=%+v err=%v", result, err)
	}
	waitFor(t, "HEIC thumbnails", func() bool {
		for _, item := range service.State().Items {
			if item.Thumb == "" {
				return false
			}
		}
		return true
	})
	for _, item := range service.State().Items {
		cfg := decodeDataURLConfig(t, item.Thumb)
		if item.Format != "HEIC" || item.Width != 480 || item.Height != 640 || cfg.Width != 270 || cfg.Height != 360 {
			t.Fatalf("queue/thumbnail must be portrait: %s %dx%d thumb=%+v", item.Format, item.Width, item.Height, cfg)
		}
	}
	s := defaultSettings()
	s.MaxDimension = 320
	if err := service.Compress(s); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "HEIC compression", func() bool { return !service.State().Batch.Running })
	for _, item := range service.State().Items {
		if !item.completed() || item.Outcome.OutputFormat != "JPEG" || item.Outcome.Width != 240 || item.Outcome.Height != 320 {
			t.Fatalf("HEIC resize/compression: status=%s outcome=%+v", item.Status, item.Outcome)
		}
		preview, err := service.Preview(item.ID)
		if err != nil || preview.BeforeWidth != 480 || preview.BeforeHeight != 640 || preview.AfterWidth != 240 || preview.AfterHeight != 320 {
			t.Fatalf("HEIC preview=%+v err=%v", preview, err)
		}
	}
	export, err := service.ExportProcessed([]int64{service.State().Items[0].ID, service.State().Items[1].ID})
	if err != nil || export.Count != 2 {
		t.Fatalf("HEIC export=%+v err=%v", export, err)
	}
	for _, path := range export.Paths {
		f, err := os.Open(path)
		if err != nil {
			t.Fatal(err)
		}
		cfg, format, err := image.DecodeConfig(f)
		f.Close()
		if err != nil || format != "jpeg" || cfg.Width != 240 || cfg.Height != 320 || !strings.HasSuffix(path, "-anypic.jpg") {
			t.Fatalf("HEIC export %s = %+v %s %v", path, cfg, format, err)
		}
	}
	for _, name := range []string{"iphone.HEIC", "camera.heif"} {
		original, err := os.ReadFile(filepath.Join(dir, name))
		if err != nil || !bytes.Equal(original, data) {
			t.Fatalf("original HEIC/HEIF was changed: %s", name)
		}
	}
}

func TestIssue51HEICTargetSizeIncludesMetadata(t *testing.T) {
	for _, format := range []string{"auto", "jpeg", "png", "webp"} {
		t.Run(format, func(t *testing.T) {
			service := newTestService(t)
			const target = 10000
			outcome := service.compressOne(context.Background(), 1, issue51Fixture("portrait-orientation-6.heic"), "HEIC", "iphone.heic", false, Settings{
				Format: format, TargetSize: target, Quality: 82, Suffix: "-anypic",
			})
			if !outcome.Successful() {
				t.Fatal(outcome.Err())
			}
			got := outcome.Snapshot()
			info, err := os.Stat(outcome.Path())
			if err != nil || info.Size() != got.CompressedSize || got.TargetBytes != target || got.Kind != OutcomeEncoded {
				t.Fatalf("HEIC target facts=%+v, stat=%v err=%v", got, info, err)
			}
			if format == "png" {
				if !got.TargetMissed || got.TargetQuality != 0 || got.CompressedSize <= target {
					t.Fatalf("lossless PNG must report its missed target: %+v", got)
				}
			} else if got.TargetMissed || got.CompressedSize > target || got.TargetQuality < 10 || got.TargetQuality >= 100 {
				t.Fatalf("HEIC quality search must fit metadata and pixels: %+v", got)
			}
			if (format == "auto" || format == "jpeg") && (got.Metadata == nil || !got.Metadata.EXIFKept || !got.Metadata.ICCKept) {
				t.Fatalf("target was met by discarding HEIC metadata: %+v", got)
			}
		})
	}
	service := newTestService(t)
	outcome := service.compressOne(context.Background(), 1, issue51Fixture("portrait-orientation-6.heic"), "HEIC", "iphone.heic", false, Settings{
		Format: "auto", TargetSize: 1, Suffix: "-anypic",
	})
	got := outcome.Snapshot()
	if !outcome.Successful() || !got.TargetMissed || got.TargetQuality != 10 || got.CompressedSize <= 1 {
		t.Fatalf("an impossible HEIC cap must retain the minimum result honestly: %+v", got)
	}
}

func TestIssue51TransparentHEICKeepsActualAlpha(t *testing.T) {
	path := issue51Fixture("alpha.heic")
	img := issue51Decode(t, path)
	// This real HEIC has a losslessly encoded auxiliary alpha plane, recorded
	// against macOS ImageIO: three vertical strips of 0, 128 and 255. The
	// supplied WASM decoder incorrectly returns 160 at (0,0), so merely asking
	// imageHasAlpha or preserving the decoder's output is insufficient.
	for y := 0; y < 64; y++ {
		for x := 0; x < 96; x++ {
			want := uint32(255)
			if x < 32 {
				want = 0
			} else if x < 64 {
				want = 128
			}
			_, _, _, alpha := img.At(x, y).RGBA()
			if alpha != want*257 {
				t.Fatalf("HEIC alpha (%d,%d)=%d, want %d", x, y, alpha, want*257)
			}
		}
	}
	for _, format := range []string{"auto", "jpeg", "png"} {
		service := newTestService(t)
		outcome := service.compressOne(context.Background(), 1, path, "HEIC", "alpha.heic", false, Settings{
			Format: format, Quality: 82, Suffix: "-anypic", TargetSize: 1,
		})
		got := outcome.Snapshot()
		if !outcome.Successful() || got.OutputFormat != "PNG" || !got.HasAlpha || !got.TargetMissed || got.TargetQuality != 0 {
			t.Fatalf("transparent HEIC must stay lossless PNG: %+v", got)
		}
		f, err := os.Open(outcome.Path())
		if err != nil {
			t.Fatal(err)
		}
		decoded, err := png.Decode(f)
		f.Close()
		if err != nil || !imagesPixelEqual(img, decoded) {
			t.Fatalf("PNG changed the transparent HEIC pixels: %v", err)
		}
	}
}

func TestIssue51HEICBeautifyAndRedactionMatchPNGInput(t *testing.T) {
	dir := t.TempDir()
	heicPath := filepath.Join(dir, "photo.heic")
	heicData, err := os.ReadFile(issue51Fixture("portrait-orientation-6.heic"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(heicPath, heicData, 0o600); err != nil {
		t.Fatal(err)
	}
	pngPath := filepath.Join(dir, "reference.png")
	writePNG(t, pngPath, issue51Decode(t, heicPath))
	service := newTestService(t)
	result, err := service.AddPaths([]string{heicPath, pngPath})
	if err != nil || result.Added != 2 {
		t.Fatalf("beautify inputs=%+v err=%v", result, err)
	}
	waitFor(t, "beautify thumbnails", func() bool {
		state := service.State()
		return state.Items[0].Thumb != "" && state.Items[1].Thumb != ""
	})
	ids := []int64{result.Snapshot.Items[0].ID, result.Snapshot.Items[1].ID}
	style := defaultFrameStyle()
	style.Redactions = []RedactionRect{{X: 0.1, Y: 0.2, Width: 0.5, Height: 0.4}}
	a, err := service.PreviewDecorated(ids[0], style)
	if err != nil {
		t.Fatal(err)
	}
	b, err := service.PreviewDecorated(ids[1], style)
	if err != nil || a.Image != b.Image || a.Content != b.Content {
		t.Fatalf("HEIC beautify/redaction preview differs from oriented PNG: %v", err)
	}
	plain := style
	plain.Redactions = nil
	unredacted, err := service.PreviewDecorated(ids[0], plain)
	if err != nil || unredacted.Image == a.Image {
		t.Fatalf("redaction did not change the actual HEIC preview pixels: %v", err)
	}
	for _, id := range ids {
		if _, err := service.DecorateItem(id, style); err != nil {
			t.Fatal(err)
		}
	}
	state := service.State()
	first, err := os.ReadFile(state.Items[0].Path)
	if err != nil {
		t.Fatal(err)
	}
	second, err := os.ReadFile(state.Items[1].Path)
	if err != nil || !bytes.Equal(first, second) || state.Items[0].Format != "PNG" {
		t.Fatalf("applied HEIC must match the same redacted PNG workflow: %v", err)
	}
	original, err := os.ReadFile(heicPath)
	if err != nil || !bytes.Equal(original, heicData) {
		t.Fatal("HEIC beautify changed the original")
	}
	waitFor(t, "applied thumbnails", func() bool {
		state := service.State()
		return state.Items[0].Thumb != "" && state.Items[1].Thumb != ""
	})
}

func TestIssue51HEIC12MPRealPortrait(t *testing.T) {
	img := issue51Decode(t, issue51Fixture("iphone-portrait-12mp.heic"))
	if b := img.Bounds(); b.Dx() != 3024 || b.Dy() != 4032 {
		t.Fatalf("real 12MP portrait was rotated twice or left sideways: %v", b)
	}
}

func BenchmarkIssue51HEIC12MP(b *testing.B) {
	data, err := os.ReadFile(issue51Fixture("iphone-portrait-12mp.heic"))
	if err != nil {
		b.Fatal(err)
	}
	for _, tc := range []struct {
		name    string
		threads int
	}{{"single-thread", 1}, {"default-threads", 0}} {
		b.Run(tc.name, func(b *testing.B) {
			opts := heic.Options{AutoRotate: true, Threads: tc.threads}
			b.Logf("backend=h265 pure Go threads=%d input=%d bytes 3024x4032 pixels; no race instrumentation", tc.threads, len(data))
			// Warm outside the timed iterations. The input is already in memory.
			if _, err := heic.Decode(bytes.NewReader(data), opts); err != nil {
				b.Fatal(err)
			}
			b.ReportAllocs()
			b.ResetTimer()
			for b.Loop() {
				img, err := heic.Decode(bytes.NewReader(data), opts)
				if err != nil || img.Bounds().Dx() != 3024 || img.Bounds().Dy() != 4032 {
					b.Fatalf("12MP decode failed: %v", err)
				}
			}
		})
	}
}
