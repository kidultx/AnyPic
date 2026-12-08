package main

import (
	"bytes"
	"encoding/binary"
	"image"
	"image/color"
	"image/png"
	"io"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/transfer"
)

// The review supplied no original file. clipboardFixture preserves its
// compressed WebP -> PNG browser-paste scenario, using only local pixels.
// Stub the native boundary rather than the file writer, so this exercises
// the actual offer a PNG-only browser/editor and a file receiver negotiate.
func TestIssue49CopyOffersFileAndPNGToImageOnlyReceivers(t *testing.T) {
	service, item, _ := clipboardFixture(t)
	var offers []issue49ClipboardOffer
	stubIssue49NativeClipboard(t, func(data transfer.Data, options mygo.ClipboardOptions) error {
		offers = append(offers, issue49ClipboardOffer{data: data, options: options})
		return nil
	})
	copy, err := service.CopyItemToClipboard(item.ID)
	if err != nil {
		t.Fatal(err)
	}
	if !copy.File || len(offers) != 1 || len(offers[0].data.Items()) != 1 {
		t.Fatalf("copy=%+v, offers=%d; want one item with alternative representations", copy, len(offers))
	}
	offer := offers[0]
	if format, ok := offer.data.Preferred(transfer.PNG); !ok || format != transfer.PNG {
		t.Fatalf("PNG-only receiver cannot paste offered formats %v", offer.data.Formats())
	}
	bitmap, err := offer.data.Read(transfer.PNG)
	if err != nil {
		t.Fatal(err)
	}
	img, err := png.Decode(bytes.NewReader(bitmap))
	if err != nil {
		t.Fatal(err)
	}
	file, err := os.Open(item.resultPath())
	if err != nil {
		t.Fatal(err)
	}
	want, err := decodeImage(file, true)
	_ = file.Close()
	if err != nil || imagePixelDigest(img) != imagePixelDigest(want) {
		t.Fatalf("PNG alternative changed the compressed result's oriented pixels: %v", err)
	}
	files, err := offer.data.Files()
	if err != nil || len(files) != 1 {
		t.Fatalf("file receiver got %v: %v", files, err)
	}
	assertClipboardFileBytes(t, files[0], item.resultPath())
	if offer.options.OnRelease == nil {
		t.Fatal("multi-format offer lost its ownership lease")
	}
	if copy.BitmapBytes != len(bitmap) || copy.BitmapOmitted != "" || copy.Bytes != copy.SourceBytes {
		t.Fatalf("copy must disclose both exact sizes: %+v, PNG=%d", copy, len(bitmap))
	}
}

func issue49BitmapBudget() clipboardBitmapBudget {
	return clipboardBitmapBudget{maxBytes: clipboardBitmapMaxBytes, maxTime: clipboardBitmapMaxTime, now: time.Now}
}

func TestIssue49MultiFormatCaptureReplacementStillPastesAsImage(t *testing.T) {
	service, item, raw := clipboardFixture(t)
	stub := stubClipboard(t)
	stub.read, stub.activeLease = raw, 17
	service.rememberClipboardImage(item.Path, raw, 17)
	// Execute the production multi-representation writer, stubbing only the
	// native desktop boundary. The raw-capture lease/digest checks remain real.
	clipboardWriteFile = writeClipboardFileWithLease
	var offer transfer.Data
	stubIssue49NativeClipboard(t, func(data transfer.Data, _ mygo.ClipboardOptions) error {
		offer = data
		return nil
	})
	out, err := service.CopyCaptureResult(item.ID)
	if err != nil || !out.Copied || out.Skipped || out.Clipboard == nil || out.Clipboard.BitmapBytes == 0 {
		t.Fatalf("automatic copy=%+v: %v", out, err)
	}
	if _, ok := offer.Preferred(transfer.PNG); !ok {
		t.Fatalf("automatic compression replaced a pasteable capture with %v", offer.Formats())
	}
}

