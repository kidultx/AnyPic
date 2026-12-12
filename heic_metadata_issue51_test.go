package main

import (
	"bytes"
	"compress/zlib"
	"context"
	"encoding/binary"
	"io"
	"os"
	"path/filepath"
	"testing"
)

func issue51FixtureICC(t *testing.T, data []byte) []byte {
	t.Helper()
	// The recorded Apple fixtures each contain a single prof colr property.
	// Read the ICC header's size independently of the production box scanner.
	pos := bytes.Index(data, []byte("prof\x00\x00")) + 4
	if pos < 4 || pos+4 > len(data) {
		t.Fatal("fixture has no recorded ICC profile")
	}
	size := int(binary.BigEndian.Uint32(data[pos : pos+4]))
	if size < 128 || pos+size > len(data) {
		t.Fatal("fixture ICC header changed")
	}
	return data[pos : pos+size]
}

func issue51JPEGMetadata(t *testing.T, data []byte) (exif, icc []byte) {
	t.Helper()
	sequence, total := byte(1), byte(0)
	for _, segment := range readJPEGSegments(t, data) {
		if segment.marker == 0xe1 && bytes.HasPrefix(segment.payload, []byte("Exif\x00\x00")) {
			exif = segment.payload[6:]
		}
		if segment.marker == 0xe2 && bytes.HasPrefix(segment.payload, []byte("ICC_PROFILE\x00")) {
			if len(segment.payload) < 14 || segment.payload[12] != sequence || total != 0 && total != segment.payload[13] {
				t.Fatal("invalid JPEG ICC segment order/count")
			}
			total = segment.payload[13]
			sequence++
			icc = append(icc, segment.payload[14:]...)
		}
	}
	if total != 0 && int(sequence)-1 != int(total) {
		t.Fatal("incomplete JPEG ICC profile")
	}
	return exif, icc
}

// Fixture and output TIFF checks use their own tag reader. The expected
// metadata does not go through readHEICMetadata or sanitizeEXIF.
func issue51TIFFValue(t *testing.T, data []byte, ifd int, tag uint16) []byte {
	t.Helper()
	var order binary.ByteOrder = binary.BigEndian
	if len(data) >= 2 && string(data[:2]) == "II" {
		order = binary.LittleEndian
	}
	if ifd < 8 || ifd+2 > len(data) {
		t.Fatal("invalid TIFF IFD")
	}
	count := int(order.Uint16(data[ifd : ifd+2]))
	for i := 0; i < count; i++ {
		pos := ifd + 2 + 12*i
		if pos+12 > len(data) {
			t.Fatal("truncated TIFF entry")
		}
		if order.Uint16(data[pos:pos+2]) != tag {
			continue
		}
		typ := order.Uint16(data[pos+2 : pos+4])
		width := map[uint16]int{1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 7: 1}[typ]
		size := width * int(order.Uint32(data[pos+4:pos+8]))
		start := pos + 8
		if size > 4 {
			start = int(order.Uint32(data[start : start+4]))
		}
		if width == 0 || start < 0 || size < 1 || start+size > len(data) {
			t.Fatal("invalid TIFF value")
		}
		return data[start : start+size]
	}
	t.Fatalf("missing TIFF tag %#x", tag)
	return nil
}

func TestIssue51EXIFOrientationResetInJPEG(t *testing.T) {
	for orientation := uint16(1); orientation <= 8; orientation++ {
		t.Run(string(rune('0'+orientation)), func(t *testing.T) {
			service := newTestService(t)
			path := issue51OrientationFile(t, orientation)
			outcome := service.compressOne(context.Background(), 1, path, "HEIC", "oriented.heic", false, defaultSettings())
			if !outcome.Successful() {
				t.Fatal(outcome.Err())
			}
			report := outcome.Snapshot().Metadata
			if report == nil || !report.EXIFKept || report.OrientationReset != (orientation != 1) {
				t.Fatalf("Orientation=%d report=%+v", orientation, report)
			}
			data, err := os.ReadFile(outcome.Path())
			if err != nil {
				t.Fatal(err)
			}
			exif, _ := issue51JPEGMetadata(t, data)
			if got := binary.BigEndian.Uint16(issue51TIFFValue(t, exif, 8, 0x0112)); got != 1 {
				t.Fatalf("JPEG Orientation=%d, want 1", got)
			}
			if orientation >= 5 && (outcome.Snapshot().Width != 240 || outcome.Snapshot().Height != 320) {
				t.Fatalf("JPEG lost oriented dimensions: %+v", outcome.Snapshot())
			}
		})
	}
}

