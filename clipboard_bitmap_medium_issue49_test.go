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

// mediumEntropyIssue49Image approximates a 2K desktop screenshot: text-like
// strokes, flat UI blocks and a noisy thumbnail region covering one tenth of
// the canvas. Unlike gradientImage, its 16-bit PNG exceeds the former Windows
// 12 B/px allowance, so a smooth fixture cannot hide the budget or time cliff.
func mediumEntropyIssue49Image(width, height int) *image.NRGBA {
	img := image.NewNRGBA(image.Rect(0, 0, width, height))
	for y := 0; y < height; y++ {
		for x := 0; x < width; x++ {
			img.SetNRGBA(x, y, color.NRGBA{245, 245, 247, 255})
		}
	}
	state := uint32(0x49c0ffee)
	next := func() uint32 { state = state*1664525 + 1013904223; return state }
	for _, block := range []struct{ x, y, w, h int }{
		{0, 0, width, 64}, {0, height - 96, width, 96},
		{width / 16, height / 8, width / 3, height / 3},
		{width / 2, height / 5, width / 4, height / 4},
	} {
		c := color.NRGBA{uint8(next() >> 24), uint8(next() >> 16), uint8(next() >> 8), 255}
		for y := block.y; y < block.y+block.h && y < height; y++ {
			for x := block.x; x < block.x+block.w && x < width; x++ {
				img.SetNRGBA(x, y, c)
			}
		}
	}
	// Lines of text: short dark strokes with word gaps, two pixels tall.
	for line := 0; line < height/28; line++ {
		y := 80 + line*28
		if y+4 >= height {
			break
		}
		x := 40
		for x < width-60 {
			word := 12 + int(next()%90)
			if x+word >= width-40 {
				break
			}
			for dy := 0; dy < 2; dy++ {
				for dx := 0; dx < word; dx++ {
					img.SetNRGBA(x+dx, y+dy, color.NRGBA{32, 33, 36, 255})
				}
			}
			x += word + 6 + int(next()%10)
		}
	}
	// A noisy thumbnail region: one fifth of the width by half the height.
	noiseWidth, noiseHeight := width/5, height/2
	for y := height - noiseHeight; y < height; y++ {
		for x := width - noiseWidth; x < width; x++ {
			v := next()
			img.SetNRGBA(x, y, color.NRGBA{uint8(v >> 24), uint8(v >> 16), uint8(v >> 8), 255})
		}
	}
	return img
}

// S3: the old 2K fixture was a smooth gradient whose PNG was only 247KB, so
// it never exercised the 2.44MiB Windows allowance or the 200ms deadline.
// This fixture is not smooth: its 16-bit output exceeds the old allowance.
func TestIssue49MediumEntropyScreenshotsFitBitmapBudget(t *testing.T) {
	for _, fixture := range []struct {
		name, format  string
		width, height int
	}{
		{"1440pJPEG", "JPEG", 2560, 1440},
		{"1440pWebP", "WEBP", 2560, 1440},
	} {
		t.Run(fixture.name, func(t *testing.T) {
			img := mediumEntropyIssue49Image(fixture.width, fixture.height)
			data, err := encodeStill(img, fixture.format, 80)
			if err != nil {
				t.Fatal(err)
			}
			if fixture.format == "JPEG" {
				// The B1 path encoded this JPEG decode as 16-bit RGB. That
				// output must exceed the old 12 B/px Windows allowance, which
				// is what the smooth 247KB fixture failed to do.
				decoded, err := imaging.Decode(bytes.NewReader(data), imaging.AutoOrientation(true))
				if err != nil {
					t.Fatal(err)
				}
				var sixteenBit bytes.Buffer
				if err := (&png.Encoder{CompressionLevel: png.BestSpeed}).Encode(&sixteenBit, decoded); err != nil {
					t.Fatal(err)
				}
				setIssue49BitmapPlatform(t, "windows")
				oldAllowance := clipboardBitmapNativeEncodedLimit(image.Config{
					ColorModel: color.NRGBA64Model, Width: fixture.width, Height: fixture.height,
				}, int64(len(data)), clipboardBitmapMaxBytes)
				if int64(sixteenBit.Len()) <= oldAllowance {
					t.Fatalf("fixture is too smooth: 16-bit PNG %d B would have fit the old Windows allowance %d B", sixteenBit.Len(), oldAllowance)
				}
			}
			setIssue49BitmapPlatform(t, "windows")
			newAllowance := clipboardBitmapNativeEncodedLimit(image.Config{
				ColorModel: color.NRGBAModel, Width: fixture.width, Height: fixture.height,
			}, int64(len(data)), clipboardBitmapMaxBytes)
			for _, platform := range []string{"darwin", "windows", "linux"} {
				t.Run(platform, func(t *testing.T) {
					setIssue49BitmapPlatform(t, platform)
					bitmap, reason := prepareClipboardBitmap(data, frozenIssue49BitmapBudget())
					if reason != "" || len(bitmap) == 0 {
						t.Fatalf("%dx%d %s lost its bitmap on %s: bytes=%d, reason=%q", fixture.width, fixture.height, fixture.format, platform, len(bitmap), reason)
					}
					config, err := png.DecodeConfig(bytes.NewReader(bitmap))
					if err != nil || config.Width != fixture.width || config.Height != fixture.height {
						t.Fatalf("PNG dimensions=%+v, error=%v", config, err)
					}
					if platform == "windows" && int64(len(bitmap)) >= newAllowance {
						t.Fatalf("8-bit PNG %d B does not fit the new Windows allowance %d B", len(bitmap), newAllowance)
					}
				})
			}
		})
	}
}