func TestIssue49PlatformPolicyPreservesPNGOnlyLinuxPaste(t *testing.T) {
	for _, platform := range []string{"darwin", "windows", "linux"} {
		t.Run(platform, func(t *testing.T) {
			service, item, _ := clipboardFixture(t)
			var offers []transfer.Data
			stubIssue49NativeClipboard(t, func(data transfer.Data, _ mygo.ClipboardOptions) error {
				offers = append(offers, data)
				return nil
			})
			clipboardPlatform = platform
			copy, err := service.CopyItemToClipboard(item.ID)
			if err != nil || len(offers) != 1 {
				t.Fatalf("copy=%+v, offers=%d, error=%v", copy, len(offers), err)
			}
			if _, ok := offers[0].Preferred(transfer.PNG); !ok {
				t.Fatal("image receiver lost PNG")
			}
			_, hasFiles := offers[0].Preferred(transfer.FileList, transfer.URIList)
			if platform == "linux" {
				if hasFiles || copy.File || copy.Format != "PNG" || len(service.clipboardCopies) != 0 {
					t.Fatalf("Linux must retain bitmap-only browser behavior: copy=%+v, formats=%v", copy, offers[0].Formats())
				}
			} else if !hasFiles || !copy.File || copy.BitmapBytes == 0 {
				t.Fatalf("dual platform lost a representation: copy=%+v, formats=%v", copy, offers[0].Formats())
			}
		})
	}
}

func TestIssue49NoisyFourKPNGExceedsBufferBudgetButKeepsFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "4k.png")
	// A real 4K PNG with incompressible pixels exceeds 50MiB in its three
	// held encoded buffers. Compact PNGs no longer pay unallocated DIB costs.
	if err := os.WriteFile(path, noisyIssue49FourKPNG(t), 0o600); err != nil {
		t.Fatal(err)
	}
	for _, platform := range []string{"darwin", "windows", "linux"} {
		t.Run(platform, func(t *testing.T) {
			service, item, _ := clipboardFixture(t)
			stub := stubClipboard(t)
			stub.fileErr = nil
			clipboardPlatform = platform
			service.resetOutcome(item)
			item.Path, item.Name, item.Format = path, "4k.png", "PNG"
			item.Outcome = newPassedThroughOutcome(path, item.Name, "PNG", service.settings, ReasonNotSmaller, OutcomeSnapshot{})
			copy, err := service.CopyItemToClipboard(item.ID)
			if err != nil || !copy.File || copy.BitmapBytes != 0 || copy.BitmapOmitted != "memory" || len(stub.files) != 1 {
				t.Fatalf("4K copy=%+v, err=%v", copy, err)
			}
			assertClipboardFileBytes(t, stub.files[0], path)
			stub.fileErr = errClipboardBitmapMemory // No file transport either.
			if _, err := service.CopyItemToClipboard(item.ID); err == nil {
				t.Fatal("no available representation was reported as a successful copy")
			}
			if len(stub.writes) != 0 {
				t.Fatal("budget downgrade must not run an unbounded PNG-only retry")
			}
		})
	}
}

func TestIssue49TranscodeBudgetIncludes16BitAndWideWorkBuffers(t *testing.T) {
	setIssue49BitmapPlatform(t, "darwin")
	config := image.Config{Width: 2400, Height: 2000, ColorModel: color.NRGBAModel}
	if clipboardBitmapEncodedLimit(config, nil, false, clipboardBitmapMaxBytes) <= 0 {
		t.Fatal("ordinary 8-bit decode should fit")
	}
	config.ColorModel = color.NRGBA64Model
	if clipboardBitmapEncodedLimit(config, nil, false, clipboardBitmapMaxBytes) != 0 {
		t.Fatal("16-bit decode bypassed its larger pixel budget")
	}
	// The literal width reproduces the six PNG filter-row buffers without
	// allocating the pixels; a size check must still precede full decoding.
	config = image.Config{Width: 3_000_000, Height: 1, ColorModel: color.NRGBAModel}
	if clipboardBitmapEncodedLimit(config, nil, false, clipboardBitmapMaxBytes) != 0 {
		t.Fatal("extreme-width transcode bypassed filter-row budget")
	}
	config.Width, config.Height = int(^uint(0)>>1), 2
	if clipboardBitmapEncodedLimit(config, nil, false, clipboardBitmapMaxBytes) != 0 {
		t.Fatal("corrupt dimensions overflowed the transcode budget")
	}
	config = image.Config{Width: 1500, Height: 1500, ColorModel: color.NRGBAModel}
	plain := make([]byte, 29)
	interlaced := append([]byte(nil), plain...)
	interlaced[28] = 1
	if clipboardBitmapEncodedLimit(config, interlaced, true, clipboardBitmapMaxBytes) !=
		clipboardBitmapEncodedLimit(config, plain, true, clipboardBitmapMaxBytes) {
		t.Fatal("PNG reuse charged Adam7 buffers that are never allocated")
	}
}

