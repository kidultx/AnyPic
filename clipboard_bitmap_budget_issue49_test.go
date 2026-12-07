package main

import (
	"bytes"
	"image"
	"image/color"
	"image/png"
	"testing"
	"time"

	"github.com/disintegration/imaging"
)

func frozenIssue49BitmapBudget() clipboardBitmapBudget {
	budget := issue49BitmapBudget()
	start := time.Unix(100, 0)
	budget.now = func() time.Time { return start }
	return budget
}

func setIssue49BitmapPlatform(t *testing.T, platform string) {
	t.Helper()
	previous := clipboardPlatform
	clipboardPlatform = platform
	t.Cleanup(func() { clipboardPlatform = previous })
}

// No source file was supplied. These local fixtures preserve the review's
// literal screenshot dimensions and formats. Freeze only the clock here so
// the memory regression is independent of race instrumentation/hardware;
// separate tests exercise the real 200ms boundary with an injected clock.
func TestIssue49DesktopScreenshotsFitBitmapBudget(t *testing.T) {
	for _, fixture := range []struct {
		name, format  string
		width, height int
	}{
		{"1440pJPEG", "JPEG", 2560, 1440},
		{"RetinaPNG", "PNG", 3024, 1964},
	} {
		t.Run(fixture.name, func(t *testing.T) {
			data, err := encodeStill(gradientImage(fixture.width, fixture.height, false), fixture.format, 80)
			if err != nil {
				t.Fatal(err)
			}
			for _, platform := range []string{"darwin", "windows", "linux"} {
				t.Run(platform, func(t *testing.T) {
					setIssue49BitmapPlatform(t, platform)
					bitmap, reason := prepareClipboardBitmap(data, frozenIssue49BitmapBudget())
					if reason != "" || len(bitmap) == 0 {
						t.Fatalf("%dx%d %s lost bitmap on %s: bytes=%d, reason=%q", fixture.width, fixture.height, fixture.format, platform, len(bitmap), reason)
					}
					config, err := png.DecodeConfig(bytes.NewReader(bitmap))
					if err != nil || config.Width != fixture.width || config.Height != fixture.height {
						t.Fatalf("PNG dimensions=%+v, error=%v", config, err)
					}
					if fixture.format == "PNG" && &bitmap[0] != &data[0] {
						t.Fatal("Retina PNG must reuse its original buffer")
					}
				})
			}
		})
	}
}

func TestIssue49WindowsTranscodeBudgetDoesNotChargeOtherPlatforms(t *testing.T) {
	config := image.Config{Width: 2560, Height: 1440, ColorModel: color.NRGBAModel}
	limits := make(map[string]int64)
	for _, platform := range []string{"darwin", "windows", "linux"} {
		setIssue49BitmapPlatform(t, platform)
		limits[platform] = clipboardBitmapNativeEncodedLimit(config, int64(len("JPEG source")), clipboardBitmapMaxBytes)
	}
	if limits["darwin"] <= 0 || limits["darwin"] != limits["linux"] {
		t.Fatalf("macOS/Linux should have the same available memory: %v", limits)
	}
	if limits["windows"] <= 0 || limits["windows"] >= limits["darwin"] {
		t.Fatalf("only Windows should pay for later DIB buffers, without summing both phases: %v", limits)
	}
	setIssue49BitmapPlatform(t, "windows")
	config.ColorModel = color.YCbCrModel // PNG preserves this as RGB16.
	if rgb16 := clipboardBitmapNativeEncodedLimit(config, int64(len("JPEG source")), clipboardBitmapMaxBytes); rgb16 <= 0 || rgb16 >= limits["windows"] {
		t.Fatalf("RGB16 must account for its larger Windows PNG decode: RGB16=%d, RGB8=%d", rgb16, limits["windows"])
	}
}