func TestIssue51HEICICCAndEXIFOutputFormats(t *testing.T) {
	path := issue51Fixture("portrait-orientation-6.heic")
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	profile := issue51FixtureICC(t, data)
	for _, format := range []string{"jpeg", "png", "webp"} {
		t.Run(format, func(t *testing.T) {
			service := newTestService(t)
			outcome := service.compressOne(context.Background(), 1, path, "HEIF", "photo.heif", false, Settings{
				Format: format, Quality: 82, Suffix: "-anypic",
			})
			if !outcome.Successful() {
				t.Fatal(outcome.Err())
			}
			out, err := os.ReadFile(outcome.Path())
			if err != nil {
				t.Fatal(err)
			}
			report := outcome.Snapshot().Metadata
			if report == nil {
				t.Fatal("HEIF metadata disappeared without a report")
			}
			switch format {
			case "jpeg":
				exif, icc := issue51JPEGMetadata(t, out)
				if !bytes.Equal(icc, profile) || len(exif) == 0 || !report.ICCKept || !report.EXIFKept {
					t.Fatalf("JPEG must preserve raw ICC and sanitized EXIF: %+v", report)
				}
			case "png":
				chunk := readPNGChunks(t, out)["iCCP"]
				if len(chunk) < 12 || !report.ICCKept || report.EXIFKept || !report.Dropped {
					t.Fatalf("PNG metadata = %+v", report)
				}
				payload := chunk[8 : len(chunk)-4]
				start := bytes.IndexByte(payload, 0) + 2
				zr, err := zlib.NewReader(bytes.NewReader(payload[start:]))
				if err != nil {
					t.Fatal(err)
				}
				kept, err := io.ReadAll(zr)
				zr.Close()
				if err != nil || !bytes.Equal(kept, profile) {
					t.Fatal("PNG ICC bytes differ from the real HEIC profile")
				}
			case "webp":
				if report.ICCKept || !report.ICCDroppedUnsupported || !report.Dropped || report.EXIFKept {
					t.Fatalf("WebP must report ICC/EXIF removal: %+v", report)
				}
				if bytes.Contains(out, profile) {
					t.Fatal("WebP unexpectedly contains the ICC profile")
				}
			}
		})
	}
}

func TestIssue51HEICIncompatibleICCIsDropped(t *testing.T) {
	data, err := os.ReadFile(issue51Fixture("portrait-orientation-6.heic"))
	if err != nil {
		t.Fatal(err)
	}
	profile := issue51FixtureICC(t, data)
	copy(profile[16:20], "CMYK")
	path := filepath.Join(t.TempDir(), "incompatible.heic")
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	service := newTestService(t)
	outcome := service.compressOne(context.Background(), 1, path, "HEIC", "incompatible.heic", false, defaultSettings())
	if !outcome.Successful() {
		t.Fatal(outcome.Err())
	}
	report := outcome.Snapshot().Metadata
	if report == nil || report.ICCKept || !report.ICCDroppedIncompatible || report.ICCColorSpace != "CMYK" {
		t.Fatalf("RGB pixels must not carry CMYK ICC: %+v", report)
	}
	out, err := os.ReadFile(outcome.Path())
	if err != nil {
		t.Fatal(err)
	}
	_, icc := issue51JPEGMetadata(t, out)
	if len(icc) != 0 {
		t.Fatal("incompatible profile was written into JPEG")
	}
}

func TestIssue51HEICEXIFMustDescribeThePrimaryImage(t *testing.T) {
	data, err := os.ReadFile(issue51Fixture("orientation-1.heic"))
	if err != nil {
		t.Fatal(err)
	}
	// Keep the real image and sole Exif item, but point its cdsc reference
	// at another item. Its orientation must not be applied to the primary.
	ref := []byte("cdsc\x00\x02\x00\x01\x00\x01")
	pos := bytes.Index(data, ref)
	if pos < 0 {
		t.Fatal("fixture Exif reference changed")
	}
	binary.BigEndian.PutUint16(data[pos+8:pos+10], 3)
	path := filepath.Join(t.TempDir(), "other-item-exif.heic")
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	meta := readSourceMetadata(f, "HEIC")
	if len(meta.exif) != 0 {
		t.Fatal("another item's sole Exif was mistaken for the primary image's metadata")
	}
}