// issue49HeaderOnlyPNG writes a CRC-valid IHDR without IDAT. DecodeConfig
// succeeds, so the budget check is reached; a full decode must never happen
// for a PNG that is rejected on its dimensions alone.
func issue49HeaderOnlyPNG(width, height int, bitDepth, colorType byte) []byte {
	var ihdr [13]byte
	binary.BigEndian.PutUint32(ihdr[0:4], uint32(width))
	binary.BigEndian.PutUint32(ihdr[4:8], uint32(height))
	ihdr[8], ihdr[9] = bitDepth, colorType
	var out bytes.Buffer
	out.Write(pngSignature)
	writePNGChunk(&out, "IHDR", ihdr[:])
	return out.Bytes()
}

// issue49SixteenBitPNG rebuilds the literal 1900x1800 fixture from the removed
// regression test. Noise in one channel's low byte makes the file large enough
// to exceed the Windows 12 B/px DIB allowance while staying under the
// macOS/Linux three-buffer limit, so the platform difference is observable.
func issue49SixteenBitPNG(t *testing.T) []byte {
	t.Helper()
	img := image.NewNRGBA64(image.Rect(0, 0, 1900, 1800))
	state := uint32(0x49b17e)
	for y := 0; y < 1800; y++ {
		for x := 0; x < 1900; x++ {
			state = state*1664525 + 1013904223
			img.SetNRGBA64(x, y, color.NRGBA64{
				R: uint16(40+x*200/1899)<<8 | uint16(state>>24),
				G: uint16(30+y*180/1799) << 8,
				B: uint16(90+(x+y)*100/3698) << 8,
				A: 0xffff,
			})
		}
	}
	var out bytes.Buffer
	if err := (&png.Encoder{CompressionLevel: png.BestSpeed}).Encode(&out, img); err != nil {
		t.Fatal(err)
	}
	return out.Bytes()
}

// S1: on Windows MyGo publishes a reused PNG through a delayed CF_DIB
// provider, so the receiver's paste decodes it in AnyPic's process. Encoded
// bytes alone must not admit a tiny PNG that describes a gigapixel canvas.
func TestIssue49WindowsReusedPNGChecksDIBCanvas(t *testing.T) {
	huge := issue49HeaderOnlyPNG(12000, 12000, 8, 6) // 8-bit RGBA
	config, err := png.DecodeConfig(bytes.NewReader(huge))
	if err != nil || config.Width != 12000 || config.Height != 12000 {
		t.Fatalf("fixture must reach the budget check: %+v, %v", config, err)
	}
	if int64(len(huge)) > clipboardBitmapMaxBytes/3 {
		t.Fatalf("fixture must be small in encoded bytes: %d", len(huge))
	}
	for _, platform := range []string{"darwin", "linux"} {
		setIssue49BitmapPlatform(t, platform)
		bitmap, reason := prepareClipboardBitmap(huge, frozenIssue49BitmapBudget())
		if reason != "" || !bytes.Equal(bitmap, huge) {
			t.Fatalf("%s publishes PNG bytes without decoding and must reuse them: bytes=%d, reason=%q", platform, len(bitmap), reason)
		}
	}
	setIssue49BitmapPlatform(t, "windows")
	if bitmap, reason := prepareClipboardBitmap(huge, frozenIssue49BitmapBudget()); len(bitmap) != 0 || reason != "memory" {
		t.Fatalf("12000x12000 PNG bypassed the Windows DIB budget: bytes=%d, reason=%q", len(bitmap), reason)
	}

	// Extreme width alone is not the risk: 3,000,000x1 is 3MP, i.e. 24MB of
	// Windows decode+DIB work, and reuse allocates no filter rows. It must not
	// be falsely rejected the way the old encode-oriented budget did.
	wide := issue49HeaderOnlyPNG(3_000_000, 1, 8, 6)
	if bitmap, reason := prepareClipboardBitmap(wide, frozenIssue49BitmapBudget()); reason != "" || !bytes.Equal(bitmap, wide) {
		t.Fatalf("3,000,000x1 reused PNG should fit the DIB budget: bytes=%d, reason=%q", len(bitmap), reason)
	}

	// A compact 4K PNG is cheap in bytes but costs 63MiB of Windows decode+DIB
	// work, so only Windows must downgrade it; macOS/Linux never decode it.
	compact4K := otherClipboardPNG(t, 3840, 2160, false)
	for _, platform := range []string{"darwin", "linux"} {
		setIssue49BitmapPlatform(t, platform)
		if bitmap, reason := prepareClipboardBitmap(compact4K, frozenIssue49BitmapBudget()); reason != "" || !bytes.Equal(bitmap, compact4K) {
			t.Fatalf("%s must keep reusing a compact 4K PNG: bytes=%d, reason=%q", platform, len(bitmap), reason)
		}
	}
	setIssue49BitmapPlatform(t, "windows")
	if bitmap, reason := prepareClipboardBitmap(compact4K, frozenIssue49BitmapBudget()); len(bitmap) != 0 || reason != "memory" {
		t.Fatalf("compact 4K PNG bypassed the Windows DIB budget: bytes=%d, reason=%q", len(bitmap), reason)
	}
}