// S3: Retina JPEG/WebP remain a documented degradation. Only PNG reuse
// supports these canvases; the compressed file reference is unaffected.
func TestIssue49RetinaJPEGAndWebPStillDowngrade(t *testing.T) {
	for _, fixture := range []struct {
		name, format  string
		width, height int
	}{
		{"RetinaJPEG", "JPEG", 3024, 1964},
		{"RetinaWebP", "WEBP", 3456, 2234},
	} {
		t.Run(fixture.name, func(t *testing.T) {
			img := mediumEntropyIssue49Image(fixture.width, fixture.height)
			data, err := encodeStill(img, fixture.format, 80)
			if err != nil {
				t.Fatal(err)
			}
			for _, platform := range []string{"darwin", "windows", "linux"} {
				t.Run(platform, func(t *testing.T) {
					setIssue49BitmapPlatform(t, platform)
					bitmap, reason := prepareClipboardBitmap(data, frozenIssue49BitmapBudget())
					if len(bitmap) != 0 || reason != "memory" {
						t.Fatalf("%dx%d %s on %s: bytes=%d, reason=%q; Retina JPEG/WebP still fall back to file-only", fixture.width, fixture.height, fixture.format, platform, len(bitmap), reason)
					}
				})
			}
		})
	}
}

// S3/B1: real clocks, not a frozen one. The old path encoded this fixture as
// 16-bit RGB; the converted path must beat that same encode on the same
// machine and instrumentation. Without -race the production 200ms deadline is
// asserted as well; -race instruments every memory access (~20x here), so the
// cap is scaled while the measured work stays identical.
func TestIssue49MediumEntropyJPEGBeatsSixteenBitEncoding(t *testing.T) {
	img := mediumEntropyIssue49Image(2560, 1440)
	data, err := encodeStill(img, "JPEG", 80)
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
	var sixteenBit bytes.Buffer
	start := time.Now()
	if err := (&png.Encoder{CompressionLevel: png.BestSpeed}).Encode(&sixteenBit, decoded); err != nil {
		t.Fatal(err)
	}
	sixteenTime := time.Since(start)

	budget := issue49BitmapBudget()
	if clipboardBitmapTestRace {
		budget.maxTime = 30 * clipboardBitmapMaxTime
	}
	start = time.Now()
	bitmap, reason := prepareClipboardBitmap(data, budget)
	elapsed := time.Since(start)
	if reason != "" || len(bitmap) == 0 {
		t.Fatalf("medium-entropy 2K JPEG lost its bitmap: bytes=%d, reason=%q", len(bitmap), reason)
	}
	if elapsed >= sixteenTime {
		t.Fatalf("converted path %v did not beat the 16-bit encode %v", elapsed, sixteenTime)
	}
	if !clipboardBitmapTestRace && elapsed >= clipboardBitmapMaxTime {
		t.Fatalf("medium-entropy 2K JPEG took %v, at or over the production 200ms cap", elapsed)
	}
	t.Logf("2K medium-entropy JPEG: 16-bit encode %v / %d B; prepare %v / %d B (race=%v)",
		sixteenTime, sixteenBit.Len(), elapsed, len(bitmap), clipboardBitmapTestRace)
}

// BenchmarkIssue49MediumEntropyClipboardBitmap runs the realistic 2K fixture
// with the production deadline and with a frozen clock for the full encode.
func BenchmarkIssue49MediumEntropyClipboardBitmap(b *testing.B) {
	img := mediumEntropyIssue49Image(2560, 1440)
	data, err := encodeStill(img, "JPEG", 80)
	if err != nil {
		b.Fatal(err)
	}
	for _, memoryOnly := range []bool{false, true} {
		name := "deadline"
		if memoryOnly {
			name = "memoryOnly"
		}
		b.Run(name, func(b *testing.B) {
			budget := issue49BitmapBudget()
			if memoryOnly {
				budget = frozenIssue49BitmapBudget()
			}
			var timeOmissions, memoryOmissions, bitmapBytes int64
			b.ReportAllocs()
			b.ResetTimer()
			for b.Loop() {
				bitmap, reason := prepareClipboardBitmap(data, budget)
				bitmapBytes += int64(len(bitmap))
				switch reason {
				case "time":
					timeOmissions++
				case "memory":
					memoryOmissions++
				}
			}
			b.ReportMetric(float64(len(data)), "source_B")
			b.ReportMetric(float64(bitmapBytes)/float64(b.N), "PNG_B/op")
			b.ReportMetric(float64(timeOmissions)/float64(b.N), "time_omit/op")
			b.ReportMetric(float64(memoryOmissions)/float64(b.N), "memory_omit/op")
		})
	}
}
