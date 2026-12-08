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
	config.ColorModel = color.NRGBA64Model // PNG stores this as 16-bit RGB.
	if rgb16 := clipboardBitmapNativeEncodedLimit(config, int64(len("JPEG source")), clipboardBitmapMaxBytes); rgb16 <= 0 || rgb16 >= limits["windows"] {
		t.Fatalf("16-bit PNG must account for its larger Windows decode: RGB16=%d, RGB8=%d", rgb16, limits["windows"])
	}
}

// JPEG samples are eight-bit. The old cbTC16 path stored the 16-bit result of
// the YCbCr->RGB transform, which is more precision than the source carries;
// the eight-bit RGBA path stores exactly the source's eight-bit RGB values.
// Compare at that precision: a channel may differ by rounding only.
func TestIssue49JPEGClipboardKeepsEveryDecodedEightBitColor(t *testing.T) {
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
	if err != nil || reason != "" {
		t.Fatalf("JPEG lost its PNG bitmap: error=%v, reason=%q", err, reason)
	}
	if diff := issue49MaxPixelDiff8(got, normalizeDecodedImage(want)); diff > 1 {
		t.Fatalf("eight-bit conversion changed a channel by %d/255", diff)
	}
}

// B1: image/png has no YCbCr fast path, so it used to store this eight-bit
// JPEG decode as 16-bit RGB. The clipboard representation must stay eight-bit
// and keep the same pixels; the YCbCr->RGBA step is a colour-space conversion,
// not a resample or quantization.
func TestIssue49JPEGClipboardWritesEightBitPNGWithSamePixels(t *testing.T) {
	setIssue49BitmapPlatform(t, "darwin")
	data, err := encodeStill(gradientImage(320, 240, false), "JPEG", 90)
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := imaging.Decode(bytes.NewReader(data), imaging.AutoOrientation(true))
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := decoded.(*image.YCbCr); !ok {
		t.Fatalf("fixture no longer decodes to YCbCr: %T", decoded)
	}
	bitmap, reason := prepareClipboardBitmap(data, frozenIssue49BitmapBudget())
	if reason != "" || len(bitmap) < 26 {
		t.Fatalf("bitmap preparation failed: bytes=%d, reason=%q", len(bitmap), reason)
	}
	// IHDR starts at byte 16: width, height, then bit depth and colour type.
	if bitmap[24] != 8 || bitmap[25] != 2 {
		t.Fatalf("PNG IHDR bit depth=%d colour type=%d, want 8-bit truecolor", bitmap[24], bitmap[25])
	}
	if _, err := png.Decode(bytes.NewReader(bitmap)); err != nil {
		t.Fatalf("eight-bit PNG does not decode: %v", err)
	}
}

// issue49MaxPixelDiff8 returns the largest per-channel difference between two
// same-sized images, in 8-bit steps. A size mismatch is reported as huge.
func issue49MaxPixelDiff8(a, b image.Image) int {
	ba, bb := a.Bounds(), b.Bounds()
	if ba.Dx() != bb.Dx() || ba.Dy() != bb.Dy() {
		return 1 << 30
	}
	maxDiff := 0
	for y := 0; y < ba.Dy(); y++ {
		for x := 0; x < ba.Dx(); x++ {
			ar, ag, ab, _ := a.At(ba.Min.X+x, ba.Min.Y+y).RGBA()
			br, bg, bbl, _ := b.At(bb.Min.X+x, bb.Min.Y+y).RGBA()
			for _, d := range [3]int{int(ar>>8) - int(br>>8), int(ag>>8) - int(bg>>8), int(ab>>8) - int(bbl>>8)} {
				if d < 0 {
					d = -d
				}
				if d > maxDiff {
					maxDiff = d
				}
			}
		}
	}
	return maxDiff
}

// B1: encoding the same decoded YCbCr image directly is what the old path did
// (cbTC16 plus At().RGBA() per pixel). The production path must clearly beat
// it in both bytes and wall time. A generous cap measures both paths here;
// the medium-entropy test exercises the production 200ms deadline.
func TestIssue49JPEGBitmapAvoidsSixteenBitPNGEncoding(t *testing.T) {
	setIssue49BitmapPlatform(t, "darwin")
	data, err := encodeStill(gradientImage(2560, 1440, false), "JPEG", 80)
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := imaging.Decode(bytes.NewReader(data), imaging.AutoOrientation(true))
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := decoded.(*image.YCbCr); !ok {
		t.Fatalf("fixture no longer decodes to YCbCr: %T", decoded)
	}
	encoder := png.Encoder{CompressionLevel: png.BestSpeed}
	var sixteenBit bytes.Buffer
	start := time.Now()
	if err := encoder.Encode(&sixteenBit, decoded); err != nil {
		t.Fatal(err)
	}
	sixteenTime := time.Since(start)

	budget := issue49BitmapBudget()
	budget.maxTime = 10 * time.Second
	start = time.Now()
	bitmap, reason := prepareClipboardBitmap(data, budget)
	eightTime := time.Since(start)
	if reason != "" || len(bitmap) == 0 {
		t.Fatalf("converted JPEG lost its bitmap: bytes=%d, reason=%q", len(bitmap), reason)
	}
	if int64(len(bitmap))*4 >= int64(sixteenBit.Len())*3 {
		t.Fatalf("eight-bit PNG %d B is not clearly smaller than the 16-bit %d B", len(bitmap), sixteenBit.Len())
	}
	if eightTime >= sixteenTime {
		t.Fatalf("converted path %v did not beat the 16-bit encode %v", eightTime, sixteenTime)
	}
	t.Logf("2K JPEG: 16-bit encode %v / %d B; prepare %v / %d B", sixteenTime, sixteenBit.Len(), eightTime, len(bitmap))
}

func TestIssue49ReusedPNGOnlyBudgetsHeldEncodedBuffers(t *testing.T) {
	data := otherClipboardPNG(t, 48, 32, true)
	for _, platform := range []string{"darwin", "windows", "linux"} {
		t.Run(platform, func(t *testing.T) {
			setIssue49BitmapPlatform(t, platform)
			budget := frozenIssue49BitmapBudget()
			// The source is also the output. Budget its original, immutable
			// transfer snapshot and native payload. macOS/Linux decode nothing;
			// Windows also pays for the delayed CF_DIB decode of these pixels.
			budget.maxBytes = 3 * int64(len(data))
			if platform == "windows" {
				budget.maxBytes += int64(len(data)) + 2*40 + 48*32*8
			}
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