// S1: the removed 16-bit regression used 1900x1800. Windows charges 12 B/px
// for a 16-bit PNG's later decode+DIB; macOS/Linux publish the bytes directly
// and charge only the three held encoded buffers.
func TestIssue49WindowsReused16BitPNGChargesDIBCanvas(t *testing.T) {
	data := issue49SixteenBitPNG(t)
	config, err := png.DecodeConfig(bytes.NewReader(data))
	if err != nil || config.Width != 1900 || config.Height != 1800 {
		t.Fatalf("fixture config: %+v, %v", config, err)
	}
	setIssue49BitmapPlatform(t, "darwin")
	darwinLimit := clipboardBitmapEncodedLimit(config, data, true, clipboardBitmapMaxBytes)
	if int64(len(data)) >= darwinLimit {
		t.Fatalf("fixture must fit macOS/Linux reuse: %d >= %d", len(data), darwinLimit)
	}
	if bitmap, reason := prepareClipboardBitmap(data, frozenIssue49BitmapBudget()); reason != "" || !bytes.Equal(bitmap, data) {
		t.Fatalf("macOS/Linux must reuse the 16-bit PNG: bytes=%d, reason=%q", len(bitmap), reason)
	}
	setIssue49BitmapPlatform(t, "windows")
	windowsLimit := clipboardBitmapNativeEncodedLimit(config, int64(len(data)), clipboardBitmapMaxBytes)
	if windowsLimit <= 0 || int64(len(data)) <= windowsLimit {
		t.Fatalf("fixture must exceed the Windows DIB allowance: %d <= %d", len(data), windowsLimit)
	}
	if bitmap, reason := prepareClipboardBitmap(data, frozenIssue49BitmapBudget()); len(bitmap) != 0 || reason != "memory" {
		t.Fatalf("16-bit PNG bypassed the Windows DIB budget: bytes=%d, reason=%q", len(bitmap), reason)
	}
}

