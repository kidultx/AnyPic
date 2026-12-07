package main

import (
	"bytes"
	"encoding/binary"
	"hash/crc32"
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

func TestIssue49FourKPNGExceedsNativeBitmapBudgetButKeepsFile(t *testing.T) {
	path := filepath.Join(t.TempDir(), "4k.png")
	writePNG(t, path, image.NewNRGBA(image.Rect(0, 0, 3840, 2160)))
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

func TestIssue49BitmapBudgetIncludes16BitAndWidePNGWorkBuffers(t *testing.T) {
	path := filepath.Join(t.TempDir(), "16bit.png")
	writePNG(t, path, image.NewNRGBA64(image.Rect(0, 0, 1900, 1800)))
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if bitmap, reason := prepareClipboardBitmap(data, issue49BitmapBudget()); bitmap != nil || reason != "memory" {
		t.Fatalf("16-bit PNG allocated over-budget native pixels: bitmap=%d, reason=%q", len(bitmap), reason)
	}
	// The literal wide dimensions reproduce the row-buffer risk without
	// allocating a 3-million-pixel image. A CRC-valid IHDR passes DecodeConfig;
	// lack of IDAT must never matter because the memory check comes first.
	wide := append([]byte(nil), pngSignature...)
	var header [13]byte
	binary.BigEndian.PutUint32(header[0:4], 3_000_000)
	binary.BigEndian.PutUint32(header[4:8], 1)
	header[8], header[9] = 8, 6 // 8-bit RGBA
	wide = append(wide, 0, 0, 0, 13)
	chunk := append([]byte("IHDR"), header[:]...)
	wide = append(wide, chunk...)
	var checksum [4]byte
	binary.BigEndian.PutUint32(checksum[:], crc32.ChecksumIEEE(chunk))
	wide = append(wide, checksum[:]...)
	if _, _, err := image.DecodeConfig(bytes.NewReader(wide)); err != nil {
		t.Fatalf("wide fixture must reach the budget check: %v", err)
	}
	if bitmap, reason := prepareClipboardBitmap(wide, issue49BitmapBudget()); bitmap != nil || reason != "memory" {
		t.Fatalf("extreme-width PNG bypassed row budget: bitmap=%d, reason=%q", len(bitmap), reason)
	}
	config := image.Config{Width: 1500, Height: 1500, ColorModel: color.NRGBAModel}
	plain := make([]byte, 29)
	interlaced := append([]byte(nil), plain...)
	interlaced[28] = 1
	if clipboardBitmapEncodedLimit(config, interlaced, true, clipboardBitmapMaxBytes) >=
		clipboardBitmapEncodedLimit(config, plain, true, clipboardBitmapMaxBytes) {
		t.Fatal("Adam7 pass buffer did not reduce the available PNG byte budget")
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
		name          string
		width, height int
	}{
		{"1080pJPEG", 1920, 1080}, {"4KPNG", 3840, 2160},
	} {
		b.Run(size.name, func(b *testing.B) {
			var data []byte
			if size.name == "4KPNG" {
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
			b.ReportAllocs()
			b.ResetTimer()
			for b.Loop() {
				_, _ = prepareClipboardBitmap(data, issue49BitmapBudget())
			}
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
