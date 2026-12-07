package main

import (
	"bytes"
	"encoding/binary"
	"errors"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// No source image was provided. Keep the existing JPEG-TIFF fallback's real
// three-strip RGB layout, 8-bit samples and 120x90 dimensions, but use an IFD
// whose first two tags are out of order. Our layout parser already accepts
// it; pinned x/image/tiff rejects it before reporting DecodeConfig dimensions.
func issue49UnsortedJPEGTIFF(t *testing.T) []byte {
	t.Helper()
	path := filepath.Join(t.TempDir(), "unsorted-jpeg-strips.tiff")
	writeJPEGTIFF(t, path, gradientImage(120, 90, false), 30)
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	ifd := int(binary.LittleEndian.Uint32(data[4:8]))
	first, second := ifd+2, ifd+2+12
	entry := append([]byte(nil), data[first:first+12]...)
	copy(data[first:first+12], data[second:second+12])
	copy(data[second:second+12], entry)
	return data
}

func TestIssue49JPEGTIFFClipboardSurvivesDecodeConfigFailure(t *testing.T) {
	data := issue49UnsortedJPEGTIFF(t)
	if _, _, err := image.DecodeConfig(bytes.NewReader(data)); err == nil || !strings.Contains(err.Error(), "tags are not sorted") {
		t.Fatalf("fixture must reproduce the standard config rejection: %v", err)
	}
	want, err := decodeJPEGTIFF(bytes.NewReader(data))
	if err != nil {
		t.Fatalf("fixture must remain supported by the existing full TIFF fallback: %v", err)
	}
	if want.Bounds() != image.Rect(0, 0, 120, 90) {
		t.Fatalf("fixture bounds=%v, want 120x90", want.Bounds())
	}
	bitmap, omitted := prepareClipboardBitmap(data, issue49BitmapBudget())
	if omitted != "" || len(bitmap) == 0 {
		t.Fatalf("TIFF accepted by the full decoder lost its clipboard bitmap after DecodeConfig failed: bytes=%d omitted=%q", len(bitmap), omitted)
	}
	got, err := png.Decode(bytes.NewReader(bitmap))
	if err != nil || imagePixelDigest(got) != imagePixelDigest(normalizeDecodedImage(want)) {
		t.Fatalf("TIFF clipboard bitmap changed decoded source pixels: %v", err)
	}
}

func issue49TIFFEntry(t *testing.T, data []byte, tag uint16) []byte {
	t.Helper()
	ifd := int(binary.LittleEndian.Uint32(data[4:8]))
	count := int(binary.LittleEndian.Uint16(data[ifd : ifd+2]))
	for i := 0; i < count; i++ {
		entry := data[ifd+2+i*12 : ifd+2+(i+1)*12]
		if binary.LittleEndian.Uint16(entry[:2]) == tag {
			return entry
		}
	}
	t.Fatalf("synthetic TIFF has no tag %d", tag)
	return nil
}

type issue49TIFFMetadataReader struct {
	*bytes.Reader
	end          int64
	payloadReads int
}

func (r *issue49TIFFMetadataReader) ReadAt(p []byte, off int64) (int, error) {
	if off < 0 || off > r.end || int64(len(p)) > r.end-off {
		r.payloadReads++
		return 0, errors.New("metadata probe attempted to read JPEG payload")
	}
	return r.Reader.ReadAt(p, off)
}

func TestIssue49JPEGTIFFConfigReadsOnlyLayoutMetadata(t *testing.T) {
	data := issue49UnsortedJPEGTIFF(t)
	offsetTable := binary.LittleEndian.Uint32(issue49TIFFEntry(t, data, 273)[8:12])
	firstStrip := binary.LittleEndian.Uint32(data[offsetTable : offsetTable+4])
	// The full decoder accepts self-contained JPEG strips even with a tables
	// tag. Place that unused table in the forbidden payload region to prove
	// the config-only path does not follow it before checking memory limits.
	table := issue49TIFFEntry(t, data, 278)
	binary.LittleEndian.PutUint16(table[:2], 347)
	binary.LittleEndian.PutUint16(table[2:4], tiffTypeUndef)
	binary.LittleEndian.PutUint32(table[4:8], 32)
	binary.LittleEndian.PutUint32(table[8:12], firstStrip)
	reader := &issue49TIFFMetadataReader{Reader: bytes.NewReader(data), end: int64(firstStrip)}
	config, err := decodeJPEGTIFFConfig(reader)
	if err != nil || config.Width != 120 || config.Height != 90 || config.ColorModel != color.RGBAModel {
		t.Fatalf("metadata-only TIFF config=%+v err=%v, want 120x90 RGBA", config, err)
	}
	if reader.payloadReads != 0 {
		t.Fatalf("config probe attempted %d JPEG payload reads", reader.payloadReads)
	}
}

func TestIssue49JPEGTIFFConfigFallbackRejectsMemoryBeforeDecode(t *testing.T) {
	data := issue49UnsortedJPEGTIFF(t)
	// A hostile dimension header must be checked before trying to allocate
	// the advertised canvas. There are only small JPEG strips in this fixture.
	binary.LittleEndian.PutUint32(issue49TIFFEntry(t, data, 256)[8:12], 4000)
	binary.LittleEndian.PutUint32(issue49TIFFEntry(t, data, 257)[8:12], 3000)
	bitmap, omitted := prepareClipboardBitmap(data, issue49BitmapBudget())
	if len(bitmap) != 0 || omitted != "memory" {
		t.Fatalf("oversized TIFF config must stop at the predecode memory guard: bytes=%d omitted=%q", len(bitmap), omitted)
	}
}

func TestIssue49JPEGTIFFConfigFallbackKeepsCorruptJPEGUnavailable(t *testing.T) {
	data := issue49UnsortedJPEGTIFF(t)
	offsetTable := binary.LittleEndian.Uint32(issue49TIFFEntry(t, data, 273)[8:12])
	firstStrip := binary.LittleEndian.Uint32(data[offsetTable : offsetTable+4])
	data[firstStrip], data[firstStrip+1] = 0, 0 // corrupt the first JPEG's SOI marker
	if _, err := decodeJPEGTIFFConfig(bytes.NewReader(data)); err != nil {
		t.Fatalf("fixture must retain readable TIFF metadata: %v", err)
	}
	if bitmap, omitted := prepareClipboardBitmap(data, issue49BitmapBudget()); len(bitmap) != 0 || omitted != "unavailable" {
		t.Fatalf("readable metadata must not make corrupt JPEG payload available: bytes=%d omitted=%q", len(bitmap), omitted)
	}
}

func TestIssue49JPEGTIFFConfigRejectsUnknownAndMalformedLayouts(t *testing.T) {
	base := issue49UnsortedJPEGTIFF(t)
	for _, mutation := range []struct {
		name string
		edit func([]byte) []byte
	}{
		{"unknown input", func([]byte) []byte { return []byte("not an image") }},
		{"truncated IFD", func(data []byte) []byte { return data[:8] }},
		{"zero width", func(data []byte) []byte {
			binary.LittleEndian.PutUint32(issue49TIFFEntry(t, data, 256)[8:12], 0)
			return data
		}},
		{"non-JPEG compression", func(data []byte) []byte {
			binary.LittleEndian.PutUint16(issue49TIFFEntry(t, data, 259)[8:10], 5)
			return data
		}},
		{"unsupported samples", func(data []byte) []byte {
			binary.LittleEndian.PutUint16(issue49TIFFEntry(t, data, 277)[8:10], 4)
			return data
		}},
		{"mismatched strip counts", func(data []byte) []byte {
			binary.LittleEndian.PutUint32(issue49TIFFEntry(t, data, 279)[4:8], 2)
			return data
		}},
		{"empty strip", func(data []byte) []byte {
			counts := binary.LittleEndian.Uint32(issue49TIFFEntry(t, data, 279)[8:12])
			binary.LittleEndian.PutUint32(data[counts:counts+4], 0)
			return data
		}},
	} {
		t.Run(mutation.name, func(t *testing.T) {
			data := mutation.edit(append([]byte(nil), base...))
			if _, err := decodeJPEGTIFFConfig(bytes.NewReader(data)); err == nil {
				t.Fatal("unsupported TIFF layout was accepted by the config fallback")
			}
			if bitmap, omitted := prepareClipboardBitmap(data, issue49BitmapBudget()); len(bitmap) != 0 || omitted != "unavailable" {
				t.Fatalf("bad input must remain unavailable: bytes=%d omitted=%q", len(bitmap), omitted)
			}
		})
	}
}