func TestIssue49PNGBitmapReusesExactBytesAndBudgetStopsEncoding(t *testing.T) {
	raw := otherClipboardPNG(t, 48, 32, true)
	bitmap, reason := prepareClipboardBitmap(raw, issue49BitmapBudget())
	if reason != "" || !bytes.Equal(bitmap, raw) || &bitmap[0] != &raw[0] {
		t.Fatalf("existing PNG was re-encoded or copied: reason=%q", reason)
	}
	start := time.Unix(100, 0)
	clock := start
	budget := issue49BitmapBudget()
	budget.now = func() time.Time { return clock }
	writer := clipboardBitmapWriter{budget: budget, start: start, maxEncoded: 8}
	if _, err := writer.Write([]byte("12345678")); err != nil {
		t.Fatal(err)
	}
	if _, err := writer.Write([]byte("9")); err != errClipboardBitmapMemory || writer.Len() != 8 {
		t.Fatalf("PNG byte cap: err=%v, bytes=%d", err, writer.Len())
	}
	clock = start.Add(clipboardBitmapMaxTime + time.Nanosecond)
	if _, err := writer.Write(nil); err != errClipboardBitmapTime || writer.Len() != 8 {
		t.Fatalf("PNG time cap: err=%v, bytes=%d", err, writer.Len())
	}
	reads := 0
	budget.now = func() time.Time {
		reads++
		if reads == 1 {
			return start
		}
		return clock
	}
	if bitmap, reason := prepareClipboardBitmap(raw, budget); bitmap != nil || reason != "time" {
		t.Fatalf("deadline did not cause disclosed file-only downgrade: bitmap=%d reason=%q", len(bitmap), reason)
	}
}

func TestIssue49JPEGTIFFAlsoOffersAPNGRepresentation(t *testing.T) {
	path := filepath.Join(t.TempDir(), "jpeg-strips.tiff")
	writeJPEGTIFF(t, path, gradientImage(120, 90, false), 30)
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	bitmap, reason := prepareClipboardBitmap(data, issue49BitmapBudget())
	if reason != "" {
		t.Fatalf("supported TIFF lost its PNG alternative: %s", reason)
	}
	got, err := png.Decode(bytes.NewReader(bitmap))
	if err != nil {
		t.Fatal(err)
	}
	want, err := decodeJPEGTIFF(bytes.NewReader(data))
	if err != nil || imagePixelDigest(got) != imagePixelDigest(normalizeDecodedImage(want)) {
		t.Fatalf("TIFF PNG alternative changed source pixels: %v", err)
	}
}

func BenchmarkIssue49ClipboardBitmap(b *testing.B) {
	for _, size := range []struct {
		name, format  string
		width, height int
		memoryOnly    bool
	}{
		{"1080pJPEG", "JPEG", 1920, 1080, false},
		{"1440pJPEG", "JPEG", 2560, 1440, false},
		{"1440pJPEGMemoryOnly", "JPEG", 2560, 1440, true},
		{"RetinaPNG", "PNG", 3024, 1964, false},
		{"4KPNG", "PNG", 3840, 2160, false},
		{"4KNoisyPNG", "noise", 3840, 2160, false},
	} {
		b.Run(size.name, func(b *testing.B) {
			var data []byte
			if size.format == "noise" {
				data = noisyIssue49FourKPNG(b)
			} else if size.format == "PNG" {
				var buffer bytes.Buffer
				encoder := png.Encoder{CompressionLevel: png.BestSpeed}
				if err := encoder.Encode(&buffer, gradientImage(size.width, size.height, false)); err != nil {
					b.Fatal(err)
				}
				data = buffer.Bytes()
			} else {
				var err error
				data, err = encodeStill(gradientImage(size.width, size.height, false), "JPEG", 80)
				if err != nil {
					b.Fatal(err)
				}
			}
			budget := issue49BitmapBudget()
			if size.memoryOnly {
				budget = frozenIssue49BitmapBudget()
			}
			var timeOmissions, memoryOmissions, unavailable, bitmapBytes int64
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
				case "unavailable":
					unavailable++
				}
			}
			b.ReportMetric(float64(len(data)), "source_B")
			b.ReportMetric(float64(bitmapBytes)/float64(b.N), "PNG_B/op")
			b.ReportMetric(float64(timeOmissions)/float64(b.N), "time_omit/op")
			b.ReportMetric(float64(memoryOmissions)/float64(b.N), "memory_omit/op")
			b.ReportMetric(float64(unavailable)/float64(b.N), "unavailable/op")
		})
	}
}

func BenchmarkIssue49PNGEncode4K(b *testing.B) {
	img := gradientImage(3840, 2160, false)
	encoder := png.Encoder{CompressionLevel: png.BestSpeed}
	b.ReportAllocs()
	b.ResetTimer()
	for b.Loop() {
		if err := encoder.Encode(io.Discard, img); err != nil {
			b.Fatal(err)
		}
	}
}
