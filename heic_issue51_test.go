package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"image"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/gen2brain/h265/heic"
)

// The reporter supplied no image. These fixtures contain actual HEVC image
// data from gen2brain/heic v0.7.2, retaining the HEIC container and bitstream;
// corrupt.heic is the same file truncated inside its metadata header.
func issue51Fixture(name string) string {
	return filepath.Join("testdata", "issue-51", name)
}

func TestIssue51HEICDecodes(t *testing.T) {
	f, err := os.Open(issue51Fixture("still.heic"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	img, err := decodeImage(f, true)
	if err != nil {
		t.Fatalf("HEIC decode: %v", err)
	}
	if got := img.Bounds(); got.Dx() != 512 || got.Dy() != 512 {
		t.Fatalf("HEIC bounds = %v, want 512x512", got)
	}
}

func TestIssue51HEICAndHEIFFolderInputs(t *testing.T) {
	dir := t.TempDir()
	data, err := os.ReadFile(issue51Fixture("still.heic"))
	if err != nil {
		t.Fatal(err)
	}
	for _, name := range []string{"photo.HEIC", "photo.heif"} {
		if err := os.WriteFile(filepath.Join(dir, name), data, 0o600); err != nil {
			t.Fatal(err)
		}
	}
	paths, skipped, overflow := collectImages([]string{dir})
	if len(paths) != 2 || len(skipped) != 0 || overflow != 0 {
		t.Fatalf("HEIC/HEIF collection = %v, skipped=%+v, overflow=%d", paths, skipped, overflow)
	}
}

func TestIssue51HEICCompressesToJPEG(t *testing.T) {
	service := newTestService(t)
	outcome := service.compressOne(context.Background(), 1, issue51Fixture("still.heic"), "HEIC", "photo.heic", false, Settings{
		Format: "auto", Quality: 82, Suffix: "-anypic",
	})
	if !outcome.Successful() {
		t.Fatalf("HEIC compression: %v", outcome.Err())
	}
	got := outcome.Snapshot()
	if got.Kind != OutcomeEncoded || got.OutputFormat != "JPEG" || got.OutputName != "photo-anypic.jpg" {
		t.Fatalf("HEIC outcome = %+v", got)
	}
}

func TestIssue51CorruptHEICStaysRetryable(t *testing.T) {
	service := newTestService(t)
	path := filepath.Join(t.TempDir(), "broken.heic")
	corrupt, err := os.ReadFile(issue51Fixture("corrupt.heic"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, corrupt, 0o600); err != nil {
		t.Fatal(err)
	}
	result, err := service.AddPaths([]string{path})
	if err != nil {
		t.Fatal(err)
	}
	if result.Added != 1 || len(result.Skipped) != 0 {
		t.Fatalf("corrupt HEIC was skipped: added=%d skipped=%+v", result.Added, result.Skipped)
	}
	if err := service.Compress(defaultSettings()); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "failed HEIC pass", func() bool { return !service.State().Batch.Running })
	item := service.State().Items[0]
	if item.Status != statusError || item.Outcome == nil || item.Outcome.Reason != ReasonDecodeCorrupt || !strings.Contains(item.Outcome.ErrorDetail, "HEIC") {
		t.Fatalf("corrupt HEIC must report its decoder and retain an error row: %+v", item)
	}
	valid, err := os.ReadFile(issue51Fixture("portrait-orientation-6.heic"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, valid, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := service.CompressFailed(defaultSettings()); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "HEIC retry", func() bool { return !service.State().Batch.Running })
	retried := service.State().Items[0]
	if retried.ID != item.ID || !retried.completed() || retried.Outcome.Kind != OutcomeEncoded || retried.Outcome.OutputFormat != "JPEG" {
		t.Fatalf("retry must recover the same row: %+v", retried)
	}
}

// All variants retain the same real photographic HEVC bitstream. Only the
// big-endian TIFF Orientation at this independently recorded fixture offset
// changes; the container's irot is zero. This makes EXIF-only rotations and
// flips observable instead of trusting the decoder's container transforms.
func issue51OrientationFile(t *testing.T, orientation uint16) string {
	t.Helper()
	data, err := os.ReadFile(issue51Fixture("orientation-1.heic"))
	if err != nil {
		t.Fatal(err)
	}
	const field = 1160
	if binary.BigEndian.Uint16(data[field:field+2]) != 1 {
		t.Fatal("the recorded fixture Orientation offset changed")
	}
	binary.BigEndian.PutUint16(data[field:field+2], orientation)
	path := filepath.Join(t.TempDir(), "orientation.heic")
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func issue51Decode(t *testing.T, path string) image.Image {
	t.Helper()
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	img, err := decodeImage(f, true)
	if err != nil {
		t.Fatalf("decode %s: %v", path, err)
	}
	return img
}

func TestIssue51EXIFAllEightOrientations(t *testing.T) {
	base := issue51Decode(t, issue51Fixture("orientation-1.heic"))
	w, h := base.Bounds().Dx(), base.Bounds().Dy()
	if w != 320 || h != 240 {
		t.Fatalf("baseline = %dx%d, want 320x240", w, h)
	}
	// Independent coordinate oracle, rather than calling imaging's transform
	// functions in the expected value. Every pixel, including alpha, is checked.
	cases := []struct {
		orientation   uint16
		width, height int
		source        func(int, int) (int, int)
	}{
		{1, w, h, func(x, y int) (int, int) { return x, y }},
		{2, w, h, func(x, y int) (int, int) { return w - 1 - x, y }},
		{3, w, h, func(x, y int) (int, int) { return w - 1 - x, h - 1 - y }},
		{4, w, h, func(x, y int) (int, int) { return x, h - 1 - y }},
		{5, h, w, func(x, y int) (int, int) { return y, x }},
		{6, h, w, func(x, y int) (int, int) { return y, h - 1 - x }},
		{7, h, w, func(x, y int) (int, int) { return w - 1 - y, h - 1 - x }},
		{8, h, w, func(x, y int) (int, int) { return w - 1 - y, x }},
	}
	for _, tc := range cases {
		t.Run(string(rune('0'+tc.orientation)), func(t *testing.T) {
			got := issue51Decode(t, issue51OrientationFile(t, tc.orientation))
			if b := got.Bounds(); b.Dx() != tc.width || b.Dy() != tc.height {
				t.Fatalf("Orientation %d = %v, want %dx%d", tc.orientation, b, tc.width, tc.height)
			}
			for y := 0; y < tc.height; y++ {
				for x := 0; x < tc.width; x++ {
					sx, sy := tc.source(x, y)
					gr, gg, gb, ga := got.At(x, y).RGBA()
					wr, wg, wb, wa := base.At(sx, sy).RGBA()
					if gr != wr || gg != wg || gb != wb || ga != wa {
						t.Fatalf("Orientation %d pixel (%d,%d) differs from source (%d,%d)", tc.orientation, x, y, sx, sy)
					}
				}
			}
		})
	}
}

func TestIssue51ContainerAndEXIFRotateOnlyOnce(t *testing.T) {
	exifOnly := issue51Decode(t, issue51OrientationFile(t, 6))
	containerAndEXIF := issue51Decode(t, issue51Fixture("portrait-orientation-6.heic"))
	if !imagesPixelEqual(exifOnly, containerAndEXIF) {
		t.Fatal("irot plus Orientation=6 must match a single EXIF rotation")
	}
}

func TestIssue51HEICMetadataAndGPS(t *testing.T) {
	path := issue51Fixture("gps-icc.heic")
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	exif, err := heic.DecodeExif(bytes.NewReader(data))
	if err != nil || exif.GPSLatitude == 0 || exif.GPSLongitude == 0 {
		t.Fatalf("the real source must have GPS: %+v, %v", exif, err)
	}
	service := newTestService(t)
	outcome := service.compressOne(context.Background(), 1, path, "HEIC", "gps.heic", false, Settings{
		Format: "auto", Quality: 82, MaxDimension: 320, Suffix: "-anypic",
	})
	if !outcome.Successful() {
		t.Fatal(outcome.Err())
	}
	report := outcome.Snapshot().Metadata
	if report == nil || !report.ICCKept || !report.EXIFKept || !report.GPSRemoved {
		t.Fatalf("HEIC metadata = %+v, want ICC/EXIF kept and GPS removed", report)
	}
	out, err := os.ReadFile(outcome.Path())
	if err != nil {
		t.Fatal(err)
	}
	outEXIF, outICC := issue51JPEGMetadata(t, out)
	if !bytes.Equal(outICC, issue51FixtureICC(t, data)) {
		t.Fatal("the real HEIC ICC profile changed when wrapped as JPEG APP2")
	}
	if !bytes.Contains(outEXIF, []byte("iPhone 11 Pro Max\x00")) || !bytes.Contains(outEXIF, []byte("2021:04:11 15:47:53\x00")) {
		t.Fatal("camera model and capture time must survive GPS sanitization")
	}
	sourceTIFF := bytes.Index(data, []byte("MM\x00*\x00\x00\x00\x08"))
	if sourceTIFF < 0 {
		t.Fatal("fixture TIFF header changed")
	}
	sourceEXIF := data[sourceTIFF:]
	for _, tag := range []uint16{0x0002, 0x0004} {
		gps := issue51TIFFValue(t, sourceEXIF, 8, 0x8825)
		gpsIFD := int(binary.BigEndian.Uint32(gps))
		coordinates := issue51TIFFValue(t, sourceEXIF, gpsIFD, tag)
		if len(coordinates) != 24 || bytes.Contains(outEXIF, coordinates) {
			t.Fatalf("GPS coordinate tag %#x survived in the JPEG", tag)
		}
	}
	gps := issue51TIFFValue(t, outEXIF, 8, 0x8825)
	gpsIFD := int(binary.BigEndian.Uint32(gps))
	if binary.BigEndian.Uint16(outEXIF[gpsIFD:gpsIFD+2]) != 0 {
		t.Fatal("output GPS directory is not empty")
	}
}

func TestIssue51HEICSequenceCannotLoseFrames(t *testing.T) {
	service := newTestService(t)
	outcome := service.compressOne(context.Background(), 1, issue51Fixture("sequence.heic"), "HEIC", "sequence.heic", false, defaultSettings())
	if outcome.Successful() || outcome.Reason() != ReasonDecodeCorrupt || !strings.Contains(outcome.Snapshot().ErrorDetail, "sequence") {
		t.Fatalf("HEIC sequence must fail explicitly instead of delivering frame one: %+v", outcome.Snapshot())
	}
}

func TestIssue51ProtectedHEICFailsExplicitly(t *testing.T) {
	data, err := os.ReadFile(issue51Fixture("portrait-orientation-6.heic"))
	if err != nil {
		t.Fatal(err)
	}
	// No encrypted original was supplied. Keep a real HEVC bitstream but set
	// the primary infe item's protection index: a decoder that ignores this
	// declaration would incorrectly accept the protected variant.
	field := bytes.Index(data, []byte("infe")) + 10
	if field < 10 || binary.BigEndian.Uint16(data[field:field+2]) != 0 {
		t.Fatal("recorded primary infe protection field changed")
	}
	binary.BigEndian.PutUint16(data[field:field+2], 1)
	path := filepath.Join(t.TempDir(), "protected.heic")
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	service := newTestService(t)
	outcome := service.compressOne(context.Background(), 1, path, "HEIC", "protected.heic", false, defaultSettings())
	if outcome.Successful() || outcome.Reason() != ReasonDecodeCorrupt || !strings.Contains(outcome.Snapshot().ErrorDetail, "protected") {
		t.Fatalf("protected HEIC must fail with a specific decoder detail: %+v", outcome.Snapshot())
	}
}