func TestIssue49JPEGClipboardKeepsAllDecodedColorBits(t *testing.T) {
	setIssue49BitmapPlatform(t, "darwin")
	data, err := encodeStill(gradientImage(120, 90, false), "JPEG", 80)
	if err != nil {
		t.Fatal(err)
	}
	want, err := imaging.Decode(bytes.NewReader(data), imaging.AutoOrientation(true))
	if err != nil {
		t.Fatal(err)
	}
	bitmap, reason := prepareClipboardBitmap(data, frozenIssue49BitmapBudget())
	got, err := png.Decode(bytes.NewReader(bitmap))
	if err != nil || reason != "" || imagePixelDigest(got) != imagePixelDigest(normalizeDecodedImage(want)) {
		t.Fatalf("budget correction must preserve every decoded JPEG color bit: PNG error=%v, reason=%q", err, reason)
	}
}

func TestIssue49ReusedPNGOnlyBudgetsHeldEncodedBuffers(t *testing.T) {
	data := otherClipboardPNG(t, 48, 32, true)
	for _, platform := range []string{"darwin", "windows", "linux"} {
		t.Run(platform, func(t *testing.T) {
			setIssue49BitmapPlatform(t, platform)
			budget := frozenIssue49BitmapBudget()
			// The source is also the output. Budget its original, immutable
			// transfer snapshot and native payload, with no decoded/DIB pixels.
			budget.maxBytes = 3 * int64(len(data))
			bitmap, reason := prepareClipboardBitmap(data, budget)
			if reason != "" || !bytes.Equal(bitmap, data) || &bitmap[0] != &data[0] {
				t.Fatalf("reused PNG charged unallocated pixel buffers: bytes=%d, reason=%q", len(bitmap), reason)
			}
			budget.maxBytes--
			if bitmap, reason := prepareClipboardBitmap(data, budget); len(bitmap) != 0 || reason != "memory" {
				t.Fatalf("encoded-buffer limit did not cause memory downgrade: bytes=%d, reason=%q", len(bitmap), reason)
			}
		})
	}
}

func TestIssue49BitmapDeadlineBoundaryAndConvertedImage(t *testing.T) {
	start := time.Unix(100, 0)
	data := otherClipboardPNG(t, 48, 32, true)
	for _, elapsed := range []time.Duration{clipboardBitmapMaxTime, clipboardBitmapMaxTime + time.Nanosecond} {
		budget := frozenIssue49BitmapBudget()
		reads := 0
		budget.now = func() time.Time {
			reads++
			if reads == 1 {
				return start
			}
			return start.Add(elapsed)
		}
		bitmap, reason := prepareClipboardBitmap(data, budget)
		if elapsed == clipboardBitmapMaxTime {
			if len(bitmap) == 0 || reason != "" {
				t.Fatalf("exactly 200ms must still fit: bytes=%d, reason=%q", len(bitmap), reason)
			}
		} else if len(bitmap) != 0 || reason != "time" {
			t.Fatalf("over 200ms must disclose time downgrade: bytes=%d, reason=%q", len(bitmap), reason)
		}
	}
	jpeg, err := encodeStill(gradientImage(128, 96, false), "JPEG", 80)
	if err != nil {
		t.Fatal(err)
	}
	budget := frozenIssue49BitmapBudget()
	reads := 0
	budget.now = func() time.Time {
		reads++
		if reads <= 3 {
			return start
		}
		return start.Add(clipboardBitmapMaxTime + time.Nanosecond)
	}
	if bitmap, reason := prepareClipboardBitmap(jpeg, budget); len(bitmap) != 0 || reason != "time" {
		t.Fatalf("converted image bypassed deadline: bytes=%d, reason=%q", len(bitmap), reason)
	}
}

func noisyIssue49FourKPNG(t testing.TB) []byte {
	t.Helper()
	img := image.NewNRGBA(image.Rect(0, 0, 3840, 2160))
	state := uint32(0x49a7b1)
	for i := 0; i < len(img.Pix); i += 4 {
		state = state*1664525 + 1013904223
		img.Pix[i], img.Pix[i+1], img.Pix[i+2], img.Pix[i+3] = byte(state>>24), byte(state>>16), byte(state>>8), 255
	}
	var out bytes.Buffer
	encoder := png.Encoder{CompressionLevel: png.BestSpeed}
	if err := encoder.Encode(&out, img); err != nil {
		t.Fatal(err)
	}
	if 3*int64(out.Len()) <= clipboardBitmapMaxBytes {
		t.Fatalf("4K fixture must actually exceed held-buffer budget: %d bytes", out.Len())
	}
	return out.Bytes()
}
